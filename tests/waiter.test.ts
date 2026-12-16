import { expect, it } from "bun:test";
import { parse, type Snapshot } from "../src/wait.ts";
import { wait } from "../src/waiter.ts";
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
