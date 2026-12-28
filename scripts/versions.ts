#!/usr/bin/env bun
// Enforces and updates lock-step versioning across the gh-wait monorepo
// (package.json, workspace packages, jsr.json, and Cargo.toml).
//
//   bun run versions:check
//   bun run versions:set 0.2.0

import { existsSync, readFileSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";

export const PACKAGES = [
  "packages/gh-wait-schema",
  "packages/gh-wait",
  "packages/gh-wait-view",
] as const;

export const JSR_MANIFESTS = ["packages/gh-wait-schema/jsr.json"] as const;

export const CARGO_MANIFEST = "Cargo.toml" as const;

export const INTERNAL_DEPS = ["@flyingrobots/gh-wait-schema"] as const;

const SEMVER = /^\d+\.\d+\.\d+(-[0-9A-Za-z.-]+)?$/;

export interface VersionProblem {
  path: string;
  problem: string;
}

interface PackageJson {
  name?: string;
  version?: string;
  dependencies?: Record<string, string>;
  devDependencies?: Record<string, string>;
  [key: string]: unknown;
}

function readJsonManifest(root: string, rel: string): PackageJson {
  return JSON.parse(readFileSync(join(root, rel), "utf8")) as PackageJson;
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return value !== null && typeof value === "object" && !Array.isArray(value);
}

function readCargoWorkspaceVersion(root: string): string | undefined {
  const cargoPath = join(root, CARGO_MANIFEST);
  if (!existsSync(cargoPath)) {
    return undefined;
  }
  const parsed: unknown = Bun.TOML.parse(readFileSync(cargoPath, "utf8"));
  if (!isRecord(parsed)) return undefined;
  const workspace = parsed.workspace;
  if (!isRecord(workspace)) return undefined;
  const pkg = workspace.package;
  if (!isRecord(pkg)) return undefined;
  return typeof pkg.version === "string" ? pkg.version : undefined;
}

function updateCargoWorkspaceVersion(root: string, version: string): void {
  const cargoPath = join(root, CARGO_MANIFEST);
  const content = readFileSync(cargoPath, "utf8");
  const lines = content.split("\n");
  let inWorkspacePackage = false;
  let replaced = false;

  const updated = lines.map((line) => {
    const trimmed = line.trim();
    if (trimmed.startsWith("[")) {
      inWorkspacePackage = trimmed === "[workspace.package]";
      return line;
    }
    if (inWorkspacePackage && !replaced && /^version\s*=/.test(trimmed)) {
      replaced = true;
      return line.replace(/version\s*=\s*"[^"]*"/, `version = "${version}"`);
    }
    return line;
  });

  if (!replaced) {
    throw new Error(
      `could not find [workspace.package] version in ${CARGO_MANIFEST}`,
    );
  }
  writeFileSync(cargoPath, updated.join("\n"), "utf8");
}

export function checkLockstep(root: string): VersionProblem[] {
  const problems: VersionProblem[] = [];
  const rootPkg = readJsonManifest(root, "package.json");
  const expected = rootPkg.version;
  if (typeof expected !== "string" || !SEMVER.test(expected)) {
    return [
      {
        path: "package.json",
        problem: `root version must be valid semver, got ${JSON.stringify(expected)}`,
      },
    ];
  }

  for (const dep of INTERNAL_DEPS) {
    const spec = rootPkg.devDependencies?.[dep];
    if (spec !== undefined && spec !== expected) {
      problems.push({
        path: "package.json",
        problem: `devDependency ${dep} is ${JSON.stringify(spec)}, expected lock-step ${JSON.stringify(expected)}`,
      });
    }
  }

  for (const dir of PACKAGES) {
    const rel = `${dir}/package.json`;
    const pkg = readJsonManifest(root, rel);
    if (pkg.version !== expected) {
      problems.push({
        path: rel,
        problem: `version ${JSON.stringify(pkg.version)} does not match root lock-step version ${JSON.stringify(expected)}`,
      });
    }
    for (const dep of INTERNAL_DEPS) {
      const spec = pkg.dependencies?.[dep];
      if (spec !== undefined && spec !== expected) {
        problems.push({
          path: rel,
          problem: `dependency ${dep} is ${JSON.stringify(spec)}, expected lock-step ${JSON.stringify(expected)}`,
        });
      }
    }
  }

  for (const rel of JSR_MANIFESTS) {
    const jsrPath = join(root, rel);
    if (!existsSync(jsrPath)) {
      problems.push({
        path: rel,
        problem: `missing JSR manifest expected at lock-step version ${JSON.stringify(expected)}`,
      });
      continue;
    }
    const manifest = readJsonManifest(root, rel);
    if (manifest.version !== expected) {
      problems.push({
        path: rel,
        problem: `version ${JSON.stringify(manifest.version)} does not match root lock-step version ${JSON.stringify(expected)}`,
      });
    }
  }

  const cargoVersion = readCargoWorkspaceVersion(root);
  if (cargoVersion !== expected) {
    problems.push({
      path: CARGO_MANIFEST,
      problem: `[workspace.package] version ${JSON.stringify(cargoVersion)} does not match root lock-step version ${JSON.stringify(expected)}`,
    });
  }

  return problems;
}

export function setLockstep(root: string, version: string): string[] {
  if (!SEMVER.test(version)) {
    throw new Error(`invalid semver version: ${JSON.stringify(version)}`);
  }
  const updated: string[] = [];
  const jsonTargets = [
    "package.json",
    ...PACKAGES.map((d) => `${d}/package.json`),
    ...JSR_MANIFESTS,
  ];
  for (const rel of jsonTargets) {
    const pkg = readJsonManifest(root, rel);
    pkg.version = version;
    if (pkg.dependencies) {
      for (const dep of INTERNAL_DEPS) {
        if (dep in pkg.dependencies) {
          pkg.dependencies[dep] = version;
        }
      }
    }
    if (pkg.devDependencies) {
      for (const dep of INTERNAL_DEPS) {
        if (dep in pkg.devDependencies) {
          pkg.devDependencies[dep] = version;
        }
      }
    }
    writeFileSync(join(root, rel), JSON.stringify(pkg, null, 2) + "\n", "utf8");
    updated.push(rel);
  }
  updateCargoWorkspaceVersion(root, version);
  updated.push(CARGO_MANIFEST);
  return updated;
}

function main(argv: string[]): number {
  const root = resolve(import.meta.dir, "..");
  if (argv[0] === "--check" && argv.length === 1) {
    const problems = checkLockstep(root);
    if (problems.length > 0) {
      for (const p of problems) console.error(`${p.path}: ${p.problem}`);
      return 1;
    }
    const version = readJsonManifest(root, "package.json").version;
    console.log(`versions:check: all packages locked at ${version}`);
    return 0;
  }
  if (argv[0] === "--set" && argv.length === 2 && argv[1]) {
    const files = setLockstep(root, argv[1]);
    console.log(`set lock-step version ${argv[1]} in ${files.join(", ")}`);
    return 0;
  }
  console.error("usage: versions.ts --check | --set <semver>");
  return 2;
}

if (import.meta.main) {
  process.exit(main(process.argv.slice(2)));
}
