import { expect, it } from "bun:test";
import { existsSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import {
  SubscriptionLimitError,
  diffCreatedSubscriptions,
  isSubscriptionLimitMessage,
  parseSubscriptionIdsForResource,
} from "../packages/gh-wait/src/github_events.ts";
import { parse, type Snapshot } from "../packages/gh-wait/src/wait.ts";
import { wait } from "../packages/gh-wait/src/waiter.ts";
import type { PullRequestPort } from "../packages/gh-wait/src/pull_request_port.ts";
import { recordingSink } from "./fake_pull_request.ts";

const sha = "a".repeat(40);
const url = "https://github.com/flyingrobots/bijou/pull/1238";
const exe = resolve("packages/gh-wait/src/main.ts");

function fixture() {
  const dir = mkdtempSync(join(tmpdir(), "gh-wait-events-"));
  const history = join(dir, "history");
  return {
    dir,
    history,
    run: (args: string[], scenario: string) =>
      Bun.spawnSync([process.execPath, exe, ...args], {
        cwd: dir,
        timeout: 6000,
        env: {
          PATH: resolve("tests/fixtures") + ":" + process.env.PATH,
          HOME: dir,
          PARLEY_VOUS_HISTORY: history,
          SCENARIO: scenario,
          SUB_URL: url,
        },
      }),
  };
}

it("detects EventSubscription.limit_exceeded HTTP 422 messages", () => {
  expect(
    isSubscriptionLimitMessage(
      "HTTP 422: Subscription limit exceeded. Delete a subscription, or wait for one to expire. (https://api.github.com/event-subscriptions)",
    ),
  ).toBe(true);
  expect(isSubscriptionLimitMessage("EventSubscription. limit_exceeded")).toBe(
    true,
  );
  expect(isSubscriptionLimitMessage("EventSubscription.limit_exceeded")).toBe(
    true,
  );
  expect(isSubscriptionLimitMessage("Listening for events.")).toBe(false);
  expect(isSubscriptionLimitMessage("HTTP 502: Bad Gateway")).toBe(false);
});

it("filters subscription IDs to the target resource URL and diffs only newly created ones", () => {
  const raw = JSON.stringify({
    subscriptions: [
      { id: "sub_existing", resource_url: url },
      { id: "sub_other_repo", resource_url: "https://github.com/o/r/pull/1" },
      { id: "sub_trailing", resource_url: url + "/" },
    ],
  });
  const before = parseSubscriptionIdsForResource(raw, url);
  expect([...before].sort()).toEqual(["sub_existing", "sub_trailing"]);

  const afterRaw = JSON.stringify({
    subscriptions: [
      { id: "sub_existing", resource_url: url },
      { id: "sub_new", resource_url: url },
      { id: "sub_other_repo", resource_url: "https://github.com/o/r/pull/1" },
      { id: "sub_other_new", resource_url: "https://github.com/o/r/pull/2" },
    ],
  });
  const after = parseSubscriptionIdsForResource(afterRaw, url);
  expect(diffCreatedSubscriptions(before, after)).toEqual(["sub_new"]);
});

it("maps SubscriptionLimitError to github.subscription_limit instead of github.disconnected", async () => {
  const target = parse("checks", [url, "--head", sha, "--timeout", "5"]);
  const pending: Snapshot = {
    head: sha,
    state: "OPEN",
    checks: [{ name: "ci", state: "PENDING" }],
    reviews: [],
  };
  const port: PullRequestPort = {
    read: async () => pending,
    async *events() {
      throw new SubscriptionLimitError(
        "HTTP 422: Subscription limit exceeded.\nEventSubscription. limit_exceeded",
      );
    },
  };
  const out = recordingSink();
  await wait(out.sink, target, port);
  expect(out.status()).toBe(2);
  expect(out.results.at(-1)?.outcome).toBe("unavailable");
  expect(out.errors).toHaveLength(1);
  expect(out.errors[0]).toMatchObject({
    code: "github.subscription_limit",
  });
  const remedy = String((out.errors[0] as { remedy?: unknown }).remedy ?? "");
  expect(remedy).toContain("gh api /event-subscriptions");
  expect(remedy).toContain("DELETE /event-subscriptions/<id>");
});

it("surfaces limit_exceeded from gh event listen without masking as github.disconnected", () => {
  const f = fixture();
  try {
    const p = f.run(
      ["checks", url, "--head", sha, "--timeout", "4"],
      "limit_exceeded",
    );
    expect(p.exitCode).toBe(2);
    const records = (p.stdout.toString() + "\n" + p.stderr.toString())
      .trim()
      .split("\n")
      .filter(Boolean)
      .map((line) => JSON.parse(line) as Record<string, unknown>);
    const errorRecord = records.find(
      (r) => r.code === "github.subscription_limit" || r.event === "error",
    );
    expect(errorRecord?.code).toBe("github.subscription_limit");
    expect(errorRecord?.code).not.toBe("github.disconnected");
    expect(String(errorRecord?.remedy)).toContain(
      "gh api /event-subscriptions",
    );
    expect(existsSync(join(f.dir, "deleted_subscriptions"))).toBe(false);
  } finally {
    rmSync(f.dir, { recursive: true, force: true });
  }
}, 10000);

it("deletes only the subscription created by the run on exit", () => {
  const f = fixture();
  try {
    const p = f.run(
      ["checks", url, "--head", sha, "--timeout", "1"],
      "cleanup",
    );
    expect(p.exitCode).toBe(0);
    const deleted = readFileSync(join(f.dir, "deleted_subscriptions"), "utf8")
      .trim()
      .split("\n");
    expect(deleted).toEqual(["/event-subscriptions/sub_created_by_run"]);
  } finally {
    rmSync(f.dir, { recursive: true, force: true });
  }
}, 10000);
