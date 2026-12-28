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
# exist yet: the deepest existing ancestor is resolved with cd -P. The missing
# tail cannot contain symlinks, so its . and .. components are collapsed
# lexically, a leading .. climbing from the resolved ancestor, and the result is
# resolved again. Without this, "$HOME/new/.." would pass the prefix checks
# and become $HOME once created.
canonicalize() {
  local p="$1" tail="" part out=() parts=() climbed=0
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
  IFS=/ read -r -a parts <<<"${tail#/}"
  for part in ${parts[@]+"${parts[@]}"}; do
    case "$part" in
      "" | .) ;;
      ..)
        climbed=1
        if [[ ${#out[@]} -gt 0 ]]; then
          unset 'out[${#out[@]}-1]'
        else
          p="$(dirname "$p")"
        fi
        ;;
      *) out+=("$part") ;;
    esac
  done
  for part in ${out[@]+"${out[@]}"}; do p="${p%/}/$part"; done
  # A collapsed .. can lead back into existing directories, including
  # symlinks ("$HOME/new/../alias/x"), so resolve the result once more. It
  # holds no .. now, so this recursion runs at most once.
  if [[ "$climbed" -eq 1 ]]; then
    canonicalize "$p"
    return
  fi
  printf '%s\n' "$p"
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

# A digest of a skill directory's files and symbolic links (with their
# targets), excluding the installer's marker, so adding a link counts as an edit.
skill_digest() {
  (
    cd "$1"
    find . \( -type f -o -type l \) ! -name "$SKILL_MARKER_NAME" -print | LC_ALL=C sort |
      while IFS= read -r f; do
        if [[ -L "$f" ]]; then
          printf 'link %s %s\n' "$f" "$(readlink "$f")"
        else
          printf 'file %s %s\n' "$f" "$(sha256 <"$f")"
        fi
      done
  ) | sha256
}

# True for a real directory holding an earlier copy from this installer whose
# content still matches the digest recorded in its marker.
is_unedited_copy() {
  [[ -d "$1" && ! -L "$1" && -f "$1/$SKILL_MARKER_NAME" ]] &&
    [[ "$(cat "$1/$SKILL_MARKER_NAME")" == "$(skill_digest "$1")" ]]
}

# A unique, unused backup path for $1. mktemp reserves the name atomically and
# the placeholder is removed just before the move, so two installers started
# in the same second never pick the same backup.
backup_path() {
  local p
  p="$(mktemp -d "$1.backup-$STAMP.XXXXXX")"
  rmdir "$p"
  printf '%s\n' "$p"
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


# --- Destination checks. Nothing is written anywhere until all of these pass. -

command -v cargo >/dev/null 2>&1 || die "Rust/Cargo is required to build gh-wait; install it from https://rustup.rs"
command -v git >/dev/null 2>&1 || die "Git is required"
STAMP="$(date -u +"%Y%m%dT%H%M%SZ")"

if [[ "$PREFIX" == "/" || "$PREFIX" == "$HOME_DIR" || "$HOME_DIR" == "$PREFIX/"* ]]; then
  die "refusing unsafe --prefix: $PREFIX"
fi
if [[ "$PREFIX" == "$REPO_DIR" || "$PREFIX" == "$REPO_DIR/"* || "$REPO_DIR" == "$PREFIX/"* ]]; then
  die "refusing --prefix $PREFIX that overlaps the source checkout $REPO_DIR"
fi
if [[ "$BIN_DIR" == "$PREFIX" || "$BIN_DIR" == "$PREFIX/"* ]]; then
  die "refusing --bin-dir $BIN_DIR inside --prefix $PREFIX (the links would point at themselves)"
fi
for name in "${BINARIES[@]}"; do
  if [[ "$PREFIX" == "$BIN_DIR/$name" || "$PREFIX" == "$BIN_DIR/$name/"* ]]; then
    die "refusing --prefix $PREFIX at the link path $BIN_DIR/$name"
  fi
done
RESOLVED_CARGO_TARGET_DIR=""
if [[ -n "${CARGO_TARGET_DIR:-}" ]]; then
  RESOLVED_CARGO_TARGET_DIR="$(canonicalize "$CARGO_TARGET_DIR")"
  if [[ "$RESOLVED_CARGO_TARGET_DIR" == "$PREFIX" || "$RESOLVED_CARGO_TARGET_DIR" == "$PREFIX/"* || "$PREFIX" == "$RESOLVED_CARGO_TARGET_DIR/"* ]]; then
    die "refusing CARGO_TARGET_DIR $RESOLVED_CARGO_TARGET_DIR that overlaps --prefix $PREFIX"
  fi
fi

# A directory can be created when it exists and is writable, or when its
# nearest existing ancestor is a writable directory.
creatable_dir() {
  local p="$1"
  while [[ ! -e "$p" && ! -L "$p" ]]; do p="$(dirname "$p")"; done
  [[ -d "$p" && -w "$p" ]] && return 0
  echo "$p"
  return 1
}
if ! blocked="$(creatable_dir "$BIN_DIR")"; then
  die "cannot create or write to the bin directory $BIN_DIR ($blocked is not a writable directory)"
fi
if ! blocked="$(creatable_dir "$(dirname "$PREFIX")")"; then
  die "cannot create or write to the parent of --prefix $PREFIX ($blocked is not a writable directory)"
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
# Anything else needs --replace-bin and is moved aside, never deleted.
BIN_BACKUPS=()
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
    die "refusing to overwrite unrecognized file or link at $link (pass --replace-bin to move it aside)"
  fi
  BIN_BACKUPS+=("$name")
done

# Skill plan: every question is asked and every target checked here.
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

# The detected skills directories as physical paths, each once: two names for
# one directory (one a symlink to the other) would otherwise both be planned
# as fresh installs, and the second move would nest inside the first copy.
skill_dirs() {
  local d real nl=$'\n' seen=$'\n'
  for d in "$HOME/.claude/skills" "$HOME/.codex/skills" "$HOME/.agents/skills" \
    "$HOME/.gemini/skills" "$HOME/.cursor/skills" "${XDG_CONFIG_HOME:-$HOME/.config}/opencode/skills"; do
    [[ -d "$d" ]] || continue
    real="$(cd -P "$d" && pwd)"
    [[ "$seen" == *"$nl$real$nl"* ]] && continue
    seen="$seen$real$nl"
    printf '%s\n' "$real"
  done
  return 0
}

COPY_DIRS=()
choose_copy_dirs() {
  local dirs=() d choice="a"
  while IFS= read -r d; do dirs+=("$d"); done < <(skill_dirs)
  if [[ ${#dirs[@]} -eq 0 ]]; then
    echo "[skill] no agent skills directory found; the skill will be at $PREFIX/skills/gh-wait"
    return 0
  fi
  if [[ "$1" == "ask" ]]; then
    echo "Agent skills directories found:"
    printf '  %s\n' "${dirs[@]}"
    read -r -p "Install the gh-wait skill into [a]ll, [e]ach (ask per directory) or [N]one? " choice || true
  fi
  case "$choice" in
    [aA]*) COPY_DIRS=("${dirs[@]}") ;;
    [eE]*)
      for d in "${dirs[@]}"; do
        if confirm "Install into $d?"; then COPY_DIRS+=("$d"); fi
      done
      ;;
    *) echo "[skill] not installed; the skill will be at $PREFIX/skills/gh-wait" ;;
  esac
}

case "$SKILL_MODE" in
  copy) choose_copy_dirs all ;;
  ask)
    if [[ -n "$AGENT_HUB" ]] && confirm "Use agent-hub to install the gh-wait skill?"; then
      SKILL_MODE="agent-hub"
    else
      choose_copy_dirs ask
    fi
    ;;
  agent-hub | none) ;;
