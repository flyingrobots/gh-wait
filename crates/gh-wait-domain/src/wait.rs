//! Pure pull-request wait target validation, check deduplication, and decision
//! engine.
//!
//! This module owns the commit-pinned PR wait contract ported from
//! `packages/gh-wait/src/wait.ts`:
//!
//! - Domain validation of Wesley-parsed [`ChecksArgs`] and [`ReviewArgs`]
//! - Deduplication of superseded GitHub Actions workflow runs ([`effective_checks`])
//! - Expected check tracking ([`missing_names`], [`missing`])
//! - Merge-conflict fail-fast detection ([`is_conflicted`], [`is_blocked_by_conflict`])
//! - Terminal decision evaluation ([`decide`]) and CLI exit-code mapping ([`Outcome::exit_code`])
//!
//! Note on `flyingrobots/gh-wait#33`: that issue (grace window before returning
//! `no_success` when only fast `NEUTRAL`/`SKIPPED` checks report without
//! `--expect`) remains open upstream with no merged regression fixture; bare
//! `checks` without `--expect` therefore preserves current TypeScript parity
//! and yields [`Outcome::NoSuccess`] on a skipped/neutral-only set.

use core::fmt;
use core::time::Duration;
use gh_wait_schema::{ChecksArgs, CliArgs, GhWaitSnapshotOutcome, ReviewArgs};
use std::collections::{BTreeMap, BTreeSet};

const MAX_PR_NUMBER: u32 = 2_147_483_647;
const MIN_TIMEOUT_SECONDS: i32 = 1;
const MAX_TIMEOUT_SECONDS: i32 = 86_400;
const MAX_EXPECT_NAME_CHARS: usize = 255;

/// Validated 40-character lowercase hexadecimal Git commit SHA.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CommitSha(String);

impl CommitSha {
    /// Validates and normalizes a 40-character ASCII hexadecimal SHA.
    ///
    /// # Errors
    ///
    /// Returns [`TargetValidationError::InvalidHeadSha`] when `raw` is not
    /// exactly 40 ASCII hex digits.
    pub fn parse(raw: &str) -> Result<Self, TargetValidationError> {
        if raw.len() == 40 && raw.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            Ok(Self(raw.to_ascii_lowercase()))
        } else {
            Err(TargetValidationError::InvalidHeadSha)
        }
    }

    /// Borrows the normalized lowercase SHA string.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for CommitSha {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Validated wait timeout in seconds (`1..=86_400`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TimeoutSeconds(u32);

impl TimeoutSeconds {
    /// Validates an integer timeout in seconds within `1..=86_400`.
    ///
    /// # Errors
    ///
    /// Returns [`TargetValidationError::InvalidTimeout`] when `seconds` is
    /// outside `1..=86_400`.
    pub fn try_from_i32(seconds: i32) -> Result<Self, TargetValidationError> {
        if (MIN_TIMEOUT_SECONDS..=MAX_TIMEOUT_SECONDS).contains(&seconds) {
            let secs = u32::try_from(seconds).map_err(|_| TargetValidationError::InvalidTimeout)?;
            Ok(Self(secs))
        } else {
            Err(TargetValidationError::InvalidTimeout)
        }
    }

    /// Returns the validated timeout in seconds.
    pub const fn as_secs(self) -> u32 {
        self.0
    }

    /// Returns the validated timeout as a [`Duration`].
    pub fn as_duration(self) -> Duration {
        Duration::from_secs(u64::from(self.0))
    }
}

/// Validated lowercased GitHub reviewer login (with optional `[bot]` suffix).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ReviewerLogin(String);

