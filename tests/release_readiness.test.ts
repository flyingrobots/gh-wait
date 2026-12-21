import { describe, expect, test } from "bun:test";
import { spawnSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { PACKAGES } from "../scripts/versions.ts";

const ROOT = resolve(import.meta.dir, "..");

describe("npm release readiness contract (#22)", () => {
  test("publish workflow publishes only the three scoped packages in dependency order with provenance and dry_run default", () => {
    const workflow = readFileSync(
      join(ROOT, ".github/workflows/publish.yml"),
      "utf8",
    );
    expect(workflow).toContain("id-token: write");
    expect(workflow).toContain("default: true");
    expect(workflow).toContain("--provenance --access public");

    const schemaIdx = workflow.indexOf("flyingrobots-gh-wait-schema");
    const waitIdx = workflow.indexOf("flyingrobots-gh-wait-");
    const viewIdx = workflow.indexOf("flyingrobots-gh-wait-view");
    expect(schemaIdx).toBeGreaterThan(-1);
    expect(waitIdx).toBeGreaterThan(-1);
    expect(viewIdx).toBeGreaterThan(-1);
    expect(schemaIdx).toBeLessThan(viewIdx);
    expect(workflow).not.toContain("gh-wait-monorepo");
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
});
