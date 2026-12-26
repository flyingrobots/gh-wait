#!/usr/bin/env bun
import { defineTool, main } from "parley-vous/write";
import {
  snapshotSchema as schema,
  type EtaEstimate,
  type PendingItem,
} from "@flyingrobots/gh-wait-schema";
import pkg from "../package.json";
import { formatDuration, formatLocalEta } from "./eta.ts";
import { parse, type Target } from "./wait.ts";
import { ref, wait } from "./waiter.ts";
import { ghCli } from "./gh_cli.ts";
import { ghRunCli, parseRun, waitRun, type RunTarget } from "./run_waiter.ts";
import {
  ghCommitCli,
  parseCommit,
  waitCommit,
  type CommitTarget,
} from "./commit_waiter.ts";
import { ghTagCli, parseTag, waitTag, type TagTarget } from "./tag_waiter.ts";
const command = (intent: string) => ({
  intent,
  effects: {
    reads: ["GitHub pull request"],
    writes: ["GitHub event subscription"],
    network: true,
    idempotent: false,
  },
  secrets: ["GH_TOKEN", "GITHUB_TOKEN"],
  emits: [{ ...ref, schema }],
});
const tool = defineTool({
  name: "gh-wait",
  version: pkg.version,
  commands: {
    checks: command(
      "Wait for all reported checks, and for each --expect NAME to report. checks URL --head SHA [--expect NAME]... [--timeout SECONDS]",
    ),
    review: command(
      "Wait for a submitted review on this commit. review URL --head SHA --by LOGIN [--timeout SECONDS]",
    ),
    run: {
      intent:
        "Wait for a GitHub Actions workflow run to complete. run URL [--timeout SECONDS] [--interval SECONDS]",
      effects: {
        reads: ["GitHub Actions workflow run"],
        writes: [],
        network: true,
        idempotent: true,
      },
      secrets: ["GH_TOKEN", "GITHUB_TOKEN"],
      emits: [{ ...ref, schema }],
    },
    commit: {
      intent:
        "Wait for all check-runs on a commit to complete. commit REPO --sha SHA [--timeout SECONDS] [--interval SECONDS]",
      effects: {
        reads: ["GitHub commit check-runs"],
        writes: [],
        network: true,
        idempotent: true,
      },
      secrets: ["GH_TOKEN", "GITHUB_TOKEN"],
      emits: [{ ...ref, schema }],
    },
    tag: {
      intent:
        "Wait for a GitHub tag reference to appear. tag OWNER/REPO TAG [--timeout SECONDS] [--interval SECONDS]",
      effects: {
        reads: ["GitHub tag reference"],
        writes: [],
        network: true,
        idempotent: true,
      },
      secrets: ["GH_TOKEN", "GITHUB_TOKEN"],
      emits: [{ ...ref, schema }],
    },
  },
  retention: { count: 100 },
  human: (line) => {
    if (line.event !== "result") return null;
    const base = `${line.pr}  ${String(line.head).slice(0, 8)}  ${line.outcome}  (observed ${line.count}, pending ${line.pending})`;
    const eta = line.eta as EtaEstimate | undefined;
    const waiting = line.waiting_for as PendingItem[] | undefined;
    if (line.outcome === "waiting" && waiting?.length) {
      const names = waiting.map((w) => w.name).join(", ");
      const arrival = eta?.estimated_arrival_at
        ? `, ETA ${formatLocalEta(eta.estimated_arrival_at)}`
        : "";
      const summary = eta?.summary ? `; ${eta.summary}` : "";
      const etaText =
        eta?.remaining_seconds !== undefined
          ? `, ~${formatDuration(Number(eta.remaining_seconds))} left${arrival}, n=${eta.sample_count}${summary}`
          : "";
      return `${base} [${names}${etaText}]`;
    }
    return base;
  },
});
let target: Target | undefined;
let runTarget: RunTarget | undefined;
let commitTarget: CommitTarget | undefined;
let tagTarget: TagTarget | undefined;
process.exitCode = await main(
  tool,
  ["gh-wait", ...process.argv.slice(2)],
  async (run) => {
    if (runTarget) {
      await waitRun(run, runTarget, ghRunCli);
      return;
    }
    if (commitTarget) {
      await waitCommit(run, commitTarget, ghCommitCli);
      return;
    }
    if (tagTarget) {
      await waitTag(run, tagTarget, ghTagCli);
      return;
    }
    if (!target) throw Error("Missing wait target");
    await wait(run, target, ghCli);
  },
  {
    resolved: (args, command) => {
      if (command === "run") {
        runTarget = parseRun(args);
        return { command, ...runTarget };
      }
      if (command === "commit") {
        commitTarget = parseCommit(args);
        return { command, ...commitTarget };
      }
      if (command === "tag") {
        tagTarget = parseTag(args);
        return { command, ...tagTarget };
      }
      target = parse(command, args);
      return { command, ...target };
    },
  },
);
