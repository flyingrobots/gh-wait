//! GitHub CLI (`gh`) adapter implementing [`gh_wait_domain::ports::PullRequestPort`].
//!
//! This module owns all raw GitHub wire JSON decoding and `gh` subprocess
//! lifecycle management for pull-request waits (`checks` and `review`),
//! isolating wire formats and OS processes away from `gh-wait-domain`.

mod decode;
mod events;
mod history;
mod process;

use core::time::Duration;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, atomic::Ordering};

use gh_wait_domain::eta::DurationHistory;
use gh_wait_domain::ports::{PortError, PullRequestPort};
use gh_wait_domain::wait::{PrSnapshot, PrTarget, PrWaitMode};

use self::events::{EventStreamOptions, TrackedStreamCleanup, spawn_event_stream};
use self::history::fetch_actions_history;
use self::process::{GhCommandConfig, run_bounded_gh};

pub use self::decode::{DecodePrError, decode_pr_pages};
pub use self::events::{
    DecodeSubscriptionError, GhPrEventStream, diff_created_subscriptions,
    is_subscription_limit_message, parse_subscription_ids_for_resource,
};
pub use self::history::{
    ActionsRunsSummary, DecodeHistoryError, JOB_BASIS, MIXED_BASIS, REVIEW_HISTORY_BASIS,
    WORKFLOW_BASIS, decode_actions_jobs, decode_actions_runs, merge_actions_history,
};

/// Default timeout for `gh api graphql` pull-request snapshot reads (30 seconds).
pub const DEFAULT_READ_TIMEOUT: Duration = Duration::from_secs(30);

/// Default stdout buffer limit for `gh api graphql` responses (8 MiB).
pub const DEFAULT_MAX_READ_BYTES: usize = 8 * 1024 * 1024;

/// Default total budget for GitHub Actions history fetches (5 seconds).
pub const DEFAULT_HISTORY_BUDGET: Duration = Duration::from_secs(5);

/// Default stdout buffer limit for GitHub Actions and subscription API calls (4 MiB).
pub const DEFAULT_MAX_HISTORY_BYTES: usize = 4 * 1024 * 1024;

/// Default timeout for `/event-subscriptions` list and delete API calls (5 seconds).
pub const DEFAULT_SUBSCRIPTION_API_TIMEOUT: Duration = Duration::from_secs(5);

const REVIEW_GRAPHQL_FIELDS: &str = "reviews(first:100,after:$endCursor){totalCount pageInfo{hasNextPage endCursor} nodes{state author{login} commit{oid}}}";
const CHECKS_GRAPHQL_FIELDS: &str = "commits(last:1){nodes{commit{oid statusCheckRollup{contexts(first:100,after:$endCursor){totalCount pageInfo{hasNextPage endCursor} nodes{__typename ... on CheckRun{name status conclusion startedAt checkSuite{app{slug} workflowRun{runNumber event workflow{id}}}} ... on StatusContext{context state}}}}}}}";

/// Production [`PullRequestPort`] adapter backed by the `gh` CLI.
///
/// Spawns `gh api graphql`, `gh event listen --follow`, and
/// `gh api repos/.../actions/runs` with `GH_PROMPT_DISABLED=1`, `NO_COLOR=1`,
/// bounded stdout buffers, and `kill_on_drop(true)`.
#[derive(Debug, Clone)]
pub struct GhPullRequestAdapter {
    config: GhCommandConfig,
    read_timeout: Duration,
    max_read_bytes: usize,
    history_budget: Duration,
    max_history_bytes: usize,
    subscription_api_timeout: Duration,
    /// Active and closing background driver/cleanup tasks registered by `events()`.
    /// Lock order: leaf mutex, never held across `.await` or IO.
    cleanup_tasks: Arc<Mutex<Vec<TrackedStreamCleanup>>>,
}

impl Default for GhPullRequestAdapter {
    fn default() -> Self {
        Self::new()
    }
}

impl GhPullRequestAdapter {
    /// Creates an adapter invoking `gh` from `PATH` with production budgets.
    pub fn new() -> Self {
        Self::with_executable("gh")
    }

    /// Creates an adapter invoking a specific `gh` executable path.
    pub fn with_executable(executable: impl Into<PathBuf>) -> Self {
        Self {
            config: GhCommandConfig {
                executable: executable.into(),
                working_dir: None,
                extra_env: BTreeMap::new(),
            },
            read_timeout: DEFAULT_READ_TIMEOUT,
            max_read_bytes: DEFAULT_MAX_READ_BYTES,
            history_budget: DEFAULT_HISTORY_BUDGET,
            max_history_bytes: DEFAULT_MAX_HISTORY_BYTES,
            subscription_api_timeout: DEFAULT_SUBSCRIPTION_API_TIMEOUT,
            cleanup_tasks: Arc::new(Mutex::new(Vec::new())),
        }
    }

    /// Sets the working directory for spawned `gh` subprocesses.
    #[must_use]
    pub fn with_working_dir(mut self, dir: impl Into<PathBuf>) -> Self {
        self.config.working_dir = Some(dir.into());
        self
    }

