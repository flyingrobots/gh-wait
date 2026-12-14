import { spawn } from "node:child_process";
import { createInterface } from "node:readline";
import { once } from "node:events";
import { decide, type Target, type Snapshot, type Outcome } from "./wait.ts";
export type Trigger = "attach" | "event";
export type Report = (s: Snapshot, why: Trigger) => void;
export async function listen(
  target: Target,
  events: AsyncIterable<Trigger>,
  read: () => Promise<Snapshot>,
  report: Report,
): Promise<Outcome> {
  for await (const why of events) {
    const snapshot = await read();
    report(snapshot, why);
    const result = decide(target, snapshot);
    if (result !== "waiting") return result;
  }
  return "disconnected";
}
export async function* stream(
  t: Target,
  signal: AbortSignal,
): AsyncGenerator<Trigger> {
  const types = new Set(
    [
      "state.changed",
      "head.changed",
      t.by ? "review.submitted" : "check_suite.status.changed",
    ].map((k) => "com.github.pull_request." + k + ".v1"),
  );
  const gh = spawn(
    "gh",
    [
      "event",
      "listen",
      "--resource",
      t.url,
      "--event",
      [...types].join(","),
      "--follow",
    ],
    {
      stdio: ["ignore", "pipe", "pipe"],
      env: { ...process.env, GH_PROMPT_DISABLED: "1", NO_COLOR: "1" },
    },
  );
  const finished = once(gh, "close").catch(() => undefined);
  let ended = false,
    pending = false,
    attached = false;
  let wake = () => {};
  const stop = () => {
    ended = true;
    wake();
    if (gh.exitCode === null && gh.signalCode === null) gh.kill("SIGKILL");
  };
  signal.addEventListener("abort", stop, { once: true });
  const err = createInterface({ input: gh.stderr });
  const out = createInterface({ input: gh.stdout });
  err.on("line", (line) => {
    if (line.includes("Listening for events.")) {
      attached = true;
      wake();
    }
  });
  out.on("line", (line) => {
    try {
      const value: unknown = JSON.parse(line);
      if (
        value &&
        typeof value === "object" &&
        "type" in value &&
        typeof value.type === "string" &&
        types.has(value.type)
      ) {
        pending = true;
        wake();
      }
    } catch {
      stop();
    }
  });
  void finished.then(() => {
    ended = true;
    wake();
  });
  try {
    let ready = false;
    while (!signal.aborted) {
      if (attached) {
        ready = true;
        attached = false;
        pending = false;
        yield "attach";
      } else if (ready && pending) {
        pending = false;
        yield "event";
      } else if (ended) break;
      else
        await new Promise<void>((resolve) => {
          wake = resolve;
        });
    }
  } finally {
    signal.removeEventListener("abort", stop);
    err.close();
    out.close();
    stop();
    await finished;
  }
}
