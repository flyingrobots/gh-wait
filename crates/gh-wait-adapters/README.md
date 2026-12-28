---
title: gh-wait-adapters crate
summary: Reference for the Tokio IO, GitHub CLI subprocess, OS clock/signal, and Parley-vous 1.0.0 writer adapters implementing gh-wait-domain ports.
type: reference
created: 2026-12-28T04:00:00-08:00
updated: 2026-12-28T06:00:00-08:00
visibility: public
authors:
  - James Ross
  - Antigravity
---

# `gh-wait-adapters`

`gh-wait-adapters` implements `gh-wait-domain`'s hexagonal ports with Tokio IO, bounded `gh` CLI subprocesses, OS clocks and POSIX signals, filesystem readers, and a schema-validated Parley-vous `1.0.0` NDJSON writer.

## Modules

Table 1 summarizes each adapter module and the boundary it owns.

| Module | Responsibility |
| --- | --- |
| `gh_pr` | `gh api graphql`, `gh event listen --follow`, Actions duration history, and `/event-subscriptions` lifecycle cleanup over bounded subprocesses. |
| `gh_poll` | `gh` REST and CLI subprocess adapters for `run`, `commit`, and `tag` polling waiters. |
| `parley` | Native Parley-vous `1.0.0` NDJSON writer, two-layer secret redaction, atomic receipt and daily history writes, 100-run retention pruning, and `--help` / `--schema` discovery. |
| `human` | `--human` / `--humanize` single-line terminal summary and arrival-instant local ETA formatter. |
| `os` | Tokio wall-clock sleep/watchdog and POSIX signal (`SIGINT`, `SIGTERM`, `SIGCONT`) adapters. |
| `view_fs` | Offline Parley-vous history and Taskalisk DAG reader for `gh-wait-view`. |

_Table 1. Adapter modules in `crates/gh-wait-adapters`. All external IO stays isolated here so `gh-wait-domain` remains pure._

Each module exposes typed error diagnostics mapped cleanly to `gh-wait-domain`'s port traits.

## Verification

Run the runnable Cargo commands in Listing 1 from the workspace root to verify formatting, lints, and schema-validated integration tests for this crate.

```sh
cargo test -p gh-wait-adapters --locked
cargo clippy -p gh-wait-adapters --all-targets --all-features --locked -- -D warnings
```

_Listing 1. Runnable test and lint commands for `gh-wait-adapters`. Both commands run offline with fake `gh` fixtures and pinned Parley-vous JSON Schemas._

Passing both commands confirms adapter parity without contacting GitHub.
