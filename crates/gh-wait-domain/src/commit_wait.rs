//! Pure target validation and decision rules for `gh-wait commit`.
//!
//! This module owns validating Wesley-parsed [`CommitArgs`] into a
//! [`CommitTarget`] and mapping a slice of [`CommitCheck`] records to a
//! [`GhWaitSnapshotOutcome`].

use std::fmt;
use std::time::Duration;

use gh_wait_schema::{CommitArgs, GhWaitSnapshotOutcome};

use crate::poll_validation::{
    GITHUB_ORIGIN_PREFIX, MAX_INTERVAL_SECS, MAX_TIMEOUT_SECS, MIN_INTERVAL_SECS, MIN_TIMEOUT_SECS,
    parse_repo_or_github_url, validate_interval, validate_timeout,
};

const SHA_HEX_LEN: usize = 40;

/// Typed validation error returned when constructing a [`CommitTarget`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum CommitValidationError {
    /// Repository did not match `OWNER/REPO` or `https://github.com/OWNER/REPO`.
    InvalidRepository {
        /// The rejected repository input.
        repo: String,
    },
    /// Commit SHA was not 40 ASCII hexadecimal characters.
    InvalidSha {
        /// The rejected SHA input.
        sha: String,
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

impl fmt::Display for CommitValidationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidRepository { repo } => write!(
                f,
                "invalid repository `{repo}`: expected OWNER/REPO or https://github.com/OWNER/REPO"
            ),
            Self::InvalidSha { sha } => write!(
                f,
                "invalid commit SHA `{sha}`: expected {SHA_HEX_LEN} hexadecimal characters"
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

impl std::error::Error for CommitValidationError {}

/// Validated target for `gh-wait commit`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitTarget {
    url: String,
    repo: String,
    owner: String,
    name: String,
    sha: String,
    timeout: Duration,
    interval: Duration,
}

impl CommitTarget {
    /// Validates Wesley-parsed [`CommitArgs`] into a [`CommitTarget`].
    ///
    /// Accepts either `OWNER/REPO` or `https://github.com/OWNER/REPO`,
    /// rejects `.` and `..` path traversal segments, normalizes the 40-hex
    /// commit SHA to lowercase, and enforces `timeout` in `1..=86400` and
    /// `interval` in `5..=300`.
    ///
    /// # Errors
    ///
    /// Returns a [`CommitValidationError`] describing the first failed
    /// invariant.
    ///
    /// # Example
    ///
    /// ```
    /// use std::time::Duration;
    /// use gh_wait_domain::CommitTarget;
    /// use gh_wait_schema::CommitArgs;
    ///
    /// let args = CommitArgs {
    ///     repo: "https://github.com/flyingrobots/gh-wait".to_owned(),
    ///     sha: "A".repeat(40),
    ///     timeout: 1800,
    ///     interval: 30,
    /// };
    /// let target = CommitTarget::from_args(&args).expect("valid commit target");
    /// assert_eq!(target.repo(), "flyingrobots/gh-wait");
    /// assert_eq!(target.sha(), "a".repeat(40));
    /// assert_eq!(target.timeout(), Duration::from_secs(1800));
    /// assert_eq!(target.interval(), Duration::from_secs(30));
    /// ```
    pub fn from_args(args: &CommitArgs) -> Result<Self, CommitValidationError> {
        Self::parse(&args.repo, &args.sha, args.timeout, args.interval)
    }

    /// Validates raw commit target fields into a [`CommitTarget`].
    ///
    /// # Errors
    ///
    /// Returns a [`CommitValidationError`] describing the first failed
    /// invariant.
    pub fn parse(
        repo: &str,
        sha: &str,
        timeout: i32,
        interval: i32,
    ) -> Result<Self, CommitValidationError> {
        let Some((owner, name)) = parse_repo_or_github_url(repo) else {
            return Err(CommitValidationError::InvalidRepository {
                repo: repo.to_owned(),
            });
        };
        if sha.len() != SHA_HEX_LEN || !sha.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(CommitValidationError::InvalidSha {
                sha: sha.to_owned(),
            });
        }
        let timeout =
            validate_timeout(timeout).ok_or(CommitValidationError::InvalidTimeout { timeout })?;
        let interval = validate_interval(interval)
            .ok_or(CommitValidationError::InvalidInterval { interval })?;

        let canonical_repo = format!("{owner}/{name}");
        Ok(Self {
            url: format!("{GITHUB_ORIGIN_PREFIX}{canonical_repo}"),
            repo: canonical_repo,
            owner: owner.to_owned(),
            name: name.to_owned(),
            sha: sha.to_ascii_lowercase(),
            timeout,
            interval,
        })
    }

    /// Returns the canonical repository URL (`https://github.com/OWNER/REPO`).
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

    /// Returns the normalized lowercase 40-hexadecimal commit SHA.
    pub fn sha(&self) -> &str {
        &self.sha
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

/// One observed GitHub check-run on a commit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitCheck {
    /// Display name of the check-run.
    pub name: String,
    /// Lifecycle status (for example `"queued"`, `"in_progress"`, or `"completed"`).
    pub status: String,
    /// Conclusion when completed, or `None` while pending.
    pub conclusion: Option<String>,
}

/// One observed snapshot of a commit's check-runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitSnapshot {
    /// All check-runs observed for the commit SHA.
    pub checks: Vec<CommitCheck>,
}

