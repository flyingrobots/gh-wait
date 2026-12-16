#!/usr/bin/env bun
import { defineTool, main } from "parley-vous/write";
import schema from "../schemas/wait.json";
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
  human: (line) =>
    line.event === "result"
      ? `${line.pr}  ${String(line.head).slice(0, 8)}  ${line.outcome}  (observed ${line.count}, pending ${line.pending})`
      : null,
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
