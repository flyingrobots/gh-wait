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

export const JSR_MANIFESTS = [
  "packages/gh-wait-schema/jsr.json",
  "packages/gh-wait/jsr.json",
  "packages/gh-wait-view/jsr.json",
] as const;

export const CARGO_MANIFEST = "Cargo.toml" as const;

export const CARGO_LOCK = "Cargo.lock" as const;

export const INTERNAL_DEPS = ["@flyingrobots/gh-wait-schema"] as const;

export const CARGO_INTERNAL_DEPS = [
  "gh-wait-schema",
  "gh-wait-domain",
  "gh-wait-adapters",
] as const;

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
  imports?: Record<string, string>;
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

function readCargoWorkspaceDeps(
  root: string,
): Record<string, string> | undefined {
  const cargoPath = join(root, CARGO_MANIFEST);
  if (!existsSync(cargoPath)) {
    return undefined;
  }
  const parsed: unknown = Bun.TOML.parse(readFileSync(cargoPath, "utf8"));
  if (!isRecord(parsed)) return undefined;
  const workspace = parsed.workspace;
  if (!isRecord(workspace)) return undefined;
  const deps = workspace.dependencies;
  if (!isRecord(deps)) return undefined;
  const out: Record<string, string> = {};
  for (const name of CARGO_INTERNAL_DEPS) {
    const entry = deps[name];
    if (isRecord(entry) && typeof entry.version === "string") {
      out[name] = entry.version;
    }
  }
  return out;
}

