---
name: gh-wait
description: Wait on a GitHub pull request's CI checks or bot review with gh-wait. Use whenever you are about to wait for PR checks to finish, wait for a review bot to review, or find out "is CI done yet", instead of polling `gh pr checks`, `gh run watch` or a hand-rolled `gh event listen`.
---

# gh-wait

`gh-wait` waits on one pinned commit of one pull request and ends with one outcome and one exit status. It listens for GitHub events and re-reads the pull request after each one, so it costs nothing while idle and never reports on a commit you did not name. Reach for it every time you would otherwise loop on `gh pr checks`, `gh run watch` or `sleep`.

## Before the first wait

Run `command -v gh-wait`. If it prints nothing, gh-wait is not installed. Install it with Rust/Cargo and Git available:

```sh
git clone https://github.com/flyingrobots/gh-wait.git
cd gh-wait && ./install.sh
```

Or install the standalone binary directly with Cargo:

```sh
cargo install gh-wait
```

The installer builds standalone Rust binaries into `~/.gh-wait/bin` and links them from `~/.local/bin`; if that directory is not on `PATH`, it prints the `export` line to add. `gh` must be authenticated with read access, and `gh event listen --help` must work (it is a preview command of the GitHub CLI).

## Pin the commit

Every wait names the full 40-digit head SHA with `--head`. Read it once, right before waiting:

```sh
head=$(gh pr view 12 --repo OWNER/REPO --json headRefOid -q .headRefOid)
```

The pin is the point: if anyone pushes, the wait ends `superseded` rather than reporting on code you did not push. After your own push, read the SHA again and start a new wait.

## Wait for checks

```sh
gh-wait checks https://github.com/OWNER/REPO/pull/12 --head "$head" \
  --expect "Type check, format and tests" --expect "Dependency policy" --timeout 1800
```

Name every check that must pass with one `--expect` each. Right after a push GitHub may report only a fast check, such as a review bot that skips at once, before the CI workflows have registered theirs. Without `--expect`, gh-wait decides on that partial set: `no_success` when the lone check skipped, or `passed` when it succeeded, about a CI run that has not started. A named check that has not reported yet counts as pending, so the wait stays open until it appears and finishes. Names match the check-run name or status context exactly, including case. Find them on a commit where CI already ran (`gh pr checks 12 --repo OWNER/REPO`), from the job `name:` fields in `.github/workflows/`, or from branch protection. A misspelled name never reports, and the wait ends in `timeout`.

## Wait for a review

```sh
gh-wait review https://github.com/OWNER/REPO/pull/12 --head "$head" --by coderabbitai --timeout 1800
```

`--by` must be the login of the account that actually reviews this repository. Read it from the pull request's earlier reviews before waiting:

```sh
gh pr view 12 --repo OWNER/REPO --json reviews -q '.reviews[].author.login' | sort -u
```

Use the login as that prints it; gh-wait ignores case when matching, but every other character must match. A guessed login, or a bot that does not review this repository, never matches, and the wait only ends at `timeout`. Only a review submitted on the pinned commit counts; a review of an earlier commit does not. A review that requests changes still ends the wait as `reviewed`: read the review itself to learn the verdict.

## Run it in the background

A wait can last many minutes. Start gh-wait as a background command and wait for its completion notification; do not poll its output or re-run it on a timer. Its exit status is the answer. In JSON output the terminal observation is the last record with `"event": "result"`; an `end` record follows it. With `--human`, the terminal observation is the last result line; on a non-zero exit an `end: status N; receipt at …` line follows it.

## Read the result

Output is JSON Lines by default, one record per observation, with schema `gh-wait.snapshot` on `result` records; parse those in scripts. Add `--human` for one readable line per observation, such as `https://github.com/OWNER/REPO/pull/12  a5d53236  passed  (observed 2, pending 0)`. `observed` counts reported checks (or reviews), and `pending` counts unfinished checks plus `--expect` names not yet reported.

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

`--timeout` takes 1 to 86400 seconds and defaults to 1800. Sleep counts against it, and at the deadline gh-wait makes one final read, so a check that passed while the machine slept is still reported as `passed`. No exit status grants merge authority: exit 0 says what GitHub reported, not that branch protection is satisfied.
