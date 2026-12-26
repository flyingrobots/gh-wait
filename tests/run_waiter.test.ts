import { describe, expect, it } from "bun:test";
import {
  decideRun,
  parseRun,
  waitRun,
  type RunSnapshot,
} from "../packages/gh-wait/src/run_waiter.ts";
import type { Sink } from "../packages/gh-wait/src/waiter.ts";

const runUrl =
  "https://github.com/flyingrobots/wesley/actions/runs/51904103347";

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

describe("parseRun", () => {
  it("parses valid workflow run URLs and defaults", () => {
    expect(parseRun([runUrl])).toEqual({
      url: runUrl,
      repo: "flyingrobots/wesley",
      runId: "51904103347",
      timeout: 1800,
      intervalSeconds: 30,
    });
    expect(parseRun([runUrl, "--timeout", "120", "--interval", "10"])).toEqual({
      url: runUrl,
      repo: "flyingrobots/wesley",
      runId: "51904103347",
      timeout: 120,
      intervalSeconds: 10,
    });
  });

  it("rejects invalid URLs and bad options before calling gh", () => {
    expect(() =>
      parseRun(["https://github.com/flyingrobots/wesley/pull/1"]),
    ).toThrow(/actions\/runs/);
    expect(() => parseRun([runUrl, "--interval", "1"])).toThrow(/Interval/);
    expect(() => parseRun([runUrl, "--timeout", "0"])).toThrow(/Timeout/);
    expect(() => parseRun([runUrl, "--unknown", "x"])).toThrow(/Invalid/);
  });
});

describe("decideRun", () => {
  it("maps workflow run states accurately", () => {
    expect(decideRun({ status: "queued", conclusion: null })).toBe("waiting");
    expect(decideRun({ status: "in_progress", conclusion: null })).toBe(
      "waiting",
    );
    expect(decideRun({ status: "completed", conclusion: "success" })).toBe(
      "passed",
    );
    expect(decideRun({ status: "completed", conclusion: "failure" })).toBe(
      "failed",
    );
    expect(decideRun({ status: "completed", conclusion: "cancelled" })).toBe(
      "failed",
    );
    expect(decideRun({ status: "completed", conclusion: "skipped" })).toBe(
      "no_success",
    );
  });
});

describe("waitRun", () => {
  it("emits waiting snapshots and exits 0 on success", async () => {
    const seq: RunSnapshot[] = [
      { status: "queued", conclusion: null, workflowName: "Rust Product" },
      { status: "in_progress", conclusion: null, workflowName: "Rust Product" },
      {
        status: "completed",
        conclusion: "success",
        headSha: "b".repeat(40),
        workflowName: "Rust Product",
      },
    ];
    let idx = 0;
    const rec = recordingSink();
    const outcome = await waitRun(
      rec.sink,
      parseRun([runUrl, "--timeout", "60", "--interval", "5"]),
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
  });

  it("exits 1 on failure and 2 on port errors", async () => {
    const failRec = recordingSink();
    const failOutcome = await waitRun(
      failRec.sink,
      parseRun([runUrl]),
      {
        async read() {
          return { status: "completed", conclusion: "failure" };
        },
      },
      async () => {},
    );
    expect(failOutcome).toBe("failed");
    expect(failRec.getStatus()).toBe(1);

    const errRec = recordingSink();
    const errOutcome = await waitRun(
      errRec.sink,
      parseRun([runUrl]),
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

  it("exits 8 on timeout when run remains pending past deadline", async () => {
    const rec = recordingSink();
    const outcome = await waitRun(
      rec.sink,
      parseRun([runUrl, "--timeout", "1", "--interval", "5"]),
      {
        async read() {
          return { status: "in_progress", conclusion: null };
        },
      },
    );
    expect(outcome).toBe("timeout");
    expect(rec.getStatus()).toBe(8);
    expect(rec.results.at(-1)?.outcome).toBe("timeout");
  });
});
