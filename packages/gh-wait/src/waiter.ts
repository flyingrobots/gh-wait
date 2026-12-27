import type { Run } from "parley-vous/write";
import { SNAPSHOT_SCHEMA_REF } from "@flyingrobots/gh-wait-schema";
import {
  decide,
  effectiveChecks,
  exits,
  isBlockedByConflict,
  missing,
  type Target,
  type Outcome,
  type Snapshot,
} from "./wait.ts";
import { listen, type Trigger } from "./listen.ts";
import { clockAction } from "./clock.ts";
import { buildWaitingFor, computeEta, type DurationHistory } from "./eta.ts";
import { SubscriptionLimitError } from "./github_events.ts";
import type { PullRequestPort } from "./pull_request_port.ts";
/** The writer calls the waiter makes; a test can supply a recording fake. */
export type Sink = Pick<Run, "result" | "error" | "end">;
export const ref = SNAPSHOT_SCHEMA_REF;
/**
 * Waits on one pinned revision through `port`, publishing each snapshot and
 * one terminal result to `run`.
 */
export async function wait(run: Sink, target: Target, port: PullRequestPort) {
  let controller = new AbortController();
  const waitStartedAtMs = Date.now();
  let last: Snapshot | undefined;
  let history: DurationHistory | undefined;
  const publish = (outcome: Outcome | "waiting", trigger: Trigger | "stop") => {
    const nowMs = Date.now();
    const current = last && { ...last, checks: effectiveChecks(last.checks) };
    const count = (target.by ? current?.reviews : current?.checks)?.length ?? 0;
    // An expected check that has not reported yet is pending too.
    const pending = current
      ? current.checks.filter((c) => c.state === "PENDING").length +
        missing(target, current)
      : 0;
    const waitingFor =
      outcome === "waiting"
        ? buildWaitingFor(target, current, history, nowMs)
        : [];
    const eta = waitingFor.length
      ? computeEta(waitingFor, nowMs, waitStartedAtMs)
      : undefined;
    run.result(
      {
        event: "result",
        outcome,
        trigger,
        head: target.head,
        pr: target.url,
        count,
        pending,
        ...(last ? { actual: last.head } : {}),
        ...(waitingFor.length ? { waiting_for: waitingFor } : {}),
        ...(eta ? { eta } : {}),
      },
      ref,
    );
  };

  let interrupted = false;
  const interrupt = () => {
    interrupted = true;
    controller.abort("interrupted");
  };
  let previous = Date.now();
  const end = previous + target.timeout * 1000;
  const deadline = setTimeout(
    () => controller.abort("timeout"),
    target.timeout * 1000,
  );
  // SIGCONT covers process suspension. The wall clock also catches machine
  // sleep on systems that do not send the process a signal on wake.
  const resume = () => controller.abort("reattach");
  const watchdog = setInterval(() => {
    const now = Date.now();
    const action = clockAction(previous, now, end);
    previous = now;
    if (action !== "wait") controller.abort(action);
  }, 1000);
  process.on("SIGCONT", resume);
  process.on("SIGINT", interrupt);
  process.on("SIGTERM", interrupt);
  let result: Outcome;
  let subscriptionLimit: SubscriptionLimitError | undefined;
  let recovering = false;
  try {
    if (port.history) {
      history = await port
        .history(target, controller.signal)
        .catch(() => undefined);
    }
    for (;;) {
      const { signal } = controller;
      try {
        if (recovering) {
          // A stale connection may hang before its attach notification.
          // Re-read again on attach to cover the subscription race.
          last = undefined;
          // The network may still be coming back. If this probe fails,
          // give the normal listener and its attach read a chance.
          last = await port.read(target, signal).catch(() => undefined);
          signal.throwIfAborted();
          if (last) {
            const observed = decide(target, last);
            if (observed !== "waiting") {
              result = observed;
              break;
            }
          }
        }
        // Cancel only this subscription when a settle read finishes first.
        // The outer signal still describes the wait deadline and recovery.
        const subscription = new AbortController();
        const eventsSignal = AbortSignal.any([signal, subscription.signal]);
        try {
          result = await listen(
            target,
            port.events(target, eventsSignal),
            () => port.read(target, signal),
            (s, why) => {
              last = s;
              if (decide(target, s) === "waiting") publish("waiting", why);
            },
            { signal },
          );
        } finally {
          subscription.abort();
        }
      } catch (err) {
        if (err instanceof SubscriptionLimitError) {
          subscriptionLimit = err;
        }
        result = "unavailable";
      }
      // An expired connection can reject before the watchdog gets a turn.
      if (
        !signal.aborted &&
        (result === "disconnected" || result === "unavailable")
      ) {
        const action = clockAction(previous, Date.now(), end);
        if (action !== "wait") controller.abort(action);
      }
      if (!signal.aborted) break;
      if (interrupted) {
        result = "interrupted";
        break;
      }
      if (signal.reason === "timeout" || Date.now() >= end) {
        result = "timeout";
        break;
      }
      previous = Date.now();
      recovering = true;
      controller = new AbortController();
    }
    clearInterval(watchdog);
    clearTimeout(deadline);
    if (interrupted) result = "interrupted";
    else if (result === "timeout" || result === "disconnected") {
      controller = new AbortController();
      last = undefined;
      try {
        last = await port.read(target, controller.signal);
        const observed = decide(target, last);
        if (observed !== "waiting") result = observed;
      } catch {
        result = controller.signal.aborted ? "interrupted" : "unavailable";
      }
    }
  } finally {
    clearInterval(watchdog);
    clearTimeout(deadline);
    process.off("SIGCONT", resume);
    process.off("SIGINT", interrupt);
    process.off("SIGTERM", interrupt);
  }
  if (
    subscriptionLimit &&
    (result === "unavailable" || result === "disconnected")
  )
    run.error({
      code: subscriptionLimit.code,
      problem:
        "GitHub event subscription limit exceeded (HTTP 422: EventSubscription.limit_exceeded)",
      remedy:
        "List active subscriptions with `gh api /event-subscriptions` and delete stale ones with `gh api -X DELETE /event-subscriptions/<id>`, then retry.",
    });
  else if (
    result === "unavailable" &&
    last &&
    isBlockedByConflict(target, last)
  ) {
    const baseRef = last.baseRefName ?? "main";
    const status =
      last.mergeStateStatus === "DIRTY"
        ? "mergeStateStatus=DIRTY"
        : "mergeable=CONFLICTING";
    run.error({
      code: "github.merge_conflict",
      problem: `Pull request has merge conflicts (${status}) and no checks are running on this head`,
      remedy: `Merge or rebase onto origin/${baseRef} to resolve conflicts, push the updated head, and re-run gh-wait checks with the new --head SHA.`,
    });
  } else if (result === "unavailable" || result === "disconnected")
    run.error({
      code: "github." + result,
      problem: "GitHub observation ended without a complete answer",
      remedy:
        "Check gh auth status and gh event listen --help, then retry with the same head.",
    });
  publish(result, "stop");
  run.end(exits[result]);
}
