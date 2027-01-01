#!/usr/bin/env bash
# Install, inspect, or remove the electronics plugin (`ink pcb`) as a user plugin under ~/.ink/plugins/.
# Once installed, both `ink` (CLI/MCP) and shipped desktop builds pick it up
# automatically — no repo checkout or INK_PLUGINS override needed.
set -euo pipefail

BUN_VERSION="1.4.5"
SRC="$(cd "$(dirname "$(readlink -f "${BASH_SOURCE[0]}")")" && pwd)"
PLUGINS_DIR="$HOME/.ink/plugins"

mode="install"
install_bun=1
while [ $# -gt 0 ]; do
  case "$1" in
    --status) mode="status" ;;
    --uninstall) mode="uninstall" ;;
    --dir)
      [ $# -ge 2 ] || { echo "--dir needs a directory" >&2; exit 2; }
      PLUGINS_DIR="$2"; shift ;;
    --dir=*) PLUGINS_DIR="${1#--dir=}" ;;
    --no-bun-install) install_bun=0 ;;
    -h|--help)
      echo "usage: install.sh [--status | --uninstall] [--dir DIR] [--no-bun-install]"
      exit 0
      ;;
    *)
      echo "unknown option: $1" >&2
      exit 2
      ;;
  esac
  shift
done
[ -n "$PLUGINS_DIR" ] || { echo "--dir needs a non-empty directory" >&2; exit 2; }
case "$PLUGINS_DIR" in -*) PLUGINS_DIR="./$PLUGINS_DIR" ;; esac
TARGET="$PLUGINS_DIR/electronics"
MANIFEST="$PLUGINS_DIR/ink-electronics.ink-plugin.json"

export PATH="$HOME/.bun/bin:$PATH"

if [ "$mode" = "status" ]; then
  installed="false"
  [ -f "$MANIFEST" ] && [ -x "$TARGET/bin/ink-electronics" ] && installed="true"
  bun_bin="$(command -v bun || true)"
  if [ -n "$bun_bin" ]; then
    "$bun_bin" -e 'console.log(JSON.stringify({installed:process.argv[1]==="true",pluginsDir:process.argv[2],manifest:process.argv[3],target:process.argv[4],bun:process.argv[5]}))' \
      "$installed" "$PLUGINS_DIR" "$MANIFEST" "$TARGET" "$bun_bin"
  else
    python3 -c 'import json,sys; print(json.dumps({"installed":sys.argv[1]=="true","pluginsDir":sys.argv[2],"manifest":sys.argv[3],"target":sys.argv[4],"bun":sys.argv[5]}))' \
      "$installed" "$PLUGINS_DIR" "$MANIFEST" "$TARGET" "$bun_bin"
  fi
  exit 0
fi

if [ "$mode" = "uninstall" ]; then
  rm -f "$MANIFEST"
  rm -rf "$TARGET" "$PLUGINS_DIR"/.electronics-stage.* "$PLUGINS_DIR"/.electronics-old.*
  echo "Removed electronics plugin from $PLUGINS_DIR"
  exit 0
fi

offline=
case ${INK_OFFLINE:-} in 1|true) offline=--offline ;; esac
if ! command -v bun >/dev/null 2>&1; then
  if [ -n "$offline" ]; then
    echo "Bun is required. INK_OFFLINE prevents downloading it." >&2
    exit 2
  fi
  if [ "$install_bun" -eq 0 ]; then
    echo "Bun is required (https://bun.sh) and --no-bun-install was set." >&2
    exit 2
  fi
  echo "Installing Bun $BUN_VERSION..." >&2
  curl -fsSL https://bun.sh/install | bash -s "bun-v$BUN_VERSION" >&2
  export PATH="$HOME/.bun/bin:$PATH"
fi

mkdir -p "$PLUGINS_DIR"
if [ -L "$TARGET" ]; then
  echo "refusing to overwrite symlink at $TARGET" >&2
  exit 2
fi
if [ -e "$TARGET" ] && [ ! -d "$TARGET" ]; then
  echo "refusing to overwrite non-directory at $TARGET" >&2
  exit 2
fi
if [ -L "$MANIFEST" ]; then
  echo "refusing to overwrite symlink at $MANIFEST" >&2
  exit 2
fi
if [ -d "$MANIFEST" ]; then
  echo "refusing to overwrite directory at $MANIFEST" >&2
  exit 2
fi

# Keep all temporary files inside one private directory. Uninstall can remove
# interrupted attempts. Reinstall must leave any previous recovery copy alone.
work="$(mktemp -d "${TARGET%/*}/.${TARGET##*/}-stage.XXXXXX")"
stage="$work/new"
backup="$work/previous"
manifest_tmp="$work/manifest"
publishing=false
cleanup() {
  trap "" HUP INT TERM
  # A signal can arrive after either mv but before the next shell statement.
  # The manifest rename commits the install. Until then, restore the old tree.
  if $publishing && [ -f "$manifest_tmp" ]; then
    [ -d "$stage" ] || rm -rf -- "$TARGET" || true
    if [ -d "$backup" ]; then
      if [ -e "$TARGET" ] || ! mv -- "$backup" "$TARGET"; then
        echo "rollback failed; previous installation retained in $backup" >&2
        return
      fi
    fi
  fi
  rm -rf -- "$work"
}
trap cleanup EXIT
trap 'exit 129' HUP
trap 'exit 130' INT
trap 'exit 143' TERM

(umask 077; mkdir -- "$stage"; : > "$manifest_tmp")

publish_plugin() {
  [ -d "$stage" ] && [ -s "$manifest_tmp" ] || { echo "incomplete plugin installation" >&2; exit 2; }
  publishing=true
  if [ -d "$TARGET" ]; then
    mv -- "$TARGET" "$backup"
  fi
  mv -- "$stage" "$TARGET"
  mv -- "$manifest_tmp" "$MANIFEST"
}

mkdir -p "$stage/bin" "$stage/src" "$stage/lib"
cp "$SRC/bin/ink-electronics" "$stage/bin/ink-electronics"
chmod 755 "$stage/bin/ink-electronics"
cp -R "$SRC/src/." "$stage/src/"
cp -R "$SRC/lib/." "$stage/lib/"
cp "$SRC/package.json" "$SRC/bun.lock" "$SRC/GUIDE.md" "$SRC/README.md" "$SRC/PLACEMENT.md" "$stage/"

(cd "$stage" && bun install --frozen-lockfile ${offline:+"$offline"} --production >&2 && touch node_modules/.bun-installed)

bun -e '
  import { readFileSync, writeFileSync } from "node:fs";
  const m = JSON.parse(readFileSync(process.argv[1], "utf8"));
  m.executable = "electronics/bin/ink-electronics";
  m.spec_file = "electronics/GUIDE.md";
  writeFileSync(process.argv[2], JSON.stringify(m, null, 2) + "\n");
' "$SRC/bin/ink-electronics.ink-plugin.json" "$manifest_tmp"
publish_plugin

echo "Installed electronics plugin into $PLUGINS_DIR"
