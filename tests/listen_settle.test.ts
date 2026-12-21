import { describe, expect, it } from "bun:test";
import { listen } from "../packages/gh-wait/src/listen.ts";
import { parse, type Snapshot } from "../packages/gh-wait/src/wait.ts";
import type { Trigger } from "../packages/gh-wait/src/pull_request_port.ts";

const head = "a".repeat(40);
const url = "https://github.com/flyingrobots/gh-wait/pull/1";
const target = parse("checks", [url, "--head", head, "--timeout", "5"]);

const snap = (...checks: [string, string][]): Snapshot => ({
  head,
  state: "OPEN",
  checks: checks.map(([name, state]) => ({ name, state })),
  reviews: [],
});

function manualEvents() {
  const queue: Trigger[] = [];
  let closed = false;
  let wake: (() => void) | undefined;
  const iterable: AsyncIterable<Trigger> = {
    [Symbol.asyncIterator]() {
      return {
        async next() {
          for (;;) {
            if (queue.length > 0) {
              return { value: queue.shift()!, done: false };
            }
            if (closed) return { value: undefined, done: true };
            await new Promise<void>((r) => {
              wake = r;
            });
          }
        },
        async return() {
          closed = true;
          wake?.();
          return { value: undefined, done: true };
        },
      };
    },
  };
  return {
    iterable,
    push(t: Trigger) {
      queue.push(t);
      wake?.();
    },
    close() {
      closed = true;
      wake?.();
    },
  };
}

describe("listen post-event settle re-reads", () => {
  it("recovers when GraphQL lags behind a check_suite completion event", async () => {
    const events = manualEvents();
    const responses = [
      snap(["CI gate", "PENDING"]), // attach read
      snap(["CI gate", "PENDING"]), // stale read right after check_suite.status.changed
      snap(["CI gate", "SUCCESS"]), // settle read sees completed state
    ];
    let reads = 0;
    const reported: [string, Trigger][] = [];
    const controller = new AbortController();
    const guard = setTimeout(() => controller.abort("timeout"), 500);

    events.push("attach");
    setTimeout(() => events.push("event"), 10);

    try {
      const outcome = await listen(
        target,
        events.iterable,
        async () => {
          const idx = Math.min(reads, responses.length - 1);
          reads += 1;
          return responses[idx]!;
        },
        (s, why) => {
          reported.push([s.checks[0]?.state ?? "", why]);
        },
        { signal: controller.signal, settleDelaysMs: [15, 30, 60] },
      );

      expect(outcome).toBe("passed");
      expect(reads).toBe(3);
      expect(reported.at(-1)?.[0]).toBe("SUCCESS");
    } finally {
      clearTimeout(guard);
      events.close();
    }
  });

  it("does not poll while idle after attach when no event arrives", async () => {
    const events = manualEvents();
    let reads = 0;
    events.push("attach");
    setTimeout(() => events.close(), 80);

    const outcome = await listen(
      target,
      events.iterable,
      async () => {
        reads += 1;
        return snap(["CI gate", "PENDING"]);
      },
      () => {},
      { settleDelaysMs: [10, 20, 30] },
    );

    expect(outcome).toBe("disconnected");
    expect(reads).toBe(1);
  });

  it("bounds settle re-reads when checks genuinely remain pending after an event", async () => {
    const events = manualEvents();
    let reads = 0;
    events.push("attach");
    setTimeout(() => events.push("event"), 5);
    setTimeout(() => events.close(), 120);

    const outcome = await listen(
      target,
      events.iterable,
      async () => {
        reads += 1;
        return snap(["CI gate", "PENDING"]);
      },
      () => {},
      { settleDelaysMs: [10, 15] },
    );

    expect(outcome).toBe("disconnected");
    // 1 attach read + 1 event read + 2 bounded settle reads = 4
    expect(reads).toBe(4);
  });

  it("cancels pending settle timer immediately when another real event arrives", async () => {
    const events = manualEvents();
    const responses = [
      snap(["CI gate", "PENDING"]), // attach
      snap(["CI gate", "PENDING"]), // first event
      snap(["CI gate", "SUCCESS"]), // second event arrives before long settle delay
    ];
    let reads = 0;
    events.push("attach");
    setTimeout(() => events.push("event"), 5);
    setTimeout(() => events.push("event"), 20);

    const start = Date.now();
    const outcome = await listen(
      target,
      events.iterable,
      async () => {
        const idx = Math.min(reads, responses.length - 1);
        reads += 1;
        return responses[idx]!;
      },
      () => {},
      { settleDelaysMs: [5_000] },
    );
    const elapsed = Date.now() - start;

    expect(outcome).toBe("passed");
    expect(reads).toBe(3);
    expect(elapsed).toBeLessThan(1_000);
  });
});
