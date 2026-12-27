import { describe, expect, it } from "bun:test";
import {
  decide,
  missing,
  parse,
  type Snapshot,
} from "../packages/gh-wait/src/wait.ts";
import { decode } from "../packages/gh-wait/src/github.ts";
import { listen } from "../packages/gh-wait/src/listen.ts";
const head = "a".repeat(40);
const url = "https://github.com/flyingrobots/bijou/pull/1238";
const args = [url, "--head", head, "--timeout", "60"];
// Checks that all carry one name, for laws about states rather than names.
const ci = (...states: string[]) =>
  states.map((state) => ({ name: "ci", state }));
const checks = parse("checks", args);
const base: Snapshot = {
  head,
  state: "OPEN",
  checks: ci("SUCCESS"),
  reviews: [],
};
describe("completion pinned to one revision", () => {
  it("waits for the whole set and refuses empty evidence", () => {
    expect(decide(checks, { ...base, checks: [] })).toBe("waiting");
    expect(decide(checks, { ...base, checks: ci("FAILURE", "PENDING") })).toBe(
      "waiting",
    );
    expect(decide(checks, { ...base, checks: ci("SKIPPED", "NEUTRAL") })).toBe(
      "no_success",
    );
    expect(
      decide(checks, { ...base, checks: ci("NEUTRAL", "SUCCESS", "SKIPPED") }),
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
    expect(decide(checks, { ...base, checks: ci("SUCCESS", failure) })).toBe(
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
      checks: ci(seen.length < 2 ? "PENDING" : "SUCCESS"),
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
                        nodes: [
                          { __typename: "StatusContext", context: "ci", state },
                        ],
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
    { name: "ci", state: "SUCCESS" },
    { name: "ci", state: "PENDING" },
  ]);
  expect(() => decode(checks, [first])).toThrow();
  expect(() => decode(checks, [first, page(3, "SUCCESS")])).toThrow();
});

import { clockAction } from "../packages/gh-wait/src/clock.ts";
it("reattaches after a gap unless the wall deadline already passed", () => {
  expect(clockAction(0, 1000, 600000)).toBe("wait");
  expect(clockAction(0, 5000, 600000)).toBe("reattach");
  expect(clockAction(0, 599999, 600000)).toBe("reattach");
  expect(clockAction(0, 600000, 600000)).toBe("timeout");
  expect(clockAction(0, 1498000, 600000)).toBe("timeout");
});

describe("named checks expected on the pinned revision", () => {
  const expecting = parse("checks", [
    ...args,
    "--expect",
    "Rust quality gates",
    "--expect",
    "Native macOS storage",
  ]);
  const run = (name: string, state: string) => ({ name, state });
  const skippedBot = run("CodeRabbit", "SKIPPED");
  it("keeps waiting while an expected check has not reported, whatever else finished", () => {
    expect(decide(expecting, { ...base, checks: [skippedBot] })).toBe(
      "waiting",
    );
    expect(
      decide(expecting, {
        ...base,
        checks: [skippedBot, run("Rust quality gates", "SUCCESS")],
      }),
    ).toBe("waiting");
    expect(
      decide(expecting, { ...base, checks: [run("lint", "SUCCESS")] }),
    ).toBe("waiting");
  });
  it("decides on the whole set once every expected check has reported", () => {
    const both = [
      skippedBot,
      run("Rust quality gates", "SUCCESS"),
      run("Native macOS storage", "SUCCESS"),
    ];
    expect(decide(expecting, { ...base, checks: both })).toBe("passed");
    expect(
      decide(expecting, {
        ...base,
        checks: [...both.slice(0, 2), run("Native macOS storage", "PENDING")],
      }),
    ).toBe("waiting");
    expect(
      decide(expecting, {
        ...base,
        checks: [...both.slice(0, 2), run("Native macOS storage", "FAILURE")],
      }),
    ).toBe("failed");
  });
  it("still answers on the reported set when nothing is expected", () => {
    expect(decide(checks, { ...base, checks: [skippedBot] })).toBe(
      "no_success",
    );
  });
  it("counts an expected check that has not reported as pending", () => {
    expect(missing(expecting, { ...base, checks: [skippedBot] })).toBe(2);
    expect(missing(checks, { ...base, checks: [skippedBot] })).toBe(0);
  });
  it("rejects expectations that cannot name one check", () => {
    for (const bad of [
      [...args, "--expect", ""],
      [...args, "--expect", "ci", "--expect", "ci"],
      [...args, "--expect", "line\nbreak"],
      [...args, "--expect", "x".repeat(256)],
      [...args, "--expect", "--by", "--expect", "ci"],
      [...args, "--expect", " ci"],
      [...args, "--expect", "ci "],
    ])
      expect(() => parse("checks", bad)).toThrow();
    expect(() =>
      parse("review", [...args, "--by", "alice", "--expect", "ci"]),
    ).toThrow();
  });
});
it("reads each check's name from check runs and status contexts", () => {
  const page = {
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
                      totalCount: 2,
                      nodes: [
                        {
                          __typename: "CheckRun",
                          name: "Rust quality gates",
                          status: "IN_PROGRESS",
                          conclusion: null,
                        },
                        {
                          __typename: "StatusContext",
                          context: "CodeRabbit",
                          state: "SUCCESS",
                        },
                      ],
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
  expect(decode(checks, [page]).checks).toEqual([
    { name: "Rust quality gates", state: "PENDING" },
    { name: "CodeRabbit", state: "SUCCESS" },
  ]);
});

describe("superseded workflow runs on the same commit (#6)", () => {
  const runNode = (
    name: string,
    runNumber: number,
    conclusion: string | null,
    opts?: {
      app?: string;
      workflow?: string;
      event?: string;
      status?: string;
    },
  ) => ({
    __typename: "CheckRun" as const,
    name,
    status: opts?.status ?? (conclusion ? "COMPLETED" : "IN_PROGRESS"),
    conclusion,
    checkSuite: {
      app: { slug: opts?.app ?? "github-actions" },
      workflowRun: {
        runNumber,
        event: opts?.event ?? "pull_request",
        workflow: { id: opts?.workflow ?? "CI", name: opts?.workflow ?? "CI" },
      },
    },
  });

  const oid = checks.head;
  const snapPages = (pages: unknown[][]) => {
    const totalCount = pages.reduce((n, p) => n + p.length, 0);
    return pages.map((nodes) => ({
      data: {
        repository: {
          pullRequest: {
            headRefOid: oid,
            state: "OPEN",
            commits: {
              nodes: [
                {
                  commit: {
                    oid,
                    statusCheckRollup: { contexts: { totalCount, nodes } },
                  },
                },
              ],
            },
          },
        },
      },
    }));
  };

  it("canceled run superseded by successful runs passes in any order and across pages", () => {
    const r1 = runNode("Rust (fmt, clippy, test)", 1204, "CANCELLED");
    const r2 = runNode("Rust (fmt, clippy, test)", 1205, "SUCCESS");
    const r3 = runNode("Rust (fmt, clippy, test)", 1206, "SUCCESS");
    const withExpect = { ...checks, expect: ["Rust (fmt, clippy, test)"] };
    for (const pages of [[[r1, r2, r3]], [[r3, r1, r2]], [[r1], [r2], [r3]]]) {
      const s = decode(withExpect, snapPages(pages));
      expect(decide(checks, s)).toBe("passed");
      expect(decide(withExpect, s)).toBe("passed");
    }
  });

  it("latest run canceled still fails and latest run pending waits", () => {
    const canceledLatest = decode(
      checks,
      snapPages([
        [runNode("Rust", 1204, "SUCCESS"), runNode("Rust", 1205, "CANCELLED")],
      ]),
    );
    expect(decide(checks, canceledLatest)).toBe("failed");

    const pendingLatest = decode(
      checks,
      snapPages([
        [
          runNode("Rust", 1204, "CANCELLED"),
          runNode("Rust", 1205, null, { status: "IN_PROGRESS" }),
        ],
      ]),
    );
    expect(decide(checks, pendingLatest)).toBe("waiting");
  });

  it("different workflow or app with the same check name cannot erase a failure", () => {
    const s = decode(
      checks,
      snapPages([
        [
          runNode("check", 10, "FAILURE", { workflow: "Security" }),
          runNode("check", 20, "SUCCESS", { workflow: "CI" }),
        ],
      ]),
    );
    expect(decide(checks, s)).toBe("failed");

    const sApp = decode(
      checks,
      snapPages([
        [
          runNode("check", 10, "FAILURE", { app: "other-app" }),
          runNode("check", 20, "SUCCESS", { app: "github-actions" }),
        ],
      ]),
    );
    expect(decide(checks, sApp)).toBe("failed");
  });

  it("same-name checks without suite provenance never drop failures", () => {
    expect(
      decide(checks, {
        head: oid,
        state: "OPEN",
        checks: [
          { name: "Rust", state: "CANCELLED" },
          { name: "Rust", state: "SUCCESS" },
        ],
        reviews: [],
      }),
    ).toBe("failed");
  });
});

describe("merge conflict fail-fast (#66)", () => {
  const expecting = parse("checks", [...args, "--expect", "ci"]);
  const bot = { name: "CodeRabbit", state: "SKIPPED" };

  it("returns unavailable when mergeStateStatus is DIRTY with no checks reported", () => {
    expect(
      decide(checks, {
        ...base,
        mergeStateStatus: "DIRTY",
        checks: [],
      }),
    ).toBe("unavailable");
  });

  it("returns unavailable when mergeStateStatus is DIRTY with expected checks missing and no checks running", () => {
    expect(
      decide(expecting, {
        ...base,
        mergeStateStatus: "DIRTY",
        checks: [bot],
      }),
    ).toBe("unavailable");
  });

  it("returns unavailable when mergeable is CONFLICTING with no checks running", () => {
    expect(
      decide(expecting, {
        ...base,
        mergeable: "CONFLICTING",
        checks: [],
      }),
    ).toBe("unavailable");
  });

  it("keeps waiting when mergeStateStatus is DIRTY but a check is still pending", () => {
    expect(
      decide(expecting, {
        ...base,
        mergeStateStatus: "DIRTY",
        checks: [{ name: "ci", state: "PENDING" }],
      }),
    ).toBe("waiting");
  });

  it("keeps waiting for CLEAN or UNKNOWN PRs with missing or empty checks", () => {
    for (const mergeStateStatus of ["CLEAN", "UNKNOWN", "BLOCKED", "BEHIND"]) {
      expect(
        decide(expecting, {
          ...base,
          mergeStateStatus,
          checks: [bot],
        }),
      ).toBe("waiting");
      expect(
        decide(checks, {
          ...base,
          mergeStateStatus,
          checks: [],
        }),
      ).toBe("waiting");
    }
  });

  it("does not override completed checks when mergeStateStatus is DIRTY", () => {
    expect(
      decide(expecting, {
        ...base,
        mergeStateStatus: "DIRTY",
        checks: [{ name: "ci", state: "SUCCESS" }],
      }),
    ).toBe("passed");
    expect(
      decide(expecting, {
        ...base,
        mergeStateStatus: "DIRTY",
        checks: [{ name: "ci", state: "FAILURE" }],
      }),
    ).toBe("failed");
  });

  it("does not fail fast on review waits when mergeStateStatus is DIRTY", () => {
    const review = parse("review", [...args, "--by", "alice"]);
    expect(
      decide(review, {
        ...base,
        mergeStateStatus: "DIRTY",
        checks: [],
        reviews: [],
      }),
    ).toBe("waiting");
  });

  it("decodes mergeStateStatus, mergeable, and baseRefName when present", () => {
    const page = {
      data: {
        repository: {
          pullRequest: {
            state: "OPEN",
            headRefOid: head,
            mergeStateStatus: "DIRTY",
            mergeable: "CONFLICTING",
            baseRefName: "release/v1",
            commits: {
              nodes: [
                {
                  commit: {
                    oid: head,
                    statusCheckRollup: null,
                  },
                },
              ],
            },
          },
        },
      },
    };
    expect(decode(checks, [page])).toMatchObject({
      head,
      state: "OPEN",
      mergeStateStatus: "DIRTY",
      mergeable: "CONFLICTING",
      baseRefName: "release/v1",
      checks: [],
    });
  });
});
