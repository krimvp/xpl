#!/usr/bin/env bash
# Rebuilds the golden files of this directory from the TypeScript implementation:
#
#   syntax-sample.json     web-tree-sitter's nodes of every file of syntax-sample.tree.json (syntax-dump.mts)
#   syntax-fixtures.json   the same for fixtures/
#   syntax-xpl.json        the same for the whole repository: git ignores it, and the test that reads it
#                          skips the files that changed since
#   cases.json             what @xpl/indexer answers for recorded inputs (golden.mts)
#   facts.json             what the language packs extract from syntax-sample.tree.json and a few fixture
#                          files (facts.mts): the data types of the packs are checked against it
#
# It needs a checkout with node_modules (`npm install`). By default that is the checkout this script is in;
# XPL_REPO names another one (a git worktree has no node_modules of its own). The fixtures and the repository
# are the files of one pinned commit (XPL_GOLDEN_COMMIT below), so that the answers do not move with HEAD;
# cases.json records the commit, and tests/golden.rs takes the same files from git.
#
#   rust/crates/xpl-indexer/tests/golden/regenerate.sh                           # everything
#   rust/crates/xpl-indexer/tests/golden/regenerate.sh --cases                   # only golden.mts
#   rust/crates/xpl-indexer/tests/golden/regenerate.sh --syntax-diff <dir> <file>
#       the first lines where the Rust dump of <dir>/<file> differs from web-tree-sitter's; for a file of a
#       packed tree, unpack it first (tree.mts)
#   rust/crates/xpl-indexer/tests/golden/regenerate.sh --facts <dir> <out.json> [pack id...]
#       what the TypeScript packs extract from the files below <dir> (facts.mts), for a pack's tests
#   rust/crates/xpl-indexer/tests/golden/regenerate.sh --seam
#       seam-sample.json  what TypeScript's resolver, HTTP pass and resource pass were given and answered
#                         for the seven fixtures and for seam-edge.tree.json (seam-dump.mts)
#       seam-experiment.json  what `TypeScriptResolutionExperiment.resolve` was given and answered, build
#                         after build, through the mutation sequences of its own test (seam-experiment.mts)
#       seam-corpus/xpl.json   the same for the whole repository at XPL_SEAM_COMMIT: git ignores it
#       mutation-scenarios.json  `mutationScenarios` of scripts/semantic-invalidation-scenarios.ts, for
#                         tests/typescript_experiment.rs to run through `build_index`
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

# ─── build_index goldens (tests/build_golden.rs) ─────────────────────────────────────────────────
#   regenerate.sh --build
#       build/<fixture>.index.json and .meta.json: TypeScript's buildIndex of each fixture of HEAD, copied out;
#       build/<fixture>-scip.*.json: the ts, py and go fixtures with the SCIP runs of scip/real.json played back
#   regenerate.sh --build-corpus <name>=<git checkout>[@<rev>]...
#       build-corpus/<name>.*.json (git ignores them) for the files of <rev> (default HEAD), extracted to
#       $XPL_CORPUS_DIR/<name> (default /tmp/xpl-build-corpora) and committed to a fresh git repository there,
#       so that discovery and the commit id go through git. The Rust test builds the same directory.
if [ "${1:-}" = "--build" ]; then
  mkdir -p "$here/build"
  git -C "$repo" archive HEAD fixtures | tar -x -C "$work"
  fixtures=()
  for fixture in "$work"/fixtures/*/; do
    fixtures+=("$(basename "$fixture")=${fixture%/}")
  done
  for fixture in ts-jobrunner py-jobrunner go-jobrunner; do
    cp -r "$work/fixtures/$fixture" "$work/fixtures/$fixture-scip"
    fixtures+=("--scip" "$here/scip/real.json" "$fixture-scip=$work/fixtures/$fixture-scip")
  done
  tsx "$here/build-index.mts" "$here/build" "${fixtures[@]}"
  exit 0
fi
if [ "${1:-}" = "--build-corpus" ]; then
  shift
  corpora_dir="${XPL_CORPUS_DIR:-/tmp/xpl-build-corpora}"
  mkdir -p "$here/build-corpus" "$corpora_dir"
  corpora=()
  for corpus in "$@"; do
    name="${corpus%%=*}"
    source="${corpus#*=}"
    rev=HEAD
    case "$source" in *@*) rev="${source##*@}"; source="${source%@*}";; esac
    dir="$corpora_dir/$name"
    rm -rf "$dir" && mkdir -p "$dir"
    git -C "$source" archive "$rev" | tar -x -C "$dir"
    (cd "$dir" && git init -q -b main && git add -A \
      && GIT_AUTHOR_NAME=t GIT_AUTHOR_EMAIL=t@example.com GIT_COMMITTER_NAME=t GIT_COMMITTER_EMAIL=t@example.com \
         GIT_AUTHOR_DATE=2026-01-01T00:00:00Z GIT_COMMITTER_DATE=2026-01-01T00:00:00Z \
         git commit -q -m corpus)
    corpora+=("$name=$dir")
  done
  tsx "$here/build-index.mts" "$here/build-corpus" "${corpora[@]}"
  exit 0
fi
# ─── end of the build_index goldens ──────────────────────────────────────────────────────────────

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
  tsx "$here/tree.mts" unpack "$here/seam-edge.tree.json" "$work/seam-edge"
  sample=()
  for fixture in "$work"/xpl/fixtures/*/; do
    sample+=("$(basename "$fixture")=${fixture%/}")
  done
  tsx "$here/seam-dump.mts" "$here/seam-sample.json" "${sample[@]}" "seam-edge=$work/seam-edge"
  tsx "$here/seam-dump.mts" "$here/seam-corpus/xpl.json" "xpl=$work/xpl"
  tsx "$here/seam-experiment.mts" "$here/seam-experiment.json"
  tsx -e 'import("./scripts/semantic-invalidation-scenarios.ts").then((m) => process.stdout.write(JSON.stringify(m.mutationScenarios, null, 1) + "\n"))' \
    > "$here/mutation-scenarios.json"
  exit 0
fi

mkdir "$work/xpl"
git -C "$repo" archive "$commit" | tar -x -C "$work/xpl"
tsx "$here/tree.mts" unpack "$here/syntax-sample.tree.json" "$work/syntax-sample"

if [ "${1:-}" != "--cases" ]; then
  tsx "$here/syntax-dump.mts" "$work/syntax-sample" "$here/syntax-sample.json"
  tsx "$here/syntax-dump.mts" "$work/xpl/fixtures" "$here/syntax-fixtures.json"
  tsx "$here/syntax-dump.mts" "$work/xpl" "$here/syntax-xpl.json"
fi

tsx "$here/golden.mts" "$here" "$work"

mkdir -p "$work/facts"
cp -r "$work/syntax-sample" "$work/facts/sample"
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
