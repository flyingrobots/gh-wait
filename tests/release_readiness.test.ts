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

describe("unified CI and GitHub Releases + gh extension readiness (#22, #56)", () => {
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

  test("publish workflow defaults dry_run to true, builds macOS/Linux binaries on macos-15 with gh extension assets, and publishes via GitHub Releases with zero external registry secrets", () => {
    const workflow = readFileSync(
      join(ROOT, ".github/workflows/publish.yml"),
      "utf8",
    );

    expect(workflow).toContain("default: true");
    expect(workflow).toContain("bun run versions:check");
    expect(workflow).toContain("scripts/versions.ts --check-tag");
    expect(workflow).not.toContain("publish-crates:");
    expect(workflow).not.toContain("publish-npm:");
    expect(workflow).not.toContain("publish-jsr:");
    expect(workflow).not.toContain("secrets.");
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

    // GitHub Release creation must pass explicit repo context (job has no git checkout).
    const releaseSection = workflow.slice(workflow.indexOf("publish-release:"));
    expect(releaseSection).toContain("GH_REPO: ${{ github.repository }}");
    expect(releaseSection).toContain('--repo "${{ github.repository }}"');
  });

  test("publish workflow keeps branch dispatches credentialless/dry-run-only and restricts live release publication to v* tags with environment approval", () => {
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

    // Top-level permissions must not grant write access to dry-run jobs.
    const preamble = workflow.slice(0, workflow.indexOf("\njobs:\n"));
    expect(preamble).toContain("contents: read");
    expect(preamble).not.toContain("contents: write");

    // verify-version must fail fast when workflow_dispatch requests dry_run=false off a release tag.
    const verifyVersion = jobBlock("verify-version");
    expect(verifyVersion).toContain(
      'if [[ "${RELEASE_REF}" != refs/tags/v* ]]',
    );

    // Dry-run verification job must stay read-only and secretless.
    const verifyRelease = jobBlock("verify-release");
    expect(verifyRelease).toContain(
      "needs.verify-version.outputs.dry_run == 'true'",
    );
    expect(verifyRelease).not.toContain("secrets.");
    expect(verifyRelease).not.toContain("contents: write");

    // Live GitHub Release job must require a v* release tag and environment approval.
    const publishRelease = jobBlock("publish-release");
    expect(publishRelease).toContain(
      "needs.verify-version.outputs.dry_run == 'false'",
    );
    expect(publishRelease).toContain("github.ref_type == 'tag'");
    expect(publishRelease).toContain("startsWith(github.ref, 'refs/tags/v')");
    expect(publishRelease).toContain("environment: release");
    expect(publishRelease).toContain("contents: write");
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
