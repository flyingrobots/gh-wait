#!/usr/bin/env bash
set -euo pipefail

# Build gh-wait and gh-wait-view as standalone executables and install them
# into a runtime prefix (default ~/.gh-wait) that never refers back to this
# checkout. Links in a bin directory (default ~/.local/bin) point at the
# installed copies. Shell rc files are never edited.

REPO_DIR="$(cd -P "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PREFIX="${GH_WAIT_HOME:-$HOME/.gh-wait}"
BIN_DIR="$HOME/.local/bin"
SKILL_MODE="ask"
FORCE_SKILL=0
REPLACE_RUNTIME=0
REPLACE_BIN=0
MARKER_NAME=".gh-wait-runtime"
SKILL_MARKER_NAME=".gh-wait-skill"
BINARIES=(gh-wait gh-wait-view)
PARLEY_VOUS_URL="https://github.com/flyingrobots/parley-vous"

usage() {
  cat <<'EOF'
Usage: ./install.sh [OPTIONS]

Build standalone gh-wait and gh-wait-view binaries into ~/.gh-wait/bin and
link them from ~/.local/bin. Re-run to upgrade.

Options:
  --prefix <dir>       Runtime directory (default: ~/.gh-wait)
  --bin-dir <dir>      Directory for the gh-wait and gh-wait-view links
                       (default: ~/.local/bin)
  --skill <mode>       Install the gh-wait agent skill: ask (default), agent-hub,
                       copy or none. Without a terminal, ask means none.
  --force-skill        Replace an existing, different gh-wait skill directory
                       (the old one is moved aside as a backup)
  --replace-runtime    Move aside an unrecognized populated --prefix directory
  --replace-bin        Replace an unrecognized file or link at a bin path
  -h, --help           Show this help
EOF
}

die() {
  echo "install.sh: $1" >&2
  exit "${2:-1}"
}

value_of() {
  [[ -n "$2" ]] || die "$1 requires a non-empty argument" 2
  printf '%s\n' "$2"
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --prefix | --bin-dir | --skill)
      [[ $# -ge 2 ]] || die "$1 requires an argument" 2
      case "$1" in
        --prefix) PREFIX="$(value_of "$1" "$2")" ;;
        --bin-dir) BIN_DIR="$(value_of "$1" "$2")" ;;
        --skill) SKILL_MODE="$(value_of "$1" "$2")" ;;
      esac
      shift
      ;;
    --prefix=*) PREFIX="$(value_of --prefix "${1#*=}")" ;;
    --bin-dir=*) BIN_DIR="$(value_of --bin-dir "${1#*=}")" ;;
    --skill=*) SKILL_MODE="$(value_of --skill "${1#*=}")" ;;
    --force-skill) FORCE_SKILL=1 ;;
    --replace-runtime) REPLACE_RUNTIME=1 ;;
    --replace-bin) REPLACE_BIN=1 ;;
    -h | --help)
      usage
      exit 0
      ;;
    *)
      usage >&2
      die "unknown option: $1" 2
      ;;
  esac
  shift
done

case "$SKILL_MODE" in
  ask | agent-hub | copy | none) ;;
  *) die "--skill must be ask, agent-hub, copy or none (got: $SKILL_MODE)" 2 ;;
esac

# Resolve a path to an absolute, physical one, even when its tail does not
# exist yet: the deepest existing ancestor is resolved with cd -P.
canonicalize() {
  local p="$1" tail=""
  case "$p" in
    "~") p="$HOME" ;;
    \~/*) p="$HOME/${p:2}" ;;
  esac
  [[ "$p" == /* ]] || p="$(pwd -P)/$p"
  while [[ ! -d "$p" ]]; do
    if [[ -e "$p" || -L "$p" ]]; then
      tail="/$(basename "$p")$tail"
      p="$(dirname "$p")"
      break
    fi
    [[ "$p" == "/" ]] && break
    tail="/$(basename "$p")$tail"
    p="$(dirname "$p")"
  done
  p="$(cd -P "$p" && pwd)"
  [[ "$p" == "/" && -n "$tail" ]] && p=""
  printf '%s%s\n' "$p" "$tail"
}

is_tty() { [[ -t 0 ]]; }

# Ask a yes/no question on the terminal; anything but y or yes means no.
confirm() {
  local answer=""
  read -r -p "$1 [y/N] " answer || true
  [[ "$answer" == [yY] || "$answer" == [yY][eE][sS] ]]
}

is_runtime() {
  local m="$1/$MARKER_NAME"
  [[ -f "$m" ]] &&
    grep -q '"product"[[:space:]]*:[[:space:]]*"gh-wait"' "$m" &&
    grep -q '"kind"[[:space:]]*:[[:space:]]*"runtime"' "$m"
}

sha256() {
  if command -v shasum >/dev/null 2>&1; then
    shasum -a 256 | awk '{print $1}'
  else
    sha256sum | awk '{print $1}'
  fi
}

# A content digest of a skill directory, excluding the installer's marker.
skill_digest() {
  (
    cd "$1"
    find . -type f ! -name "$SKILL_MARKER_NAME" -print | LC_ALL=C sort |
      while IFS= read -r f; do printf '%s %s\n' "$f" "$(sha256 <"$f")"; done
  ) | sha256
}

# Canonicalizing resolves a symlinked prefix, so refuse one before that.
RAW_PREFIX="$PREFIX"
case "$RAW_PREFIX" in \~/*) RAW_PREFIX="$HOME/${RAW_PREFIX:2}" ;; esac
while [[ "$RAW_PREFIX" == */ && "$RAW_PREFIX" != "/" ]]; do RAW_PREFIX="${RAW_PREFIX%/}"; done
if [[ -L "$RAW_PREFIX" ]]; then
  die "refusing a symlink as --prefix: $RAW_PREFIX"
