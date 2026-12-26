#!/usr/bin/env bun
import { createNodeContext } from "@flyingrobots/bijou-node";
import { run } from "@flyingrobots/bijou-tui";
import { parseCli } from "@flyingrobots/gh-wait-schema";
import { homedir } from "node:os";
import { join } from "node:path";
import { app } from "./app.ts";
import { Files } from "./source.ts";

const parsed = parseCli(["view", ...process.argv.slice(2)]);
if (!parsed.ok) {
  console.error(parsed.error.message);
  process.exitCode = 2;
} else if (parsed.value.kind === "help") {
  console.log(
    "gh-wait-view [--history DIR] [--dag FILE] [--focus OWNER/REPO#N]",
  );
} else if (
  parsed.value.kind === "command" &&
  parsed.value.invocation.command === "view"
) {
  const { history, dag, focus } = parsed.value.invocation.args;
  const path =
    history ??
    process.env.PARLEY_VOUS_HISTORY ??
    join(
      process.env.XDG_STATE_HOME ?? join(homedir(), ".local/state"),
      "parley-vous/history",
    );
  const ctx = createNodeContext();
  await run(app(new Files(path, dag), ctx, focus ?? ""), { ctx });
}
