# `gh-wait-adapters`

IO, subprocess, clock, signal, filesystem, and Parley-vous writer adapters
implementing `gh-wait-domain`'s hexagonal ports.

## Contents

- `gh_pr`: `gh api graphql`, `gh event listen --follow`, and subscription
  lifecycle cleanup over subprocesses
- `gh_poll`: `gh` REST/CLI adapters for `run`, `commit`, and `tag` waiters
- `parley`: native Parley-vous `1.0.0` NDJSON writer, secret redaction,
  receipt/history atomic writes, retention pruning, and discovery (`--help`,
  `--schema`)
- `human`: `--human` / `--humanize` terminal summary and local ETA formatter
- `os`: Tokio clock and OS signal (`SIGINT`, `SIGTERM`, `SIGCONT`) adapters
- `view_fs`: offline Parley-vous history and DAG reader for `gh-wait-view`

## Verification

```sh
cargo test -p gh-wait-adapters --locked
cargo clippy -p gh-wait-adapters --all-targets --all-features --locked -- -D warnings
```
