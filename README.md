---
title: gh-wait
summary: Follow checks or reviews on a specific GitHub pull request revision and watch the run alongside its Taskalisk dependencies.
type: how-to
created: 2026-12-14T02:40:00Z
visibility: public
---

# gh-wait

Use `gh-wait` to wait for a GitHub pull request at a fixed commit. Open `gh-wait-view` in another terminal to see Parley-vous events alongside the Taskalisk dependency graph.

## Run a wait

Install Bun and authenticate GitHub CLI with access to the repository. Check that `gh event listen --help` works. Keep a sibling checkout of [Parley-vous](https://github.com/flyingrobots/parley-vous) with its writer under `../parley-vous/packages/parley-vous`. Run Listing 1 from this checkout, substituting your pull request URL and intended full commit hash.

```sh
bun install --frozen-lockfile
export PARLEY_VOUS_HISTORY="$HOME/.local/state/gh-wait/history"
pr=https://github.com/flyingrobots/bijou/pull/1238
head=661842116a1912595dbc3035040fcfca9fc4f76b
bun src/main.ts checks "$pr" --head "$head" --timeout 1800 --human
```

_Listing 1. The wait ends if the pull request moves to another commit._

Listing 2 shows the result observed while this revision was open. Omit `--human` to receive newline-delimited JSON records.

```text
https://github.com/flyingrobots/bijou/pull/1238  66184211  passed  (observed 33, pending 0)
```

_Listing 2. All 33 reported checks had finished and at least one succeeded._

For a review, run `bun src/main.ts review "$pr" --head "$head" --by LOGIN` with the reviewer's GitHub login. A submitted comment, approval or request for changes on this commit satisfies the wait. Check the decision separately before merging.

The waiter reads GitHub on listener attachment and relevant events. It depends on event delivery. A local clock check runs once a second. A gap of five seconds or more can indicate laptop sleep or a stalled process. On a gap or a process resume signal (`SIGCONT`), the waiter checks GitHub immediately if time remains. If the condition is still pending or the network is unavailable, it reconnects and checks again on attachment. Sleep counts toward the original wall-clock deadline. At timeout or disconnection the waiter makes one final read of the pinned revision, which can take up to 30 additional seconds. The result describes the state observed then. It does not establish when the event occurred. An unsuccessful final read returns unavailable. A passing result covers the checks reported at observation time. Skipped and neutral results alone cannot pass. Later checks and branch protection require separate verification.

## Watch the run

In a second terminal, run Listing 3 from the same checkout. Supply an existing Taskalisk graph file. Omit both graph options for history alone.

```sh
bun src/view/main.ts --history "$HOME/.local/state/gh-wait/history" \
  --dag ./dag.json --focus flyingrobots/bijou#1229
```

_Listing 3. The upper pane shows one hop around the focused issue. The lower pane follows local history._

Use the arrows to select a node and Enter to center it. Press `+` or `-` for one to three hops. Press `[` for older records and `]` to return to the latest. Press `q` to quit.

Replace the snapshot atomically at the same path to refresh it. The viewer checks local files every 1.5 seconds and retains the last valid graph with a stale warning on read failure. The timestamp is the file modification time in UTC. The viewer never runs Taskalisk or contacts GitHub. An `unlocks` badge describes declared prerequisites in that snapshot. Confirm readiness with Taskalisk before dispatch.

The viewer reads up to 512 KiB from each of the two newest daily history files and shows up to 100 complete records. Without `--history`, it uses `PARLEY_VOUS_HISTORY` or the Parley-vous history directory under `XDG_STATE_HOME` (default `~/.local/state`).

## Interpret the exit status

The timeout defaults to 1,800 seconds and accepts 1 through 86,400 seconds. Table 1 lists the waiter outcomes.

| Exit | Meaning |
| --- | --- |
| 0 | Checks passed or the requested review was submitted |
| 1 | A check failed or no check succeeded after completion |
| 2 | GitHub observation unavailable |
| 3 | Invalid arguments |
| 4 | Protocol error |
| 5 | Head changed |
| 6 | Pull request closed or merged |
| 8 | Deadline reached and the final read still shows pending work |
| 9 | Listener disconnected |
| 130 | Interrupted |

_Table 1. Recheck the intended commit before retrying a superseded wait._

## Verify a change

Run `bun run check`, `bun run lint` and `bun test`. The test suite uses a local GitHub CLI fixture.
