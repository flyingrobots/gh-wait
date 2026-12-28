import { it, expect } from "bun:test";
import {
  appendFileSync,
  readFileSync,
  mkdtempSync,
  rmSync,
  readdirSync,
  writeFileSync,
} from "node:fs";
import { join, resolve } from "node:path";
import { tmpdir } from "node:os";

it("recovers a missed review from history after suspension while CI advances", async () => {
  const root = mkdtempSync(join(tmpdir(), "gh-recovery-"));
  try {
    const run = Bun.spawn(
      [process.execPath, resolve("experiments/resume.ts"), root],
      { stderr: "pipe", stdout: "pipe", timeout: 120_000 },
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

    // Malformed optional snapshot fields (e.g. eta or waiting_for) must fail full schema validation.
    const dir = join(root, "review", "history");
    const file = join(dir, readdirSync(dir)[0] ?? "");
    const original = readFileSync(file, "utf8");
    const badEtaLines = original
      .trim()
      .split("\n")
      .map((line) => {
        const parsed = JSON.parse(line) as Record<string, unknown>;
        if (parsed["event"] === "result") {
          return JSON.stringify({ ...parsed, eta: "invalid" });
        }
        return line;
      })
      .join("\n");
    writeFileSync(file, badEtaLines + "\n", "utf8");
    const badEta = Bun.spawnSync(
      [process.execPath, resolve("experiments/replay.ts"), root],
      { timeout: 4000 },
    );
    expect(badEta.exitCode).not.toBe(0);
    expect(badEta.stderr.toString()).toContain("Schema violation at $.eta");

    const badWaitingForLines = original
      .trim()
      .split("\n")
      .map((line) => {
        const parsed = JSON.parse(line) as Record<string, unknown>;
        if (parsed["event"] === "result") {
          return JSON.stringify({
            ...parsed,
            waiting_for: [{ name: "CI", state: "PENDING", elapsed_seconds: -1 }],
          });
        }
        return line;
      })
      .join("\n");
    writeFileSync(file, badWaitingForLines + "\n", "utf8");
    const badWaitingFor = Bun.spawnSync(
      [process.execPath, resolve("experiments/replay.ts"), root],
      { timeout: 4000 },
    );
    expect(badWaitingFor.exitCode).not.toBe(0);
    expect(badWaitingFor.stderr.toString()).toContain(
      "Schema violation at $.waiting_for[0].elapsed_seconds",
    );

    // Malformed Parley-vous envelope records (receipt.head and end) must fail full schema validation.
    const badHeadLines = original
      .trim()
      .split("\n")
      .map((line) => {
        const parsed = JSON.parse(line) as Record<string, unknown>;
        if (parsed["event"] === "receipt.head") {
          const { argv: _omit, ...rest } = parsed;
          return JSON.stringify(rest);
        }
        return line;
      })
      .join("\n");
    writeFileSync(file, badHeadLines + "\n", "utf8");
    const badHead = Bun.spawnSync(
      [process.execPath, resolve("experiments/replay.ts"), root],
      { timeout: 4000 },
    );
    expect(badHead.exitCode).not.toBe(0);
    expect(badHead.stderr.toString()).toContain(
      "Schema violation at $: missing required property argv",
    );

    const badEndLines = original
      .trim()
      .split("\n")
      .map((line) => {
        const parsed = JSON.parse(line) as Record<string, unknown>;
        if (parsed["event"] === "end") {
          const { receipt: _r, redacted: _red, ...rest } = parsed;
          return JSON.stringify(rest);
        }
        return line;
      })
      .join("\n");
    writeFileSync(file, badEndLines + "\n", "utf8");
    const badEnd = Bun.spawnSync(
      [process.execPath, resolve("experiments/replay.ts"), root],
      { timeout: 4000 },
    );
    expect(badEnd.exitCode).not.toBe(0);
    expect(badEnd.stderr.toString()).toContain(
      "Schema violation at $: missing required property receipt",
    );

    writeFileSync(file, original, "utf8");
    appendFileSync(file, original);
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
}, 125_000);
