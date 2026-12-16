---
title: Verify a gh-wait change
summary: Choose focused tests and verify both tools before committing a change.
type: how-to
created: 2026-12-15T08:52:00Z
visibility: public
---

# Verify a gh-wait change

Start from the [installed checkout](../../../README.md#install-the-tools). The waiter uses GitHub events to trigger reads of the pinned revision. Parley-vous writes the observations locally. The viewer reads history and graph files independently, so a stale graph must never stop history updates.

## Choose a test

Use Table 1 to locate the owner of the behavior. Reproduce the failure in the narrowest applicable test before changing the implementation.

| Change | Edit path | Focused check |
| --- | --- | --- |
| Revision and check decisions | [Wait rules](../../../src/wait.ts) and [GitHub decoder](../../../src/github.ts) | `bun test tests/wait.test.ts` |
| Reconnection and receipts | [Wait loop](../../../src/waiter.ts), [read loop](../../../src/listen.ts) and [clock](../../../src/clock.ts), driven through the [fake pull request](../../../tests/fake_pull_request.ts) | `bun test tests/waiter.test.ts` |
| GitHub access | [Port](../../../src/pull_request_port.ts) and its GitHub CLI adapter: [composition](../../../src/gh_cli.ts), [reads](../../../src/github.ts) and [event stream](../../../src/github_events.ts) | `bun test tests/cli.test.ts`, which runs the real adapter against the `gh` fixture |
| Graph selection and history | [Graph model](../../../src/view/model.ts) and [file reader](../../../src/view/source.ts) | `bun test tests/view.test.ts tests/refresh.test.ts` |
| Terminal interaction | [Key handling](../../../src/view/app.ts) and [layout](../../../src/view/surface.ts) | Repeat the [manual viewer case](../../topics/viewer/test-plan.md). |

_Table 1. The same revision must govern every wait decision. The viewer can only show evidence the writer supplied._

The waiter reaches GitHub only through the [pull request port](../../../src/pull_request_port.ts). The GitHub CLI adapter is the one production implementation. Test the wait loop with the in-process fake, and keep the `gh` fixture tests for the adapter itself, its process handling and decoding. A new transport means a new adapter, not changes to the waiter.

Keep the [result schema](../../../schemas/wait.json) consistent with the writer and its consumers. Update the [waiter ledger](../../topics/waiter/test-plan.md) or [viewer ledger](../../topics/viewer/test-plan.md) alongside the change. Preserve existing requirement IDs.

## Run the full checks

Run Listing 1 from the repository root. The GitHub CLI fixture keeps the test suite independent of live pull requests.

```sh
bun run check
bun run lint
bun test
```

_Listing 1. Type checking, formatting and the complete test suite cover both executables._

The [CI workflow](../../../.github/workflows/ci.yml) runs the same three commands on every pull request and on `main`, against a pinned `parley-vous` commit and a pinned Bun. When gh-wait needs a newer writer, update that commit in the workflow in the same change.

Verify that each command exits with zero and that Bun reports no failed tests. For a change to visible output, repeat the [local example](../../../README.md#try-a-check-locally) and compare the state transitions and controls with the documentation.