fi
PREFIX="$(canonicalize "$PREFIX")"
BIN_DIR="$(canonicalize "$BIN_DIR")"
HOME_DIR="$(canonicalize "$HOME")"

# --- Preconditions: everything is checked before anything is changed. -------

command -v bun >/dev/null 2>&1 || die "Bun is required to build gh-wait; install it from https://bun.sh"
command -v git >/dev/null 2>&1 || die "Git is required"

# bun.lock resolves parley-vous from ../parley-vous/packages/parley-vous.
PV_ROOT="$(dirname "$REPO_DIR")/parley-vous"
if [[ ! -f "$PV_ROOT/packages/parley-vous/package.json" ]]; then
  echo "install.sh: gh-wait builds against the Parley-vous writer, expected in a sibling checkout at $PV_ROOT" >&2
  if is_tty && confirm "Clone $PARLEY_VOUS_URL into $PV_ROOT now?"; then
    git clone --depth=1 "$PARLEY_VOUS_URL.git" "$PV_ROOT"
  else
    die "clone it first: git clone $PARLEY_VOUS_URL.git \"$PV_ROOT\""
  fi
fi
if [[ ! -d "$PV_ROOT/node_modules" ]]; then
  echo "[install] installing Parley-vous dependencies in $PV_ROOT"
  (cd "$PV_ROOT" && bun install --frozen-lockfile </dev/null)
fi

if [[ "$PREFIX" == "/" || "$PREFIX" == "$HOME_DIR" || "$HOME_DIR" == "$PREFIX/"* ]]; then
  die "refusing unsafe --prefix: $PREFIX"
fi
if [[ "$PREFIX" == "$REPO_DIR" || "$PREFIX" == "$REPO_DIR/"* || "$REPO_DIR" == "$PREFIX/"* ]]; then
  die "refusing --prefix $PREFIX that overlaps the source checkout $REPO_DIR"
fi
PREFIX_STATUS="absent"
if [[ -L "$PREFIX" || (-e "$PREFIX" && ! -d "$PREFIX") ]]; then
  die "refusing to replace a non-directory at --prefix: $PREFIX"
elif [[ -d "$PREFIX" ]]; then
  if [[ -z "$(ls -A "$PREFIX")" ]]; then
    PREFIX_STATUS="empty"
  elif is_runtime "$PREFIX"; then
    PREFIX_STATUS="runtime"
  elif [[ "$REPLACE_RUNTIME" -eq 1 ]]; then
    PREFIX_STATUS="backup"
  else
    die "refusing to replace unrecognized directory $PREFIX (no $MARKER_NAME marker; pass --replace-runtime to move it aside)"
  fi
fi

