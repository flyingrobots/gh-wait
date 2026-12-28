//! Production adapters implementing the ports defined by `gh-wait-domain`.
//!
//! This crate owns IO, process, clock, signal, and filesystem integrations.

#![forbid(unsafe_code)]
#![deny(missing_docs, clippy::print_stdout, clippy::print_stderr, clippy::exit)]

pub mod human;
pub mod parley;
pub mod view_fs;
