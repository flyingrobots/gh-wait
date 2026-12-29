---
title: gh-wait documentation
summary: Find the command, viewer control or verification procedure for a run.
type: reference
created: 2026-12-15T08:52:00Z
updated: 2026-12-28T22:00:00-08:00
visibility: public
authors:
  - James Ross
  - Antigravity
---

# gh-wait documentation

Start with the [local check example](../README.md#try-a-check-locally) to generate an offline fixture run with the native Rust binaries. The waiter observes one GitHub revision. The viewer reads saved files and works offline.

To install `gh-wait` as a GitHub CLI extension (`gh wait ...`) or put standalone `gh-wait` and `gh-wait-view` commands on your `PATH` with the agent skill, follow [install, upgrade and uninstall](topics/install/README.md).

## Operate a wait

Use the [waiter reference](topics/waiter/README.md) to select a reviewer, handle a changed commit or interpret an exit code. If your laptop slept, check [what the final observation proves](topics/waiter/README.md#resume-after-sleep).

Use the [viewer reference](topics/viewer/README.md) to read the task graph and local history together. The [sample dependency graph](examples/tasks.json) works with the local example.

## Maintain the tools

Follow the [verification workflow](workflows/verification/README.md) to change the implementation. The [waiter test plan](topics/waiter/test-plan.md) and [viewer test plan](topics/viewer/test-plan.md) identify the tests that cover each contract. For GitHub Release binaries, `gh` CLI extension assets, lock-step versioning, and Wesley regeneration proofs, see [release and distribution](topics/release/README.md).

Choose the plan for the behavior you changed. A change to the history format affects both tools.
