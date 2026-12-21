import { it, expect } from "bun:test";
import { readFileSync, realpathSync } from "node:fs";
import { join, resolve } from "node:path";
import { z } from "zod";

// gh-wait depends on the parley-vous writer, which lives in the
// packages/parley-vous folder of the flyingrobots/parley-vous repository and
// is not published to npm. Bun cannot install a subfolder of a git
// repository, so gh-wait pins the whole repository to one commit and maps
// "parley-vous/write" to that folder in tsconfig.json.
const repo = resolve(".");
const deps = z.record(z.string(), z.string());
const manifest = z.object({
  dependencies: deps.optional(),
  devDependencies: deps.optional(),
});
const read = (path: string) =>
  manifest.parse(JSON.parse(readFileSync(join(repo, path), "utf8")));
const pin = /^github:flyingrobots\/parley-vous#([0-9a-f]{40})$/;
const pkg = join(repo, "node_modules/parley-vous/packages/parley-vous");

it("pins parley-vous to one full commit of its repository", () => {
  const spec = read("package.json").devDependencies?.["parley-vous"] ?? "";
  const sha = spec.match(pin)?.[1];
  expect(sha).toBeDefined();
  expect(readFileSync(join(repo, "bun.lock"), "utf8")).toContain(
    `"parley-vous": "github:flyingrobots/parley-vous#${sha}"`,
  );
});

it("resolves parley-vous/write to the pinned package's source", () => {
  expect(realpathSync(Bun.resolveSync("parley-vous/write", repo))).toBe(
    realpathSync(join(pkg, "src/write/index.ts")),
  );
});

it("declares every dependency of the pinned parley-vous package in root devDependencies for bundling and tests", () => {
  // The repository root is a private workspace, so Bun installs none of the
  // pinned parley-vous package's own dependencies unless root devDependencies
  // declares them with matching specs.
  const ours = read("package.json").devDependencies ?? {};
  const parleyDeps =
    read("node_modules/parley-vous/packages/parley-vous/package.json")
      .dependencies ?? {};
  for (const [name, spec] of Object.entries(parleyDeps))
    expect([name, ours[name]]).toEqual([name, spec]);
});

it("keeps @flyingrobots/bijou, parley-vous, ajv, and bundled secret-shapes out of @flyingrobots/gh-wait runtime dependencies", () => {
  const deps = Object.keys(
    read("packages/gh-wait/package.json").dependencies ?? {},
  );
  expect(deps.some((d) => d.startsWith("@flyingrobots/bijou"))).toBe(false);
  expect(deps).not.toContain("parley-vous");
  expect(deps).not.toContain("@flyingrobots/secret-shapes");
  expect(deps).not.toContain("ajv");
  expect(deps).not.toContain("ajv-formats");
});
