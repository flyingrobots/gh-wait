---
title: gh-wait-domain crate
summary: Reference for the pure zero-IO hexagonal domain core owning gh-wait wait state machines, ETA calculations, view models, and port traits.
type: reference
created: 2026-12-28T04:00:00-08:00
updated: 2026-12-28T06:00:00-08:00
visibility: public
authors:
  - James Ross
  - Antigravity
---

# `gh-wait-domain`

`gh-wait-domain` is the pure hexagonal domain core for `gh-wait`, enforcing zero IO, async-runtime, process, signal, or filesystem dependencies through an automated Cargo metadata boundary test.

## Modules

Table 1 summarizes the pure domain capabilities exposed by `gh-wait-domain`.

| Area | Responsibility |
| --- | --- |
| Wait orchestrators | Pure async state machines (`wait_pr`, `wait_run`, `wait_commit`, `wait_tag`) driven strictly through port traits. |
| Pull request decisions | Commit-pinned check and review decision rules, `--expect` coverage, `superseded` and merge-conflict detection, and bounded settle re-read schedules. |
| ETA and view models | Median/p90 duration estimation and offline Taskalisk DAG plus Parley-vous history view-model projections. |
| Hexagonal port traits | Narrow interfaces (`PullRequestPort`, `PrEventStream`, `RunPort`, `CommitPort`, `TagPort`, `ParleySinkPort`, `ClockPort`, `SignalPort`). |

_Table 1. Pure domain responsibilities in `crates/gh-wait-domain`. Keeping IO out of this crate lets every state transition run deterministically in unit tests._

All concrete IO implementations live in `gh-wait-adapters`.

## Verification

Run the runnable Cargo commands in Listing 1 from the workspace root to verify pure domain logic, property tests, and dependency boundaries.

```sh
cargo test -p gh-wait-domain --locked
cargo clippy -p gh-wait-domain --all-targets --all-features --locked -- -D warnings
```

_Listing 1. Runnable test and lint commands for `gh-wait-domain`. `dependency_boundary` fails if any IO crate enters the transitive dependency tree._

Both commands run offline in under a second with zero external tools.
