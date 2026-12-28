---
title: "@flyingrobots/gh-wait package"
summary: Installation, binary resolution, and programmatic API reference for the @flyingrobots/gh-wait Node.js and JSR compatibility layer.
type: reference
created: 2026-12-21T21:35:00Z
updated: 2026-12-28T06:00:00-08:00
visibility: public
authors:
  - James Ross
  - Antigravity
---

# `@flyingrobots/gh-wait`

`@flyingrobots/gh-wait` is a thin Node.js and TypeScript compatibility layer for `gh-wait` that delegates execution to the native Rust `gh-wait` binary and re-exports typed contracts from `@flyingrobots/gh-wait-schema`.

## Prerequisites

Install the runtime components listed in Table 1 before invoking `@flyingrobots/gh-wait`.

| Component               | Requirement                                                   | Notes                                           |
| ----------------------- | ------------------------------------------------------------- | ----------------------------------------------- |
| Node.js                 | `>= 22`                                                       | Native ESM runtime; Bun is not required.        |
| Native `gh-wait` binary | Installed via `cargo install gh-wait` or set in `GH_WAIT_BIN` | Executes the wait logic and Parley-vous writer. |
| GitHub CLI (`gh`)       | Authenticated (`gh auth status`) with `gh event listen`       | Required for live GitHub pull request waits.    |

_Table 1. Runtime prerequisites for `@flyingrobots/gh-wait`. The package has zero third-party npm runtime dependencies beyond `@flyingrobots/gh-wait-schema`._

Verify `gh auth status` before running live waits.

## Install

Install the native binary and npm shim using the runnable commands in Listing 1.

```sh
cargo install gh-wait
npm install -g @flyingrobots/gh-wait
```

_Listing 1. Runnable installation of the native `gh-wait` binary and global npm wrapper. Either component can be updated independently within the same lock-step release._

Confirm the installed CLI works from any empty directory using the runnable command in Listing 2.

```sh
gh-wait --help
```

_Listing 2. Runnable CLI smoke check. Exiting `0` confirms that the Node.js shim resolved the native `gh-wait` binary._

If the native binary is absent, the shim prints actionable `cargo install gh-wait` guidance and exits non-zero.

## Binary resolution

The Node.js shim locates the native `gh-wait` executable in the strict priority order below:

1. `GH_WAIT_BIN` environment variable (explicit override).
2. Optional platform package (`@flyingrobots/gh-wait-<platform>-<arch>`) when installed.
3. Native `gh-wait` binary on `PATH` (skipping the Node.js shim itself to avoid recursion).

Signals (`SIGINT`, `SIGTERM`, and `SIGCONT`) are forwarded directly to the native child process so subscription cleanup and sleep recovery behave identically to invoking the Rust binary directly.

## Programmatic usage

Import the schema constants and launcher helpers in ESM TypeScript or JavaScript as shown in the illustrative snippet in Listing 3.

```ts
import {
  SNAPSHOT_SCHEMA_REF,
  resolveGhWaitBinary,
  runGhWait,
} from "@flyingrobots/gh-wait";

const binary = resolveGhWaitBinary();
const exitCode = await runGhWait(["--help"]);
```

_Listing 3. Illustrative programmatic invocation of `@flyingrobots/gh-wait`. `runGhWait` resolves the native binary and returns its exit code._

See [the waiter command reference](https://github.com/flyingrobots/gh-wait/blob/v0.1.0/docs/topics/waiter/README.md) and [the npm and JSR distribution contract](https://github.com/flyingrobots/gh-wait/blob/v0.1.0/docs/topics/npm-distribution/README.md) for exit codes and release details.
