import { execFile, spawn } from "node:child_process";
import { createInterface } from "node:readline";
import { once } from "node:events";
import { promisify } from "node:util";
import { z } from "zod";
import type { Target } from "./wait.ts";
import type { Trigger } from "./pull_request_port.ts";

const execFileAsync = promisify(execFile);
const SUBSCRIPTION_API_TIMEOUT_MS = 5_000;
const MAX_CAPTURED_STDERR_LINES = 20;

const eventSubscriptionSchema = z.object({
  id: z.string().min(1),
  resource_url: z.string(),
});
const eventSubscriptionsResponseSchema = z.object({
  subscriptions: z.array(eventSubscriptionSchema),
});

/** Error raised when GitHub rejects subscription creation due to the account limit (HTTP 422). */
export class SubscriptionLimitError extends Error {
  readonly code = "github.subscription_limit" as const;
  readonly detail: string;
  constructor(detail: string) {
    super(detail);
    this.name = "SubscriptionLimitError";
    this.detail = detail;
  }
}

/** Returns true when `gh event listen` output indicates `EventSubscription.limit_exceeded` (HTTP 422). */
export function isSubscriptionLimitMessage(text: string): boolean {
  return (
    /subscription limit exceeded/i.test(text) ||
    /eventsubscription\.?\s*limit_exceeded/i.test(text)
  );
}

/** Extracts active subscription IDs whose `resource_url` matches `resourceUrl`. */
export function parseSubscriptionIdsForResource(
  raw: string,
  resourceUrl: string,
): Set<string> {
  const normalizedTarget = resourceUrl.replace(/\/+$/, "");
  const parsed = eventSubscriptionsResponseSchema.parse(JSON.parse(raw));
  const ids = new Set<string>();
  for (const sub of parsed.subscriptions) {
    if (sub.resource_url.replace(/\/+$/, "") === normalizedTarget) {
      ids.add(sub.id);
    }
  }
  return ids;
}

/** Returns subscription IDs present in `after` that did not exist in `before`. */
export function diffCreatedSubscriptions(
  before: ReadonlySet<string>,
  after: ReadonlySet<string>,
): string[] {
  const created: string[] = [];
  for (const id of after) {
    if (!before.has(id)) created.push(id);
  }
  return created;
}

async function listSubscriptionsForResource(
  resourceUrl: string,
  signal?: AbortSignal,
): Promise<Set<string> | undefined> {
  const timeoutSignal = AbortSignal.timeout(SUBSCRIPTION_API_TIMEOUT_MS);
  const requestSignal = signal
    ? AbortSignal.any([signal, timeoutSignal])
    : timeoutSignal;
  try {
    const { stdout } = await execFileAsync(
      "gh",
      ["api", "--hostname", "github.com", "/event-subscriptions"],
      {
        signal: requestSignal,
        timeout: SUBSCRIPTION_API_TIMEOUT_MS,
        maxBuffer: 4 * 1024 * 1024,
        encoding: "utf8",
        env: { ...process.env, GH_PROMPT_DISABLED: "1", NO_COLOR: "1" },
      },
    );
    return parseSubscriptionIdsForResource(stdout, resourceUrl);
  } catch {
    return undefined;
  }
}

async function deleteSubscription(id: string): Promise<void> {
  try {
    await execFileAsync(
      "gh",
      [
        "api",
        "--hostname",
        "github.com",
        "-X",
        "DELETE",
        `/event-subscriptions/${encodeURIComponent(id)}`,
      ],
      {
        timeout: SUBSCRIPTION_API_TIMEOUT_MS,
        maxBuffer: 1024 * 1024,
        encoding: "utf8",
        env: { ...process.env, GH_PROMPT_DISABLED: "1", NO_COLOR: "1" },
      },
    );
  } catch {
    // Cleanup is best-effort and must never mask the wait result.
  }
}