impl ReviewerLogin {
    /// Validates and lowercases a GitHub login matching
    /// `^[a-zA-Z0-9][a-zA-Z0-9-]*(?:\[bot\])?$`.
    ///
    /// # Errors
    ///
    /// Returns [`TargetValidationError::InvalidReviewerLogin`] if `raw` does
    /// not match the login grammar.
    pub fn parse(raw: &str) -> Result<Self, TargetValidationError> {
        let base = strip_bot_suffix_ascii_case(raw).unwrap_or(raw);
        let Some((&first, rest)) = base.as_bytes().split_first() else {
            return Err(TargetValidationError::InvalidReviewerLogin);
        };
        if !first.is_ascii_alphanumeric()
            || !rest
                .iter()
                .all(|&byte| byte.is_ascii_alphanumeric() || byte == b'-')
        {
            return Err(TargetValidationError::InvalidReviewerLogin);
        }
        Ok(Self(raw.to_ascii_lowercase()))
    }

    /// Borrows the normalized lowercase reviewer login.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for ReviewerLogin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Validation failure when constructing a [`PrTarget`] from CLI arguments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TargetValidationError {
    /// Command is not a pull-request wait command (`checks` or `review`).
    UnsupportedCommand(&'static str),
    /// Pull request URL is not a canonical `https://github.com/OWNER/REPO/pull/NUMBER`.
    InvalidPullRequestUrl,
    /// Commit SHA is not 40 hexadecimal characters.
    InvalidHeadSha,
    /// Timeout is outside `1..=86_400` seconds.
    InvalidTimeout,
    /// Reviewer login is empty or contains disallowed characters.
    InvalidReviewerLogin,
    /// An `--expect` name is empty, duplicated, over 255 chars, space-padded,
    /// flag-like (`--...`), or contains a Unicode control character.
    InvalidExpectedCheckName,
}

impl fmt::Display for TargetValidationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnsupportedCommand(cmd) => {
                write!(f, "command `{cmd}` is not a pull-request wait command")
            }
            Self::InvalidPullRequestUrl => {
                f.write_str("expected https://github.com/OWNER/REPO/pull/NUMBER")
            }
            Self::InvalidHeadSha => f.write_str("give --head with the full 40-hex commit SHA"),
            Self::InvalidTimeout => f.write_str("timeout must be 1 to 86400 seconds"),
            Self::InvalidReviewerLogin => {
                f.write_str("reviewer login must start with a letter or digit and may end in [bot]")
            }
            Self::InvalidExpectedCheckName => f.write_str(
                "give each --expect check name once: one line, no surrounding spaces, not a flag",
            ),
        }
    }
}

impl std::error::Error for TargetValidationError {}

/// Mode of a pull-request wait: either check-set observation or one reviewer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PrWaitMode {
    /// Wait for all checks, plus every named check in `expect` to report.
    Checks {
        /// Deduplicated expected check names that must report before deciding.
        expect: Vec<String>,
    },
    /// Wait for a qualifying submitted review from `by` on the pinned revision.
    Review {
        /// Normalized lowercase GitHub login of the required reviewer.
        by: ReviewerLogin,
    },
}

/// Validated pull-request wait target pinned to one commit SHA.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrTarget {
    url: String,
    repo: String,
    number: u32,
    head: CommitSha,
    timeout: TimeoutSeconds,
    mode: PrWaitMode,
}

impl PrTarget {
    /// Validates [`ChecksArgs`] emitted by Wesley CLI into a [`PrTarget`].
    ///
    /// # Errors
    ///
    /// Returns a [`TargetValidationError`] if the URL, commit SHA, timeout, or
    /// any `--expect` check name violates the waiter contract.
    pub fn from_checks_args(args: &ChecksArgs) -> Result<Self, TargetValidationError> {
        let (repo, number) = parse_pr_url(&args.url)?;
        let head = CommitSha::parse(&args.head)?;
        let timeout = TimeoutSeconds::try_from_i32(args.timeout)?;
        let expect = validate_expected_names(args.expect.as_deref().unwrap_or(&[]))?;
        Ok(Self {
            url: args.url.clone(),
            repo,
            number,
            head,
            timeout,
            mode: PrWaitMode::Checks { expect },
        })
    }

