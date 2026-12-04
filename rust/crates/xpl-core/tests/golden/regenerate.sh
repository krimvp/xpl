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
#   live/<fixture>.*         live guides of three fixtures: the change (`.sh`) and the patch (`.patch.json`) are
#                            written by hand, the rest is what the TypeScript made of them (see below)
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

  # Live guides, for live.rs: a committed copy of three fixtures, each changed in its working tree by
  # live/<fixture>.sh (edited, new, deleted and renamed files), then one cycle of `xpl live`, which indexes the
  # tree, records the change and drafts the maps, and then live/<fixture>.patch.json applied to that guide:
  # the design level and the tour an agent writes (skill/code-explainer/reference/live.md). golden.mts reads
  # the copies from XPL_LIVE_WORK and keeps what the tests need in live/<fixture>.json.
  insert() { # <file> <line> <text>: a new line before that line
    awk -v at="$2" -v text="$3" 'NR == at { print text } { print }' "$1" >"$1.new" && mv "$1.new" "$1"
  }
  replace() { # <file> <line> <text>: other text on that line
    awk -v at="$2" -v text="$3" 'NR == at { print text; next } { print }' "$1" >"$1.new" && mv "$1.new" "$1"
  }
  mkdir "$work/live"
  for edit in "$here"/live/*.sh; do
    name="$(basename "$edit" .sh)"
    git -C "$repo" archive HEAD "fixtures/$name" | tar -x -C "$work/live" --strip-components=1
    (
      cd "$work/live/$name"
      git init -q
      git add -A
      GIT_AUTHOR_DATE="2000-01-01T00:00:00Z" GIT_COMMITTER_DATE="2000-01-01T00:00:00Z" \
        git -c user.name=golden -c user.email=golden@example.invalid -c commit.gpgsign=false \
        commit -q -m golden
      . "$edit"
      node "$cli" live --once --precise off --json >"$work/live/$name.status.json"
      cp .explainer/live.explainer.json "$work/live/$name.drafted.json"
      node "$cli" apply live "$here/live/$name.patch.json" >/dev/null
    )
  done
  export XPL_LIVE_WORK="$work/live"
fi

(cd "$repo" && XPL_REPO="$repo" npx tsx "$here/golden.mts" "$here")
