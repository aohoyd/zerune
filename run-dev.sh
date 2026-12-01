#!/usr/bin/env bash
# Launch the live desktop app with the local coding-agent engine.
set -euo pipefail

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
if (( $# == 0 )); then
  set -- --directory "$repo_root"
fi
exec "$repo_root/scripts/dev-fast.sh" "$@"