# A bin path may be replaced when absent, when it is a link into this prefix,
# or when it is a link into another directory carrying a gh-wait marker.
for name in "${BINARIES[@]}"; do
  link="$BIN_DIR/$name"
  [[ -e "$link" || -L "$link" ]] || continue
  if [[ -d "$link" ]]; then
    die "refusing to replace a directory at $link"
  fi
  if [[ -L "$link" ]]; then
    target="$(readlink "$link")"
    [[ "$target" == /* ]] || target="$BIN_DIR/$target"
    target="$(canonicalize "$target")"
    if [[ "$target" == "$PREFIX/bin/$name" ]] || is_runtime "$(dirname "$(dirname "$target")")"; then
      continue
    fi
  fi
  if [[ "$REPLACE_BIN" -ne 1 ]]; then
    die "refusing to overwrite unrecognized file or link at $link (pass --replace-bin to replace it)"
  fi
done

# Skill install targets are decided up front so a bad request changes nothing.
AGENT_HUB=""
if command -v sync-agents >/dev/null 2>&1; then
  AGENT_HUB="$(command -v sync-agents)"
elif [[ -f "$HOME/.agent-hub/.agent-hub-runtime" && -x "$HOME/.agent-hub/bin/sync-agents" ]]; then
  AGENT_HUB="$HOME/.agent-hub/bin/sync-agents"
fi
if [[ "$SKILL_MODE" == "agent-hub" && -z "$AGENT_HUB" ]]; then
  die "--skill=agent-hub: agent-hub is not installed (no sync-agents on PATH and no ~/.agent-hub runtime)"
fi
if [[ "$SKILL_MODE" == "ask" ]] && ! is_tty; then
  echo "[install] no terminal to ask on, so the gh-wait skill is not installed (use --skill=copy or --skill=agent-hub)"
  SKILL_MODE="none"
fi

# --- Build into a staging directory beside the prefix. -----------------------

PARENT_DIR="$(dirname "$PREFIX")"
mkdir -p "$PARENT_DIR"
STAGE="$(mktemp -d "$PARENT_DIR/.gh-wait-stage.XXXXXX")"
OLD=""
TMP_LINK=""
cleanup() {
  [[ -n "$TMP_LINK" && -L "$TMP_LINK" ]] && rm -f "$TMP_LINK"
  [[ -n "$STAGE" && -d "$STAGE" ]] && rm -rf "$STAGE"
  [[ -n "$OLD" && -d "$OLD" ]] && rm -rf "$OLD"
  return 0
}
trap cleanup EXIT

echo "[install] building from $REPO_DIR"
(cd "$REPO_DIR" && bun install --frozen-lockfile </dev/null >/dev/null)
mkdir -p "$STAGE/bin" "$STAGE/skills"
(cd "$REPO_DIR" &&
  bun build --compile src/main.ts --outfile "$STAGE/bin/gh-wait" </dev/null >/dev/null &&
  bun build --compile src/view/main.ts --outfile "$STAGE/bin/gh-wait-view" </dev/null >/dev/null)
cp -R "$REPO_DIR/skills/gh-wait" "$STAGE/skills/gh-wait"

# Smoke-test the staged binaries from a scratch directory, with receipts and
# history kept there, before they replace anything.
SCRATCH="$STAGE/.scratch"
mkdir -p "$SCRATCH"
first_line() {
  (cd "$SCRATCH" && env XDG_STATE_HOME="$SCRATCH" PARLEY_VOUS_HISTORY="$SCRATCH/history" "$@" </dev/null 2>/dev/null | head -n 1) || true
}
[[ "$(first_line "$STAGE/bin/gh-wait" --help)" == *'"tool":"gh-wait"'* ]] ||
  die "the built gh-wait did not identify itself; nothing was installed"
[[ "$(first_line "$STAGE/bin/gh-wait-view" --help)" == "gh-wait-view "* ]] ||
  die "the built gh-wait-view did not identify itself; nothing was installed"
rm -rf "$SCRATCH"

VERSION="$(sed -n 's/^[[:space:]]*"version"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p' "$REPO_DIR/package.json" | head -n 1)"
COMMIT="$(git -C "$REPO_DIR" rev-parse HEAD 2>/dev/null || echo unknown)"
DIRTY=false
[[ -n "$(git -C "$REPO_DIR" status --porcelain 2>/dev/null)" ]] && DIRTY=true
cat >"$STAGE/$MARKER_NAME" <<EOF
{
  "schemaVersion": 1,
  "product": "gh-wait",
  "kind": "runtime",
  "version": "$VERSION",
  "commit": "$COMMIT",
  "dirty": $DIRTY,
  "installedAt": "$(date -u +"%Y-%m-%dT%H:%M:%SZ")"
}
EOF
chmod 755 "$STAGE"

# --- Swap the staged runtime into place. -------------------------------------
# The old prefix is moved into a private directory and restored if the new one
# cannot be moved in. A crash between the two moves leaves the old runtime in
# $PARENT_DIR/.gh-wait-old.*/prev; re-running the installer recreates the prefix.

case "$PREFIX_STATUS" in
  absent) mv "$STAGE" "$PREFIX" ;;
  empty)
    rmdir "$PREFIX"
    mv "$STAGE" "$PREFIX"
    ;;
  runtime)
    OLD="$(mktemp -d "$PARENT_DIR/.gh-wait-old.XXXXXX")"
    mv "$PREFIX" "$OLD/prev"
    if ! mv "$STAGE" "$PREFIX"; then
      mv "$OLD/prev" "$PREFIX"
      die "could not move the new runtime into $PREFIX; the previous one was restored"
    fi
    ;;
  backup)
    BACKUP="$PREFIX.backup-$(date -u +"%Y%m%dT%H%M%SZ")"
    mv "$PREFIX" "$BACKUP"
    mv "$STAGE" "$PREFIX"
    echo "[install] moved the previous $PREFIX aside to $BACKUP"
    ;;
