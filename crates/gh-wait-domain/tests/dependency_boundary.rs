//! Enforces the hexagonal dependency boundary for `gh-wait-domain`.
//!
//! Oracle: `flyingrobots/gh-wait#37` specifies that `gh-wait-domain` must have
//! zero IO, async-runtime, process, or filesystem dependencies. This suite
//! harvests the full normal and build dependency graph reported by `cargo tree`
//! and applies a deny-by-default allowlist so neither direct nor transitive IO
//! crates can enter the pure domain core.

#![forbid(unsafe_code)]
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test code fails loudly"
)]

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::process::Command;

/// Crates explicitly approved in `gh-wait-domain`'s normal and build graph.
///
/// Adding a pure data crate here requires deliberate review; IO, async-runtime,
/// process, signal, terminal, and filesystem crates must never be admitted.
/// The pure serialization and proc-macro crates below are the exact normal
/// transitive dependencies of `gh-wait-schema` (`serde` + `serde_json`).
const ALLOWED_DOMAIN_CRATES: &[&str] = &[
    "gh-wait-domain",
    "gh-wait-schema",
    "itoa",
    "memchr",
    "proc-macro2",
    "quote",
    "serde",
    "serde_core",
    "serde_derive",
    "serde_json",
    "syn",
    "unicode-ident",
    "zmij",
];

/// Known IO, async-runtime, process, filesystem, and adapter crates whose
/// presence is reported with a targeted boundary-violation diagnostic.
const FORBIDDEN_IO_CRATES: &[&str] = &[
    "async-io",
    "async-std",
    "crossterm",
    "ctrlc",
    "fs-err",
    "gh-wait",
    "gh-wait-adapters",
    "gh-wait-cli",
    "gh-wait-view",
    "hyper",
    "libc",
    "mio",
    "nix",
    "notify",
    "ratatui",
    "reqwest",
    "signal-hook",
    "smol",
    "tempfile",
    "tokio",
    "ureq",
    "walkdir",
];

#[derive(Debug, PartialEq, Eq)]
enum BoundaryViolation {
    MalformedTreeLine(String),
    MissingRequiredCrate(&'static str),
    ForbiddenIoCrate(String),
    UnapprovedCrate(String),
}

fn parse_cargo_tree_crates(output: &str) -> Result<BTreeSet<String>, Vec<BoundaryViolation>> {
    let mut crates = BTreeSet::new();
    let mut violations = Vec::new();

    for raw_line in output.lines() {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        let mut parts = line.split_whitespace();
        let Some(name) = parts.next() else {
            violations.push(BoundaryViolation::MalformedTreeLine(line.to_owned()));
            continue;
        };
        let Some(version) = parts.next() else {
            violations.push(BoundaryViolation::MalformedTreeLine(line.to_owned()));
            continue;
        };
        if !version.starts_with('v') {
            violations.push(BoundaryViolation::MalformedTreeLine(line.to_owned()));
            continue;
        }
        crates.insert(name.to_owned());
    }

    if violations.is_empty() {
        Ok(crates)
    } else {
        Err(violations)
    }
}

fn validate_domain_tree(output: &str) -> Result<BTreeSet<String>, Vec<BoundaryViolation>> {
    let crates = parse_cargo_tree_crates(output)?;
    let mut violations = Vec::new();

    if !crates.contains("gh-wait-domain") {
        violations.push(BoundaryViolation::MissingRequiredCrate("gh-wait-domain"));
    }

    for crate_name in &crates {
        if FORBIDDEN_IO_CRATES.contains(&crate_name.as_str()) {
            violations.push(BoundaryViolation::ForbiddenIoCrate(crate_name.clone()));
        } else if !ALLOWED_DOMAIN_CRATES.contains(&crate_name.as_str()) {
            violations.push(BoundaryViolation::UnapprovedCrate(crate_name.clone()));
        }
    }

    if violations.is_empty() {
        Ok(crates)
    } else {
        Err(violations)
    }
}

fn workspace_manifest_path() -> PathBuf {
    let crate_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    crate_dir
        .parent()
        .and_then(|crates_dir| crates_dir.parent())
        .expect("gh-wait-domain must live at <workspace>/crates/gh-wait-domain")
        .join("Cargo.toml")
}

#[test]
fn gh_wait_domain_dependency_graph_contains_only_approved_pure_crates() {
    let manifest_path = workspace_manifest_path();
    let output = Command::new(env!("CARGO"))
        .args([
            "tree",
            "--manifest-path",
            manifest_path
                .to_str()
                .expect("workspace manifest path must be valid UTF-8"),
            "-p",
            "gh-wait-domain",
            "--edges",
            "normal,build",
            "--all-features",
            "--target",
            "all",
            "--prefix",
            "none",
            "--format",
            "{p}",
            "--offline",
        ])
        .output()
        .expect("cargo tree must execute cleanly");

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success(),
        "cargo tree failed with status {:?}: {stderr}",
        output.status.code()
    );

