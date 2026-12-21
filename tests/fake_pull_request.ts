import type {
  PullRequestPort,
  Trigger,
} from "../packages/gh-wait/src/pull_request_port.ts";
import type { Snapshot, Target } from "../packages/gh-wait/src/wait.ts";
import type { Sink } from "../packages/gh-wait/src/waiter.ts";
/**
 * An in-process PullRequestPort. Each read returns the next scripted
 * snapshot and repeats the last once the script runs out. `events` yields one
 * `attach`, then one `event` per remaining snapshot, then either ends (a
 * dropped subscription) or stays open until aborted.
 */
export class FakePullRequest implements PullRequestPort {
  reads = 0;
  constructor(
    private readonly script: Snapshot[],
    private readonly ending: "drops" | "stays-open" = "stays-open",
  ) {}
  async read(_target: Target, signal: AbortSignal): Promise<Snapshot> {
    signal.throwIfAborted();
    const snapshot = this.script[Math.min(this.reads, this.script.length - 1)];
    this.reads += 1;
    if (!snapshot) throw Error("FakePullRequest has no scripted snapshot");
    return snapshot;
  }
  async *events(_target: Target, signal: AbortSignal): AsyncIterable<Trigger> {
    yield "attach";
    for (let i = 1; i < this.script.length && !signal.aborted; i += 1)
      yield "event";
    if (this.ending === "drops") return;
    await new Promise<void>((resolve) =>
      signal.addEventListener("abort", () => resolve(), { once: true }),
    );
  }
}
/** A Sink that records the waiter's writer calls instead of writing. */
export function recordingSink() {
  const results: { outcome?: unknown; trigger?: unknown; pending?: unknown }[] =
    [];
  const errors: object[] = [];
  let status: number | undefined;
  const sink: Sink = {
    result: (line) => results.push(line),
    error: (line) => errors.push(line),
    end: (code) => {
      status = code;
      return 0;
    },
  };
  return { results, errors, sink, status: () => status };
}
