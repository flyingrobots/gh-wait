#!/usr/bin/env bun
import { defineTool, main } from "parley-vous/write";
import schema from "../schemas/generated/gh-wait.snapshot.schema.json";
import { formatDuration, formatLocalEta } from "./eta.ts";
import { parse, type Target } from "./wait.ts";
import { ref, wait } from "./waiter.ts";
import { ghCli } from "./gh_cli.ts";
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
  version: "0.1.0",
  commands: {
    checks: command(
      "Wait for all reported checks, and for each --expect NAME to report. checks URL --head SHA [--expect NAME]... [--timeout SECONDS]",
    ),
    review: command(
      "Wait for a submitted review on this commit. review URL --head SHA --by LOGIN [--timeout SECONDS]",
    ),
  },
  retention: { count: 100 },
  human: (line) => {
    if (line.event !== "result") return null;
    const base = `${line.pr}  ${String(line.head).slice(0, 8)}  ${line.outcome}  (observed ${line.count}, pending ${line.pending})`;
    const eta = line.eta as
      | {
          remaining_seconds?: number;
          estimated_arrival_at?: string;
          sample_count?: number;
          summary?: string;
        }
      | undefined;
    const waiting = line.waiting_for as { name: string }[] | undefined;
    if (line.outcome === "waiting" && waiting?.length) {
      const names = waiting.map((w) => w.name).join(", ");
      const arrival = eta?.estimated_arrival_at
        ? `, ETA ${formatLocalEta(eta.estimated_arrival_at)}`
        : "";
      const summary = eta?.summary ? `; ${eta.summary}` : "";
      const etaText =
        typeof eta?.remaining_seconds === "number"
          ? `, ~${formatDuration(eta.remaining_seconds)} left${arrival}, n=${eta.sample_count}${summary}`
          : "";
      return `${base} [${names}${etaText}]`;
    }
    return base;
  },
});
let target: Target | undefined;
process.exitCode = await main(
  tool,
  ["gh-wait", ...process.argv.slice(2)],
  async (run) => {
    if (!target) throw Error("Missing wait target");
    await wait(run, target, ghCli);
  },
  {
    resolved: (args, command) => {
      target = parse(command, args);
      return { command, ...target };
    },
  },
);
