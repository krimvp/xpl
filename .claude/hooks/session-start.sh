#!/bin/bash
# SessionStart (cloud sessions only): dependencies, the built viewer and the built Rust CLI (it embeds the
# viewer), so tests, prettier, the `xpl` CLI (skills how, docs-sync) and the screenshot scripts work from the
# first turn. Idempotent, and quick on a warm cargo cache.
set -euo pipefail
if [ "${CLAUDE_CODE_REMOTE:-}" != "true" ]; then
  exit 0
fi
cd "${CLAUDE_PROJECT_DIR:-$(git rev-parse --show-toplevel)}"
npm install --no-audit --no-fund --loglevel=error
# npm run build, except that an unchanged viewer page keeps its time: cargo rebuilds the CLI, which embeds the
# page, whenever that time changes.
page=packages/viewer/dist/index.html
kept="$(mktemp)"
[ -f "$page" ] && cp -p "$page" "$kept"
npm run build -w @xpl/viewer --silent >/dev/null
if cmp -s "$page" "$kept"; then touch -r "$kept" "$page"; fi
rm -f "$kept"
cargo build --release --quiet --manifest-path rust/Cargo.toml
# origin/main is the base of needs-screenshots.sh, the stop check and pr-screenshots.sh.
git fetch -q origin main 2>/dev/null || true
echo "xpl: dependencies installed, viewer and CLI built (rust/target/release/xpl). Read AGENTS.md."
