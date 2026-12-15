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

_Table 1. The timer decision in W-07 starts reconciliation. W-08 shows why a final read can change the terminal outcome._

Run the [verification workflow](../../workflows/verification/README.md) before relying on these cases. A simulated clock gap does not verify a physical laptop wake.
