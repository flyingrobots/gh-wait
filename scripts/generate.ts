#!/usr/bin/env bun
// Generates gh-wait's JSON Schema, Parley-vous TypeScript and Rust message
// types, and shared Wesley CLI TypeScript and standalone Rust parser/types
// from spec/gh-wait.graphql and spec/gh-wait-cli.graphql through the hermetic
// Docker image spec/generate/Dockerfile, and checks that committed artifacts
// match.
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
export const CLI_SDL = "spec/gh-wait-cli.graphql";
export const DOCKERFILE = "spec/generate/Dockerfile";
export const SCHEMAS_DIR = "packages/gh-wait-schema/schemas";
export const RUST_SCHEMAS_DIR = "crates/gh-wait-schema/schemas";
export const MESSAGES_TS = "packages/gh-wait-schema/src/generated/messages.ts";
export const CLI_DIR = "packages/gh-wait-schema/src/generated/cli";
export const RUST_DIR = "crates/gh-wait-schema/src/generated";
export const MANIFEST = "packages/gh-wait-schema/schemas/manifest.json";

export interface Problem {
  code: string;
  path: string;
  problem: string;
}

export interface GeneratorConfig {
  wesley: string;
  wesleyParleyVous: string;
  wesleyCliRev: string;
}

export interface Manifest {
  sdl: { path: string; sha256: string };
  cliSdl: { path: string; sha256: string };
  dockerfile: { path: string; sha256: string };
  generators: GeneratorConfig;
  schemas: Record<string, string>;
  typescript: { path: string; sha256: string };
  cli: Record<string, string>;
  rust: Record<string, string>;
}

export interface GeneratedOutput {
  sdl: Buffer;
  cliSdl: Buffer;
  dockerfile: Buffer;
  generators: GeneratorConfig;
  schemas: Record<string, Buffer>;
  typescript: Buffer;
  cli: Record<string, Buffer>;
  rust: Record<string, Buffer>;
}

const REGEN = "run `bun run generate` and commit what it writes";
const SEMVER_EXACT = /^\d+\.\d+\.\d+(-[0-9A-Za-z.]+)?$/;
const GIT_SHA = /^[0-9a-f]{40}$/;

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

function compareCodePoints(a: string, b: string): number {
  return a < b ? -1 : a > b ? 1 : 0;
}

function filesIn(
  dir: string,
  prefix: string,
  predicate: (name: string) => boolean,
): string[] {
  if (!existsSync(dir)) return [];
  return readdirSync(dir, { withFileTypes: true })
    .filter((entry) => entry.isFile() && predicate(entry.name))
    .map((entry) => `${prefix}/${entry.name}`)
    .sort(compareCodePoints);
}

interface TreeScan {
  files: string[];
  symlinks: string[];
}

function scanDirectoryTree(
  dir: string,
  prefix: string,
  predicate: (relPath: string) => boolean,
): TreeScan {
  const files: string[] = [];
  const symlinks: string[] = [];
  if (!existsSync(dir)) return { files, symlinks };

  const visit = (absDir: string, relPrefix: string): void => {
    const entries = readdirSync(absDir, { withFileTypes: true }).sort((a, b) =>
      compareCodePoints(a.name, b.name),
    );
    for (const entry of entries) {
      const relPath = `${relPrefix}/${entry.name}`;
      const absPath = join(absDir, entry.name);
      if (entry.isSymbolicLink()) {
        symlinks.push(relPath);
      } else if (entry.isDirectory()) {
        visit(absPath, relPath);
      } else if (entry.isFile() && predicate(relPath)) {
        files.push(relPath);
      }
    }
  };

  visit(dir, prefix);
  files.sort(compareCodePoints);
  symlinks.sort(compareCodePoints);
  return { files, symlinks };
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
  const rev = cfg.wesleyCliRev;
  if (typeof rev !== "string" || !GIT_SHA.test(rev)) {
    throw new Error(
      `package.json config.wesleyCliRev must be one 40-char git SHA, not ${JSON.stringify(rev)}`,
    );
  }
  return {
    wesley: cfg.wesley as string,
    wesleyParleyVous: cfg.wesleyParleyVous as string,
    wesleyCliRev: rev,
  };
}

function digestMap(files: Record<string, Buffer>): Record<string, string> {
  const out: Record<string, string> = {};
  for (const key of Object.keys(files).sort(compareCodePoints)) {
    out[key] = sha256(files[key]!);
  }
  return out;
}

export function buildManifest(output: GeneratedOutput): Manifest {
  return {
    sdl: { path: SDL, sha256: sha256(output.sdl) },
    cliSdl: { path: CLI_SDL, sha256: sha256(output.cliSdl) },
    dockerfile: { path: DOCKERFILE, sha256: sha256(output.dockerfile) },
    generators: { ...output.generators },
    schemas: digestMap(output.schemas),
    typescript: { path: MESSAGES_TS, sha256: sha256(output.typescript) },
    cli: digestMap(output.cli),
    rust: digestMap(output.rust),
  };
}

