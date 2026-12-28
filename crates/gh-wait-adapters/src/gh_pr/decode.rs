//! Strict GraphQL boundary decoding for `gh api graphql --paginate --slurp`.
//!
//! This module owns the wire-format DTOs and validation ported from
//! `packages/gh-wait/src/github.ts`, converting raw JSON pages into validated
//! [`PrSnapshot`] domain values while rejecting GraphQL `errors`, empty pages,
//! missing PR objects, mismatched commit OIDs, `totalCount` drift (W-05), and
//! incomplete pagination.

#![deny(clippy::arithmetic_side_effects)]

use core::fmt;

use gh_wait_domain::wait::{
    Check, CheckSuiteIdentity, PrSnapshot, PrTarget, PrWaitMode, PullRequestState, Review,
};
use serde::Deserialize;
use serde_json::Value;

/// Typed error returned by [`decode_pr_pages`] at the GraphQL JSON boundary.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum DecodePrError {
    /// Wire payload was not valid JSON or did not match the expected schema.
    InvalidJson {
        /// Diagnostic description of the decode failure.
        detail: String,
    },
    /// The `--slurp` GraphQL response array was empty.
    EmptyPages,
    /// A GraphQL page carried an `errors` field.
    GraphQlErrors {
        /// Zero-based page index containing the `errors` field.
        page_index: usize,
    },
    /// A GraphQL page omitted `data`, `repository`, or `pullRequest`.
    MissingPullRequest {
        /// Zero-based page index missing the pull request object.
        page_index: usize,
    },
    /// Pull request `headRefOid` was not a 40-character lowercase hex SHA.
    InvalidHeadOid {
        /// Observed raw `headRefOid` value.
        observed: String,
    },
    /// Pull request `state` was not `OPEN`, `MERGED`, or `CLOSED`.
    InvalidPullRequestState {
        /// Observed raw `state` value.
        observed: String,
    },
    /// `commits.nodes` did not contain exactly one commit element.
    InvalidCommitNodes {
        /// Zero-based page index with an invalid `commits.nodes` count.
        page_index: usize,
        /// Observed node count.
        observed: usize,
    },
    /// Commit OID inside `commits.nodes[0]` did not match the pinned target head.
    MismatchedCommitOid {
        /// Expected pinned commit SHA.
        expected: String,
        /// Observed commit OID from GitHub.
        observed: String,
    },
    /// A multi-page response contained a page with null `statusCheckRollup`.
    MissingRollupPage {
        /// Zero-based page index missing `statusCheckRollup`.
        page_index: usize,
    },
    /// `totalCount` changed between paginated GraphQL pages (W-05).
    PageCountDrift {
        /// Total count declared on earlier pages.
        expected: usize,
        /// Conflicting total count declared on `page_index`.
        observed: usize,
        /// Zero-based page index where drift occurred.
        page_index: usize,
    },
    /// Combined node count across all pages did not equal declared `totalCount`.
    IncompletePages {
        /// Total count declared by GitHub.
        expected: usize,
        /// Total nodes decoded across all pages.
        observed: usize,
    },
}

impl fmt::Display for DecodePrError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidJson { detail } => write!(f, "invalid graphql json: {detail}"),
            Self::EmptyPages => f.write_str("graphql response contained zero pages"),
            Self::GraphQlErrors { page_index } => {
                write!(f, "graphql page {page_index} contained errors")
            }
            Self::MissingPullRequest { page_index } => {
                write!(f, "graphql page {page_index} missing pullRequest")
            }
            Self::InvalidHeadOid { observed } => {
                write!(f, "invalid pullRequest headRefOid: {observed}")
            }
            Self::InvalidPullRequestState { observed } => {
                write!(f, "invalid pullRequest state: {observed}")
            }
            Self::InvalidCommitNodes {
                page_index,
                observed,
            } => write!(
                f,
                "graphql page {page_index} expected 1 commit node, observed {observed}"
            ),
            Self::MismatchedCommitOid { expected, observed } => {
                write!(
                    f,
                    "mismatched commit oid: expected {expected}, observed {observed}"
                )
            }
            Self::MissingRollupPage { page_index } => {
                write!(
                    f,
                    "graphql page {page_index} missing statusCheckRollup in multi-page response"
                )
            }
            Self::PageCountDrift {
                expected,
                observed,
                page_index,
            } => write!(
                f,
                "page count drift on page {page_index}: expected {expected}, observed {observed}"
            ),
            Self::IncompletePages { expected, observed } => {
                write!(
                    f,
                    "incomplete graphql pages: expected {expected} items, observed {observed}"
                )
            }
        }
    }
}

