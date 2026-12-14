#!/usr/bin/env bun
import { createNodeContext } from "@flyingrobots/bijou-node";
import { run } from "@flyingrobots/bijou-tui";
import { parseArgs } from "node:util";
import { homedir } from "node:os";
import { join } from "node:path";
import { app } from "./app.ts";
import { Files } from "./source.ts";
const { values } = parseArgs({
  options: {
    history: { type: "string" },
    dag: { type: "string" },
    focus: { type: "string" },
    help: { type: "boolean" },
  },
});
if (values.help)
  console.log(
    "gh-wait-view [--history DIR] [--dag FILE] [--focus OWNER/REPO#N]",
  );
else {
  const path =
    values.history ??
    process.env.PARLEY_VOUS_HISTORY ??
    join(
      process.env.XDG_STATE_HOME ?? join(homedir(), ".local/state"),
      "parley-vous/history",
    );
  const ctx = createNodeContext();
  await run(app(new Files(path, values.dag), ctx, values.focus ?? ""), { ctx });
}
