import { expect, it } from "bun:test";
import { decide, parse, type Snapshot } from "../packages/gh-wait/src/wait.ts";
import { decode } from "../packages/gh-wait/src/github.ts";
import { wait } from "../packages/gh-wait/src/waiter.ts";
import { FakePullRequest, recordingSink } from "./fake_pull_request.ts";
const head = "a".repeat(40);
const url = "https://github.com/flyingrobots/gh-wait/pull/1";
const target = (...extra: string[]) =>
  parse("checks", [url, "--head", head, "--timeout", "5", ...extra]);
const snapshot = (...checks: [string, string][]): Snapshot => ({
  head,
  state: "OPEN",
  checks: checks.map(([name, state]) => ({ name, state })),
  reviews: [],
});
const bot: [string, string] = ["CodeRabbit", "SKIPPED"];

it("waits through the adapter for an expected check that registers late", async () => {
  const port = new FakePullRequest([
    snapshot(bot),
    snapshot(bot, ["ci", "SUCCESS"]),
  ]);
  const out = recordingSink();
  await wait(out.sink, target("--expect", "ci"), port);
  expect(out.results.map((r) => [r.outcome, r.trigger, r.pending])).toEqual([
    ["waiting", "attach", 1],
    ["passed", "stop", 0],
  ]);
  expect(out.status()).toBe(0);
  expect(port.reads).toBe(2);
});

it("stops as superseded when the adapter reports another head", async () => {
  const moved = { ...snapshot(["ci", "PENDING"]), head: "b".repeat(40) };
  const out = recordingSink();
  await wait(
    out.sink,
    target(),
    new FakePullRequest([snapshot(["ci", "PENDING"]), moved]),
  );
  expect(out.results.at(-1)?.outcome).toBe("superseded");
  expect(out.status()).toBe(5);
});

it("reads once more after a dropped subscription and reports it if still pending", async () => {
  const port = new FakePullRequest([snapshot(["ci", "PENDING"])], "drops");
  const out = recordingSink();
  await wait(out.sink, target(), port);
  expect(out.results.at(-1)?.outcome).toBe("disconnected");
  expect(out.errors).toHaveLength(1);
  expect(out.status()).toBe(9);
  expect(port.reads).toBe(2);
});

it("lets the final read after a dropped subscription decide", async () => {
  const port = new FakePullRequest(
    [snapshot(["ci", "PENDING"]), snapshot(["ci", "SUCCESS"])],
    "drops",
  );
  const out = recordingSink();
  await wait(out.sink, target(), port);
  expect(out.results.at(-1)?.outcome).toBe("passed");
  expect(out.status()).toBe(0);
});

function job(
  runNumber: number,
  conclusion: string | null,
  workflow = "CI",
  event = "pull_request",
  slug = "github-actions",
) {
  return {
    __typename: "CheckRun",
    name: "ci",
    status: conclusion ? "COMPLETED" : "IN_PROGRESS",
    conclusion,
    checkSuite: {
      app: { slug },
      workflowRun: { workflow: { id: workflow, name: "CI" }, event, runNumber },
    },
  };
}

function history(...nodes: unknown[]) {
  return decode(
    target(),
    nodes.map((node) => {
      const contexts = { totalCount: nodes.length, nodes: [node] };
      const commit = { oid: head, statusCheckRollup: { contexts } };
      const pullRequest = {
        headRefOid: head,
        state: "OPEN",
        commits: { nodes: [{ commit }] },
      };
      return { data: { repository: { pullRequest } } };
    }),
  );
}

it("counts only the current Actions job across pages in either order", async () => {
  const old = job(1204, "CANCELLED");
  const next = job(1205, "SUCCESS");
  const latest = job(1206, "SUCCESS");
  for (const t of [target(), target("--expect", "ci")]) {
    for (const result of [
      history(old, next, latest),
      history(latest, next, old),
    ]) {
      const out = recordingSink();
      await wait(
        out.sink,
        t,
        new FakePullRequest([
          history(job(1204, null), {
            ...job(1205, null),
            startedAt: "2020-01-01T00:00:00Z",
          }),
          result,
        ]),
      );
      expect(out.results).toMatchObject([
        {
          outcome: "waiting",
          count: 1,
          pending: 1,
          waiting_for: [{ name: "ci", elapsed_seconds: expect.any(Number) }],
        },
        { outcome: "passed", count: 1, pending: 0 },
      ]);
      expect(out.status()).toBe(0);
    }
  }
});

it("keeps a current cancellation or failure", async () => {
  for (const state of ["CANCELLED", "FAILURE"]) {
    const out = recordingSink();
    const result = history(job(2, state), job(1, "SUCCESS"));
    await wait(out.sink, target(), new FakePullRequest([result]));
    expect(out.results).toMatchObject([
      { outcome: "failed", count: 1, pending: 0 },
    ]);
    expect(out.status()).toBe(1);
  }
});

it("does not supersede another workflow with the same display name", () => {
  const result = history(
    job(1, "FAILURE", "W_one"),
    job(2, "SUCCESS", "W_two"),
  );
  expect(decide(target(), result)).toBe("failed");
});

