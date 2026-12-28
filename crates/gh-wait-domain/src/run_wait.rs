//! Pure target validation and decision rules for `gh-wait run`.
//!
//! This module owns validating Wesley-parsed [`RunArgs`] into a [`RunTarget`]
//! and mapping a [`RunSnapshot`] to a [`GhWaitSnapshotOutcome`].

use std::fmt;
use std::time::Duration;

use gh_wait_schema::{GhWaitSnapshotOutcome, RunArgs};

use crate::poll_validation::{
    GITHUB_ORIGIN_PREFIX, MAX_INTERVAL_SECS, MAX_TIMEOUT_SECS, MIN_INTERVAL_SECS, MIN_TIMEOUT_SECS,
    is_positive_decimal_id, parse_owner_repo, validate_interval, validate_timeout,
};

const ACTIONS_RUNS_SEGMENT: &str = "/actions/runs/";

/// Typed validation error returned when constructing a [`RunTarget`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum RunValidationError {
    /// The workflow run URL did not match `https://github.com/OWNER/REPO/actions/runs/RUN_ID`.
    InvalidUrl {
        /// The rejected URL input.
        url: String,
    },
    /// Timeout fell outside the supported `1..=86400` second range.
    InvalidTimeout {
        /// The rejected timeout value in seconds.
        timeout: i32,
    },
    /// Poll interval fell outside the supported `5..=300` second range.
    InvalidInterval {
        /// The rejected interval value in seconds.
        interval: i32,
    },
}

impl fmt::Display for RunValidationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidUrl { url } => write!(
                f,
                "invalid workflow run URL `{url}`: expected https://github.com/OWNER/REPO/actions/runs/RUN_ID"
            ),
            Self::InvalidTimeout { timeout } => write!(
                f,
                "invalid timeout {timeout}: must be {MIN_TIMEOUT_SECS} to {MAX_TIMEOUT_SECS} seconds"
            ),
            Self::InvalidInterval { interval } => write!(
                f,
                "invalid interval {interval}: must be {MIN_INTERVAL_SECS} to {MAX_INTERVAL_SECS} seconds"
            ),
        }
    }
}

impl std::error::Error for RunValidationError {}

/// Validated target for `gh-wait run`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunTarget {
    url: String,
    repo: String,
    owner: String,
    name: String,
    run_id: String,
    timeout: Duration,
    interval: Duration,
}

impl RunTarget {
    /// Validates Wesley-parsed [`RunArgs`] into a [`RunTarget`].
    ///
    /// # Errors
    ///
    /// Returns [`RunValidationError::InvalidUrl`] if `args.url` is not a
    /// canonical `https://github.com/OWNER/REPO/actions/runs/RUN_ID` URL,
    /// [`RunValidationError::InvalidTimeout`] if `args.timeout` is outside
    /// `1..=86400`, or [`RunValidationError::InvalidInterval`] if
    /// `args.interval` is outside `5..=300`.
    ///
    /// # Example
    ///
    /// ```
    /// use std::time::Duration;
    /// use gh_wait_domain::RunTarget;
    /// use gh_wait_schema::RunArgs;
    ///
    /// let args = RunArgs {
    ///     url: "https://github.com/flyingrobots/wesley/actions/runs/51904103347".to_owned(),
    ///     timeout: 1800,
    ///     interval: 30,
    /// };
    /// let target = RunTarget::from_args(&args).expect("valid workflow run target");
    /// assert_eq!(target.repo(), "flyingrobots/wesley");
    /// assert_eq!(target.run_id(), "51904103347");
    /// assert_eq!(target.timeout(), Duration::from_secs(1800));
    /// assert_eq!(target.interval(), Duration::from_secs(30));
    /// ```
    pub fn from_args(args: &RunArgs) -> Result<Self, RunValidationError> {
        Self::parse(&args.url, args.timeout, args.interval)
    }

