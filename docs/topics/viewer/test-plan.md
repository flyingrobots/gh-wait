---
title: Viewer test plan
summary: Check graph selection and history behavior against local fixtures.
type: reference
created: 2026-12-15T08:52:00Z
updated: 2026-12-28T22:00:00-08:00
visibility: public
authors:
  - James Ross
  - Antigravity
---

# Viewer test plan

Use Table 1 to check the [viewer](README.md) after changing graph or history handling. Covered means the named automated Rust test asserts the expected result. Manual means you need to check the screen yourself.

| ID | Case | Expected result | Evidence | Status |
| --- | --- | --- | --- | --- |
| V-01 | Blocked successors with zero or one remaining prerequisite | `unlocks` and `1 more` respectively | [`slice_labels_one_hop_badges_and_ghosts_without_granting_readiness`](../../../crates/gh-wait-domain/tests/view_model.rs) | Covered |
| V-02 | Reorder nodes, then remove the selected node | Keep its ID, then return to the home node with `lost` true | [`move_focus_preserves_selection_across_reordered_snapshots_and_marks_lost_when_removed`](../../../crates/gh-wait-domain/tests/view_model.rs) | Covered |
| V-03 | Duplicate ID or unknown endpoint | Parser rejects input | [`parse_graph_rejects_undeclared_endpoints_and_duplicate_ids`](../../../crates/gh-wait-domain/tests/view_model.rs) | Covered |
| V-04 | Duplicate line, malformed line and incomplete tail | One row, one invalid line and no extra payload | [`history_deduplicates_ignores_incomplete_tail_counts_invalid_and_strips_extra_fields`](../../../crates/gh-wait-domain/tests/view_model.rs) | Covered |
| V-05 | Invalid graph during history rotation, then valid replacement | Keep graph with `DAG stale`, then clear warning and show three rows | [`v05_keeps_last_valid_graph_through_bad_writes_while_history_rotates_independently`](../../../crates/gh-wait-adapters/tests/view_fs_refresh.rs) | Covered |
| V-06 | Select the child and press `Enter` | Focus changes to `example/widgets#2` | [`keyboard_controls_navigate_graph_adjust_hops_scroll_history_and_quit`](../../../crates/gh-wait-view/tests/tui_and_cli.rs) and [Inspect the result](../../../README.md#inspect-the-result) | Covered |

_Table 1. Viewer contract ledger mapping requirement IDs to automated Rust tests. A failed graph refresh must leave valid history readable._

Use the [verification workflow](../../workflows/verification/README.md) for the automated checks. Compare the initial frame with the [terminal capture](README.md#screen) before testing navigation.
