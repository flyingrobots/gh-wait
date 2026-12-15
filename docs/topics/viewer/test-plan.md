---
title: Viewer test plan
summary: Check graph selection and history behavior against local fixtures.
type: reference
created: 2026-12-15T08:52:00Z
visibility: public
---

# Viewer test plan

Use Table 1 to check the [viewer](README.md) after changing graph or history handling. Covered means the named automated test asserts the expected result. Manual means you need to check the screen yourself.

| ID | Case | Expected result | Evidence | Status |
| --- | --- | --- | --- | --- |
| V-01 | Blocked successors with zero or one remaining prerequisite | `unlocks` and `1 more` respectively | [labels one hop without granting readiness from a partial graph](../../../tests/view.test.ts) | Covered |
| V-02 | Reorder nodes, then remove the selected node | Keep its ID, then return to the home node with `lost` true | [preserves selected identity across reordered snapshots and falls back visibly when removed](../../../tests/view.test.ts) | Covered |
| V-03 | Duplicate ID or unknown endpoint | Parser throws | [refuses invalid endpoints and duplicate IDs](../../../tests/view.test.ts) | Covered |
| V-04 | Duplicate line, malformed line and incomplete tail | One row, one invalid line and no extra payload | [ignores incomplete tail records and never displays arbitrary payloads](../../../tests/view.test.ts) | Covered |
| V-05 | Invalid graph during history rotation, then valid replacement | Keep graph with `DAG stale`, then clear warning and show three rows | [keeps the last valid graph through bad writes while history rotates independently](../../../tests/refresh.test.ts) | Covered |
| V-06 | Select the child and press `Enter` | Focus changes to `example/widgets#2` | [Inspect the result](../../../README.md#inspect-the-result) | Manual |

_Table 1. A failed graph refresh must leave valid history readable._

Use the [verification workflow](../../workflows/verification/README.md) for the automated checks. Compare the initial frame with the [terminal capture](README.md#screen) before testing navigation.
