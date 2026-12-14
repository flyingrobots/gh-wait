import { describe, expect, it } from "bun:test";
import { decide, parse, type Snapshot } from "../src/wait.ts";
import { decode } from "../src/github.ts";
import { listen } from "../src/listen.ts";
const head = "a".repeat(40);
const url = "https://github.com/flyingrobots/bijou/pull/1238";
const args = [url, "--head", head, "--timeout", "60"];
const checks = parse("checks", args);
const base: Snapshot = {
  head,
  state: "OPEN",
  checks: ["SUCCESS"],
  reviews: [],
};
describe("completion pinned to one revision", () => {
  it("waits for the whole set and refuses empty evidence", () => {
    expect(decide(checks, { ...base, checks: [] })).toBe("waiting");
    expect(decide(checks, { ...base, checks: ["FAILURE", "PENDING"] })).toBe(
      "waiting",
    );
    expect(decide(checks, { ...base, checks: ["SKIPPED", "NEUTRAL"] })).toBe(
      "no_success",
    );
    expect(
      decide(checks, { ...base, checks: ["NEUTRAL", "SUCCESS", "SKIPPED"] }),
    ).toBe("passed");
  });
  it.each([
    "CANCELLED",
    "TIMED_OUT",
    "ACTION_REQUIRED",
    "ERROR",
    "FAILURE",
    "STALE",
  ])("reports %s", (failure) => {
    expect(decide(checks, { ...base, checks: ["SUCCESS", failure] })).toBe(
      "failed",
    );
  });
  it("terminates on a moved head or closed pull request", () => {
    expect(decide(checks, { ...base, head: "b".repeat(40) })).toBe(
      "superseded",
    );
    expect(decide(checks, { ...base, state: "MERGED" })).toBe("closed");
  });
  it("only counts submitted reviews from the requested account on this revision", () => {
    const review = parse("review", [...args, "--by", "Alice"]);
    const item = { login: "alice", head, state: "CHANGES_REQUESTED" };
    for (const other of [
      { ...item, login: "bob" },
      { ...item, head: "b".repeat(40) },
      { ...item, state: "PENDING" },
      { ...item, state: "DISMISSED" },
    ]) {
      expect(decide(review, { ...base, reviews: [other] })).toBe("waiting");
    }
    expect(decide(review, { ...base, reviews: [item] })).toBe("reviewed");
  });
  it("rejects ambiguous input", () => {
    for (const bad of [
      [url],
      ["ssh://server", ...args.slice(1)],
      [...args, "--head", head],
      [...args, "--by", "a"],
      [...args.slice(0, -1), "0"],
    ])
      expect(() => parse("checks", bad)).toThrow();
    expect(() => parse("review", args)).toThrow();
  });
});
it("refuses partial GitHub data", () => {
  expect(() => decode(checks, [{ errors: [{}] }])).toThrow();
  expect(() => decode(checks, [])).toThrow();
});
it("reads after attach, after reconnect, and after a change, with one final result", async () => {
  const seen: string[] = [];
  async function* events() {
    yield "attach";
    yield "attach";
    yield "event";
    yield "event";
  }
  const result = await listen(
    checks,
    events(),
    async () => ({
      ...base,
      checks: [seen.length < 2 ? "PENDING" : "SUCCESS"],
    }),
    (_, why) => seen.push(why),
  );
  expect(result).toBe("passed");
  expect(seen).toEqual(["attach", "attach", "event"]);
});
it("does not report a disconnected stream as success", async () => {
  async function* empty() {}
  expect(
    await listen(
      checks,
      empty(),
      async () => base,
      () => {},
    ),
  ).toBe("disconnected");
});
it("combines pages and rejects count drift instead of claiming a partial pass", () => {
  function page(totalCount: number, state: string) {
    return {
      data: {
        repository: {
          pullRequest: {
            state: "OPEN",
            headRefOid: head,
            commits: {
              nodes: [
                {
                  commit: {
                    oid: head,
                    statusCheckRollup: {
                      contexts: {
                        totalCount,
                        nodes: [{ __typename: "StatusContext", state }],
                      },
                    },
                  },
                },
              ],
            },
          },
        },
      },
    };
  }
  const first = page(2, "SUCCESS");
  expect(decode(checks, [first, page(2, "EXPECTED")]).checks).toEqual([
    "SUCCESS",
    "PENDING",
  ]);
  expect(() => decode(checks, [first])).toThrow();
  expect(() => decode(checks, [first, page(3, "SUCCESS")])).toThrow();
});

import { clockAction } from "../src/clock.ts";
it("reattaches after a gap unless the wall deadline already passed", () => {
  expect(clockAction(0, 1000, 600000)).toBe("wait");
  expect(clockAction(0, 5000, 600000)).toBe("reattach");
  expect(clockAction(0, 599999, 600000)).toBe("reattach");
  expect(clockAction(0, 600000, 600000)).toBe("timeout");
  expect(clockAction(0, 1498000, 600000)).toBe("timeout");
});
