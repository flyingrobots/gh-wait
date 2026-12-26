---
title: gh-wait-view
summary: Read saved wait events beside an optional Taskalisk dependency graph.
type: reference
created: 2026-12-15T08:52:00Z
visibility: public
---

# gh-wait-view

Run [the local example](../../../README.md#inspect-the-result) to open the viewer. It reads files every 1.5 seconds. It never runs Taskalisk or queries GitHub.

## Screen

Listing 1 shows the two regions at 80 columns. The graph starts at issue 1. The history below it records a successful check for pull request 7. Sharing a screen does not establish a link between those records.

```text
TASKALISK   example/widgets#1   ±1   08:51:51 UTC
╭──────────────────────────────╮
│            #1 wip            │
╰──────────────────────────────╯
                │
                │
                ▼
╭──────────────────────────────╮
│          #2 unlocks          │
╰──────────────────────────────╯
Write guide
1 direct successor
PARLEY-VOUS   /   UTC   • following
08:51:51  84F11R  gh-wait  receipt.head
08:51:51  84F11R  gh-wait  waiting example/widgets#7
08:51:51  84F11R  gh-wait  passed example/widgets#7
08:51:51  84F11R  gh-wait  exit 0
↑↓←→ move   Enter focus   +/- hops   [ ] history   q quit
```

_Listing 1. Abridged terminal capture of the local example with color and blank padding removed. The graph shows a dependency and the history shows the wait ending successfully._

The graph time is the file modification time. History rows show UTC time, the last six characters of the run ID, tool name when known and event. Times and run IDs vary. A check result describes one observation. The `exit` row ends that invocation.

## Inputs

Run `bun packages/gh-wait-view/src/main.ts --help` for the synopsis. All three inputs in Table 1 are optional.

| Option | Input and default |
| --- | --- |
| `--history DIR` | Directory of daily `YYYY-MM-DD.jsonl` files. Defaults to `PARLEY_VOUS_HISTORY`, then `parley-vous/history` under `XDG_STATE_HOME` or `~/.local/state`. |
| `--dag FILE` | Taskalisk dependency graph in JSON. Omit it for history alone. |
| `--focus OWNER/REPO#N` | Initial graph node. Without a matching node the viewer uses the first node. |

_Table 1. Only the graph file enables task navigation. History works independently._

The [sample graph](../../examples/tasks.json) shows the required structure. Use 1 to 10,000 nodes with unique `id` values and a `state` of lowercase letters, underscores or hyphens. Optional `title` and `status` are strings or null. The viewer rejects `untrusted: true`, undeclared endpoints and files over 8 MiB. Each of up to 50,000 `edges.declared` entries points `from` a prerequisite `to` its dependent.

## Controls

Selection changes the title below the graph. Focus determines which neighborhood stays on screen. Table 2 shows how to change each.

| Keys | Effect |
| --- | --- |
| `↑` or `↓` | Select a parent or child. |
| `←` or `→` | Move the selection left or right. |
| `Enter` | Center the graph on the selected task. |
| `+` or `=`, then `-` to reverse | Increase or decrease the radius from one to three hops. |
| `[` or `]` | Move one history record older or newer. Repeat `]` until **following** appears. |
| `q` or `Ctrl+C` | Quit the viewer. A separate waiter keeps running. |

_Table 2. Graph controls affect the upper pane. History keys work in both layouts._

The **unlocks** badge means the snapshot shows no other unfinished prerequisite for that blocked successor. **1 more** means one other remains. Check current readiness in Taskalisk before dispatch.

## Missing or stale data

The first read happens at startup. **Waiting for history…** means the viewer has no complete rows to show. Check the directory and the final newline in the newest file. The viewer reads up to 512 KiB from each of the two newest daily files, removes duplicate run and sequence pairs, and keeps the last 100 display rows.

**History stale** or **DAG stale** means a read failed. The viewer keeps the previous data if available. A count of **invalid lines** means it skipped malformed records. Write a complete replacement graph and rename it over the watched file. Verify that the warning clears on refresh.

**Selection removed** means a refreshed graph lost the selection or focus. Select an available task and press `Enter`. **Large slice** limits a neighborhood over 80 nodes to the focus. Reduce the radius with `-` to see fewer neighbors.

If the graph still looks wrong, compare it with the [viewer test cases](test-plan.md).
