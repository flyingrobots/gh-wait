import { describe, expect, it } from "bun:test";
import {
  commandArgSchemas,
  invocationSchema,
  parseCli,
} from "@flyingrobots/gh-wait-schema";
import { parseCommit } from "../packages/gh-wait/src/commit_waiter.ts";
import { parseRun } from "../packages/gh-wait/src/run_waiter.ts";
import { parseTag } from "../packages/gh-wait/src/tag_waiter.ts";

// Oracle: spec/gh-wait-cli.graphql, docs/topics/waiter/README.md, and
// existing parseRun / parseCommit / parseTag defaults (timeout=1800, interval=30).
const RUN_URL =
  "https://github.com/flyingrobots/gh-wait/actions/runs/51904103347";
const PR_URL = "https://github.com/flyingrobots/gh-wait/pull/38";
const REPO = "flyingrobots/gh-wait";
const SHA = "a".repeat(40);

describe("generated CLI schema and parser contract for all six commands", () => {
  it("exposes commandArgSchemas and invocationSchema for all six commands", () => {
    const expectedCommands = [
      "checks",
      "commit",
      "review",
      "run",
      "tag",
      "view",
    ];
    expect(Object.keys(commandArgSchemas).sort()).toEqual(expectedCommands);

    const invocationCommands: string[] = invocationSchema.oneOf
      .map((entry) => entry.properties.command.const)
      .sort();
    expect(invocationCommands).toEqual(expectedCommands);

    expect(commandArgSchemas.run.properties.timeout.default).toBe(1800);
    expect(commandArgSchemas.run.properties.interval.default).toBe(30);
    expect(commandArgSchemas.commit.properties.timeout.default).toBe(1800);
    expect(commandArgSchemas.commit.properties.interval.default).toBe(30);
    expect(commandArgSchemas.tag.properties.timeout.default).toBe(1800);
    expect(commandArgSchemas.tag.properties.interval.default).toBe(30);
  });

  it("parses run with positional url and default timeout and interval", () => {
    const parsed = parseCli(["run", RUN_URL]);
    expect(parsed).toEqual({
      ok: true,
      value: {
        kind: "command",
        invocation: {
          command: "run",
          args: {
            url: RUN_URL,
            timeout: 1800,
            interval: 30,
          },
        },
      },
    });
  });

  it("parses run with explicit --timeout and --interval flags", () => {
    const parsed = parseCli([
      "run",
      RUN_URL,
      "--timeout",
      "120",
      "--interval",
      "10",
    ]);
    expect(parsed).toEqual({
      ok: true,
      value: {
        kind: "command",
        invocation: {
          command: "run",
          args: {
            url: RUN_URL,
            timeout: 120,
            interval: 10,
          },
        },
      },
    });
  });

  it("rejects run when required positional url is missing", () => {
    const parsed = parseCli(["run"]);
    expect(parsed.ok).toBe(false);
    if (!parsed.ok) {
      expect(parsed.error.diagnostic).toEqual({
        code: "cli.missing_required",
        command: "run",
        field: "url",
      });
    }
  });

  it("parses commit with positional repo, required --sha, and defaults", () => {
    const parsed = parseCli(["commit", REPO, "--sha", SHA]);
    expect(parsed).toEqual({
      ok: true,
      value: {
        kind: "command",
        invocation: {
          command: "commit",
          args: {
            repo: REPO,
            sha: SHA,
            timeout: 1800,
            interval: 30,
          },
        },
      },
    });
  });

  it("parses commit with explicit --timeout and --interval flags", () => {
    const parsed = parseCli([
      "commit",
      REPO,
      "--sha",
      SHA,
      "--timeout",
      "240",
      "--interval",
      "15",
    ]);
    expect(parsed).toEqual({
      ok: true,
      value: {
        kind: "command",
        invocation: {
          command: "commit",
          args: {
            repo: REPO,
            sha: SHA,
            timeout: 240,
            interval: 15,
          },
        },
      },
    });
  });

  it("rejects commit when required --sha flag is missing", () => {
    const parsed = parseCli(["commit", REPO]);
    expect(parsed.ok).toBe(false);
    if (!parsed.ok) {
      expect(parsed.error.diagnostic).toEqual({
        code: "cli.missing_required",
        command: "commit",
        field: "sha",
      });
    }
  });

  it("parses tag with positional repo and tag and default timeout and interval", () => {
    const parsed = parseCli(["tag", REPO, "v1.2.3"]);
    expect(parsed).toEqual({
      ok: true,
      value: {
        kind: "command",
        invocation: {
          command: "tag",
          args: {
            repo: REPO,
            tag: "v1.2.3",
            timeout: 1800,
            interval: 30,
          },
        },
      },
    });
  });

  it("parses tag with explicit --timeout and --interval flags", () => {
    const parsed = parseCli([
      "tag",
      REPO,
      "release/v2.0.0",
      "--timeout",
      "300",
      "--interval",
      "12",
    ]);
    expect(parsed).toEqual({
      ok: true,
      value: {
        kind: "command",
        invocation: {
          command: "tag",
          args: {
            repo: REPO,
            tag: "release/v2.0.0",
            timeout: 300,
            interval: 12,
          },
        },
      },
    });
  });

  it("rejects tag when required second positional tag is missing", () => {
    const parsed = parseCli(["tag", REPO]);
    expect(parsed.ok).toBe(false);
    if (!parsed.ok) {
      expect(parsed.error.diagnostic).toEqual({
        code: "cli.missing_required",
        command: "tag",
        field: "tag",
      });
    }
  });

  it("matches timeout and interval defaults between generated CLI and existing waiter parsers", () => {
    const runDefaults = parseRun([RUN_URL]);
    const commitDefaults = parseCommit([REPO, "--sha", SHA]);
    const tagDefaults = parseTag([REPO, "v1.2.3"]);

    const runCli = parseCli(["run", RUN_URL]);
    const commitCli = parseCli(["commit", REPO, "--sha", SHA]);
    const tagCli = parseCli(["tag", REPO, "v1.2.3"]);

    expect(runCli.ok).toBe(true);
    expect(commitCli.ok).toBe(true);
    expect(tagCli.ok).toBe(true);

    if (
      runCli.ok &&
      runCli.value.kind === "command" &&
      runCli.value.invocation.command === "run"
    ) {
      expect(runCli.value.invocation.args.timeout).toBe(runDefaults.timeout);
      expect(runCli.value.invocation.args.interval).toBe(
        runDefaults.intervalSeconds,
      );
    } else {
      throw new Error("Expected run command invocation");
    }

    if (
      commitCli.ok &&
      commitCli.value.kind === "command" &&
      commitCli.value.invocation.command === "commit"
    ) {
      expect(commitCli.value.invocation.args.timeout).toBe(
        commitDefaults.timeout,
      );
      expect(commitCli.value.invocation.args.interval).toBe(
        commitDefaults.intervalSeconds,
      );
    } else {
      throw new Error("Expected commit command invocation");
    }

    if (
      tagCli.ok &&
      tagCli.value.kind === "command" &&
      tagCli.value.invocation.command === "tag"
    ) {
      expect(tagCli.value.invocation.args.timeout).toBe(tagDefaults.timeout);
      expect(tagCli.value.invocation.args.interval).toBe(
        tagDefaults.intervalSeconds,
      );
    } else {
      throw new Error("Expected tag command invocation");
    }
  });

  it("preserves existing checks, review, and view argument shapes and defaults", () => {
    expect(
      parseCli([
        "checks",
        PR_URL,
        "--head",
        SHA,
        "--expect",
        "ci",
        "--expect",
        "lint",
      ]),
    ).toEqual({
      ok: true,
      value: {
        kind: "command",
        invocation: {
          command: "checks",
          args: {
            url: PR_URL,
            head: SHA,
            expect: ["ci", "lint"],
            timeout: 1800,
          },
        },
      },
    });

    expect(
      parseCli(["review", PR_URL, "--head", SHA, "--by", "octocat"]),
    ).toEqual({
      ok: true,
      value: {
        kind: "command",
        invocation: {
          command: "review",
          args: {
            url: PR_URL,
            head: SHA,
            by: "octocat",
            timeout: 1800,
          },
        },
      },
    });

    expect(
      parseCli([
        "view",
        "--history",
        "/tmp/history",
        "--dag",
        "/tmp/dag.json",
        "--focus",
        "flyingrobots/gh-wait#38",
      ]),
    ).toEqual({
      ok: true,
      value: {
        kind: "command",
        invocation: {
          command: "view",
          args: {
            history: "/tmp/history",
            dag: "/tmp/dag.json",
            focus: "flyingrobots/gh-wait#38",
          },
        },
      },
    });
  });
});
