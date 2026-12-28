//! Pure hexagonal domain core for `gh-wait`.
//!
//! This crate owns domain state machines, port traits, and pure transition
//! logic. It must not depend on IO, async runtime, process, or filesystem
//! crates.

#![forbid(unsafe_code)]
#![deny(missing_docs, clippy::print_stdout, clippy::print_stderr, clippy::exit)]

mod poll_validation;

pub mod clock;
pub mod commit_wait;
pub mod eta;
pub mod listen;
pub mod run_wait;
pub mod tag_wait;
pub mod view;
pub mod wait;

pub use commit_wait::{
    CommitCheck, CommitSnapshot, CommitTarget, CommitValidationError, decide_commit,
};
pub use run_wait::{RunSnapshot, RunTarget, RunValidationError, decide_run};
pub use tag_wait::{TagSnapshot, TagTarget, TagValidationError, decide_tag};
