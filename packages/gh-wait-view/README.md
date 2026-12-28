---
title: "@flyingrobots/gh-wait-view package"
summary: Installation and binary resolution reference for the @flyingrobots/gh-wait-view offline TUI compatibility layer.
type: reference
created: 2026-12-21T21:35:00Z
updated: 2026-12-28T06:00:00-08:00
visibility: public
authors:
  - James Ross
  - Antigravity
---

# `@flyingrobots/gh-wait-view`

`@flyingrobots/gh-wait-view` is a thin Node.js and TypeScript compatibility layer for `gh-wait-view` that delegates execution to the native Rust `gh-wait-view` TUI binary and re-exports typed contracts from `@flyingrobots/gh-wait-schema`. It operates completely offline without contacting GitHub.

## Prerequisites

Install the runtime components listed in Table 1 before invoking `@flyingrobots/gh-wait-view`.

| Component                    | Requirement                                                             | Notes                                              |
| ---------------------------- | ----------------------------------------------------------------------- | -------------------------------------------------- |
| Node.js                      | `>= 22`                                                                 | Native ESM runtime; Bun and `gh` are not required. |
| Native `gh-wait-view` binary | Installed via `cargo install gh-wait-view` or set in `GH_WAIT_VIEW_BIN` | Renders the offline history and DAG TUI.           |

_Table 1. Runtime prerequisites for `@flyingrobots/gh-wait-view`. The shim carries zero third-party runtime dependencies beyond `@flyingrobots/gh-wait-schema`._

No GitHub authentication or network access is needed.

## Install

Install the native binary and npm shim using the runnable commands in Listing 1.

```sh
cargo install gh-wait-view
npm install -g @flyingrobots/gh-wait-view
```

_Listing 1. Runnable installation of the native `gh-wait-view` binary and global npm wrapper. Install matching lock-step versions._

Verify the installed CLI from any empty directory using the runnable command in Listing 2.

```sh
gh-wait-view --help
```

_Listing 2. Runnable CLI smoke check. Exiting `0` confirms the shim located the native `gh-wait-view` executable._

If the native binary is missing, the shim prints `cargo install gh-wait-view` guidance and exits non-zero.

## Binary resolution

The Node.js shim locates the native `gh-wait-view` executable in the strict priority order below:

1. `GH_WAIT_VIEW_BIN` environment variable (explicit override).
2. Optional platform package (`@flyingrobots/gh-wait-view-<platform>-<arch>`) when installed.
3. Native `gh-wait-view` binary on `PATH` (skipping the Node.js shim itself to avoid recursion).

Signals (`SIGINT`, `SIGTERM`, and `SIGCONT`) are forwarded directly to the native child process. See [the viewer reference and controls](https://github.com/flyingrobots/gh-wait/blob/v0.1.0/docs/topics/viewer/README.md) and [the npm and JSR distribution contract](https://github.com/flyingrobots/gh-wait/blob/v0.1.0/docs/topics/npm-distribution/README.md) for keybindings and distribution contracts.
