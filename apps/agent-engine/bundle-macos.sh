#!/usr/bin/env bash
# Called by desktop/scripts/bundle.sh from apps/desktop with its checked binary and bundle id.
set -euo pipefail
bin=$1
bundle_id=$2
shift 2
agent=$(../agent-engine/build.sh)
stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
app="$stage/OpenCode (Rune).app"
installer=$(../../scripts/rune-path mac-app)
# Use the pinned Rune installer's development bundle metadata before signing the nested executable.
python3 - "$(dirname "$installer")" "$app" "$bundle_id" "$bin" <<'PYBUILD'
from pathlib import Path
from types import SimpleNamespace
import sys
sys.path.insert(0, sys.argv[1])
from mac_app_install import build
build(Path(sys.argv[2]), SimpleNamespace(bundle=None, id=sys.argv[3], bin=sys.argv[4],
    name="OpenCode (Rune)", exe="opencode-desktop", icon="assets/icon.icns", scheme=None, mic=None))
PYBUILD
install -m755 "$agent" "$app/Contents/MacOS/opencode-agent-engine"
identity=${MAC_APP_SIGN:--}
if ! codesign --force --sign "$identity" "$app/Contents/MacOS/opencode-agent-engine"; then
  identity=-
  codesign --force --sign "$identity" "$app/Contents/MacOS/opencode-agent-engine"
fi
codesign --force --sign "$identity" "$app"
# shellcheck disable=SC2086
"$installer" --name "OpenCode (Rune)" --id "$bundle_id" --exe opencode-desktop \
  --bundle "$app" ${MAC_APP_FLAGS:-} -- "$@"
