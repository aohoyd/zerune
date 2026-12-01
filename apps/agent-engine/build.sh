#!/usr/bin/env bash
# Build the standalone sidecar and print the executable path for staging or hashing.
set -euo pipefail
engine=$(cd "$(dirname "$0")" && pwd)
profile=${1:-dev}
triple=${2:-}
args=(--locked --manifest-path "$engine/Cargo.toml" --target-dir "$engine/target" --profile "$profile")
if [[ -n $triple ]]; then args+=(--target "$triple"); fi
cargo build "${args[@]}" >&2
output=$profile
if [[ $profile == dev ]]; then output=debug; fi
printf '%s\n' "$engine/target/${triple:+$triple/}$output/opencode-agent-engine"
