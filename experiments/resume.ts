// Local fault injection only. The worker is a real gh-wait with a fixture gh.
import {
  mkdirSync,
  symlinkSync,
  writeFileSync,
  accessSync,
  constants,
} from "node:fs";
import { join, resolve } from "node:path";
import { createInterface } from "node:readline";
import { Readable } from "node:stream";
import { z } from "zod";

const root = resolve(z.string().min(1).parse(process.argv[2]));
const fixture = resolve(import.meta.dir, "../tests/fixtures/gh");
accessSync(fixture, constants.X_OK);
function launch(kind: "checks" | "review") {
  const cwd = join(root, kind);
  mkdirSync(cwd);
  // Restrict the child's PATH to the fixture and Bun itself.
  symlinkSync(process.execPath, join(cwd, "bun"));
  symlinkSync(fixture, join(cwd, "gh"));
  return Bun.spawn(
    [
      process.execPath,
      resolve(import.meta.dir, "../packages/gh-wait/src/main.ts"),
      kind,
      "https://github.com/example/recovery/pull/1",
      "--head",
      "a".repeat(40),
      "--timeout",
      "12",
      ...(kind === "review" ? ["--by", "reviewer"] : []),
    ],
    {
      cwd,
      env: {
        PATH: cwd,
        HOME: cwd,
        PARLEY_VOUS_HISTORY: join(cwd, "history"),
        SCENARIO: kind === "review" ? "missed" : "change",
      },
      stdout: "pipe",
      stderr: "pipe",
      timeout: 17000,
    },
  );
}
const review = launch("review");
const events = createInterface({ input: Readable.from(review.stdout) });
let injected = false;
for await (const line of events) {
  const event = z
    .object({ outcome: z.string().optional() })
    .parse(JSON.parse(line));
  if (event.outcome !== "waiting" || injected) continue;
  injected = true;
  process.kill(review.pid, "SIGSTOP");
  try {
    const start = Date.now();
    const concurrent = launch("checks");
    if ((await concurrent.exited) !== 0) throw Error("CI fixture failed");
    const completed = Date.now();
    // The fault is a six-second scheduling gap, not a wait for a guessed result.
    await Bun.sleep(Math.max(0, 6000 - (Date.now() - start)));
    writeFileSync(
      join(root, "injection.json"),
      JSON.stringify({ start, completed, resumed: Date.now() }),
      { flag: "wx" },
    );
  } finally {
    process.kill(review.pid, "SIGCONT");
  }
}
if (!injected || (await review.exited) !== 0)
  throw Error("Review fixture failed");
const replay = Bun.spawn(
  [process.execPath, join(import.meta.dir, "replay.ts"), root],
  { stderr: "inherit" },
);
process.exitCode = await replay.exited;
