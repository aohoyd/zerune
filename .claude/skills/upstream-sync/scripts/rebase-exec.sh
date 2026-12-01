#!/bin/sh
# Run from the candidate worktree, including when invoked by git rebase --exec.
set -eu
cd "$(git rev-parse --show-toplevel)"
cargo check --locked --workspace
cargo check --locked --manifest-path apps/agent-engine/Cargo.toml
scripts/guardrails.sh
