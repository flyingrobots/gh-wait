import { describe, expect, it } from "bun:test";
import {
  parseTag,
  waitTag,
  type TagSnapshot,
} from "../packages/gh-wait/src/tag_waiter.ts";
import type { Sink } from "../packages/gh-wait/src/waiter.ts";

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

describe("parseTag", () => {
  it("parses valid OWNER/REPO and tag with defaults and explicit options", () => {
    expect(parseTag(["flyingrobots/gh-wait", "v1.2.3"])).toEqual({
      repo: "flyingrobots/gh-wait",
      owner: "flyingrobots",
      name: "gh-wait",
      tag: "v1.2.3",
      url: "https://github.com/flyingrobots/gh-wait/releases/tag/v1.2.3",
      timeout: 1800,
      intervalSeconds: 30,
    });
    expect(
      parseTag([
        "flyingrobots/gh-wait",
        "release/v2.0.0",
        "--timeout",
        "120",
        "--interval",
        "10",
      ]),
    ).toEqual({
      repo: "flyingrobots/gh-wait",
      owner: "flyingrobots",
      name: "gh-wait",
      tag: "release/v2.0.0",
      url: "https://github.com/flyingrobots/gh-wait/releases/tag/release/v2.0.0",
      timeout: 120,
      intervalSeconds: 10,
    });
  });

  it("rejects invalid repo, empty/whitespace tag, and bad options before calling gh", () => {
    expect(() => parseTag(["not-a-repo", "v1.0.0"])).toThrow(
      /Expected OWNER\/REPO/,
    );
    expect(() => parseTag(["flyingrobots/gh-wait", ""])).toThrow(/Tag must be/);
    expect(() => parseTag(["flyingrobots/gh-wait", "   "])).toThrow(
      /Tag must be/,
    );
    expect(() => parseTag(["flyingrobots/gh-wait", "v1 0"])).toThrow(
      /Tag must be/,
    );
    expect(() => parseTag(["flyingrobots/gh-wait", "--timeout"])).toThrow(
      /Tag must be/,
    );
    expect(() =>
      parseTag(["flyingrobots/gh-wait", "v1.0.0", "--interval", "1"]),
    ).toThrow(/Interval/);
    expect(() =>
      parseTag(["flyingrobots/gh-wait", "v1.0.0", "--timeout", "0"]),
    ).toThrow(/Timeout/);
    expect(() =>
      parseTag(["flyingrobots/gh-wait", "v1.0.0", "--unknown", "x"]),
    ).toThrow(/Invalid/);
  });
});

describe("waitTag", () => {
  it("keeps waiting on 404 (null) and exits 0 when tag appears", async () => {
    const sha = "a".repeat(40);
    const seq: (TagSnapshot | null)[] = [null, null, { sha }];
    let idx = 0;
    const rec = recordingSink();
    const outcome = await waitTag(
      rec.sink,
      parseTag([
        "flyingrobots/gh-wait",
        "v1.2.3",
        "--timeout",
        "60",
        "--interval",
        "5",
      ]),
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
      pr: "https://github.com/flyingrobots/gh-wait/releases/tag/v1.2.3",
      head: sha,
      actual: sha,
      count: 1,
      pending: 0,
    });
  });

  it("exits 0 immediately when tag is already present", async () => {
    const sha = "c".repeat(40);
    const rec = recordingSink();
    const outcome = await waitTag(
      rec.sink,
      parseTag(["flyingrobots/gh-wait", "v1.0.0"]),
      {
        async read() {
          return { sha };
        },
      },
      async () => {},
    );
    expect(outcome).toBe("passed");
    expect(rec.getStatus()).toBe(0);
    expect(rec.errors).toHaveLength(0);
    expect(rec.results).toHaveLength(1);
    expect(rec.results[0]).toMatchObject({
      outcome: "passed",
      trigger: "stop",
      head: sha,
      count: 1,
      pending: 0,
    });
  });

  it("exits 2 on non-404 port errors", async () => {
    const rec = recordingSink();
    const outcome = await waitTag(
      rec.sink,
      parseTag(["flyingrobots/gh-wait", "v1.2.3"]),
      {
        async read() {
          throw Error("HTTP 500 Internal Server Error");
        },
      },
      async () => {},
    );
    expect(outcome).toBe("unavailable");
    expect(rec.getStatus()).toBe(2);
    expect(rec.errors).toHaveLength(1);
    expect(rec.results.at(-1)).toMatchObject({
      outcome: "unavailable",
      trigger: "stop",
      head: "v1.2.3",
      count: 0,
      pending: 0,
    });
  });

  it("exits 8 on timeout when tag stays absent past deadline", async () => {
    const rec = recordingSink();
    const outcome = await waitTag(
      rec.sink,
      parseTag([
        "flyingrobots/gh-wait",
        "v1.2.3",
        "--timeout",
        "1",
        "--interval",
        "5",
      ]),
      {
        async read() {
          return null;
        },
      },
    );
    expect(outcome).toBe("timeout");
    expect(rec.getStatus()).toBe(8);
    expect(rec.results.at(-1)?.outcome).toBe("timeout");
  });
});