it("keeps independent and ambiguous same-name failures", () => {
  const ok = job(2, "SUCCESS");
  const bad = job(1, "FAILURE");
  for (const other of [
    {
      ...bad,
      checkSuite: {
        ...bad.checkSuite,
        workflowRun: {
          runNumber: 1,
          event: "pull_request",
          workflow: { name: "CI" },
        },
      },
    },
    job(1, "FAILURE", "CI", "push"),
    job(1, "FAILURE", "CI", "pull_request", "other"),
    { ...bad, name: "other" },
    { ...bad, checkSuite: null },
    job(2, "FAILURE"),
    { __typename: "StatusContext", context: "ci", state: "FAILURE" },
  ]) {
    expect(decide(target(), history(other, ok))).toBe("failed");
  }
  expect(decide(target(), history(bad, job(1, "SUCCESS"), ok))).toBe("failed");
});

it("fails fast on attach when PR mergeStateStatus is DIRTY with no checks running (#66)", async () => {
  const dirty: Snapshot = {
    ...snapshot(bot),
    mergeStateStatus: "DIRTY",
    mergeable: "CONFLICTING",
    baseRefName: "develop",
  };
  const port = new FakePullRequest([dirty]);
  const out = recordingSink();
  await wait(out.sink, target("--expect", "ci"), port);
  expect(out.results).toMatchObject([
    { outcome: "unavailable", trigger: "stop", pending: 1 },
  ]);
  expect(out.errors).toEqual([
    expect.objectContaining({
      code: "github.merge_conflict",
      problem: expect.stringContaining("mergeStateStatus=DIRTY"),
      remedy: expect.stringContaining("origin/develop"),
    }),
  ]);
  expect(out.status()).toBe(2);
  expect(port.reads).toBe(1);
});

it("fails fast on event when PR transitions to DIRTY with no checks running (#66)", async () => {
  const cleanPending: Snapshot = {
    ...snapshot(bot),
    mergeStateStatus: "CLEAN",
    baseRefName: "main",
  };
  const dirty: Snapshot = {
    ...snapshot(bot),
    mergeStateStatus: "DIRTY",
    baseRefName: "main",
  };
  const port = new FakePullRequest([cleanPending, dirty]);
  const out = recordingSink();
  await wait(out.sink, target("--expect", "ci"), port);
  expect(out.results.map((r) => [r.outcome, r.trigger])).toEqual([
    ["waiting", "attach"],
    ["unavailable", "stop"],
  ]);
  expect(out.errors).toEqual([
    expect.objectContaining({
      code: "github.merge_conflict",
      remedy: expect.stringContaining("origin/main"),
    }),
  ]);
  expect(out.status()).toBe(2);
  expect(port.reads).toBe(2);
});

it("does not fail fast on an unrelated CLEAN PR waiting for checks (#66)", async () => {
  const cleanWaiting: Snapshot = {
    ...snapshot(bot),
    mergeStateStatus: "CLEAN",
    mergeable: "MERGEABLE",
    baseRefName: "main",
  };
  const cleanPassed: Snapshot = {
    ...snapshot(bot, ["ci", "SUCCESS"]),
    mergeStateStatus: "CLEAN",
    mergeable: "MERGEABLE",
    baseRefName: "main",
  };
  const port = new FakePullRequest([cleanWaiting, cleanPassed]);
  const out = recordingSink();
  await wait(out.sink, target("--expect", "ci"), port);
  expect(out.results.map((r) => [r.outcome, r.trigger])).toEqual([
    ["waiting", "attach"],
    ["passed", "stop"],
  ]);
  expect(out.errors).toEqual([]);
  expect(out.status()).toBe(0);
  expect(port.reads).toBe(2);
});

it("releases the owned subscription without aborting the read after a terminal settle", async () => {
  const out = recordingSink();
  const release = Promise.withResolvers<void>();
  const settled = Promise.withResolvers<void>();
  let reads = 0;
  let closed = false;
  let eventSignal: AbortSignal | undefined;
  let readSignal: AbortSignal | undefined;
  const done = wait(out.sink, target(), {
    async *events(_, signal) {
      eventSignal = signal;
      try {
        yield "event";
        await new Promise<void>((resolve) => {
          signal.addEventListener("abort", () => resolve(), { once: true });
          void release.promise.then(resolve);
        });
      } finally {
        closed = true;
      }
    },
    async read(_, signal) {
      readSignal = signal;
      if (++reads === 1) return snapshot(["ci", "PENDING"]);
      settled.resolve();
      return snapshot(["ci", "FAILURE"]);
    },
  });
  try {
    await settled.promise;
    await Bun.sleep(0);
    expect(eventSignal?.aborted).toBe(true);
    expect(readSignal?.aborted).toBe(false);
    expect(closed).toBe(true);
    await done;
    expect(out.status()).toBe(1);
    expect(out.results.map((r) => r.outcome)).toEqual(["waiting", "failed"]);
    expect(reads).toBe(2);
  } finally {
    release.resolve();
    await done;
  }
});
