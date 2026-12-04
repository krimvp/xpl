#!/usr/bin/env bash
# Rebuilds the SCIP golden files of this directory from the TypeScript implementation:
#
#   scip-map.json, scip-artifact.json, java-scip.json, scip-run.json
#       what the vitest files of the same name gave `mapScip` and the SCIP providers, and what came back
#       (vitest.config.mts wraps them with record.ts while the real tests run)
#   extra.json
#       decoder answers for damaged protobuf, Node's answers for the functions the port has its own code
#       for, the files `readConfiguration` reads, and a hash of every decoded real index (extra.mts)
#   real.json
#       only with --tools: the three real indexers on copies of the jobrunner fixtures (needs npx, go and
#       the network; several minutes on a cold cache)
#   tools.json
#       runCommand on shell commands and the three runners with a fake npx or go on PATH (tools.mts)
#
# repo.mts records a real tool on any repository, for a record kept out of git (XPL_SCIP_RECORDS).
#
# It needs a checkout with node_modules (`npm install`): this one, or the one XPL_REPO names (a git worktree
# has none of its own). tests/scip_replay.rs, tests/scip_extra.rs and tests/scip_run.rs read the files.
#
#   rust/crates/xpl-indexer/tests/golden/scip/regenerate.sh            # everything but real.json
#   rust/crates/xpl-indexer/tests/golden/scip/regenerate.sh --tools    # real.json too
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
repo="${XPL_REPO:-$(cd "$here/../../../../../.." && pwd)}"
[ -d "$repo/node_modules" ] || { echo "no node_modules in $repo: run npm install, or set XPL_REPO" >&2; exit 1; }

work="$(mktemp -d "${TMPDIR:-/tmp}/xpl-scip-golden.XXXXXX")"
trap 'rm -rf "${work:?}"' EXIT

(cd "$repo" && XPL_REPO="$repo" XPL_SCIP_RECORD="$work" npx vitest run --config "$here/vitest.config.mts")
for name in scip-map scip-artifact java-scip scip-run; do
  cp "$work/$name.json" "$here/$name.json"
done

if [ "${1:-}" = "--tools" ]; then rm -f "$here/real.json"; fi
(cd "$repo" && XPL_REPO="$repo" npx tsx "$here/extra.mts" "$here" "$@")
(cd "$repo" && XPL_REPO="$repo" npx tsx "$here/tools.mts" "$here")
