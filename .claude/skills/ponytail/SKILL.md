---
name: ponytail
description: The laziest solution that works, in xpl - question whether code needs to exist, reuse what the repo already has, then the platform, then the fewest lines. Use on any coding task (writing, fixing, refactoring, choosing a dependency), and when the user says "ponytail", "be lazy", "simplest solution", "yagni" or complains about bloat.
---

# Ponytail

Lazy means efficient, not careless. The best code is the code never written. Read fully, then be lazy.

## The ladder

Understand the problem and trace the real flow first. Then stop at the first rung that holds:

1. **Does this need to exist?** Speculative need: skip it and say so in one line.
2. **Is it already in the repo?** xpl has a lot of shared machinery. Look before writing:
   - text and hashing: `xpl-core/src/text.rs` (`split_lines`, `slice_lines`, `hash_text`);
   - ids, slugs, element kinds: `xpl-core/src/ids.rs`, `constants.rs`;
   - anchors and file text: `xpl-core/src/anchors.rs` (`TextCache`, `resolve_anchor`, `make_anchor`);
   - globs: `xpl-core/src/glob.rs`; index lookups: `xpl-core/src/index_model.rs` (`IndexModel`);
   - graph derivation, stubs, levels, focus: `xpl-core/src/graph.rs`, `stubs.rs`, `levels.rs`, `focus.rs`
     (and the same names in `packages/core/src` for the viewer);
   - CLI arguments, errors, output, git: `xpl-cli/src/args.rs`, `errors.rs`, `format.rs`, `git.rs`, `fsutil.rs`;
   - tree-sitter helpers: `xpl-indexer/src/ast.rs`, `parse.rs` (`ParserPool`, `parse_file`), `syntax.rs`,
     `wasm.rs` (`load_language`, `create_parser`).
     The crates are under `rust/crates/`. `xpl search <name> --code` and `xpl outline --under <dir>` on this
     repo find them fast.
3. **Does the platform do it?** In Rust, the standard library (`std::fs`, `std::process`, iterators). In the
   viewer, the browser: `structuredClone`, `Intl`, CSS over JS.
4. **Does an installed dependency do it?** Never add a dependency for what a few lines do. Every new one
   needs a reason in the PR: the single-file viewer and the binary carry its weight, install scripts are
   disabled repo-wide (`.npmrc`), and crate versions are pinned in `rust/Cargo.toml`.
5. **Can it be one line?** One line.
6. **Only then** the minimum code that works.

**A bug fix is a root-cause fix.** Before editing, find every caller of the function (`xpl refs <id> --in`
for TypeScript, `xpl search <name> --code` for Rust).
One guard in the shared function is a smaller diff than one per caller, and fixes the siblings too.

## Rules

- No unrequested abstraction: no interface with one implementation, no option nobody sets, no layer with one
  caller. The seams xpl has (`LanguagePack`, `PreciseResolver`, `GetText`) earned theirs with several
  implementations.
- No scaffolding "for later". Deletion over addition. Boring over clever.
- Fewest files. The shortest diff wins, once you know it is in the right place.
- A deliberate shortcut with a known ceiling gets a comment naming it and the upgrade path:
  `// Linear scan: fine below ~10k symbols; index by name if outlines get slow.`

## Never lazy about

Validation at trust boundaries (patches from an LLM, files from disk, bundle JSON, HTTP input to `xpl view`),
anything that could make an anchor point at the wrong code, provenance protection, accessibility in the
viewer, and the one runnable check that proves non-trivial logic works.

## Output

Code first. Then at most three short lines: what you skipped and when to add it.

Adapted from ponytail (MIT, © 2026 DietrichGebert); see `../THIRD_PARTY.md`.
