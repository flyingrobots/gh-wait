import { describe, expect, test } from "bun:test";
import { existsSync, readFileSync } from "node:fs";
import { resolve } from "node:path";

const ROOT = resolve(import.meta.dir, "..");
const DOCS = [
  "README.md",
  "docs/topics/waiter/README.md",
  "docs/topics/viewer/README.md",
];

// Matches documented `bun <path>.ts` or `bun "$root/<path>.ts"` invocations.
const BUN_TS_RE = /\bbun\s+(?:"\$root\/)?([A-Za-z0-9_./-]+\.ts)"?/g;

describe("documented bun entrypoints", () => {
  for (const rel of DOCS) {
    test(`${rel} references only existing .ts entrypoints`, () => {
      const content = readFileSync(resolve(ROOT, rel), "utf8");
      const matches = [...content.matchAll(BUN_TS_RE)].map((m) => m[1]!);
      expect(matches.length).toBeGreaterThan(0);
      const missing = matches.filter((p) => !existsSync(resolve(ROOT, p)));
      expect(missing).toEqual([]);
    });
  }
});
