# @flyingrobots/gh-wait-view

Thin Node.js and TypeScript compatibility layer for `gh-wait-view`, delegating execution to the native Rust `gh-wait-view` TUI binary and re-exporting typed contracts from `@flyingrobots/gh-wait-schema`. Works completely offline.

## Prerequisites

- **Node.js `>=22`** (native ESM; Bun and `gh` are **not** required)
- **Native `gh-wait-view` binary** installed via `cargo install gh-wait-view` (or pointed to via `GH_WAIT_VIEW_BIN`)

## Install

```sh
cargo install gh-wait-view
npm install -g @flyingrobots/gh-wait-view
```

Verify the installed CLI from any empty directory:

```sh
gh-wait-view --help
```

## Binary resolution

The Node shim locates the native `gh-wait-view` executable in order:

1. `GH_WAIT_VIEW_BIN` environment variable (explicit override)
2. Platform optional package (`@flyingrobots/gh-wait-view-<platform>-<arch>`) when installed
3. Native `gh-wait-view` binary on `PATH` (skipping the Node shim itself)

Signals (`SIGINT`, `SIGTERM`, `SIGCONT`) are forwarded directly to the native child process.

## Documentation

- [Viewer reference & controls](https://github.com/flyingrobots/gh-wait/blob/v0.1.0/docs/topics/viewer/README.md)
- [npm & JSR distribution contract](https://github.com/flyingrobots/gh-wait/blob/v0.1.0/docs/topics/npm-distribution/README.md)
