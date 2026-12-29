---
title: Waiter test plan
summary: Trace each wait decision to an executable case and expected outcome.
type: reference
created: 2026-12-15T08:52:00Z
updated: 2026-12-28T22:00:00-08:00
visibility: public
authors:
  - James Ross
  - Antigravity
---

# Waiter test plan

Use Table 1 when changing the [waiter contract](README.md). Covered means the named automated Rust test checks the stated result. Every case uses offline local fixtures or fake ports.

| ID | Case | Expected result | Evidence | Status |
| --- | --- | --- | --- | --- |
| W-01 | Empty check set or failure plus pending | `waiting` | [`w01_w02_waits_for_whole_set_refuses_empty_and_maps_conclusions`](../../../crates/gh-wait-domain/tests/wait_decision.rs) | Covered |
| W-02 | Skipped and neutral alone, then with a success | `no_success`, then `passed` | [`w01_w02_waits_for_whole_set_refuses_empty_and_maps_conclusions`](../../../crates/gh-wait-domain/tests/wait_decision.rs) | Covered |
| W-03 | Changed revision or closed request | `superseded` or `closed` | [`w03_terminates_on_moved_head_or_closed_pull_request`](../../../crates/gh-wait-domain/tests/wait_decision.rs) | Covered |
| W-04 | Review on a different commit | `waiting` | [`w04_only_counts_submitted_reviews_from_requested_account_on_pinned_revision`](../../../crates/gh-wait-domain/tests/wait_decision.rs) | Covered |
| W-05 | GitHub changes the total between pages | Decoder returns error | [`decode_pr_pages_combines_pages_and_rejects_count_drift_w05`](../../../crates/gh-wait-adapters/tests/gh_pr_decode.rs) | Covered |
| W-06 | Process resumes with a missed successful check | Two reads, `waiting` then `passed`, exit 0 | [`reconciles_on_sigcont_and_exits_130_on_sigint`](../../../crates/gh-wait-cli/tests/cli_e2e.rs) | Covered |
| W-07 | Clock advances five seconds, then past deadline | `reattach` before deadline, `timeout` at deadline | [`w07_clock_action_reattaches_after_five_seconds_unless_deadline_passed`](../../../crates/gh-wait-domain/tests/wait_decision.rs) | Covered |
| W-08 | Final read fails | `unavailable`, exit 2 | [`reconciles_offline_final_read_as_unavailable_exit_2`](../../../crates/gh-wait-cli/tests/cli_e2e.rs) | Covered |
| W-09 | Invalid URL | `startup.failed` on standard error, exit 3 | [`reports_invalid_arguments_using_startup_failed_protocol`](../../../crates/gh-wait-cli/tests/cli_e2e.rs) | Covered |
| W-10 | Pending check followed by success | Schema-valid records, `waiting` then `passed` and exit 0 | [`observes_pending_check_and_wakes_on_suite_event_leaving_real_stream_and_receipt`](../../../crates/gh-wait-cli/tests/cli_e2e.rs) | Covered |
| W-11 | An expected check has not reported, though other checks finished or succeeded | `waiting`, counted in `pending` | [`w11_w12_w13_named_checks_expected_on_pinned_revision`](../../../crates/gh-wait-domain/tests/wait_decision.rs) | Covered |
| W-12 | Every expected check reported | The whole set decides: `passed`, `waiting` or `failed` | [`w11_w12_w13_named_checks_expected_on_pinned_revision`](../../../crates/gh-wait-domain/tests/wait_decision.rs) | Covered |
| W-13 | A bot skips at once, then CI registers and succeeds (or stays neutral past the 30s bare-check grace window) | With `--expect ci`: `waiting` then `passed`, exit 0. Without `--expect`: waits through bounded 30s grace for late CI (`passed`, exit 0), or exits `no_success` (exit 1) when no passing check registers | [`waits_for_expected_check_that_registers_after_bot_skipped`](../../../crates/gh-wait-cli/tests/cli_e2e.rs), [`waits_through_neutral_grace_window_when_no_check_expected_and_ci_registers_late`](../../../crates/gh-wait-cli/tests/cli_e2e.rs), and [`exits_no_success_when_only_skipped_or_neutral_checks_persist`](../../../crates/gh-wait-cli/tests/cli_e2e.rs) | Covered |
| W-14 | Empty, repeated, multi-line, over-long, space-padded or flag-like (`--...`) `--expect`, or `--expect` with `review` | Startup refusal | [`w14_rejects_invalid_pr_url_sha_timeout_and_reviewer_login`](../../../crates/gh-wait-domain/tests/wait_decision.rs) and [`w14_rejects_invalid_expect_check_names_including_control_chars`](../../../crates/gh-wait-domain/tests/wait_decision.rs) | Covered |
| W-15 | Check-run and status-context names | Decoded as each check's name | [`decode_pr_pages_maps_check_run_and_status_context_names_w15`](../../../crates/gh-wait-adapters/tests/gh_pr_decode.rs) | Covered |
| W-16 | Through the fake port, a bot skips and the expected check registers on the next read | `waiting` on attach with `pending` 1, then `passed`, exit 0, two reads | [`w16_waits_for_expected_check_that_registers_late`](../../../crates/gh-wait-domain/tests/orchestrator_tests/pr_tests.rs) | Covered |
| W-17 | Through the fake port, the head moves | `superseded`, exit 5 | [`w17_stops_as_superseded_when_head_moves`](../../../crates/gh-wait-domain/tests/orchestrator_tests/pr_tests.rs) | Covered |
| W-18 | Through the fake port, the subscription drops while pending | One final read, `disconnected` with an error record, exit 9 | [`w18_reads_once_more_after_dropped_subscription_and_reports_disconnected`](../../../crates/gh-wait-domain/tests/orchestrator_tests/pr_tests.rs) | Covered |
| W-19 | Through the fake port, the subscription drops and the final read succeeds | `passed`, exit 0 | [`w19_lets_final_read_after_dropped_subscription_decide`](../../../crates/gh-wait-domain/tests/orchestrator_tests/pr_tests.rs) | Covered |
| W-20 | An Actions job is canceled, then replaced twice across pages | In either order, with or without `--expect`, one pending job then one success, exit 0 | [`w20_counts_only_current_actions_job_in_either_order`](../../../crates/gh-wait-domain/tests/orchestrator_tests/pr_tests.rs) | Covered |
| W-21 | The latest run is canceled or fails | One observed job, `failed`, exit 1 | [`w21_keeps_current_cancellation_or_failure`](../../../crates/gh-wait-domain/tests/orchestrator_tests/pr_tests.rs) | Covered |
| W-22 | A different workflow, event, provider or ambiguous job shares a name | The failure still counts | [`w22_keeps_independent_and_ambiguous_same_name_failures`](../../../crates/gh-wait-domain/tests/orchestrator_tests/pr_tests.rs) | Covered |

_Table 1. Waiter contract ledger mapping requirement IDs to automated Rust tests. The timer decision in W-07 starts reconciliation, and W-08 shows why a final read can change the terminal outcome._

Run the [verification workflow](../../workflows/verification/README.md) before relying on these cases. A simulated clock gap does not verify a physical laptop wake.
