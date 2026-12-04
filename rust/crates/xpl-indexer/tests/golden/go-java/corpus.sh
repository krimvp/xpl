#!/usr/bin/env bash
# Writes what the TypeScript Go and Java packs make of real code, for tests/go_java_facts.rs to compare with.
#
#   corpus.sh --committed     the goldens in this directory: edge.tree.json and the go-jobrunner and
#                             java-jobrunner fixtures (<name>.facts.json, <name>.extras.json). Run it after a
#                             change to edge.tree.json, to a fixture, or to what the TypeScript packs extract.
#   corpus.sh                 the big corpora, which git ignores: one directory each below
#                             rust/target/go-java-corpus (or XPL_GO_JAVA_CORPUS), with the sources in src/
#                             and TypeScript's answers in facts.json and extras.json:
#       go-std                part of the Go standard library, from $(go env GOROOT)/src
#       java-libs             the sources of gson, commons-lang3 and guava, from Maven Central
#       mutants               12 damaged copies of each edge and fixture file and of a few files of the two
#                             corpora above (mutate.py): missing names, cut-off files, stray tokens
#       <name>                `git archive HEAD` of each checkout named in XPL_GO_JAVA_REPOS (paths, separated
#                             by spaces); the name is the directory's
#
# A corpus that cannot be built (no Go, no network) is left out with a note; the test compares what is there.
# It needs a checkout with node_modules: this one, or XPL_REPO (a git worktree has none of its own).
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
repo="${XPL_REPO:-$(cd "$here/../../../../../.." && pwd)}"
[ -d "$repo/node_modules" ] || { echo "no node_modules in $repo: run npm install, or set XPL_REPO" >&2; exit 1; }

# TypeScript's answers for the sources in $1, written to $2 (facts) and $3 (extras).
answers() {
  XPL_REPO="$repo" "$here/../regenerate.sh" --facts "$1" "$2" go java
  (cd "$repo" && XPL_REPO="$repo" npx tsx "$here/extras.mts" "$1" "$3")
}

work="$(mktemp -d "${TMPDIR:-/tmp}/xpl-go-java.XXXXXX")"
trap 'rm -rf "${work:?}"' EXIT
edge="$work/edge"
(cd "$repo" && npx tsx "$here/../tree.mts" unpack "$here/edge.tree.json" "$edge")

if [ "${1:-}" = "--committed" ]; then
  answers "$edge" "$here/edge.facts.json" "$here/edge.extras.json"
  for fixture in go-jobrunner java-jobrunner; do
    answers "$repo/fixtures/$fixture" "$here/$fixture.facts.json" "$here/$fixture.extras.json"
  done
  exit 0
fi

out="${XPL_GO_JAVA_CORPUS:-$here/../../../../../target/go-java-corpus}"
mkdir -p "$out"
out="$(cd "$out" && pwd)"

# A fresh, empty $out/<name>/src; prints the path.
fresh() {
  rm -rf "${out:?}/$1"
  mkdir -p "$out/$1/src"
  echo "$out/$1/src"
}

finish() {
  answers "$out/$1/src" "$out/$1/facts.json" "$out/$1/extras.json"
}

if goroot="$(go env GOROOT 2>/dev/null)" && [ -d "$goroot/src" ]; then
  src="$(fresh go-std)"
  cp "$goroot/src/go.mod" "$src/"
  for package in bufio bytes context database/sql encoding/json errors fmt go/ast go/token go/types io \
    net/http net/url os reflect sort strings sync text/template time; do
    mkdir -p "$src/$(dirname "$package")"
    cp -r "$goroot/src/$package" "$src/$package"
  done
  finish go-std
else
  echo "left out go-std: no Go toolchain" >&2
fi

# The jars stay in $out/jars: Maven Central limits how often one address may fetch.
central="https://repo1.maven.org/maven2"
mkdir -p "$out/jars"
src="$(fresh java-libs)"
fetched=1
for jar in com/google/code/gson/gson/2.11.0/gson-2.11.0-sources.jar \
  org/apache/commons/commons-lang3/3.17.0/commons-lang3-3.17.0-sources.jar \
  com/google/guava/guava/33.3.1-jre/guava-33.3.1-jre-sources.jar; do
  file="$out/jars/$(basename "$jar")"
  [ -s "$file" ] || curl -fsSL "$central/$jar" -o "$file" || { rm -f "$file"; fetched=0; break; }
  name="$(basename "$jar" -sources.jar)"
  mkdir "$src/$name"
  unzip -q "$file" -d "$src/$name"
done
if [ "$fetched" = 1 ]; then
  finish java-libs
else
  rm -rf "${out:?}/java-libs"
  echo "left out java-libs: could not fetch the source jars from $central" >&2
fi

# Damaged copies of the committed files and of a few real ones: error recovery, which whole files never show.
if command -v python3 >/dev/null; then
  src="$(fresh mutants)"
  roots=("$edge" "$repo/fixtures/go-jobrunner" "$repo/fixtures/java-jobrunner")
  for more in go-std/src/context go-std/src/errors go-std/src/sort java-libs/src/gson-2.11.0/com/google/gson/stream; do
    [ -d "$out/$more" ] && roots+=("$out/$more")
  done
  python3 "$here/mutate.py" "$src" "${roots[@]}"
  cp "$edge/go.mod" "$src/go.mod"
  finish mutants
else
  echo "left out mutants: no python3" >&2
fi

for checkout in ${XPL_GO_JAVA_REPOS:-}; do
  name="$(basename "$checkout")"
  src="$(fresh "$name")"
  git -C "$checkout" archive HEAD | tar -x -C "$src"
  finish "$name"
done
