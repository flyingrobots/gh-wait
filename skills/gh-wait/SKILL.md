---
name: gh-wait
description: Wait on a GitHub pull request's CI checks or bot review with gh-wait. Use whenever you are about to wait for PR checks to finish, wait for a review bot to review, or find out "is CI done yet", instead of polling `gh pr checks`, `gh run watch` or a hand-rolled `gh event listen`.
---

# gh-wait

`gh-wait` waits on one pinned commit of one pull request and ends with one outcome and one exit status. It listens for GitHub events and re-reads the pull request after each one, so it costs nothing while idle and never reports on a commit you did not name. Reach for it every time you would otherwise loop on `gh pr checks`, `gh run watch`, or `sleep`.

## Before the first wait

Run `command -v gh-wait` (or `gh wait --version`) to see which variant is installed. If neither is available, install the prebuilt GitHub CLI extension with zero Rust toolchain using the runnable command in Listing 1.

```sh
gh extension install flyingrobots/gh-wait
```

_Listing 1. Runnable GitHub CLI extension installation (`gh wait ...`). Upgrade with `gh extension upgrade gh-wait`._

Alternatively, build standalone `gh-wait` and `gh-wait-view` binaries from a checkout with Rust/Cargo and Git available using the runnable commands in Listing 2.

```sh
git clone https://github.com/flyingrobots/gh-wait.git
cd gh-wait && ./install.sh
```

_Listing 2. Runnable source installation of standalone `gh-wait` and `gh-wait-view` binaries. The installer builds into `~/.gh-wait/bin` and symlinks into `~/.local/bin`._

When only the GitHub CLI extension is installed (`gh-wait` is not on `PATH`), substitute `gh wait` for `gh-wait` in every wait command below (for example, `gh wait checks ...` and `gh wait review ...`). Before running a live wait, confirm `gh auth status` succeeds with read access and `gh event listen --help` works (it is a preview command of the GitHub CLI).

## Pin the commit

Every wait names the full 40-digit head SHA with `--head`. Read it once right before waiting using the illustrative command in Listing 3.

```sh
REPO="${REPO:?set REPO to owner/repo}"
PR_NUM="${PR_NUM:?set PR_NUM to the pull request number}"

head=$(gh pr view "$PR_NUM" --repo "$REPO" --json headRefOid -q .headRefOid)
```

_Listing 3. Illustrative commit-SHA lookup before waiting. Pinning the SHA ensures `gh-wait` exits `superseded` (`5`) if another commit lands mid-wait._

After pushing a new commit yourself, read the SHA again and start a new wait.

## Wait for checks

Start a commit-pinned check wait with one `--expect` flag per required check using the illustrative command in Listing 4.

```sh
PR_URL="${PR_URL:?set PR_URL to https://github.com/owner/repo/pull/N}"
HEAD_SHA="${HEAD_SHA:?set HEAD_SHA to the 40-hex commit SHA}"

gh-wait checks "$PR_URL" --head "$HEAD_SHA" \
  --expect "Type check, format and tests" --expect "Dependency policy" --timeout 1800
```

_Listing 4. Illustrative commit-pinned check wait with `--expect` coverage. Unreported expected checks stay pending so fast bot checks cannot close the wait early._

Name every check that must pass with one `--expect` each. Right after a push GitHub may report only a fast check, such as a review bot that skips at once, before CI workflows register theirs; without `--expect`, `gh-wait` holds a bounded 30-second registration grace window when only `SKIPPED` or `NEUTRAL` checks report, while a fast passing check still ends the wait immediately as `passed`. Names match the check-run name or status context exactly, including case; find them from `gh pr checks`, job `name:` fields in `.github/workflows/`, or branch protection. A misspelled name never reports and ends in `timeout`.

## Wait for a review

Wait for a specific reviewer account on the pinned commit using the illustrative command in Listing 5.

```sh
PR_URL="${PR_URL:?set PR_URL to https://github.com/owner/repo/pull/N}"
HEAD_SHA="${HEAD_SHA:?set HEAD_SHA to the 40-hex commit SHA}"
REVIEWER="${REVIEWER:?set REVIEWER to the exact GitHub reviewer login}"

gh-wait review "$PR_URL" --head "$HEAD_SHA" --by "$REVIEWER" --timeout 1800
```

_Listing 5. Illustrative commit-pinned review wait. Only reviews submitted on the pinned commit satisfy the wait._

`--by` must match the exact login of the account that reviews this repository. Read existing reviewer logins from earlier pull request reviews using the illustrative command in Listing 6.

```sh
REPO="${REPO:?set REPO to owner/repo}"
PR_NUM="${PR_NUM:?set PR_NUM to the pull request number}"

gh pr view "$PR_NUM" --repo "$REPO" --json reviews -q '.reviews[].author.login' | sort -u
```

_Listing 6. Illustrative reviewer login discovery. `gh-wait` matches logins case-insensitively, while every other character must match exactly._

A guessed login never matches and waits until `timeout`. A review requesting changes still ends the wait as `reviewed`; read the review body to learn the verdict.

## Run it in the background

A wait can last many minutes. Start `gh-wait` as a background command and wait for its completion notification; never poll its output or re-run it on a timer. Its exit status is the answer: in JSON output the terminal observation is the last record with `"event": "result"` followed by `end`; with `--human`, the terminal observation is the last result line followed by `end: status N; receipt at ...` on non-zero exit.

## Read the result

Output is JSON Lines by default, one record per observation, with schema `gh-wait.snapshot` on `result` records; parse those in scripts. Add `--human` for one readable line per observation, such as `https://github.com/example/widgets/pull/12  a5d53236  passed  (observed 2, pending 0)`, where `observed` counts reported checks or reviews and `pending` counts unfinished checks plus `--expect` names not yet reported. Table 1 maps every exit status to its outcome and next step.

| Exit | Outcome | What to do |
| --- | --- | --- |
| 0 | `passed` or `reviewed` | Proceed: every check finished, at least one succeeded and none failed; or the review arrived. |
| 1 | `failed` or `no_success` | Inspect the failing checks. `no_success` means everything finished as skipped or neutral, so nothing passed. |
| 2 | `unavailable` | GitHub could not be read: check connectivity and `gh auth status`. |
| 3 | startup failure | Fix the arguments; the reason is on standard error. |
| 4 | protocol failure | The output writer failed; do not trust the output. |
| 5 | `superseded` | The pull request moved to another commit. Re-read the head and decide whether to wait again. |
| 6 | `closed` | The pull request was merged or closed. |
| 8 | `timeout` | The deadline passed and a final read still found no answer. Check the `--expect` names or the `--by` login before retrying. |
| 9 | `disconnected` | The event listener ended with work still pending. Wait again. |
| 130 | `interrupted` | Someone stopped the wait. |

_Table 1. Exit statuses and outcomes emitted by `gh-wait`. No exit status grants merge authority; exit `0` reports only what GitHub returned._

`--timeout` takes `1` to `86400` seconds and defaults to `1800`. Machine sleep counts against the deadline, and at timeout `gh-wait` performs one final read so a check that passed during sleep still reports `passed`.