    /// Validates [`ReviewArgs`] emitted by Wesley CLI into a [`PrTarget`].
    ///
    /// # Errors
    ///
    /// Returns a [`TargetValidationError`] if the URL, commit SHA, timeout, or
    /// reviewer login violates the waiter contract.
    pub fn from_review_args(args: &ReviewArgs) -> Result<Self, TargetValidationError> {
        let (repo, number) = parse_pr_url(&args.url)?;
        let head = CommitSha::parse(&args.head)?;
        let timeout = TimeoutSeconds::try_from_i32(args.timeout)?;
        let by = ReviewerLogin::parse(&args.by)?;
        Ok(Self {
            url: args.url.clone(),
            repo,
            number,
            head,
            timeout,
            mode: PrWaitMode::Review { by },
        })
    }

    /// Validates a Wesley [`CliArgs`] invocation when it is `checks` or `review`.
    ///
    /// # Errors
    ///
    /// Returns [`TargetValidationError::UnsupportedCommand`] for non-PR
    /// commands, or the corresponding validation error for invalid fields.
    pub fn from_cli_args(args: &CliArgs) -> Result<Self, TargetValidationError> {
        match args {
            CliArgs::Checks(checks) => Self::from_checks_args(checks),
            CliArgs::Review(review) => Self::from_review_args(review),
            other => Err(TargetValidationError::UnsupportedCommand(
                other.command_id(),
            )),
        }
    }

    /// Canonical pull-request URL.
    pub fn url(&self) -> &str {
        &self.url
    }

    /// Repository identifier (`OWNER/REPO`).
    pub fn repo(&self) -> &str {
        &self.repo
    }

    /// Pull request number (`1..=2_147_483_647`).
    pub const fn number(&self) -> u32 {
        self.number
    }

    /// Pinned commit SHA.
    pub const fn head(&self) -> &CommitSha {
        &self.head
    }

    /// Validated timeout budget.
    pub const fn timeout(&self) -> TimeoutSeconds {
        self.timeout
    }

    /// Wait mode (`Checks` or `Review`).
    pub const fn mode(&self) -> &PrWaitMode {
        &self.mode
    }

    /// Expected check names when waiting in `Checks` mode, or empty in `Review` mode.
    pub fn expect(&self) -> &[String] {
        match &self.mode {
            PrWaitMode::Checks { expect } => expect,
            PrWaitMode::Review { .. } => &[],
        }
    }

    /// Normalized reviewer login when waiting in `Review` mode.
    pub fn reviewer_login(&self) -> Option<&str> {
        match &self.mode {
            PrWaitMode::Checks { .. } => None,
            PrWaitMode::Review { by } => Some(by.as_str()),
        }
    }
}

/// Lifecycle state of a GitHub pull request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PullRequestState {
    /// Pull request is open.
    Open,
    /// Pull request closed without merging.
    Closed,
    /// Pull request merged.
    Merged,
}

/// Workflow-run identity used to detect superseded runs of the same job on one commit.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CheckSuiteIdentity {
    /// GitHub App slug (for example `"github-actions"`).
    pub app: String,
    /// Stable workflow identifier.
    pub workflow_id: String,
    /// Triggering event name (for example `"pull_request"`).
    pub event: String,
    /// Monotonic workflow run number.
    pub run_number: u64,
}

/// One observed check run or status context on a commit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Check {
    /// Check run name or status context name.
    pub name: String,
    /// Normalized check state (`PENDING`, `SUCCESS`, `SKIPPED`, `NEUTRAL`, `FAILURE`, ...).
    pub state: String,
    /// Optional ISO-8601 start timestamp used for ETA estimation.
    pub started_at: Option<String>,
    /// Optional workflow-run identity for supersession deduplication.
    pub suite: Option<CheckSuiteIdentity>,
}

/// One observed pull-request review on a commit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Review {
    /// Commit SHA the review was submitted against.
    pub head: String,
    /// Reviewer GitHub login.
    pub login: String,
    /// Review state (`APPROVED`, `COMMENTED`, `CHANGES_REQUESTED`, `PENDING`, `DISMISSED`).
    pub state: String,
}