/// Maps a commit's check-runs to its wait outcome.
///
/// An empty slice or any check whose status is not `"completed"` stays
/// [`GhWaitSnapshotOutcome::Waiting`]. Once every check is completed, any
/// conclusion other than `"success"`, `"skipped"`, or `"neutral"` (ASCII
/// case-insensitive) yields [`GhWaitSnapshotOutcome::Failed`]; otherwise at
/// least one `"success"` yields [`GhWaitSnapshotOutcome::Passed`] and an
/// all-skipped/neutral set yields [`GhWaitSnapshotOutcome::NoSuccess`].
pub fn decide_commit(checks: &[CommitCheck]) -> GhWaitSnapshotOutcome {
    if checks.is_empty() || checks.iter().any(|check| check.status != "completed") {
        return GhWaitSnapshotOutcome::Waiting;
    }

    let mut saw_success = false;
    for check in checks {
        match check.conclusion.as_deref() {
            Some(conclusion) if conclusion.eq_ignore_ascii_case("success") => {
                saw_success = true;
            }
            Some(conclusion)
                if conclusion.eq_ignore_ascii_case("skipped")
                    || conclusion.eq_ignore_ascii_case("neutral") => {}
            _ => return GhWaitSnapshotOutcome::Failed,
        }
    }

    if saw_success {
        GhWaitSnapshotOutcome::Passed
    } else {
        GhWaitSnapshotOutcome::NoSuccess
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const REPO: &str = "flyingrobots/gh-wait";
    const REPO_URL: &str = "https://github.com/flyingrobots/gh-wait";

    fn commit_args(repo: &str, sha: &str, timeout: i32, interval: i32) -> CommitArgs {
        CommitArgs {
            repo: repo.to_owned(),
            sha: sha.to_owned(),
            timeout,
            interval,
        }
    }

    fn check(name: &str, status: &str, conclusion: Option<&str>) -> CommitCheck {
        CommitCheck {
            name: name.to_owned(),
            status: status.to_owned(),
            conclusion: conclusion.map(str::to_owned),
        }
    }

    #[test]
    fn from_args_accepts_owner_repo_and_lowercases_sha() {
        // Oracle: tests/commit_waiter.test.ts "parses OWNER/REPO and URL forms with defaults and lowercases SHA"
        let upper_sha = "A".repeat(40);
        let lower_sha = "a".repeat(40);

        let target = CommitTarget::from_args(&commit_args(REPO, &upper_sha, 1800, 30))
            .expect("valid OWNER/REPO args must succeed");
        assert_eq!(target.url(), REPO_URL);
        assert_eq!(target.repo(), REPO);
        assert_eq!(target.owner(), "flyingrobots");
        assert_eq!(target.name(), "gh-wait");
        assert_eq!(target.sha(), lower_sha);
        assert_eq!(target.timeout(), Duration::from_mins(30));
        assert_eq!(target.interval(), Duration::from_secs(30));
    }

    #[test]
    fn from_args_accepts_github_url_and_custom_bounds() {
        let lower_sha = "0123456789abcdef0123456789abcdef01234567";
        let target = CommitTarget::from_args(&commit_args(REPO_URL, lower_sha, 120, 10))
            .expect("valid GitHub URL must succeed");
        assert_eq!(target.url(), REPO_URL);
        assert_eq!(target.repo(), REPO);
        assert_eq!(target.owner(), "flyingrobots");
        assert_eq!(target.name(), "gh-wait");
        assert_eq!(target.sha(), lower_sha);
        assert_eq!(target.timeout(), Duration::from_secs(120));
        assert_eq!(target.interval(), Duration::from_secs(10));

        let min_target = CommitTarget::from_args(&commit_args(REPO, lower_sha, 1, 5))
            .expect("minimum bounds must succeed");
        assert_eq!(min_target.timeout(), Duration::from_secs(1));
        assert_eq!(min_target.interval(), Duration::from_secs(5));

        let max_target = CommitTarget::from_args(&commit_args(REPO, lower_sha, 86_400, 300))
            .expect("maximum bounds must succeed");
        assert_eq!(max_target.timeout(), Duration::from_hours(24));
        assert_eq!(max_target.interval(), Duration::from_secs(300));
    }

    #[test]
    fn from_args_rejects_invalid_repositories_and_path_traversal() {
        // Oracle: tests/commit_waiter.test.ts + flyingrobots/gh-wait#44 test plan
        let valid_sha = "a".repeat(40);
        for bad_repo in [
            "",
            "not-a-repo",
            "https://github.com/flyingrobots/gh-wait/pull/1",
            "https://github.com/flyingrobots/gh-wait/",
            "http://github.com/flyingrobots/gh-wait",
            "https://example.com/flyingrobots/gh-wait",
            "./gh-wait",
            "../gh-wait",
            "flyingrobots/.",
            "flyingrobots/..",
            "https://github.com/./gh-wait",
            "https://github.com/flyingrobots/..",
            "flyingrobots/gh wait",
        ] {
            let err = CommitTarget::from_args(&commit_args(bad_repo, &valid_sha, 1800, 30))
                .expect_err("invalid repository must be rejected");
            assert_eq!(
                err,
                CommitValidationError::InvalidRepository {
                    repo: bad_repo.to_owned(),
                },
                "expected InvalidRepository for {bad_repo:?}"
            );
        }
    }

    #[test]
    fn from_args_rejects_invalid_shas() {
        let too_short = "a".repeat(39);
        let too_long = "a".repeat(41);
        let non_hex = format!("{}g", "a".repeat(39));
        for bad_sha in ["", "abc123", &too_short, &too_long, &non_hex] {
            let err = CommitTarget::from_args(&commit_args(REPO, bad_sha, 1800, 30))
                .expect_err("invalid SHA must be rejected");
            assert_eq!(
                err,
                CommitValidationError::InvalidSha {
                    sha: bad_sha.to_owned(),
                }
            );
        }
    }

    #[test]
    fn from_args_rejects_out_of_range_timeout_and_interval() {
        let valid_sha = "a".repeat(40);
        for bad_timeout in [-1, 0, 86_401] {
            let err = CommitTarget::from_args(&commit_args(REPO, &valid_sha, bad_timeout, 30))
                .expect_err("invalid timeout must be rejected");
            assert_eq!(
                err,
                CommitValidationError::InvalidTimeout {
                    timeout: bad_timeout,
                }
            );
        }
        for bad_interval in [-1, 0, 1, 4, 301] {
            let err = CommitTarget::from_args(&commit_args(REPO, &valid_sha, 1800, bad_interval))
                .expect_err("invalid interval must be rejected");
            assert_eq!(
                err,
                CommitValidationError::InvalidInterval {
                    interval: bad_interval,
                }
            );
        }
    }

    #[test]
    fn decide_commit_maps_check_run_sets_accurately() {
        // Oracle: tests/commit_waiter.test.ts "maps commit check-run sets accurately"
        assert_eq!(decide_commit(&[]), GhWaitSnapshotOutcome::Waiting);
        assert_eq!(
            decide_commit(&[check("test", "in_progress", None)]),
            GhWaitSnapshotOutcome::Waiting
        );
        assert_eq!(
            decide_commit(&[
                check("test", "in_progress", None),
                check("build", "completed", Some("failure")),
            ]),
            GhWaitSnapshotOutcome::Waiting
        );
        assert_eq!(
            decide_commit(&[
                check("test", "completed", Some("success")),
                check("lint", "completed", Some("skipped")),
                check("info", "completed", Some("neutral")),
            ]),
            GhWaitSnapshotOutcome::Passed
        );
        assert_eq!(
            decide_commit(&[
                check("lint", "completed", Some("skipped")),
                check("info", "completed", Some("neutral")),
            ]),
            GhWaitSnapshotOutcome::NoSuccess
        );
        assert_eq!(
            decide_commit(&[
                check("test", "completed", Some("success")),
                check("build", "completed", Some("failure")),
            ]),
            GhWaitSnapshotOutcome::Failed
        );
        assert_eq!(
            decide_commit(&[check("build", "completed", Some("cancelled"))]),
            GhWaitSnapshotOutcome::Failed
        );
        assert_eq!(
            decide_commit(&[check("build", "completed", None)]),
            GhWaitSnapshotOutcome::Failed
        );
    }
}
