//! GitHub Actions duration history fetching and JSON decoding.
//!
//! This module owns the 5-second budgeted Actions runs and jobs fetch ported
//! from `inspectHistory` in `packages/gh-wait/src/github.ts`.

#![deny(clippy::arithmetic_side_effects)]

use core::fmt;
use core::time::Duration;
use std::collections::{BTreeMap, BTreeSet};

use gh_wait_domain::eta::{DurationHistory, parse_iso8601_utc_ms};
use gh_wait_domain::wait::{PrTarget, PrWaitMode};
use serde::Deserialize;
use tokio::task::JoinSet;
use tokio::time::Instant;

use super::process::{GhCommandConfig, run_bounded_gh_until};

/// Provenance basis label for workflow-run level duration samples.
pub const WORKFLOW_BASIS: &str = "recent successful GitHub Actions workflow runs";

/// Provenance basis label for job level duration samples.
pub const JOB_BASIS: &str = "recent successful GitHub Actions jobs";

/// Provenance basis label when both job and workflow-run samples are present.
pub const MIXED_BASIS: &str = "recent successful GitHub Actions jobs and workflow runs";

/// Provenance basis label returned for review waits (which query no Actions history).
pub const REVIEW_HISTORY_BASIS: &str = "no review latency history queried";

const MAX_RUNS_FOR_JOBS: usize = 10;

/// Typed error returned when decoding GitHub Actions history payloads.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum DecodeHistoryError {
    /// Wire payload was not valid JSON or did not match the Actions REST schema.
    InvalidJson {
        /// Diagnostic description of the decode failure.
        detail: String,
    },
}

impl fmt::Display for DecodeHistoryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidJson { detail } => write!(f, "invalid actions history json: {detail}"),
        }
    }
}

impl std::error::Error for DecodeHistoryError {}

/// Decoded summary of completed successful GitHub Actions workflow runs.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ActionsRunsSummary {
    /// Completed successful workflow run durations in seconds keyed by run name.
    pub durations: BTreeMap<String, Vec<i64>>,
    /// Run IDs of up to the first 10 successful runs with positive IDs.
    pub job_run_ids: Vec<u64>,
}

#[derive(Debug, Deserialize)]
struct RawWorkflowRunsResponse {
    workflow_runs: Vec<RawWorkflowRunItem>,
}

#[derive(Debug, Deserialize)]
struct RawWorkflowRunItem {
    #[serde(default)]
    id: Option<i64>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    conclusion: Option<String>,
    #[serde(default)]
    run_started_at: Option<String>,
    #[serde(default)]
    updated_at: Option<String>,
}

#[derive(Debug, Deserialize)]
struct RawWorkflowJobsResponse {
    jobs: Vec<RawWorkflowJobItem>,
}

#[derive(Debug, Deserialize)]
struct RawWorkflowJobItem {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    conclusion: Option<String>,
    #[serde(default)]
    started_at: Option<String>,
    #[serde(default)]
    completed_at: Option<String>,
}

/// Decodes a `repos/<owner>/<repo>/actions/runs` JSON payload into workflow-run
/// duration samples and candidate run IDs for job fetching.
///
/// # Errors
///
/// Returns [`DecodeHistoryError::InvalidJson`] when the payload does not match
/// the expected Actions runs shape.
pub fn decode_actions_runs(raw_json: &str) -> Result<ActionsRunsSummary, DecodeHistoryError> {
    let parsed: RawWorkflowRunsResponse =
        serde_json::from_str(raw_json).map_err(|err| DecodeHistoryError::InvalidJson {
            detail: err.to_string(),
        })?;

    let mut durations: BTreeMap<String, Vec<i64>> = BTreeMap::new();
    let mut job_run_ids = Vec::new();
    let mut successful_seen: usize = 0;

    for run in parsed.workflow_runs {
        if run.conclusion.as_deref() != Some("success") {
            continue;
        }
        if successful_seen < MAX_RUNS_FOR_JOBS
            && let Some(id) = run.id
            && id > 0
            && let Ok(id_u64) = u64::try_from(id)
        {
            job_run_ids.push(id_u64);
        }
        successful_seen = successful_seen.saturating_add(1);

        let Some(name) = run.name.filter(|s| !s.is_empty()) else {
            continue;
        };
        let Some(sec) =
            duration_secs_between(run.run_started_at.as_deref(), run.updated_at.as_deref())
        else {
            continue;
        };
        durations.entry(name).or_default().push(sec);
    }

    Ok(ActionsRunsSummary {
        durations,
        job_run_ids,
    })
}

/// Decodes a `repos/<owner>/<repo>/actions/runs/<id>/jobs` JSON payload into
/// successful job duration samples keyed by job name.
///
/// # Errors
///
/// Returns [`DecodeHistoryError::InvalidJson`] when the payload does not match
/// the expected Actions jobs shape.
pub fn decode_actions_jobs(
    raw_json: &str,
) -> Result<BTreeMap<String, Vec<i64>>, DecodeHistoryError> {
    let parsed: RawWorkflowJobsResponse =
        serde_json::from_str(raw_json).map_err(|err| DecodeHistoryError::InvalidJson {
            detail: err.to_string(),
        })?;

    let mut durations: BTreeMap<String, Vec<i64>> = BTreeMap::new();
    for job in parsed.jobs {
        if job.conclusion.as_deref() != Some("success") {
            continue;
        }
        let Some(name) = job.name.filter(|s| !s.is_empty()) else {
            continue;
        };
        let Some(sec) =
            duration_secs_between(job.started_at.as_deref(), job.completed_at.as_deref())
        else {
            continue;
        };
        durations.entry(name).or_default().push(sec);
    }
    Ok(durations)
}

