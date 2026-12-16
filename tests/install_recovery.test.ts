import { it, expect } from "bun:test";
import {
  existsSync,
  mkdirSync,
  readFileSync,
  readdirSync,
  renameSync,
  writeFileSync,
} from "node:fs";
import { join } from "node:path";
import { failingMv, installer, sandbox } from "./install_sandbox.ts";

// Each test installs once, marks that runtime with a sentinel file, then
// re-installs with an injected `mv` failure at one step of the swap:
//   step 1: move the previous runtime out of the prefix
//   step 2: move the staged runtime into the prefix
//   step 3: move the previous runtime back after step 2 failed
// It checks the previous runtime is restored or preserved at the printed path,
// and that the printed recovery or a plain re-run gives a working install.

const stage = "*/.gh-wait-stage.*";
const parked = "*/.gh-wait-old.*/prev";

function installed() {
  const s = sandbox();
  failingMv(s.fakebin);
  const first = s.run(["--skill=none"]);
  expect(first.status).toBe(0);
  writeFileSync(join(s.prefix, "sentinel"), "previous");
  const fail = (pattern: string) =>
    s.run(["--skill=none"], installer, { MV_FAIL: pattern });
  const leftovers = (prefix: string) =>
    readdirSync(s.home).filter((n) => n.startsWith(prefix));
  const viewWorks = () =>
    Bun.spawnSync([join(s.bin, "gh-wait-view"), "--help"], { cwd: s.root })
      .stdout.toString()
      .startsWith("gh-wait-view [--history DIR]");
  return { s, fail, leftovers, viewWorks };
}

it("leaves the previous runtime in place when it cannot be moved out of the prefix", () => {
  const { s, fail, leftovers, viewWorks } = installed();
  try {
    const r = fail(s.prefix);
    expect(r.status).toBe(1);
    expect(r.err).toContain("it was left in place");
    expect(readFileSync(join(s.prefix, "sentinel"), "utf8")).toBe("previous");
    expect(viewWorks()).toBe(true);
    expect(leftovers(".gh-wait-old.")).toEqual([]);
    expect(leftovers(".gh-wait-stage.")).toEqual([]);
    expect(s.run(["--skill=none"]).status).toBe(0);
    expect(existsSync(join(s.prefix, "sentinel"))).toBe(false);
  } finally {
    s.done();
  }
}, 120000);

it("restores the previous runtime when the new one cannot be moved in", () => {
  const { s, fail, leftovers, viewWorks } = installed();
  try {
    const r = fail(stage);
    expect(r.status).toBe(1);
    expect(r.err).toContain("the previous one was restored");
    expect(readFileSync(join(s.prefix, "sentinel"), "utf8")).toBe("previous");
    expect(viewWorks()).toBe(true);
    expect(leftovers(".gh-wait-old.")).toEqual([]);
    expect(leftovers(".gh-wait-stage.")).toEqual([]);
    expect(s.run(["--skill=none"]).status).toBe(0);
    expect(existsSync(join(s.prefix, "sentinel"))).toBe(false);
  } finally {
    s.done();
  }
}, 120000);

