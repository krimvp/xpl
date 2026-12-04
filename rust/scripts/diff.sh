#!/bin/sh
# Runs the differential tests of xpl-cli (tests/differential*.rs): each runs the TypeScript CLI beside the Rust
# one and compares what the two print and write. A plain `cargo test` skips them, since they take most of an
# hour; this script sets XPL_DIFF=1.
#
# They need the viewer page (the Rust binary embeds it) and the TypeScript CLI. Without XPL_BUILD_VIEWER_HTML
# and XPL_TS_CLI, the script uses packages/viewer/dist/index.html and packages/cli/dist/xpl.mjs of this checkout
# and runs `npm run build` when one of them is missing. In a git worktree without node_modules, name the files
# of another checkout:
#
#   XPL_BUILD_VIEWER_HTML=../xpl/packages/viewer/dist/index.html XPL_TS_CLI=../xpl/packages/cli/dist/xpl.mjs \
#     rust/scripts/diff.sh
#
# Arguments go to cargo test (`rust/scripts/diff.sh -- --nocapture`). XPL_DIFF_ONLY, XPL_DIFF_FULL and
# XPL_DIFF_REPOS narrow or widen the runs as each test file's header says.
set -eu
root=$(cd "$(dirname "$0")/../.." && pwd)
viewer=${XPL_BUILD_VIEWER_HTML:-$root/packages/viewer/dist/index.html}
cli=${XPL_TS_CLI:-$root/packages/cli/dist/xpl.mjs}
if [ ! -f "$viewer" ] || [ ! -f "$cli" ]; then
  if [ -n "${XPL_BUILD_VIEWER_HTML:-}${XPL_TS_CLI:-}" ]; then
    echo "diff.sh: no viewer page at $viewer or no TypeScript CLI at $cli" >&2
    exit 1
  fi
  (cd "$root" && npm run build)
fi
cd "$root/rust"
XPL_DIFF=1 XPL_BUILD_VIEWER_HTML=$viewer XPL_TS_CLI=$cli exec cargo test -p xpl-cli --test 'differential*' "$@"