/// Combines workflow-run duration samples with optional per-run job payloads
/// into a [`DurationHistory`].
pub fn merge_actions_history(
    runs: ActionsRunsSummary,
    job_batches: &[BTreeMap<String, Vec<i64>>],
) -> DurationHistory {
    let mut durations = runs.durations;
    let mut basis_by_name: BTreeMap<String, String> = durations
        .keys()
        .map(|name| (name.clone(), WORKFLOW_BASIS.to_owned()))
        .collect();

    let mut merged_jobs: BTreeMap<String, Vec<i64>> = BTreeMap::new();
    for batch in job_batches {
        for (job_name, samples) in batch {
            merged_jobs
                .entry(job_name.clone())
                .or_default()
                .extend_from_slice(samples);
        }
    }

    for (job_name, samples) in merged_jobs {
        durations.insert(job_name.clone(), samples);
        basis_by_name.insert(job_name, JOB_BASIS.to_owned());
    }

    let unique_bases: BTreeSet<&str> = basis_by_name.values().map(String::as_str).collect();
    let basis = match unique_bases.len() {
        1 => unique_bases
            .iter()
            .next()
            .copied()
            .unwrap_or(WORKFLOW_BASIS)
            .to_owned(),
        n if n > 1 => MIXED_BASIS.to_owned(),
        _ => WORKFLOW_BASIS.to_owned(),
    };

    DurationHistory {
        durations,
        basis,
        basis_by_name,
    }
}

pub(crate) async fn fetch_actions_history(
    config: &GhCommandConfig,
    target: &PrTarget,
    budget: Duration,
    max_bytes: usize,
) -> Option<DurationHistory> {
    if matches!(target.mode(), PrWaitMode::Review { .. }) {
        return Some(DurationHistory {
            durations: BTreeMap::new(),
            basis: REVIEW_HISTORY_BASIS.to_owned(),
            basis_by_name: BTreeMap::new(),
        });
    }

    let deadline = Instant::now().checked_add(budget)?;
    let runs_path = format!(
        "repos/{}/actions/runs?status=completed&per_page=30",
        target.repo()
    );
    let runs_stdout = run_bounded_gh_until(
        config,
        &["api", "--hostname", "github.com", &runs_path],
        deadline,
        budget,
        max_bytes,
    )
    .await
    .ok()?;
    let runs = decode_actions_runs(&runs_stdout).ok()?;

    let job_batches = fetch_job_batches(
        config,
        target.repo(),
        &runs.job_run_ids,
        deadline,
        budget,
        max_bytes,
    )
    .await;

    Some(merge_actions_history(runs, &job_batches))
}

async fn fetch_job_batches(
    config: &GhCommandConfig,
    repo: &str,
    run_ids: &[u64],
    deadline: Instant,
    budget: Duration,
    max_bytes: usize,
) -> Vec<BTreeMap<String, Vec<i64>>> {
    let mut set = JoinSet::new();
    for (idx, &run_id) in run_ids.iter().enumerate() {
        if remaining_budget(deadline).is_zero() {
            break;
        }
        let cfg = config.clone();
        let path = format!("repos/{repo}/actions/runs/{run_id}/jobs?per_page=50");
        set.spawn(async move {
            if remaining_budget(deadline).is_zero() {
                return None;
            }
            let stdout = run_bounded_gh_until(
                &cfg,
                &["api", "--hostname", "github.com", &path],
                deadline,
                budget,
                max_bytes,
            )
            .await
            .ok()?;
            decode_actions_jobs(&stdout).ok().map(|jobs| (idx, jobs))
        });
    }

    let mut ordered: Vec<(usize, BTreeMap<String, Vec<i64>>)> = Vec::new();
    while let Some(joined) = set.join_next().await {
        if let Ok(Some(pair)) = joined {
            ordered.push(pair);
        }
    }
    ordered.sort_by_key(|(idx, _)| *idx);
    ordered.into_iter().map(|(_, jobs)| jobs).collect()
}

fn remaining_budget(deadline: Instant) -> Duration {
    deadline.saturating_duration_since(Instant::now())
}

fn duration_secs_between(start_raw: Option<&str>, end_raw: Option<&str>) -> Option<i64> {
    let start_ms = parse_iso8601_utc_ms(start_raw.filter(|s| !s.is_empty())?)?;
    let end_ms = parse_iso8601_utc_ms(end_raw.filter(|s| !s.is_empty())?)?;
    if end_ms < start_ms {
        return None;
    }
    let delta_ms = end_ms.checked_sub(start_ms)?;
    delta_ms.checked_add(500)?.checked_div(1_000)
}
