//! Pure target validation and decision rules for `gh-wait tag`.
//!
//! This module owns validating Wesley-parsed [`TagArgs`] into a [`TagTarget`]
//! and mapping an optional [`TagSnapshot`] to a [`GhWaitSnapshotOutcome`].

use std::fmt;
use std::time::Duration;

use gh_wait_schema::{GhWaitSnapshotOutcome, TagArgs};

use crate::poll_validation::{
    GITHUB_ORIGIN_PREFIX, MAX_INTERVAL_SECS, MAX_TIMEOUT_SECS, MIN_INTERVAL_SECS, MIN_TIMEOUT_SECS,
    parse_owner_repo, validate_interval, validate_timeout,
};

/// Typed validation error returned when constructing a [`TagTarget`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum TagValidationError {
    /// Repository did not match `OWNER/REPO`.
    InvalidRepository {
        /// The rejected repository input.
        repo: String,
    },
    /// Tag name was empty, contained whitespace, or started with `--`.
    InvalidTag {
        /// The rejected tag input.
        tag: String,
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

impl fmt::Display for TagValidationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidRepository { repo } => {
                write!(f, "invalid repository `{repo}`: expected OWNER/REPO")
            }
            Self::InvalidTag { tag } => write!(
                f,
                "invalid tag `{tag}`: must be a non-empty ref name without whitespace and not start with `--`"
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

impl std::error::Error for TagValidationError {}

/// Validated target for `gh-wait tag`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TagTarget {
    repo: String,
    owner: String,
    name: String,
    tag: String,
    url: String,
    timeout: Duration,
    interval: Duration,
}

impl TagTarget {
    /// Validates Wesley-parsed [`TagArgs`] into a [`TagTarget`].
    ///
    /// Enforces a strict `OWNER/REPO` slug (rejecting `.` and `..` path
    /// traversal segments), a non-empty tag without whitespace or a leading
    /// `--` flag prefix, `timeout` in `1..=86400`, and `interval` in `5..=300`.
    ///
    /// # Errors
    ///
    /// Returns a [`TagValidationError`] describing the first failed invariant.
    ///
    /// # Example
    ///
    /// ```
    /// use std::time::Duration;
    /// use gh_wait_domain::TagTarget;
    /// use gh_wait_schema::TagArgs;
    ///
    /// let args = TagArgs {
    ///     repo: "flyingrobots/gh-wait".to_owned(),
    ///     tag: "v1.2.3".to_owned(),
    ///     timeout: 1800,
    ///     interval: 30,
    /// };
    /// let target = TagTarget::from_args(&args).expect("valid tag target");
    /// assert_eq!(target.url(), "https://github.com/flyingrobots/gh-wait/releases/tag/v1.2.3");
    /// assert_eq!(target.timeout(), Duration::from_secs(1800));
    /// assert_eq!(target.interval(), Duration::from_secs(30));
    /// ```
    pub fn from_args(args: &TagArgs) -> Result<Self, TagValidationError> {
        Self::parse(&args.repo, &args.tag, args.timeout, args.interval)
    }

    /// Validates raw tag target fields into a [`TagTarget`].
    ///
    /// # Errors
    ///
    /// Returns a [`TagValidationError`] describing the first failed invariant.
    pub fn parse(
        repo: &str,
        tag: &str,
        timeout: i32,
        interval: i32,
    ) -> Result<Self, TagValidationError> {
        let Some((owner, name)) = parse_owner_repo(repo) else {
            return Err(TagValidationError::InvalidRepository {
                repo: repo.to_owned(),
            });
        };
        if tag.is_empty() || tag.chars().any(is_ecmascript_whitespace) || tag.starts_with("--") {
            return Err(TagValidationError::InvalidTag {
                tag: tag.to_owned(),
            });
        }
        let timeout =
            validate_timeout(timeout).ok_or(TagValidationError::InvalidTimeout { timeout })?;
        let interval =
            validate_interval(interval).ok_or(TagValidationError::InvalidInterval { interval })?;

        let canonical_repo = format!("{owner}/{name}");
        Ok(Self {
            url: format!("{GITHUB_ORIGIN_PREFIX}{canonical_repo}/releases/tag/{tag}"),
            repo: canonical_repo,
            owner: owner.to_owned(),
            name: name.to_owned(),
            tag: tag.to_owned(),
            timeout,
            interval,
        })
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

    /// Returns the validated tag reference name.
    pub fn tag(&self) -> &str {
        &self.tag
    }

    /// Returns the canonical GitHub release tag URL.
    pub fn url(&self) -> &str {
        &self.url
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

/// One observed snapshot of a GitHub tag reference.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TagSnapshot {
    /// Target object SHA reported by GitHub for the tag ref.
    pub sha: String,
}

/// Maps an optional tag reference observation to its wait outcome.
///
/// An absent tag (`None`, e.g. HTTP 404) stays [`GhWaitSnapshotOutcome::Waiting`];
/// any observed [`TagSnapshot`] yields [`GhWaitSnapshotOutcome::Passed`].
pub fn decide_tag(snapshot: Option<&TagSnapshot>) -> GhWaitSnapshotOutcome {
    if snapshot.is_some() {
        GhWaitSnapshotOutcome::Passed
    } else {
        GhWaitSnapshotOutcome::Waiting
    }
}

fn is_ecmascript_whitespace(ch: char) -> bool {
    (ch.is_whitespace() && ch != '\u{0085}') || ch == '\u{feff}'
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tag_args(repo: &str, tag: &str, timeout: i32, interval: i32) -> TagArgs {
        TagArgs {
            repo: repo.to_owned(),
            tag: tag.to_owned(),
            timeout,
            interval,
        }
    }

    #[test]
    fn from_args_accepts_valid_owner_repo_and_tag() {
        // Oracle: tests/tag_waiter.test.ts "parses valid OWNER/REPO and tag with defaults and explicit options"
        let default_target =
            TagTarget::from_args(&tag_args("flyingrobots/gh-wait", "v1.2.3", 1800, 30))
                .expect("valid tag target must succeed");
        assert_eq!(default_target.repo(), "flyingrobots/gh-wait");
        assert_eq!(default_target.owner(), "flyingrobots");
        assert_eq!(default_target.name(), "gh-wait");
        assert_eq!(default_target.tag(), "v1.2.3");
        assert_eq!(
            default_target.url(),
            "https://github.com/flyingrobots/gh-wait/releases/tag/v1.2.3"
        );
        assert_eq!(default_target.timeout(), Duration::from_mins(30));
        assert_eq!(default_target.interval(), Duration::from_secs(30));

        let slashed_target =
            TagTarget::from_args(&tag_args("flyingrobots/gh-wait", "release/v2.0.0", 120, 10))
                .expect("slashed tag name must succeed");
        assert_eq!(slashed_target.tag(), "release/v2.0.0");
        assert_eq!(
            slashed_target.url(),
            "https://github.com/flyingrobots/gh-wait/releases/tag/release/v2.0.0"
        );
        assert_eq!(slashed_target.timeout(), Duration::from_secs(120));
        assert_eq!(slashed_target.interval(), Duration::from_secs(10));

        let min_target = TagTarget::from_args(&tag_args("flyingrobots/gh-wait", "v0.1.0", 1, 5))
            .expect("min bounds valid");
        assert_eq!(min_target.timeout(), Duration::from_secs(1));
        assert_eq!(min_target.interval(), Duration::from_secs(5));

        let max_target =
            TagTarget::from_args(&tag_args("flyingrobots/gh-wait", "v0.1.0", 86_400, 300))
                .expect("max bounds valid");
        assert_eq!(max_target.timeout(), Duration::from_hours(24));
        assert_eq!(max_target.interval(), Duration::from_secs(300));
    }

    #[test]
    fn from_args_rejects_invalid_repositories_and_path_traversal() {
        // Oracle: tests/tag_waiter.test.ts + flyingrobots/gh-wait#44 test plan
        for bad_repo in [
            "",
            "not-a-repo",
            "https://github.com/flyingrobots/gh-wait",
            "./gh-wait",
            "../gh-wait",
            "flyingrobots/.",
            "flyingrobots/..",
            "flyingrobots/gh-wait/extra",
        ] {
            let err = TagTarget::from_args(&tag_args(bad_repo, "v1.0.0", 1800, 30))
                .expect_err("invalid repository must be rejected");
            assert_eq!(
                err,
                TagValidationError::InvalidRepository {
                    repo: bad_repo.to_owned(),
                },
                "expected InvalidRepository for {bad_repo:?}"
            );
        }
    }

    #[test]
    fn from_args_rejects_empty_whitespace_and_flag_like_tags() {
        // Oracle: tests/tag_waiter.test.ts "rejects invalid repo, empty/whitespace tag, and bad options before calling gh"
        for bad_tag in ["", "   ", "v1 0", "v1\t0", "v1\n0", "--timeout", "--"] {
            let err = TagTarget::from_args(&tag_args("flyingrobots/gh-wait", bad_tag, 1800, 30))
                .expect_err("invalid tag must be rejected");
            assert_eq!(
                err,
                TagValidationError::InvalidTag {
                    tag: bad_tag.to_owned(),
                },
                "expected InvalidTag for {bad_tag:?}"
            );
        }
    }

    #[test]
    fn from_args_rejects_out_of_range_timeout_and_interval() {
        for bad_timeout in [-1, 0, 86_401] {
            let err =
                TagTarget::from_args(&tag_args("flyingrobots/gh-wait", "v1.0.0", bad_timeout, 30))
                    .expect_err("invalid timeout must be rejected");
            assert_eq!(
                err,
                TagValidationError::InvalidTimeout {
                    timeout: bad_timeout,
                }
            );
        }
        for bad_interval in [-1, 0, 1, 4, 301] {
            let err = TagTarget::from_args(&tag_args(
                "flyingrobots/gh-wait",
                "v1.0.0",
                1800,
                bad_interval,
            ))
            .expect_err("invalid interval must be rejected");
            assert_eq!(
                err,
                TagValidationError::InvalidInterval {
                    interval: bad_interval,
                }
            );
        }
    }

    #[test]
    fn decide_tag_waits_when_absent_and_passes_when_observed() {
        assert_eq!(decide_tag(None), GhWaitSnapshotOutcome::Waiting);
        let observed = TagSnapshot {
            sha: "a".repeat(40),
        };
        assert_eq!(decide_tag(Some(&observed)), GhWaitSnapshotOutcome::Passed);
    }

    #[test]
    fn from_args_uses_ecmascript_whitespace_semantics_for_tags() {
        assert!(TagTarget::parse("o/r", "v1\u{0085}test", 1800, 30).is_ok());
        assert!(matches!(
            TagTarget::parse("o/r", "\u{feff}v1", 1800, 30),
            Err(TagValidationError::InvalidTag { .. })
        ));
    }
}
