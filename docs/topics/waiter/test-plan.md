---
title: Waiter test plan
summary: Trace each wait decision to an executable case and expected outcome.
type: reference
created: 2026-12-15T08:52:00Z
visibility: public
---

# Waiter test plan

Use Table 1 when changing the [waiter contract](README.md). Covered means the named automated test checks the stated result. The cases use local data.

| ID | Case | Expected result | Evidence | Status |
| --- | --- | --- | --- | --- |
| W-01 | Empty check set or failure plus pending | `waiting` | [waits for the whole set and refuses empty evidence](../../../tests/wait.test.ts) | Covered |
| W-02 | Skipped and neutral alone, then with a success | `no_success`, then `passed` | [waits for the whole set and refuses empty evidence](../../../tests/wait.test.ts) | Covered |
| W-03 | Changed revision or closed request | `superseded` or `closed` | [terminates on a moved head or closed pull request](../../../tests/wait.test.ts) | Covered |
| W-04 | Review on a different commit | `waiting` | [only counts submitted reviews from the requested account on this revision](../../../tests/wait.test.ts) | Covered |
| W-05 | GitHub changes the total between pages | Decoder throws | [combines pages and rejects count drift instead of claiming a partial pass](../../../tests/wait.test.ts) | Covered |
| W-06 | Process resumes with a missed successful check | Two reads, `waiting` then `passed`, exit 0 | [reconciles on process resume before a replacement listener can attach](../../../tests/cli.test.ts) | Covered |
| W-07 | Clock advances five seconds, then past deadline | `reattach` before deadline, `timeout` at deadline | [reattaches after a gap unless the wall deadline already passed](../../../tests/wait.test.ts) | Covered |
| W-08 | Final read fails | `unavailable`, exit 2 | [reconciles once on timeout after offline](../../../tests/cli.test.ts) | Covered |
| W-09 | Invalid URL | `startup.failed` on standard error, exit 3 | [reports invalid arguments using the protocol](../../../tests/cli.test.ts) | Covered |
| W-10 | Pending check followed by success | Schema-valid records, `waiting` then `passed` and exit 0 | [observes a pending check and wakes on a suite event, leaving a real stream and receipt](../../../tests/cli.test.ts) | Covered |
| W-11 | An expected check has not reported, though other checks finished or succeeded | `waiting`, counted in `pending` | [keeps waiting while an expected check has not reported, whatever else finished](../../../tests/wait.test.ts) and [counts an expected check that has not reported as pending](../../../tests/wait.test.ts) | Covered |
| W-12 | Every expected check reported | The whole set decides: `passed`, `waiting` or `failed` | [decides on the whole set once every expected check has reported](../../../tests/wait.test.ts) | Covered |
| W-13 | A bot skips at once, then CI registers and succeeds | With `--expect ci`: `waiting` then `passed`, exit 0. Without: `no_success`, exit 1 | [waits for an expected check that registers after a bot already skipped](../../../tests/cli.test.ts) and [answers on the reported set when no check is expected, even before CI registers](../../../tests/cli.test.ts) | Covered |
| W-14 | Empty, repeated, multi-line, over-long, space-padded or flag-like (`--…`) `--expect`, or `--expect` with `review` | Startup refusal | [rejects expectations that cannot name one check](../../../tests/wait.test.ts) | Covered |
| W-15 | Check-run and status-context names | Decoded as each check's name | [reads each check's name from check runs and status contexts](../../../tests/wait.test.ts) | Covered |
| W-16 | Through the fake port, a bot skips and the expected check registers on the next read | `waiting` on attach with `pending` 1, then `passed`, exit 0, two reads | [waits through the adapter for an expected check that registers late](../../../tests/waiter.test.ts) | Covered |
| W-17 | Through the fake port, the head moves | `superseded`, exit 5 | [stops as superseded when the adapter reports another head](../../../tests/waiter.test.ts) | Covered |
| W-18 | Through the fake port, the subscription drops while pending | One final read, `disconnected` with an error record, exit 9 | [reads once more after a dropped subscription and reports it if still pending](../../../tests/waiter.test.ts) | Covered |
| W-19 | Through the fake port, the subscription drops and the final read succeeds | `passed`, exit 0 | [lets the final read after a dropped subscription decide](../../../tests/waiter.test.ts) | Covered |
| W-20 | An Actions job is canceled, then replaced twice across pages | In either order, with or without `--expect`, one pending job then one success, exit 0 | [counts only the current Actions job across pages in either order](../../../tests/waiter.test.ts) | Covered |
| W-21 | The latest run is canceled or fails | One observed job, `failed`, exit 1 | [keeps a current cancellation or failure](../../../tests/waiter.test.ts) | Covered |
| W-22 | A different workflow, event, provider or ambiguous job shares a name | The failure still counts | [keeps independent and ambiguous same-name failures](../../../tests/waiter.test.ts) | Covered |

_Table 1. The timer decision in W-07 starts reconciliation. W-08 shows why a final read can change the terminal outcome._

Run the [verification workflow](../../workflows/verification/README.md) before relying on these cases. A simulated clock gap does not verify a physical laptop wake.