impl std::error::Error for DecodePrError {}

fn deserialize_present_field<'de, D>(deserializer: D) -> Result<bool, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let _value = Value::deserialize(deserializer)?;
    Ok(true)
}

#[derive(Debug, Deserialize)]
struct RawGraphQlPage {
    #[serde(default, deserialize_with = "deserialize_present_field")]
    errors: bool,
    data: Option<RawData>,
}

#[derive(Debug, Deserialize)]
struct RawData {
    repository: Option<RawRepository>,
}

#[derive(Debug, Deserialize)]
struct RawRepository {
    #[serde(rename = "pullRequest")]
    pull_request: Option<Value>,
}

#[derive(Debug, Deserialize)]
struct RawPullRequestCommon {
    #[serde(rename = "headRefOid")]
    head_ref_oid: String,
    state: String,
    #[serde(default, rename = "mergeStateStatus")]
    merge_state_status: Option<String>,
    #[serde(default)]
    mergeable: Option<String>,
    #[serde(default, rename = "baseRefName")]
    base_ref_name: Option<String>,
}

#[derive(Debug, Deserialize)]
struct RawCommitsField {
    commits: RawCommitConnection,
}

#[derive(Debug, Deserialize)]
struct RawCommitConnection {
    nodes: Vec<RawCommitNode>,
}

#[derive(Debug, Deserialize)]
struct RawCommitNode {
    commit: RawCommit,
}

#[derive(Debug, Deserialize)]
struct RawCommit {
    oid: String,
    #[serde(rename = "statusCheckRollup")]
    status_check_rollup: Option<RawStatusCheckRollup>,
}

#[derive(Debug, Deserialize)]
struct RawStatusCheckRollup {
    contexts: RawContextsConnection,
}

#[derive(Debug, Deserialize)]
struct RawContextsConnection {
    #[serde(rename = "totalCount")]
    total_count: i64,
    nodes: Vec<RawContextNode>,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "__typename")]
enum RawContextNode {
    CheckRun {
        name: String,
        status: String,
        conclusion: Option<String>,
        #[serde(default, rename = "startedAt")]
        started_at: Option<String>,
        #[serde(default, rename = "checkSuite")]
        check_suite: Option<RawCheckSuite>,
    },
    StatusContext {
        context: String,
        state: String,
    },
}

#[derive(Debug, Deserialize)]
struct RawCheckSuite {
    #[serde(default)]
    app: Option<RawApp>,
    #[serde(default, rename = "workflowRun")]
    workflow_run: Option<RawWorkflowRun>,
}

#[derive(Debug, Deserialize)]
struct RawApp {
    slug: String,
}

#[derive(Debug, Deserialize)]
struct RawWorkflowRun {
    #[serde(rename = "runNumber")]
    run_number: i64,
    event: String,
    #[serde(default)]
    workflow: Option<RawWorkflow>,
}

#[derive(Debug, Deserialize)]
struct RawWorkflow {
    #[serde(default)]
    id: Option<String>,
}

#[derive(Debug, Deserialize)]
struct RawReviewsField {
    reviews: RawReviewsConnection,
}

#[derive(Debug, Deserialize)]
struct RawReviewsConnection {
    #[serde(rename = "totalCount")]
    total_count: i64,
    nodes: Vec<RawReviewNode>,
}

#[derive(Debug, Deserialize)]
struct RawReviewNode {
    author: Option<RawAuthor>,
    commit: Option<RawReviewCommit>,
    state: String,
}

#[derive(Debug, Deserialize)]
struct RawAuthor {
    login: String,
}

#[derive(Debug, Deserialize)]
struct RawReviewCommit {
    oid: String,
}

struct ValidatedPrPage {
    common: ValidatedCommon,
    raw: Value,
}

struct ValidatedCommon {
    head: String,
    state: PullRequestState,
    merge_state_status: Option<String>,
    mergeable: Option<String>,
    base_ref_name: Option<String>,
}

