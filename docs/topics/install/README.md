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

You need Git, [Bun](https://bun.sh), macOS or Linux, and the [Parley-vous](https://github.com/flyingrobots/parley-vous) checkout beside the gh-wait checkout, because `bun.lock` resolves the writer from `../parley-vous/packages/parley-vous`.

```sh
git clone https://github.com/flyingrobots/parley-vous.git
git clone https://github.com/flyingrobots/gh-wait.git
cd gh-wait
./install.sh
```

_Listing 1. Install from sibling checkouts._

If Parley-vous is missing, the installer stops and names the repository to clone. On a terminal it offers to clone it for you, defaulting to no. If the Parley-vous checkout has no `node_modules`, the installer runs `bun install --frozen-lockfile` there.

The installer then:

1. checks every precondition below before changing anything;
2. runs `bun install --frozen-lockfile` in the checkout and compiles both binaries into a staging directory beside the prefix;
3. runs each staged binary's `--help` from a scratch directory and refuses to continue if either does not identify itself;
4. writes the runtime marker and swaps the staged directory into the prefix;
5. links each binary from the bin directory;
6. offers to install the agent skill.

| Path | Contents |
| --- | --- |
| `~/.gh-wait/bin/gh-wait`, `~/.gh-wait/bin/gh-wait-view` | The standalone executables |
| `~/.gh-wait/skills/gh-wait/` | The installed copy of the agent skill |
| `~/.gh-wait/.gh-wait-runtime` | JSON marker: product, version, source commit, whether the checkout had uncommitted changes, install time |
| `~/.local/bin/gh-wait`, `~/.local/bin/gh-wait-view` | Symbolic links to the executables |

_Table 1. What a default install creates._

The installer never edits shell startup files. If the bin directory is not on `PATH`, it prints the `export PATH=...` line to add to your profile.

## Options

| Option | Effect |
| --- | --- |
| `--prefix DIR` | Runtime directory instead of `~/.gh-wait`. `GH_WAIT_HOME` sets the same default. |
| `--bin-dir DIR` | Directory for the links instead of `~/.local/bin`. |
| `--skill MODE` | `ask` (the default), `agent-hub`, `copy` or `none`. See [the agent skill](#the-agent-skill). |
| `--force-skill` | Replace an existing, different `gh-wait` skill directory, moving the old one aside as `gh-wait.backup-TIMESTAMP`. |
| `--replace-runtime` | Move an unrecognized populated prefix aside as `PREFIX.backup-TIMESTAMP` and install in its place. |
| `--replace-bin` | Replace an unrecognized file or link at a bin path. |

_Table 2. Options that take a value also accept the `--option=value` form._

## Safety checks

The installer refuses, and changes nothing, when:

- the prefix is `/`, your home directory, a directory that contains your home directory, or overlaps the source checkout;
- the prefix is a file or a symbolic link;
- the prefix is a populated directory without a valid `.gh-wait-runtime` marker, unless you pass `--replace-runtime`;
- a bin path holds a directory, or a file or link that does not point into a gh-wait runtime, unless you pass `--replace-bin` (a directory is never replaced);
- `--skill=agent-hub` is requested but agent-hub is not installed.

The prefix swap moves the previous runtime into a private `.gh-wait-old.*` directory beside the prefix, moves the new runtime in, and restores the old one if that move fails. If the process dies between the two moves, the previous runtime is in `.gh-wait-old.*/prev` and the prefix is absent; running the installer again recreates it.

## The agent skill

The skill at `skills/gh-wait` tells coding agents to use gh-wait whenever they would wait for pull request checks or a review bot. The installer copies it into the prefix first, so nothing it installs points at the checkout.

- **agent-hub**: if [agent-hub](https://github.com/flyingrobots/agent-hub) is installed (`sync-agents` is on `PATH`, or `~/.agent-hub` carries its runtime marker), `ask` mode asks "Use agent-hub to install the gh-wait skill?". On yes, or with `--skill=agent-hub`, it runs `sync-agents --human --skill ~/.gh-wait/skills/gh-wait`, adding `--force-skill` when you passed it.
- **copy**: otherwise, `ask` mode lists the agent skills directories that exist among `~/.claude/skills`, `~/.codex/skills`, `~/.agents/skills`, `~/.gemini/skills`, `~/.cursor/skills` and `${XDG_CONFIG_HOME:-~/.config}/opencode/skills`, and asks whether to install into all, each (asking per directory) or none. `--skill=copy` installs into all of them without asking. Each copy carries a `.gh-wait-skill` digest, so a later install can upgrade a copy you have not edited. An existing `gh-wait` entry that differs and was not an untouched earlier copy is kept and reported as a conflict; the installer finishes the other directories and then exits `1`. Pass `--force-skill` to replace it.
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
