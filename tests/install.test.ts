import { it, expect } from "bun:test";
import {
  chmodSync,
  copyFileSync,
  cpSync,
  existsSync,
  lstatSync,
  mkdirSync,
  readFileSync,
  readdirSync,
  readlinkSync,
  realpathSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { dirname, join } from "node:path";
import { z } from "zod";
import { fakeTool, installer, repo, sandbox } from "./install_sandbox.ts";

const sha = "a".repeat(40);
const url = "https://github.com/flyingrobots/bijou/pull/1238";
const version = z
  .object({
    workspace: z.object({ package: z.object({ version: z.string() }) }),
  })
  .parse(Bun.TOML.parse(readFileSync(join(repo, "Cargo.toml"), "utf8")))
  .workspace.package.version;
const marker = z.object({
  product: z.literal("gh-wait"),
  kind: z.literal("runtime"),
  version: z.string(),
  commit: z.string(),
  dirty: z.boolean(),
});

function waitWith(exe: string, cwd: string) {
  const fixtures = join(cwd, "fixtures");
  mkdirSync(fixtures, { recursive: true });
  copyFileSync(join(repo, "tests/fixtures/gh"), join(fixtures, "gh"));
  chmodSync(join(fixtures, "gh"), 0o755);
  return Bun.spawnSync(
    [exe, "checks", url, "--head", sha, "--timeout", "4", "--human"],
    {
      cwd,
      timeout: 10000,
      env: {
        PATH: [fixtures, dirname(process.execPath), "/usr/bin", "/bin"].join(
          ":",
        ),
        HOME: cwd,
        XDG_STATE_HOME: join(cwd, "state"),
        PARLEY_VOUS_HISTORY: join(cwd, "history"),
        SCENARIO: "change",
      },
    },
  );
}

const skillDirs = (home: string) => [
  join(home, ".claude/skills"),
  join(home, ".codex/skills"),
  join(home, ".config/opencode/skills"),
];

it("installs standalone binaries into the prefix and links them from the bin directory", () => {
  const s = sandbox();
  try {
    const r = s.run(["--skill=none"]);
    expect(r.err).toBe("");
    expect(r.status).toBe(0);
    for (const name of ["gh-wait", "gh-wait-view"]) {
      const link = join(s.bin, name);
      expect(lstatSync(link).isSymbolicLink()).toBe(true);
      expect(readlinkSync(link)).toBe(join(s.prefix, "bin", name));
      const bytes = readFileSync(join(s.prefix, "bin", name));
      expect(bytes.subarray(0, 2).toString()).not.toBe("#!");
      expect(bytes.includes(repo)).toBe(false);
    }
    const m = marker.parse(
      JSON.parse(readFileSync(join(s.prefix, ".gh-wait-runtime"), "utf8")),
    );
    expect(m.version).toBe(version);
    expect(m.commit).toBe(
      Bun.spawnSync(["git", "-C", repo, "rev-parse", "HEAD"])
        .stdout.toString()
        .trim(),
    );
    expect(r.out).toContain(`export PATH="${s.bin}:$PATH"`);
    const view = Bun.spawnSync([join(s.bin, "gh-wait-view"), "--help"], {
      cwd: s.root,
    });
    expect(view.stdout.toString()).toStartWith("gh-wait-view [--history DIR]");
    // A copy outside the prefix, run from an unrelated directory, still waits.
    const away = join(s.root, "away");
    mkdirSync(away);
    copyFileSync(join(s.prefix, "bin/gh-wait"), join(away, "gh-wait"));
    chmodSync(join(away, "gh-wait"), 0o755);
    const p = waitWith(join(away, "gh-wait"), away);
    expect(p.stdout.toString()).toContain("passed");
    expect(p.exitCode).toBe(0);
  } finally {
    s.done();
  }
}, 120000);

it("re-installs idempotently, leaving no staging or backup directories", () => {
  const s = sandbox();
  try {
    expect(s.run(["--skill=none"]).status).toBe(0);
    const before = readdirSync(s.home).sort();
    const again = s.run(["--skill=none"]);
    expect(again.err).toBe("");
    expect(again.status).toBe(0);
    expect(readdirSync(s.home).sort()).toEqual(before);
    expect(readdirSync(s.bin).sort()).toEqual(["gh-wait", "gh-wait-view"]);
    expect(readlinkSync(join(s.bin, "gh-wait"))).toBe(
      join(s.prefix, "bin/gh-wait"),
    );
    expect(existsSync(join(s.prefix, ".gh-wait-runtime"))).toBe(true);
  } finally {
    s.done();
  }
}, 120000);

it("refuses an unrecognized file at a bin path, and with --replace-bin moves it aside instead of deleting it", () => {
  const s = sandbox();
  try {
    mkdirSync(s.bin, { recursive: true });
    writeFileSync(join(s.bin, "gh-wait-view"), "mine\n");
    const r = s.run(["--skill=none"]);
    expect(r.status).toBe(1);
    expect(r.err).toContain("--replace-bin");
    expect(readFileSync(join(s.bin, "gh-wait-view"), "utf8")).toBe("mine\n");
    expect(existsSync(s.prefix)).toBe(false);
    expect(existsSync(join(s.bin, "gh-wait"))).toBe(false);
    const forced = s.run(["--skill=none", "--replace-bin"]);
    expect(forced.status).toBe(0);
    expect(readlinkSync(join(s.bin, "gh-wait-view"))).toBe(
      join(s.prefix, "bin/gh-wait-view"),
    );
    const backups = readdirSync(s.bin).filter((n) =>
      n.startsWith("gh-wait-view.backup-"),
    );
    expect(backups.length).toBe(1);
    expect(readFileSync(join(s.bin, backups[0] ?? ""), "utf8")).toBe("mine\n");
    expect(forced.out).toContain(join(s.bin, backups[0] ?? ""));
  } finally {
    s.done();
  }
}, 120000);

it("refuses a dangerous prefix before changing anything", () => {
  const s = sandbox();
  try {
    const file = join(s.root, "a-file");
    writeFileSync(file, "x");
    const populated = join(s.root, "populated");
    mkdirSync(populated);
    writeFileSync(join(populated, "keep"), "keep");
    for (const prefix of [s.home, "/", file, populated]) {
      const r = s.run(["--skill=none", "--prefix", prefix]);
      expect(r.status).toBe(1);
      expect(r.err).toContain("refusing");
    }
    expect(readdirSync(populated)).toEqual(["keep"]);
    expect(existsSync(s.bin)).toBe(false);
    const replaced = s.run([
      "--skill=none",
      "--prefix",
      populated,
      "--replace-runtime",
    ]);
    expect(replaced.status).toBe(0);
    expect(existsSync(join(populated, ".gh-wait-runtime"))).toBe(true);
    const backups = readdirSync(s.root).filter((n) =>
      n.startsWith("populated.backup-"),
    );
    expect(backups.length).toBe(1);
    expect(readdirSync(join(s.root, backups[0] ?? ""))).toEqual(["keep"]);
  } finally {
    s.done();
  }
}, 120000);

it("copies the skill into every detected agent skills directory and reports a changed one as a conflict", () => {
  const s = sandbox();
  try {
    for (const dir of skillDirs(s.home)) mkdirSync(dir, { recursive: true });
    const r = s.run(["--skill=copy"]);
    expect(r.status).toBe(0);
    const source = readFileSync(join(repo, "skills/gh-wait/SKILL.md"), "utf8");
    for (const dir of skillDirs(s.home))
      expect(readFileSync(join(dir, "gh-wait/SKILL.md"), "utf8")).toBe(source);
    expect(existsSync(join(s.home, ".agents"))).toBe(false);
    expect(existsSync(join(s.home, ".gemini"))).toBe(false);
    expect(
      readFileSync(join(s.prefix, "skills/gh-wait/SKILL.md"), "utf8"),
    ).toBe(source);
    expect(s.run(["--skill=copy"]).status).toBe(0);
    const [claude] = skillDirs(s.home);
    const edited = join(claude ?? "", "gh-wait/SKILL.md");
    writeFileSync(edited, "my notes\n");
    // A sentinel in the runtime shows the conflict stopped the install before
    // the prefix was replaced.
    writeFileSync(join(s.prefix, "sentinel"), "old");
    const conflict = s.run(["--skill=copy"]);
    expect(conflict.status).toBe(1);
    expect(conflict.err).toContain("conflict");
    expect(conflict.err).toContain("nothing was installed");
    expect(readFileSync(edited, "utf8")).toBe("my notes\n");
    expect(existsSync(join(s.prefix, "sentinel"))).toBe(true);
    const forced = s.run(["--skill=copy", "--force-skill"]);
    expect(forced.status).toBe(0);
    expect(readFileSync(edited, "utf8")).toBe(source);
    const kept = readdirSync(claude ?? "").filter((n) =>
      n.startsWith("gh-wait.backup-"),
    );
    expect(kept.length).toBe(1);
    expect(
      readFileSync(join(claude ?? "", kept[0] ?? "", "SKILL.md"), "utf8"),
    ).toBe("my notes\n");
  } finally {
    s.done();
  }
}, 120000);

it("hands the prefix copy of the skill to agent-hub when asked to", () => {
  const s = sandbox();
  try {
    const record = join(s.root, "sync-agents.args");
    writeFileSync(
      join(s.fakebin, "sync-agents"),
      `#!/bin/sh\nprintf '%s\\n' "$@" > '${record}'\n`,
    );
    chmodSync(join(s.fakebin, "sync-agents"), 0o755);
    for (const dir of skillDirs(s.home)) mkdirSync(dir, { recursive: true });
    const r = s.run(["--skill=agent-hub"]);
    expect(r.status).toBe(0);
    expect(readFileSync(record, "utf8").trim().split("\n")).toEqual([
      "--human",
      "--skill",
      join(s.prefix, "skills/gh-wait"),
    ]);
    for (const dir of skillDirs(s.home))
      expect(existsSync(join(dir, "gh-wait"))).toBe(false);
  } finally {
    s.done();
  }
}, 120000);

it("installs no skill with --skill=none, or when asked without a terminal", () => {
  const s = sandbox();
  try {
    const record = join(s.root, "sync-agents.args");
    writeFileSync(
      join(s.fakebin, "sync-agents"),
      `#!/bin/sh\necho called > '${record}'\n`,
    );
    chmodSync(join(s.fakebin, "sync-agents"), 0o755);
    for (const dir of skillDirs(s.home)) mkdirSync(dir, { recursive: true });
    expect(s.run(["--skill=none"]).status).toBe(0);
    const asked = s.run([]);
    expect(asked.status).toBe(0);
    expect(asked.out).toContain("no terminal");
    expect(existsSync(record)).toBe(false);
    for (const dir of skillDirs(s.home)) expect(readdirSync(dir)).toEqual([]);
  } finally {
    s.done();
  }
}, 120000);

it("builds with cargo --release --locked from a lone checkout without touching it on failure", () => {
  const s = sandbox();
  try {
    // A lone Rust checkout; a fake cargo records what the installer asks of it
    // and stops the run, so no real build is needed.
    const lone = join(s.root, "src-tree/gh-wait");
    mkdirSync(lone, { recursive: true });
    for (const f of ["install.sh", "Cargo.toml", "Cargo.lock"])
      copyFileSync(join(repo, f), join(lone, f));
    const log = join(s.root, "cargo.log");
    fakeTool(s.fakebin, "cargo", [
      "#!/bin/sh",
      `printf '%s\\n' "$*" >> '${log}'`,
      "exit 1",
    ]);
    const r = s.run(["--skill=none"], join(lone, "install.sh"), {
      CARGO_TARGET_DIR: "",
    });
    expect(r.err).not.toContain("parley-vous");
    const cmd = readFileSync(log, "utf8").trim();
    expect(cmd).toContain("build");
    expect(cmd).toContain("--release");
    expect(cmd).toContain("--locked");
    expect(cmd).toContain("--bin gh-wait");
    expect(cmd).toContain("--bin gh-wait-view");
    expect(r.status).not.toBe(0);
    expect(readdirSync(join(s.root, "src-tree"))).toEqual(["gh-wait"]);
    expect(existsSync(join(lone, "target"))).toBe(false);
    expect(existsSync(s.prefix)).toBe(false);
  } finally {
    s.done();
  }
}, 120000);

it("refuses to build when cargo is missing from PATH", () => {
  const s = sandbox();
  try {
    const noCargoBin = join(s.root, "no-cargo-bin");
    mkdirSync(noCargoBin);
    for (const tool of [
      "awk",
      "basename",
      "bash",
      "cat",
      "chmod",
      "cp",
      "date",
      "dirname",
      "env",
      "find",
      "git",
      "grep",
      "head",
      "id",
      "ln",
      "ls",
      "mkdir",
      "mktemp",
      "mv",
      "pwd",
      "readlink",
      "rm",
      "rmdir",
      "sed",
      "sh",
      "sort",
      "tail",
      "tr",
      "uname",
    ]) {
      const located = Bun.which(tool);
      if (located) {
        symlinkSync(located, join(noCargoBin, tool));
      }
    }
    const r = s.run(["--skill=none"], installer, {
      PATH: noCargoBin,
    });
    expect(r.status).toBe(1);
    expect(r.err).toContain("Rust/Cargo is required");
    expect(existsSync(s.prefix)).toBe(false);
  } finally {
    s.done();
  }
}, 120000);

it("refuses CARGO_TARGET_DIR overlapping --prefix and resolves rustc -vV inside the checkout", () => {
  const s = sandbox();
  try {
    const { tree } = committedCheckout(s);
    const bad = s.run(["--skill=none"], join(tree, "install.sh"), {
      CARGO_TARGET_DIR: join(s.prefix, "cache"),
    });
    expect(bad.status).toBe(1);
    expect(bad.err).toContain("CARGO_TARGET_DIR");
    expect(existsSync(s.prefix)).toBe(false);

    const rustcCwdLog = join(s.root, "rustc-cwd.log");
    fakeTool(s.fakebin, "rustc", [
      "#!/bin/bash",
      `pwd -P > "${rustcCwdLog}"`,
      'echo "host: x86_64-unknown-linux-gnu"',
    ]);
    const ok = s.run(["--skill=none"], join(tree, "install.sh"), {
      CARGO_TARGET_DIR: join(s.root, "external-target"),
    });
    expect(ok.status).toBe(0);
    expect(readFileSync(rustcCwdLog, "utf8").trim()).toBe(realpathSync(tree));
  } finally {
    s.done();
  }
}, 120000);

/**
 * A committed minimal Rust checkout with a fake cargo that writes build
 * artifacts into --target-dir and emits stub binaries that identify themselves.
 */
function committedCheckout(s: ReturnType<typeof sandbox>) {
  const tree = join(s.root, "src-tree/gh-wait");
  mkdirSync(join(tree, "crates/gh-wait-cli/src"), { recursive: true });
  writeFileSync(join(tree, "crates/gh-wait-cli/src/main.rs"), "fn main() {}\n");
  for (const f of ["install.sh", "Cargo.toml", "Cargo.lock"])
    copyFileSync(join(repo, f), join(tree, f));
  cpSync(join(repo, "skills/gh-wait"), join(tree, "skills/gh-wait"), {
    recursive: true,
  });
  const log = join(s.root, "compiled.log");
  const flagsLog = join(s.root, "rustflags.log");
  fakeTool(s.fakebin, "cargo", [
    "#!/bin/bash",
    '[[ "$1" == build ]] || exit 0',
    'target_dir=""',
    'target=""',
    "bins=()",
    "while [[ $# -gt 0 ]]; do",
    '  case "$1" in',
    '    --target-dir) target_dir="$2"; shift ;;',
    '    --target) target="$2"; shift ;;',
    '    --bin) bins+=("$2"); shift ;;',
    "  esac",
    "  shift",
    "done",
    '[[ -n "$target_dir" ]] || { echo "missing --target-dir" >&2; exit 1; }',
    `printf '%s\\n' "\${CARGO_ENCODED_RUSTFLAGS:-}" > '${flagsLog}'`,
    'out_dir="$target_dir/${target:+$target/}release"',
    'mkdir -p "$out_dir"',
    'echo scrap > "$target_dir/.build-artifact"',
    'for name in "${bins[@]}"; do',
    `  echo "$name" >> '${log}'`,
    '  cat > "$out_dir/$name" <<EOF',
    "#!/bin/sh",
    'echo \'$name "tool":"$name"\'',
    "EOF",
    '  chmod +x "$out_dir/$name"',
    "done",
  ]);
  const git = (...args: string[]) => {
    const p = Bun.spawnSync(["git", "-C", tree, ...args], {
      env: {
        PATH: "/usr/bin:/bin",
        HOME: s.home,
        GIT_AUTHOR_NAME: "t",
        GIT_AUTHOR_EMAIL: "t@example.com",
        GIT_COMMITTER_NAME: "t",
        GIT_COMMITTER_EMAIL: "t@example.com",
      },
    });
    if (p.exitCode !== 0) throw Error(p.stderr.toString());
    return p.stdout.toString();
  };
  git("init", "-q");
  git("add", ".");
  git("commit", "-q", "-m", "checkout");
  return {
    tree,
    status: () => git("status", "--porcelain"),
    compiled: () => readFileSync(log, "utf8").trim().split("\n"),
    rustflags: () => readFileSync(flagsLog, "utf8").trim(),
    marker: () =>
      marker.parse(
        JSON.parse(readFileSync(join(s.prefix, ".gh-wait-runtime"), "utf8")),
      ),
  };
}

it("leaves a clean checkout clean when Cargo writes build artifacts to the stage target dir", () => {
  const s = sandbox();
  try {
    const c = committedCheckout(s);
    const r = s.run(["--skill=none"], join(c.tree, "install.sh"), {
      CARGO_TARGET_DIR: "",
    });
    expect(r.err).toBe("");
    expect(r.status).toBe(0);
    expect(c.compiled()).toEqual(["gh-wait", "gh-wait-view"]);
    expect(c.rustflags()).toContain(`--remap-path-prefix=${c.tree}=/gh-wait`);
    expect(c.status()).toBe("");
    expect(existsSync(join(c.tree, "target"))).toBe(false);
    expect(readdirSync(s.prefix).sort()).toEqual([
      ".gh-wait-runtime",
      "bin",
      "skills",
    ]);
  } finally {
    s.done();
  }
}, 120000);

it("records a clean checkout as clean when building into the stage target dir", () => {
  const s = sandbox();
  try {
    const c = committedCheckout(s);
    const r = s.run(["--skill=none"], join(c.tree, "install.sh"), {
      CARGO_TARGET_DIR: "",
    });
    expect(r.status).toBe(0);
    expect(c.marker().dirty).toBe(false);
  } finally {
    s.done();
  }
}, 120000);

it("records a checkout with uncommitted changes as dirty", () => {
  const s = sandbox();
  try {
    const c = committedCheckout(s);
    writeFileSync(
      join(c.tree, "crates/gh-wait-cli/src/main.rs"),
      "fn main() { /* edited */ }\n",
    );
    const r = s.run(["--skill=none"], join(c.tree, "install.sh"), {
      CARGO_TARGET_DIR: "",
    });
    expect(r.status).toBe(0);
    expect(c.marker().dirty).toBe(true);
  } finally {
    s.done();
  }
}, 120000);

it("checks every destination before invoking cargo in a source checkout", () => {
  const s = sandbox();
  try {
    const tree = join(s.root, "src-tree");
    const lone = join(tree, "gh-wait");
    mkdirSync(join(lone, "skills"), { recursive: true });
    for (const f of ["install.sh", "Cargo.toml", "Cargo.lock"])
      copyFileSync(join(repo, f), join(lone, f));
    cpSync(join(repo, "skills/gh-wait"), join(lone, "skills/gh-wait"), {
      recursive: true,
    });
    const cargoLog = join(s.root, "cargo-called.log");
    fakeTool(s.fakebin, "cargo", [
      "#!/bin/sh",
      `echo called >> '${cargoLog}'`,
      "exit 1",
    ]);
    const script = join(lone, "install.sh");
    const claude = join(s.home, ".claude/skills");
    mkdirSync(join(claude, "gh-wait"), { recursive: true });
    writeFileSync(join(claude, "gh-wait/SKILL.md"), "someone else's\n");
    mkdirSync(s.bin, { recursive: true });
    writeFileSync(join(s.bin, "gh-wait"), "mine\n");
    for (const [args, reason] of [
      [["--skill=none", "--prefix", s.home], "unsafe --prefix"],
      [["--skill=none"], "--replace-bin"],
      [["--skill=agent-hub", "--replace-bin"], "agent-hub is not installed"],
      [["--skill=copy", "--replace-bin"], "skill conflict"],
    ] as const) {
      const r = s.run([...args], script);
      expect(r.status).toBe(1);
      expect(r.err).toContain(reason);
      expect(r.err).not.toContain("parley-vous");
    }
    expect(existsSync(cargoLog)).toBe(false);
    expect(readdirSync(tree)).toEqual(["gh-wait"]);
    expect(existsSync(join(lone, "target"))).toBe(false);
    expect(existsSync(s.prefix)).toBe(false);
    expect(readFileSync(join(s.bin, "gh-wait"), "utf8")).toBe("mine\n");
  } finally {
    s.done();
  }
}, 120000);

it("refuses a bin directory inside the prefix, or a prefix at a link path, before writing", () => {
  const s = sandbox();
  try {
    const cases: [string[], string][] = [
      [["--bin-dir", join(s.prefix, "bin")], "inside --prefix"],
      [["--bin-dir", s.prefix], "inside --prefix"],
      [["--prefix", join(s.bin, "gh-wait")], "link path"],
      [["--prefix", join(s.bin, "gh-wait-view/rt")], "link path"],
    ];
    for (const [args, reason] of cases) {
      const r = s.run(["--skill=none", ...args]);
      expect(r.status).toBe(1);
      expect(r.err).toContain(reason);
    }
    expect(readdirSync(s.home)).toEqual([]);
  } finally {
    s.done();
  }
}, 120000);

it("refuses an unwritable bin directory or prefix parent before writing, keeping an installed runtime", () => {
  const s = sandbox();
  const locked = join(s.root, "locked");
  try {
    expect(s.run(["--skill=none"]).status).toBe(0);
    writeFileSync(join(s.prefix, "sentinel"), "previous");
    mkdirSync(locked);
    chmodSync(locked, 0o555);
    const bin = s.run(["--skill=none", "--bin-dir", join(locked, "bin")]);
    expect(bin.status).toBe(1);
    expect(bin.err).toContain("bin directory");
    expect(readFileSync(join(s.prefix, "sentinel"), "utf8")).toBe("previous");
    const prefix = s.run(["--skill=none", "--prefix", join(locked, "rt")]);
    expect(prefix.status).toBe(1);
    expect(prefix.err).toContain("parent of --prefix");
    expect(readdirSync(locked)).toEqual([]);
    expect(
      readdirSync(s.home).filter((n) => n.startsWith(".gh-wait-")),
    ).toEqual([]);
  } finally {
    chmodSync(locked, 0o755);
    s.done();
  }
}, 120000);

it("resolves .. after a missing directory before checking destinations", () => {
  // Template strings, not join(): join() would normalize the .. away.
  const s = sandbox();
  try {
    const home = s.run(["--skill=none", "--prefix", `${s.home}/new/..`]);
    expect(home.status).toBe(1);
    expect(home.err).toContain("unsafe --prefix");
    const bin = s.run([
      "--skill=none",
      "--prefix",
      join(s.home, "runtime"),
      "--bin-dir",
      `${s.home}/new/../runtime/bin`,
    ]);
    expect(bin.status).toBe(1);
    expect(bin.err).toContain("inside --prefix");
    expect(readdirSync(s.home)).toEqual([]);
  } finally {
    s.done();
  }
}, 120000);

it("never moves a replaced entry onto an existing backup", () => {
  const s = sandbox();
  try {
    // Pin the timestamp so an earlier backup with the same name exists, as it
    // would for a second installer started in the same second.
    fakeTool(s.fakebin, "date", [
      "#!/bin/bash",
      'if [[ "$*" == *"%Y%m%dT%H%M%SZ"* ]]; then echo 20261216T000000Z; else exec /bin/date "$@"; fi',
    ]);
    mkdirSync(s.bin, { recursive: true });
    writeFileSync(join(s.bin, "gh-wait.backup-20261216T000000Z"), "earlier\n");
    writeFileSync(join(s.bin, "gh-wait"), "original\n");
    const populated = join(s.root, "populated");
    mkdirSync(join(s.root, "populated.backup-20261216T000000Z"));
    mkdirSync(populated);
    writeFileSync(join(populated, "keep"), "keep");
    const r = s.run([
      "--skill=none",
      "--replace-bin",
      "--replace-runtime",
      "--prefix",
      populated,
    ]);
    expect(r.status).toBe(0);
    const binBackups = readdirSync(s.bin)
      .filter((n) => n.startsWith("gh-wait.backup-"))
      .map((n) => readFileSync(join(s.bin, n), "utf8"))
      .sort();
    expect(binBackups).toEqual(["earlier\n", "original\n"]);
    expect(
      readdirSync(join(s.root, "populated.backup-20261216T000000Z")),
    ).toEqual([]);
    const runtimeBackups = readdirSync(s.root).filter(
      (n) =>
        n.startsWith("populated.backup-") &&
        n !== "populated.backup-20261216T000000Z",
    );
    expect(runtimeBackups.length).toBe(1);
    expect(readdirSync(join(s.root, runtimeBackups[0] ?? ""))).toEqual([
      "keep",
    ]);
  } finally {
    s.done();
  }
}, 120000);

it("rejects an unknown option and an unknown skill mode", () => {
  const s = sandbox();
  try {
    expect(s.run(["--bogus"]).status).toBe(2);
    expect(s.run(["--skill=maybe"]).status).toBe(2);
    expect(existsSync(s.prefix)).toBe(false);
  } finally {
    s.done();
  }
});

it("installs cleanly when CARGO_BUILD_TARGET is configured for the host target", () => {
  const s = sandbox();
  try {
    const rustcOut = Bun.spawnSync(["rustc", "-vV"], {
      stdin: "ignore",
    }).stdout.toString();
    const hostLine = rustcOut
      .split("\n")
      .find((line) => line.startsWith("host: "));
    const hostTriple = hostLine?.slice("host: ".length).trim();
    expect(hostTriple).toBeTruthy();

    const r = s.run(["--skill=none"], undefined, {
      CARGO_TARGET_DIR: join(s.root, "fresh-target"),
      CARGO_BUILD_TARGET: hostTriple!,
    });
    expect(r.status).toBe(0);
    expect(existsSync(join(s.bin, "gh-wait"))).toBe(true);
    expect(existsSync(join(s.bin, "gh-wait-view"))).toBe(true);
  } finally {
    s.done();
  }
}, 120000);
