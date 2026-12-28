//! Production adapters implementing the ports defined by `gh-wait-domain`.
//!
//! This crate owns IO, process, clock, signal, and filesystem integrations.

#![forbid(unsafe_code)]
#![deny(missing_docs, clippy::print_stdout, clippy::print_stderr, clippy::exit)]

pub mod gh_poll;
pub mod gh_pr;
pub mod human;
pub mod os;
pub mod parley;
pub mod view_fs;
