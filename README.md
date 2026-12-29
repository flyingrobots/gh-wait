---
title: gh-wait
summary: Event-driven, commit-pinned waiter for GitHub pull request checks and reviews, plus an offline Parley-vous history and task DAG viewer.
type: reference
created: 2026-12-15T08:52:00Z
updated: 2026-12-28T22:00:00-08:00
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
| Premature-green protection | Pass `--expect` for slow Actions workflows so fast skipped bot checks cannot end the wait before CI registers; when `--expect` is omitted and only `SKIPPED` or `NEUTRAL` checks report, `gh-wait` holds a bounded 30-second registration grace window before concluding `no_success`. |
| Event-driven settle reads | Subscribes via `gh event listen --follow` (zero polling while idle) with bounded post-event settle re-reads (`2s`, `5s`, `10s`) to absorb GitHub GraphQL rollup lag. |
| Machine-first output | Emits schema-validated NDJSON (`gh-wait.snapshot@1.1.0`) by default and renders single-line summaries with local ETAs when `--human` is set. |

_Table 1. Core operational guarantees of `gh-wait`. Commit pinning and `--expect` coverage prevent false-green waits after pushes._

Use these guarantees together whenever an agent or script waits for CI or automated reviews.

## Prerequisites

Install the tools in Table 2 that match your installation path. Offline fixture runs and `gh-wait-view` do not require GitHub authentication.

| Tool | Requirement | Used by |
| --- | --- | --- |
| GitHub CLI (`gh`) | Authenticated with read access and `gh event listen` | Live `gh-wait` runs and `gh extension install flyingrobots/gh-wait` |
| Rust and Cargo | `>= 1.100` (pinned in `rust-toolchain.toml`, optional) | Building from source via `./install.sh` or `cargo install --git` |
| Bun | `>= 1.4.3` (optional, contributors only) | Local installer tests, recovery experiments, and Wesley codegen scripts |

_Table 2. Runtime prerequisites by installation mode. Prebuilt GitHub Release binaries and `gh extension install` require neither Rust nor Bun._

Verify `gh auth status` and `gh event listen --help` before running live waits.

## Install

Choose the installation method in Table 3 that matches your workflow, then follow the matching subsection below.

| Method | Installs | Toolchain required | Upgrades |
| --- | --- | --- | --- |
| `gh extension install flyingrobots/gh-wait` | `gh wait` (`gh-wait` binary) | `gh` CLI only | `gh extension upgrade gh-wait` |
| `./install.sh` (from checkout) | `gh-wait`, `gh-wait-view`, and the `gh-wait` agent skill | Git, Rust/Cargo | Pull `main` and re-run `./install.sh` |
| GitHub Releases `.tar.gz` archives | `gh-wait` and `gh-wait-view` | None (`tar` and `sha256sum`/`shasum`) | Download and verify the new tag archive |
| `cargo install --git` | `gh-wait` and `gh-wait-view` | Rust/Cargo | Re-run with `--force` or new `--tag` |

_Table 3. Supported installation paths for `gh-wait` and `gh-wait-view`. Prebuilt macOS (`arm64`, `x86_64`) and Linux (`x86_64`) assets are published on GitHub Releases._

Every method produces standalone native Rust binaries with zero Node.js or Bun runtime dependency.

### Option 1: GitHub CLI extension (`gh wait`, no Rust required)

Install the prebuilt `gh-wait` binary directly through GitHub CLI extensions using the runnable command in Listing 1.

```sh
gh extension install flyingrobots/gh-wait
gh wait --version
```

_Listing 1. Runnable GitHub CLI extension installation and version check. Once installed, invoke `gh wait checks ...` or `gh wait review ...`, and upgrade with `gh extension upgrade gh-wait`._

`gh extension install` downloads the platform-matched `gh-wait-<os>-<arch>` asset (`gh-wait-darwin-arm64`, `gh-wait-darwin-amd64`, or `gh-wait-linux-amd64`) directly from GitHub Releases.

