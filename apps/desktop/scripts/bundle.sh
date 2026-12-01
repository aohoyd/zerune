#!/usr/bin/env bash
# Installs a build as "OpenCode Dev.app" in ~/Applications and relaunches it without the window
# blinking (the repo's scripts/mac-app). Pass app arguments after the binary path:
#   apps/desktop/scripts/bundle.sh target/release/opencode-desktop --live
#   MAC_APP_FLAGS="--wait-idle 20" apps/desktop/scripts/bundle.sh ...   (unattended rebuilds)
set -euo pipefail
cd "$(dirname "$0")/.."
BIN=${1:-../../target/release/opencode-desktop}
shift || true
test -x "$BIN" || { echo "no binary at $BIN (build with: cargo build --release -p opencode-desktop)" >&2; exit 1; }
BUNDLE_ID=${OPENCODE_RUNE_BUNDLE_ID:-anomaly.opencode-rune.dev}
agent_target=../agent-engine/target
cargo build --locked --manifest-path ../agent-engine/Cargo.toml --target-dir "$agent_target"
stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
app="$stage/OpenCode (Rune).app"
installer=$(../../scripts/rune-path mac-app)
# Use the pinned Rune installer's development bundle metadata before signing the nested executable.
python3 - "$(dirname "$installer")" "$app" "$BUNDLE_ID" "$BIN" <<'PYBUILD'
from pathlib import Path
from types import SimpleNamespace
import sys
sys.path.insert(0, sys.argv[1])
from mac_app_install import build
build(Path(sys.argv[2]), SimpleNamespace(bundle=None, id=sys.argv[3], bin=sys.argv[4],
    name="OpenCode (Rune)", exe="opencode-desktop", icon="assets/icon.icns", scheme=None, mic=None))
PYBUILD
install -m755 "$agent_target/debug/opencode-agent-engine" "$app/Contents/MacOS/opencode-agent-engine"
identity=${MAC_APP_SIGN:--}
if ! codesign --force --sign "$identity" "$app/Contents/MacOS/opencode-agent-engine"; then
  identity=-
  codesign --force --sign "$identity" "$app/Contents/MacOS/opencode-agent-engine"
fi
codesign --force --sign "$identity" "$app"
# shellcheck disable=SC2086
"$installer" --name "OpenCode (Rune)" --id "$BUNDLE_ID" --exe opencode-desktop \
  --bundle "$app" ${MAC_APP_FLAGS:-} -- "$@"
