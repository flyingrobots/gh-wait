import { spawn } from "node:child_process";
import { exits, type Outcome } from "./wait.ts";
import { ref, type Sink } from "./waiter.ts";

/** Parsed arguments for `gh-wait tag`. */
export type TagTarget = {
  repo: string;
  owner: string;
  name: string;
  tag: string;
  url: string;
  timeout: number;
  intervalSeconds: number;
};

/** One observed snapshot of a GitHub tag reference. */
export type TagSnapshot = {
  sha: string;
};

/** Port checking whether a GitHub tag reference exists. */
export type TagPort = {
  read(target: TagTarget, signal: AbortSignal): Promise<TagSnapshot | null>;
};

const REPO_RE = /^([\w.-]+)\/([\w.-]+)$/;

/** Parses and validates CLI arguments for `gh-wait tag`. */
export function parseTag(args: string[]): TagTarget {
  const [repo, tag, ...rest] = args;
  const match = repo?.match(REPO_RE);
  const owner = match?.[1];
  const name = match?.[2];
  if (!repo || !owner || !name) {
    throw Error("Expected OWNER/REPO <tag>");
  }
  if (!tag || !tag.trim() || /\s/.test(tag) || tag.startsWith("--")) {
    throw Error("Tag must be a non-empty ref name without whitespace");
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
    repo,
    owner,
    name,
    tag,
    url: `https://github.com/${repo}/releases/tag/${tag}`,
    timeout: Number(timeoutStr),
    intervalSeconds: Number(intervalStr),
  };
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

/** Production adapter calling `gh api repos/<owner>/<repo>/git/ref/tags/<tag>` (Node- and Bun-compatible). */
export const ghTagCli: TagPort = {
  read(target: TagTarget, signal: AbortSignal): Promise<TagSnapshot | null> {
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
          `repos/${target.owner}/${target.name}/git/ref/tags/${encodeURIComponent(target.tag)}`,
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
            const combined = `${stderr}\n${stdout}`;
            if (
              /\bHTTP 404\b/.test(combined) ||
              /"status"\s*:\s*"404"/.test(stdout)
            ) {
              resolve(null);
              return;
            }
            reject(
              Error(stderr.trim() || `gh api exited with status ${exitCode}`),
            );
            return;
          }
          try {
            const parsed = JSON.parse(stdout) as {
              object?: { sha?: unknown };
            };
            const sha = parsed?.object?.sha;
            if (typeof sha !== "string" || !sha) {
              reject(Error("gh api returned missing object.sha for tag ref"));
              return;
            }
            resolve({ sha });
          } catch (err) {
            reject(err);
          }
        });
      });
    });
  },
};

/**
 * Waits locally for a GitHub tag reference to appear with bounded timeout and
 * structured Parley-vous snapshots.
 */
export async function waitTag(
  run: Sink,
  target: TagTarget,
  port: TagPort,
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

  let last: TagSnapshot | null | undefined;
  let result: Outcome;
  let first = true;
  const publish = (
    outcome: Outcome | "waiting",
    trigger: "attach" | "event" | "stop",
  ) => {
    const head = last?.sha ?? target.tag;
    run.result(
      {
        event: "result",
        outcome,
        trigger,
        head,
        pr: target.url,
        count: last ? 1 : 0,
        pending: outcome === "waiting" ? 1 : 0,
        ...(last?.sha ? { actual: last.sha } : {}),
        ...(outcome === "waiting"
          ? {
              waiting_for: [
                {
                  name: `tag ${target.tag}`,
                  state: "PENDING",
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
      if (last !== null) {
        result = "passed";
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
      problem: "GitHub tag ref observation failed",
      remedy: "Check gh auth status and repository/tag name, then retry.",
    });
  }
  publish(result, "stop");
  run.end(exits[result]);
  return result;
}
