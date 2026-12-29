#!/usr/bin/env bun
// Enforces and updates lock-step versioning across the gh-wait Cargo workspace
// (Cargo.toml, Cargo.lock, spec/gh-wait-cli.graphql, and private package.json).
//
//   bun run versions:check
//   bun run versions:set 0.2.0

import { existsSync, readFileSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";

export const CARGO_MANIFEST = "Cargo.toml" as const;

export const CARGO_LOCK = "Cargo.lock" as const;

export const CLI_SDL = "spec/gh-wait-cli.graphql" as const;

export const CARGO_INTERNAL_DEPS = [
  "gh-wait-schema",
  "gh-wait-domain",
  "gh-wait-adapters",
] as const;

const SEMVER = /^\d+\.\d+\.\d+(-[0-9A-Za-z.-]+)?$/;

function findCliToolVersionSpan(
  content: string,
): { start: number; end: number; value: string } | undefined {
  const dirMatch = /@cliTool\s*\(/.exec(content);
  if (!dirMatch) return undefined;
  let i = dirMatch.index + dirMatch[0].length;
  let depth = 1;
  let inString = false;
  let escaped = false;
  let blockEnd = -1;
  while (i < content.length) {
    const ch = content[i]!;
    if (inString) {
      if (escaped) {
        escaped = false;
      } else if (ch === "\\") {
        escaped = true;
      } else if (ch === '"') {
        inString = false;
      }
    } else if (ch === "#") {
      while (i < content.length && content[i] !== "\n") i += 1;
    } else if (ch === '"') {
      inString = true;
    } else if (ch === "(") {
      depth += 1;
    } else if (ch === ")") {
      depth -= 1;
      if (depth === 0) {
        blockEnd = i;
        break;
      }
    }
    i += 1;
  }
  if (blockEnd === -1) return undefined;

  const argsStart = dirMatch.index + dirMatch[0].length;
  let pos = argsStart;
  while (pos < blockEnd) {
    const ch = content[pos]!;
    if (ch === '"') {
      pos += 1;
      let esc = false;
      while (pos < blockEnd) {
        const c = content[pos]!;
        if (esc) esc = false;
        else if (c === "\\") esc = true;
        else if (c === '"') {
          pos += 1;
          break;
        }
        pos += 1;
      }
      continue;
    }
    if (ch === "#") {
      while (pos < blockEnd && content[pos] !== "\n") pos += 1;
      continue;
    }
    const verMatch = /^version\s*:\s*"/.exec(content.slice(pos, blockEnd));
    if (
      verMatch &&
      (pos === argsStart || !/[A-Za-z0-9_]/.test(content[pos - 1]!))
    ) {
      const valueStart = pos + verMatch[0].length;
      let valueEnd = valueStart;
      let esc = false;
      while (valueEnd < blockEnd) {
        const c = content[valueEnd]!;
        if (esc) esc = false;
        else if (c === "\\") esc = true;
        else if (c === '"') {
          return {
            start: valueStart,
            end: valueEnd,
            value: content.slice(valueStart, valueEnd),
          };
        }
        valueEnd += 1;
      }
      return undefined;
    }
    pos += 1;
  }
  return undefined;
}

export interface VersionProblem {
  path: string;
  problem: string;
}

interface PackageJson {
  name?: string;
  version?: string;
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

function readCliSdlVersion(root: string): string | undefined {
  const sdlPath = join(root, CLI_SDL);
  if (!existsSync(sdlPath)) {
    return undefined;
  }
  return findCliToolVersionSpan(readFileSync(sdlPath, "utf8"))?.value;
}

function updateCliSdlVersion(root: string, version: string): boolean {
  const sdlPath = join(root, CLI_SDL);
  if (!existsSync(sdlPath)) {
    return false;
  }
  const content = readFileSync(sdlPath, "utf8");
  const span = findCliToolVersionSpan(content);
  if (!span) {
    throw new Error(`could not find @cliTool version in ${CLI_SDL}`);
  }
  writeFileSync(
    sdlPath,
    `${content.slice(0, span.start)}${version}${content.slice(span.end)}`,
    "utf8",
  );
  return true;
}

export function checkLockstep(root: string): VersionProblem[] {
  const problems: VersionProblem[] = [];
  const expected = readCargoWorkspaceVersion(root);
  if (typeof expected !== "string" || !SEMVER.test(expected)) {
    return [
      {
        path: CARGO_MANIFEST,
        problem: `[workspace.package] version must be valid semver, got ${JSON.stringify(expected)}`,
      },
    ];
  }

  const cargoDeps = readCargoWorkspaceDeps(root);
  if (cargoDeps !== undefined) {
    for (const dep of CARGO_INTERNAL_DEPS) {
      const spec = cargoDeps[dep];
      if (spec !== expected) {
        problems.push({
          path: CARGO_MANIFEST,
          problem: `[workspace.dependencies] ${dep} version ${JSON.stringify(spec)} does not match workspace lock-step version ${JSON.stringify(expected)}`,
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
          problem: `workspace package ${pkg.name} version ${JSON.stringify(pkg.version)} does not match workspace lock-step version ${JSON.stringify(expected)}`,
        });
      }
    }
  }

  const cliSdlPath = join(root, CLI_SDL);
  if (existsSync(cliSdlPath)) {
    const sdlVersion = readCliSdlVersion(root);
    if (sdlVersion !== expected) {
      problems.push({
        path: CLI_SDL,
        problem: `@cliTool version ${JSON.stringify(sdlVersion)} does not match workspace lock-step version ${JSON.stringify(expected)}`,
      });
    }
  }

  const pkgJsonPath = join(root, "package.json");
  if (existsSync(pkgJsonPath)) {
    const rootPkg = readJsonManifest(root, "package.json");
    if (rootPkg.version !== expected) {
      problems.push({
        path: "package.json",
        problem: `version ${JSON.stringify(rootPkg.version)} does not match workspace lock-step version ${JSON.stringify(expected)}`,
      });
    }
  }

  return problems;
}

export function setLockstep(root: string, version: string): string[] {
  if (!SEMVER.test(version)) {
    throw new Error(`invalid semver version: ${JSON.stringify(version)}`);
  }
  const updated: string[] = [];
  updateCargoWorkspaceVersion(root, version);
  updated.push(CARGO_MANIFEST);
  if (updateCargoLockWorkspaceVersions(root, version)) {
    updated.push(CARGO_LOCK);
  }
  if (updateCliSdlVersion(root, version)) {
    updated.push(CLI_SDL);
  }
  const pkgJsonPath = join(root, "package.json");
  if (existsSync(pkgJsonPath)) {
    const pkg = readJsonManifest(root, "package.json");
    pkg.version = version;
    writeFileSync(pkgJsonPath, JSON.stringify(pkg, null, 2) + "\n", "utf8");
    updated.push("package.json");
  }
  return updated;
}

export function checkTagMatch(root: string, tag: string): VersionProblem[] {
  const problems = checkLockstep(root);
  if (problems.length > 0) {
    return problems;
  }
  const expected = readCargoWorkspaceVersion(root);
  const expectedTag = `v${expected}`;
  if (tag !== expectedTag) {
    return [
      {
        path: "tag",
        problem: `release tag ${JSON.stringify(tag)} does not match workspace lock-step version ${JSON.stringify(expectedTag)} across Cargo.toml, Cargo.lock, and spec/gh-wait-cli.graphql`,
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
    const version = readCargoWorkspaceVersion(root);
    console.log(`versions:check: all workspace manifests locked at ${version}`);
    return 0;
  }
  if (argv[0] === "--check-tag" && argv.length === 2 && argv[1]) {
    const problems = checkTagMatch(root, argv[1]);
    if (problems.length > 0) {
      for (const p of problems) console.error(`${p.path}: ${p.problem}`);
      return 1;
    }
    console.log(
      `versions:check-tag: ${argv[1]} matches all workspace lock-step manifests`,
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
