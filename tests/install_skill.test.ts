import { it, expect } from "bun:test";
import {
  existsSync,
  lstatSync,
  mkdirSync,
  readFileSync,
  readdirSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { join } from "node:path";
import {
  failingMv,
  fakeTool,
  installer,
  realCargo,
  sandbox,
  skillDigest,
} from "./install_sandbox.ts";

// An "older copy" is a skill directory whose content differs from this
// checkout's skill but whose .gh-wait-skill marker matches that content, as
// an untouched install from an earlier revision would.
function olderCopy(dir: string) {
  const dest = join(dir, "gh-wait");
  mkdirSync(dest, { recursive: true });
  writeFileSync(join(dest, "SKILL.md"), "older skill\n");
  writeFileSync(join(dest, ".gh-wait-skill"), skillDigest(dest) + "\n");
  return dest;
}

it("treats a symbolic link added to an earlier copy as an edit, not an upgrade", () => {
  const s = sandbox();
  try {
    const claude = join(s.home, ".claude/skills");
    const dest = olderCopy(claude);
    symlinkSync("/etc/hosts", join(dest, "notes"));
    const r = s.run(["--skill=copy"]);
    expect(r.status).toBe(1);
    expect(r.err).toContain("skill conflict");
    expect(lstatSync(join(dest, "notes")).isSymbolicLink()).toBe(true);
    expect(readFileSync(join(dest, "SKILL.md"), "utf8")).toBe("older skill\n");
  } finally {
    s.done();
  }
}, 120000);

it("upgrades an untouched earlier copy", () => {
  const s = sandbox();
  try {
    const claude = join(s.home, ".claude/skills");
    const dest = olderCopy(claude);
    const r = s.run(["--skill=copy"]);
    expect(r.status).toBe(0);
    expect(readFileSync(join(dest, "SKILL.md"), "utf8")).not.toBe(
      "older skill\n",
    );
    expect(readdirSync(claude)).toEqual(["gh-wait"]);
  } finally {
    s.done();
  }
}, 120000);

it("installs once into skills directories that are the same physical directory", () => {
  const s = sandbox();
  try {
    const agents = join(s.home, ".agents/skills");
    mkdirSync(agents, { recursive: true });
    mkdirSync(join(s.home, ".claude"));
    symlinkSync(agents, join(s.home, ".claude/skills"));
    const r = s.run(["--skill=copy"]);
    expect(r.status).toBe(0);
    expect(readdirSync(agents)).toEqual(["gh-wait"]);
    expect(
      readdirSync(join(agents, "gh-wait")).filter((n) =>
        n.startsWith(".gh-wait-skill."),
      ),
    ).toEqual([]);
    expect(s.run(["--skill=copy"]).status).toBe(0);
  } finally {
    s.done();
  }
}, 120000);

it("keeps an earlier copy that is edited while the installer builds", () => {
  const s = sandbox();
  try {
    const claude = join(s.home, ".claude/skills");
    const dest = olderCopy(claude);
    // A cargo wrapper that edits the copy during the build, after the
    // installer has classified it as an untouched upgrade.
    fakeTool(s.fakebin, "cargo", [
      "#!/bin/bash",
      'if [[ "$1" == build ]]; then printf "edited during build\\n" >> "$EDIT_DURING_BUILD"; fi',
      'exec "$REAL_CARGO" "$@"',
    ]);
    const r = s.run(["--skill=copy"], installer, {
      EDIT_DURING_BUILD: join(dest, "SKILL.md"),
      REAL_CARGO: realCargo,
    });
    expect(r.status).toBe(1);
    expect(r.err).toContain("skill conflict");
    expect(readFileSync(join(dest, "SKILL.md"), "utf8")).toStartWith(
      "older skill\nedited during build\n",
    );
    expect(readdirSync(claude)).toEqual(["gh-wait"]);
    expect(existsSync(join(s.prefix, ".gh-wait-runtime"))).toBe(true);
  } finally {
    s.done();
  }
}, 120000);

it("prints where the parked earlier copy is when neither the new nor the old copy can be moved into place", () => {
  const s = sandbox();
  failingMv(s.fakebin);
  try {
    const claude = join(s.home, ".claude/skills");
    olderCopy(claude);
    const r = s.run(["--skill=copy"], installer, {
      MV_FAIL: "*/.gh-wait-skill.*|*/.gh-wait-skill-old.*/prev",
    });
    expect(r.status).toBe(1);
    expect(r.err).not.toContain("was restored");
    const m = r.err.match(/previous copy is preserved at (\S+)/);
    expect(m).not.toBeNull();
    expect(m?.[1]).toStartWith(join(claude, ".gh-wait-skill-old."));
    expect(readFileSync(join(m?.[1] ?? "", "SKILL.md"), "utf8")).toBe(
      "older skill\n",
    );
  } finally {
    s.done();
  }
}, 120000);

it("prints where an edited earlier copy is when it cannot be put back", () => {
  const s = sandbox();
  failingMv(s.fakebin);
  try {
    const claude = join(s.home, ".claude/skills");
    const dest = olderCopy(claude);
    fakeTool(s.fakebin, "cargo", [
      "#!/bin/bash",
      'if [[ "$1" == build ]]; then printf "edited during build\\n" >> "$EDIT_DURING_BUILD"; fi',
      'exec "$REAL_CARGO" "$@"',
    ]);
    const r = s.run(["--skill=copy"], installer, {
      EDIT_DURING_BUILD: join(dest, "SKILL.md"),
      REAL_CARGO: realCargo,
      MV_FAIL: "*/.gh-wait-skill-old.*/prev",
    });
    expect(r.status).toBe(1);
    const m = r.err.match(/previous copy is preserved at (\S+)/);
    expect(m).not.toBeNull();
    expect(readFileSync(join(m?.[1] ?? "", "SKILL.md"), "utf8")).toStartWith(
      "older skill\nedited during build\n",
    );
  } finally {
    s.done();
  }
}, 120000);

it("refuses a skill destination that overlaps the runtime prefix, before writing", () => {
  const s = sandbox();
  try {
    const claude = join(s.home, ".claude/skills");
    const codex = join(s.home, ".codex/skills");
    mkdirSync(claude, { recursive: true });
    mkdirSync(codex, { recursive: true });
    for (const prefix of [join(claude, "gh-wait"), codex]) {
      const r = s.run(["--skill=copy", "--prefix", prefix]);
      expect(r.status).toBe(1);
      expect(r.err).toContain("overlaps --prefix");
    }
    expect(readdirSync(claude)).toEqual([]);
    expect(readdirSync(codex)).toEqual([]);
    expect(existsSync(s.bin)).toBe(false);
  } finally {
    s.done();
  }
}, 120000);

it("removes the unused skill stage when an edited copy is kept, even when another directory follows", () => {
  const s = sandbox();
  try {
    const claude = join(s.home, ".claude/skills");
    const codex = join(s.home, ".codex/skills");
    const dest = olderCopy(claude);
    mkdirSync(codex, { recursive: true });
    fakeTool(s.fakebin, "cargo", [
      "#!/bin/bash",
      'if [[ "$1" == build ]]; then printf "edited during build\\n" >> "$EDIT_DURING_BUILD"; fi',
      'exec "$REAL_CARGO" "$@"',
    ]);
    const r = s.run(["--skill=copy"], installer, {
      EDIT_DURING_BUILD: join(dest, "SKILL.md"),
      REAL_CARGO: realCargo,
    });
    expect(r.status).toBe(1);
    expect(readdirSync(claude)).toEqual(["gh-wait"]);
    expect(readdirSync(codex)).toEqual(["gh-wait"]);
  } finally {
    s.done();
  }
}, 120000);

it("refuses a skill destination that overlaps the bin directory, before writing", () => {
  const s = sandbox();
  try {
    const claude = join(s.home, ".claude/skills");
    mkdirSync(claude, { recursive: true });
    for (const bin of [join(claude, "gh-wait/bin"), claude]) {
      const r = s.run(["--skill=copy", "--bin-dir", bin]);
      expect(r.status).toBe(1);
      expect(r.err).toContain("overlaps --bin-dir");
    }
    expect(readdirSync(claude)).toEqual([]);
    expect(existsSync(s.prefix)).toBe(false);
  } finally {
    s.done();
  }
}, 120000);

it("resolves a symlink reached through .. before comparing the prefix with skill destinations", () => {
  const s = sandbox();
  try {
    const claude = join(s.home, ".claude/skills");
    mkdirSync(claude, { recursive: true });
    symlinkSync(claude, join(s.home, "alias"));
    // A template string: join() would normalize the .. away.
    const r = s.run([
      "--skill=copy",
      "--prefix",
      `${s.home}/new/../alias/gh-wait`,
    ]);
    expect(r.status).toBe(1);
    expect(r.err).toContain("overlaps --prefix");
    expect(readdirSync(claude)).toEqual([]);
  } finally {
    s.done();
  }
}, 120000);
