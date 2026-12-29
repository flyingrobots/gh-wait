---
title: gh-wait command reference
summary: Choose a pinned wait and interpret its last observation and exit status.
type: reference
created: 2026-12-15T08:52:00Z
updated: 2026-12-28T22:00:00-08:00
visibility: public
authors:
  - James Ross
  - Antigravity
---

# gh-wait command reference

Use [checks](#checks) for the check set and [review](#review) for a submission from one account. Both commands stop if the pull request moves to a different commit. See [exit status](#exit-status) before retrying.

## Checks

[Install `gh-wait`](../../../README.md#install) and authenticate GitHub CLI with read access. Verify that `gh event listen --help` works. Set `PR_URL` to the canonical pull request URL and `HEAD_SHA` to the full revision you intend to observe. Listing 1 uses your values.

```sh
gh-wait checks "${PR_URL:?set the GitHub pull request URL}" \
  --head "${HEAD_SHA:?set the full commit SHA}" --timeout 1800 --human
```

_Listing 1. The waiter follows the pinned revision for up to 1,800 seconds before its final read._

An empty check set or any pending check keeps the wait open. Once all checks finish, the set passes if at least one succeeded and the rest succeeded, skipped or returned neutral. The [local example](../../../README.md#try-a-check-locally) shows the output. Later checks and branch protection still need separate verification.

On the pinned commit, GitHub can report several runs of the same Actions job. When the workflow ID, event and job name match, the waiter uses the highest run number across all pages. A pending replacement keeps the wait open. A cancellation in the latest run fails the wait.

If a job name appears more than once in any one run, the waiter keeps every entry for that group. Checks without workflow identity, checks from other apps and commit statuses also count separately. The observed and pending counts use this effective set.

### Expect named checks

Right after a push, GitHub can report a fast app check before the CI workflows register their own. When `--expect` is omitted and the reported set contains only `SKIPPED` or `NEUTRAL` checks, the waiter keeps listening for a bounded 30-second registration grace window (capped by `--timeout`) before concluding `no_success`, so late GitHub Actions workflows can register without exiting prematurely. A fast check that already returned `SUCCESS` still ends the wait immediately as `passed`, so `--expect` remains necessary whenever a fast passing check can beat slower required workflows.

Name the checks the revision must report with `--expect`, once per check, as Listing 2 shows. The wait stays open until every named check has reported and the whole set has finished, and once every expected check has reported with only `SKIPPED` or `NEUTRAL` conclusions the waiter returns `no_success` immediately without waiting for the registration grace window. A named check that has not reported counts toward `pending`. Names match GitHub's check-run name or status context exactly, including case.

```sh
gh-wait checks "${PR_URL:?set the GitHub pull request URL}" \
  --head "${HEAD_SHA:?set the full commit SHA}" \
  --expect "Rust quality gates" --expect "Dependency policy" --human
```

_Listing 2. Two named checks must report before the waiter decides._

Without `--expect`, the waiter decides on whatever set GitHub reports. A check named but never reported ends in `timeout`, so the name has to match exactly.

## Review

Set `REVIEWER` to a GitHub login. Listing 3 uses the same URL and commit as Listing 1.

```sh
gh-wait review "${PR_URL:?set the GitHub pull request URL}" \
  --head "${HEAD_SHA:?set the full commit SHA}" \
  --by "${REVIEWER:?set the reviewer login}" --human
```

_Listing 3. A matching submitted review ends the wait even when the reviewer requests changes._

A review in state `APPROVED`, `COMMENTED` or `CHANGES_REQUESTED` on that commit yields `reviewed`. Inspect the verdict and findings before deciding what to do next.

## Run

Wait locally for a GitHub Actions workflow run to complete without burning agent turns on timers or manual polls using the illustrative command in Listing 4.

```sh
RUN_URL="${RUN_URL:?set RUN_URL to https://github.com/example/widgets/actions/runs/123456}"

gh-wait run "$RUN_URL" \
  --timeout 1800 --interval 30 --human
```

_Listing 4. Illustrative GitHub Actions workflow run wait. Polling stays inside `gh-wait` at `--interval` seconds until the run finishes or the deadline expires._

Exits `0` on `success`, `1` on `failure` / `cancelled` / `skipped` / `neutral`, `2` on GitHub read failure, `8` on timeout, and `130` on interrupt.

## Commit

Wait locally for all check-runs on a commit SHA to complete using the illustrative command in Listing 5.

```sh
COMMIT_SHA="${COMMIT_SHA:?set COMMIT_SHA to the full 40-hex commit SHA}"

gh-wait commit example/widgets --sha "$COMMIT_SHA" \
  --timeout 1800 --interval 30 --human
```

_Listing 5. Illustrative commit check-run rollup wait. Replace `example/widgets` with your `owner/repo` slug or repository URL._

Accepts `owner/repo` or `https://github.com/owner/repo` with a required 40-hex `--sha`. Exits `0` when all checks complete with at least one `success` and the rest `success` / `skipped` / `neutral`, `1` on any other conclusion or `no_success`, `2` on GitHub read failure, `8` on timeout, and `130` on interrupt.

## Tag

Wait locally for a GitHub tag reference to appear using the illustrative command in Listing 6.

```sh
TAG_NAME="${TAG_NAME:?set TAG_NAME to the expected git tag, e.g. v0.2.0}"

gh-wait tag example/widgets "$TAG_NAME" \
  --timeout 1800 --interval 30 --human
```

_Listing 6. Illustrative GitHub tag appearance wait. Replace `example/widgets` with your repository slug._

Exits `0` when the tag appears, `2` on non-404 GitHub read failure, `8` on timeout, and `130` on interrupt.

## Arguments

Place the URL immediately after the command. Use `https://github.com/OWNER/REPO/pull/NUMBER` with a positive decimal number through 2147483647 and no trailing slash. Table 1 lists the options.

| Option | Meaning |
| --- | --- |
| `--head SHA` | Required 40 hexadecimal digits. The waiter normalizes the hash to lowercase. |
| `--by LOGIN` | Required only for `review`. Starts with a letter or digit, accepts letters, digits and hyphens, and permits a final `[bot]`. Matching ignores case. |
| `--expect NAME` | Only for `checks`. Repeat once per check name, which must be unique, one line, at most 255 characters, without surrounding spaces, and not start with `--`. See [expect named checks](#expect-named-checks). |
| `--timeout SECONDS` | Decimal integer from 1 to 86400 without leading zeros. Defaults to 1800. |
| `--human` or `--humanize` | Show a summary instead of newline-delimited JSON on the terminal. |
| `--help`, `-h` or `--schema` | Ask the Parley-vous writer for command or schema information. |
| `--dry-run` | The writer skips retention deletion. The waiter still contacts GitHub. |

_Table 1. The commit and reviewer identify the evidence to inspect. Output options change how you read it._

Supply each wait option once, except `--expect`. The writer retains up to 100 run receipts under normal retention. Set `PARLEY_VOUS_HISTORY` to the directory you want the [history viewer](../viewer/README.md) to follow.

## Resume after sleep

An attached listener reads GitHub on attachment and relevant events. A local watchdog checks the wall clock every second. A gap of at least five seconds or a `SIGCONT` process signal prompts an immediate read if time remains. A gap alone cannot identify the cause.

If the read fails or work remains pending, the waiter reconnects and reads again on attachment. Sleep counts toward the original deadline. At timeout, disconnection, or an unavailable event stream termination, a final reconciliation read can take up to 30 additional seconds so completed checks still resolve accurately. A result found then describes the state at observation time. It cannot establish whether the condition was met before the deadline.

## Result records

For automation, omit `--human` and read the [snapshot schema](../../../crates/gh-wait-schema/schemas/gh-wait.snapshot.schema.json). Table 2 describes `gh-wait.snapshot` version `1.1.0`. Other Parley-vous records include startup, error and end events.

| Fields | Interpretation |
| --- | --- |
| `event`, `_schema` | Select `result` records with `id: "gh-wait.snapshot"` and `version: "1.1.0"`. |
| `run`, `seq`, `t` | Run identifier, sequence number and record time in Unix milliseconds. |
| `pr`, `head`, `actual` | Requested URL and commit. The optional actual head identifies the observed revision. |
| `trigger`, `outcome` | `attach` or `event` can report `waiting`. Read `stop` for the terminal result. |
| `count`, `pending` | Number of observed checks or reviews, and number of pending checks, including expected checks that have not reported. Review counts include other accounts and revisions. |
| `waiting_for`, `eta` | Optional pending-item breakdown and median/p90 ETA summary computed from recent successful GitHub Actions durations. |

_Table 2. Match the run and revision before using the terminal result. A review count alone cannot identify the requested review._

A missing snapshot can produce zero counts. Check the outcome and the final process status before treating those counts as evidence.

## Exit status

Table 3 distinguishes a negative result from an observation failure. The waiter checks the revision before checking whether the pull request remains open.

| Exit | Outcome | Response |
| --- | --- | --- |
| 0 | `passed` or `reviewed` | Inspect the matching evidence. |
| 1 | `failed` or `no_success` | Inspect failed checks or a set containing only skipped and neutral checks. |
| 2 | `unavailable` | Check connectivity, authentication and completeness of the GitHub response. |
| 3 | Startup failure | Correct invalid arguments or the startup problem reported on standard error. |
| 4 | Protocol failure | Inspect writer errors before consuming the output. |
| 5 | `superseded` | Reconfirm which commit to follow. |
| 6 | `closed` | Check whether the pull request merged or closed without merging. |
| 8 | `timeout` | The final read still found no qualifying result. |
| 9 | `disconnected` | The listener ended and the final read still showed pending work. |
| 130 | `interrupted` | Check who stopped the wait before restarting it. |

_Table 3. Only exit 0 confirms a qualifying observation. No exit code grants merge authority._

For the exact cases behind these decisions, see the [waiter test plan](test-plan.md).
