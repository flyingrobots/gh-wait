import { spawn } from "node:child_process";
import { exits, type Outcome } from "./wait.ts";
import { ref, type Sink } from "./waiter.ts";

/** Parsed arguments for `gh-wait commit`. */
export type CommitTarget = {
  url: string;
  repo: string;
  owner: string;
  name: string;
  sha: string;
  timeout: number;
  intervalSeconds: number;
};

/** One observed GitHub check-run on a commit. */
export type CommitCheck = {
  name: string;
  status: string;
  conclusion: string | null;
};

/** One observed snapshot of a commit's check-runs. */
export type CommitSnapshot = {
  checks: CommitCheck[];
};

/** Port reading the live check-runs for a commit SHA. */
export type CommitPort = {
  read(target: CommitTarget, signal: AbortSignal): Promise<CommitSnapshot>;
};

const REPO_RE = /^([\w.-]+)\/([\w.-]+)$/;
const REPO_URL_RE = /^https:\/\/github\.com\/([\w.-]+\/[\w.-]+)$/;
const SHA_RE = /^[0-9a-fA-F]{40}$/;

/** Parses and validates CLI arguments for `gh-wait commit`. */
export function parseCommit(args: string[]): CommitTarget {
  const [rawRepo, ...rest] = args;
  const repo = rawRepo?.match(REPO_URL_RE)?.[1] ?? rawRepo;
  const repoMatch = repo?.match(REPO_RE);
  const owner = repoMatch?.[1];
  const name = repoMatch?.[2];
  if (
    !rawRepo ||
    !repo ||
    !owner ||
    !name ||
    owner === "." ||
    owner === ".." ||
    name === "." ||
    name === ".."
  ) {
    throw Error("Expected OWNER/REPO or https://github.com/OWNER/REPO");
  }
  const options = new Map<string, string>();
  for (let i = 0; i < rest.length; i += 2) {
    const key = rest[i];
    const value = rest[i + 1];
    if (
      !key ||
      !value ||
      !["--sha", "--timeout", "--interval"].includes(key) ||
      options.has(key)
    ) {
      throw Error("Invalid or duplicate option");
    }
    options.set(key, value);
  }
  const rawSha = options.get("--sha");
  if (!rawSha || !SHA_RE.test(rawSha)) {
    throw Error("Expected --sha with 40 hexadecimal characters");
  }
  const timeoutStr = options.get("--timeout") ?? "1800";
  if (!/^[1-9]\d*$/.test(timeoutStr) || Number(timeoutStr) > 86400) {
    throw Error("Timeout must be 1 to 86400 seconds");
  }
  const intervalStr = options.get("--interval") ?? "30";
  if (
    !/^[1-9]\d*$/.test(intervalStr) ||
    Number(intervalStr) < 5 ||
    Number(intervalStr) > 300
  ) {
    throw Error("Interval must be 5 to 300 seconds");
  }
  return {
    url: `https://github.com/${repo}`,
    repo,
    owner,
    name,
    sha: rawSha.toLowerCase(),
    timeout: Number(timeoutStr),
    intervalSeconds: Number(intervalStr),
  };
}

/** Maps a commit's check-runs to an outcome or `"waiting"`. */
export function decideCommit(checks: CommitCheck[]): Outcome | "waiting" {
  if (checks.length === 0) return "waiting";
  if (checks.some((check) => check.status !== "completed")) return "waiting";
  let sawSuccess = false;
  for (const check of checks) {
    const conclusion = (check.conclusion ?? "").toLowerCase();
    if (conclusion === "success") {
      sawSuccess = true;
    } else if (conclusion !== "skipped" && conclusion !== "neutral") {
      return "failed";
    }
  }
  return sawSuccess ? "passed" : "no_success";
}

function abortableSleep(ms: number, signal: AbortSignal): Promise<void> {
  if (signal.aborted) return Promise.resolve();
  return new Promise((resolve) => {
    const timer = setTimeout(() => {
      signal.removeEventListener("abort", onAbort);
      resolve();
    }, ms);
    const onAbort = () => {
      clearTimeout(timer);
      resolve();
    };
    signal.addEventListener("abort", onAbort, { once: true });
  });
}

