import { decide, type Target, type Snapshot, type Outcome } from "./wait.ts";
import type { Trigger } from "./pull_request_port.ts";
export type { Trigger };
export type Report = (s: Snapshot, why: Trigger) => void;

/**
 * Bounded post-event settle delays (ms) to absorb eventual-consistency lag
 * between GitHub's event stream (e.g. `check_suite.status.changed.v1`) and
 * GraphQL `statusCheckRollup` / `reviews`. Never runs on `"attach"` or idle.
 */
export const DEFAULT_SETTLE_DELAYS_MS: readonly number[] = [
  2_000, 5_000, 10_000,
];

export interface ListenOptions {
  signal?: AbortSignal;
  settleDelaysMs?: readonly number[];
}

function sleepAbortable(
  ms: number,
  signal?: AbortSignal,
): { promise: Promise<"settle" | "aborted">; cancel: () => void } {
  if (signal?.aborted) {
    return { promise: Promise.resolve("aborted"), cancel: () => {} };
  }
  let timer: ReturnType<typeof setTimeout> | undefined;
  let onAbort: (() => void) | undefined;
  const cleanup = () => {
    if (timer !== undefined) {
      clearTimeout(timer);
      timer = undefined;
    }
    if (onAbort && signal) {
      signal.removeEventListener("abort", onAbort);
      onAbort = undefined;
    }
  };
  const promise = new Promise<"settle" | "aborted">((resolve) => {
    onAbort = () => {
      cleanup();
      resolve("aborted");
    };
    signal?.addEventListener("abort", onAbort, { once: true });
    timer = setTimeout(() => {
      cleanup();
      resolve("settle");
    }, ms);
  });
  return { promise, cancel: cleanup };
}

export async function listen(
  target: Target,
  events: AsyncIterable<Trigger>,
  read: () => Promise<Snapshot>,
  report: Report,
  options: ListenOptions = {},
): Promise<Outcome> {
  const settleDelays = options.settleDelaysMs ?? DEFAULT_SETTLE_DELAYS_MS;
  const { signal } = options;
  const iter = events[Symbol.asyncIterator]();
  let nextEvent: Promise<IteratorResult<Trigger>> | undefined;
  let settleIndex = settleDelays.length;

  try {
    for (;;) {
      if (signal?.aborted) return "disconnected";
      if (!nextEvent) nextEvent = iter.next();

      if (settleIndex < settleDelays.length) {
        const delay = settleDelays[settleIndex]!;
        const timer = sleepAbortable(delay, signal);
        const raced:
          | { kind: "event"; res: IteratorResult<Trigger> }
          | { kind: "settle" }
          | { kind: "aborted" } = await Promise.race([
          nextEvent.then((res) => ({ kind: "event" as const, res })),
          timer.promise.then((status) =>
            status === "aborted"
              ? { kind: "aborted" as const }
              : { kind: "settle" as const },
          ),
        ]);
        timer.cancel();

        if (raced.kind === "aborted") return "disconnected";
        if (raced.kind === "settle") {
          settleIndex += 1;
          const snapshot = await read();
          const result = decide(target, snapshot);
          if (result !== "waiting") {
            report(snapshot, "event");
            return result;
          }
          continue;
        }
        nextEvent = undefined;
        if (raced.res.done) return "disconnected";
        const why = raced.res.value;
        const snapshot = await read();
        report(snapshot, why);
        const result = decide(target, snapshot);
        if (result !== "waiting") return result;
        settleIndex = why === "event" ? 0 : settleDelays.length;
        continue;
      }

      const res = await nextEvent;
      nextEvent = undefined;
      if (res.done) return "disconnected";
      const why = res.value;
      const snapshot = await read();
      report(snapshot, why);
      const result = decide(target, snapshot);
      if (result !== "waiting") return result;
      settleIndex = why === "event" ? 0 : settleDelays.length;
    }
  } finally {
    // An async generator queues return() behind an outstanding next(). Request
    // closure, but let the subscription owner wake that read after listen exits.
    try {
      const closing = iter.return?.().catch(() => undefined);
      if (!nextEvent) await closing;
    } catch {
      // A synchronous close failure must not replace the terminal result either.
    }
  }
}
