import { describe, expect, test } from "bun:test";
import {
  cpSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import {
  SNAPSHOT_SCHEMA_REF,
  snapshotSchema,
} from "@flyingrobots/gh-wait-schema";
import { checkLockstep, PACKAGES, setLockstep } from "../scripts/versions.ts";

const ROOT = resolve(import.meta.dir, "..");

function copyPackageManifests(): string {
  const dir = mkdtempSync(join(tmpdir(), "gh-wait-versions-test-"));
  for (const rel of [
    "package.json",
    ...PACKAGES.map((p) => `${p}/package.json`),
  ]) {
    const dest = join(dir, rel);
    mkdirSync(dirname(dest), { recursive: true });
    cpSync(join(ROOT, rel), dest);
  }
  return dir;
}

describe("monorepo lock-step versioning and shared schema package", () => {
  test("all workspace packages and internal dependencies are locked to the root version", () => {
    expect(checkLockstep(ROOT)).toEqual([]);
  });

  test("setLockstep updates all packages and internal dependencies together, and checkLockstep catches drift", () => {
    const dir = copyPackageManifests();
    try {
      setLockstep(dir, "0.2.0");
      expect(checkLockstep(dir)).toEqual([]);

      const viewPkgPath = join(dir, "packages/gh-wait-view/package.json");
      const viewPkg = JSON.parse(readFileSync(viewPkgPath, "utf8")) as {
        version: string;
        dependencies: Record<string, string>;
      };
      viewPkg.version = "0.2.1";
      viewPkg.dependencies["@flyingrobots/gh-wait-schema"] = "0.1.0";
      writeFileSync(
        viewPkgPath,
        JSON.stringify(viewPkg, null, 2) + "\n",
        "utf8",
      );

      const problems = checkLockstep(dir);
      expect(problems.length).toBe(2);
      expect(
        problems.every((p) => p.path === "packages/gh-wait-view/package.json"),
      ).toBe(true);
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });

  test("@flyingrobots/gh-wait-schema exports snapshot schema with zero runtime dependencies", () => {
    const pkg = JSON.parse(
      readFileSync(join(ROOT, "packages/gh-wait-schema/package.json"), "utf8"),
    ) as { dependencies?: Record<string, string> };
    expect(pkg.dependencies).toBeUndefined();
    expect(SNAPSHOT_SCHEMA_REF).toEqual({
      id: "gh-wait.snapshot",
      version: "1.1.0",
    });
    expect(snapshotSchema.$id).toBe(
      "https://flyingrobots.dev/parley-vous/schemas/gh-wait.snapshot/1.1.0",
    );
  });
});