/** Production adapter calling `gh api` for commit check-runs (Node- and Bun-compatible). */
export const ghCommitCli: CommitPort = {
  read(target: CommitTarget, signal: AbortSignal): Promise<CommitSnapshot> {
    return new Promise((resolve, reject) => {
      if (signal.aborted) {
        reject(Error("aborted"));
        return;
      }
      const child = spawn(
        "gh",
        [
          "api",
          "--hostname",
          "github.com",
          "--paginate",
          "--slurp",
          `repos/${target.owner}/${target.name}/commits/${target.sha}/check-runs`,
        ],
        { stdio: ["ignore", "pipe", "pipe"] },
      );
      let stdout = "";
      let stderr = "";
      let settled = false;
      const done = (fn: () => void) => {
        if (settled) return;
        settled = true;
        signal.removeEventListener("abort", onAbort);
        fn();
      };
      const onAbort = () => {
        child.kill("SIGKILL");
        done(() => reject(Error("aborted")));
      };
      signal.addEventListener("abort", onAbort, { once: true });
      child.stdout.setEncoding("utf8");
      child.stderr.setEncoding("utf8");
      child.stdout.on("data", (chunk: string) => {
        stdout += chunk;
      });
      child.stderr.on("data", (chunk: string) => {
        stderr += chunk;
      });
      child.on("error", (err) => done(() => reject(err)));
      child.on("close", (exitCode) => {
        done(() => {
          if (exitCode !== 0) {
            reject(
              Error(stderr.trim() || `gh api exited with status ${exitCode}`),
            );
            return;
          }
          try {
            const raw = JSON.parse(stdout) as unknown;
            const pages = Array.isArray(raw) ? raw : [raw];
            const checkRuns: unknown[] = [];
            for (const page of pages) {
              const p = page as { check_runs?: unknown };
              if (!Array.isArray(p.check_runs)) {
                reject(Error("gh api returned missing check_runs array"));
                return;
              }
              checkRuns.push(...p.check_runs);
            }
            const checks: CommitCheck[] = checkRuns.map((entry) => {
              const item = entry as {
                name?: unknown;
                status?: unknown;
                conclusion?: unknown;
              };
              if (typeof item.status !== "string" || !item.status) {
                throw Error("gh api returned check-run with missing status");
              }
              return {
                name: typeof item.name === "string" ? item.name : "check",
                status: item.status,
                conclusion:
                  typeof item.conclusion === "string" ? item.conclusion : null,
              };
            });
            resolve({ checks });
          } catch (err) {
            reject(err);
          }
        });
      });
    });
  },
};

/**
 * Waits locally for a commit's check-runs to complete with bounded timeout and
 * structured Parley-vous snapshots.
 */
export async function waitCommit(
  run: Sink,
  target: CommitTarget,
  port: CommitPort,
  sleep: (ms: number, signal: AbortSignal) => Promise<void> = abortableSleep,
): Promise<Outcome> {
  const controller = new AbortController();
  let activeController = controller;
  let interrupted = false;
  const interrupt = () => {
    interrupted = true;
    activeController.abort("interrupted");
  };
  const deadline = setTimeout(
    () => controller.abort("timeout"),
    target.timeout * 1000,
  );
  process.on("SIGINT", interrupt);
  process.on("SIGTERM", interrupt);

  let last: CommitSnapshot | undefined;
  let result: Outcome;
  let first = true;
  const publish = (
    outcome: Outcome | "waiting",
    trigger: "attach" | "event" | "stop",
  ) => {
    const pendingChecks = last
      ? last.checks.filter((check) => check.status !== "completed")
      : [];
    run.result(
      {
        event: "result",
        outcome,
        trigger,
        head: target.sha,
        pr: target.url,
        count: last ? last.checks.length : 0,
        pending: pendingChecks.length,
        ...(last ? { actual: target.sha } : {}),
        ...(outcome === "waiting" && pendingChecks.length > 0
          ? {
              waiting_for: pendingChecks.map((check) => ({
                name: check.name,
                state: check.status.toUpperCase(),
              })),
            }
          : {}),
      },
      ref,
    );
  };

  const reconcileOnTimeout = async (): Promise<Outcome> => {
    const finalController = new AbortController();
    activeController = finalController;
    const finalTimer = setTimeout(() => finalController.abort(), 10_000);
    try {
      last = await port.read(target, finalController.signal);
      if (interrupted) return "interrupted";
      const finalDecided = decideCommit(last.checks);
      return finalDecided !== "waiting" ? finalDecided : "timeout";
    } catch {
      return interrupted ? "interrupted" : "timeout";
    } finally {
      clearTimeout(finalTimer);
    }
  };

  try {
    for (;;) {
      try {
        last = await port.read(target, controller.signal);
      } catch {
        if (interrupted) {
          result = "interrupted";
          break;
        }
        if (controller.signal.aborted) {
          result = await reconcileOnTimeout();
          break;
        }
        result = "unavailable";
        break;
      }
      if (interrupted) {
        result = "interrupted";
        break;
      }
      const decided = decideCommit(last.checks);
      if (decided !== "waiting") {
        result = decided;
        break;
      }
      publish("waiting", first ? "attach" : "event");
      first = false;
      await sleep(target.intervalSeconds * 1000, controller.signal);
      if (interrupted) {
        result = "interrupted";
        break;
      }
      if (controller.signal.aborted) {
        result = await reconcileOnTimeout();
        break;
      }
    }
  } finally {
    clearTimeout(deadline);
    process.off("SIGINT", interrupt);
    process.off("SIGTERM", interrupt);
  }

  if (result === "unavailable") {
    run.error({
      code: "github.unavailable",
      problem: "GitHub commit check-runs observation failed",
      remedy: "Check gh auth status, repository, and commit SHA, then retry.",
    });
  }
  publish(result, "stop");
  run.end(exits[result]);
  return result;
}