/** Subscribes with `gh event listen --follow` and yields attach and change triggers. */
export async function* stream(
  t: Target,
  signal: AbortSignal,
): AsyncGenerator<Trigger> {
  const types = new Set(
    [
      "state.changed",
      "head.changed",
      t.by ? "review.submitted" : "check_suite.status.changed",
    ].map((k) => "com.github.pull_request." + k + ".v1"),
  );
  // Snapshot existing subscriptions for this PR before spawning `gh event listen`.
  // If listing fails, leave `beforeIds` undefined so exit cleanup never deletes anything.
  const beforeIds = await listSubscriptionsForResource(t.url, signal);
  let capturedCreatedIds: string[] | undefined;
  let subscriptionLimit: SubscriptionLimitError | undefined;
  const stderrLines: string[] = [];

  if (signal.aborted) return;

  const gh = spawn(
    "gh",
    [
      "event",
      "listen",
      "--resource",
      t.url,
      "--event",
      [...types].join(","),
      "--follow",
    ],
    {
      stdio: ["ignore", "pipe", "pipe"],
      env: { ...process.env, GH_PROMPT_DISABLED: "1", NO_COLOR: "1" },
    },
  );
  const finished = once(gh, "close").catch(() => undefined);
  let ended = false,
    pending = false,
    attached = false;
  let wake = () => {};
  const stop = () => {
    ended = true;
    wake();
    if (gh.exitCode === null && gh.signalCode === null) gh.kill("SIGKILL");
  };
  signal.addEventListener("abort", stop, { once: true });
  const err = createInterface({ input: gh.stderr });
  const out = createInterface({ input: gh.stdout });
  const errClosed = once(err, "close").catch(() => undefined);
  err.on("line", (line) => {
    if (stderrLines.length < MAX_CAPTURED_STDERR_LINES) {
      stderrLines.push(line);
    } else {
      stderrLines.shift();
      stderrLines.push(line);
    }
    if (isSubscriptionLimitMessage(line)) {
      subscriptionLimit = new SubscriptionLimitError(
        stderrLines.join("\n").trim(),
      );
    }
    if (line.includes("Listening for events.")) {
      attached = true;
      wake();
    }
  });
  out.on("line", (line) => {
    try {
      const value: unknown = JSON.parse(line);
      if (
        value &&
        typeof value === "object" &&
        "type" in value &&
        typeof value.type === "string" &&
        types.has(value.type)
      ) {
        pending = true;
        wake();
      }
    } catch {
      stop();
    }
  });
  void finished.then(() => {
    ended = true;
    wake();
  });
  try {
    let ready = false;
    while (!signal.aborted) {
      if (attached) {
        ready = true;
        attached = false;
        pending = false;
        if (beforeIds !== undefined && capturedCreatedIds === undefined) {
          const afterIds = await listSubscriptionsForResource(t.url, signal);
          if (afterIds !== undefined) {
            capturedCreatedIds = diffCreatedSubscriptions(beforeIds, afterIds);
          }
        }
        if (signal.aborted) break;
        yield "attach";
      } else if (ready && pending) {
        pending = false;
        yield "event";
      } else if (ended) {
        await errClosed;
        const stderrText = stderrLines.join("\n").trim();
        if (!subscriptionLimit && isSubscriptionLimitMessage(stderrText)) {
          subscriptionLimit = new SubscriptionLimitError(stderrText);
        }
        if (subscriptionLimit) throw subscriptionLimit;
        break;
      } else
        await new Promise<void>((resolve) => {
          wake = resolve;
        });
    }
  } finally {
    signal.removeEventListener("abort", stop);
    err.close();
    out.close();
    stop();
    await finished;
    if (beforeIds !== undefined && !subscriptionLimit) {
      let toDelete = capturedCreatedIds;
      if (toDelete === undefined) {
        const afterIds = await listSubscriptionsForResource(t.url);
        if (afterIds !== undefined) {
          toDelete = diffCreatedSubscriptions(beforeIds, afterIds);
        }
      }
      if (toDelete?.length) {
        await Promise.all(toDelete.map((id) => deleteSubscription(id)));
      }
    }
  }
}
