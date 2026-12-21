#!/usr/bin/env bun
// Generates gh-wait's JSON Schema and TypeScript message types from spec/gh-wait.graphql
// through the hermetic Docker image spec/generate/Dockerfile, and checks that committed
// artifacts match the SDL and pinned generator versions.
//
//   bun run generate                       build the hermetic image and write outputs + manifest
//   bun run generate:check                 build the image and compare outputs byte-for-byte (CI)
//   bun run generate:check -- --offline    fast digest check against the manifest (no Docker)

import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import {
  existsSync,
  lstatSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  rmSync,
  unlinkSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";

export const SDL = "spec/gh-wait.graphql";
export const DOCKERFILE = "spec/generate/Dockerfile";
export const SCHEMAS_DIR = "packages/gh-wait-schema/schemas";
export const MESSAGES_TS = "packages/gh-wait-schema/src/generated/messages.ts";
export const MANIFEST = "packages/gh-wait-schema/schemas/manifest.json";

export interface Problem {
  code: string;
  path: string;
  problem: string;
}

export interface GeneratorConfig {
  wesley: string;
  wesleyParleyVous: string;
}

export interface Manifest {
  sdl: { path: string; sha256: string };
  dockerfile: { path: string; sha256: string };
  generators: GeneratorConfig;
  schemas: Record<string, string>;
  typescript: { path: string; sha256: string };
}

export interface GeneratedOutput {
  sdl: Buffer;
  dockerfile: Buffer;
  generators: GeneratorConfig;
  schemas: Record<string, Buffer>;
  typescript: Buffer;
}

const REGEN = "run `bun run generate` and commit what it writes";
const SEMVER_EXACT = /^\d+\.\d+\.\d+(-[0-9A-Za-z.]+)?$/;

export function sha256(buf: Buffer | string): string {
  return createHash("sha256").update(buf).digest("hex");
}

function readBytes(root: string, relPath: string): Buffer | null {
  try {
    return readFileSync(join(root, relPath));
  } catch {
    return null;
  }
}

function isSymlink(root: string, relPath: string): boolean {
  try {
    return lstatSync(join(root, relPath)).isSymbolicLink();
  } catch {
    return false;
  }
}

function schemaPathsIn(dir: string, prefix: string): string[] {
  if (!existsSync(dir)) return [];
  return readdirSync(dir, { withFileTypes: true })
    .filter((entry) => entry.isFile() && entry.name.endsWith(".schema.json"))
    .map((entry) => `${prefix}/${entry.name}`)
    .sort();
}

export function readConfig(root: string): GeneratorConfig {
  const pkgPath = join(root, "package.json");
  const pkg = JSON.parse(readFileSync(pkgPath, "utf8")) as {
    config?: Record<string, unknown>;
  };
  const cfg = pkg.config ?? {};
  for (const key of ["wesley", "wesleyParleyVous"] as const) {
    const val = cfg[key];
    if (typeof val !== "string" || !SEMVER_EXACT.test(val)) {
      throw new Error(
        `package.json config.${key} must be one exact version, not ${JSON.stringify(val)}`,
      );
    }
  }
  return {
    wesley: cfg.wesley as string,
    wesleyParleyVous: cfg.wesleyParleyVous as string,
  };
}

export function buildManifest(output: GeneratedOutput): Manifest {
  const schemas: Record<string, string> = {};
  for (const key of Object.keys(output.schemas).sort()) {
    schemas[key] = sha256(output.schemas[key]!);
  }
  return {
    sdl: { path: SDL, sha256: sha256(output.sdl) },
    dockerfile: { path: DOCKERFILE, sha256: sha256(output.dockerfile) },
    generators: { ...output.generators },
    schemas,
    typescript: { path: MESSAGES_TS, sha256: sha256(output.typescript) },
  };
}

export function formatManifest(manifest: Manifest): string {
  return JSON.stringify(manifest, null, 2) + "\n";
}

export function checkFresh(root: string): Problem[] {
  const problems: Problem[] = [];
  const rawManifest = readBytes(root, MANIFEST);
  let manifest: Manifest;
  try {
    if (!rawManifest) throw new Error("missing");
    manifest = JSON.parse(rawManifest.toString("utf8")) as Manifest;
    if (
      !manifest?.sdl?.sha256 ||
      !manifest?.dockerfile?.sha256 ||
      !manifest?.generators?.wesley ||
      !manifest?.generators?.wesleyParleyVous ||
      !manifest?.schemas ||
      typeof manifest.schemas !== "object" ||
      !manifest?.typescript?.sha256
    ) {
      throw new Error("incomplete");
    }
  } catch {
    return [
      {
        code: "manifest.unreadable",
        path: MANIFEST,
        problem: `no readable manifest; ${REGEN}`,
      },
    ];
  }

  const sdl = readBytes(root, SDL);
  if (!sdl || sha256(sdl) !== manifest.sdl.sha256) {
    problems.push({
      code: "sdl.stale",
      path: SDL,
      problem: `the SDL does not match the manifest; ${REGEN}`,
    });
  }

  const dockerfile = readBytes(root, DOCKERFILE);
  if (!dockerfile || sha256(dockerfile) !== manifest.dockerfile.sha256) {
    problems.push({
      code: "dockerfile.stale",
      path: DOCKERFILE,
      problem: `the generator Dockerfile does not match the manifest; ${REGEN}`,
    });
  }

  let cfg: GeneratorConfig;
  try {
    cfg = readConfig(root);
  } catch (err) {
    problems.push({
      code: "generator.invalid",
      path: "package.json",
      problem: err instanceof Error ? err.message : String(err),
    });
    return problems;
  }

  for (const key of ["wesley", "wesleyParleyVous"] as const) {
    if (manifest.generators[key] !== cfg[key]) {
      problems.push({
        code: "generator.stale",
        path: "package.json",
        problem: `config.${key} is ${cfg[key]} but files were generated with ${manifest.generators[key]}; ${REGEN}`,
      });
    }
  }

  if (isSymlink(root, SCHEMAS_DIR)) {
    problems.push({
      code: "schema.symlink",
      path: SCHEMAS_DIR,
      problem: `generated schema directory must not be a symlink`,
    });
  } else {
    const present = new Set(
      schemaPathsIn(join(root, SCHEMAS_DIR), SCHEMAS_DIR),
    );
    for (const [relPath, expectedDigest] of Object.entries(manifest.schemas)) {
      if (isSymlink(root, relPath)) {
        problems.push({
          code: "schema.symlink",
          path: relPath,
          problem: `generated schema must not be a symlink`,
        });
        continue;
      }
      const bytes = readBytes(root, relPath);
      if (!bytes) {
        problems.push({
          code: "schema.missing",
          path: relPath,
          problem: `recorded in manifest but missing on disk; ${REGEN}`,
        });
      } else if (sha256(bytes) !== expectedDigest) {
        problems.push({
          code: "schema.stale",
          path: relPath,
          problem: `file does not match manifest (edited by hand or stale); ${REGEN}`,
        });
      }
    }
    for (const relPath of present) {
      if (!(relPath in manifest.schemas)) {
        problems.push({
          code: "schema.unrecorded",
          path: relPath,
          problem: `schema file not recorded in manifest; ${REGEN}, or remove it`,
        });
      }
    }
  }

  if (manifest.typescript.path !== MESSAGES_TS) {
    problems.push({
      code: "typescript.path",
      path: MANIFEST,
      problem: `manifest records TypeScript module at ${manifest.typescript.path}, expected ${MESSAGES_TS}`,
    });
  }
  if (isSymlink(root, MESSAGES_TS)) {
    problems.push({
      code: "typescript.symlink",
      path: MESSAGES_TS,
      problem: `generated TypeScript module must not be a symlink`,
    });
  } else {
    const tsBytes = readBytes(root, MESSAGES_TS);
    if (!tsBytes) {
      problems.push({
        code: "typescript.missing",
        path: MESSAGES_TS,
        problem: `generated TypeScript module is missing; ${REGEN}`,
      });
    } else if (sha256(tsBytes) !== manifest.typescript.sha256) {
      problems.push({
        code: "typescript.stale",
        path: MESSAGES_TS,
        problem: `generated TypeScript module does not match manifest (edited by hand or stale); ${REGEN}`,
      });
    }
  }

  return problems;
}

export function runDockerGenerate(root: string): GeneratedOutput {
  const generators = readConfig(root);
  const sdl = readFileSync(join(root, SDL));
  const dockerfile = readFileSync(join(root, DOCKERFILE));
  const outDir = mkdtempSync(join(tmpdir(), "gh-wait-generate-"));

  try {
    const result = spawnSync(
      "docker",
      [
        "build",
        "-f",
        DOCKERFILE,
        "--build-context",
        "spec=spec",
        "--build-arg",
        `WESLEY=${generators.wesley}`,
        "--build-arg",
        `WESLEY_PARLEY_VOUS=${generators.wesleyParleyVous}`,
        "--target",
        "out",
        "--output",
        `type=local,dest=${outDir}`,
        "spec/generate",
      ],
      {
        cwd: root,
        stdio: ["ignore", "pipe", "pipe"],
        encoding: "utf8",
      },
    );

    if (result.error) {
      throw new Error(`failed to invoke docker: ${result.error.message}`);
    }
    if (result.status !== 0) {
      const detail = (result.stderr || result.stdout || "").trim();
      throw new Error(
        `docker build failed with exit code ${result.status}${detail ? `:\n${detail}` : ""}`,
      );
    }

    const outSchemasDir = join(outDir, "schemas");
    const schemaFiles = schemaPathsIn(outSchemasDir, SCHEMAS_DIR);
    if (schemaFiles.length === 0) {
      throw new Error("generator produced no *.schema.json files");
    }

    const schemas: Record<string, Buffer> = {};
    for (const relPath of schemaFiles) {
      const name = relPath.slice(SCHEMAS_DIR.length + 1);
      schemas[relPath] = readFileSync(join(outSchemasDir, name));
    }

    const tsOutPath = join(outDir, "generated", "messages.ts");
    if (!existsSync(tsOutPath)) {
      throw new Error("generator produced no generated/messages.ts");
    }
    const typescript = readFileSync(tsOutPath);

    return { sdl, dockerfile, generators, schemas, typescript };
  } finally {
    rmSync(outDir, { recursive: true, force: true });
  }
}

export function compareGenerated(
  root: string,
  output: GeneratedOutput,
): Problem[] {
  const problems: Problem[] = [];
  const manifest = buildManifest(output);
  const expectedManifest = Buffer.from(formatManifest(manifest), "utf8");

  const actualManifest = readBytes(root, MANIFEST);
  if (!actualManifest || !actualManifest.equals(expectedManifest)) {
    problems.push({
      code: "manifest.diff",
      path: MANIFEST,
      problem: `committed manifest differs from hermetic generation; ${REGEN}`,
    });
  }

  const presentSchemas = new Set(
    schemaPathsIn(join(root, SCHEMAS_DIR), SCHEMAS_DIR),
  );
  for (const [relPath, expectedBytes] of Object.entries(output.schemas)) {
    const actualBytes = readBytes(root, relPath);
    if (!actualBytes || !actualBytes.equals(expectedBytes)) {
      problems.push({
        code: "schema.diff",
        path: relPath,
        problem: `committed schema differs from hermetic generation; ${REGEN}`,
      });
    }
    presentSchemas.delete(relPath);
  }
  for (const extra of presentSchemas) {
    problems.push({
      code: "schema.extra",
      path: extra,
      problem: `schema exists on disk but is not produced by the SDL; ${REGEN}`,
    });
  }

  const actualTs = readBytes(root, MESSAGES_TS);
  if (!actualTs || !actualTs.equals(output.typescript)) {
    problems.push({
      code: "typescript.diff",
      path: MESSAGES_TS,
      problem: `committed TypeScript module differs from hermetic generation; ${REGEN}`,
    });
  }

  return problems;
}

function writeGenerated(root: string, output: GeneratedOutput): Manifest {
  const manifest = buildManifest(output);
  mkdirSync(join(root, SCHEMAS_DIR), { recursive: true });
  mkdirSync(dirname(join(root, MESSAGES_TS)), { recursive: true });

  // Remove stale generated schemas no longer emitted by the SDL.
  for (const existing of schemaPathsIn(join(root, SCHEMAS_DIR), SCHEMAS_DIR)) {
    if (!(existing in output.schemas)) {
      unlinkSync(join(root, existing));
    }
  }

  for (const [relPath, bytes] of Object.entries(output.schemas)) {
    writeFileSync(join(root, relPath), bytes);
  }
  writeFileSync(join(root, MESSAGES_TS), output.typescript);
  writeFileSync(join(root, MANIFEST), formatManifest(manifest), "utf8");
  return manifest;
}

function main(argv: string[]): number {
  let check = false;
  let offline = false;

  for (const arg of argv) {
    if (arg === "--check") check = true;
    else if (arg === "--offline") offline = true;
    else if (arg === "--") continue;
    else {
      console.error(`unknown argument: ${arg}`);
      return 2;
    }
  }

  if (offline && !check) {
    console.error("--offline requires --check");
    return 2;
  }

  const root = resolve(import.meta.dir, "..");

  if (check && offline) {
    const problems = checkFresh(root);
    if (problems.length > 0) {
      for (const p of problems)
        console.error(`[${p.code}] ${p.path}: ${p.problem}`);
      return 1;
    }
    console.log("generate:check (offline): fresh");
    return 0;
  }

  let output: GeneratedOutput;
  try {
    output = runDockerGenerate(root);
  } catch (err) {
    console.error(err instanceof Error ? err.message : String(err));
    return 2;
  }

  if (check) {
    const problems = [...checkFresh(root), ...compareGenerated(root, output)];
    if (problems.length > 0) {
      for (const p of problems)
        console.error(`[${p.code}] ${p.path}: ${p.problem}`);
      return 1;
    }
    console.log(
      `generate:check (hermetic, wesley ${output.generators.wesley}, wesley-parley-vous ${output.generators.wesleyParleyVous}): fresh`,
    );
    return 0;
  }

  const manifest = writeGenerated(root, output);
  const files = [...Object.keys(manifest.schemas), MESSAGES_TS, MANIFEST];
  console.log(
    `generated ${files.length} files (wesley ${manifest.generators.wesley}, wesley-parley-vous ${manifest.generators.wesleyParleyVous}):`,
  );
  for (const f of files) console.log(`  ${f}`);
  return 0;
}

if (import.meta.main) {
  process.exit(main(process.argv.slice(2)));
}
