#!/usr/bin/env bash
# Writes what the TypeScript implementation of the TypeScript pack answers, for tests/typescript_corpus.rs:
#
#   <name>.facts.json     what the pack extracts from every file (facts.mts)
#   <name>.answers.json   classifySite at every word, resolveModule for every module (typescript-answers.mts)
#   ts-modules-cases.json  ts-modules.ts on inputs no repository has, inputs included (ts-modules-cases.mts)
#
#   rust/crates/xpl-indexer/tests/golden/typescript-corpus.sh
#       the two committed corpora, into this directory: typescript-sample.tree.json and
#       fixtures/ts-jobrunner; and
#       ts-modules-cases.json
#   rust/crates/xpl-indexer/tests/golden/typescript-corpus.sh --repos [name=checkout ...]
#       whole repositories, into rust/target/typescript-corpus (or XPL_TS_CORPUS), sources included: this
#       repository at the commit below as `xpl`, and HEAD of each checkout named
#
# It needs a checkout with node_modules; XPL_REPO names one (see regenerate.sh).
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
root="$(cd "$here/../../../../.." && pwd)"
repo="${XPL_REPO:-$root}"
[ -d "$repo/node_modules" ] || { echo "no node_modules in $repo: run npm install, or set XPL_REPO" >&2; exit 1; }
commit="${XPL_TS_CORPUS_COMMIT:-569f0b9ad26ed1a332634c5ef751802e7cc7314e}"

# answers <directory> <out prefix>
answers() {
  XPL_REPO="$repo" "$here/regenerate.sh" --facts "$1" "$2.facts.json" typescript
  (cd "$repo" && XPL_REPO="$repo" npx tsx "$here/typescript-answers.mts" "$1" "$2.answers.json")
}

if [ "${1:-}" != "--repos" ]; then
  work="$(mktemp -d "${TMPDIR:-/tmp}/xpl-typescript-corpus.XXXXXX")"
  trap 'rm -rf "${work:?}"' EXIT
  (cd "$repo" && npx tsx "$here/tree.mts" unpack "$here/typescript-sample.tree.json" "$work/typescript-sample")
  answers "$work/typescript-sample" "$here/typescript-sample"
  answers "$root/fixtures/ts-jobrunner" "$here/typescript-jobrunner"
  (cd "$repo" && XPL_REPO="$repo" npx tsx "$here/ts-modules-cases.mts" "$here/ts-modules-cases.json")
  exit 0
fi
shift

out="${XPL_TS_CORPUS:-$root/rust/target/typescript-corpus}"
mkdir -p "$out"
# archive <name> <checkout> <commit>
archive() {
  rm -rf "${out:?}/$1"
  mkdir "$out/$1"
  git -C "$2" archive "$3" | tar -x -C "$out/$1"
  answers "$out/$1" "$out/$1"
}
archive xpl "$root" "$commit"
for pair in "$@"; do
  archive "${pair%%=*}" "${pair#*=}" HEAD
done