export function formatManifest(manifest: Manifest): string {
  return JSON.stringify(manifest, null, 2) + "\n";
}

function checkDirectoryFiles(
  root: string,
  dirRel: string,
  recorded: Record<string, string>,
  predicate: (name: string) => boolean,
  codePrefix: string,
): Problem[] {
  const problems: Problem[] = [];
  if (isSymlink(root, dirRel)) {
    return [
      {
        code: `${codePrefix}.symlink`,
        path: dirRel,
        problem: `generated directory must not be a symlink`,
      },
    ];
  }
  const present = new Set(filesIn(join(root, dirRel), dirRel, predicate));
  for (const [relPath, expectedDigest] of Object.entries(recorded)) {
    if (isSymlink(root, relPath)) {
      problems.push({
        code: `${codePrefix}.symlink`,
        path: relPath,
        problem: `generated file must not be a symlink`,
      });
      continue;
    }
    const bytes = readBytes(root, relPath);
    if (!bytes) {
      problems.push({
        code: `${codePrefix}.missing`,
        path: relPath,
        problem: `recorded in manifest but missing on disk; ${REGEN}`,
      });
    } else if (sha256(bytes) !== expectedDigest) {
      problems.push({
        code: `${codePrefix}.stale`,
        path: relPath,
        problem: `file does not match manifest (edited by hand or stale); ${REGEN}`,
      });
    }
  }
  for (const relPath of present) {
    if (!(relPath in recorded)) {
      problems.push({
        code: `${codePrefix}.unrecorded`,
        path: relPath,
        problem: `file not recorded in manifest; ${REGEN}, or remove it`,
      });
    }
  }
  return problems;
}

function checkDirectoryTree(
  root: string,
  dirRel: string,
  recorded: Record<string, string>,
  predicate: (relPath: string) => boolean,
  codePrefix: string,
): Problem[] {
  const problems: Problem[] = [];
  if (isSymlink(root, dirRel)) {
    return [
      {
        code: `${codePrefix}.symlink`,
        path: dirRel,
        problem: `generated directory must not be a symlink`,
      },
    ];
  }
  const scan = scanDirectoryTree(join(root, dirRel), dirRel, predicate);
  const reportedSymlinks = new Set<string>();
  for (const symPath of scan.symlinks) {
    reportedSymlinks.add(symPath);
    problems.push({
      code: `${codePrefix}.symlink`,
      path: symPath,
      problem: `generated file must not be a symlink`,
    });
  }
  const present = new Set(scan.files);
  for (const [relPath, expectedDigest] of Object.entries(recorded)) {
    if (reportedSymlinks.has(relPath)) continue;
    if (isSymlink(root, relPath)) {
      problems.push({
        code: `${codePrefix}.symlink`,
        path: relPath,
        problem: `generated file must not be a symlink`,
      });
      continue;
    }
    const bytes = readBytes(root, relPath);
    if (!bytes) {
      problems.push({
        code: `${codePrefix}.missing`,
        path: relPath,
        problem: `recorded in manifest but missing on disk; ${REGEN}`,
      });
    } else if (sha256(bytes) !== expectedDigest) {
      problems.push({
        code: `${codePrefix}.stale`,
        path: relPath,
        problem: `file does not match manifest (edited by hand or stale); ${REGEN}`,
      });
    }
  }
  for (const relPath of present) {
    if (!(relPath in recorded)) {
      problems.push({
        code: `${codePrefix}.unrecorded`,
        path: relPath,
        problem: `file not recorded in manifest; ${REGEN}, or remove it`,
      });
    }
  }
  return problems;
}

function mirrorSchemaMap(
  recorded: Record<string, string>,
): Record<string, string> {
  const mirrored: Record<string, string> = {};
  for (const [relPath, digest] of Object.entries(recorded)) {
    const name = relPath.slice(SCHEMAS_DIR.length + 1);
    mirrored[`${RUST_SCHEMAS_DIR}/${name}`] = digest;
  }
  return mirrored;
}

