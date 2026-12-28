import { describe, expect, test } from "bun:test";
import { existsSync, readFileSync } from "node:fs";
import { resolve } from "node:path";

const ROOT = resolve(import.meta.dir, "..");
const DOCS = [
  "README.md",
  "docs/topics/waiter/README.md",
  "docs/topics/viewer/README.md",
];

// Matches any `bun <path>.ts` or `bun "$root/<path>.ts"` invocation in docs.
const BUN_TS_RE = /\bbun\s+(?:"\$root\/)?([A-Za-z0-9_./-]+\.ts)"?/g;

describe("documented CLI entrypoints", () => {
  for (const rel of DOCS) {
    test(`${rel} references no retired TypeScript CLI entrypoints and uses native commands`, () => {
      const content = readFileSync(resolve(ROOT, rel), "utf8");
      const bunTsMatches = [...content.matchAll(BUN_TS_RE)].map((m) => m[1]!);
      const missing = bunTsMatches.filter((p) => !existsSync(resolve(ROOT, p)));
      expect(missing).toEqual([]);
      expect(content).not.toContain("packages/gh-wait/src/main.ts");
      expect(content).not.toContain("packages/gh-wait-view/src/main.ts");
      expect(content).toMatch(/\bgh-wait(?:-view)?\b/);
    });
  }
});