function updateCargoWorkspaceVersion(root: string, version: string): void {
  const cargoPath = join(root, CARGO_MANIFEST);
  const content = readFileSync(cargoPath, "utf8");
  const lines = content.split("\n");
  let section = "";
  let replaced = false;

  const updated = lines.map((line) => {
    const trimmed = line.trim();
    if (trimmed.startsWith("[")) {
      section = trimmed;
      return line;
    }
    if (
      section === "[workspace.package]" &&
      !replaced &&
      /^version\s*=/.test(trimmed)
    ) {
      const nextLine = line.replace(
        /version\s*=\s*(?:"[^"]*"|'[^']*')/,
        `version = "${version}"`,
      );
      if (nextLine !== line || trimmed === `version = "${version}"`) {
        replaced = true;
        return nextLine;
      }
    }
    if (section === "[workspace.dependencies]") {
      for (const dep of CARGO_INTERNAL_DEPS) {
        if (new RegExp(`^${dep}\\s*=`).test(trimmed)) {
          return line.replace(
            /version\s*=\s*(?:"[^"]*"|'[^']*')/,
            `version = "${version}"`,
          );
        }
      }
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

function readCargoLockWorkspacePackages(
  root: string,
): Array<{ name: string; version: string }> | undefined {
  const lockPath = join(root, CARGO_LOCK);
  if (!existsSync(lockPath)) {
    return undefined;
  }
  const parsed: unknown = Bun.TOML.parse(readFileSync(lockPath, "utf8"));
  if (!isRecord(parsed) || !Array.isArray(parsed.package)) {
    return undefined;
  }
  const workspacePackages: Array<{ name: string; version: string }> = [];
  for (const entry of parsed.package) {
    if (!isRecord(entry)) continue;
    if (entry.source !== undefined) continue;
    if (typeof entry.name === "string" && typeof entry.version === "string") {
      workspacePackages.push({ name: entry.name, version: entry.version });
    }
  }
  return workspacePackages;
}

function updateCargoLockWorkspaceVersions(
  root: string,
  version: string,
): boolean {
  const lockPath = join(root, CARGO_LOCK);
  if (!existsSync(lockPath)) {
    return false;
  }
  const blocks = readFileSync(lockPath, "utf8").split(/(?=^\[\[package\]\]$)/m);
  let replacedCount = 0;
  const updated = blocks.map((block) => {
    if (!block.startsWith("[[package]]")) {
      return block;
    }
    if (/^source\s*=/m.test(block)) {
      return block;
    }
    if (/^version\s*=\s*"[^"]*"/m.test(block)) {
      replacedCount += 1;
      return block.replace(/^version\s*=\s*"[^"]*"/m, `version = "${version}"`);
    }
    return block;
  });
  if (replacedCount === 0) {
    throw new Error(
      `could not find workspace package entries in ${CARGO_LOCK}`,
    );
  }
  writeFileSync(lockPath, updated.join(""), "utf8");
  return true;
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
    for (const dep of INTERNAL_DEPS) {
      const spec = manifest.imports?.[dep];
      const expectedImport = `jsr:${dep}@^${expected}`;
      if (spec !== undefined && spec !== expectedImport) {
        problems.push({
          path: rel,
          problem: `import ${dep} is ${JSON.stringify(spec)}, expected lock-step ${JSON.stringify(expectedImport)}`,
        });
      }
    }
  }

  const cargoVersion = readCargoWorkspaceVersion(root);
  if (cargoVersion !== expected) {
    problems.push({
      path: CARGO_MANIFEST,
      problem: `[workspace.package] version ${JSON.stringify(cargoVersion)} does not match root lock-step version ${JSON.stringify(expected)}`,
    });
  }

  const cargoDeps = readCargoWorkspaceDeps(root);
  if (cargoDeps !== undefined) {
    for (const dep of CARGO_INTERNAL_DEPS) {
      const spec = cargoDeps[dep];
      if (spec !== expected) {
        problems.push({
          path: CARGO_MANIFEST,
          problem: `[workspace.dependencies] ${dep} version ${JSON.stringify(spec)} does not match root lock-step version ${JSON.stringify(expected)}`,
        });
      }
    }
  }

  const lockPackages = readCargoLockWorkspacePackages(root);
  if (lockPackages !== undefined) {
    for (const pkg of lockPackages) {
      if (pkg.version !== expected) {
        problems.push({
          path: CARGO_LOCK,
          problem: `workspace package ${pkg.name} version ${JSON.stringify(pkg.version)} does not match root lock-step version ${JSON.stringify(expected)}`,
        });
      }
    }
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
    if (pkg.imports) {
      for (const dep of INTERNAL_DEPS) {
        if (dep in pkg.imports) {
          pkg.imports[dep] = `jsr:${dep}@^${version}`;
        }
      }
    }
    writeFileSync(join(root, rel), JSON.stringify(pkg, null, 2) + "\n", "utf8");
    updated.push(rel);
  }
  updateCargoWorkspaceVersion(root, version);
  updated.push(CARGO_MANIFEST);
  if (updateCargoLockWorkspaceVersions(root, version)) {
    updated.push(CARGO_LOCK);
  }
  return updated;
}

export function checkTagMatch(root: string, tag: string): VersionProblem[] {
  const problems = checkLockstep(root);
  if (problems.length > 0) {
    return problems;
  }
  const expected = readJsonManifest(root, "package.json").version;
  const expectedTag = `v${expected}`;
  if (tag !== expectedTag) {
    return [
      {
        path: "tag",
        problem: `release tag ${JSON.stringify(tag)} does not match lock-step version ${JSON.stringify(expectedTag)} across Cargo.toml, package.json, and jsr.json`,
      },
    ];
  }
  return [];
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
  if (argv[0] === "--check-tag" && argv.length === 2 && argv[1]) {
    const problems = checkTagMatch(root, argv[1]);
    if (problems.length > 0) {
      for (const p of problems) console.error(`${p.path}: ${p.problem}`);
      return 1;
    }
    console.log(
      `versions:check-tag: ${argv[1]} matches all lock-step manifests`,
    );
    return 0;
  }
  if (argv[0] === "--set" && argv.length === 2 && argv[1]) {
    const files = setLockstep(root, argv[1]);
    console.log(`set lock-step version ${argv[1]} in ${files.join(", ")}`);
    return 0;
  }
  console.error(
    "usage: versions.ts --check | --check-tag <vX.Y.Z> | --set <semver>",
  );
  return 2;
}

if (import.meta.main) {
  process.exit(main(process.argv.slice(2)));
}
