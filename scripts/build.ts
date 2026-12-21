#!/usr/bin/env bun
// Builds publishable dist/ artifacts for all workspace packages.
//
//   bun run scripts/build.ts                 build all packages
//   bun run scripts/build.ts gh-wait-schema  build one package

import { spawnSync } from "node:child_process";
import {
  chmodSync,
  copyFileSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { join, resolve } from "node:path";

const ROOT = resolve(import.meta.dir, "..");

function run(cmd: string, args: string[], cwd: string): void {
  const res = spawnSync(cmd, args, { cwd, stdio: "inherit" });
  if (res.error) throw res.error;
  if (res.status !== 0) {
    throw new Error(`${cmd} ${args.join(" ")} exited with code ${res.status}`);
  }
}

function normalizeNodeShebang(filePath: string): void {
  const content = readFileSync(filePath, "utf8");
  const stripped = content.replace(/^#!.*\n/, "");
  writeFileSync(filePath, `#!/usr/bin/env node\n${stripped}`, "utf8");
  chmodSync(filePath, 0o755);
}

function copyLicense(pkgDir: string): void {
  copyFileSync(join(ROOT, "LICENSE"), join(ROOT, pkgDir, "LICENSE"));
}

function buildSchema(): void {
  const pkgDir = "packages/gh-wait-schema";
  rmSync(join(ROOT, pkgDir, "dist"), { recursive: true, force: true });
  run("bunx", ["tsc", "-p", "tsconfig.json"], join(ROOT, pkgDir));
  copyLicense(pkgDir);
}

function buildGhWait(): void {
  const pkgDir = "packages/gh-wait";
  const distDir = join(ROOT, pkgDir, "dist");
  rmSync(distDir, { recursive: true, force: true });
  // parley-vous/write is bundled into dist/main.js so @flyingrobots/gh-wait
  // has zero github: runtime dependencies when published to npm.
  run(
    "bun",
    [
      "build",
      join(pkgDir, "src/main.ts"),
      "--outdir",
      join(pkgDir, "dist"),
      "--target",
      "node",
      "--format",
      "esm",
      "--external",
      "@flyingrobots/gh-wait-schema",
      "--external",
      "ajv",
      "--external",
      "ajv-formats",
      "--external",
      "zod",
    ],
    ROOT,
  );
  normalizeNodeShebang(join(distDir, "main.js"));
  copyLicense(pkgDir);
}

function buildGhWaitView(): void {
  const pkgDir = "packages/gh-wait-view";
  const distDir = join(ROOT, pkgDir, "dist");
  rmSync(distDir, { recursive: true, force: true });
  run(
    "bun",
    [
      "build",
      join(pkgDir, "src/main.ts"),
      "--outdir",
      join(pkgDir, "dist"),
      "--target",
      "node",
      "--format",
      "esm",
      "--external",
      "@flyingrobots/gh-wait-schema",
      "--external",
      "@flyingrobots/bijou",
      "--external",
      "@flyingrobots/bijou-node",
      "--external",
      "@flyingrobots/bijou-tui",
      "--external",
      "zod",
    ],
    ROOT,
  );
  normalizeNodeShebang(join(distDir, "main.js"));
  copyLicense(pkgDir);
}

const BUILDERS: Record<string, () => void> = {
  "gh-wait-schema": buildSchema,
  "gh-wait": buildGhWait,
  "gh-wait-view": buildGhWaitView,
};

function main(argv: string[]): number {
  const targets = argv.length > 0 ? argv : Object.keys(BUILDERS);
  for (const name of targets) {
    const fn = BUILDERS[name];
    if (!fn) {
      console.error(`unknown build target: ${name}`);
      return 2;
    }
    fn();
  }
  return 0;
}

if (import.meta.main) {
  process.exit(main(process.argv.slice(2)));
}
