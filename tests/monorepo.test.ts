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
  CARGO_LOCK,
  CARGO_MANIFEST,
  checkLockstep,
  CLI_SDL,
  setLockstep,
} from "../scripts/versions.ts";

const ROOT = resolve(import.meta.dir, "..");

function copyWorkspaceManifests(): string {
  const dir = mkdtempSync(join(tmpdir(), "gh-wait-versions-test-"));
  for (const rel of ["package.json", CARGO_MANIFEST, CARGO_LOCK, CLI_SDL]) {
    const dest = join(dir, rel);
    mkdirSync(dirname(dest), { recursive: true });
    cpSync(join(ROOT, rel), dest);
  }
  return dir;
}

describe("Cargo workspace lock-step versioning", () => {
  test("all workspace manifests and internal crate dependencies are locked together", () => {
    expect(checkLockstep(ROOT)).toEqual([]);
  });

  test("setLockstep updates Cargo.toml, Cargo.lock, spec/gh-wait-cli.graphql, and package.json together and checkLockstep catches drift", () => {
    const dir = copyWorkspaceManifests();
    try {
      const updated = setLockstep(dir, "0.9.0");
      expect(updated).toEqual([
        CARGO_MANIFEST,
        CARGO_LOCK,
        CLI_SDL,
        "package.json",
      ]);
      expect(checkLockstep(dir)).toEqual([]);

      const cargoPath = join(dir, CARGO_MANIFEST);
      const driftedDep = readFileSync(cargoPath, "utf8").replace(
        'gh-wait-schema = { version = "0.9.0"',
        'gh-wait-schema = { version = "0.1.0"',
      );
      writeFileSync(cargoPath, driftedDep, "utf8");
      const depProblems = checkLockstep(dir);
      expect(depProblems.length).toBe(1);
      expect(depProblems[0]?.path).toBe(CARGO_MANIFEST);
      expect(depProblems[0]?.problem).toContain("gh-wait-schema");
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });

  test("checkLockstep catches drift in Cargo.lock, spec/gh-wait-cli.graphql, and package.json", () => {
    const dir = copyWorkspaceManifests();
    try {
      setLockstep(dir, "0.9.0");
      expect(checkLockstep(dir)).toEqual([]);

      const lockPath = join(dir, CARGO_LOCK);
      const lock = readFileSync(lockPath, "utf8");
      expect(lock).toContain('name = "gh-wait-domain"\nversion = "0.9.0"');
      writeFileSync(
        lockPath,
        lock.replace(
          'name = "gh-wait-domain"\nversion = "0.9.0"',
          'name = "gh-wait-domain"\nversion = "0.1.0"',
        ),
        "utf8",
      );

      const sdlPath = join(dir, CLI_SDL);
      writeFileSync(
        sdlPath,
        readFileSync(sdlPath, "utf8").replace(
          'version: "0.9.0"',
          'version: "0.1.0"',
        ),
        "utf8",
      );

      const pkgPath = join(dir, "package.json");
      const pkg = JSON.parse(readFileSync(pkgPath, "utf8")) as {
        version: string;
      };
      pkg.version = "0.9.1";
      writeFileSync(pkgPath, JSON.stringify(pkg, null, 2) + "\n", "utf8");

      const problems = checkLockstep(dir);
      expect(problems.map((p) => p.path).sort()).toEqual([
        CARGO_LOCK,
        "package.json",
        CLI_SDL,
      ]);
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });

  test("setLockstep updates single-quoted TOML version assignments in Cargo.toml", () => {
    const dir = copyWorkspaceManifests();
    try {
      setLockstep(dir, "0.1.0");
      const cargoPath = join(dir, CARGO_MANIFEST);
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

  test("checkLockstep and setLockstep handle quoted parentheses in @cliTool arguments regardless of order", () => {
    for (const directive of [
      `@cliTool(name: "gh-wait", intent: "Wait (checks) \\"quoted\\"", version: "0.2.0")`,
      `@cliTool(name: "gh-wait", version: "0.2.0", intent: "Wait (checks) \\"quoted\\"")`,
    ]) {
      const dir = copyWorkspaceManifests();
      try {
        setLockstep(dir, "0.2.0");
        const sdlPath = join(dir, CLI_SDL);
        writeFileSync(
          sdlPath,
          `schema ${directive} { query: Query }\n`,
          "utf8",
        );
        expect(checkLockstep(dir)).toEqual([]);

        setLockstep(dir, "0.9.0");
        expect(checkLockstep(dir)).toEqual([]);
        expect(readFileSync(sdlPath, "utf8")).toContain('version: "0.9.0"');
      } finally {
        rmSync(dir, { recursive: true, force: true });
      }
    }
  });

  test("root dev package.json stays private", () => {
    const rootPkg = JSON.parse(
      readFileSync(join(ROOT, "package.json"), "utf8"),
    ) as { private?: boolean };
    expect(rootPkg.private).toBe(true);
  });
});
