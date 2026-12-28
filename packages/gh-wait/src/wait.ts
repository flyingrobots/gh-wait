import { parseCli } from "@flyingrobots/gh-wait-schema";

export type Target = {
  url: string;
  repo: string;
  number: number;
  head: string;
  timeout: number;
  by?: string;
  /** Check names that must report on this revision before any decision. */
  expect?: string[];
};
/** Workflow-run identity used to detect superseded runs of the same job on one commit. */
export type CheckSuiteIdentity = {
  app: string;
  workflowId: string;
  event: string;
  runNumber: number;
};
/** One check on the revision: its name, its state or conclusion, and optional start/run metadata. */
export type Check = {
  name: string;
  state: string;
  startedAt?: string;
  suite?: CheckSuiteIdentity;
};
export type Snapshot = {
  head: string;
  state: "OPEN" | "CLOSED" | "MERGED";
  mergeStateStatus?: string;
  mergeable?: string;
  baseRefName?: string;
  checks: Check[];
  reviews: { head: string; login: string; state: string }[];
};
export const exits = {
  passed: 0,
  reviewed: 0,
  failed: 1,
  no_success: 1,
  superseded: 5,
  closed: 6,
  timeout: 8,
  disconnected: 9,
  unavailable: 2,
  interrupted: 130,
};
export type Outcome = keyof typeof exits;
export function parse(command: string, args: string[]): Target {
  if (command !== "checks" && command !== "review") {
    throw Error("Only review requires --by LOGIN; only checks takes --expect");
  }
  const parsed = parseCli([command, ...args]);
  if (!parsed.ok) {
    throw Error(parsed.error.message);
  }
  if (
    parsed.value.kind !== "command" ||
    (parsed.value.invocation.command !== "checks" &&
      parsed.value.invocation.command !== "review")
  ) {
    throw Error("Only review requires --by LOGIN; only checks takes --expect");
  }
  const invocation = parsed.value.invocation;
  const { url, head, timeout } = invocation.args;
  const match = url.match(
    /^https:\/\/github\.com\/([\w.-]+\/[\w.-]+)\/pull\/([1-9]\d*)$/,
  );
  const repo = match?.[1];
  const number = Number(match?.[2]);
  if (!repo || !Number.isSafeInteger(number) || number > 2147483647)
    throw Error("Expected https://github.com/OWNER/REPO/pull/NUMBER");
  if (!/^[0-9a-f]{40}$/i.test(head))
    throw Error("Give --head with the full commit SHA");
  if (!Number.isInteger(timeout) || timeout < 1 || timeout > 86400)
    throw Error("Timeout must be 1 to 86400 seconds");
  const base = {
    url,
    repo,
    number,
    head: head.toLowerCase(),
    timeout,
  };
  if (invocation.command === "checks") {
    const expected: string[] = [];
    for (const value of invocation.args.expect ?? []) {
      // A check name GitHub can report: one line, at most 255 characters,
      // no surrounding spaces. A value starting with -- is a forgotten name
      // followed by the next flag, which would wait for a check that never
      // reports; refuse it at startup instead.
      if (
        !/^[^\p{Cc}]{1,255}$/u.test(value) ||
        value !== value.trim() ||
        value.startsWith("--") ||
        expected.includes(value)
      )
        throw Error(
          "Give each --expect check name once: one line, no surrounding spaces, not a flag",
        );
      expected.push(value);
    }
    return expected.length ? { ...base, expect: expected } : base;
  }
  const by = invocation.args.by;
  if (/^[a-z\d][a-z\d-]*(?:\[bot\])?$/i.test(by))
    return { ...base, by: by.toLowerCase() };
  throw Error("Only review requires --by LOGIN; only checks takes --expect");
}
/** Expected check names that have not reported on the revision yet. */
export function missingNames(target: Target, s: Snapshot): string[] {
  const reported = new Set(s.checks.map((c) => c.name));
  return (target.expect ?? []).filter((name) => !reported.has(name));
}
/** How many expected check names have not reported on the revision yet. */
export function missing(target: Target, s: Snapshot): number {
  return missingNames(target, s).length;
}
/**
 * Compare Actions runs only within a workflow ID, event and job name.
 * A repeated name in one run can represent distinct jobs. In that case
 * keep the whole group rather than guessing which jobs replace each other.
 */
export function effectiveChecks(checks: Check[]): Check[] {
  const groups = new Map<
    string,
    { latest: number; runs: Set<number>; ambiguous: boolean }
  >();
  const keyOf = (c: Check) =>
    c.suite
      ? `${c.suite.app}\0${c.suite.workflowId}\0${c.suite.event}\0${c.name}`
      : undefined;
  for (const c of checks) {
    const key = keyOf(c);
    if (!key || !c.suite) continue;
    const run = c.suite.runNumber;
    const group = groups.get(key);
    if (!group) {
      groups.set(key, { latest: run, runs: new Set([run]), ambiguous: false });
    } else {
      if (group.runs.has(run)) group.ambiguous = true;
      group.runs.add(run);
      group.latest = Math.max(group.latest, run);
    }
  }
  return checks.filter((c) => {
    const key = keyOf(c);
    if (!key || !c.suite) return true;
    const group = groups.get(key);
    return !group || group.ambiguous || c.suite.runNumber === group.latest;
  });
}
export function isConflicted(s: Snapshot): boolean {
  return s.mergeStateStatus === "DIRTY" || s.mergeable === "CONFLICTING";
}
export function isBlockedByConflict(target: Target, s: Snapshot): boolean {
  if (target.by) return false;
  if (s.head !== target.head || s.state !== "OPEN") return false;
  if (!isConflicted(s)) return false;
  return !effectiveChecks(s.checks).some((c) => c.state === "PENDING");
}
export function decide(target: Target, s: Snapshot): Outcome | "waiting" {
  if (s.head !== target.head) return "superseded";
  if (s.state !== "OPEN") return "closed";
  if (target.by)
    return s.reviews.some(
      (r) =>
        r.login.toLowerCase() === target.by &&
        r.head === s.head &&
        ["APPROVED", "COMMENTED", "CHANGES_REQUESTED"].includes(r.state),
    )
      ? "reviewed"
      : "waiting";
  const effective = effectiveChecks(s.checks);
  const hasPending = effective.some((c) => c.state === "PENDING");
  // Right after a push, a fast app check can finish before the CI workflows
  // register, so the reported set alone cannot show the run is complete.
  // Named expectations close that gap.
  // When a PR has merge conflicts and no checks are running on the head,
  // GitHub Actions will not schedule PR checks; fail fast instead of waiting
  // until timeout for MISSING checks.
  if (missing(target, s)) {
    return isConflicted(s) && !hasPending ? "unavailable" : "waiting";
  }
  const states = effective.map((c) => c.state);
  if (!states.length) return isConflicted(s) ? "unavailable" : "waiting";
  if (states.includes("PENDING")) return "waiting";
  if (states.some((c) => !["SUCCESS", "SKIPPED", "NEUTRAL"].includes(c)))
    return "failed";
  return states.includes("SUCCESS") ? "passed" : "no_success";
}
