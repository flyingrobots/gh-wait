import { describe, expect, test } from "bun:test";
import { spawnSync } from "node:child_process";
import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";

const ROOT = resolve(import.meta.dir, "..");
const SCHEMA_PKG_DIR = join(ROOT, "packages/gh-wait-schema");

function runOrThrow(
  cmd: string,
  args: string[],
  cwd: string,
  env?: Record<string, string | undefined>,
): string {
  const res = spawnSync(cmd, args, {
    cwd,
    encoding: "utf8",
    env: env ?? process.env,
    timeout: 60_000,
  });
  if (res.status !== 0) {
    throw new Error(
      `${cmd} ${args.join(" ")} exited ${res.status}\nstdout:\n${res.stdout}\nstderr:\n${res.stderr}`,
    );
  }
  return res.stdout;
}

/** Recursively collects every advertised target path from package.json exports, main, and types. */
function collectAdvertisedTargets(pkg: {
  main?: unknown;
  types?: unknown;
  exports?: unknown;
}): string[] {
  const targets = new Set<string>();
  const visit = (value: unknown): void => {
    if (typeof value === "string") {
      targets.add(value);
      return;
    }
    if (Array.isArray(value)) {
      for (const item of value) visit(item);
      return;
    }
    if (value !== null && typeof value === "object") {
      for (const nested of Object.values(value)) visit(nested);
    }
  };
  visit(pkg.main);
  visit(pkg.types);
  visit(pkg.exports);
  return [...targets].sort();
}

function findMissingAdvertisedTargets(installedPkgDir: string): {
  witnessed: string[];
  missing: string[];
} {
  const pkg = JSON.parse(
    readFileSync(join(installedPkgDir, "package.json"), "utf8"),
  ) as {
    main?: unknown;
    types?: unknown;
    exports?: unknown;
  };
  const witnessed = collectAdvertisedTargets(pkg);
  const missing = witnessed.filter(
    (rel) => !existsSync(resolve(installedPkgDir, rel)),
  );
  return { witnessed, missing };
}

function installSchemaTarball(work: string): {
  consumerDir: string;
  installedPkgDir: string;
} {
  const tarballsDir = join(work, "tarballs");
  const consumerDir = join(work, "consumer");
  mkdirSync(tarballsDir, { recursive: true });
  mkdirSync(consumerDir, { recursive: true });

  const out = runOrThrow(
    "npm",
    ["pack", "--ignore-scripts", "--json", "--pack-destination", tarballsDir],
    SCHEMA_PKG_DIR,
  );
  const parsed = JSON.parse(out) as [{ filename: string }];
  const schemaTgz = join(tarballsDir, parsed[0]!.filename);

  writeFileSync(
    join(consumerDir, "package.json"),
    JSON.stringify({
      name: "isolated-schema-consumer",
      private: true,
      type: "module",
    }) + "\n",
    "utf8",
  );

  runOrThrow(
    "npm",
    ["install", "--omit=dev", "--no-audit", "--no-fund", schemaTgz],
    consumerDir,
  );

  return {
    consumerDir,
    installedPkgDir: join(
      consumerDir,
      "node_modules/@flyingrobots/gh-wait-schema",
    ),
  };
}

const RUNTIME_CHECK_SCRIPT = `
import assert from "node:assert/strict";
import * as pkg from "@flyingrobots/gh-wait-schema";
import snapshotJson from "@flyingrobots/gh-wait-schema/snapshot.schema.json" with { type: "json" };

assert.deepEqual(pkg.SNAPSHOT_SCHEMA_REF, { id: "gh-wait.snapshot", version: "1.1.0" });
assert.equal(pkg.snapshotSchema.$id, snapshotJson.$id);
const entry = pkg.resultSchemas.find(
  (r) => r.id === pkg.SNAPSHOT_SCHEMA_REF.id && r.version === pkg.SNAPSHOT_SCHEMA_REF.version,
);
assert.deepEqual(entry?.schema, snapshotJson);

const runParsed = pkg.parseCli(["run", "https://github.com/example/widgets/actions/runs/1"]);
assert.equal(runParsed.ok, true);
assert.equal(runParsed.value.kind, "command");
assert.equal(runParsed.value.invocation.command, "run");

const commitParsed = pkg.parseCli(["commit", "example/widgets", "--sha", "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"]);
assert.equal(commitParsed.ok, true);
assert.equal(commitParsed.value.kind, "command");
assert.equal(commitParsed.value.invocation.command, "commit");

const tagParsed = pkg.parseCli(["tag", "example/widgets", "v0.1.0"]);
assert.equal(tagParsed.ok, true);
assert.equal(tagParsed.value.kind, "command");
assert.equal(tagParsed.value.invocation.command, "tag");

console.log(JSON.stringify({
  schemaId: snapshotJson.$id,
  commands: Object.keys(pkg.commandArgSchemas).sort(),
}));
`;

describe("isolated @flyingrobots/gh-wait-schema npm tarball contract (#53)", () => {
  test("every advertised runtime target is present and resolves under both Node and Bun without workspace links", () => {
    const work = mkdtempSync(join(tmpdir(), "gh-wait-schema-isolated-"));
    try {
      const { consumerDir, installedPkgDir } = installSchemaTarball(work);
      writeFileSync(
        join(consumerDir, "verify.mjs"),
        RUNTIME_CHECK_SCRIPT,
        "utf8",
      );

      const { witnessed, missing } =
        findMissingAdvertisedTargets(installedPkgDir);
      expect(witnessed.length).toBeGreaterThanOrEqual(3);
      expect(missing).toEqual([]);

      const expected = {
        schemaId:
          "https://flyingrobots.dev/parley-vous/schemas/gh-wait.snapshot/1.1.0",
        commands: ["checks", "commit", "review", "run", "tag", "view"],
      };

      const nodeOut = runOrThrow("node", ["verify.mjs"], consumerDir);
      expect(JSON.parse(nodeOut)).toEqual(expected);

      const bunOut = runOrThrow("bun", ["verify.mjs"], consumerDir);
      expect(JSON.parse(bunOut)).toEqual(expected);
    } finally {
      rmSync(work, { recursive: true, force: true });
    }
  }, 60_000);

  test("negative control: removing an advertised runtime target is caught by target audit and fails runtime resolution", () => {
    const work = mkdtempSync(join(tmpdir(), "gh-wait-schema-negative-"));
    try {
      const { consumerDir, installedPkgDir } = installSchemaTarball(work);
      writeFileSync(
        join(consumerDir, "verify.mjs"),
        RUNTIME_CHECK_SCRIPT,
        "utf8",
      );

      const removedTarget = "./dist/index.js";
      rmSync(resolve(installedPkgDir, removedTarget));

      const { missing } = findMissingAdvertisedTargets(installedPkgDir);
      expect(missing).toContain(removedTarget);

      const nodeRes = spawnSync("node", ["verify.mjs"], {
        cwd: consumerDir,
        encoding: "utf8",
      });
      expect(nodeRes.status).not.toBe(0);

      const bunRes = spawnSync("bun", ["verify.mjs"], {
        cwd: consumerDir,
        encoding: "utf8",
      });
      expect(bunRes.status).not.toBe(0);
    } finally {
      rmSync(work, { recursive: true, force: true });
    }
  }, 60_000);
});
