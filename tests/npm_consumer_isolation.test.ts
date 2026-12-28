import { describe, expect, test } from "bun:test";
import { spawn, spawnSync } from "node:child_process";
import {
  chmodSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { isAbsolute, join, relative, resolve } from "node:path";

const ROOT = resolve(import.meta.dir, "..");
const SHA = "a".repeat(40);
const PR_URL = "https://github.com/example/widgets/pull/7";
const RUST_CRATES = [
  "gh-wait-schema",
  "gh-wait-domain",
  "gh-wait-adapters",
  "gh-wait",
  "gh-wait-view",
] as const;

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

function cargoCommand(): { cmd: string; prefix: string[] } {
  const check = spawnSync(
    "rustup",
    ["which", "--toolchain", "1.100.1", "cargo"],
    {
      encoding: "utf8",
    },
  );
  if (check.status === 0) {
    return { cmd: "rustup", prefix: ["run", "1.100.1", "cargo"] };
  }
  return { cmd: "cargo", prefix: [] };
}

let builtRustBinaries = false;

function ensureRustBinaries(): { ghWaitBin: string; ghWaitViewBin: string } {
  const targetDir = resolve(ROOT, process.env.CARGO_TARGET_DIR ?? "target");
  const ghWaitBin = join(targetDir, "debug", "gh-wait");
  const ghWaitViewBin = join(targetDir, "debug", "gh-wait-view");
  if (!builtRustBinaries) {
    const { cmd, prefix } = cargoCommand();
    runOrThrow(
      cmd,
      [
        ...prefix,
        "build",
        "--bin",
        "gh-wait",
        "--bin",
        "gh-wait-view",
        "--locked",
      ],
      ROOT,
      { ...process.env, CARGO_TARGET_DIR: targetDir },
    );
    builtRustBinaries = true;
  }
  return { ghWaitBin, ghWaitViewBin };
}

function packTo(pkgDir: string, dest: string): string {
  const out = runOrThrow(
    "npm",
    ["pack", "--ignore-scripts", "--json", "--pack-destination", dest],
    join(ROOT, pkgDir),
  );
  const parsed = JSON.parse(out) as [{ filename: string }];
  return join(dest, parsed[0]!.filename);
}

/** Node-only fake `gh` binary (zero Bun dependency) for isolated consumer checks. */
function writeNodeFakeGh(
  binDir: string,
  mode: "pass-on-second" | "pending-with-markers",
): void {
  const fakeGh = join(binDir, "gh");
  if (mode === "pass-on-second") {
    writeFileSync(
      fakeGh,
      `#!/usr/bin/env node
const fs = require("node:fs");
if (process.argv[2] === "event") {
  console.error("Listening for events.");
  const timer = setInterval(() => {
    if (fs.existsSync("observed")) {
      clearInterval(timer);
      console.log(JSON.stringify({ type: "com.github.pull_request.check_suite.status.changed.v1" }));
    }
  }, 20);
  setTimeout(() => process.exit(0), 5000);
} else if (process.argv[2] === "api") {
  if (process.argv.some((a) => a.includes("/event-subscriptions"))) {
    console.log(JSON.stringify({ subscriptions: [] }));
    process.exit(0);
  }
  if (process.argv.some((a) => a.includes("actions/runs"))) {
    console.log(JSON.stringify({ workflow_runs: [] }));
    process.exit(0);
  }
  const again = fs.existsSync("observed");
  const state = again ? "SUCCESS" : "PENDING";
  const oid = "${SHA}";
  const payload = {
    data: {
      repository: {
        pullRequest: {
          headRefOid: oid,
          state: "OPEN",
          commits: {
            nodes: [{
              commit: {
                oid,
                statusCheckRollup: {
                  contexts: {
                    totalCount: 1,
                    nodes: [{ __typename: "StatusContext", context: "ci", state }]
                  }
                }
              }
            }]
          }
        }
      }
    }
  };
  if (!again) fs.writeFileSync("observed", "1");
  console.log(JSON.stringify([payload]));
}
`,
      "utf8",
    );
  } else {
    writeFileSync(
      fakeGh,
      `#!/usr/bin/env node
const fs = require("node:fs");
if (process.argv[2] === "event") {
  console.error("Listening for events.");
  setTimeout(() => process.exit(0), 30000);
} else if (process.argv[2] === "api") {
  if (process.argv.some((a) => a.includes("/event-subscriptions"))) {
    console.log(JSON.stringify({ subscriptions: [] }));
    process.exit(0);
  }
  if (process.argv.some((a) => a.includes("actions/runs"))) {
    console.log(JSON.stringify({ workflow_runs: [] }));
    process.exit(0);
  }
  const countFile = "read-count";
  const count = fs.existsSync(countFile) ? Number(fs.readFileSync(countFile, "utf8")) + 1 : 1;
  fs.writeFileSync(countFile, String(count));
  const oid = "${SHA}";
  const payload = {
    data: {
      repository: {
        pullRequest: {
          headRefOid: oid,
          state: "OPEN",
          commits: {
            nodes: [{
              commit: {
                oid,
                statusCheckRollup: {
                  contexts: {
                    totalCount: 1,
                    nodes: [{ __typename: "StatusContext", context: "ci", state: "PENDING" }]
                  }
                }
              }
            }]
          }
        }
      }
    }
  };
  console.log(JSON.stringify([payload]));
}
`,
      "utf8",
    );
  }
  chmodSync(fakeGh, 0o755);
}

function waitForFileValue(
  filePath: string,
  minValue: number,
  timeoutMs: number,
): Promise<number> {
  const deadline = Date.now() + timeoutMs;
  return new Promise((resolvePromise, rejectPromise) => {
    const timer = setInterval(() => {
      if (existsSync(filePath)) {
        const value = Number(readFileSync(filePath, "utf8").trim());
        if (Number.isFinite(value) && value >= minValue) {
          clearInterval(timer);
          resolvePromise(value);
          return;
        }
      }
      if (Date.now() >= deadline) {
        clearInterval(timer);
        rejectPromise(
          new Error(`timed out waiting for ${filePath} >= ${minValue}`),
        );
      }
    }, 15);
  });
}

describe("isolated npm consumer installation on Node 22+ (#21, #54)", () => {
  test("installs all three packed tarballs outside the checkout with --omit=dev, delegates both CLIs to native Rust binaries, and exposes typed wrappers", () => {
    const { ghWaitBin, ghWaitViewBin } = ensureRustBinaries();
    const work = mkdtempSync(join(tmpdir(), "gh-wait-consumer-"));
    try {
      const tarballsDir = join(work, "tarballs");
      const consumerDir = join(work, "consumer");
      const fakeBinDir = join(work, "fake-bin");
      const runDir = join(work, "run");
      const historyDir = join(work, "history");
      mkdirSync(tarballsDir);
      mkdirSync(consumerDir);
      mkdirSync(fakeBinDir);
      mkdirSync(runDir);
      writeNodeFakeGh(fakeBinDir, "pass-on-second");

      const schemaTgz = packTo("packages/gh-wait-schema", tarballsDir);
      const waitTgz = packTo("packages/gh-wait", tarballsDir);
      const viewTgz = packTo("packages/gh-wait-view", tarballsDir);

      writeFileSync(
        join(consumerDir, "package.json"),
        JSON.stringify({
          name: "isolated-consumer",
          private: true,
          type: "module",
        }) + "\n",
        "utf8",
      );

      runOrThrow(
        "npm",
        [
          "install",
          "--omit=dev",
          "--no-audit",
          "--no-fund",
          schemaTgz,
          waitTgz,
          viewTgz,
        ],
        consumerDir,
      );

      const waitBin = join(consumerDir, "node_modules/.bin/gh-wait");
      const viewBin = join(consumerDir, "node_modules/.bin/gh-wait-view");
      expect(existsSync(waitBin)).toBe(true);
      expect(existsSync(viewBin)).toBe(true);

      const isolatedEnv = {
        ...process.env,
        PATH: `${fakeBinDir}:${process.env.PATH ?? ""}`,
        HOME: work,
        XDG_STATE_HOME: join(work, "state"),
        PARLEY_VOUS_HISTORY: historyDir,
        GH_WAIT_BIN: ghWaitBin,
        GH_WAIT_VIEW_BIN: ghWaitViewBin,
      };

      // 1. Both CLIs delegate cleanly to the Rust binaries under Node 22+ without Bun.
      const waitHelp = runOrThrow(
        "node",
        [waitBin, "--help"],
        runDir,
        isolatedEnv,
      );
      expect(waitHelp).toContain('"tool":"gh-wait"');
      expect(waitHelp).toContain('"name":"commit"');
      expect(waitHelp).toContain('"name":"tag"');

      const viewHelp = runOrThrow(
        "node",
        [viewBin, "--help"],
        runDir,
        isolatedEnv,
      );
      expect(viewHelp.trim()).toBe(
        "gh-wait-view [--history DIR] [--dag FILE] [--focus OWNER/REPO#N]",
      );

      // 2. Controlled wait observes pending -> event -> passed via Rust binary and writes history.
      const waitOut = runOrThrow(
        "node",
        [waitBin, "checks", PR_URL, "--head", SHA, "--timeout", "5"],
        runDir,
        isolatedEnv,
      );
      const outcomes = waitOut
        .trim()
        .split("\n")
        .map((l) => JSON.parse(l) as { outcome?: string })
        .map((r) => r.outcome)
        .filter(Boolean);
      expect(outcomes).toEqual(["waiting", "passed"]);

      const historyFiles = readdirSync(historyDir).filter((f) =>
        f.endsWith(".jsonl"),
      );
      expect(historyFiles.length).toBe(1);
      const historyContent = readFileSync(
        join(historyDir, historyFiles[0]!),
        "utf8",
      );
      expect(historyContent).toContain('"outcome":"passed"');

      // 3. Programmatic TypeScript wrappers re-export @flyingrobots/gh-wait-schema under Node 22+.
      const wrapperCheck = runOrThrow(
        "node",
        [
          "-e",
          `Promise.all([
            import("@flyingrobots/gh-wait"),
            import("@flyingrobots/gh-wait-view"),
            import("@flyingrobots/gh-wait-schema"),
          ]).then(([waitPkg, viewPkg, schemaPkg]) => {
            const assert = require("node:assert/strict");
            assert.deepEqual(waitPkg.SNAPSHOT_SCHEMA_REF, schemaPkg.SNAPSHOT_SCHEMA_REF);
            assert.deepEqual(viewPkg.SNAPSHOT_SCHEMA_REF, schemaPkg.SNAPSHOT_SCHEMA_REF);
            assert.equal(typeof waitPkg.resolveGhWaitBinary, "function");
            assert.equal(typeof waitPkg.runGhWait, "function");
            assert.equal(typeof viewPkg.resolveGhWaitViewBinary, "function");
            assert.equal(typeof viewPkg.runGhWaitView, "function");
            console.log(waitPkg.resolveGhWaitBinary().path, viewPkg.resolveGhWaitViewBinary().path);
          })`,
        ],
        consumerDir,
        isolatedEnv,
      );
      expect(wrapperCheck).toContain(ghWaitBin);
      expect(wrapperCheck).toContain(ghWaitViewBin);

      // 4. Missing platform binary prints an actionable error with `cargo install` fallback
      //    and never recurses when only the Node bin shim is on PATH.
      const nodeBin = runOrThrow("which", ["node"], runDir).trim();
      const missingEnv = {
        ...isolatedEnv,
        GH_WAIT_BIN: "",
        GH_WAIT_VIEW_BIN: "",
        PATH: join(consumerDir, "node_modules/.bin"),
      };
      const missingWait = spawnSync(nodeBin, [waitBin, "--help"], {
        cwd: runDir,
        env: missingEnv,
        encoding: "utf8",
      });
      expect(missingWait.status).toBe(3);
      expect(missingWait.stderr).toContain("cargo install gh-wait");
      expect(missingWait.stderr).toContain("GH_WAIT_BIN");

      const missingView = spawnSync(nodeBin, [viewBin, "--help"], {
        cwd: runDir,
        env: missingEnv,
        encoding: "utf8",
      });
      expect(missingView.status).toBe(1);
      expect(missingView.stderr).toContain("cargo install gh-wait-view");
      expect(missingView.stderr).toContain("GH_WAIT_VIEW_BIN");
    } finally {
      rmSync(work, { recursive: true, force: true });
    }
  }, 60_000);

  test("forwards SIGCONT and SIGINT from Node wrapper to native Rust child process (#54)", async () => {
    const { ghWaitBin } = ensureRustBinaries();
    const work = mkdtempSync(join(tmpdir(), "gh-wait-signals-"));
    try {
      const tarballsDir = join(work, "tarballs");
      const consumerDir = join(work, "consumer");
      const fakeBinDir = join(work, "fake-bin");
      const runDir = join(work, "run");
      const historyDir = join(work, "history");
      mkdirSync(tarballsDir);
      mkdirSync(consumerDir);
      mkdirSync(fakeBinDir);
      mkdirSync(runDir);
      writeNodeFakeGh(fakeBinDir, "pending-with-markers");

      const schemaTgz = packTo("packages/gh-wait-schema", tarballsDir);
      const waitTgz = packTo("packages/gh-wait", tarballsDir);
      writeFileSync(
        join(consumerDir, "package.json"),
        JSON.stringify({
          name: "signal-consumer",
          private: true,
          type: "module",
        }) + "\n",
        "utf8",
      );
      runOrThrow(
        "npm",
        [
          "install",
          "--omit=dev",
          "--no-audit",
          "--no-fund",
          schemaTgz,
          waitTgz,
        ],
        consumerDir,
      );

      const waitBin = join(consumerDir, "node_modules/.bin/gh-wait");
      const child = spawn(
        "node",
        [waitBin, "checks", PR_URL, "--head", SHA, "--timeout", "30"],
        {
          cwd: runDir,
          env: {
            ...process.env,
            PATH: `${fakeBinDir}:${process.env.PATH ?? ""}`,
            HOME: work,
            XDG_STATE_HOME: join(work, "state"),
            PARLEY_VOUS_HISTORY: historyDir,
            GH_WAIT_BIN: ghWaitBin,
          },
          stdio: ["ignore", "pipe", "pipe"],
        },
      );

      let stdout = "";
      child.stdout.setEncoding("utf8");
      child.stdout.on("data", (chunk: string) => {
        stdout += chunk;
      });

      const countFile = join(runDir, "read-count");
      // Wait for initial attach read (count >= 1).
      await waitForFileValue(countFile, 1, 10_000);

      // Forward SIGCONT through Node wrapper -> Rust child performs recovery probe (count >= 2).
      child.kill("SIGCONT");
      await waitForFileValue(countFile, 2, 10_000);

      // Forward SIGINT through Node wrapper -> Rust child emits interrupted and exits 130.
      child.kill("SIGINT");
      const exitCode = await new Promise<number | null>(
        (resolvePromise, rejectPromise) => {
          const timer = setTimeout(() => {
            child.kill("SIGKILL");
            rejectPromise(
              new Error("timed out waiting for Node wrapper exit on SIGINT"),
            );
          }, 10_000);
          child.on("close", (code) => {
            clearTimeout(timer);
            resolvePromise(code);
          });
        },
      );

      expect(exitCode).toBe(130);
      const outcomes = stdout
        .trim()
        .split("\n")
        .filter(Boolean)
        .map((line) => JSON.parse(line) as { outcome?: string })
        .map((record) => record.outcome)
        .filter(Boolean);
      expect(outcomes.at(-1)).toBe("interrupted");
    } finally {
      rmSync(work, { recursive: true, force: true });
    }
  }, 60_000);

  test("cargo package --list for all Rust crates contains zero packages/ or TypeScript/JavaScript files (#54)", () => {
    const { cmd, prefix } = cargoCommand();
    for (const crateName of RUST_CRATES) {
      const out = runOrThrow(
        cmd,
        [...prefix, "package", "--list", "-p", crateName, "--allow-dirty"],
        ROOT,
      );
      const files = out
        .trim()
        .split("\n")
        .map((line) => line.trim())
        .filter(Boolean);
      expect(files.length).toBeGreaterThan(0);
      for (const file of files) {
        expect(file.startsWith("packages/")).toBe(false);
        expect(file).not.toMatch(/\.(?:ts|tsx|mts|cts|js|mjs|cjs)$/);
      }
    }
  }, 60_000);

  test("compatibility shims skip other Node shims on PATH instead of recursing (#54)", async () => {
    const { resolveGhWaitBinary, BinaryNotFoundError } =
      await import("../packages/gh-wait/src/launcher.ts");
    const {
      resolveGhWaitViewBinary,
      BinaryNotFoundError: ViewBinaryNotFoundError,
    } = await import("../packages/gh-wait-view/src/launcher.ts");

    const work = mkdtempSync(join(tmpdir(), "gh-wait-shim-skip-"));
    try {
      const localBin = join(work, "local-bin");
      const globalBin = join(work, "global-bin");
      const nativeBin = join(work, "native-bin");
      mkdirSync(localBin);
      mkdirSync(globalBin);
      mkdirSync(nativeBin);

      for (const binName of ["gh-wait", "gh-wait-view"]) {
        // Two distinct JS compatibility shims (e.g. local + global npm install).
        for (const dir of [localBin, globalBin]) {
          const shim = join(dir, binName);
          writeFileSync(
            shim,
            `#!/usr/bin/env node\n// @flyingrobots/${binName}-compat-shim\nprocess.exit(0);\n`,
            "utf8",
          );
          chmodSync(shim, 0o755);
        }
        // Real native binary (simulated executable without Node shebang) later on PATH.
        const nativeExe = join(nativeBin, binName);
        writeFileSync(nativeExe, "#!/bin/sh\necho native\n", "utf8");
        chmodSync(nativeExe, 0o755);
      }

      const envWithNative = {
        PATH: `${localBin}:${globalBin}:${nativeBin}`,
      };
      expect(
        resolveGhWaitBinary({
          env: envWithNative,
          currentScriptPath: join(localBin, "gh-wait"),
        }).path,
      ).toBe(join(nativeBin, "gh-wait"));
      expect(
        resolveGhWaitViewBinary({
          env: envWithNative,
          currentScriptPath: join(localBin, "gh-wait-view"),
        }).path,
      ).toBe(join(nativeBin, "gh-wait-view"));

      // Without the native binary, both shims are skipped and BinaryNotFoundError is thrown.
      const envOnlyShims = {
        PATH: `${localBin}:${globalBin}`,
      };
      expect(() =>
        resolveGhWaitBinary({
          env: envOnlyShims,
          currentScriptPath: join(localBin, "gh-wait"),
        }),
      ).toThrow(BinaryNotFoundError);
      expect(() =>
        resolveGhWaitViewBinary({
          env: envOnlyShims,
          currentScriptPath: join(localBin, "gh-wait-view"),
        }),
      ).toThrow(ViewBinaryNotFoundError);

      // Explicit GH_WAIT_BIN / GH_WAIT_VIEW_BIN overrides must also reject shims to prevent recursion.
      expect(() =>
        resolveGhWaitBinary({
          env: { GH_WAIT_BIN: join(globalBin, "gh-wait"), PATH: "" },
          currentScriptPath: join(localBin, "gh-wait"),
        }),
      ).toThrow(BinaryNotFoundError);
      expect(() =>
        resolveGhWaitViewBinary({
          env: { GH_WAIT_VIEW_BIN: join(globalBin, "gh-wait-view"), PATH: "" },
          currentScriptPath: join(localBin, "gh-wait-view"),
        }),
      ).toThrow(ViewBinaryNotFoundError);
    } finally {
      rmSync(work, { recursive: true, force: true });
    }
  });

  test("preserves empty PATH components as the current directory (#54)", async () => {
    const { resolveGhWaitBinary } =
      await import("../packages/gh-wait/src/launcher.ts");
    const { resolveGhWaitViewBinary } =
      await import("../packages/gh-wait-view/src/launcher.ts");

    const work = mkdtempSync(join(tmpdir(), "gh-wait-empty-path-"));
    const prevCwd = process.cwd();
    try {
      for (const binName of ["gh-wait", "gh-wait-view"]) {
        const exe = join(work, binName);
        writeFileSync(exe, "#!/bin/sh\nexit 0\n", "utf8");
        chmodSync(exe, 0o755);
      }
      process.chdir(work);
      expect(resolveGhWaitBinary({ env: { PATH: ":" } }).path).toBe(
        resolve(process.cwd(), "gh-wait"),
      );
      expect(resolveGhWaitViewBinary({ env: { PATH: ":" } }).path).toBe(
        resolve(process.cwd(), "gh-wait-view"),
      );
    } finally {
      process.chdir(prevCwd);
      rmSync(work, { recursive: true, force: true });
    }
  });

  test("resolves relative PATH entries to absolute paths so launching with a different cwd succeeds (#54)", async () => {
    const { resolveGhWaitBinary, runGhWait } =
      await import("../packages/gh-wait/src/launcher.ts");
    const { resolveGhWaitViewBinary, runGhWaitView } =
      await import("../packages/gh-wait-view/src/launcher.ts");

    const work = mkdtempSync(join(tmpdir(), "gh-wait-rel-path-"));
    try {
      const nativeBin = join(work, "bin");
      const childCwd = join(work, "other-cwd");
      mkdirSync(nativeBin);
      mkdirSync(childCwd);

      for (const binName of ["gh-wait", "gh-wait-view"]) {
        const exe = join(nativeBin, binName);
        writeFileSync(exe, "#!/bin/sh\nexit 0\n", "utf8");
        chmodSync(exe, 0o755);
      }

      const relPathEntry = relative(process.cwd(), nativeBin);
      expect(isAbsolute(relPathEntry)).toBe(false);

      const env = { PATH: relPathEntry };
      const waitResolved = resolveGhWaitBinary({ env });
      const viewResolved = resolveGhWaitViewBinary({ env });
      expect(isAbsolute(waitResolved.path)).toBe(true);
      expect(isAbsolute(viewResolved.path)).toBe(true);
      expect(waitResolved.path).toBe(resolve(nativeBin, "gh-wait"));
      expect(viewResolved.path).toBe(resolve(nativeBin, "gh-wait-view"));

      await expect(
        runGhWait([], { env, cwd: childCwd, stdio: "ignore" }),
      ).resolves.toBe(0);
      await expect(
        runGhWaitView([], { env, cwd: childCwd, stdio: "ignore" }),
      ).resolves.toBe(0);
    } finally {
      rmSync(work, { recursive: true, force: true });
    }
  });
});
