#!/usr/bin/env bun
import { defineTool, main, type Run } from "parley-vous/write";
import schema from "../schemas/wait.json";
import {
  parse,
  decide,
  missing,
  exits,
  type Target,
  type Outcome,
  type Snapshot,
} from "./wait.ts";
import { listen, stream, type Trigger } from "./listen.ts";
import { clockAction } from "./clock.ts";
import { inspect } from "./github.ts";
const ref = { id: "gh-wait.snapshot", version: "1.0.0" };
const command = (intent: string) => ({
  intent,
  effects: {
    reads: ["GitHub pull request"],
    writes: ["GitHub event subscription"],
    network: true,
    idempotent: false,
  },
  secrets: ["GH_TOKEN", "GITHUB_TOKEN"],
  emits: [{ ...ref, schema }],
});
const tool = defineTool({
  name: "gh-wait",
  version: "0.1.0",
  commands: {
    checks: command(
      "Wait for all reported checks, and for each --expect NAME to report. checks URL --head SHA [--expect NAME]... [--timeout SECONDS]",
    ),
    review: command(
      "Wait for a submitted review on this commit. review URL --head SHA --by LOGIN [--timeout SECONDS]",
    ),
  },
  retention: { count: 100 },
  human: (line) =>
    line.event === "result"
      ? `${line.pr}  ${String(line.head).slice(0, 8)}  ${line.outcome}  (observed ${line.count}, pending ${line.pending})`
      : null,
});
async function wait(run: Run, target: Target) {
  let controller = new AbortController();
  let last: Snapshot | undefined;
  const publish = (outcome: Outcome | "waiting", trigger: Trigger | "stop") => {
    const count = (target.by ? last?.reviews : last?.checks)?.length ?? 0;
    // An expected check that has not reported yet is pending too.
    const pending = last
      ? last.checks.filter((c) => c.state === "PENDING").length +
        missing(target, last)
      : 0;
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
  let recovering = false;
  try {
    for (;;) {
      const { signal } = controller;
      try {
        if (recovering) {
          // A stale connection may hang before its attach notification.
          // Re-read again on attach to cover the subscription race.
          last = undefined;
          // The network may still be coming back. If this probe fails,
          // give the normal listener and its attach read a chance.
          last = await inspect(target, signal).catch(() => undefined);
          signal.throwIfAborted();
          if (last) {
            const observed = decide(target, last);
            if (observed !== "waiting") {
              result = observed;
              break;
            }
          }
        }
        result = await listen(
          target,
          stream(target, signal),
          () => inspect(target, signal),
          (s, why) => {
            last = s;
            if (decide(target, s) === "waiting") publish("waiting", why);
          },
        );
      } catch {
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
        last = await inspect(target, controller.signal);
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
  if (result === "unavailable" || result === "disconnected")
    run.error({
      code: "github." + result,
      problem: "GitHub observation ended without a complete answer",
      remedy:
        "Check gh auth status and gh event listen --help, then retry with the same head.",
    });
  publish(result, "stop");
  run.end(exits[result]);
}
let target: Target | undefined;
process.exitCode = await main(
  tool,
  ["gh-wait", ...process.argv.slice(2)],
  async (run) => {
    if (!target) throw Error("Missing wait target");
    await wait(run, target);
  },
  {
    resolved: (args, command) => {
      target = parse(command, args);
      return { command, ...target };
    },
  },
);
