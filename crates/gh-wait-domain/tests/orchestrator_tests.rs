//! Deterministic fake-port tests for pure wait orchestrators (`wait_pr`,
//! `wait_run`, `wait_commit`, `wait_tag`).
//!
//! Oracle: `packages/gh-wait/src/{waiter,run_waiter,commit_waiter,tag_waiter}.ts`,
//! `tests/{waiter,run_waiter,commit_waiter,tag_waiter}.test.ts`,
//! `docs/topics/waiter/test-plan.md` (W-16..W-22),
//! `docs/adr/0001-rust-parley-vous-writer.md`, and `flyingrobots/gh-wait#45`.

#![forbid(unsafe_code)]
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test code fails loudly"
)]

#[path = "orchestrator_tests/fakes.rs"]
mod fakes;
#[path = "orchestrator_tests/poll_tests.rs"]
mod poll_tests;
#[path = "orchestrator_tests/pr_tests.rs"]
mod pr_tests;
