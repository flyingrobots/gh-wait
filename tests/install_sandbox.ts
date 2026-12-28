import {
  chmodSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  realpathSync,
  rmSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { homedir, tmpdir } from "node:os";
import { join, resolve } from "node:path";

// Every installer test runs install.sh against a temporary HOME, prefix and
// bin directory. PATH holds only system directories, a minimal Rust toolchain
// symlink directory (cargo, rustc, rustup) and a per-test fake bin directory,
// so neither Bun nor a real sync-agents or gh on this machine is reached.
export const repo = resolve(".");
export const installer = join(repo, "install.sh");

function resolveTool(name: string): string {
  const found = Bun.which(name);
  if (!found) {
    throw new Error(`installer test requires ${name} on PATH`);
  }
  return found;
}

export const realCargo = resolveTool("cargo");
const realRustc = resolveTool("rustc");
const realRustup = Bun.which("rustup");
const hostCargoHome = process.env.CARGO_HOME ?? join(homedir(), ".cargo");
const hostRustupHome = process.env.RUSTUP_HOME ?? join(homedir(), ".rustup");

let ownedTargetDir: string | undefined;
function sharedTargetDir(): string {
  if (process.env.CARGO_TARGET_DIR) {
    return process.env.CARGO_TARGET_DIR;
  }
  if (!ownedTargetDir) {
    ownedTargetDir = realpathSync(
      mkdtempSync(join(tmpdir(), "gh-wait-install-target-")),
    );
    process.on("exit", () => {
      if (ownedTargetDir) {
        rmSync(ownedTargetDir, { recursive: true, force: true });
      }
    });
  }
  return ownedTargetDir;
}

export function sandbox() {
  const root = realpathSync(mkdtempSync(join(tmpdir(), "gh-wait-install-")));
  const home = join(root, "home");
  const fakebin = join(root, "fakebin");
  const toolbin = join(root, "toolbin");
  const cargoHome = join(root, "cargo-home");
  mkdirSync(home);
  mkdirSync(fakebin);
  mkdirSync(toolbin);
  mkdirSync(cargoHome);
  for (const cacheDir of ["registry", "git"]) {
    const hostCache = join(hostCargoHome, cacheDir);
    if (existsSync(hostCache)) {
      symlinkSync(hostCache, join(cargoHome, cacheDir));
    }
  }
  symlinkSync(realCargo, join(toolbin, "cargo"));
  symlinkSync(realRustc, join(toolbin, "rustc"));
  if (realRustup) {
    symlinkSync(realRustup, join(toolbin, "rustup"));
  }
  const env: Record<string, string> = {
    HOME: home,
    XDG_STATE_HOME: join(root, "state"),
    CARGO_HOME: cargoHome,
    RUSTUP_HOME: hostRustupHome,
    CARGO_TARGET_DIR: sharedTargetDir(),
    PATH: [fakebin, toolbin, "/usr/bin", "/bin"].join(":"),
  };
  return {
    root,
    home,
    fakebin,
    prefix: join(home, ".gh-wait"),
    bin: join(home, ".local/bin"),
    run: (
      args: string[],
      script = installer,
      extra: Record<string, string> = {},
    ) => {
      const p = Bun.spawnSync(["bash", script, ...args], {
        cwd: root,
        env: { ...env, ...extra },
        stdin: "ignore",
        timeout: 120000,
      });
      return {
        status: p.exitCode,
        out: p.stdout.toString(),
        err: p.stderr.toString(),
      };
    },
    done: () => rmSync(root, { recursive: true, force: true }),
  };
}

/**
 * Put an `mv` on the sandbox PATH that fails when its source path matches one
 * of the `|`-separated shell patterns in MV_FAIL, and otherwise runs /bin/mv.
 * This injects a failure at a chosen step of the installer's runtime swap.
 */
export function failingMv(fakebin: string) {
  const script = [
    "#!/bin/bash",
    'src=""',
    'for a in "$@"; do case "$a" in -*) ;; *) src="$a"; break ;; esac; done',
    "IFS='|' read -r -a pats <<< \"${MV_FAIL:-}\"",
    'for p in "${pats[@]}"; do',
    '  if [[ -n "$p" && "$src" == $p ]]; then echo "mv: injected failure for $src" >&2; exit 1; fi',
    "done",
    'exec /bin/mv "$@"',
    "",
  ].join("\n");
  writeFileSync(join(fakebin, "mv"), script);
  chmodSync(join(fakebin, "mv"), 0o755);
}

/** Put an executable script named `name` on the sandbox PATH. */
export function fakeTool(fakebin: string, name: string, lines: string[]) {
  writeFileSync(join(fakebin, name), [...lines, ""].join("\n"));
  chmodSync(join(fakebin, name), 0o755);
}

/**
 * The skill digest exactly as install.sh computes it: its own sha256 and
 * skill_digest functions are extracted and run, so the test follows any
 * change to the digest format. It runs under /bin/bash, the shell install.sh
 * gets in the sandbox, and passes the sed script as an argument: bash 3.2
 * brace-expands a {…,…} inside nested quotes in "$(…)", which mangled it.
 */
export function skillDigest(dir: string) {
  const p = Bun.spawnSync([
    "/bin/bash",
    "-c",
    'set -e; eval "$(sed -n "$3" "$1")"; SKILL_MARKER_NAME=.gh-wait-skill; skill_digest "$2"',
    "_",
    installer,
    dir,
    "/^sha256() {/,/^}/p;/^skill_digest() {/,/^}/p",
  ]);
  if (p.exitCode !== 0) throw Error(p.stderr.toString());
  return p.stdout.toString().trim();
}
