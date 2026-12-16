#!/usr/bin/env bash
# Project OpenCode's first-parent desktop history onto the last standalone Rune base.
# Only desktop objects cross into this repository. Keep the blobless source cache separate.
set -euo pipefail
base=2f3114d433a17e55a5221431f8d2b3cc1d746713
import=e541d7aa7bc3b72a4f4f7eeebdbe7c6ca2fa5c65
url=https://github.com/anomalyco/opencode.git
target=${1:-dev}
if [[ $target != dev && ! $target =~ ^[0-9a-f]{40}$ ]]; then
    echo "Expected dev or a full OpenCode commit ID" >&2
    exit 2
fi
git cat-file -e "$base^{commit}"
common=$(git rev-parse --path-format=absolute --git-common-dir)
cache="$common/zerune-source.git"
if [[ ! -d $cache ]]; then
    git init --quiet --bare "$cache"
    git -C "$cache" remote add upstream "$url"
fi
mono() { git -C "$cache" "$@"; }
[[ $(mono remote get-url upstream) == "$url" ]]
if [[ $target == dev ]] || ! git --no-lazy-fetch -C "$cache" cat-file -e "$target^{commit}" 2>/dev/null; then
    mono fetch --no-tags --filter=blob:none upstream "$target"
    source_tip=$(mono rev-parse FETCH_HEAD)
else
    source_tip=$target
fi
if ! mono rev-list --first-parent "$source_tip" | grep -Fx "$import" >/dev/null; then
    echo "OpenCode import missing from first-parent history. Check the source revision." >&2
    exit 1
fi

# Use original authors, committers and messages. Signatures only apply to the
# original trees. The source trailer makes each projected commit traceable.
project() (
    export GIT_ALTERNATE_OBJECT_DIRECTORIES="$common/objects"
    parent=$base
    previous=$(mono rev-parse "$base^{tree}")
    mono log --first-parent --reverse --format=%H "$import..$source_tip" -- packages/desktop > "$tmp/changes"
    for commit in "$import" $(cat "$tmp/changes"); do
        tree=$(mono rev-parse "$commit:packages/desktop")
        [[ $tree != "$previous" ]] || continue
        parent=$(
            {
                printf 'tree %s\nparent %s\n' "$tree" "$parent"
                mono cat-file commit "$commit" | LC_ALL=C awk 'body || /^author / || /^committer / || !NF { print } !NF { body=1 }'
                printf '\nOpenCode-Commit: %s\n' "$commit"
            } | mono hash-object -t commit -w --stdin
        )
        previous=$tree
    done
    [[ $previous == "$(mono rev-parse "$source_tip:packages/desktop")" ]]
    mono rev-list --objects --no-object-names --missing=print "$base..$parent" > "$tmp/objects"
    sed -n 's/^?//p' "$tmp/objects" > "$tmp/missing"
    if [[ -s $tmp/missing ]]; then
        mono fetch --no-tags --no-write-fetch-head --refmap= --stdin upstream < "$tmp/missing"
    fi
    printf '%s\n^%s\n' "$parent" "$base" | mono pack-objects --revs --stdout > "$tmp/pack"
    echo "$parent"
)
tmp=$(mktemp -d)
trap 'rm -f "$tmp/desktop" "$tmp/changes" "$tmp/objects" "$tmp/missing" "$tmp/pack"; rmdir "$tmp"' EXIT
project > "$tmp/desktop"
desktop=$(cat "$tmp/desktop")
git index-pack --stdin --strict < "$tmp/pack" >/dev/null
git update-ref "refs/zerune/desktop/$source_tip" "$desktop"
printf 'OpenCode %s\nDesktop  %s\n' "$source_tip" "$desktop"
