# gh-wait

Event-driven waiter for GitHub pull request checks and reviews, pinned to a single commit SHA. Zero polling while idle, machine-readable NDJSON by default (`--human` for terminal summaries), and durable [Parley-vous](https://github.com/flyingrobots/parley-vous) receipts.

## Why

- **Commit-pinned**: Pass `--head <40-char SHA>`. If another commit lands mid-wait, `gh-wait` exits immediately with `superseded` (exit `5`) instead of reporting green on the wrong revision.
- **No premature-green race**: Pass `--expect "<check name>"` for slow Actions workflows so fast skipped bot checks cannot end the wait before CI registers.
- **Event-driven + settle-safe**: Subscribes via `gh event listen --follow` (zero polling while idle) with bounded post-event settle re-reads (`2s`, `5s`, `10s`) to absorb GitHub GraphQL rollup lag.
- **Machine-first**: Emits schema-validated NDJSON (`gh-wait.snapshot@1.1.0`) by default; add `--human` for one-line status updates with ETA.

## Prerequisites

- **Rust / Cargo** (`>=1.100`, pinned by `rust-toolchain.toml`): for `cargo install gh-wait` or `./install.sh`
- **Node** (`>=22`, optional): for the npm packages; **Bun** (`>=1.4.3`, optional): for TypeScript fixture runs
- **GitHub CLI**: `gh` authenticated with read access and `gh event listen` support (not required for offline fixture runs or `gh-wait-view`)

## Quick Start

### Option 1: Standalone native binaries (`install.sh`, macOS / Linux)

See [install, upgrade and uninstall](docs/topics/install/README.md) to compile standalone Rust `gh-wait` and `gh-wait-view` binaries with Cargo and install the agent skill.

### Option 2: Cargo (`crates.io`, no Node or Bun required)

```sh
cargo install gh-wait gh-wait-view
```

### Option 3: npm packages (Node `>=22`, no Bun required)

```sh
npm install -g @flyingrobots/gh-wait @flyingrobots/gh-wait-view
```

Wait for CI checks on a pinned commit:

```sh
gh-wait checks https://github.com/OWNER/REPO/pull/123 \
  --head <40-hex-sha> \
  --expect "CI gate"
```

Wait for a specific reviewer on a pinned commit:

```sh
gh-wait review https://github.com/OWNER/REPO/pull/123 \
  --head <40-hex-sha> \
  --by "coderabbitai[bot]"
```

### Option 4: Local checkout with Bun (offline fixture smoke test)

```sh
git clone --depth=1 https://github.com/flyingrobots/gh-wait.git
cd gh-wait
bun install --frozen-lockfile
```

Run the bundled fake-`gh` fixture in a temporary directory (no GitHub account required):

```sh
root=$PWD
demo=$(mktemp -d)
(
  cd "${demo:?}" || exit 1
  test -x "$root/tests/fixtures/gh" || { echo "Run from the gh-wait root" >&2; exit 1; }
  PATH="$root/tests/fixtures:$PATH" SCENARIO=change PARLEY_VOUS_HISTORY="$demo/history" \
    bun "$root/packages/gh-wait/src/main.ts" checks https://github.com/example/widgets/pull/7 \
    --head aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa --timeout 5 --human
)
```

Inspect the recorded history alongside a task DAG in the offline TUI viewer:

```sh
bun packages/gh-wait-view/src/main.ts --history "${demo:?run the fixture first}/history" \
  --dag docs/examples/tasks.json --focus 'example/widgets#1'
```

## Crates and Packages

### Rust crates (`crates.io`)

| Crate | Role |
| --- | --- |
| [`gh-wait`](crates/gh-wait-cli/README.md) | `gh-wait` standalone CLI binary (`checks`, `review`, `run`, `commit`, `tag`) |
| [`gh-wait-view`](crates/gh-wait-view/README.md) | `gh-wait-view` standalone offline TUI history + DAG viewer |
| [`gh-wait-adapters`](crates/gh-wait-adapters/README.md) | Tokio IO, `gh` CLI, OS signal/clock, and Parley-vous `1.0.0` writer adapters |
| [`gh-wait-domain`](crates/gh-wait-domain/README.md) | Pure zero-IO hexagonal wait state machines, ETA, and view model |
| [`gh-wait-schema`](crates/gh-wait-schema/README.md) | Shared Wesley-generated Rust types, CLI parser, and embedded JSON Schema |

### npm packages

| Package | Role |
| --- | --- |
| [`@flyingrobots/gh-wait`](packages/gh-wait/README.md) | `gh-wait` CLI (`checks` and `review` waiters) |
| [`@flyingrobots/gh-wait-view`](packages/gh-wait-view/README.md) | `gh-wait-view` offline TUI history + DAG viewer |
| [`@flyingrobots/gh-wait-schema`](packages/gh-wait-schema/README.md) | Shared Wesley-generated types, CLI parser, and JSON Schema |

## Documentation

- [Waiter reference & exit codes](docs/topics/waiter/README.md)
- [Viewer reference](docs/topics/viewer/README.md)
- [Install, upgrade, and uninstall](docs/topics/install/README.md)
- [npm distribution contract & verification](docs/topics/npm-distribution/README.md)
- [Full documentation index](docs/README.md)
