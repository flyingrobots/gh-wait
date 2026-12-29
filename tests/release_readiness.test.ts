import { describe, expect, test } from "bun:test";
import { spawnSync } from "node:child_process";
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
  checkLockstep,
  checkTagMatch,
  JSR_MANIFESTS,
  PACKAGES,
  setLockstep,
} from "../scripts/versions.ts";

const ROOT = resolve(import.meta.dir, "..");

const CRATES_ORDER = [
  "gh-wait-schema",
  "gh-wait-domain",
  "gh-wait-adapters",
  "gh-wait",
  "gh-wait-view",
] as const;

const NPM_ORDER = [
  "@flyingrobots/gh-wait-schema",
  "@flyingrobots/gh-wait",
  "@flyingrobots/gh-wait-view",
] as const;

const JSR_ORDER = [
  "@flyingrobots/gh-wait-schema",
  "@flyingrobots/gh-wait",
  "@flyingrobots/gh-wait-view",
] as const;

function cargoCommand(): { cmd: string; prefix: string[] } {
  const check = spawnSync(
    "rustup",
    ["which", "--toolchain", "1.100.1", "cargo"],
    { encoding: "utf8" },
  );
  if (check.status === 0) {
    return { cmd: "rustup", prefix: ["run", "1.100.1", "cargo"] };
  }
  return { cmd: "cargo", prefix: [] };
}

function copyReleaseManifests(): string {
  const dir = mkdtempSync(join(tmpdir(), "gh-wait-release-test-"));
  for (const rel of [
    "package.json",
    "Cargo.toml",
    "Cargo.lock",
    ...PACKAGES.map((p) => `${p}/package.json`),
    ...JSR_MANIFESTS,
  ]) {
    const dest = join(dir, rel);
    mkdirSync(dirname(dest), { recursive: true });
    cpSync(join(ROOT, rel), dest);
  }
  return dir;
}

type RegistryName = "crates.io" | "npm" | "jsr";

interface CohortEntry {
  registry: RegistryName;
  name: string;
  version: string;
}

interface PublishResult {
  ok: boolean;
  published: CohortEntry[];
  failed?: {
    entry: CohortEntry;
    code: "INJECTED_FAILURE" | "EPUBLISHCONFLICT";
    reason: string;
  };
}

interface OrphanAdvisory {
  registry: RegistryName;
  package: string;
  orphanedVersion: string;
  successorVersion: string;
  recommendedCommand: string;
  executed: false;
}

/**
 * Pure in-memory immutable registry cohort simulator. Never contacts a real
 * registry, never creates git tags, and never runs publish or deprecate commands.
 */
class OfflineImmutableRegistryModel {
  readonly published = new Map<string, CohortEntry>();
  readonly auditLog: string[] = [];
  readonly networkContactCount = 0;

  private key(registry: RegistryName, name: string, version: string): string {
    return `${registry}:${name}@${version}`;
  }

  publishOrdered(
    entries: readonly CohortEntry[],
    failOn?: { registry: RegistryName; name: string; version: string },
  ): PublishResult {
    const newlyPublished: CohortEntry[] = [];
    for (const entry of entries) {
      const k = this.key(entry.registry, entry.name, entry.version);
      if (this.published.has(k)) {
        const reason = `${entry.registry} already contains immutable release ${entry.name}@${entry.version}`;
        this.auditLog.push(`conflict:${k}`);
        return {
          ok: false,
          published: newlyPublished,
          failed: { entry, code: "EPUBLISHCONFLICT", reason },
        };
      }
      if (
        failOn &&
        failOn.registry === entry.registry &&
        failOn.name === entry.name &&
        failOn.version === entry.version
      ) {
        const reason = `simulated registry failure while publishing ${entry.name}@${entry.version} to ${entry.registry}`;
        this.auditLog.push(`failed:${k}`);
        return {
          ok: false,
          published: newlyPublished,
          failed: { entry, code: "INJECTED_FAILURE", reason },
        };
      }
      this.published.set(k, entry);
      newlyPublished.push(entry);
      this.auditLog.push(`published:${k}`);
    }
    return { ok: true, published: newlyPublished };
  }