/// Decodes `--slurp` paginated `gh api graphql` output into a validated [`PrSnapshot`].
///
/// # Errors
///
/// Returns [`DecodePrError`] on malformed JSON, GraphQL `errors`, empty pages,
/// missing PR data, invalid head SHA or PR state, mismatched commit OID,
/// `totalCount` drift (W-05), or incomplete pages.
pub fn decode_pr_pages(target: &PrTarget, raw_json: &str) -> Result<PrSnapshot, DecodePrError> {
    let raw_pages: Vec<RawGraphQlPage> =
        serde_json::from_str(raw_json).map_err(|err| DecodePrError::InvalidJson {
            detail: err.to_string(),
        })?;
    if raw_pages.is_empty() {
        return Err(DecodePrError::EmptyPages);
    }

    let mut rows = Vec::with_capacity(raw_pages.len());
    for (page_index, page) in raw_pages.into_iter().enumerate() {
        rows.push(validate_page_envelope(page_index, page)?);
    }

    let first = rows.first().ok_or(DecodePrError::EmptyPages)?;
    let mut result = PrSnapshot {
        head: first.common.head.clone(),
        state: first.common.state,
        merge_state_status: first.common.merge_state_status.clone(),
        mergeable: first.common.mergeable.clone(),
        base_ref_name: first.common.base_ref_name.clone(),
        checks: Vec::new(),
        reviews: Vec::new(),
    };

    if result.head != target.head().as_str() || result.state != PullRequestState::Open {
        return Ok(result);
    }

    let page_count = rows.len();
    let mut expected_total: Option<usize> = None;

    for (page_index, row) in rows.into_iter().enumerate() {
        if row.common.head != target.head().as_str() {
            result.head = row.common.head;
            return Ok(result);
        }
        if row.common.state != PullRequestState::Open {
            result.state = row.common.state;
            return Ok(result);
        }

        match target.mode() {
            PrWaitMode::Review { .. } => {
                decode_review_page(
                    page_index,
                    row.raw,
                    &mut expected_total,
                    &mut result.reviews,
                )?;
            }
            PrWaitMode::Checks { .. } => {
                decode_checks_page(
                    target,
                    page_index,
                    page_count,
                    row.raw,
                    &mut expected_total,
                    &mut result.checks,
                )?;
            }
        }
    }

    if let Some(expected) = expected_total {
        let observed = result
            .reviews
            .len()
            .checked_add(result.checks.len())
            .ok_or(DecodePrError::InvalidJson {
                detail: "combined item count overflowed usize".to_owned(),
            })?;
        if expected != observed {
            return Err(DecodePrError::IncompletePages { expected, observed });
        }
    }

    Ok(result)
}

fn validate_page_envelope(
    page_index: usize,
    page: RawGraphQlPage,
) -> Result<ValidatedPrPage, DecodePrError> {
    if page.errors {
        return Err(DecodePrError::GraphQlErrors { page_index });
    }
    let pr_value = page
        .data
        .and_then(|data| data.repository)
        .and_then(|repo| repo.pull_request)
        .ok_or(DecodePrError::MissingPullRequest { page_index })?;
    let common_raw: RawPullRequestCommon =
        serde_json::from_value(pr_value.clone()).map_err(|err| DecodePrError::InvalidJson {
            detail: err.to_string(),
        })?;
    if !is_lowercase_sha40(&common_raw.head_ref_oid) {
        return Err(DecodePrError::InvalidHeadOid {
            observed: common_raw.head_ref_oid,
        });
    }
    let state = parse_pr_state(&common_raw.state)?;
    Ok(ValidatedPrPage {
        common: ValidatedCommon {
            head: common_raw.head_ref_oid,
            state,
            merge_state_status: non_empty(common_raw.merge_state_status),
            mergeable: non_empty(common_raw.mergeable),
            base_ref_name: non_empty(common_raw.base_ref_name),
        },
        raw: pr_value,
    })
}

fn decode_review_page(
    page_index: usize,
    raw_pr: Value,
    expected_total: &mut Option<usize>,
    out: &mut Vec<Review>,
) -> Result<(), DecodePrError> {
    let field: RawReviewsField =
        serde_json::from_value(raw_pr).map_err(|err| DecodePrError::InvalidJson {
            detail: err.to_string(),
        })?;
    let page_total = parse_total_count(field.reviews.total_count)?;
    record_total_count(expected_total, page_total, page_index)?;
    for node in field.reviews.nodes {
        out.push(Review {
            head: node.commit.map_or_else(String::new, |c| c.oid),
            login: node.author.map_or_else(String::new, |a| a.login),
            state: node.state,
        });
    }
    Ok(())
}

