#!/usr/bin/env bash
# Writes the golden files of tests/draft_golden.rs from the TypeScript draft engine (draft.mts):
#
#   golden/draft/<fixture>.json       the seven fixtures, with the indexes of xpl-core's goldens (committed)
#   golden/draft/outside/<name>.json  bigger repositories (git ignores them): xpl at 569f0b9 and the checkouts
#                                     next to this one (ken, comitia), copied into $XPL_DRAFT_CORPORA and indexed
#                                     there with the TypeScript CLI. The test reads the code from that directory.
#                                     Also the made-up repositories of draft-repos.sh (lib, services, mixins): the
#                                     shapes of project that no fixture has.
#
# It needs a checkout with node_modules and a built CLI; XPL_REPO names it (default: the main checkout of this
# worktree's repository).
#
#   rust/crates/xpl-cli/tests/golden/draft.sh              # everything
#   rust/crates/xpl-cli/tests/golden/draft.sh --fixtures   # the fixtures only
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
worktree="$(cd "$here/../../../../.." && pwd)"
repo="${XPL_REPO:-$(dirname "$(git -C "$worktree" rev-parse --path-format=absolute --git-common-dir)")}"
cli="$repo/packages/cli/dist/xpl.mjs"
out="$here/draft"
mkdir -p "$out/outside"

run() { # <out> <name> <root> <index> [<change repo> <head>]
  (cd "$repo" && XPL_REPO="$repo" npx tsx "$here/draft.mts" "$@")
}

for fixture in "$worktree"/fixtures/*-jobrunner; do
  name="$(basename "$fixture")"
  run "$out/$name.json" "$name" "$fixture" "$worktree/rust/crates/xpl-core/tests/golden/$name.index.json"
done
[ "${1:-}" = "--fixtures" ] && exit 0

corpora="${XPL_DRAFT_CORPORA:?set XPL_DRAFT_CORPORA to a directory for the copies of the repositories}"
mkdir -p "$corpora"
commit_and_index() { # <dir>
  (
    cd "$1"
    git init -q
    git add -A
    GIT_AUTHOR_DATE="2000-01-01T00:00:00Z" GIT_COMMITTER_DATE="2000-01-01T00:00:00Z" \
      git -c user.name=golden -c user.email=golden@example.invalid -c commit.gpgsign=false \
      commit -q -m golden
    node "$cli" index --precise off >/dev/null
  )
}
copy() { # <name> <repository> <commit>: a committed copy of the repository at the commit, indexed
  local dir="$corpora/$1"
  if [ ! -d "$dir/.explainer" ]; then
    mkdir -p "$dir"
    git -C "$2" archive "$3" | tar -x -C "$dir"
    commit_and_index "$dir"
  fi
  run "$out/outside/$1.json" "$1" "$dir" "$(ls "$dir"/.explainer/index-*.json)" "$2" "$3"
}
copy xpl "$repo" 569f0b9
for other in ${XPL_OUTSIDE_REPOS:-"$repo/../ken" "$repo/../comitia"}; do
  git -C "$other" rev-parse HEAD >/dev/null 2>&1 || continue
  copy "$(basename "$other")" "$other" "$(git -C "$other" rev-parse HEAD)"
done
[ -d "$corpora/made" ] || "$here/draft-repos.sh" "$corpora/made"
for dir in "$corpora"/made/*/; do
  name="made-$(basename "$dir")"
  [ -d "$dir/.explainer" ] || commit_and_index "$dir"
  run "$out/outside/$name.json" "$name" "${dir%/}" "$(ls "$dir"/.explainer/index-*.json)"
done