    /// Adds an environment variable for spawned `gh` subprocesses.
    #[must_use]
    pub fn with_env(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.config.extra_env.insert(key.into(), value.into());
        self
    }

    /// Overrides the timeout for `gh api graphql` snapshot reads.
    #[must_use]
    pub const fn with_read_timeout(mut self, timeout: Duration) -> Self {
        self.read_timeout = timeout;
        self
    }

    /// Overrides the maximum stdout buffer size for `gh api graphql` reads.
    #[must_use]
    pub const fn with_max_read_bytes(mut self, max_bytes: usize) -> Self {
        self.max_read_bytes = max_bytes;
        self
    }

    /// Overrides the total budget for GitHub Actions duration history fetches.
    #[must_use]
    pub const fn with_history_budget(mut self, budget: Duration) -> Self {
        self.history_budget = budget;
        self
    }

    /// Overrides the timeout for `/event-subscriptions` API list/delete calls.
    #[must_use]
    pub const fn with_subscription_api_timeout(mut self, timeout: Duration) -> Self {
        self.subscription_api_timeout = timeout;
        self
    }

    /// Awaits completion of any background child-reap and subscription-cleanup
    /// tasks triggered when event streams closed or were dropped.
    pub async fn flush_cleanups(&self) {
        let entries = {
            let mut guard = self
                .cleanup_tasks
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            core::mem::take(&mut *guard)
        };
        for entry in entries {
            let _ = entry.handle.await;
        }
    }

    async fn flush_closing_for_resource(&self, resource_url: &str) {
        let closing_entries: Vec<TrackedStreamCleanup> = {
            let mut guard = self
                .cleanup_tasks
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let mut to_await = Vec::new();
            let mut remaining = Vec::with_capacity(guard.len());
            for entry in guard.drain(..) {
                let is_closing =
                    entry.closing.load(Ordering::Acquire) || entry.handle.is_finished();
                if is_closing && entry.resource_url == resource_url {
                    to_await.push(entry);
                } else if !entry.handle.is_finished() {
                    remaining.push(entry);
                }
            }
            *guard = remaining;
            to_await
        };
        for entry in closing_entries {
            let _ = entry.handle.await;
        }
    }

    fn track_cleanup(&self, entry: TrackedStreamCleanup) {
        let mut guard = self
            .cleanup_tasks
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.retain(|existing| !existing.handle.is_finished());
        guard.push(entry);
    }
}

impl PullRequestPort for GhPullRequestAdapter {
    type EventStream = GhPrEventStream;

    async fn read(&self, target: &PrTarget) -> Result<PrSnapshot, PortError> {
        let (owner, repo) = target.repo().split_once('/').ok_or_else(|| {
            PortError::unavailable(format!("invalid repository identifier: {}", target.repo()))
        })?;
        let fields = match target.mode() {
            PrWaitMode::Review { .. } => REVIEW_GRAPHQL_FIELDS,
            PrWaitMode::Checks { .. } => CHECKS_GRAPHQL_FIELDS,
        };
        let query = format!(
            "query($owner:String!,$repo:String!,$pr:Int!,$endCursor:String){{repository(owner:$owner,name:$repo){{pullRequest(number:$pr){{headRefOid state mergeStateStatus mergeable baseRefName {fields}}}}}}}"
        );
        let query_arg = format!("query={query}");
        let owner_arg = format!("owner={owner}");
        let repo_arg = format!("repo={repo}");
        let pr_arg = format!("pr={}", target.number());

        let stdout = run_bounded_gh(
            &self.config,
            &[
                "api",
                "graphql",
                "--hostname",
                "github.com",
                "--paginate",
                "--slurp",
                "-f",
                &query_arg,
                "-f",
                &owner_arg,
                "-f",
                &repo_arg,
                "-F",
                &pr_arg,
            ],
            self.read_timeout,
            self.max_read_bytes,
        )
        .await
        .map_err(|err| PortError::unavailable(err.to_string()))?;

        decode_pr_pages(target, &stdout).map_err(|err| PortError::unavailable(err.to_string()))
    }

    async fn events(&self, target: &PrTarget) -> Result<Self::EventStream, PortError> {
        // Ensure any closing/dropped stream for this PR has finished reaping
        // its child and deleting its subscription before opening a replacement
        // listener, without blocking on healthy active streams.
        self.flush_closing_for_resource(target.url()).await;
        let opts = EventStreamOptions {
            config: self.config.clone(),
            api_timeout: self.subscription_api_timeout,
            max_list_bytes: self.max_history_bytes,
        };
        let (stream, tracked) = spawn_event_stream(opts, target).await?;
        self.track_cleanup(tracked);
        Ok(stream)
    }

    async fn history(&self, target: &PrTarget) -> Option<DurationHistory> {
        fetch_actions_history(
            &self.config,
            target,
            self.history_budget,
            self.max_history_bytes,
        )
        .await
    }
}