fn decode_checks_page(
    target: &PrTarget,
    page_index: usize,
    page_count: usize,
    raw_pr: Value,
    expected_total: &mut Option<usize>,
    out: &mut Vec<Check>,
) -> Result<(), DecodePrError> {
    let field: RawCommitsField =
        serde_json::from_value(raw_pr).map_err(|err| DecodePrError::InvalidJson {
            detail: err.to_string(),
        })?;
    if field.commits.nodes.len() != 1 {
        return Err(DecodePrError::InvalidCommitNodes {
            page_index,
            observed: field.commits.nodes.len(),
        });
    }
    let Some(commit_node) = field.commits.nodes.into_iter().next() else {
        return Err(DecodePrError::InvalidCommitNodes {
            page_index,
            observed: 0,
        });
    };
    let commit = commit_node.commit;
    if commit.oid != target.head().as_str() {
        return Err(DecodePrError::MismatchedCommitOid {
            expected: target.head().as_str().to_owned(),
            observed: commit.oid,
        });
    }
    let Some(rollup) = commit.status_check_rollup else {
        if page_count != 1 {
            return Err(DecodePrError::MissingRollupPage { page_index });
        }
        return Ok(());
    };
    let page_total = parse_total_count(rollup.contexts.total_count)?;
    record_total_count(expected_total, page_total, page_index)?;
    for node in rollup.contexts.nodes {
        out.push(map_context_node(node));
    }
    Ok(())
}

fn map_context_node(node: RawContextNode) -> Check {
    match node {
        RawContextNode::CheckRun {
            name,
            status,
            conclusion,
            started_at,
            check_suite,
        } => {
            let state = if status == "COMPLETED"
                && let Some(conc) = conclusion.filter(|s| !s.is_empty())
            {
                conc
            } else {
                "PENDING".to_owned()
            };
            Check {
                name,
                state,
                started_at: non_empty(started_at),
                suite: extract_suite_identity(check_suite),
            }
        }
        RawContextNode::StatusContext { context, state } => Check {
            name: context,
            state: if state == "EXPECTED" {
                "PENDING".to_owned()
            } else {
                state
            },
            started_at: None,
            suite: None,
        },
    }
}

fn extract_suite_identity(check_suite: Option<RawCheckSuite>) -> Option<CheckSuiteIdentity> {
    let suite = check_suite?;
    let app = suite.app?.slug;
    if app != "github-actions" {
        return None;
    }
    let workflow_run = suite.workflow_run?;
    if workflow_run.event.is_empty() || workflow_run.run_number <= 0 {
        return None;
    }
    let run_number = u64::try_from(workflow_run.run_number).ok()?;
    let workflow_id = workflow_run.workflow?.id.filter(|id| !id.is_empty())?;
    Some(CheckSuiteIdentity {
        app,
        workflow_id,
        event: workflow_run.event,
        run_number,
    })
}

fn parse_total_count(raw: i64) -> Result<usize, DecodePrError> {
    usize::try_from(raw).map_err(|_| DecodePrError::InvalidJson {
        detail: format!("negative or out-of-range totalCount: {raw}"),
    })
}

fn record_total_count(
    expected_total: &mut Option<usize>,
    observed: usize,
    page_index: usize,
) -> Result<(), DecodePrError> {
    if let Some(expected) = *expected_total
        && expected != observed
    {
        return Err(DecodePrError::PageCountDrift {
            expected,
            observed,
            page_index,
        });
    }
    *expected_total = Some(observed);
    Ok(())
}

fn parse_pr_state(raw: &str) -> Result<PullRequestState, DecodePrError> {
    match raw {
        "OPEN" => Ok(PullRequestState::Open),
        "MERGED" => Ok(PullRequestState::Merged),
        "CLOSED" => Ok(PullRequestState::Closed),
        other => Err(DecodePrError::InvalidPullRequestState {
            observed: other.to_owned(),
        }),
    }
}

fn is_lowercase_sha40(raw: &str) -> bool {
    raw.len() == 40
        && raw
            .bytes()
            .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'))
}

fn non_empty(value: Option<String>) -> Option<String> {
    value.filter(|s| !s.is_empty())
}