### Option 2: Standalone installer (`install.sh`, binaries plus agent skill)

Clone the repository and run `./install.sh` using the runnable commands in Listing 2 to build standalone `gh-wait` and `gh-wait-view` binaries into `~/.gh-wait/bin`, link them into `~/.local/bin`, and install the companion agent skill.

```sh
git clone --depth=1 https://github.com/flyingrobots/gh-wait.git
cd gh-wait
./install.sh
gh-wait --version
gh-wait-view --version
```

_Listing 2. Runnable source install of `gh-wait`, `gh-wait-view`, and the optional agent skill. Pass `--skill=agent-hub`, `--skill=copy`, or `--skill=none` for non-interactive runs._

Installed binaries never refer back to the source checkout; see [install, upgrade and uninstall](docs/topics/install/README.md) for prefix options, safety checks, recovery, and uninstall steps.

### Option 3: Prebuilt GitHub Release archive (`gh-wait` and `gh-wait-view`)

Download the archive for your platform (`linux-x86_64`, `macos-arm64`, or `macos-x86_64`) and `SHA256SUMS.txt` from the [GitHub Releases page](https://github.com/flyingrobots/gh-wait/releases), verify the checksum, and copy the binaries onto your `PATH` using the illustrative commands in Listing 3.

```sh
VERSION="${VERSION:?set VERSION to the release semver, e.g. 0.2.0}"
PLATFORM="${PLATFORM:?set PLATFORM to linux-x86_64, macos-arm64, or macos-x86_64}"
ARCHIVE="gh-wait-v${VERSION}-${PLATFORM}.tar.gz"

gh release download "v${VERSION}" --repo flyingrobots/gh-wait -p "${ARCHIVE}" -p "SHA256SUMS.txt" \
  && grep "  ${ARCHIVE}\$" SHA256SUMS.txt | shasum -a 256 -c - \
  && tar -xzf "${ARCHIVE}" \
  && mkdir -p "${HOME}/.local/bin" \
  && install -m 755 "gh-wait-v${VERSION}-${PLATFORM}/gh-wait" "${HOME}/.local/bin/gh-wait" \
  && install -m 755 "gh-wait-v${VERSION}-${PLATFORM}/gh-wait-view" "${HOME}/.local/bin/gh-wait-view"
```

_Listing 3. Illustrative prebuilt archive download, SHA-256 verification, and install into `~/.local/bin`. On Linux, replace `shasum -a 256 -c -` with `sha256sum -c -`._

Verify that `~/.local/bin` is on your `PATH` and confirm with `gh-wait --version` and `gh-wait-view --version`.

### Option 4: Cargo from Git (`cargo install --git`)

Install both binaries directly from the Git repository with Cargo using the runnable command in Listing 4.

```sh
cargo install --git https://github.com/flyingrobots/gh-wait.git --locked gh-wait gh-wait-view
gh-wait --version
gh-wait-view --version
```

_Listing 4. Runnable Cargo installation from Git with locked dependencies. Add `--tag v0.2.0` to pin a specific release tag._

Cargo installs both standalone executables into `~/.cargo/bin`.

## Quick start

After installing, run live commit-pinned waits against GitHub or test the bundled offline fixture without a GitHub account.

### Wait on a pull request

Wait for pull request CI checks on a pinned commit using the illustrative command in Listing 5 (`gh wait checks ...` works identically when installed as a `gh` extension).

```sh
HEAD_SHA="${HEAD_SHA:?set HEAD_SHA to a 40-hex commit SHA}"

gh-wait checks https://github.com/example/widgets/pull/123 \
  --head "$HEAD_SHA" \
  --expect "CI gate"
```

_Listing 5. Illustrative commit-pinned check wait. Replace the pull request URL and check name with your repository's values._

Wait for a specific reviewer on a pinned commit using the illustrative command in Listing 6.

```sh
HEAD_SHA="${HEAD_SHA:?set HEAD_SHA to a 40-hex commit SHA}"

gh-wait review https://github.com/example/widgets/pull/123 \
  --head "$HEAD_SHA" \
  --by "coderabbitai[bot]"
```

_Listing 6. Illustrative commit-pinned review wait. `--by` matches the exact reviewer login returned by GitHub._

Both commands exit `0` when the pinned commit passes or receives a review and emit a durable receipt under `.parley-vous/receipts/`.

### Try a check locally

Clone the repository and build the native Rust binaries with the runnable commands in Listing 7.

```sh
git clone --depth=1 https://github.com/flyingrobots/gh-wait.git
cd gh-wait
cargo build --locked --bin gh-wait --bin gh-wait-view
```

_Listing 7. Runnable repository clone and native Rust build. `--locked` preserves exact pinned crate versions._

Run the bundled fake-`gh` fixture in a temporary directory without a GitHub account using the runnable snippet in Listing 8.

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

_Listing 8. Runnable offline fixture smoke test. The script writes a Parley-vous history segment into `$demo/history` without contacting GitHub._

The fixture emits a `waiting` observation followed by `passed` and exits `0`.

### Inspect the result

Inspect the recorded history alongside the sample task DAG in the offline TUI viewer using the runnable command in Listing 9.

```sh
"$root/target/debug/gh-wait-view" --history "${demo:?run the fixture first}/history" \
  --dag docs/examples/tasks.json --focus 'example/widgets#1'
```

_Listing 9. Runnable offline TUI viewer invocation against the smoke-test history. Press `q` to quit the viewer._

This offline path verifies end-to-end history recording and TUI rendering before running against live GitHub pull requests.

## Workspace crates

The Cargo workspace splits the binaries, IO adapters, pure wait state machines, and Wesley-generated contracts into five crates, as listed in Table 4.

| Crate | Role |
| --- | --- |
| [`gh-wait`](crates/gh-wait-cli/README.md) | `gh-wait` standalone CLI binary (`checks`, `review`, `run`, `commit`, `tag`) |
| [`gh-wait-view`](crates/gh-wait-view/README.md) | `gh-wait-view` standalone offline TUI history and DAG viewer |
| [`gh-wait-adapters`](crates/gh-wait-adapters/README.md) | Tokio IO, `gh` CLI, OS signal/clock, and Parley-vous `1.0.0` writer adapters |
| [`gh-wait-domain`](crates/gh-wait-domain/README.md) | Pure zero-IO hexagonal wait state machines, ETA, and view model |
| [`gh-wait-schema`](crates/gh-wait-schema/README.md) | Shared Wesley-generated Rust types, CLI parser, and embedded JSON Schema |

_Table 4. Rust crates in the `gh-wait` Cargo workspace. All five crates pass `cargo package --workspace --locked` with zero git dependencies._

See each crate README for module boundaries and focused verification commands.

## Documentation

Table 5 routes to the maintained reference, workflow, and release guides under `docs/`.

| Guide | Purpose |
| --- | --- |
| [Waiter reference and exit codes](docs/topics/waiter/README.md) | Command syntax, commit pinning, sleep recovery, and exit status contracts |
| [Viewer reference](docs/topics/viewer/README.md) | Offline TUI layout, controls, and history/DAG reading |
| [Install, upgrade, and uninstall](docs/topics/install/README.md) | Standalone binary installation, safety checks, recovery, and agent skill management |
| [Release and distribution contract](docs/topics/release/README.md) | Lock-step Cargo releases, GitHub Release binaries, `gh` CLI extension assets, and Wesley regeneration |
| [Full documentation index](docs/README.md) | Complete map of references, test plans, ADRs, and verification workflows |

_Table 5. Top-level documentation index for `gh-wait`. Durable behavioral contracts live under `docs/`._

Start with [the full documentation index](docs/README.md) when navigating across waiter, viewer, and release workflows.
