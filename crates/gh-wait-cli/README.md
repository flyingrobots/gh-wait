---
title: gh-wait crate
summary: Usage and installation reference for the standalone native Rust gh-wait CLI binary.
type: reference
created: 2026-12-28T04:00:00-08:00
updated: 2026-12-28T22:00:00-08:00
visibility: public
authors:
  - James Ross
  - Antigravity
---

# `gh-wait`

`gh-wait` is an event-driven, commit-pinned CLI waiter for GitHub pull request checks and reviews, plus polling waiters for GitHub Actions runs, commit statuses, and git tags. Output is schema-validated Parley-vous NDJSON by default, with `--human` for single-line terminal summaries.

## Install

Install the prebuilt binary via GitHub CLI extensions (`gh wait ...`, no Rust required) or build directly from Git with Cargo using the runnable commands in Listing 1. Live runs require the GitHub CLI (`gh`) authenticated with read access; pull request waiters also require `gh event listen`.

```sh
gh extension install flyingrobots/gh-wait
# Or build from source with Cargo:
cargo install --git https://github.com/flyingrobots/gh-wait.git --locked gh-wait
```

_Listing 1. Runnable GitHub CLI extension and Cargo-from-Git installation of `gh-wait`. No Node.js or Bun runtime is required._

Verify installation with `gh-wait --version` and `gh auth status` before running live waits.

## Usage

Wait for pull request CI checks on a pinned commit using the illustrative command in Listing 2.

```sh
HEAD_SHA="${HEAD_SHA:?set HEAD_SHA to a 40-hex commit SHA}"

gh-wait checks https://github.com/example/widgets/pull/123 \
  --head "$HEAD_SHA" \
  --expect "CI gate"
```

_Listing 2. Illustrative pull request check wait. Passing `--expect` prevents fast bot checks from closing the wait before slow CI jobs register._

Wait for a specific reviewer on a pinned commit using the illustrative command in Listing 3.

```sh
HEAD_SHA="${HEAD_SHA:?set HEAD_SHA to a 40-hex commit SHA}"

gh-wait review https://github.com/example/widgets/pull/123 \
  --head "$HEAD_SHA" \
  --by "coderabbitai[bot]"
```

_Listing 3. Illustrative pull request review wait. Only reviews submitted on the pinned commit satisfy the wait._

Wait on a GitHub Actions workflow run, commit status rollup, or git tag using the illustrative commands in Listing 4.

```sh
HEAD_SHA="${HEAD_SHA:?set HEAD_SHA to a 40-hex commit SHA}"

gh-wait run https://github.com/example/widgets/actions/runs/123456
gh-wait commit example/widgets --sha "$HEAD_SHA"
gh-wait tag example/widgets v1.0.0
```

_Listing 4. Illustrative polling waiters for workflow runs, commits, and tags. Add `--human` to any command for one-line terminal output._

See the [gh-wait repository](https://github.com/flyingrobots/gh-wait) for full exit codes, Parley-vous receipt storage, and the companion `gh-wait-view` TUI.