/// Point-in-time pull request observation evaluated by [`decide`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrSnapshot {
    /// Current head commit SHA reported for the pull request.
    pub head: String,
    /// Pull request lifecycle state.
    pub state: PullRequestState,
    /// Optional GitHub `mergeStateStatus` (e.g. `"DIRTY"`, `"CLEAN"`).
    pub merge_state_status: Option<String>,
    /// Optional GitHub `mergeable` state (e.g. `"CONFLICTING"`).
    pub mergeable: Option<String>,
    /// Optional base branch name for merge-conflict remediation messages.
    pub base_ref_name: Option<String>,
    /// Observed checks on the commit.
    pub checks: Vec<Check>,
    /// Observed reviews on the pull request.
    pub reviews: Vec<Review>,
}

/// Terminal outcome of a wait command, with stable CLI exit-code mapping.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Outcome {
    /// Qualifying check set or run/tag wait succeeded.
    Passed,
    /// Qualifying submitted review was observed on the pinned revision.
    Reviewed,
    /// At least one effective check failed or was canceled.
    Failed,
    /// All checks finished with only `SKIPPED` or `NEUTRAL` conclusions.
    NoSuccess,
    /// Pull request head moved to a different commit.
    Superseded,
    /// Pull request closed or merged before the condition settled.
    Closed,
    /// Wait deadline elapsed without a qualifying result.
    Timeout,
    /// Event stream ended and the final read still showed pending work.
    Disconnected,
    /// GitHub observation failed or merge conflicts blocked CI registration.
    Unavailable,
    /// Process was interrupted by signal (`SIGINT`/`SIGTERM`).
    Interrupted,
}

impl Outcome {
    /// Maps this terminal outcome to the CLI exit status defined in Table 3 of
    /// `docs/topics/waiter/README.md`.
    pub const fn exit_code(self) -> u8 {
        match self {
            Self::Passed | Self::Reviewed => 0,
            Self::Failed | Self::NoSuccess => 1,
            Self::Unavailable => 2,
            Self::Superseded => 5,
            Self::Closed => 6,
            Self::Timeout => 8,
            Self::Disconnected => 9,
            Self::Interrupted => 130,
        }
    }

    /// Maps this terminal outcome to its wire-level [`GhWaitSnapshotOutcome`].
    pub const fn as_snapshot_outcome(self) -> GhWaitSnapshotOutcome {
        match self {
            Self::Passed => GhWaitSnapshotOutcome::Passed,
            Self::Reviewed => GhWaitSnapshotOutcome::Reviewed,
            Self::Failed => GhWaitSnapshotOutcome::Failed,
            Self::NoSuccess => GhWaitSnapshotOutcome::NoSuccess,
            Self::Superseded => GhWaitSnapshotOutcome::Superseded,
            Self::Closed => GhWaitSnapshotOutcome::Closed,
            Self::Timeout => GhWaitSnapshotOutcome::Timeout,
            Self::Disconnected => GhWaitSnapshotOutcome::Disconnected,
            Self::Unavailable => GhWaitSnapshotOutcome::Unavailable,
            Self::Interrupted => GhWaitSnapshotOutcome::Interrupted,
        }
    }
}

/// Result of evaluating a [`PrSnapshot`] against a [`PrTarget`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Decision {
    /// Condition is not yet settled; continue waiting.
    Waiting,
    /// Condition has reached a terminal [`Outcome`].
    Terminal(Outcome),
}

impl Decision {
    /// Maps this decision to its wire-level [`GhWaitSnapshotOutcome`].
    pub const fn as_snapshot_outcome(self) -> GhWaitSnapshotOutcome {
        match self {
            Self::Waiting => GhWaitSnapshotOutcome::Waiting,
            Self::Terminal(outcome) => outcome.as_snapshot_outcome(),
        }
    }
}

/// Expected check names that have not yet reported on the pinned revision.
pub fn missing_names<'a>(target: &'a PrTarget, snapshot: &PrSnapshot) -> Vec<&'a str> {
    let reported: BTreeSet<&str> = snapshot
        .checks
        .iter()
        .map(|check| check.name.as_str())
        .collect();
    target
        .expect()
        .iter()
        .map(String::as_str)
        .filter(|name| !reported.contains(*name))
        .collect()
}

