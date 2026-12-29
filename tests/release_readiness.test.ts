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
  CARGO_LOCK,
  CARGO_MANIFEST,
  checkLockstep,
  checkTagMatch,
  CLI_SDL,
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
  for (const rel of ["package.json", CARGO_MANIFEST, CARGO_LOCK, CLI_SDL]) {
    const dest = join(dir, rel);
    mkdirSync(dirname(dest), { recursive: true });
    cpSync(join(ROOT, rel), dest);
  }
  return dir;
}

interface CrateEntry {
  name: string;
  version: string;
}

interface PublishResult {
  ok: boolean;
  published: CrateEntry[];
  failed?: {
    entry: CrateEntry;
    code: "INJECTED_FAILURE" | "EPUBLISHCONFLICT";
    reason: string;
  };
}

interface OrphanAdvisory {
  crate: string;
  orphanedVersion: string;
  successorVersion: string;
  recommendedCommand: string;
  executed: false;
}

/**
 * Pure in-memory immutable crates.io cohort simulator. Never contacts a real
 * registry, never creates git tags, and never runs publish or yank commands.
 */
class OfflineImmutableCratesModel {
  readonly published = new Map<string, CrateEntry>();
  readonly auditLog: string[] = [];
  readonly networkContactCount = 0;

  private key(name: string, version: string): string {
    return `crates.io:${name}@${version}`;
  }