function mirrorSchemaBytes(
  schemas: Record<string, Buffer>,
): Record<string, Buffer> {
  const mirrored: Record<string, Buffer> = {};
  for (const [relPath, bytes] of Object.entries(schemas)) {
    const name = relPath.slice(SCHEMAS_DIR.length + 1);
    mirrored[`${RUST_SCHEMAS_DIR}/${name}`] = bytes;
  }
  return mirrored;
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
      !manifest?.cliSdl?.sha256 ||
      !manifest?.dockerfile?.sha256 ||
      !manifest?.generators?.wesley ||
      !manifest?.generators?.wesleyParleyVous ||
      !manifest?.generators?.wesleyCliRev ||
      !manifest?.schemas ||
      typeof manifest.schemas !== "object" ||
      !manifest?.typescript?.sha256 ||
      !manifest?.cli ||
      typeof manifest.cli !== "object" ||
      !manifest?.rust ||
      typeof manifest.rust !== "object" ||
      Array.isArray(manifest.rust)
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

  const cliSdl = readBytes(root, CLI_SDL);
  if (!cliSdl || sha256(cliSdl) !== manifest.cliSdl.sha256) {
    problems.push({
      code: "cli_sdl.stale",
      path: CLI_SDL,
      problem: `the CLI SDL does not match the manifest; ${REGEN}`,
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

  for (const key of ["wesley", "wesleyParleyVous", "wesleyCliRev"] as const) {
    if (manifest.generators[key] !== cfg[key]) {
      problems.push({
        code: "generator.stale",
        path: "package.json",
        problem: `config.${key} is ${cfg[key]} but files were generated with ${manifest.generators[key]}; ${REGEN}`,
      });
    }
  }

  problems.push(
    ...checkDirectoryFiles(
      root,
      SCHEMAS_DIR,
      manifest.schemas,
      (name) => name.endsWith(".schema.json"),
      "schema",
    ),
  );

  problems.push(
    ...checkDirectoryFiles(
      root,
      RUST_SCHEMAS_DIR,
      mirrorSchemaMap(manifest.schemas),
      (name) => name.endsWith(".schema.json"),
      "rust_schema",
    ),
  );

  problems.push(
    ...checkDirectoryFiles(root, CLI_DIR, manifest.cli, () => true, "cli"),
  );

  problems.push(
    ...checkDirectoryTree(root, RUST_DIR, manifest.rust, () => true, "rust"),
  );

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
  const cliSdl = readFileSync(join(root, CLI_SDL));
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
        "--build-arg",
        `WESLEY_CLI_REV=${generators.wesleyCliRev}`,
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
    const schemaFiles = filesIn(outSchemasDir, SCHEMAS_DIR, (n) =>
      n.endsWith(".schema.json"),
    );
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

    const outCliDir = join(outDir, "generated", "cli");
    const cliFiles = filesIn(outCliDir, CLI_DIR, () => true);
    if (cliFiles.length === 0) {
      throw new Error("generator produced no generated/cli/* files");
    }
    const cli: Record<string, Buffer> = {};
    for (const relPath of cliFiles) {
      const name = relPath.slice(CLI_DIR.length + 1);
      cli[relPath] = readFileSync(join(outCliDir, name));
    }

    const outRustDir = join(outDir, "rust");
    const rustScan = scanDirectoryTree(outRustDir, RUST_DIR, () => true);
    if (rustScan.files.length === 0) {
      throw new Error("generator produced no rust/** files");
    }
    const rust: Record<string, Buffer> = {};
    for (const relPath of rustScan.files) {
      const relInsideRust = relPath.slice(RUST_DIR.length + 1);
      rust[relPath] = readFileSync(join(outRustDir, relInsideRust));
    }

    return {
      sdl,
      cliSdl,
      dockerfile,
      generators,
      schemas,
      typescript,
      cli,
      rust,
    };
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

  for (const [dirRel, expectedMap, pred, prefix] of [
    [
      SCHEMAS_DIR,
      output.schemas,
      (n: string) => n.endsWith(".schema.json"),
      "schema",
    ],
    [
      RUST_SCHEMAS_DIR,
      mirrorSchemaBytes(output.schemas),
      (n: string) => n.endsWith(".schema.json"),
      "rust_schema",
    ],
    [CLI_DIR, output.cli, () => true, "cli"],
  ] as const) {
    const present = new Set(filesIn(join(root, dirRel), dirRel, pred));
    for (const [relPath, expectedBytes] of Object.entries(expectedMap)) {
      const actualBytes = readBytes(root, relPath);
      if (!actualBytes || !actualBytes.equals(expectedBytes)) {
        problems.push({
          code: `${prefix}.diff`,
          path: relPath,
          problem: `committed file differs from hermetic generation; ${REGEN}`,
        });
      }
      present.delete(relPath);
    }
    for (const extra of present) {
      problems.push({
        code: `${prefix}.extra`,
        path: extra,
        problem: `file exists on disk but is not produced by the SDL; ${REGEN}`,
      });
    }
  }

  const rustPresent = new Set(
    scanDirectoryTree(join(root, RUST_DIR), RUST_DIR, () => true).files,
  );
  for (const [relPath, expectedBytes] of Object.entries(output.rust)) {
    const actualBytes = readBytes(root, relPath);
    if (!actualBytes || !actualBytes.equals(expectedBytes)) {
      problems.push({
        code: "rust.diff",
        path: relPath,
        problem: `committed file differs from hermetic generation; ${REGEN}`,
      });
    }
    rustPresent.delete(relPath);
  }
  for (const extra of rustPresent) {
    problems.push({
      code: "rust.extra",
      path: extra,
      problem: `file exists on disk but is not produced by the SDL; ${REGEN}`,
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

function assertNoSymlinkPath(root: string, relPath: string): void {
  const parts = relPath.split("/").filter(Boolean);
  let cur = "";
  for (const part of parts) {
    cur = cur ? `${cur}/${part}` : part;
    if (isSymlink(root, cur)) {
      throw new Error(`refusing to write through symlink: ${cur}`);
    }
  }
}

export function writeGenerated(
  root: string,
  output: GeneratedOutput,
): Manifest {
  const manifest = buildManifest(output);

  const rustSchemas = mirrorSchemaBytes(output.schemas);
  const destinationDirs = [
    SCHEMAS_DIR,
    RUST_SCHEMAS_DIR,
    CLI_DIR,
    RUST_DIR,
    dirname(MESSAGES_TS),
    dirname(MANIFEST),
  ];
  for (const dirRel of destinationDirs) {
    assertNoSymlinkPath(root, dirRel);
  }
  const destinationFiles = [
    ...Object.keys(output.schemas),
    ...Object.keys(rustSchemas),
    ...Object.keys(output.cli),
    ...Object.keys(output.rust),
    MESSAGES_TS,
    MANIFEST,
  ];
  for (const relPath of destinationFiles) {
    assertNoSymlinkPath(root, relPath);
  }

  mkdirSync(join(root, SCHEMAS_DIR), { recursive: true });
  mkdirSync(join(root, RUST_SCHEMAS_DIR), { recursive: true });
  mkdirSync(join(root, CLI_DIR), { recursive: true });
  mkdirSync(join(root, RUST_DIR), { recursive: true });
  mkdirSync(dirname(join(root, MESSAGES_TS)), { recursive: true });

  for (const existing of filesIn(join(root, SCHEMAS_DIR), SCHEMAS_DIR, (n) =>
    n.endsWith(".schema.json"),
  )) {
    if (!(existing in output.schemas)) unlinkSync(join(root, existing));
  }
  for (const existing of filesIn(
    join(root, RUST_SCHEMAS_DIR),
    RUST_SCHEMAS_DIR,
    (n) => n.endsWith(".schema.json"),
  )) {
    if (!(existing in rustSchemas)) unlinkSync(join(root, existing));
  }
  for (const existing of filesIn(join(root, CLI_DIR), CLI_DIR, () => true)) {
    if (!(existing in output.cli)) unlinkSync(join(root, existing));
  }
  for (const existing of scanDirectoryTree(
    join(root, RUST_DIR),
    RUST_DIR,
    () => true,
  ).files) {
    if (!(existing in output.rust)) unlinkSync(join(root, existing));
  }

  for (const [relPath, bytes] of Object.entries(output.schemas)) {
    assertNoSymlinkPath(root, relPath);
    writeFileSync(join(root, relPath), bytes);
  }
  for (const [relPath, bytes] of Object.entries(rustSchemas)) {
    assertNoSymlinkPath(root, relPath);
    writeFileSync(join(root, relPath), bytes);
  }
  for (const [relPath, bytes] of Object.entries(output.cli)) {
    assertNoSymlinkPath(root, relPath);
    writeFileSync(join(root, relPath), bytes);
  }
  for (const [relPath, bytes] of Object.entries(output.rust)) {
    assertNoSymlinkPath(root, relPath);
    const dest = join(root, relPath);
    mkdirSync(dirname(dest), { recursive: true });
    writeFileSync(dest, bytes);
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
      `generate:check (hermetic, wesley ${output.generators.wesley}, wesley-parley-vous ${output.generators.wesleyParleyVous}, wesley-cli ${output.generators.wesleyCliRev.slice(0, 8)}): fresh`,
    );
    return 0;
  }

  const manifest = writeGenerated(root, output);
  const files = [
    ...Object.keys(manifest.schemas),
    ...Object.keys(mirrorSchemaMap(manifest.schemas)),
    MESSAGES_TS,
    ...Object.keys(manifest.cli),
    ...Object.keys(manifest.rust),
    MANIFEST,
  ];
  console.log(
    `generated ${files.length} files (wesley ${manifest.generators.wesley}, wesley-parley-vous ${manifest.generators.wesleyParleyVous}, wesley-cli ${manifest.generators.wesleyCliRev.slice(0, 8)}):`,
  );
  for (const f of files) console.log(`  ${f}`);
  return 0;
}

if (import.meta.main) {
  process.exit(main(process.argv.slice(2)));
}
