---
title: Install, upgrade and uninstall gh-wait
summary: Put standalone gh-wait and gh-wait-view binaries on your PATH, add the agent skill, and remove them again.
type: how-to
created: 2026-12-15T22:45:00Z
visibility: public
---

# Install, upgrade and uninstall gh-wait

`install.sh` builds `gh-wait` and `gh-wait-view` as standalone executables with `bun build --compile` and installs them into a runtime directory of their own. The installed binaries never refer back to the source checkout: you can delete, move or switch branches in the checkout and the installed commands keep working.

## Install

You need Git, [Bun](https://bun.sh), macOS or Linux, and network access to GitHub and the npm registry for the first `bun install`. The [Parley-vous](https://github.com/flyingrobots/parley-vous) writer is pinned in `package.json` and `bun.lock` to one commit of its repository, so no other checkout is needed.

```sh
git clone https://github.com/flyingrobots/gh-wait.git
cd gh-wait
./install.sh
```

_Listing 1. Install from a single checkout._

### The Parley-vous pin

Parley-vous is not published to npm, and the writer lives in the `packages/parley-vous` folder of its repository, whose root is a private workspace. Bun cannot install a subfolder of a git repository, so gh-wait depends on the whole repository at one commit (`"parley-vous": "github:flyingrobots/parley-vous#<full SHA>"` in `package.json`), and `tsconfig.json` maps `parley-vous/write` to `packages/parley-vous/src/write/index.ts` inside it. Bun records the commit and the archive's integrity hash in `bun.lock`. The hash guarantees exact bytes when Bun downloads the archive; Bun does not re-check a copy already in its cache or in `node_modules`, so before an install meant to verify the pin, remove the installed copy (`rm -rf node_modules/parley-vous`) and clear a cache you do not trust (for example with `bun pm cache rm`), then run `bun install --frozen-lockfile`. The pin test checks how `parley-vous/write` resolves, not the installed file contents. Because Bun installs none of that package's own dependencies, gh-wait declares them itself with the same version specs.

To move to a newer Parley-vous commit:

1. Replace the SHA in the `parley-vous` entry of `package.json` with the new full commit SHA.
2. Copy the `dependencies` of `packages/parley-vous/package.json` at that commit into gh-wait's `dependencies`, with the same specs.
3. Run `bun install` to update `bun.lock`, then `bun test` and `bun run check`. `tests/dependency_pin.test.ts` fails if the pin is not a full SHA, if `bun.lock` disagrees with `package.json`, if `parley-vous/write` does not resolve into the pinned package, or if a dependency of the pinned package is missing or has a different spec. It cannot tell a dependency the pinned package dropped from one gh-wait needs for itself, so when a bump removes a dependency from `packages/parley-vous/package.json`, remove it from gh-wait too unless gh-wait imports it directly.

## What it writes, in order

The installer checks every destination before it writes anything anywhere. Only when all of the [safety checks](#safety-checks) pass, including the skill questions and the skill conflict check, does it begin writing, in this order:

1. **Source checkout.** It runs `bun install --frozen-lockfile` in the gh-wait checkout, which downloads the pinned Parley-vous commit and the npm dependencies if they are not installed yet. This writes `node_modules` in the checkout. Source-checkout dependency installation may populate Bun's package cache.
2. **Staging.** It compiles both binaries in a `.gh-wait-stage.*` directory beside the prefix, so Bun's temporary build files never land in the checkout, then runs each one's `--help` from a scratch directory inside it, and stops if either does not identify itself. A failed install removes the staging directory. It then creates the bin directory if it does not exist.
3. **Runtime.** It writes the runtime marker and swaps the staged directory into the prefix. See [recovery](#recovery-from-a-failed-swap).
4. **Links.** It links each binary from the bin directory, first moving any entry you allowed with `--replace-bin` aside as `NAME.backup-TIMESTAMP.XXXXXX`. Only after both links succeed is the previous runtime deleted.
5. **Skill.** It installs the agent skill as you chose. A skill copy is staged in a `.gh-wait-skill.*` directory inside the skills directory, which is removed if the copy fails; an upgrade also parks the old copy briefly in a `.gh-wait-skill-old.*` directory there.

Staging directories, parked runtimes and replacement backups may also be created beside their respective destinations.

| Path | Contents |
| --- | --- |
| `~/.gh-wait/bin/gh-wait`, `~/.gh-wait/bin/gh-wait-view` | The standalone executables |
| `~/.gh-wait/skills/gh-wait/` | The installed copy of the agent skill |
| `~/.gh-wait/.gh-wait-runtime` | JSON marker: product, version, source commit, whether the checkout had uncommitted changes, install time |
| `~/.local/bin/gh-wait`, `~/.local/bin/gh-wait-view` | Symbolic links to the executables |

_Table 1. What a default install creates._

The installer never edits shell startup files. If the bin directory is not on `PATH`, it prints the `export PATH=...` line to add to your profile.

It deletes only what it can recognize as its own: its staging directories, an empty prefix directory before moving the new runtime in, the previous marked runtime once the new one is in place, and a skill copy that still matches the digest it recorded. Everything else it replaces (an unrecognized prefix, bin entry or skill directory) is moved aside as a `.backup-TIMESTAMP.XXXXXX` sibling and never deleted. `mktemp` picks the `XXXXXX` part, so two installers started in the same second never share a backup name.

## Options

| Option | Effect |
| --- | --- |
| `--prefix DIR` | Runtime directory instead of `~/.gh-wait`. `GH_WAIT_HOME` sets the same default. |
| `--bin-dir DIR` | Directory for the links instead of `~/.local/bin`. |
| `--skill MODE` | `ask` (the default), `agent-hub`, `copy` or `none`. See [the agent skill](#the-agent-skill). |
| `--force-skill` | Replace an existing, different `gh-wait` skill directory, moving the old one aside as `gh-wait.backup-TIMESTAMP.XXXXXX`. |
| `--replace-runtime` | Move an unrecognized populated prefix aside as `PREFIX.backup-TIMESTAMP.XXXXXX` and install in its place. |
| `--replace-bin` | Move an unrecognized file or link at a bin path aside as `NAME.backup-TIMESTAMP.XXXXXX` and link in its place. |

_Table 2. Options that take a value also accept the `--option=value` form._

## Safety checks

The installer refuses, and writes nothing, when:

- the prefix is `/`, your home directory, a directory that contains your home directory, or overlaps the source checkout;
- the prefix is a file or a symbolic link;
- the bin directory is the prefix or inside it, or the prefix is at (or inside) a link path such as `BIN_DIR/gh-wait`;
- the bin directory or the prefix's parent directory cannot be created or written, because it, or its nearest existing ancestor, is not a writable directory;
- the prefix is a populated directory without a valid `.gh-wait-runtime` marker, unless you pass `--replace-runtime`;
- a bin path holds a directory, or a file or link that does not point into a gh-wait runtime, unless you pass `--replace-bin` (a directory is never replaced);
- `--skill=agent-hub` is requested but agent-hub is not installed;
- a chosen skill destination (`SKILLS_DIR/gh-wait`) is the prefix or the bin directory, is inside either, or contains either;
- a chosen skills directory is not writable, or holds a `gh-wait` entry that differs from this skill and is not an unedited earlier copy, unless you pass `--force-skill`.

agent-hub applies its own conflict rules when `sync-agents` runs, which happens after the binaries are installed; if it fails, gh-wait stays installed and the installer exits `1`.

## Recovery from a failed swap

Replacing an existing runtime takes two moves, so the install is not atomic:

1. The previous runtime moves out of the prefix into a private `.gh-wait-old.*/prev` directory beside it. With `--replace-runtime` it moves to `PREFIX.backup-TIMESTAMP.XXXXXX` instead.
2. The staged runtime moves into the prefix.

| Failure | Result |
| --- | --- |
| Step 1 fails | The previous runtime stays in the prefix. The installer says it was left in place. |
| Step 2 fails | The installer moves the previous runtime back and says it was restored. |
| Step 2 fails and moving back also fails | The previous runtime is kept where step 1 put it, never deleted, and the installer prints its path and the command to restore it, such as `mv '/home/you/.gh-wait-old.Ab12Cd/prev' '/home/you/.gh-wait'`. The prefix is absent, so the links dangle. |
| On upgrade, both steps succeed but linking fails | The new runtime is in the prefix. The previous runtime is kept in `.gh-wait-old.*/prev`, and the installer prints its path but no restore command. |

_Table 3. The previous runtime is deleted only after the new one is in place and both links point at it._

When step 2 and the move back both fail, either run the printed `mv` command to put the previous runtime back, or run `./install.sh` again: with the prefix absent it installs normally and reports any `.gh-wait-old.*/prev` it finds. Delete that directory once the new install works.

When linking fails after both steps, the prefix holds the new runtime and no restore command is printed. Run `./install.sh` again to create the links, and delete the printed `.gh-wait-old.*` directory only after `gh-wait` and `gh-wait-view` run.

Recovery from injected move failures is tested. Signal interruption, SIGKILL and power-loss recovery remain unverified. The installation protocol does not claim crash durability.

## The agent skill

The skill at `skills/gh-wait` tells coding agents to use gh-wait whenever they would wait for pull request checks or a review bot. The installer copies it into the prefix first, so nothing it installs points at the checkout. Every question is asked before the build starts.

- **agent-hub**: if [agent-hub](https://github.com/flyingrobots/agent-hub) is installed (`sync-agents` is on `PATH`, or `~/.agent-hub` carries its runtime marker), `ask` mode asks "Use agent-hub to install the gh-wait skill?". On yes, or with `--skill=agent-hub`, it runs `sync-agents --human --skill ~/.gh-wait/skills/gh-wait`, adding `--force-skill` when you passed it.
- **copy**: otherwise, `ask` mode lists the agent skills directories that exist among `~/.claude/skills`, `~/.codex/skills`, `~/.agents/skills`, `~/.gemini/skills`, `~/.cursor/skills` and `${XDG_CONFIG_HOME:-~/.config}/opencode/skills`, and asks whether to install into all, each (asking per directory) or none. `--skill=copy` installs into all of them without asking. Directories that are the same physical directory (one a symlink to the other) get one copy. Each copy carries a `.gh-wait-skill` digest of its files and symbolic links, so a later install can upgrade a copy you have not edited. Any other differing `gh-wait` entry is a conflict that stops the install before anything is written; pass `--force-skill` to move it aside instead. An upgrade parks the old copy and checks it again before the new one moves in: a copy edited while the installer ran is put back and reported as a conflict, and the installer exits `1` with gh-wait itself installed. The parked copy is deleted only after the new one is in place. If a copy cannot be moved back, the installer prints where the parked copy is (`.gh-wait-skill-old.*/prev` in the skills directory).
- **none**: `--skill=none` installs no skill. Without a terminal, `ask` behaves as `none` and says so.
## Upgrade

Pull the new revision of gh-wait (and Parley-vous if its pinned commit changed) and run `./install.sh` again. Re-running is idempotent: it rebuilds the binaries, replaces the runtime that carries the marker, refreshes the links and leaves no staging or backup directories behind. Check what is installed with `cat ~/.gh-wait/.gh-wait-runtime`.

## Uninstall

There is no uninstaller. Remove what Table 1 lists:

```sh
rm ~/.local/bin/gh-wait ~/.local/bin/gh-wait-view
rm -r ~/.gh-wait
```

_Listing 2. Remove the links and the runtime from a default install._

Remove any skill copies you accepted, such as `~/.claude/skills/gh-wait`. If agent-hub installed the skill, remove it from your hub (`~/.agents/skills/gh-wait` by default) and run `sync-agents`. Run receipts and history live under the Parley-vous state directory (`~/.local/state/parley-vous` by default) and in `.parley-vous/` directories where you ran waits; delete them if you no longer want them.
