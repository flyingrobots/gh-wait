import { describe, expect, test } from "bun:test";
import { spawnSync } from "node:child_process";
import { cpSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";

const ROOT = resolve(import.meta.dir, "..");

type PackEntry = { path: string };
type PackResult = { files: PackEntry[] };

function packDryRunFiles(absPkgDir: string): string[] {
  const res = spawnSync(
    "npm",
    ["pack", "--ignore-scripts", "--json", "--dry-run"],
    {
      cwd: absPkgDir,
      encoding: "utf8",
    },
  );
  if (res.status !== 0) {
    throw new Error(`npm pack failed in ${absPkgDir}: ${res.stderr}`);
  }
  const parsed = JSON.parse(res.stdout) as PackResult[];
  return parsed[0]!.files.map((f) => f.path).sort();
}

const EXPECTED_GH_WAIT_FILES = [
  "LICENSE",
  "README.md",
  "dist/index.d.ts",
  "dist/index.js",
  "dist/launcher.d.ts",
  "dist/launcher.js",
  "dist/main.js",
  "package.json",
];

const EXPECTED_GH_WAIT_VIEW_FILES = [
  "LICENSE",
  "README.md",
  "dist/index.d.ts",
  "dist/index.js",
  "dist/launcher.d.ts",
  "dist/launcher.js",
  "dist/main.js",
  "package.json",
];

const EXPECTED_GH_WAIT_SCHEMA_FILES = [
  "LICENSE",
  "README.md",
  "dist/generated/cli/cli.parser.d.ts",
  "dist/generated/cli/cli.parser.js",
  "dist/generated/cli/cli.schemas.d.ts",
  "dist/generated/cli/cli.schemas.js",
  "dist/generated/cli/cli.types.d.ts",
  "dist/generated/cli/cli.types.js",
  "dist/generated/messages.d.ts",
  "dist/generated/messages.js",
  "dist/index.d.ts",
  "dist/index.js",
  "package.json",
  "schemas/gh-wait.snapshot.schema.json",
  "schemas/manifest.json",
];

describe("justified npm tarball file inventories (#20)", () => {
  test("@flyingrobots/gh-wait contains only its exact allowlisted files", () => {
    expect(packDryRunFiles(join(ROOT, "packages/gh-wait"))).toEqual(
      EXPECTED_GH_WAIT_FILES,
    );
  });

  test("@flyingrobots/gh-wait-view contains only its exact allowlisted files", () => {
    expect(packDryRunFiles(join(ROOT, "packages/gh-wait-view"))).toEqual(
      EXPECTED_GH_WAIT_VIEW_FILES,
    );
  });

  test("@flyingrobots/gh-wait-schema contains only its exact allowlisted files", () => {
    expect(packDryRunFiles(join(ROOT, "packages/gh-wait-schema"))).toEqual(
      EXPECTED_GH_WAIT_SCHEMA_FILES,
    );
  });

  test("an unused file injected under src/ is excluded from the tarball, and one under dist/ fails inventory check", () => {
    const tempPkg = mkdtempSync(join(tmpdir(), "gh-wait-pack-probe-"));
    try {
      cpSync(join(ROOT, "packages/gh-wait"), tempPkg, { recursive: true });
      writeFileSync(
        join(tempPkg, "src/__unused_probe.ts"),
        "export const unused = 1;\n",
        "utf8",
      );
      expect(packDryRunFiles(tempPkg)).toEqual(EXPECTED_GH_WAIT_FILES);

      writeFileSync(
        join(tempPkg, "dist/__unused_probe.js"),
        "export const unused = 1;\n",
        "utf8",
      );
      const filesWithDist = packDryRunFiles(tempPkg);
      expect(filesWithDist).not.toEqual(EXPECTED_GH_WAIT_FILES);
      expect(filesWithDist).toContain("dist/__unused_probe.js");
    } finally {
      rmSync(tempPkg, { recursive: true, force: true });
    }
  });
});