  publishOrdered(
    entries: readonly CrateEntry[],
    failOn?: { name: string; version: string },
  ): PublishResult {
    const newlyPublished: CrateEntry[] = [];
    for (const entry of entries) {
      const k = this.key(entry.name, entry.version);
      if (this.published.has(k)) {
        const reason = `crates.io already contains immutable release ${entry.name}@${entry.version}`;
        this.auditLog.push(`conflict:${k}`);
        return {
          ok: false,
          published: newlyPublished,
          failed: { entry, code: "EPUBLISHCONFLICT", reason },
        };
      }
      if (
        failOn &&
        failOn.name === entry.name &&
        failOn.version === entry.version
      ) {
        const reason = `simulated registry failure while publishing ${entry.name}@${entry.version} to crates.io`;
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
    orphaned: readonly CrateEntry[],
    successorVersion: string,
  ): OrphanAdvisory[] {
    return orphaned.map((entry) => {
      const recommendedCommand = `cargo yank --version ${entry.version} ${entry.name}`;
      this.auditLog.push(
        `advisory-recorded:crates.io:${entry.name}@${entry.version}->${successorVersion}`,
      );
      return {
        crate: entry.name,
        orphanedVersion: entry.version,
        successorVersion,
        recommendedCommand,
        executed: false,
      };
    });
  }
}

describe("unified CI and crates.io + GitHub Releases readiness (#22, #56)", () => {
  test("CI workflow runs Rust, dev tooling checks, Wesley generate:check, and ShellCheck without npm/JSR publishing", () => {
    const ci = readFileSync(join(ROOT, ".github/workflows/ci.yml"), "utf8");
    expect(ci).toContain("bun run versions:check");
    expect(ci).toContain("bun run check");
    expect(ci).toContain("bun run lint");
    expect(ci).toContain("bun test");
    expect(ci).toContain("bun run generate:check");
    expect(ci).toContain("bash -n install.sh");
    expect(ci).toContain("shellcheck install.sh");
    expect(ci).not.toContain("jsr");
    expect(ci).not.toContain("packages/gh-wait");
    expect(ci).toContain("cargo fmt --all -- --check");
    expect(ci).toContain(
      "cargo clippy --workspace --all-targets --all-features --locked -- -D warnings",
    );
    expect(ci).toContain("cargo test --workspace --all-features --locked");
    expect(ci).toContain("cargo package --workspace --locked");
  });

  test("publish workflow defaults dry_run to true, builds macOS/Linux binaries on macos-15, and publishes crates.io via OIDC in dependency order", () => {
    const workflow = readFileSync(
      join(ROOT, ".github/workflows/publish.yml"),
      "utf8",
    );

    // Gate defaults and crates.io OIDC authentication
    expect(workflow).toContain("id-token: write");
    expect(workflow).toContain("default: true");
    expect(workflow).toContain("bun run versions:check");
    expect(workflow).toContain("scripts/versions.ts --check-tag");
    expect(workflow).toContain("rust-lang/crates-io-auth-action@");
    expect(workflow).not.toContain("publish-npm:");
    expect(workflow).not.toContain("publish-jsr:");
    expect(workflow).not.toContain("Dockerfile.npm");

    // Cross-platform release binary matrix + gh CLI extension assets
    expect(workflow).toContain("x86_64-unknown-linux-gnu");
    expect(workflow).toContain("aarch64-apple-darwin");
    expect(workflow).toContain("x86_64-apple-darwin");
    expect(workflow).toContain("gh-wait-linux-amd64");
    expect(workflow).toContain("gh-wait-darwin-arm64");
    expect(workflow).toContain("gh-wait-darwin-amd64");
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

    // GitHub Release creation must pass explicit repo context (job has no git checkout).
    const releaseSection = workflow.slice(workflow.indexOf("publish-release:"));
    expect(releaseSection).toContain("GH_REPO: ${{ github.repository }}");
    expect(releaseSection).toContain('--repo "${{ github.repository }}"');
  });

  test("publish workflow keeps branch dispatches credentialless/dry-run-only and restricts live publishers to release tags with environment approval", () => {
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
    for (const jobName of ["verify-crates", "verify-release"]) {
      const block = jobBlock(jobName);
      expect(block).toContain("needs.verify-version.outputs.dry_run == 'true'");
      expect(block).not.toContain("secrets.");
      expect(block).not.toContain("id-token: write");
      expect(block).not.toContain("contents: write");
    }

    // Live publishers must require a v* release tag and environment approval.
    for (const jobName of ["publish-crates", "publish-release"]) {
      const block = jobBlock(jobName);
      expect(block).toContain(
        "needs.verify-version.outputs.dry_run == 'false'",
      );
      expect(block).toContain("github.ref_type == 'tag'");
      expect(block).toContain("startsWith(github.ref, 'refs/tags/v')");
      expect(block).toContain("environment: release");
    }

    const publishCrates = jobBlock("publish-crates");
    expect(publishCrates).toContain("id-token: write");
    expect(publishCrates).toContain("rust-lang/crates-io-auth-action@");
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

  test("tag verification fails fast on mismatched tags or drifted Cargo.toml / Cargo.lock / CLI SDL manifests", () => {
    const dir = copyReleaseManifests();
    try {
      setLockstep(dir, "0.2.0");
      expect(checkTagMatch(dir, "v0.2.0")).toEqual([]);

      const mismatch = checkTagMatch(dir, "v0.2.1");
      expect(mismatch.length).toBe(1);
      expect(mismatch[0]?.path).toBe("tag");
      expect(mismatch[0]?.problem).toContain("v0.2.1");

      // Drift Cargo.toml while keeping Cargo.lock at 0.2.0: tag v0.2.0 must fail.
      const cargoPath = join(dir, CARGO_MANIFEST);
      writeFileSync(
        cargoPath,
        readFileSync(cargoPath, "utf8").replace(
          'version = "0.2.0"',
          'version = "0.9.9"',
        ),
        "utf8",
      );
      const cargoDrift = checkTagMatch(dir, "v0.2.0");
      expect(cargoDrift.length).toBeGreaterThan(0);

      // Restore and drift spec/gh-wait-cli.graphql: tag v0.2.0 must fail.
      setLockstep(dir, "0.2.0");
      expect(checkTagMatch(dir, "v0.2.0")).toEqual([]);
      const sdlPath = join(dir, CLI_SDL);
      writeFileSync(
        sdlPath,
        readFileSync(sdlPath, "utf8").replace(
          'version: "0.2.0"',
          'version: "0.1.9"',
        ),
        "utf8",
      );
      const sdlDrift = checkTagMatch(dir, "v0.2.0");
      expect(sdlDrift.some((p) => p.path === CLI_SDL)).toBe(true);

      // CLI --check-tag exits 0 on the real checkout's current lock-step version and 1 on mismatch.
      const parsedCargo = Bun.TOML.parse(
        readFileSync(join(ROOT, CARGO_MANIFEST), "utf8"),
      ) as { workspace: { package: { version: string } } };
      const currentVersion = parsedCargo.workspace.package.version;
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

  test("models partial crates.io publish failure, same-version collision, lock-step forward recovery, and offline yank advisory (#56)", () => {
    const dir = copyReleaseManifests();
    try {
      const model = new OfflineImmutableCratesModel();
      const v0 = "0.2.0";
      const cohortV0: CrateEntry[] = CRATES_ORDER.map((name) => ({
        name,
        version: v0,
      }));

      // 1. Model a failure right after gh-wait-schema succeeds.
      const firstAttempt = model.publishOrdered(cohortV0, {
        name: "gh-wait-domain",
        version: v0,
      });
      expect(firstAttempt.ok).toBe(false);
      expect(firstAttempt.published).toEqual([
        { name: "gh-wait-schema", version: "0.2.0" },
      ]);
      expect(firstAttempt.failed?.code).toBe("INJECTED_FAILURE");
      expect(firstAttempt.failed?.entry.name).toBe("gh-wait-domain");
      expect(model.published.has("crates.io:gh-wait@0.2.0")).toBe(false);

      // 2. Show why a same-version retry immediately encounters an existing crate version.
      const sameVersionRetry = model.publishOrdered(cohortV0);
      expect(sameVersionRetry.ok).toBe(false);
      expect(sameVersionRetry.published).toEqual([]);
      expect(sameVersionRetry.failed?.code).toBe("EPUBLISHCONFLICT");
      expect(sameVersionRetry.failed?.entry).toEqual({
        name: "gh-wait-schema",
        version: "0.2.0",
      });

      // 3. Exercise documented forward recovery with a fresh lock-step version (0.2.1).
      const successor = "0.2.1";
      const updatedFiles = setLockstep(dir, successor);
      expect(updatedFiles).toContain(CARGO_MANIFEST);
      expect(updatedFiles).toContain(CARGO_LOCK);
      expect(updatedFiles).toContain(CLI_SDL);
      expect(checkLockstep(dir)).toEqual([]);
      expect(checkTagMatch(dir, "v0.2.0").length).toBeGreaterThan(0);
      expect(checkTagMatch(dir, `v${successor}`)).toEqual([]);

      const successorCohort: CrateEntry[] = CRATES_ORDER.map((name) => ({
        name,
        version: successor,
      }));
      const forwardResult = model.publishOrdered(successorCohort);
      expect(forwardResult.ok).toBe(true);
      expect(forwardResult.failed).toBeUndefined();
      expect(forwardResult.published).toEqual(successorCohort);

      // 4. Record the orphan yank advisory offline without mutating any registry.
      const advisories = model.buildOrphanAdvisories(
        firstAttempt.published,
        successor,
      );
      expect(advisories).toEqual([
        {
          crate: "gh-wait-schema",
          orphanedVersion: "0.2.0",
          successorVersion: "0.2.1",
          recommendedCommand: "cargo yank --version 0.2.0 gh-wait-schema",
          executed: false,
        },
      ]);
      expect(model.networkContactCount).toBe(0);
      expect(model.auditLog).toContain(
        "advisory-recorded:crates.io:gh-wait-schema@0.2.0->0.2.1",
      );
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });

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
