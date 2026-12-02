#!/usr/bin/env bash
# Called by desktop/scripts/bundle.sh from apps/desktop with its checked binary and bundle id.
set -euo pipefail
bin=$1
bundle_id=$2
shift 2
agent=${ZERUNE_AGENT_BIN:-$(../agent-engine/build.sh)}
stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
app="$stage/Zerune.app"
installer=$(../../scripts/rune-path mac-app)
# Use the pinned Rune installer's development bundle metadata before signing the nested executable.
python3 - "$installer" "$app" "$bundle_id" "$bin" "$agent" "$@" <<'PYBUILD'
import argparse
import os
from pathlib import Path
import shlex
import shutil
import subprocess
import sys

installer, app, bundle_id, binary, agent, *launch_args = sys.argv[1:]
sys.path.insert(0, str(Path(installer).parent))
from mac_app_install import build

flags = shlex.split(os.environ.get("MAC_APP_FLAGS", ""))
parser = argparse.ArgumentParser(add_help=False, allow_abbrev=False)
parser.add_argument("--icon", default="assets/icon.icns")
parser.add_argument("--scheme")
parser.add_argument("--mic")
metadata, _ = parser.parse_known_args(flags)
metadata.bundle, metadata.id, metadata.bin = None, bundle_id, binary
metadata.name, metadata.exe = "Zerune", "zerune"
build(Path(app), metadata)

sidecar = Path(app) / "Contents/MacOS/zerune-engine"
shutil.copy2(agent, sidecar)
sidecar.chmod(0o755)
identity = os.environ.get("MAC_APP_SIGN") or "-"
for artifact in [sidecar, app]:
    subprocess.run(["codesign", "--force", "--sign", identity, artifact], check=True)
subprocess.run([installer, "--name", "Zerune", "--id", bundle_id, "--exe", "zerune",
                "--bundle", app, *flags, "--", *launch_args], check=True)
PYBUILD
install -m755 "$agent" "$app/Contents/MacOS/opencode-agent-engine"
identity=${MAC_APP_SIGN:--}
codesign --force --sign "$identity" "$app/Contents/MacOS/opencode-agent-engine"
codesign --force --sign "$identity" "$app"
# shellcheck disable=SC2086
"$installer" --name "Zerune" --id "$bundle_id" --exe zerune \
  --bundle "$app" ${MAC_APP_FLAGS:-} -- "$@"
