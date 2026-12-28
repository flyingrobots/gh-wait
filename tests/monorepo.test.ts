import { describe, expect, test } from "bun:test";
import {
  cpSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { builtinModules } from "node:module";
import { dirname, join, resolve } from "node:path";
import {
  SNAPSHOT_SCHEMA_REF,
  snapshotSchema,
} from "@flyingrobots/gh-wait-schema";
import {
  checkLockstep,
  JSR_MANIFESTS,
  PACKAGES,
  setLockstep,
} from "../scripts/versions.ts";

const ROOT = resolve(import.meta.dir, "..");

function copyPackageManifests(): string {
  const dir = mkdtempSync(join(tmpdir(), "gh-wait-versions-test-"));
  for (const rel of [
    "package.json",
    "Cargo.toml",
    "Cargo.lock",
    ...JSR_MANIFESTS,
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
      setLockstep(dir, "0.9.0");
      expect(checkLockstep(dir)).toEqual([]);

      const viewPkgPath = join(dir, "packages/gh-wait-view/package.json");
      const viewPkg = JSON.parse(readFileSync(viewPkgPath, "utf8")) as {
        version: string;
        dependencies: Record<string, string>;
      };
      viewPkg.version = "0.9.1";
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

  test("checkLockstep catches version drift in Cargo.toml and packages/gh-wait-schema/jsr.json", () => {
    const dir = copyPackageManifests();
    try {
      setLockstep(dir, "0.9.0");
      expect(checkLockstep(dir)).toEqual([]);

      const jsrPath = join(dir, "packages/gh-wait-schema/jsr.json");
      const jsr = JSON.parse(readFileSync(jsrPath, "utf8")) as {
        version: string;
      };
      jsr.version = "0.9.1";
      writeFileSync(jsrPath, JSON.stringify(jsr, null, 2) + "\n", "utf8");

      const cargoPath = join(dir, "Cargo.toml");
      const cargo = readFileSync(cargoPath, "utf8").replace(
        'version = "0.9.0"',
        'version = "0.9.2"',
      );
      writeFileSync(cargoPath, cargo, "utf8");

      const problems = checkLockstep(dir);
      expect(problems.map((p) => p.path).sort()).toEqual([
        "Cargo.toml",
        "packages/gh-wait-schema/jsr.json",
      ]);

      // Also catch drift in [workspace.dependencies] internal crate versions.
      setLockstep(dir, "0.9.0");
      expect(checkLockstep(dir)).toEqual([]);
      const driftedDep = readFileSync(cargoPath, "utf8").replace(
        'gh-wait-schema = { version = "0.9.0"',
        'gh-wait-schema = { version = "0.1.0"',
      );
      writeFileSync(cargoPath, driftedDep, "utf8");
      const depProblems = checkLockstep(dir);
      expect(depProblems.length).toBe(1);
      expect(depProblems[0]?.path).toBe("Cargo.toml");
      expect(depProblems[0]?.problem).toContain("gh-wait-schema");
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });

  test("setLockstep refreshes Cargo.lock workspace package versions and checkLockstep catches Cargo.lock drift", () => {
    const dir = copyPackageManifests();
    try {
      const updated = setLockstep(dir, "0.9.0");
      expect(updated).toContain("Cargo.lock");
      expect(checkLockstep(dir)).toEqual([]);

      const lockPath = join(dir, "Cargo.lock");
      const lock = readFileSync(lockPath, "utf8");
      expect(lock).toContain('name = "gh-wait-domain"\nversion = "0.9.0"');

      // Mutate one workspace entry in Cargo.lock and confirm checkLockstep flags it.
      writeFileSync(
        lockPath,
        lock.replace(
          'name = "gh-wait-domain"\nversion = "0.9.0"',
          'name = "gh-wait-domain"\nversion = "0.1.0"',
        ),
        "utf8",
      );
      const problems = checkLockstep(dir);
      expect(problems.some((p) => p.path === "Cargo.lock")).toBe(true);
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });

  test("setLockstep updates single-quoted TOML version assignments in Cargo.toml", () => {
    const dir = copyPackageManifests();
    try {
      setLockstep(dir, "0.1.0");
      const cargoPath = join(dir, "Cargo.toml");
      const singleQuoted = readFileSync(cargoPath, "utf8").replace(
        'version = "0.1.0"',
        "version = '0.1.0'",
      );
      writeFileSync(cargoPath, singleQuoted, "utf8");
      expect(checkLockstep(dir)).toEqual([]);

      setLockstep(dir, "0.9.0");
      expect(checkLockstep(dir)).toEqual([]);
      expect(readFileSync(cargoPath, "utf8")).toContain('version = "0.9.0"');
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

  test("workspace root stays private and all three publishable packages declare Node >=22", () => {
    const rootPkg = JSON.parse(
      readFileSync(join(ROOT, "package.json"), "utf8"),
    ) as { private?: boolean };
    expect(rootPkg.private).toBe(true);

    for (const pkgDir of PACKAGES) {
      const pkg = JSON.parse(
        readFileSync(join(ROOT, pkgDir, "package.json"), "utf8"),
      ) as {
        name: string;
        private?: boolean;
        engines?: { node?: string };
        publishConfig?: { access?: string };
      };
      expect(pkg.name.startsWith("@flyingrobots/")).toBe(true);
      expect(pkg.private).not.toBe(true);
      expect(pkg.engines?.node).toBe(">=22");
      expect(pkg.publishConfig?.access).toBe("public");
    }
  });

  test("built CLI dist/ external imports match package.json dependencies 1-to-1", () => {
    const importRe =
      /(?:^|\n)\s*(?:import|export)\s+[\s\S]*?\s+from\s+["']([^"']+)["']\s*;/g;
    for (const pkgDir of ["packages/gh-wait", "packages/gh-wait-view"]) {
      const pkg = JSON.parse(
        readFileSync(join(ROOT, pkgDir, "package.json"), "utf8"),
      ) as { dependencies?: Record<string, string> };
      const declared = Object.keys(pkg.dependencies ?? {}).sort();
      for (const spec of Object.values(pkg.dependencies ?? {})) {
        expect(spec.startsWith("github:")).toBe(false);
      }

      const builtins = new Set(builtinModules);
      const distDir = join(ROOT, pkgDir, "dist");
      const jsFiles = readdirSync(distDir).filter((file) =>
        file.endsWith(".js"),
      );
      expect(jsFiles.length).toBeGreaterThan(0);

      const imported = new Set<string>();
      for (const file of jsFiles) {
        const dist = readFileSync(join(distDir, file), "utf8");
        for (const m of dist.matchAll(importRe)) {
          const target = m[1]!;
          if (
            target.startsWith("node:") ||
            target.startsWith(".") ||
            builtins.has(target)
          ) {
            continue;
          }
          const pkgName = target.startsWith("@")
            ? target.split("/").slice(0, 2).join("/")
            : target.split("/")[0]!;
          imported.add(pkgName);
        }
      }
      expect([...imported].sort()).toEqual(declared);
    }
  });
});
