---
title: gh-wait
summary: Event-driven, commit-pinned waiter for GitHub pull request checks and reviews, plus an offline Parley-vous history and task DAG viewer.
type: reference
created: 2026-12-15T08:52:00Z
updated: 2026-12-28T21:45:00-08:00
visibility: public
authors:
  - James Ross
  - Antigravity
---

# gh-wait

`gh-wait` is an event-driven waiter for GitHub pull request checks and reviews pinned to a single commit SHA, accompanied by the offline `gh-wait-view` terminal viewer. It performs zero polling while idle, emits schema-validated [Parley-vous](https://github.com/flyingrobots/parley-vous) NDJSON by default (`--human` for terminal summaries), and records durable per-run receipts and daily history streams.

## Why

Table 1 summarizes the operational guarantees `gh-wait` enforces compared with polling loops.

| Capability | Behavior |
| --- | --- |
| Commit pinning | Pass `--head` with a 40-character commit SHA; if another commit lands mid-wait, `gh-wait` exits immediately with `superseded` (exit `5`) instead of reporting green on the wrong revision. |
| Premature-green protection | Pass `--expect` for slow Actions workflows so fast skipped bot checks cannot end the wait before CI registers. |
| Event-driven settle reads | Subscribes via `gh event listen --follow` (zero polling while idle) with bounded post-event settle re-reads (`2s`, `5s`, `10s`) to absorb GitHub GraphQL rollup lag. |
| Machine-first output | Emits schema-validated NDJSON (`gh-wait.snapshot@1.1.0`) by default and renders single-line summaries with local ETAs when `--human` is set. |

_Table 1. Core operational guarantees of `gh-wait`. Commit pinning and `--expect` coverage prevent false-green waits after pushes._

Use these guarantees together whenever an agent or script waits for CI or automated reviews.

## Prerequisites

Install the tools in Table 2 that match your installation path. Offline fixture runs and `gh-wait-view` do not require GitHub authentication.

| Tool | Requirement | Used by |
| --- | --- | --- |
| Rust and Cargo | `>= 1.100` (pinned in `rust-toolchain.toml`) | `cargo install gh-wait gh-wait-view` and `./install.sh` |
| Bun | `>= 1.4.3` (optional, dev only) | Local fixture smoke tests, installer tests, and Wesley codegen scripts |
| GitHub CLI (`gh`) | Authenticated with read access and `gh event listen` | Live `gh-wait` runs against GitHub |

_Table 2. Runtime prerequisites by installation mode. Pure Rust binaries require neither Node.js nor Bun._

Verify `gh auth status` and `gh event listen --help` before running live waits.

## Quick start

Choose one of the four installation and smoke-test paths below depending on your environment.

### Option 1: GitHub CLI extension (`gh wait`, no Rust required)

Install the prebuilt `gh-wait` binary directly through GitHub CLI extensions with the runnable command in Listing 1.

```sh
gh extension install flyingrobots/gh-wait
```

_Listing 1. Runnable GitHub CLI extension installation. Once installed, invoke `gh wait checks ...` or `gh wait review ...`, and update with `gh extension upgrade gh-wait`._

`gh extension install` downloads the prebuilt `gh-wait-<os>-<arch>` binary from GitHub Releases without requiring Rust or Cargo.

### Option 2: Standalone native binaries (`install.sh` or GitHub Releases, macOS and Linux)

Follow [install, upgrade and uninstall](docs/topics/install/README.md) to compile standalone Rust `gh-wait` and `gh-wait-view` binaries with Cargo and install the companion agent skill, or download a prebuilt archive from GitHub Releases.

### Option 3: Cargo (`crates.io`)

Install both standalone native binaries directly from `crates.io` with the runnable command in Listing 2.

```sh
cargo install gh-wait gh-wait-view
```

_Listing 2. Runnable Cargo installation of the native `gh-wait` and `gh-wait-view` binaries. Confirm installation with `gh-wait --version`._

Wait for CI checks on a pinned commit using the illustrative command in Listing 3.

```sh
HEAD_SHA="${HEAD_SHA:?set HEAD_SHA to a 40-hex commit SHA}"

gh-wait checks https://github.com/example/widgets/pull/123 \
  --head "$HEAD_SHA" \
  --expect "CI gate"
```

_Listing 3. Illustrative commit-pinned check wait. Replace the pull request URL and check name with your repository's values._

Wait for a specific reviewer on a pinned commit using the illustrative command in Listing 4.

```sh
HEAD_SHA="${HEAD_SHA:?set HEAD_SHA to a 40-hex commit SHA}"

gh-wait review https://github.com/example/widgets/pull/123 \
  --head "$HEAD_SHA" \
  --by "coderabbitai[bot]"
```

_Listing 4. Illustrative commit-pinned review wait. `--by` matches the exact reviewer login returned by GitHub._

Both commands exit `0` when the pinned commit passes or receives a review and emit a durable receipt under `.parley-vous/receipts/`.

### Option 4: Local checkout (offline fixture smoke test)

Clone the repository and build the native Rust binaries with the runnable commands in Listing 5.

```sh
git clone --depth=1 https://github.com/flyingrobots/gh-wait.git
cd gh-wait
cargo build --locked --bin gh-wait --bin gh-wait-view
```

_Listing 5. Runnable repository clone and native Rust build. `--locked` preserves exact pinned crate versions._

Run the bundled fake-`gh` fixture in a temporary directory without a GitHub account using the runnable snippet in Listing 6.

```sh
root=$PWD
demo=$(mktemp -d)
(
  cd "${demo:?}" || exit 1
  test -x "$root/tests/fixtures/gh" || { echo "Run from the gh-wait root" >&2; exit 1; }
  PATH="$root/tests/fixtures:$PATH" SCENARIO=change PARLEY_VOUS_HISTORY="$demo/history" \
    "$root/target/debug/gh-wait" checks https://github.com/example/widgets/pull/7 \
    --head aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa --timeout 5 --human
)
```

_Listing 6. Runnable offline fixture smoke test. The script writes a Parley-vous history segment into `$demo/history` without contacting GitHub._

Inspect the recorded history alongside the sample task DAG in the offline TUI viewer using the runnable command in Listing 7.

```sh
"$root/target/debug/gh-wait-view" --history "${demo:?run the fixture first}/history" \
  --dag docs/examples/tasks.json --focus 'example/widgets#1'
```

_Listing 7. Runnable offline TUI viewer invocation against the smoke-test history. Press `q` to quit the viewer._

This offline path verifies end-to-end history recording and TUI rendering before running against live GitHub pull requests.

## Rust crates (`crates.io`)

The Cargo workspace publishes five lock-step Rust crates to `crates.io`, as listed in Table 3.

| Crate | Role |
| --- | --- |
| [`gh-wait`](crates/gh-wait-cli/README.md) | `gh-wait` standalone CLI binary (`checks`, `review`, `run`, `commit`, `tag`) |
| [`gh-wait-view`](crates/gh-wait-view/README.md) | `gh-wait-view` standalone offline TUI history and DAG viewer |
| [`gh-wait-adapters`](crates/gh-wait-adapters/README.md) | Tokio IO, `gh` CLI, OS signal/clock, and Parley-vous `1.0.0` writer adapters |
| [`gh-wait-domain`](crates/gh-wait-domain/README.md) | Pure zero-IO hexagonal wait state machines, ETA, and view model |
| [`gh-wait-schema`](crates/gh-wait-schema/README.md) | Shared Wesley-generated Rust types, CLI parser, and embedded JSON Schema |

_Table 3. Rust crates in the `gh-wait` Cargo workspace. All five crates publish in dependency order with zero git dependencies._

See each crate README for module boundaries and focused verification commands.

## Documentation

Table 4 routes to the maintained reference, workflow, and release guides under `docs/`.

| Guide | Purpose |
| --- | --- |
| [Waiter reference and exit codes](docs/topics/waiter/README.md) | Command syntax, commit pinning, sleep recovery, and exit status contracts |
| [Viewer reference](docs/topics/viewer/README.md) | Offline TUI layout, controls, and history/DAG reading |
| [Install, upgrade, and uninstall](docs/topics/install/README.md) | Standalone binary installation and agent skill management |
| [Release and distribution contract](docs/topics/release/README.md) | Lock-step Cargo releases, `crates.io` OIDC publishing, GitHub Release binaries, and Wesley regeneration |
| [Full documentation index](docs/README.md) | Complete map of references, test plans, ADRs, and verification workflows |

_Table 4. Top-level documentation index for `gh-wait`. Durable behavioral contracts live under `docs/`._

Start with [the full documentation index](docs/README.md) when navigating across waiter, viewer, and release workflows.
