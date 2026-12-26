import { spawn } from "node:child_process";
import { exits, type Outcome } from "./wait.ts";
import { ref, type Sink } from "./waiter.ts";

/** Parsed arguments for `gh-wait run`. */
export type RunTarget = {
  url: string;
  repo: string;
  runId: string;
  timeout: number;
  intervalSeconds: number;
};

/** One observed snapshot of a GitHub Actions workflow run. */
export type RunSnapshot = {
  status: string;
  conclusion: string | null;
  headSha?: string;
  workflowName?: string;
};

/** Port reading the live status of a GitHub Actions workflow run. */
export type RunPort = {
  read(target: RunTarget, signal: AbortSignal): Promise<RunSnapshot>;
};

const RUN_URL_RE =
  /^https:\/\/github\.com\/([\w.-]+\/[\w.-]+)\/actions\/runs\/([1-9]\d*)$/;

/** Parses and validates CLI arguments for `gh-wait run`. */
export function parseRun(args: string[]): RunTarget {
  const [url, ...rest] = args;
  const match = url?.match(RUN_URL_RE);
  const repo = match?.[1];
  const runId = match?.[2];
  if (!url || !repo || !runId) {
    throw Error("Expected https://github.com/OWNER/REPO/actions/runs/RUN_ID");
  }
  const options = new Map<string, string>();
  for (let i = 0; i < rest.length; i += 2) {
    const key = rest[i];
    const value = rest[i + 1];
    if (
      !key ||
      !value ||
      !["--timeout", "--interval"].includes(key) ||
      options.has(key)
    ) {
      throw Error("Invalid or duplicate option");
    }
    options.set(key, value);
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
    url,
    repo,
    runId,
    timeout: Number(timeoutStr),
    intervalSeconds: Number(intervalStr),
  };
}

/** Maps a workflow run snapshot to an outcome or `"waiting"`. */
export function decideRun(snapshot: RunSnapshot): Outcome | "waiting" {
  if (snapshot.status !== "completed") return "waiting";
  const conclusion = (snapshot.conclusion ?? "").toLowerCase();
  if (conclusion === "success") return "passed";
  if (conclusion === "skipped" || conclusion === "neutral") return "no_success";
  return "failed";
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

/** Production adapter calling `gh run view` (Node- and Bun-compatible). */
export const ghRunCli: RunPort = {
  read(target: RunTarget, signal: AbortSignal): Promise<RunSnapshot> {
    return new Promise((resolve, reject) => {
      if (signal.aborted) {
        reject(Error("aborted"));
        return;
      }
      const child = spawn(
        "gh",
        [
          "run",
          "view",
          target.runId,
          "--repo",
          `github.com/${target.repo}`,
          "--json",
          "status,conclusion,headSha,workflowName",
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
              Error(
                stderr.trim() || `gh run view exited with status ${exitCode}`,
              ),
            );
            return;
          }
          try {
            const parsed = JSON.parse(stdout) as {
              status?: unknown;
              conclusion?: unknown;
              headSha?: unknown;
              workflowName?: unknown;
            };
            if (typeof parsed.status !== "string" || !parsed.status) {
              reject(Error("gh run view returned missing status"));
              return;
            }
            resolve({
              status: parsed.status,
              conclusion:
                typeof parsed.conclusion === "string"
                  ? parsed.conclusion
                  : null,
              ...(typeof parsed.headSha === "string"
                ? { headSha: parsed.headSha }
                : {}),
              ...(typeof parsed.workflowName === "string"
                ? { workflowName: parsed.workflowName }
                : {}),
            });
          } catch (err) {
            reject(err);
          }
        });
      });
    });
  },
};

/**
 * Waits locally for a GitHub Actions workflow run to complete with bounded
 * timeout and structured Parley-vous snapshots.
 */
export async function waitRun(
  run: Sink,
  target: RunTarget,
  port: RunPort,
  sleep: (ms: number, signal: AbortSignal) => Promise<void> = abortableSleep,
): Promise<Outcome> {
  const controller = new AbortController();
  let interrupted = false;
  const interrupt = () => {
    interrupted = true;
    controller.abort("interrupted");
  };
  const deadline = setTimeout(
    () => controller.abort("timeout"),
    target.timeout * 1000,
  );
  process.on("SIGINT", interrupt);
  process.on("SIGTERM", interrupt);

  let last: RunSnapshot | undefined;
  let result: Outcome;
  let first = true;
  const publish = (
    outcome: Outcome | "waiting",
    trigger: "attach" | "event" | "stop",
  ) => {
    const head = last?.headSha ?? target.runId;
    run.result(
      {
        event: "result",
        outcome,
        trigger,
        head,
        pr: target.url,
        count: last ? 1 : 0,
        pending: outcome === "waiting" ? 1 : 0,
        ...(last?.headSha ? { actual: last.headSha } : {}),
        ...(outcome === "waiting"
          ? {
              waiting_for: [
                {
                  name: last?.workflowName ?? `run ${target.runId}`,
                  state: (last?.status ?? "pending").toUpperCase(),
                },
              ],
            }
          : {}),
      },
      ref,
    );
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
          result = "timeout";
          break;
        }
        result = "unavailable";
        break;
      }
      if (interrupted) {
        result = "interrupted";
        break;
      }
      const decided = decideRun(last);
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
        result = "timeout";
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
      problem: "GitHub workflow run observation failed",
      remedy: "Check gh auth status and the workflow run URL, then retry.",
    });
  }
  publish(result, "stop");
  run.end(exits[result]);
  return result;
}