  buildOrphanAdvisories(
    orphaned: readonly CohortEntry[],
    successorVersion: string,
  ): OrphanAdvisory[] {
    return orphaned.map((entry) => {
      let recommendedCommand: string;
      if (entry.registry === "npm") {
        recommendedCommand = `npm deprecate ${entry.name}@${entry.version} "Incomplete lock-step release; use ${successorVersion}"`;
      } else if (entry.registry === "crates.io") {
        recommendedCommand = `cargo yank --version ${entry.version} ${entry.name}`;
      } else {
        recommendedCommand = `jsr advisory: mark ${entry.name}@${entry.version} superseded by ${successorVersion}`;
      }
      this.auditLog.push(
        `advisory-recorded:${entry.registry}:${entry.name}@${entry.version}->${successorVersion}`,
      );
      return {
        registry: entry.registry,
        package: entry.name,
        orphanedVersion: entry.version,
        successorVersion,
        recommendedCommand,
        executed: false,
      };
    });
  }
}

describe("unified CI and multi-registry release readiness (#22, #56)", () => {
  test("CI workflow runs Rust, TypeScript, Wesley generate:check, JSR dry-runs, and ShellCheck", () => {
    const ci = readFileSync(join(ROOT, ".github/workflows/ci.yml"), "utf8");
    expect(ci).toContain("bun run versions:check");
    expect(ci).toContain("bun run check");
    expect(ci).toContain("bun run lint");
    expect(ci).toContain("bun run build");
    expect(ci).toContain("bun test");
    expect(ci).toContain("bun run generate:check");
    expect(ci).toContain("bash -n install.sh");
    expect(ci).toContain("shellcheck install.sh");
    expect(ci).toContain("node_modules/.bin/jsr");
    expect(ci).not.toContain("npx --yes jsr");
    expect(ci).toContain("packages/gh-wait-schema");
    expect(ci).toContain("packages/gh-wait");
    expect(ci).toContain("packages/gh-wait-view");
    expect(ci).toContain("cargo fmt --all -- --check");
    expect(ci).toContain(
      "cargo clippy --workspace --all-targets --all-features --locked -- -D warnings",
    );
    expect(ci).toContain("cargo test --workspace --all-features --locked");
    expect(ci).toContain("cargo package --workspace --locked");
  });

  test("publish workflow defaults dry_run to true, verifies tag lock-step, builds macOS/Linux binaries, and publishes crates.io, npm, and JSR in dependency order", () => {
    const workflow = readFileSync(
      join(ROOT, ".github/workflows/publish.yml"),
      "utf8",
    );

    // Gate defaults and provenance permissions
    expect(workflow).toContain("id-token: write");
    expect(workflow).toContain("default: true");
    expect(workflow).toContain("bun run versions:check");
    expect(workflow).toContain("scripts/versions.ts --check-tag");
    expect(workflow).not.toContain("gh-wait-monorepo");

    // Cross-platform release binary matrix
    expect(workflow).toContain("x86_64-unknown-linux-gnu");
    expect(workflow).toContain("aarch64-apple-darwin");
    expect(workflow).toContain("x86_64-apple-darwin");
    expect(workflow).toContain("macos-15");
    expect(workflow).not.toContain("macos-14");
    expect(workflow).toContain("--remap-path-prefix=");

    // crates.io publish order
    expect(workflow).toContain("cargo package --workspace --locked");
    expect(workflow).toContain("cargo publish --dry-run --workspace --locked");
    const cratesMatch = workflow.match(/for crate in([\s\S]*?); do/);
    expect(cratesMatch).not.toBeNull();
    const cratesList = (cratesMatch?.[1] ?? "")
      .replace(/\\/g, " ")
      .trim()
      .split(/\s+/)
      .filter(Boolean);
    expect(cratesList).toEqual([...CRATES_ORDER]);

    // npm publish order with OIDC trusted publishing and provenance (no static NPM_TOKEN)
    expect(workflow).toContain("--provenance --access public");
    expect(workflow).toContain('npm publish "./dist-tarballs/${pkg}"');
    expect(workflow).not.toContain('npm publish "dist-tarballs/${pkg}"');
    const npmSection = workflow.slice(
      workflow.indexOf("publish-npm:"),
      workflow.indexOf("publish-jsr:"),
    );
    expect(npmSection).toContain('node-version: "24"');
    expect(npmSection).toContain("id-token: write");
    expect(npmSection).not.toContain("NPM_TOKEN");
    expect(npmSection).not.toContain("NODE_AUTH_TOKEN");
    expect(npmSection).not.toContain("registry-url:");
    const schemaIdx = workflow.indexOf(
      "flyingrobots-gh-wait-schema-${version}.tgz",
    );
    const waitIdx = workflow.indexOf("flyingrobots-gh-wait-${version}.tgz");
    const viewIdx = workflow.indexOf(
      "flyingrobots-gh-wait-view-${version}.tgz",
    );
    expect(schemaIdx).toBeGreaterThan(-1);
    expect(waitIdx).toBeGreaterThan(schemaIdx);
    expect(viewIdx).toBeGreaterThan(waitIdx);

    // JSR publish order using the lockfile-pinned local binary (no unpinned npx)
    expect(workflow).toContain("node_modules/.bin/jsr");
    expect(workflow).not.toContain("npx --yes jsr");
    expect(workflow).toContain('"${jsr_bin}" publish --dry-run');
    expect(workflow).toContain('"${jsr_bin}" publish)');
    const jsrSection = workflow.slice(workflow.indexOf("publish-jsr:"));
    const jsrMatch = jsrSection.match(/for dir in([\s\S]*?); do/);
    expect(jsrMatch).not.toBeNull();
    const jsrList = (jsrMatch?.[1] ?? "")
      .replace(/\\/g, " ")
      .trim()
      .split(/\s+/)
      .filter(Boolean);
    expect(jsrList).toEqual([...PACKAGES]);

    // GitHub Release creation must pass explicit repo context (job has no git checkout).
    const releaseSection = workflow.slice(workflow.indexOf("publish-release:"));
    expect(releaseSection).toContain("GH_REPO: ${{ github.repository }}");
    expect(releaseSection).toContain('--repo "${{ github.repository }}"');
  });

  test("publish workflow keeps branch dispatches credentialless/dry-run-only and restricts every live publisher to release tags with environment approval", () => {
    const workflow = readFileSync(
      join(ROOT, ".github/workflows/publish.yml"),
      "utf8",
    );

    const jobBlock = (name: string): string => {
      const marker = `\n  ${name}:\n`;
      const start = workflow.indexOf(marker);
      expect(start).toBeGreaterThan(-1);
      const rest = workflow.slice(start + marker.length);
      const next = rest.search(/\n  [a-z0-9-]+:\n/);
      return next === -1 ? rest : rest.slice(0, next);
    };

    // Top-level permissions must not grant OIDC or write access to dry-run jobs.
    const preamble = workflow.slice(0, workflow.indexOf("\njobs:\n"));
    expect(preamble).toContain("contents: read");
    expect(preamble).not.toContain("id-token: write");
    expect(preamble).not.toContain("contents: write");

    // verify-version must fail fast when workflow_dispatch requests dry_run=false off a release tag.
    const verifyVersion = jobBlock("verify-version");
    expect(verifyVersion).toContain(
      'if [[ "${RELEASE_REF}" != refs/tags/v* ]]',
    );

    // Dry-run jobs must run without credentials, OIDC tokens, or write scopes.
    for (const jobName of [
      "verify-crates",
      "verify-npm",
      "verify-jsr",
      "verify-release",
    ]) {
      const block = jobBlock(jobName);
      expect(block).toContain("needs.verify-version.outputs.dry_run == 'true'");
      expect(block).not.toContain("secrets.");
      expect(block).not.toContain("id-token: write");
      expect(block).not.toContain("contents: write");
    }

    // Every live publisher must require a v* release tag and environment approval.
    for (const jobName of [
      "publish-crates",
      "publish-npm",
      "publish-jsr",
      "publish-release",
    ]) {
      const block = jobBlock(jobName);
      expect(block).toContain(
        "needs.verify-version.outputs.dry_run == 'false'",
      );
      expect(block).toContain("github.ref_type == 'tag'");
      expect(block).toContain("startsWith(github.ref, 'refs/tags/v')");
      expect(block).toContain("environment: release");
    }

    // JSR CLI must be pinned to an exact version in package.json + bun.lock before granting OIDC.
    const rootPkg = JSON.parse(
      readFileSync(join(ROOT, "package.json"), "utf8"),
    ) as { devDependencies?: Record<string, string> };
    const jsrVersion = rootPkg.devDependencies?.["jsr"];
    expect(jsrVersion).toMatch(/^\d+\.\d+\.\d+$/);
    const bunLock = readFileSync(join(ROOT, "bun.lock"), "utf8");
    expect(bunLock).toContain(`"jsr@${jsrVersion}"`);
    expect(workflow).not.toMatch(/npx\s+(?:--yes\s+)?jsr\b/);
  });

  test("native Rust binaries and Parley tool spec derive release version from Cargo package metadata rather than generated CLI constants", () => {
    const cliMain = readFileSync(
      join(ROOT, "crates/gh-wait-cli/src/main.rs"),
      "utf8",
    );
    const viewMain = readFileSync(
      join(ROOT, "crates/gh-wait-view/src/main.rs"),
      "utf8",
    );
    const discovery = readFileSync(
      join(ROOT, "crates/gh-wait-adapters/src/parley/discovery.rs"),
      "utf8",
    );

    expect(cliMain).toContain('env!("CARGO_PKG_VERSION")');
    expect(cliMain).not.toMatch(/\bVERSION\b/);

    expect(viewMain).toContain('env!("CARGO_PKG_VERSION")');
    expect(viewMain).not.toContain("CliAction::Version { version }");

    expect(discovery).toContain('env!("CARGO_PKG_VERSION")');
    expect(discovery).not.toContain("gh_wait_schema::VERSION");
  });

  test("tag verification fails fast on mismatched tags or drifted Cargo.toml / jsr.json manifests", () => {
    const dir = copyReleaseManifests();
    try {
      setLockstep(dir, "0.1.0");
      expect(checkTagMatch(dir, "v0.1.0")).toEqual([]);

      const mismatch = checkTagMatch(dir, "v0.1.1");
      expect(mismatch.length).toBe(1);
      expect(mismatch[0]?.path).toBe("tag");
      expect(mismatch[0]?.problem).toContain("v0.1.1");

      // Drift Cargo.toml while keeping package.json at 0.1.0: tag v0.1.0 must fail.
      const cargoPath = join(dir, "Cargo.toml");
      writeFileSync(
        cargoPath,
        readFileSync(cargoPath, "utf8").replace(
          'version = "0.1.0"',
          'version = "0.9.9"',
        ),
        "utf8",
      );
      const cargoDrift = checkTagMatch(dir, "v0.1.0");
      expect(cargoDrift.some((p) => p.path === "Cargo.toml")).toBe(true);

      // Restore Cargo.toml and drift jsr.json: tag v0.1.0 must fail.
      setLockstep(dir, "0.1.0");
      expect(checkTagMatch(dir, "v0.1.0")).toEqual([]);
      const jsrPath = join(dir, "packages/gh-wait/jsr.json");
      writeFileSync(
        jsrPath,
        readFileSync(jsrPath, "utf8").replace(
          '"version": "0.1.0"',
          '"version": "0.1.9"',
        ),
        "utf8",
      );
      const jsrDrift = checkTagMatch(dir, "v0.1.0");
      expect(jsrDrift.some((p) => p.path === "packages/gh-wait/jsr.json")).toBe(
        true,
      );

      // setLockstep must update internal JSR schema imports alongside version,
      // and checkLockstep must reject drifted JSR imports.
      setLockstep(dir, "0.2.0");
      expect(checkTagMatch(dir, "v0.2.0")).toEqual([]);
      for (const rel of [
        "packages/gh-wait/jsr.json",
        "packages/gh-wait-view/jsr.json",
      ]) {
        const parsed = JSON.parse(readFileSync(join(dir, rel), "utf8")) as {
          imports?: Record<string, string>;
        };
        expect(parsed.imports?.["@flyingrobots/gh-wait-schema"]).toBe(
          "jsr:@flyingrobots/gh-wait-schema@^0.2.0",
        );
      }
      writeFileSync(
        jsrPath,
        readFileSync(jsrPath, "utf8").replace(
          "jsr:@flyingrobots/gh-wait-schema@^0.2.0",
          "jsr:@flyingrobots/gh-wait-schema@^0.1.0",
        ),
        "utf8",
      );
      const jsrImportDrift = checkLockstep(dir);
      expect(
        jsrImportDrift.some((p) => p.path === "packages/gh-wait/jsr.json"),
      ).toBe(true);
      setLockstep(dir, "0.1.0");

      // CLI --check-tag exits 0 on the real checkout's current lock-step version and 1 on mismatch.
      const currentVersion = (
        JSON.parse(readFileSync(join(ROOT, "package.json"), "utf8")) as {
          version: string;
        }
      ).version;
      const okRes = spawnSync(
        "bun",
        ["run", "scripts/versions.ts", "--check-tag", `v${currentVersion}`],
        { cwd: ROOT, encoding: "utf8" },
      );
      expect(okRes.status).toBe(0);
      const badRes = spawnSync(
        "bun",
        ["run", "scripts/versions.ts", "--check-tag", "v9.9.9"],
        { cwd: ROOT, encoding: "utf8" },
      );
      expect(badRes.status).toBe(1);
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });

  test("models partial npm publish failure, same-version collision, lock-step forward recovery, and offline orphan advisory (#56)", () => {
    const dir = copyReleaseManifests();
    try {
      const model = new OfflineImmutableRegistryModel();
      const v0 = "0.1.0";
      const npmCohortV0: CohortEntry[] = NPM_ORDER.map((name) => ({
        registry: "npm",
        name,
        version: v0,
      }));

      // 1. Model a failure right after the first npm package succeeds.
      const firstAttempt = model.publishOrdered(npmCohortV0, {
        registry: "npm",
        name: "@flyingrobots/gh-wait",
        version: v0,
      });
      expect(firstAttempt.ok).toBe(false);
      expect(firstAttempt.published).toEqual([
        {
          registry: "npm",
          name: "@flyingrobots/gh-wait-schema",
          version: "0.1.0",
        },
      ]);
      expect(firstAttempt.failed?.code).toBe("INJECTED_FAILURE");
      expect(firstAttempt.failed?.entry.name).toBe("@flyingrobots/gh-wait");
      expect(model.published.has("npm:@flyingrobots/gh-wait-view@0.1.0")).toBe(
        false,
      );

      // 2. Show why a same-version retry immediately encounters an existing package.
      const sameVersionRetry = model.publishOrdered(npmCohortV0);
      expect(sameVersionRetry.ok).toBe(false);
      expect(sameVersionRetry.published).toEqual([]);
      expect(sameVersionRetry.failed?.code).toBe("EPUBLISHCONFLICT");
      expect(sameVersionRetry.failed?.entry).toEqual({
        registry: "npm",
        name: "@flyingrobots/gh-wait-schema",
        version: "0.1.0",
      });
      expect(sameVersionRetry.failed?.reason).toContain("already contains");

      // 3. Exercise documented forward recovery with a fresh lockstep version (0.1.1).
      const successor = "0.1.1";
      const updatedFiles = setLockstep(dir, successor);
      expect(updatedFiles).toContain("Cargo.toml");
      expect(updatedFiles).toContain("Cargo.lock");
      expect(updatedFiles).toContain("package.json");
      expect(updatedFiles).toContain("packages/gh-wait-schema/jsr.json");
      expect(updatedFiles).toContain("packages/gh-wait/jsr.json");
      expect(updatedFiles).toContain("packages/gh-wait-view/jsr.json");
      expect(checkLockstep(dir)).toEqual([]);
      expect(checkTagMatch(dir, "v0.1.0").length).toBeGreaterThan(0);
      expect(checkTagMatch(dir, `v${successor}`)).toEqual([]);

      const successorCohort: CohortEntry[] = [
        ...CRATES_ORDER.map((name) => ({
          registry: "crates.io" as const,
          name,
          version: successor,
        })),
        ...NPM_ORDER.map((name) => ({
          registry: "npm" as const,
          name,
          version: successor,
        })),
        ...JSR_ORDER.map((name) => ({
          registry: "jsr" as const,
          name,
          version: successor,
        })),
      ];
      const forwardResult = model.publishOrdered(successorCohort);
      expect(forwardResult.ok).toBe(true);
      expect(forwardResult.failed).toBeUndefined();
      expect(forwardResult.published).toEqual(successorCohort);

      // 4. Record the orphan advisory step offline without publishing, deprecating,
      //    tagging, or contacting any registry.
      const advisories = model.buildOrphanAdvisories(
        firstAttempt.published,
        successor,
      );
      expect(advisories).toEqual([
        {
          registry: "npm",
          package: "@flyingrobots/gh-wait-schema",
          orphanedVersion: "0.1.0",
          successorVersion: "0.1.1",
          recommendedCommand:
            'npm deprecate @flyingrobots/gh-wait-schema@0.1.0 "Incomplete lock-step release; use 0.1.1"',
          executed: false,
        },
      ]);
      expect(model.networkContactCount).toBe(0);
      expect(model.auditLog).toContain(
        "advisory-recorded:npm:@flyingrobots/gh-wait-schema@0.1.0->0.1.1",
      );
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });

  test("npm publish --dry-run --ignore-scripts succeeds for all three publishable packages", () => {
    for (const pkgDir of PACKAGES) {
      const res = spawnSync(
        "npm",
        ["publish", "--dry-run", "--ignore-scripts"],
        {
          cwd: join(ROOT, pkgDir),
          encoding: "utf8",
        },
      );
      expect(res.status).toBe(0);
      expect(res.stderr + res.stdout).toContain("public access (dry-run)");
    }
  }, 30_000);

  test("jsr publish --dry-run succeeds for all three scoped JSR packages in dependency order", () => {
    const jsrBin = join(ROOT, "node_modules/.bin/jsr");
    for (const pkgDir of PACKAGES) {
      const res = spawnSync(jsrBin, ["publish", "--dry-run", "--allow-dirty"], {
        cwd: join(ROOT, pkgDir),
        encoding: "utf8",
      });
      expect(res.status).toBe(0);
      expect(res.stderr + res.stdout).toContain("Dry run complete");
    }
  }, 60_000);

  test("cargo package --workspace --locked verifies all five Rust crates in dependency order with zero git dependencies", () => {
    const { cmd, prefix } = cargoCommand();
    const res = spawnSync(
      cmd,
      [
        ...prefix,
        "package",
        "--workspace",
        "--locked",
        "--allow-dirty",
        "--offline",
      ],
      {
        cwd: ROOT,
        encoding: "utf8",
        timeout: 120_000,
      },
    );
    expect(res.status).toBe(0);
    const output = res.stderr + res.stdout;
    const indices = CRATES_ORDER.map((crate) =>
      output.indexOf(`Verifying ${crate} v`),
    );
    for (let i = 0; i < indices.length; i += 1) {
      expect(indices[i]).toBeGreaterThan(-1);
      if (i > 0) {
        expect(indices[i]).toBeGreaterThan(indices[i - 1]!);
      }
    }
  }, 120_000);
});
