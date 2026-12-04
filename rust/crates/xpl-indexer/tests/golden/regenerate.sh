#!/usr/bin/env bash
# Rebuilds the golden files of this directory from the TypeScript implementation:
#
#   syntax-sample.json     web-tree-sitter's nodes of every file in syntax-sample/ (syntax-dump.mts)
#   syntax-fixtures.json   the same for fixtures/
#   syntax-xpl.json        the same for the whole repository: git ignores it, and the test that reads it
#                          skips the files that changed since
#   cases.json             what @xpl/indexer answers for recorded inputs (golden.mts)
#   facts.json             what the language packs extract from syntax-sample/ and a few fixture files
#                          (facts.mts): the data types of the packs are checked against it
#
# It needs a checkout with node_modules (`npm install`). By default that is the checkout this script is in;
# XPL_REPO names another one (a git worktree has no node_modules of its own). The fixtures and the repository
# are the files of one pinned commit (XPL_GOLDEN_COMMIT below), so that the answers do not move with HEAD;
# cases.json records the commit, and tests/golden.rs takes the same files from git.
#
#   rust/crates/xpl-indexer/tests/golden/regenerate.sh                           # everything
#   rust/crates/xpl-indexer/tests/golden/regenerate.sh --cases                   # only golden.mts
#   rust/crates/xpl-indexer/tests/golden/regenerate.sh --syntax-diff <dir> <file>
#       the first lines where the Rust dump of <dir>/<file> differs from web-tree-sitter's
#   rust/crates/xpl-indexer/tests/golden/regenerate.sh --facts <dir> <out.json> [pack id...]
#       what the TypeScript packs extract from the files below <dir> (facts.mts), for a pack's tests
#   rust/crates/xpl-indexer/tests/golden/regenerate.sh --seam
#       seam-sample.json  what TypeScript's resolver, HTTP pass and resource pass were given and answered
#                         for the seven fixtures and for seam-edge/ (seam-dump.mts)
#       seam-cases.json   the same for every `indexFiles` call of the unit tests of those passes
#                         (seam-cases.mts)
#       seam-experiment.json  what `TypeScriptResolutionExperiment.resolve` was given and answered, build
#                         after build, through the mutation sequences of its own test (seam-experiment.mts)
#       seam-corpus/xpl.json   the same for the whole repository at XPL_SEAM_COMMIT: git ignores it
#   rust/crates/xpl-indexer/tests/golden/regenerate.sh --seam-corpus <name>=<git checkout>...
#       seam-corpus/<name>.json for the files of HEAD of other repositories (git ignores them); tests/seam.rs
#       compares every file that is there
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
repo="${XPL_REPO:-$(cd "$here/../../../../.." && pwd)}"
[ -d "$repo/node_modules" ] || { echo "no node_modules in $repo: run npm install, or set XPL_REPO" >&2; exit 1; }
commit="${XPL_GOLDEN_COMMIT:-f6d49206e01566c45fafba51d2cd06585a93bd26}"
tsx() { (cd "$repo" && XPL_REPO="$repo" XPL_GOLDEN_COMMIT="$commit" npx tsx "$@"); }

if [ "${1:-}" = "--syntax-diff" ]; then
  dir="$(cd "$2" && pwd)"
  diff <(tsx "$here/syntax-dump.mts" "$dir" --full "$3") \
       <(cd "$here/../.." && cargo run -q --example syntax_dump -- "$dir/$3") | head -40
  exit 0
fi

if [ "${1:-}" = "--facts" ]; then
  shift
  tsx "$here/facts.mts" "$@"
  exit 0
fi

work="$(mktemp -d "${TMPDIR:-/tmp}/xpl-indexer-golden.XXXXXX")"
trap 'rm -rf "${work:?}"' EXIT

if [ "${1:-}" = "--seam" ] || [ "${1:-}" = "--seam-corpus" ]; then
  seam_commit="${XPL_SEAM_COMMIT:-569f0b9ad26ed1a332634c5ef751802e7cc7314e}"
  mkdir -p "$here/seam-corpus"
  archive() { mkdir -p "$work/$1" && git -C "$2" archive "$3" | tar -x -C "$work/$1"; }
  if [ "$1" = "--seam-corpus" ]; then
    shift
    for corpus in "$@"; do
      name="${corpus%%=*}"
      archive "$name" "${corpus#*=}" HEAD
      tsx "$here/seam-dump.mts" "$here/seam-corpus/$name.json" "$name=$work/$name"
    done
    exit 0
  fi
  archive xpl "$repo" "$seam_commit"
  cp -r "$here/seam-edge" "$work/seam-edge"
  sample=()
  for fixture in "$work"/xpl/fixtures/*/; do
    sample+=("$(basename "$fixture")=${fixture%/}")
  done
  tsx "$here/seam-dump.mts" "$here/seam-sample.json" "${sample[@]}" "seam-edge=$work/seam-edge"
  tsx "$here/seam-dump.mts" "$here/seam-corpus/xpl.json" "xpl=$work/xpl"
  tsx "$here/seam-cases.mts" "$here/seam-cases.json"
  tsx "$here/seam-experiment.mts" "$here/seam-experiment.json"
  exit 0
fi

mkdir "$work/xpl"
git -C "$repo" archive "$commit" | tar -x -C "$work/xpl"

if [ "${1:-}" != "--cases" ]; then
  tsx "$here/syntax-dump.mts" "$here/syntax-sample" "$here/syntax-sample.json"
  tsx "$here/syntax-dump.mts" "$work/xpl/fixtures" "$here/syntax-fixtures.json"
  tsx "$here/syntax-dump.mts" "$work/xpl" "$here/syntax-xpl.json"
fi

tsx "$here/golden.mts" "$here" "$work"

mkdir -p "$work/facts"
cp -r "$here/syntax-sample" "$work/facts/sample"
for file in \
  ts-jobrunner/src/bus.ts ts-jobrunner/package.json ts-jobrunner/config/default.yaml \
  py-jobrunner/jobrunner/bus.py py-jobrunner/pyproject.toml \
  go-jobrunner/internal/queue/deadletter.go go-jobrunner/internal/worker/pool.go \
  java-jobrunner/src/main/java/jobrunner/EventBus.java java-jobrunner/src/main/java/jobrunner/BaseHandler.java
do
  mkdir -p "$work/facts/$(dirname "$file")"
  cp "$work/xpl/fixtures/$file" "$work/facts/$file"
done
tsx "$here/facts.mts" "$work/facts" "$here/facts.json"
