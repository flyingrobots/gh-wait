import type { Snapshot, Target } from "./wait.ts";
/** Why the waiter reads: a (re)subscription or a relevant change. */
export type Trigger = "attach" | "event";
/**
 * The pull request as the waiter needs it, independent of how it is reached.
 * The production adapter is the GitHub CLI (`gh-cli.ts`); tests use an
 * in-process fake. Adapters own transport and decoding; the waiter only sees
 * validated snapshots and triggers.
 */
export interface PullRequestPort {
  /** Reads the pinned pull request's current state, or rejects. */
  read(target: Target, signal: AbortSignal): Promise<Snapshot>;
  /**
   * Yields `attach` each time a subscription is live and `event` for each
   * relevant change after that. Ends when the subscription ends or `signal`
   * aborts.
   */
  events(target: Target, signal: AbortSignal): AsyncIterable<Trigger>;
}
