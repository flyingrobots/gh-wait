import { describe, expect, test } from "bun:test";
import { spawnSync } from "node:child_process";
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
import { join, resolve } from "node:path";

const ROOT = resolve(import.meta.dir, "..");
const SHA = "a".repeat(40);
const PR_URL = "https://github.com/example/widgets/pull/7";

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
function writeNodeFakeGh(binDir: string): void {
  const fakeGh = join(binDir, "gh");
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
  chmodSync(fakeGh, 0o755);
}

describe("isolated npm consumer installation on Node 22+ (#21)", () => {
  test("installs all three packed tarballs outside the checkout with --omit=dev, runs both CLIs, and fails when snapshot schema is removed", () => {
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
      writeNodeFakeGh(fakeBinDir);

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
      };

      // 1. Both CLIs respond cleanly under Node without Bun.
      const waitHelp = runOrThrow(
        "node",
        [waitBin, "--help"],
        runDir,
        isolatedEnv,
      );
      expect(waitHelp).toContain('"tool":"gh-wait"');
      const viewHelp = runOrThrow(
        "node",
        [viewBin, "--help"],
        runDir,
        isolatedEnv,
      );
      expect(viewHelp).toContain("gh-wait-view");

      // 2. Controlled wait observes pending -> event -> passed and writes history.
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

      // 3. Direct schema package import works under Node 22+.
      const schemaCheck = runOrThrow(
        "node",
        [
          "-e",
          `import("@flyingrobots/gh-wait-schema").then((m) => {
            const entry = m.resultSchemas.find(({ id, version }) =>
              id === m.SNAPSHOT_SCHEMA_REF.id && version === m.SNAPSHOT_SCHEMA_REF.version);
            require("node:assert/strict").deepEqual(entry?.schema, m.snapshotSchema);
            console.log(m.SNAPSHOT_SCHEMA_REF.id, m.snapshotSchema.$id);
          })`,
        ],
        consumerDir,
        isolatedEnv,
      );
      expect(schemaCheck).toContain("gh-wait.snapshot");

      // 4. Removing the packaged snapshot schema breaks the consumer check.
      const installedSchema = join(
        consumerDir,
        "node_modules/@flyingrobots/gh-wait-schema/schemas/gh-wait.snapshot.schema.json",
      );
      expect(existsSync(installedSchema)).toBe(true);
      rmSync(installedSchema);

      const broken = spawnSync("node", [waitBin, "--help"], {
        cwd: runDir,
        env: isolatedEnv,
        encoding: "utf8",
      });
      expect(broken.status).not.toBe(0);
      expect(broken.stderr).toMatch(
        /gh-wait\.snapshot\.schema\.json|ERR_MODULE_NOT_FOUND/,
      );
    } finally {
      rmSync(work, { recursive: true, force: true });
    }
  }, 60_000);
});
