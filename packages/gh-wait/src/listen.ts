import { decide, type Target, type Snapshot, type Outcome } from "./wait.ts";
import type { Trigger } from "./pull_request_port.ts";
export type { Trigger };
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
