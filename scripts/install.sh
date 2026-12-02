#!/usr/bin/env bash
# Build, sign, install and launch ~/Applications/Zerune.app.
# MAC_APP_SIGN can be a Keychain code-signing identity name or its SHA-1 hash.
set -euo pipefail

usage() { echo "Usage: scripts/install.sh [--release] [--sign IDENTITY]"; }
build=(cargo build -p opencode-desktop --bin zerune)
while (( $# )); do
    case "$1" in
        --release) build+=(--release) ;;
        --sign)
            [[ -n ${2:-} ]] || { usage >&2; exit 2; }
            export MAC_APP_SIGN="$2"
            shift ;;
        -h|--help) usage; exit 0 ;;
        *) usage >&2; exit 2 ;;
    esac
    shift
done

[[ $(uname -s) == Darwin ]] || { echo "This installer builds the macOS app." >&2; exit 1; }
cd "$(dirname "$0")/.."
# Cargo supplies the actual path, including any configured profile or target directory.
bin=$("${build[@]}" --message-format=json-render-diagnostics | python3 -c '
import json, sys
for line in sys.stdin:
    msg = json.loads(line)
    if msg.get("target", {}).get("name") == "zerune" and msg.get("executable"):
        print(msg["executable"])
')
exec apps/desktop/scripts/bundle.sh "$bin" --live
