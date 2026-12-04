#!/usr/bin/env bash
# Rebuilds the golden files of this directory from the TypeScript implementation:
#
#   <fixture>.index.json     `xpl index --precise off` of a copy of fixtures/<fixture> (committed)
#   xpl.index.json           the same for the repository itself: about 20 MB, so git ignores it, and the
#                            tests that read it are skipped when it is not there
#   cases.json               what @xpl/core answers without an index (golden.mts)
#   <name>.expected.json     what @xpl/core answers about <name>.index.json (golden.mts)
#   outside/<name>.*         the index, the texts and the health report of other repositories of this machine
#                            (see below): git ignores the directory, and the tests skip what is not there
#
# It needs a checkout with node_modules and a built CLI (`npm install && npm run build`). By default that is
# the checkout this script is in; XPL_REPO names another one (a git worktree has no node_modules of its own).
# The fixtures and the repository are taken from that checkout's HEAD commit.
#
#   rust/crates/xpl-core/tests/golden/regenerate.sh            # everything
#   rust/crates/xpl-core/tests/golden/regenerate.sh --cases    # only golden.mts, over the indexes that are here
#
# An index records the directory it was built from (`root`), so a rebuilt index differs from the committed one
# there, and in nothing else as long as the fixtures and the indexer did not change: the copies are committed
# with a fixed date and author, so their commit id is the same on every run.
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
repo="${XPL_REPO:-$(cd "$here/../../../../.." && pwd)}"
cli="$repo/packages/cli/dist/xpl.mjs"

if [ "${1:-}" != "--cases" ]; then
  [ -f "$cli" ] || { echo "no built CLI at $cli: run npm run build, or set XPL_REPO" >&2; exit 1; }
  work="$(mktemp -d "${TMPDIR:-/tmp}/xpl-golden.XXXXXX")"
  trap 'rm -rf "${work:?}"' EXIT

  index_copy() { # <directory> <name>: commit the copy, index it, keep the index
    (
      cd "$1"
      git init -q
      git add -A
      GIT_AUTHOR_DATE="2000-01-01T00:00:00Z" GIT_COMMITTER_DATE="2000-01-01T00:00:00Z" \
        git -c user.name=golden -c user.email=golden@example.invalid -c commit.gpgsign=false \
        commit -q -m golden
      node "$cli" index --precise off >/dev/null
    )
    cp "$1"/.explainer/index-*.json "$here/$2.index.json"
  }

  git -C "$repo" archive HEAD fixtures | tar -x -C "$work"
  for fixture in "$work"/fixtures/*-jobrunner; do
    index_copy "$fixture" "$(basename "$fixture")"
  done

  mkdir "$work/xpl"
  git -C "$repo" archive HEAD | tar -x -C "$work/xpl"
  index_copy "$work/xpl" xpl

  # Other repositories of this machine, for the checks that run over whole indexes (health): the checkouts
  # next to this one, or the directories XPL_OUTSIDE_REPOS names. One that is not there is skipped.
  rm -rf "$here/outside"
  mkdir "$here/outside" "$work/outside"
  for other in ${XPL_OUTSIDE_REPOS:-"$repo/../ken" "$repo/../aigents" "$repo/../comitia"}; do
    git -C "$other" rev-parse HEAD >/dev/null 2>&1 || continue
    name="$(basename "$other")"
    mkdir "$work/outside/$name"
    git -C "$other" archive HEAD | tar -x -C "$work/outside/$name"
    index_copy "$work/outside/$name" "outside/$name"
  done
  export XPL_OUTSIDE_WORK="$work/outside"
fi

(cd "$repo" && XPL_REPO="$repo" npx tsx "$here/golden.mts" "$here")