esac
STAGE=""
echo "[install] gh-wait $VERSION ($COMMIT) -> $PREFIX"

mkdir -p "$BIN_DIR"
for name in "${BINARIES[@]}"; do
  TMP_LINK="$BIN_DIR/.$name.link.$$"
  ln -s "$PREFIX/bin/$name" "$TMP_LINK"
  mv -f "$TMP_LINK" "$BIN_DIR/$name"
  TMP_LINK=""
  echo "[install] link -> $BIN_DIR/$name"
done

case ":$PATH:" in
  *":$BIN_DIR:"*) ;;
  *)
    echo "[install] $BIN_DIR is not on your PATH. Add this line to your shell profile:"
    echo "export PATH=\"$BIN_DIR:\$PATH\""
    ;;
esac

# --- Skill. -------------------------------------------------------------------

SKILL_SRC="$PREFIX/skills/gh-wait"
CONFLICTS=0

# Copy the skill into one agent skills directory. An existing gh-wait entry is
# replaced only when it is an untouched earlier copy from this installer, or
# with --force-skill (which moves it aside first).
copy_skill() {
  local dir="$1" dest="$1/gh-wait" stage
  stage="$(mktemp -d "$dir/.gh-wait-skill.XXXXXX")"
  cp -R "$SKILL_SRC/." "$stage/"
  printf '%s\n' "$(skill_digest "$stage")" >"$stage/$SKILL_MARKER_NAME"
  if [[ -e "$dest" || -L "$dest" ]]; then
    if [[ -d "$dest" && ! -L "$dest" ]] && diff -rq "$stage" "$dest" >/dev/null 2>&1; then
      rm -rf "$stage"
      echo "[skill] $dest is up to date"
      return 0
    fi
    if [[ -d "$dest" && ! -L "$dest" && -f "$dest/$SKILL_MARKER_NAME" &&
      "$(cat "$dest/$SKILL_MARKER_NAME")" == "$(skill_digest "$dest")" ]]; then
      rm -rf "$dest"
    elif [[ "$FORCE_SKILL" -eq 1 ]]; then
      local backup
      backup="$dest.backup-$(date -u +"%Y%m%dT%H%M%SZ")"
      mv "$dest" "$backup"
      echo "[skill] moved the previous $dest aside to $backup"
    else
      rm -rf "$stage"
      echo "install.sh: skill conflict: $dest exists and differs; kept it (pass --force-skill to replace it)" >&2
      CONFLICTS=$((CONFLICTS + 1))
      return 0
    fi
  fi
  mv "$stage" "$dest"
  echo "[skill] gh-wait -> $dest"
}

run_agent_hub() {
  local args=(--human --skill "$SKILL_SRC")
  [[ "$FORCE_SKILL" -eq 1 ]] && args+=(--force-skill)
  "$AGENT_HUB" "${args[@]}" || die "sync-agents failed to install the skill from $SKILL_SRC"
}

skill_dirs() {
  local d
  for d in "$HOME/.claude/skills" "$HOME/.codex/skills" "$HOME/.agents/skills" \
    "$HOME/.gemini/skills" "$HOME/.cursor/skills" "${XDG_CONFIG_HOME:-$HOME/.config}/opencode/skills"; do
    [[ -d "$d" ]] && printf '%s\n' "$d"
  done
  return 0
}

copy_everywhere() {
  local dirs=() d choice=""
  while IFS= read -r d; do dirs+=("$d"); done < <(skill_dirs)
  if [[ ${#dirs[@]} -eq 0 ]]; then
    echo "[skill] no agent skills directory found; copy $SKILL_SRC into one yourself"
    return 0
  fi
  if [[ "$1" == "ask" ]]; then
    echo "Agent skills directories found:"
    printf '  %s\n' "${dirs[@]}"
    read -r -p "Install the gh-wait skill into [a]ll, [e]ach (ask per directory) or [N]one? " choice || true
    case "$choice" in
      [aA]*) ;;
      [eE]*)
        for d in "${dirs[@]}"; do
          if confirm "Install into $d?"; then copy_skill "$d"; fi
        done
        return 0
        ;;
      *)
        echo "[skill] not installed; the skill is at $SKILL_SRC"
        return 0
        ;;
    esac
  fi
  for d in "${dirs[@]}"; do copy_skill "$d"; done
}

case "$SKILL_MODE" in
  agent-hub) run_agent_hub ;;
  copy) copy_everywhere all ;;
  ask)
    if [[ -n "$AGENT_HUB" ]] && confirm "Use agent-hub to install the gh-wait skill?"; then
      run_agent_hub
    else
      copy_everywhere ask
    fi
    ;;
  none) ;;
esac

if [[ "$CONFLICTS" -gt 0 ]]; then
  die "$CONFLICTS skill conflict(s); gh-wait itself is installed"
fi
