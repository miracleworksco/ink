#!/usr/bin/env bash
# Install, inspect, or remove plugins/hw (`ink hw`) as a user plugin under
# ~/.ink/plugins/. Once installed, `ink` (CLI/MCP) picks it up automatically
# from any working directory.
#
# hw-contract runs from this checkout: it compiles boards with the sibling
# electronics plugin's vendored tscircuit and reads optional board pin data
# from INK_PATH (or a sibling catalog/), so the installed wrapper records this
# checkout's path and runs its source (reinstall if the checkout moves).
set -euo pipefail

BUN_VERSION="1.4.5"
NAME="hw-contract"
EXE="hw-contract"
SRC="$(cd "$(dirname "$(readlink -f "${BASH_SOURCE[0]}")")" && pwd)"
INK_ROOT="$(cd "$SRC/../.." && pwd)"
ELECTRONICS="$INK_ROOT/electronics"
PLUGINS_DIR="${INK_PLUGINS_DIR:-$HOME/.ink/plugins}"

usage() {
  echo "usage: install.sh [--status | --uninstall] [--dir DIR] [--no-bun-install]"
  echo "  --dir DIR         plugins directory (default \${INK_PLUGINS_DIR:-\$HOME/.ink/plugins})"
  echo "  --no-bun-install  fail instead of installing Bun $BUN_VERSION when it is missing"
}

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
    -h|--help) usage; exit 0 ;;
    *) echo "unknown option: $1" >&2; usage >&2; exit 2 ;;
  esac
  shift
done
[ -n "$PLUGINS_DIR" ] || { echo "--dir needs a non-empty directory" >&2; exit 2; }

TARGET="$PLUGINS_DIR/$NAME"
MANIFEST="$PLUGINS_DIR/ink-$NAME.ink-plugin.json"
export PATH="$HOME/.bun/bin:$PATH"

if [ "$mode" = "status" ]; then
  installed="false"
  [ -f "$MANIFEST" ] && [ -x "$TARGET/bin/$EXE" ] && installed="true"
  source=""
  [ -f "$TARGET/SOURCE" ] && source="$(cat "$TARGET/SOURCE")"
  python3 -c 'import json, os, sys; i, d, m, t, e, s = sys.argv[1:]; a = os.path.abspath
print(json.dumps({"installed": i == "true", "pluginsDir": a(d), "manifest": a(m), "target": a(t), "executable": a(e), "source": s or None}))' \
    "$installed" "$PLUGINS_DIR" "$MANIFEST" "$TARGET" "$TARGET/bin/$EXE" "$source"
  exit 0
fi

if [ "$mode" = "uninstall" ]; then
  rm -f "$MANIFEST"
  rm -rf "$TARGET" "$PLUGINS_DIR"/."$NAME"-stage.* "$PLUGINS_DIR"/."$NAME"-old.*
  echo "Removed $NAME plugin from $PLUGINS_DIR"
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
# tscircuit, which compiles a .tsx board, is the electronics plugin's pinned dependency.
if [ -d "$ELECTRONICS" ]; then
  if [ ! -f "$ELECTRONICS/node_modules/tscircuit/cli.mjs" ] || [ "$ELECTRONICS/bun.lock" -nt "$ELECTRONICS/node_modules/.bun-installed" ]; then
    (cd "$ELECTRONICS" && bun install --frozen-lockfile ${offline:+"$offline"} >&2 && touch node_modules/.bun-installed)
  fi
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

# Keep all temporary files inside one private directory so both renames stay on
# the same disk and interrupted installs roll back cleanly.
work="$(mktemp -d "${TARGET%/*}/.${TARGET##*/}-stage.XXXXXX")"
stage="$work/new"
backup="$work/previous"
manifest_tmp="$work/manifest"
publishing=false
cleanup() {
  trap "" HUP INT TERM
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

chmod 755 "$stage"
mkdir -p "$stage/bin"
printf '%s\n' "$SRC" > "$stage/SOURCE"
{
  echo '#!/usr/bin/env bash'
  echo "# hw-contract as installed by $SRC/install.sh: runs that checkout's source."
  echo 'set -euo pipefail'
  printf 'src=%q\n' "$SRC"
  echo 'export PATH="$HOME/.bun/bin:$PATH"'
  echo '[ -f "$src/bin/hw-contract" ] || { echo "hw-contract: its source $src is gone; reinstall with plugins/hw/install.sh" >&2; exit 2; }'
  echo 'command -v bun >/dev/null || { echo "hw-contract needs Bun (https://bun.sh): curl -fsSL https://bun.sh/install | bash" >&2; exit 2; }'
  echo 'exec bun "$src/bin/hw-contract" "$@"'
} > "$stage/bin/$EXE"
chmod 755 "$stage/bin/$EXE"
cp "$SRC/GUIDE.md" "$stage/"
(cd / && "$stage/bin/$EXE" --version >/dev/null) || { echo "the installed wrapper does not run" >&2; exit 2; }

python3 -c 'import json, sys
src, out, name, exe = sys.argv[1:]
m = json.load(open(src))
m["executable"] = f"{name}/bin/{exe}"
m["spec_file"] = f"{name}/GUIDE.md"
open(out, "w").write(json.dumps(m, indent=2) + "\n")' "$SRC/ink-hw.ink-plugin.json" "$manifest_tmp" "$NAME" "$EXE"
chmod 644 "$manifest_tmp"
publish_plugin

echo "Installed $NAME plugin into $PLUGINS_DIR (running $SRC)"