/// Count of expected check names that have not yet reported on the revision.
pub fn missing(target: &PrTarget, snapshot: &PrSnapshot) -> usize {
    missing_names(target, snapshot).len()
}

/// Keeps only the highest `run_number` for each `(app, workflow_id, event, name)`
/// Actions job group, preserving every entry when a group has duplicate job
/// names within the same run or lacks workflow-suite identity.
pub fn effective_checks(checks: &[Check]) -> Vec<Check> {
    struct SuiteGroup {
        latest: u64,
        runs: BTreeSet<u64>,
        ambiguous: bool,
    }

    let mut groups: BTreeMap<(&str, &str, &str, &str), SuiteGroup> = BTreeMap::new();
    for check in checks {
        let Some(suite) = check.suite.as_ref() else {
            continue;
        };
        let key = (
            suite.app.as_str(),
            suite.workflow_id.as_str(),
            suite.event.as_str(),
            check.name.as_str(),
        );
        if let Some(group) = groups.get_mut(&key) {
            if !group.runs.insert(suite.run_number) {
                group.ambiguous = true;
            }
            group.latest = group.latest.max(suite.run_number);
        } else {
            let mut runs = BTreeSet::new();
            runs.insert(suite.run_number);
            groups.insert(
                key,
                SuiteGroup {
                    latest: suite.run_number,
                    runs,
                    ambiguous: false,
                },
            );
        }
    }

    checks
        .iter()
        .filter(|check| {
            let Some(suite) = check.suite.as_ref() else {
                return true;
            };
            let key = (
                suite.app.as_str(),
                suite.workflow_id.as_str(),
                suite.event.as_str(),
                check.name.as_str(),
            );
            groups
                .get(&key)
                .is_none_or(|group| group.ambiguous || suite.run_number == group.latest)
        })
        .cloned()
        .collect()
}

/// Reports whether GitHub indicates the pull request has merge conflicts.
pub fn is_conflicted(snapshot: &PrSnapshot) -> bool {
    snapshot.merge_state_status.as_deref() == Some("DIRTY")
        || snapshot.mergeable.as_deref() == Some("CONFLICTING")
}

/// Reports whether a `checks` wait is blocked by merge conflicts with no
/// pending checks running on the pinned revision.
pub fn is_blocked_by_conflict(target: &PrTarget, snapshot: &PrSnapshot) -> bool {
    if matches!(target.mode(), PrWaitMode::Review { .. }) {
        return false;
    }
    if snapshot.head != target.head().as_str() || snapshot.state != PullRequestState::Open {
        return false;
    }
    if !is_conflicted(snapshot) {
        return false;
    }
    !effective_checks(&snapshot.checks)
        .iter()
        .any(|check| check.state == "PENDING")
}

/// Evaluates one [`PrSnapshot`] against a pinned [`PrTarget`].
///
/// The revision check runs before the pull-request open check, matching Table 3
/// of `docs/topics/waiter/README.md`.
pub fn decide(target: &PrTarget, snapshot: &PrSnapshot) -> Decision {
    if snapshot.head != target.head().as_str() {
        return Decision::Terminal(Outcome::Superseded);
    }
    if snapshot.state != PullRequestState::Open {
        return Decision::Terminal(Outcome::Closed);
    }
    match target.mode() {
        PrWaitMode::Review { by } => decide_review(by, snapshot),
        PrWaitMode::Checks { .. } => decide_checks(target, snapshot),
    }
}

fn decide_review(by: &ReviewerLogin, snapshot: &PrSnapshot) -> Decision {
    let matched = snapshot.reviews.iter().any(|review| {
        review.login.eq_ignore_ascii_case(by.as_str())
            && review.head == snapshot.head
            && matches!(
                review.state.as_str(),
                "APPROVED" | "COMMENTED" | "CHANGES_REQUESTED"
            )
    });
    if matched {
        Decision::Terminal(Outcome::Reviewed)
    } else {
        Decision::Waiting
    }
}

