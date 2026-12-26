import { describe, expect, it } from "bun:test";
import {
  decideCommit,
  parseCommit,
  waitCommit,
  type CommitSnapshot,
} from "../packages/gh-wait/src/commit_waiter.ts";
import type { Sink } from "../packages/gh-wait/src/waiter.ts";

const repo = "flyingrobots/gh-wait";
const repoUrl = `https://github.com/${repo}`;
const sha = "A".repeat(40);
const normalizedSha = "a".repeat(40);

function recordingSink() {
  const results: Record<string, unknown>[] = [];
  const errors: unknown[] = [];
  let status: number | undefined;
  let seq = 0;
  const sink: Sink = {
    result(payload) {
      results.push(payload);
      return seq++;
    },
    error(payload) {
      errors.push(payload);
      return seq++;
    },
    end(code) {
      status = code;
      return seq++;
    },
  };
  return { sink, results, errors, getStatus: () => status };
}

describe("parseCommit", () => {
  it("parses OWNER/REPO and URL forms with defaults and lowercases SHA", () => {
    expect(parseCommit([repo, "--sha", sha])).toEqual({
      url: repoUrl,
      repo,
      owner: "flyingrobots",
      name: "gh-wait",
      sha: normalizedSha,
      timeout: 1800,
      intervalSeconds: 30,
    });
    expect(
      parseCommit([
        repoUrl,
        "--sha",
        normalizedSha,
        "--timeout",
        "120",
        "--interval",
        "10",
      ]),
    ).toEqual({
      url: repoUrl,
      repo,
      owner: "flyingrobots",
      name: "gh-wait",
      sha: normalizedSha,
      timeout: 120,
      intervalSeconds: 10,
    });
  });

  it("rejects invalid repos, SHAs, and options before calling gh", () => {
    expect(() => parseCommit(["not-a-repo", "--sha", normalizedSha])).toThrow(
      /OWNER\/REPO/,
    );
    expect(() =>
      parseCommit([
        "https://github.com/flyingrobots/gh-wait/pull/1",
        "--sha",
        normalizedSha,
      ]),
    ).toThrow(/OWNER\/REPO/);
    expect(() => parseCommit([repo, "--sha", "abc123"])).toThrow(/40 hex/);
    expect(() => parseCommit([repo])).toThrow(/--sha/);
    expect(() =>
      parseCommit([repo, "--sha", normalizedSha, "--interval", "1"]),
    ).toThrow(/Interval/);
    expect(() =>
      parseCommit([repo, "--sha", normalizedSha, "--timeout", "0"]),
    ).toThrow(/Timeout/);
    expect(() =>
      parseCommit([repo, "--sha", normalizedSha, "--unknown", "x"]),
    ).toThrow(/Invalid/);
  });
});

describe("decideCommit", () => {
  it("maps commit check-run sets accurately", () => {
    expect(decideCommit([])).toBe("waiting");
    expect(
      decideCommit([{ name: "test", status: "in_progress", conclusion: null }]),
    ).toBe("waiting");
    expect(
      decideCommit([
        { name: "test", status: "completed", conclusion: "success" },
        { name: "lint", status: "completed", conclusion: "skipped" },
        { name: "info", status: "completed", conclusion: "neutral" },
      ]),
    ).toBe("passed");
    expect(
      decideCommit([
        { name: "lint", status: "completed", conclusion: "skipped" },
        { name: "info", status: "completed", conclusion: "neutral" },
      ]),
    ).toBe("no_success");
    expect(
      decideCommit([
        { name: "test", status: "completed", conclusion: "success" },
        { name: "build", status: "completed", conclusion: "failure" },
      ]),
    ).toBe("failed");
    expect(
      decideCommit([
        { name: "build", status: "completed", conclusion: "cancelled" },
      ]),
    ).toBe("failed");
  });
});

describe("waitCommit", () => {
  it("emits waiting snapshots and exits 0 when checks pass", async () => {
    const seq: CommitSnapshot[] = [
      { checks: [] },
      { checks: [{ name: "ci", status: "in_progress", conclusion: null }] },
      {
        checks: [
          { name: "ci", status: "completed", conclusion: "success" },
          { name: "lint", status: "completed", conclusion: "skipped" },
        ],
      },
    ];
    let idx = 0;
    const rec = recordingSink();
    const outcome = await waitCommit(
      rec.sink,
      parseCommit([repo, "--sha", sha, "--timeout", "60", "--interval", "5"]),
      {
        async read() {
          return seq[Math.min(idx++, seq.length - 1)]!;
        },
      },
      async () => {},
    );
    expect(outcome).toBe("passed");
    expect(rec.getStatus()).toBe(0);
    expect(rec.errors).toHaveLength(0);
    expect(rec.results.map((r) => [r.outcome, r.trigger])).toEqual([
      ["waiting", "attach"],
      ["waiting", "event"],
      ["passed", "stop"],
    ]);
    expect(rec.results.at(-1)).toMatchObject({
      event: "result",
      pr: repoUrl,
      head: normalizedSha,
      count: 2,
      pending: 0,
    });
  });

  it("exits 1 on failed checks and 2 on port errors", async () => {
    const failRec = recordingSink();
    const failOutcome = await waitCommit(
      failRec.sink,
      parseCommit([repo, "--sha", normalizedSha]),
      {
        async read() {
          return {
            checks: [
              { name: "ci", status: "completed", conclusion: "failure" },
            ],
          };
        },
      },
      async () => {},
    );
    expect(failOutcome).toBe("failed");
    expect(failRec.getStatus()).toBe(1);

    const errRec = recordingSink();
    const errOutcome = await waitCommit(
      errRec.sink,
      parseCommit([repo, "--sha", normalizedSha]),
      {
        async read() {
          throw Error("network down");
        },
      },
      async () => {},
    );
    expect(errOutcome).toBe("unavailable");
    expect(errRec.getStatus()).toBe(2);
    expect(errRec.errors).toHaveLength(1);
  });

  it("exits 8 on timeout when checks remain pending past deadline", async () => {
    const rec = recordingSink();
    const outcome = await waitCommit(
      rec.sink,
      parseCommit([
        repo,
        "--sha",
        normalizedSha,
        "--timeout",
        "1",
        "--interval",
        "5",
      ]),
      {
        async read() {
          return {
            checks: [{ name: "ci", status: "in_progress", conclusion: null }],
          };
        },
      },
    );
    expect(outcome).toBe("timeout");
    expect(rec.getStatus()).toBe(8);
    expect(rec.results.at(-1)?.outcome).toBe("timeout");
  });
});
