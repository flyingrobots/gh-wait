# @flyingrobots/gh-wait-view

Read-only terminal UI for inspecting Parley-vous `gh-wait` history alongside a Taskalisk task DAG. Works completely offline.

## Prerequisites

- **Node.js `>=22`** (native ESM; Bun and `gh` are **not** required)

## Install

```sh
npm install -g @flyingrobots/gh-wait-view
```

Verify the installed CLI from any empty directory:

```sh
gh-wait-view --help
```

## Self-Contained First Run

Run from any empty directory with no repository checkout files:

```sh
demo=$(mktemp -d)
mkdir -p "$demo/history"
cat >"$demo/history/2026-12-21.jsonl" <<'EOF'
{"event":"run","t":1797887027000,"seq":0,"run":"01DEMO00000000000000000001","tool":"gh-wait","v":"0.1.0","_schema":{"id":"parley-vous.run.bootstrap","version":"1.0.0"}}
{"event":"result","t":1797887032000,"seq":1,"run":"01DEMO00000000000000000001","outcome":"passed","trigger":"stop","head":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","pr":"https://github.com/example/widgets/pull/7","count":1,"pending":0,"_schema":{"id":"gh-wait.snapshot","version":"1.1.0"}}
{"event":"end","t":1797887032001,"seq":2,"run":"01DEMO00000000000000000001","status":0,"_schema":{"id":"parley-vous.end","version":"1.0.0"}}
EOF
gh-wait-view --history "$demo/history"
```

Press `q` to exit the viewer.

## Documentation

- [Viewer reference & controls](https://github.com/flyingrobots/gh-wait/blob/v0.1.0/docs/topics/viewer/README.md)
- [Source checkout & standalone `install.sh`](https://github.com/flyingrobots/gh-wait/blob/v0.1.0/docs/topics/install/README.md)
