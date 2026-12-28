//! Library components of the `gh-wait-view` terminal UI.
//!
//! Exposes the pure Ratatui state model and renderer ([`tui`]) so integration
//! tests can drive keyboard controls and inspect rendered buffers using
//! `ratatui::backend::TestBackend`.

#![forbid(unsafe_code)]
#![deny(missing_docs, clippy::print_stdout, clippy::print_stderr, clippy::exit)]

pub mod tui;