    /// Validates raw workflow run fields into a [`RunTarget`].
    ///
    /// # Errors
    ///
    /// Returns a [`RunValidationError`] describing the first failed invariant.
    pub fn parse(url: &str, timeout: i32, interval: i32) -> Result<Self, RunValidationError> {
        let Some(rest) = url.strip_prefix(GITHUB_ORIGIN_PREFIX) else {
            return Err(RunValidationError::InvalidUrl {
                url: url.to_owned(),
            });
        };
        let Some((raw_repo, run_id)) = rest.split_once(ACTIONS_RUNS_SEGMENT) else {
            return Err(RunValidationError::InvalidUrl {
                url: url.to_owned(),
            });
        };
        let Some((owner, name)) = parse_owner_repo(raw_repo) else {
            return Err(RunValidationError::InvalidUrl {
                url: url.to_owned(),
            });
        };
        if !is_positive_decimal_id(run_id) {
            return Err(RunValidationError::InvalidUrl {
                url: url.to_owned(),
            });
        }
        let timeout =
            validate_timeout(timeout).ok_or(RunValidationError::InvalidTimeout { timeout })?;
        let interval =
            validate_interval(interval).ok_or(RunValidationError::InvalidInterval { interval })?;

        Ok(Self {
            url: url.to_owned(),
            repo: format!("{owner}/{name}"),
            owner: owner.to_owned(),
            name: name.to_owned(),
            run_id: run_id.to_owned(),
            timeout,
            interval,
        })
    }

    /// Returns the canonical workflow run URL.
    pub fn url(&self) -> &str {
        &self.url
    }

    /// Returns the repository slug in `OWNER/REPO` form.
    pub fn repo(&self) -> &str {
        &self.repo
    }

    /// Returns the validated repository owner segment.
    pub fn owner(&self) -> &str {
        &self.owner
    }

    /// Returns the validated repository name segment.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Returns the validated positive decimal workflow run identifier.
    pub fn run_id(&self) -> &str {
        &self.run_id
    }

    /// Returns the bounded wait timeout.
    pub fn timeout(&self) -> Duration {
        self.timeout
    }

    /// Returns the bounded poll interval.
    pub fn interval(&self) -> Duration {
        self.interval
    }
}

/// One observed snapshot of a GitHub Actions workflow run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunSnapshot {
    /// Workflow run lifecycle status reported by GitHub (for example `"queued"`, `"in_progress"`, or `"completed"`).
    pub status: String,
    /// Workflow run conclusion when completed, or `None` while pending.
    pub conclusion: Option<String>,
    /// Head commit SHA associated with the workflow run, when reported.
    pub head_sha: Option<String>,
    /// Display name of the workflow, when reported.
    pub workflow_name: Option<String>,
}

