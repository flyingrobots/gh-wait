import { it, expect } from "bun:test";
import {
  appendFileSync,
  readFileSync,
  mkdtempSync,
  rmSync,
  readdirSync,
} from "node:fs";
import { join, resolve } from "node:path";
import { tmpdir } from "node:os";

it("recovers a missed review from history after suspension while CI advances", async () => {
  const root = mkdtempSync(join(tmpdir(), "gh-recovery-"));
  try {
    const run = Bun.spawn(
      [process.execPath, resolve("experiments/resume.ts"), root],
      { stderr: "pipe", stdout: "pipe", timeout: 20000 },
    );
    expect(await run.exited).toBe(0);
    const report = readFileSync(join(root, "Recovery.md"), "utf8");
    expect(report.match(/flowchart LR/g)).toHaveLength(3);
    expect(report).toContain("CHANGES_REQUESTED");
    expect(report).toContain("Await judgment");
    for (const name of ["review", "checks"]) {
      const dir = join(root, name, "history");
      const rows = readdirSync(dir).flatMap((f) =>
        readFileSync(join(dir, f), "utf8").trim().split("\n"),
      );
      expect(
        rows.filter((r) => r.includes('"event":"receipt.head"')),
      ).toHaveLength(1);
    }
    const rerun = Bun.spawnSync(
      [process.execPath, resolve("experiments/replay.ts"), root],
      { timeout: 4000 },
    );
    expect(rerun.exitCode).toBe(0);
    expect(readFileSync(join(root, "Recovery.md"), "utf8")).toBe(report);
    const dir = join(root, "review", "history");
    const file = join(dir, readdirSync(dir)[0] ?? "");
    appendFileSync(file, readFileSync(file));
    const duplicate = Bun.spawnSync(
      [process.execPath, resolve("experiments/replay.ts"), root],
      { timeout: 4000 },
    );
    expect(duplicate.exitCode).not.toBe(0);
    expect(duplicate.stderr.toString()).toContain(
      "Incomplete or mixed history",
    );
  } finally {
    rmSync(root, { recursive: true });
  }
}, 25000);
