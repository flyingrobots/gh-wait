import { describe, expect, test } from "bun:test";
import Ajv2020 from "ajv/dist/2020";
import { snapshotSchema as schema } from "@flyingrobots/gh-wait-schema";
import {
  buildWaitingFor,
  computeEta,
  formatDuration,
  formatLocalEta,
  median,
  percentile,
} from "../packages/gh-wait/src/eta.ts";
import type { Snapshot, Target } from "../packages/gh-wait/src/wait.ts";

describe("eta helpers", () => {
  test("median and percentile compute sorted statistics", () => {
    expect(median([100, 300, 200])).toBe(200);
    expect(median([100, 200, 300, 400])).toBe(250);
    expect(percentile([10, 20, 30, 40, 50, 60, 70, 80, 90, 100], 90)).toBe(90);
  });

  test("formatDuration renders compact human units", () => {
    expect(formatDuration(45)).toBe("45s");
    expect(formatDuration(720)).toBe("12m");
    expect(formatDuration(3900)).toBe("1h5m");
    expect(formatLocalEta("2026-12-20T21:23:22.465Z")).toMatch(
      /\d{2}:\d{2}:\d{2}/,
    );
  });

  test("buildWaitingFor and computeEta estimate remaining time from history", () => {
    const now = Date.parse("2026-12-20T12:05:00Z");
    const target: Target = {
      url: "https://github.com/example/repo/pull/1",
      repo: "example/repo",
      number: 1,
      head: "a".repeat(40),
      timeout: 1800,
      expect: ["lint"],
    };
    const snapshot: Snapshot = {
      head: target.head,
      state: "OPEN",
      checks: [
        {
          name: "Checks",
          state: "PENDING",
          startedAt: "2026-12-20T12:00:00Z",
        },
        { name: "Sparse", state: "PENDING" },
      ],
      reviews: [],
    };
    const items = buildWaitingFor(
      target,
      snapshot,
      {
        durations: {
          Checks: [600, 900, 900, 1200],
          Sparse: [100],
          lint: [60, 120],
        },
        basis: "recent successful GitHub Actions workflow runs",
      },
      now,
    );
    expect(items).toHaveLength(3);
    expect(items[0]).toMatchObject({
      name: "Checks",
      state: "PENDING",
      elapsed_seconds: 300,
      estimated_seconds: 900,
      p90_seconds: 1200,
      sample_count: 4,
    });
    expect(items[1]).toEqual({ name: "Sparse", state: "PENDING" });
    expect(items[2]).toMatchObject({
      name: "lint",
      state: "MISSING",
      sample_count: 2,
    });

    const startedAt = Date.parse("2026-12-20T12:04:00Z");
    const eta = computeEta(items, now, startedAt);
    expect(eta).toEqual({
      remaining_seconds: 600,
      p90_remaining_seconds: 900,
      remaining_job_count: 3,
      bottleneck_name: "Checks",
      bottleneck_remaining_seconds: 600,
      bottleneck_share: 87,
      summary:
        "3 jobs remain (2 estimated); Checks takes ~10m (87% of estimated work)",
      wait_started_at: "2026-12-20T12:04:00.000Z",
      wait_elapsed_seconds: 60,
      estimated_arrival_at: "2026-12-20T12:15:00.000Z",
      sample_count: 2,
      basis:
        "recent successful GitHub Actions workflow runs (partial: 2/3 pending items estimated)",
    });
  });

  test("buildWaitingFor uses per-name basisByName when sources are mixed", () => {
    const now = Date.parse("2026-12-20T21:00:00Z");
    const items = buildWaitingFor(
      {
        url: "https://github.com/example/repo/pull/1",
        repo: "example/repo",
        number: 1,
        head: "a".repeat(40),
        timeout: 600,
        expect: [],
      },
      {
        head: "a".repeat(40),
        state: "OPEN",
        checks: [
          { name: "lint", state: "PENDING" },
          { name: "Integration", state: "PENDING" },
        ],
        reviews: [],
      },
      {
        durations: {
          lint: [30, 40],
          Integration: [120, 140],
        },
        basis: "recent successful GitHub Actions jobs and workflow runs",
        basisByName: {
          lint: "recent successful GitHub Actions jobs",
          Integration: "recent successful GitHub Actions workflow runs",
        },
      },
      now,
    );
    expect(items.find((i) => i.name === "lint")?.basis).toBe(
      "recent successful GitHub Actions jobs",
    );
    expect(items.find((i) => i.name === "Integration")?.basis).toBe(
      "recent successful GitHub Actions workflow runs",
    );
  });

  test("computeEta returns undefined when no pending item has enough evidence", () => {
    expect(
      computeEta([{ name: "coderabbitai", state: "AWAITING_REVIEW" }]),
    ).toBeUndefined();
  });

  test("computeEta explains single-job wait", () => {
    const eta = computeEta([
      {
        name: "checks",
        state: "PENDING",
        elapsed_seconds: 10,
        estimated_seconds: 610,
        sample_count: 5,
        basis: "recent successful GitHub Actions jobs",
      },
    ]);
    expect(eta?.remaining_job_count).toBe(1);
    expect(eta?.bottleneck_name).toBe("checks");
    expect(eta?.bottleneck_remaining_seconds).toBe(600);
    expect(eta?.bottleneck_share).toBe(100);
    expect(eta?.summary).toBe("1 job remains; checks (~10m)");
  });

  test("computeEta identifies dominant bottleneck across multiple jobs", () => {
    const eta = computeEta([
      {
        name: "changelog",
        state: "PENDING",
        elapsed_seconds: 0,
        estimated_seconds: 8,
        sample_count: 4,
        basis: "recent successful GitHub Actions jobs",
      },
      {
        name: "checks",
        state: "PENDING",
        elapsed_seconds: 0,
        estimated_seconds: 849,
        sample_count: 4,
        basis: "recent successful GitHub Actions jobs",
      },
    ]);
    expect(eta?.remaining_job_count).toBe(2);
    expect(eta?.bottleneck_name).toBe("checks");
    expect(eta?.bottleneck_remaining_seconds).toBe(849);
    expect(eta?.bottleneck_share).toBe(99);
    expect(eta?.summary).toBe(
      "2 jobs remain; checks takes ~14m (99% of remaining work)",
    );
  });

  test("computeEta breaks ties deterministically and counts unestimated jobs", () => {
    const eta = computeEta([
      {
        name: "zeta",
        state: "PENDING",
        elapsed_seconds: 0,
        estimated_seconds: 120,
        sample_count: 3,
      },
      {
        name: "alpha",
        state: "PENDING",
        elapsed_seconds: 0,
        estimated_seconds: 120,
        sample_count: 3,
      },
      {
        name: "CodeRabbit",
        state: "PENDING",
      },
    ]);
    expect(eta?.remaining_job_count).toBe(3);
    expect(eta?.bottleneck_name).toBe("alpha");
    expect(eta?.bottleneck_share).toBe(50);
    expect(eta?.summary).toBe(
      "3 jobs remain (2 estimated); alpha takes ~2m (50% of estimated work)",
    );
  });

  test("computeEta omits bottleneck_share when all pending checks are overdue", () => {
    const eta = computeEta([
      {
        name: "beta",
        state: "PENDING",
        elapsed_seconds: 120,
        estimated_seconds: 60,
        sample_count: 3,
      },
      {
        name: "alpha",
        state: "PENDING",
        elapsed_seconds: 120,
        estimated_seconds: 60,
        sample_count: 3,
      },
    ]);
    expect(eta?.remaining_seconds).toBe(0);
    expect(eta?.bottleneck_name).toBe("alpha");
    expect(eta?.bottleneck_share).toBeUndefined();
    expect(eta?.summary).toBe("2 jobs remain; alpha takes ~0s");
  });

  test("generated Wesley JSON Schema accepts v1.1.0 snapshot with ETA fields", () => {
    const ajv = new Ajv2020({ strict: false });
    const validate = ajv.compile(schema);
    expect(
      validate({
        event: "result",
        t: 1700000000000,
        seq: 2,
        run: "run-1",
        _schema: { id: "gh-wait.snapshot", version: "1.1.0" },
        outcome: "waiting",
        pr: "https://github.com/example/repo/pull/1",
        head: "a".repeat(40),
        trigger: "attach",
        count: 1,
        pending: 1,
        waiting_for: [
          {
            name: "Checks",
            state: "PENDING",
            elapsed_seconds: 30,
            estimated_seconds: 600,
            sample_count: 5,
          },
        ],
        eta: {
          remaining_seconds: 570,
          p90_remaining_seconds: 870,
          sample_count: 5,
          basis: "recent successful GitHub Actions workflow runs",
        },
      }),
    ).toBe(true);
  });
});
