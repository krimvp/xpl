#!/usr/bin/env bash
# Rebuilds the golden files of the Python pack from the TypeScript implementation. For each corpus there are
# two files: what `extract` returns and `classifySite` says at the start of each site (../facts.mts, through
# ../regenerate.sh --facts), and `classifySite` at every position plus module resolution (extra.mts).
#
#   fixture.json, fixture-extra.json   fixtures/py-jobrunner
#   edge.json, edge-extra.json         edge.tree.json: the syntax the pack has a rule for, and broken files
#   corpus.json, corpus-extra.json     real code of this machine's Python: part of the standard library and a
#                                      few installed packages. git ignores both; tests/python_golden.rs reads
#                                      the sources from where Python has them and skips without the files
#
# It needs a checkout with node_modules: XPL_REPO, as for ../regenerate.sh.
#
#   rust/crates/xpl-indexer/tests/golden/python/regenerate.sh            # fixture and edge
#   rust/crates/xpl-indexer/tests/golden/python/regenerate.sh --corpus   # the corpus only
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
root="$(cd "$here/../../../../../.." && pwd)"
repo="${XPL_REPO:-$root}"
[ -d "$repo/node_modules" ] || { echo "no node_modules in $repo: run npm install, or set XPL_REPO" >&2; exit 1; }
export XPL_REPO="$repo"
extra() { (cd "$repo" && npx tsx "$here/extra.mts" "$@"); }

work="$(mktemp -d "${TMPDIR:-/tmp}/xpl-python-golden.XXXXXX")"
trap 'rm -rf "${work:?}"' EXIT

if [ "${1:-}" != "--corpus" ]; then
  "$here/../regenerate.sh" --facts "$root/fixtures/py-jobrunner" "$here/fixture.json" python
  extra "$root/fixtures/py-jobrunner" "$here/fixture-extra.json"
  (cd "$repo" && npx tsx "$here/../tree.mts" unpack "$here/edge.tree.json" "$work/edge")
  "$here/../regenerate.sh" --facts "$work/edge" "$here/edge.json" python
  extra "$work/edge" "$here/edge-extra.json"
  exit 0
fi

# The corpus is copied out of the Python installation, so that discovery sees these files and nothing else.
# The goldens name the two source directories; the test reads the files from there.
stdlib="$(python3 -c 'import sysconfig; print(sysconfig.get_paths()["stdlib"])')"
site="$(python3 -c 'import sysconfig; print(sysconfig.get_paths()["purelib"])')"
mkdir "$work/stdlib" "$work/site"
copy() { # copy <from> <to> <name>...: the .py and .pyi files of each name that is there
  local from="$1" to="$2" name
  shift 2
  for name in "$@"; do
    [ -e "$from/$name" ] || continue
    (cd "$from" && find "$name" \( -name '*.py' -o -name '*.pyi' \) -not -path '*/__pycache__/*' -print0 \
      | xargs -0 -r cp --parents -t "$to")
  done
}
copy "$stdlib" "$work/stdlib" json asyncio email http unittest importlib concurrent logging xml re tomllib \
  urllib collections pathlib dataclasses.py typing.py argparse.py enum.py functools.py ast.py inspect.py \
  abc.py contextlib.py textwrap.py shlex.py
copy "$site" "$work/site" attr click anyio _pytest
"$here/../regenerate.sh" --facts "$work" "$here/corpus.json" python
extra "$work" "$here/corpus-extra.json" --hash
# where the test finds the sources: {"stdlib": <dir>, "site": <dir>}
printf '{"stdlib":"%s","site":"%s"}\n' "$stdlib" "$site" > "$here/corpus-roots.json"