esac

# Classify each chosen target against the skill in this checkout:
#   install  - no gh-wait entry yet
#   current  - same content already there
#   upgrade  - an earlier copy from this installer that nobody has edited
#   backup   - anything else, with --force-skill (moved aside, never deleted)
# Without --force-skill, "anything else" is a conflict and nothing is written.
SKILL_DIGEST=""
[[ ${#COPY_DIRS[@]} -gt 0 ]] && SKILL_DIGEST="$(skill_digest "$REPO_DIR/skills/gh-wait")"
COPY_ACTIONS=()
conflicts=0
for d in ${COPY_DIRS[@]+"${COPY_DIRS[@]}"}; do
  dest="$d/gh-wait"
  [[ -w "$d" ]] || die "cannot write to skills directory $d"
  # The runtime swap would create or replace an overlapping destination first,
  # and the skill copy would then nest inside it.
  if [[ "$dest" == "$PREFIX" || "$dest" == "$PREFIX/"* || "$PREFIX" == "$dest/"* ]]; then
    die "refusing to copy the skill into $dest, which overlaps --prefix $PREFIX"
  fi
  # Likewise the bin directory and its links are created before the skill
  # copy; this also covers a link path equal to the destination.
  if [[ "$dest" == "$BIN_DIR" || "$dest" == "$BIN_DIR/"* || "$BIN_DIR" == "$dest/"* ]]; then
    die "refusing to copy the skill into $dest, which overlaps --bin-dir $BIN_DIR"
  fi
  if [[ ! -e "$dest" && ! -L "$dest" ]]; then
    action="install"
  elif [[ -d "$dest" && ! -L "$dest" && "$(skill_digest "$dest")" == "$SKILL_DIGEST" ]]; then
    action="current"
  elif is_unedited_copy "$dest"; then
    action="upgrade"
  elif [[ "$FORCE_SKILL" -eq 1 ]]; then
    action="backup"
  else
    echo "install.sh: skill conflict: $dest exists and differs (pass --force-skill to move it aside)" >&2
    conflicts=$((conflicts + 1))
    action="conflict"
  fi
  COPY_ACTIONS+=("$action")
done
if [[ "$conflicts" -gt 0 ]]; then
  die "$conflicts skill conflict(s); nothing was installed"
fi

# --- Build into a staging directory beside the prefix. -----------------------
# Cargo reads the checkout read-only (--locked) and writes build artifacts into
# the staging directory (or CARGO_TARGET_DIR when the caller sets one), so the
# source checkout is never modified.

echo "[install] building from $REPO_DIR"
PARENT_DIR="$(dirname "$PREFIX")"
mkdir -p "$PARENT_DIR"
STAGE="$(mktemp -d "$PARENT_DIR/.gh-wait-stage.XXXXXX")"
OLD=""
OLD_DISPOSABLE=0
TMP_LINK=""
SKILL_STAGE=""

preserved() {
  if [[ -e "$PREFIX" ]]; then
    echo "install.sh: the new runtime is in $PREFIX but a later step failed; the previous runtime is preserved at $1; delete $(dirname "$1") once gh-wait works" >&2
  else
    echo "install.sh: the previous runtime is preserved at $1; to restore it run: mv '$1' '$PREFIX'" >&2
  fi
}

# The previous runtime is deleted only after the new one is in place and the
# links point at it. On any other exit it is kept and its location printed.
cleanup() {
  [[ -n "$TMP_LINK" && -L "$TMP_LINK" ]] && rm -f "$TMP_LINK"
  [[ -n "$STAGE" && -d "$STAGE" ]] && rm -rf "$STAGE"
  [[ -n "$SKILL_STAGE" && -d "$SKILL_STAGE" ]] && rm -rf "$SKILL_STAGE"
  if [[ -n "$OLD" && -d "$OLD" ]]; then
    if [[ "$OLD_DISPOSABLE" -eq 1 ]]; then
      rm -rf "$OLD"
    elif [[ -d "$OLD/prev" ]]; then
      preserved "$OLD/prev"
    else
      rmdir "$OLD" 2>/dev/null || true
    fi
  fi
  return 0
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

# Build both binaries with Cargo into the staging directory (or a caller-set
# CARGO_TARGET_DIR) so the source checkout stays clean. Remap the checkout path
# out of panic locations and strip symbols so installed binaries never embed
# checkout paths.
BUILD="$STAGE/.build"
if [[ -n "$RESOLVED_CARGO_TARGET_DIR" ]]; then
  BUILD_TARGET_DIR="$RESOLVED_CARGO_TARGET_DIR"
else
  BUILD_TARGET_DIR="$BUILD"
fi
mkdir -p "$STAGE/bin" "$STAGE/skills" "$BUILD"

sep=$'\x1f'
remap_flag="--remap-path-prefix=$REPO_DIR=/gh-wait"
if [[ -n "${CARGO_ENCODED_RUSTFLAGS:-}" ]]; then
  encoded_rustflags="${CARGO_ENCODED_RUSTFLAGS}${sep}${remap_flag}"
elif [[ -n "${RUSTFLAGS:-}" ]]; then
  encoded_rustflags=""
  read -r -a rustflags_arr <<<"$RUSTFLAGS"
  for flag in ${rustflags_arr[@]+"${rustflags_arr[@]}"}; do
    encoded_rustflags="${encoded_rustflags:+${encoded_rustflags}${sep}}${flag}"
  done
  encoded_rustflags="${encoded_rustflags:+${encoded_rustflags}${sep}}${remap_flag}"
else
  encoded_rustflags="$remap_flag"
fi

BUILD_TARGET="${CARGO_BUILD_TARGET:-}"
if [[ -z "$BUILD_TARGET" ]]; then
  BUILD_TARGET="$(cd "$REPO_DIR" && rustc -vV 2>/dev/null | awk '/^host: / { print $2 }')"
fi
[[ -n "$BUILD_TARGET" ]] || die "could not determine Rust host target via rustc -vV"

(
  cd "$REPO_DIR" &&
    CARGO_ENCODED_RUSTFLAGS="$encoded_rustflags" \
    CARGO_PROFILE_RELEASE_STRIP="${CARGO_PROFILE_RELEASE_STRIP:-symbols}" \
      cargo build \
      --release \
      --locked \
      --quiet \
      --target "$BUILD_TARGET" \
      --target-dir "$BUILD_TARGET_DIR" \
      --bin gh-wait \
      --bin gh-wait-view \
      </dev/null >/dev/null
)
for name in "${BINARIES[@]}"; do
  cp "$BUILD_TARGET_DIR/$BUILD_TARGET/release/$name" "$STAGE/bin/$name"
  chmod 755 "$STAGE/bin/$name"
done
rm -rf "$BUILD"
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

VERSION="$(awk '
  /^\[workspace\.package\]/ { in_sec = 1; next }
  /^\[/ { in_sec = 0 }
  in_sec && /^[[:space:]]*version[[:space:]]*=/ {
    sub(/^[^"'\'']*["'\'']/, "")
    sub(/["'\''].*$/, "")
    print
    exit
  }
' "$REPO_DIR/Cargo.toml")"
[[ -n "$VERSION" ]] || die "could not read [workspace.package] version from $REPO_DIR/Cargo.toml"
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
mkdir -p "$BIN_DIR"

# --- Swap the staged runtime into place. -------------------------------------
# Two moves: the previous runtime out (into a private .gh-wait-old.* directory
# or, with --replace-runtime, to PREFIX.backup-*), then the new one in. If the
# second move fails, the previous runtime is moved back; if that also fails, it
# stays where it is and its path is printed. Re-running the installer then
# finds the prefix absent and installs normally. A parked previous runtime is
# deleted only after the links below succeed.

case "$PREFIX_STATUS" in
  absent | empty)
    [[ "$PREFIX_STATUS" == "empty" ]] && rmdir "$PREFIX"
    mv "$STAGE" "$PREFIX" || die "could not move the new runtime into $PREFIX"
    ;;
  runtime)
    OLD="$(mktemp -d "$PARENT_DIR/.gh-wait-old.XXXXXX")"
    mv "$PREFIX" "$OLD/prev" || die "could not move the previous runtime out of $PREFIX; it was left in place"
    if ! mv "$STAGE" "$PREFIX"; then
      if mv "$OLD/prev" "$PREFIX"; then
        die "could not move the new runtime into $PREFIX; the previous one was restored"
      fi
      die "could not move the new runtime into $PREFIX, nor move the previous one back"
    fi
    ;;
  backup)
    BACKUP="$(backup_path "$PREFIX")"
    mv "$PREFIX" "$BACKUP" || die "could not move $PREFIX aside; it was left in place"
    if ! mv "$STAGE" "$PREFIX"; then
      if mv "$BACKUP" "$PREFIX"; then
        die "could not move the new runtime into $PREFIX; the previous directory was restored"
      fi
      echo "install.sh: the previous directory is preserved at $BACKUP; to restore it run: mv '$BACKUP' '$PREFIX'" >&2
      die "could not move the new runtime into $PREFIX, nor move the previous directory back"
    fi
    echo "[install] moved the previous $PREFIX aside to $BACKUP"
    ;;
esac
STAGE=""
echo "[install] gh-wait $VERSION ($COMMIT) -> $PREFIX"
for d in "$PARENT_DIR"/.gh-wait-old.*/prev; do
  [[ -d "$d" && "$d" != "$OLD/prev" ]] || continue
  echo "[install] an earlier failed install preserved a previous runtime at $d; delete $(dirname "$d") once this install works"
done

# --- Links. -------------------------------------------------------------------
# The previous runtime stays parked until both links point at the new one.

for name in "${BINARIES[@]}"; do
  link="$BIN_DIR/$name"
  for b in ${BIN_BACKUPS[@]+"${BIN_BACKUPS[@]}"}; do
    [[ "$b" == "$name" ]] || continue
    backup="$(backup_path "$link")"
    mv "$link" "$backup"
    echo "[install] moved the previous $link aside to $backup"
  done
  TMP_LINK="$BIN_DIR/.$name.link.$$"
  ln -s "$PREFIX/bin/$name" "$TMP_LINK"
  mv -f "$TMP_LINK" "$link"
  TMP_LINK=""
  echo "[install] link -> $link"
done
OLD_DISPOSABLE=1

case ":$PATH:" in
  *":$BIN_DIR:"*) ;;
  *)
    echo "[install] $BIN_DIR is not on your PATH. Add this line to your shell profile:"
    echo "export PATH=\"$BIN_DIR:\$PATH\""
    ;;
esac

# --- Skill. -------------------------------------------------------------------

SKILL_SRC="$PREFIX/skills/gh-wait"

copy_skill() {
  local dir="$1" action="$2" dest="$1/gh-wait" backup
  if [[ "$action" == "current" ]]; then
    echo "[skill] $dest is up to date"
    return 0
  fi
  # cleanup removes SKILL_STAGE if any step below fails.
  SKILL_STAGE="$(mktemp -d "$dir/.gh-wait-skill.XXXXXX")"
  cp -R "$SKILL_SRC/." "$SKILL_STAGE/"
  printf '%s\n' "$(skill_digest "$SKILL_STAGE")" >"$SKILL_STAGE/$SKILL_MARKER_NAME"
  case "$action" in
    upgrade)
      # The copy was unedited at the preflight check, but the build ran since.
      # Park it and check it again before the new copy moves in: an edited
      # copy goes back in place and is reported as a conflict. The parked
      # copy is deleted only after it has been rechecked and replaced.
      local parked
      parked="$(mktemp -d "$dir/.gh-wait-skill-old.XXXXXX")"
      mv "$dest" "$parked/prev"
      if ! is_unedited_copy "$parked/prev"; then
        mv "$parked/prev" "$dest" ||
          die "$dest was edited during the install and could not be moved back; the previous copy is preserved at $parked/prev"
        rmdir "$parked"
        # The new copy was never used; drop it before the next directory
        # reuses SKILL_STAGE.
        rm -rf "$SKILL_STAGE"
        SKILL_STAGE=""
        echo "install.sh: skill conflict: $dest was edited during the install; kept it (pass --force-skill to move it aside)" >&2
        SKILL_CONFLICTS=$((SKILL_CONFLICTS + 1))
        return 0
      fi
      if ! mv "$SKILL_STAGE" "$dest"; then
        if mv "$parked/prev" "$dest"; then
          rmdir "$parked"
          die "could not move the new skill into $dest; the previous copy was restored"
        fi
        die "could not move the new skill into $dest, nor move the previous copy back; the previous copy is preserved at $parked/prev"
      fi
      SKILL_STAGE=""
      rm -rf "$parked"
      echo "[skill] gh-wait -> $dest"
      return 0
      ;;
    backup)
      backup="$(backup_path "$dest")"
      mv "$dest" "$backup"
      echo "[skill] moved the previous $dest aside to $backup"
      ;;
    *) ;;
  esac
  mv "$SKILL_STAGE" "$dest"
  SKILL_STAGE=""
  echo "[skill] gh-wait -> $dest"
}

if [[ "$SKILL_MODE" == "agent-hub" ]]; then
  # agent-hub applies its own conflict rules; they run only at this point.
  args=(--human --skill "$SKILL_SRC")
  [[ "$FORCE_SKILL" -eq 1 ]] && args+=(--force-skill)
  "$AGENT_HUB" "${args[@]}" || die "sync-agents failed to install the skill from $SKILL_SRC; gh-wait itself is installed"
fi
SKILL_CONFLICTS=0
for i in ${COPY_DIRS[@]+"${!COPY_DIRS[@]}"}; do
  copy_skill "${COPY_DIRS[$i]}" "${COPY_ACTIONS[$i]}"
done
if [[ "$SKILL_CONFLICTS" -gt 0 ]]; then
  die "$SKILL_CONFLICTS skill conflict(s) found while copying; gh-wait itself is installed"
fi
