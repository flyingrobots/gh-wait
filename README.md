# gh-wait

Event-driven waiter for GitHub pull request checks and reviews, pinned to a single commit SHA. Zero polling while idle, machine-readable NDJSON by default (`--human` for terminal summaries), and durable [Parley-vous](https://github.com/flyingrobots/parley-vous) receipts.

## Why

- **Commit-pinned**: Pass `--head <40-char SHA>`. If another commit lands mid-wait, `gh-wait` exits immediately with `superseded` (exit `5`) instead of reporting green on the wrong revision.
- **No premature-green race**: Pass `--expect "<check name>"` for slow Actions workflows so fast skipped bot checks cannot end the wait before CI registers.
- **Event-driven + settle-safe**: Subscribes via `gh event listen --follow` (zero polling while idle) with bounded post-event settle re-reads (`2s`, `5s`, `10s`) to absorb GitHub GraphQL rollup lag.
- **Machine-first**: Emits schema-validated NDJSON (`gh-wait.snapshot@1.1.0`) by default; add `--human` for one-line status updates with ETA.

## Prerequisites

- **Runtime**: Node `>=22` (for npm packages) or Bun `1.4.3` (for source checkout / `install.sh`)
- **GitHub CLI**: `gh` authenticated with read access and `gh event listen` support (not required for offline fixture runs or `gh-wait-view`)

## Quick Start

### Option 1: Standalone binaries (`install.sh`, macOS / Linux)

See [install, upgrade and uninstall](docs/topics/install/README.md) to compile standalone `gh-wait` and `gh-wait-view` binaries and install the agent skill.

### Option 2: npm packages (Node `>=22`, no Bun required)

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

### Option 3: Local checkout with Bun (offline fixture smoke test)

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

## Packages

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
