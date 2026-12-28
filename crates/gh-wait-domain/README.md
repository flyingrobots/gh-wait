# `gh-wait-domain`

Pure hexagonal domain core for `gh-wait` with zero IO, async-runtime, process,
signal, or filesystem dependencies.

## Contents

- Pure wait state machines and orchestrators (`wait_pr`, `wait_run`,
  `wait_commit`, `wait_tag`)
- Commit-pinned PR check and review decision rules, including `--expect`
  coverage, `superseded` detection, and settle re-read schedules
- Duration estimation (median / p90 ETA) and offline TUI view-model projection
- Narrow hexagonal port traits (`PullRequestPort`, `EventStreamPort`,
  `RunPort`, `CommitPort`, `TagPort`, `ParleySinkPort`, `ClockPort`,
  `SignalPort`)

## Verification

```sh
cargo test -p gh-wait-domain --locked
cargo clippy -p gh-wait-domain --all-targets --all-features --locked -- -D warnings
```