fn decide_checks(target: &PrTarget, snapshot: &PrSnapshot) -> Decision {
    let effective = effective_checks(&snapshot.checks);
    let has_pending = effective.iter().any(|check| check.state == "PENDING");
    if missing(target, snapshot) > 0 {
        return if is_conflicted(snapshot) && !has_pending {
            Decision::Terminal(Outcome::Unavailable)
        } else {
            Decision::Waiting
        };
    }
    if effective.is_empty() {
        return if is_conflicted(snapshot) {
            Decision::Terminal(Outcome::Unavailable)
        } else {
            Decision::Waiting
        };
    }
    if has_pending {
        return Decision::Waiting;
    }
    if effective
        .iter()
        .any(|check| !matches!(check.state.as_str(), "SUCCESS" | "SKIPPED" | "NEUTRAL"))
    {
        return Decision::Terminal(Outcome::Failed);
    }
    if effective.iter().any(|check| check.state == "SUCCESS") {
        Decision::Terminal(Outcome::Passed)
    } else {
        Decision::Terminal(Outcome::NoSuccess)
    }
}

fn is_repo_segment_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b'-')
}

fn parse_pr_url(url: &str) -> Result<(String, u32), TargetValidationError> {
    let rest = url
        .strip_prefix("https://github.com/")
        .ok_or(TargetValidationError::InvalidPullRequestUrl)?;
    let mut parts = rest.split('/');
    let owner = parts
        .next()
        .ok_or(TargetValidationError::InvalidPullRequestUrl)?;
    let name = parts
        .next()
        .ok_or(TargetValidationError::InvalidPullRequestUrl)?;
    let pull = parts
        .next()
        .ok_or(TargetValidationError::InvalidPullRequestUrl)?;
    let number_str = parts
        .next()
        .ok_or(TargetValidationError::InvalidPullRequestUrl)?;
    if parts.next().is_some() || pull != "pull" {
        return Err(TargetValidationError::InvalidPullRequestUrl);
    }
    if owner.is_empty()
        || name.is_empty()
        || !owner.bytes().all(is_repo_segment_byte)
        || !name.bytes().all(is_repo_segment_byte)
    {
        return Err(TargetValidationError::InvalidPullRequestUrl);
    }
    let Some((&first_digit, rest_digits)) = number_str.as_bytes().split_first() else {
        return Err(TargetValidationError::InvalidPullRequestUrl);
    };
    if !matches!(first_digit, b'1'..=b'9') || !rest_digits.iter().all(u8::is_ascii_digit) {
        return Err(TargetValidationError::InvalidPullRequestUrl);
    }
    let number = number_str
        .parse::<u32>()
        .map_err(|_| TargetValidationError::InvalidPullRequestUrl)?;
    if number > MAX_PR_NUMBER {
        return Err(TargetValidationError::InvalidPullRequestUrl);
    }
    Ok((format!("{owner}/{name}"), number))
}

fn strip_bot_suffix_ascii_case(raw: &str) -> Option<&str> {
    let split_idx = raw.len().checked_sub(5)?;
    let tail = raw.get(split_idx..)?;
    if tail.eq_ignore_ascii_case("[bot]") {
        raw.get(..split_idx)
    } else {
        None
    }
}

fn is_ecmascript_whitespace(ch: char) -> bool {
    (ch.is_whitespace() && ch != '\u{0085}') || ch == '\u{feff}'
}

fn validate_expected_names(raw_names: &[String]) -> Result<Vec<String>, TargetValidationError> {
    let mut seen = BTreeSet::new();
    let mut validated = Vec::with_capacity(raw_names.len());
    for value in raw_names {
        let char_count = value.chars().count();
        let has_surrounding_ws = value.chars().next().is_some_and(is_ecmascript_whitespace)
            || value
                .chars()
                .next_back()
                .is_some_and(is_ecmascript_whitespace);
        if char_count == 0
            || char_count > MAX_EXPECT_NAME_CHARS
            || value.chars().any(char::is_control)
            || has_surrounding_ws
            || value.starts_with("--")
            || !seen.insert(value.as_str())
        {
            return Err(TargetValidationError::InvalidExpectedCheckName);
        }
        validated.push(value.clone());
    }
    Ok(validated)
}
