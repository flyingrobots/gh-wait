---
title: Install, upgrade and uninstall gh-wait
summary: Put standalone gh-wait and gh-wait-view binaries on your PATH, add the agent skill, and remove them again.
type: how-to
created: 2026-12-15T22:45:00Z
updated: 2026-12-28T22:00:00-08:00
visibility: public
authors:
  - James Ross
  - Antigravity
---

# Install, upgrade and uninstall gh-wait

`install.sh` builds `gh-wait` and `gh-wait-view` as standalone native Rust executables with `cargo build --release --locked` and installs them into a runtime directory of their own. The installed binaries never refer back to the source checkout: you can delete, move or switch branches in the checkout and the installed commands keep working.

## Install

You need Git, [Rust and Cargo](https://rustup.rs) (`>=1.100`, pinned by `rust-toolchain.toml`), macOS or Linux, and network access to `crates.io` on the first build when dependencies are not yet cached. No Node, Bun or Docker installation is required. Run the runnable commands in Listing 1 to install both binaries and optionally install the agent skill.

```sh
git clone https://github.com/flyingrobots/gh-wait.git
cd gh-wait
./install.sh
```

_Listing 1. Runnable install of standalone binaries and the optional agent skill from a source checkout. Re-run `./install.sh` later to upgrade in place._

If you only need `gh-wait` without Rust or Cargo, install the prebuilt GitHub CLI extension with the runnable command in Listing 2.

```sh
gh extension install flyingrobots/gh-wait
```

_Listing 2. Runnable GitHub CLI extension installation (`gh wait ...`). Upgrade with `gh extension upgrade gh-wait`._

If you have Cargo and only need the binaries without the `~/.gh-wait` runtime layout or agent skill installer, install directly from Git using the runnable command in Listing 3.

```sh
cargo install --git https://github.com/flyingrobots/gh-wait.git --locked gh-wait gh-wait-view
```

_Listing 3. Runnable Cargo installation directly from Git. Add `--tag v0.2.0` to pin a release tag._

Confirm installation with `gh-wait --version` and `gh-wait-view --version` (or `gh wait --version` for the GitHub CLI extension).

## What it writes, in order

The installer checks every destination before it writes anything anywhere. Only when all of the [safety checks](#safety-checks) pass, including the skill questions and the skill conflict check, does it begin writing, in this order:

1. **Staging and build.** It runs `cargo build --release --locked` against the checkout read-only, writing build artifacts into `.gh-wait-stage.*/.build` beside the prefix (or `CARGO_TARGET_DIR` when you set one), so the source checkout is never modified. It remaps the checkout path (`--remap-path-prefix`) and strips symbols so the compiled binaries embed no checkout paths, copies both executables into `.gh-wait-stage.*/bin`, runs each one's `--help` from a scratch directory inside the stage, and stops if either does not identify itself. A failed install removes the staging directory. It then creates the bin directory if it does not exist.
2. **Runtime.** It writes the runtime marker and swaps the staged directory into the prefix. See [recovery](#recovery-from-a-failed-swap).
3. **Links.** It links each binary from the bin directory, first moving any entry you allowed with `--replace-bin` aside as `NAME.backup-TIMESTAMP.XXXXXX`. Only after both links succeed is the previous runtime deleted.
4. **Skill.** It installs the agent skill as you chose. A skill copy is staged in a `.gh-wait-skill.*` directory inside the skills directory, which is removed if the copy fails; an upgrade also parks the old copy briefly in a `.gh-wait-skill-old.*` directory there.

Staging directories, parked runtimes and replacement backups may also be created beside their respective destinations, as listed in Table 1.

| Path | Contents |
| --- | --- |
| `~/.gh-wait/bin/gh-wait`, `~/.gh-wait/bin/gh-wait-view` | The standalone executables |
| `~/.gh-wait/skills/gh-wait/` | The installed copy of the agent skill |
| `~/.gh-wait/.gh-wait-runtime` | JSON marker: product, version, source commit, whether the checkout had uncommitted changes, install time |
| `~/.local/bin/gh-wait`, `~/.local/bin/gh-wait-view` | Symbolic links to the executables |

_Table 1. Files and links created by a default `./install.sh` run. All paths stay isolated from the source checkout._

The installer never edits shell startup files. If the bin directory is not on `PATH`, it prints the `export PATH=...` line to add to your profile.

It deletes only what it can recognize as its own: its staging directories, an empty prefix directory before moving the new runtime in, the previous marked runtime once the new one is in place, and a skill copy that still matches the digest it recorded. Everything else it replaces (an unrecognized prefix, bin entry or skill directory) is moved aside as a `.backup-TIMESTAMP.XXXXXX` sibling and never deleted. `mktemp` picks the `XXXXXX` part, so two installers started in the same second never share a backup name.

## Options

Override the runtime prefix, symlink directory, skill mode, or replacement safeguards with the flags in Table 2.

| Option | Effect |
| --- | --- |
| `--prefix DIR` | Runtime directory instead of `~/.gh-wait`. `GH_WAIT_HOME` sets the same default. |
| `--bin-dir DIR` | Directory for the links instead of `~/.local/bin`. |
| `--skill MODE` | `ask` (the default), `agent-hub`, `copy` or `none`. See [the agent skill](#the-agent-skill). |
| `--force-skill` | Replace an existing, different `gh-wait` skill directory, moving the old one aside as `gh-wait.backup-TIMESTAMP.XXXXXX`. |
| `--replace-runtime` | Move an unrecognized populated prefix aside as `PREFIX.backup-TIMESTAMP.XXXXXX` and install in its place. |
| `--replace-bin` | Move an unrecognized file or link at a bin path aside as `NAME.backup-TIMESTAMP.XXXXXX` and link in its place. |

_Table 2. Command-line options accepted by `./install.sh`. Options that take a value also accept the `--option=value` form._

Run `./install.sh --help` to inspect the full option summary from the script itself.

## Safety checks

The installer refuses, and writes nothing, when any destination check fails:

- the prefix is `/`, your home directory, a directory that contains your home directory, or overlaps the source checkout;
- the prefix is a file or a symbolic link;
- the bin directory is the prefix or inside it, or the prefix is at (or inside) a link path such as `BIN_DIR/gh-wait`;
- the bin directory or the prefix's parent directory cannot be created or written, because it, or its nearest existing ancestor, is not a writable directory;
- the prefix is a populated directory without a valid `.gh-wait-runtime` marker, unless you pass `--replace-runtime`;
- a bin path holds a directory, or a file or link that does not point into a gh-wait runtime, unless you pass `--replace-bin` (a directory is never replaced);
- `--skill=agent-hub` is requested but agent-hub is not installed;
- a chosen skill destination (`SKILLS_DIR/gh-wait`) is the prefix or the bin directory, is inside either, or contains either;
- a chosen skills directory is not writable, or holds a `gh-wait` entry that differs from this skill and is not an unedited earlier copy, unless you pass `--force-skill`.

`agent-hub` applies its own conflict rules when `sync-agents` runs, which happens after the binaries are installed; if it fails, `gh-wait` stays installed and the installer exits `1`.

## Recovery from a failed swap

Replacing an existing runtime takes two moves, so the install is not atomic:

1. The previous runtime moves out of the prefix into a private `.gh-wait-old.*/prev` directory beside it. With `--replace-runtime` it moves to `PREFIX.backup-TIMESTAMP.XXXXXX` instead.
2. The staged runtime moves into the prefix.

Table 3 details how `./install.sh` handles failure at each step.

| Failure | Result |
| --- | --- |
| Step 1 fails | The previous runtime stays in the prefix. The installer says it was left in place. |
| Step 2 fails | The installer moves the previous runtime back and says it was restored. |
| Step 2 fails and moving back also fails | The previous runtime is kept where step 1 put it, never deleted, and the installer prints its path and the command to restore it, such as `mv '/home/you/.gh-wait-old.Ab12Cd/prev' '/home/you/.gh-wait'`. The prefix is absent, so the links dangle. |
| On upgrade, both steps succeed but linking fails | The new runtime is in the prefix. The previous runtime is kept in `.gh-wait-old.*/prev`, and the installer prints its path but no restore command. |

_Table 3. Failure recovery outcomes during runtime swap. The previous runtime is deleted only after the new one is in place and both links point at it._

When step 2 and the move back both fail, either run the printed `mv` command to put the previous runtime back, or run `./install.sh` again: with the prefix absent it installs normally and reports any `.gh-wait-old.*/prev` it finds. Delete that directory once the new install works.

When linking fails after both steps, the prefix holds the new runtime and no restore command is printed. Run `./install.sh` again to create the links, and delete the printed `.gh-wait-old.*` directory only after `gh-wait` and `gh-wait-view` run.

Recovery from injected move failures is tested. Signal interruption, SIGKILL and power-loss recovery remain unverified. The installation protocol does not claim crash durability.

## The agent skill

The skill at `skills/gh-wait` tells coding agents to use `gh-wait` whenever they would wait for pull request checks or a review bot. The installer copies it into the prefix first, so nothing it installs points at the checkout. Every question is asked before the build starts.

- **agent-hub**: if [agent-hub](https://github.com/flyingrobots/agent-hub) is installed (`sync-agents` is on `PATH`, or `~/.agent-hub` carries its runtime marker), `ask` mode asks "Use agent-hub to install the gh-wait skill?". On yes, or with `--skill=agent-hub`, it runs `sync-agents --human --skill ~/.gh-wait/skills/gh-wait`, adding `--force-skill` when you passed it.
- **copy**: otherwise, `ask` mode lists the agent skills directories that exist among `~/.claude/skills`, `~/.codex/skills`, `~/.agents/skills`, `~/.gemini/skills`, `~/.cursor/skills` and `${XDG_CONFIG_HOME:-~/.config}/opencode/skills`, and asks whether to install into all, each (asking per directory) or none. `--skill=copy` installs into all of them without asking. Directories that are the same physical directory (one a symlink to the other) get one copy. Each copy carries a `.gh-wait-skill` digest of its files and symbolic links, so a later install can upgrade a copy you have not edited. Any other differing `gh-wait` entry is a conflict that stops the install before anything is written; pass `--force-skill` to move it aside instead. An upgrade parks the old copy and checks it again before the new one moves in: a copy edited while the installer ran is put back and reported as a conflict, and the installer exits `1` with `gh-wait` itself installed. The parked copy is deleted only after the new one is in place. If a copy cannot be moved back, the installer prints where the parked copy is (`.gh-wait-skill-old.*/prev` in the skills directory).
- **none**: `--skill=none` installs no skill. Without a terminal, `ask` behaves as `none` and says so.

Choosing `--skill=none` leaves the skill bundled at `~/.gh-wait/skills/gh-wait` so you can copy or register it later.

## Upgrade

Pull the new revision of `gh-wait` and run `./install.sh` again (or run `gh extension upgrade gh-wait` if you installed the GitHub CLI extension). Re-running `./install.sh` is idempotent: it rebuilds the binaries with Cargo, replaces the runtime that carries the marker, refreshes the links and leaves no staging or backup directories behind. Check what is installed with `cat ~/.gh-wait/.gh-wait-runtime`.

## Uninstall

There is no automated uninstaller for `./install.sh` installs; remove the symlinks and runtime directory listed in Table 1 directly.

> [!WARNING]
> Removing `~/.gh-wait` permanently deletes the installed `gh-wait` and `gh-wait-view` binaries and bundled skill copy under that directory (user write permissions on `~/.local/bin` and `~/.gh-wait` are required). Inspect the targets first with `ls -la ~/.local/bin/gh-wait ~/.local/bin/gh-wait-view ~/.gh-wait` before deleting; to roll back, re-run `./install.sh` from a checkout, and verify removal with `command -v gh-wait gh-wait-view`.

Remove a default `./install.sh` installation using the runnable commands in Listing 4, or remove a GitHub CLI extension install with `gh extension remove gh-wait`.

```sh
rm ~/.local/bin/gh-wait ~/.local/bin/gh-wait-view
rm -r ~/.gh-wait
```

_Listing 4. Runnable removal of the links and runtime directory from a default `./install.sh` install. Verify removal with `command -v gh-wait gh-wait-view`._

Remove any skill copies you accepted, such as `~/.claude/skills/gh-wait`. If `agent-hub` installed the skill, remove it from your hub (`~/.agents/skills/gh-wait` by default) and run `sync-agents`. Run receipts and history live under the Parley-vous state directory (`~/.local/state/parley-vous` by default) and in `.parley-vous/` directories where you ran waits; delete them if you no longer want them.
