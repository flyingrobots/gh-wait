---
title: gh-wait-view crate
summary: Usage and installation reference for the standalone native Rust gh-wait-view offline terminal UI viewer.
type: reference
created: 2026-12-28T04:00:00-08:00
updated: 2026-12-28T22:00:00-08:00
visibility: public
authors:
  - James Ross
  - Antigravity
---

# `gh-wait-view`

`gh-wait-view` is an offline terminal UI viewer for `gh-wait` Parley-vous history streams and Taskalisk task DAGs. It makes zero network requests and renders live wait progress, outcomes, ETAs, and optional dependency graph context.

## Install

Install the standalone native binary from Git with Cargo using the runnable command in Listing 1, or run `./install.sh` from a checkout (see the [installation guide](../../docs/topics/install/README.md)).

```sh
cargo install --git https://github.com/flyingrobots/gh-wait.git --locked gh-wait-view
```

_Listing 1. Runnable Cargo installation of `gh-wait-view` directly from Git. Neither GitHub authentication nor Node.js is required._

Confirm installation with `gh-wait-view --version`.

## Usage

Launch the viewer against a Parley-vous history directory and optional Taskalisk DAG file with the illustrative command in Listing 2.

```sh
HISTORY_DIR="${HISTORY_DIR:?set HISTORY_DIR to a Parley-vous history directory}"
DAG_FILE="${DAG_FILE:?set DAG_FILE to a Taskalisk dag.json path}"

gh-wait-view --history "$HISTORY_DIR" --dag "$DAG_FILE" --focus "example/widgets#1"
```

_Listing 2. Illustrative `gh-wait-view` invocation. Omit `--dag` and `--focus` to browse history streams alone._

When `--history` is omitted, `gh-wait-view` reads from `$PARLEY_VOUS_HISTORY`, `$XDG_STATE_HOME/parley-vous/history`, or `~/.local/state/parley-vous/history` in that order. See the [viewer reference](https://github.com/flyingrobots/gh-wait/blob/main/docs/topics/viewer/README.md) for keybindings and screen layout.