/// Maps a workflow run snapshot to its wait outcome.
///
/// Any status other than `"completed"` stays [`GhWaitSnapshotOutcome::Waiting`].
/// Once completed, conclusion matching is ASCII case-insensitive: `"success"`
/// yields [`GhWaitSnapshotOutcome::Passed`], `"skipped"` and `"neutral"` yield
/// [`GhWaitSnapshotOutcome::NoSuccess`], and all other or missing conclusions
/// yield [`GhWaitSnapshotOutcome::Failed`].
pub fn decide_run(snapshot: &RunSnapshot) -> GhWaitSnapshotOutcome {
    if snapshot.status != "completed" {
        return GhWaitSnapshotOutcome::Waiting;
    }
    match snapshot.conclusion.as_deref() {
        Some(conclusion) if conclusion.eq_ignore_ascii_case("success") => {
            GhWaitSnapshotOutcome::Passed
        }
        Some(conclusion)
            if conclusion.eq_ignore_ascii_case("skipped")
                || conclusion.eq_ignore_ascii_case("neutral") =>
        {
            GhWaitSnapshotOutcome::NoSuccess
        }
        _ => GhWaitSnapshotOutcome::Failed,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const VALID_RUN_URL: &str = "https://github.com/flyingrobots/wesley/actions/runs/51904103347";

    fn run_args(url: &str, timeout: i32, interval: i32) -> RunArgs {
        RunArgs {
            url: url.to_owned(),
            timeout,
            interval,
        }
    }

    fn snapshot(status: &str, conclusion: Option<&str>) -> RunSnapshot {
        RunSnapshot {
            status: status.to_owned(),
            conclusion: conclusion.map(str::to_owned),
            head_sha: None,
            workflow_name: None,
        }
    }

    #[test]
    fn from_args_accepts_valid_workflow_run_url_and_defaults() {
        // Oracle: tests/run_waiter.test.ts "parses valid workflow run URLs and defaults"
        let target = RunTarget::from_args(&run_args(VALID_RUN_URL, 1800, 30))
            .expect("valid run args must succeed");
        assert_eq!(target.url(), VALID_RUN_URL);
        assert_eq!(target.repo(), "flyingrobots/wesley");
        assert_eq!(target.owner(), "flyingrobots");
        assert_eq!(target.name(), "wesley");
        assert_eq!(target.run_id(), "51904103347");
        assert_eq!(target.timeout(), Duration::from_mins(30));
        assert_eq!(target.interval(), Duration::from_secs(30));
    }

    #[test]
    fn from_args_accepts_explicit_timeout_and_interval_bounds() {
        let min_target =
            RunTarget::from_args(&run_args(VALID_RUN_URL, 1, 5)).expect("min bounds valid");
        assert_eq!(min_target.timeout(), Duration::from_secs(1));
        assert_eq!(min_target.interval(), Duration::from_secs(5));

        let max_target =
            RunTarget::from_args(&run_args(VALID_RUN_URL, 86_400, 300)).expect("max bounds valid");
        assert_eq!(max_target.timeout(), Duration::from_hours(24));
        assert_eq!(max_target.interval(), Duration::from_secs(300));
    }

    #[test]
    fn from_args_rejects_non_run_urls_and_malformed_run_ids() {
        // Oracle: tests/run_waiter.test.ts + flyingrobots/gh-wait#44 test plan
        for bad_url in [
            "https://github.com/flyingrobots/wesley/pull/1",
            "http://github.com/flyingrobots/wesley/actions/runs/51904103347",
            "https://example.com/flyingrobots/wesley/actions/runs/51904103347",
            "https://github.com/flyingrobots/wesley/actions/runs/0",
            "https://github.com/flyingrobots/wesley/actions/runs/0123",
            "https://github.com/flyingrobots/wesley/actions/runs/",
            "https://github.com/flyingrobots/wesley/actions/runs/123/jobs/456",
            "https://github.com/./wesley/actions/runs/123",
            "https://github.com/../wesley/actions/runs/123",
            "https://github.com/flyingrobots/./actions/runs/123",
            "https://github.com/flyingrobots/../actions/runs/123",
        ] {
            let err = RunTarget::from_args(&run_args(bad_url, 1800, 30))
                .expect_err("invalid run URL must be rejected");
            assert_eq!(
                err,
                RunValidationError::InvalidUrl {
                    url: bad_url.to_owned(),
                },
                "expected InvalidUrl for {bad_url}"
            );
        }
    }

    #[test]
    fn from_args_rejects_out_of_range_timeout() {
        for bad_timeout in [-10, 0, 86_401] {
            let err = RunTarget::from_args(&run_args(VALID_RUN_URL, bad_timeout, 30))
                .expect_err("out-of-range timeout must be rejected");
            assert_eq!(
                err,
                RunValidationError::InvalidTimeout {
                    timeout: bad_timeout,
                }
            );
        }
    }

    #[test]
    fn from_args_rejects_out_of_range_interval() {
        for bad_interval in [-5, 0, 1, 4, 301] {
            let err = RunTarget::from_args(&run_args(VALID_RUN_URL, 1800, bad_interval))
                .expect_err("out-of-range interval must be rejected");
            assert_eq!(
                err,
                RunValidationError::InvalidInterval {
                    interval: bad_interval,
                }
            );
        }
    }

    #[test]
    fn decide_run_maps_workflow_run_states_accurately() {
        // Oracle: tests/run_waiter.test.ts "maps workflow run states accurately"
        assert_eq!(
            decide_run(&snapshot("queued", None)),
            GhWaitSnapshotOutcome::Waiting
        );
        assert_eq!(
            decide_run(&snapshot("in_progress", None)),
            GhWaitSnapshotOutcome::Waiting
        );
        assert_eq!(
            decide_run(&snapshot("completed", Some("success"))),
            GhWaitSnapshotOutcome::Passed
        );
        assert_eq!(
            decide_run(&snapshot("completed", Some("SUCCESS"))),
            GhWaitSnapshotOutcome::Passed
        );
        assert_eq!(
            decide_run(&snapshot("completed", Some("failure"))),
            GhWaitSnapshotOutcome::Failed
        );
        assert_eq!(
            decide_run(&snapshot("completed", Some("cancelled"))),
            GhWaitSnapshotOutcome::Failed
        );
        assert_eq!(
            decide_run(&snapshot("completed", Some("skipped"))),
            GhWaitSnapshotOutcome::NoSuccess
        );
        assert_eq!(
            decide_run(&snapshot("completed", Some("neutral"))),
            GhWaitSnapshotOutcome::NoSuccess
        );
        assert_eq!(
            decide_run(&snapshot("completed", Some("NEUTRAL"))),
            GhWaitSnapshotOutcome::NoSuccess
        );
        assert_eq!(
            decide_run(&snapshot("completed", None)),
            GhWaitSnapshotOutcome::Failed
        );
    }
}