    let stdout = String::from_utf8(output.stdout).expect("cargo tree stdout must be UTF-8");
    let witnessed = validate_domain_tree(&stdout).unwrap_or_else(|violations| {
        panic!("gh-wait-domain dependency boundary violated: {violations:?}\nraw tree:\n{stdout}")
    });

    assert!(
        !witnessed.is_empty() && witnessed.contains("gh-wait-domain"),
        "expected gh-wait-domain witness in resolved tree, got {witnessed:?}"
    );
}

#[test]
fn validator_rejects_forbidden_io_and_adapter_crates() {
    let simulated_tree = "\
gh-wait-domain v0.1.0 (/workspace/crates/gh-wait-domain)
gh-wait-schema v0.1.0 (/workspace/crates/gh-wait-schema)
tokio v1.42.0
reqwest v0.12.9
notify v7.0.0
gh-wait-adapters v0.1.0 (/workspace/crates/gh-wait-adapters)
";
    let violations = validate_domain_tree(simulated_tree)
        .expect_err("forbidden IO and adapter crates must be rejected");

    assert_eq!(
        violations,
        vec![
            BoundaryViolation::ForbiddenIoCrate("gh-wait-adapters".to_owned()),
            BoundaryViolation::ForbiddenIoCrate("notify".to_owned()),
            BoundaryViolation::ForbiddenIoCrate("reqwest".to_owned()),
            BoundaryViolation::ForbiddenIoCrate("tokio".to_owned()),
        ]
    );
}

#[test]
fn validator_denies_unapproved_crate_by_default() {
    let simulated_tree = "\
gh-wait-domain v0.1.0 (/workspace/crates/gh-wait-domain)
gh-wait-schema v0.1.0 (/workspace/crates/gh-wait-schema)
unexpected-fs-wrapper v0.3.0
";
    let violations = validate_domain_tree(simulated_tree)
        .expect_err("unapproved crate must fail deny-by-default check");

    assert_eq!(
        violations,
        vec![BoundaryViolation::UnapprovedCrate(
            "unexpected-fs-wrapper".to_owned()
        )]
    );
}

#[test]
fn validator_rejects_missing_witness_crates() {
    let violations =
        validate_domain_tree("").expect_err("empty dependency harvest must not pass vacuously");

    assert_eq!(
        violations,
        vec![BoundaryViolation::MissingRequiredCrate("gh-wait-domain")]
    );
}

#[test]
fn validator_rejects_malformed_tree_output() {
    let violations = validate_domain_tree("not-a-valid-tree-line")
        .expect_err("unrecognized output shape must fail deny-by-default");

    assert_eq!(
        violations,
        vec![BoundaryViolation::MalformedTreeLine(
            "not-a-valid-tree-line".to_owned()
        )]
    );
}
