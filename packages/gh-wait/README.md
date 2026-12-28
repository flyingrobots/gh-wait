# @flyingrobots/gh-wait

Thin Node.js and TypeScript compatibility layer for `gh-wait`, delegating execution to the native Rust `gh-wait` binary and re-exporting typed contracts from `@flyingrobots/gh-wait-schema`.

## Prerequisites

- **Node.js `>=22`** (native ESM; Bun is **not** required)
- **Native `gh-wait` binary** installed via `cargo install gh-wait` (or pointed to via `GH_WAIT_BIN`)
- **GitHub CLI (`gh`)** authenticated (`gh auth status`) with `gh event listen` support

## Install

```sh
cargo install gh-wait
npm install -g @flyingrobots/gh-wait
```

Verify the installed CLI from any empty directory:

```sh
gh-wait --help
```

## Binary resolution

The Node shim locates the native `gh-wait` executable in order:

1. `GH_WAIT_BIN` environment variable (explicit override)
2. Platform optional package (`@flyingrobots/gh-wait-<platform>-<arch>`) when installed
3. Native `gh-wait` binary on `PATH` (skipping the Node shim itself)

Signals (`SIGINT`, `SIGTERM`, `SIGCONT`) are forwarded directly to the native child process so cleanup and sleep-recovery behave identically to invoking the Rust binary directly.

## Programmatic usage

```ts
import {
  SNAPSHOT_SCHEMA_REF,
  resolveGhWaitBinary,
  runGhWait,
} from "@flyingrobots/gh-wait";

const binary = resolveGhWaitBinary();
const exitCode = await runGhWait(["--help"]);
```

## Documentation

- [Waiter command reference & exit codes](https://github.com/flyingrobots/gh-wait/blob/v0.1.0/docs/topics/waiter/README.md)
- [npm & JSR distribution contract](https://github.com/flyingrobots/gh-wait/blob/v0.1.0/docs/topics/npm-distribution/README.md)
