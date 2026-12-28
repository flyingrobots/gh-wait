# `gh-wait-view`

Offline terminal UI viewer for `gh-wait` Parley-vous histories and task DAGs.

## Install

```sh
cargo install gh-wait-view
```

## Usage

```sh
gh-wait-view [--history DIR] [--dag FILE] [--focus OWNER/REPO#N]
```

Reads Parley-vous history JSONL files from `--history`, `$PARLEY_VOUS_HISTORY`,
`$XDG_STATE_HOME/parley-vous/history`, or `~/.local/state/parley-vous/history`
and renders live wait progress, outcomes, ETAs, and optional task DAG context
without making network requests.
