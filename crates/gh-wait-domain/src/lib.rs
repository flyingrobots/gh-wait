//! Pure hexagonal domain core for `gh-wait`.
//!
//! This crate owns domain state machines, port traits, and pure transition
//! logic. It must not depend on IO, async runtime, process, or filesystem
//! crates.

#![forbid(unsafe_code)]
#![deny(missing_docs, clippy::print_stdout, clippy::print_stderr, clippy::exit)]

pub mod clock;
pub mod listen;
pub mod wait;