it("preserves the previous runtime at the printed path when it cannot be moved back, and both recoveries work", () => {
  const { s, fail, leftovers, viewWorks } = installed();
  try {
    const preservedAt = (err: string) => {
      const m = err.match(
        /preserved at (\S+); to restore it run: mv '([^']+)' '([^']+)'/,
      );
      expect(m).not.toBeNull();
      expect(m?.[2]).toBe(m?.[1]);
      expect(m?.[3]).toBe(s.prefix);
      return m?.[1] ?? "";
    };
    // Manual recovery with the printed command.
    const a = fail(`${stage}|${parked}`);
    expect(a.status).toBe(1);
    const kept = preservedAt(a.err);
    expect(existsSync(s.prefix)).toBe(false);
    expect(readFileSync(join(kept, "sentinel"), "utf8")).toBe("previous");
    expect(existsSync(join(kept, ".gh-wait-runtime"))).toBe(true);
    expect(leftovers(".gh-wait-stage.")).toEqual([]);
    renameSync(kept, s.prefix);
    expect(readFileSync(join(s.prefix, "sentinel"), "utf8")).toBe("previous");
    expect(viewWorks()).toBe(true);
    // Recovery by re-running the installer.
    const b = fail(`${stage}|${parked}`);
    expect(b.status).toBe(1);
    const keptAgain = preservedAt(b.err);
    const rerun = s.run(["--skill=none"]);
    expect(rerun.status).toBe(0);
    expect(rerun.out).toContain(`preserved a previous runtime at ${keptAgain}`);
    expect(existsSync(join(s.prefix, ".gh-wait-runtime"))).toBe(true);
    expect(existsSync(join(s.prefix, "sentinel"))).toBe(false);
    expect(viewWorks()).toBe(true);
    expect(readFileSync(join(keptAgain, "sentinel"), "utf8")).toBe("previous");
  } finally {
    s.done();
  }
}, 120000);

it("with --replace-runtime, restores or preserves the replaced directory when the new runtime cannot be moved in", () => {
  const s = sandbox();
  failingMv(s.fakebin);
  try {
    const populated = join(s.root, "populated");
    mkdirSync(populated);
    writeFileSync(join(populated, "keep"), "keep");
    const run = (pattern: string) =>
      s.run(
        ["--skill=none", "--prefix", populated, "--replace-runtime"],
        installer,
        { MV_FAIL: pattern },
      );
    const restored = run(stage);
    expect(restored.status).toBe(1);
    expect(restored.err).toContain("the previous directory was restored");
    expect(readdirSync(populated)).toEqual(["keep"]);
    const both = run(`${stage}|*/populated.backup-*`);
    expect(both.status).toBe(1);
    const m = both.err.match(
      /previous directory is preserved at (\S+); to restore it run: mv '([^']+)' '([^']+)'/,
    );
    expect(m).not.toBeNull();
    expect(m?.[2]).toBe(m?.[1]);
    expect(m?.[3]).toBe(populated);
    expect(readdirSync(m?.[1] ?? "")).toEqual(["keep"]);
    expect(existsSync(populated)).toBe(false);
    expect(s.run(["--skill=none", "--prefix", populated]).status).toBe(0);
    expect(existsSync(join(populated, ".gh-wait-runtime"))).toBe(true);
  } finally {
    s.done();
  }
}, 120000);

it("keeps the previous runtime until the links are in place", () => {
  const { s, fail, viewWorks } = installed();
  try {
    const r = fail("*/.gh-wait.link.*");
    expect(r.status).toBe(1);
    expect(existsSync(join(s.prefix, ".gh-wait-runtime"))).toBe(true);
    expect(existsSync(join(s.prefix, "sentinel"))).toBe(false);
    const m = r.err.match(/previous runtime is preserved at (\S+);/);
    expect(m).not.toBeNull();
    expect(readFileSync(join(m?.[1] ?? "", "sentinel"), "utf8")).toBe(
      "previous",
    );
    expect(r.err).toContain(`the new runtime is in ${s.prefix}`);
    const rerun = s.run(["--skill=none"]);
    expect(rerun.status).toBe(0);
    expect(viewWorks()).toBe(true);
  } finally {
    s.done();
  }
}, 120000);

it("removes its skill staging directory when copying the skill fails", () => {
  const s = sandbox();
  failingMv(s.fakebin);
  try {
    const claude = join(s.home, ".claude/skills");
    mkdirSync(claude, { recursive: true });
    const r = s.run(["--skill=copy"], installer, {
      MV_FAIL: "*/.gh-wait-skill.*",
    });
    expect(r.status).toBe(1);
    expect(readdirSync(claude)).toEqual([]);
  } finally {
    s.done();
  }
}, 120000);
