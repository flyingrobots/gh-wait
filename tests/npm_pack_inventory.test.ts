import { describe, expect, test } from "bun:test";
import { spawnSync } from "node:child_process";
import { rmSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";

const ROOT = resolve(import.meta.dir, "..");

type PackEntry = { path: string };
type PackResult = { files: PackEntry[] };

function packDryRunFiles(pkgDir: string): string[] {
  const res = spawnSync(
    "npm",
    ["pack", "--ignore-scripts", "--json", "--dry-run"],
    {
      cwd: join(ROOT, pkgDir),
      encoding: "utf8",
    },
  );
  if (res.status !== 0) {
    throw new Error(`npm pack failed in ${pkgDir}: ${res.stderr}`);
  }
  const parsed = JSON.parse(res.stdout) as PackResult[];
  return parsed[0]!.files.map((f) => f.path).sort();
}

const EXPECTED_GH_WAIT_FILES = [
  "LICENSE",
  "README.md",
  "dist/main.js",
  "package.json",
];

const EXPECTED_GH_WAIT_VIEW_FILES = [
  "LICENSE",
  "README.md",
  "dist/main.js",
  "package.json",
];

describe("justified npm tarball file inventories (#20)", () => {
  test("@flyingrobots/gh-wait contains only its exact allowlisted files", () => {
    expect(packDryRunFiles("packages/gh-wait")).toEqual(EXPECTED_GH_WAIT_FILES);
  });

  test("@flyingrobots/gh-wait-view contains only its exact allowlisted files", () => {
    expect(packDryRunFiles("packages/gh-wait-view")).toEqual(
      EXPECTED_GH_WAIT_VIEW_FILES,
    );
  });

  test("@flyingrobots/gh-wait-schema contains only LICENSE, README, package.json, dist/**, and schemas/**", () => {
    const files = packDryRunFiles("packages/gh-wait-schema");
    expect(files).toContain("LICENSE");
    expect(files).toContain("README.md");
    expect(files).toContain("package.json");
    expect(files).toContain("schemas/gh-wait.snapshot.schema.json");
    expect(files).toContain("schemas/manifest.json");
    expect(files).toContain("dist/index.js");
    expect(files).toContain("dist/index.d.ts");

    for (const f of files) {
      const allowed =
        f === "LICENSE" ||
        f === "README.md" ||
        f === "package.json" ||
        f.startsWith("dist/") ||
        f === "schemas/gh-wait.snapshot.schema.json" ||
        f === "schemas/manifest.json";
      expect(allowed).toBe(true);
    }
  });

  test("an unused file injected under src/ is excluded from the tarball, and one under dist/ fails inventory check", () => {
    const unusedSrc = join(ROOT, "packages/gh-wait/src/__unused_probe.ts");
    const unusedDist = join(ROOT, "packages/gh-wait/dist/__unused_probe.js");
    try {
      writeFileSync(unusedSrc, "export const unused = 1;\n", "utf8");
      const filesWithSrc = packDryRunFiles("packages/gh-wait");
      expect(filesWithSrc).toEqual(EXPECTED_GH_WAIT_FILES);

      writeFileSync(unusedDist, "export const unused = 1;\n", "utf8");
      const filesWithDist = packDryRunFiles("packages/gh-wait");
      expect(filesWithDist).not.toEqual(EXPECTED_GH_WAIT_FILES);
      expect(filesWithDist).toContain("dist/__unused_probe.js");
    } finally {
      rmSync(unusedSrc, { force: true });
      rmSync(unusedDist, { force: true });
    }
  });
});
