---
name: tdd
description: Test-first development in xpl - red, then green, one vertical slice at a time, at the right seam (core world, indexer source snippet, CLI in-process, viewer e2e driving the binary). Use when building a feature or fixing a bug test-first, or when asked for "red-green" or regression tests.
---

# Test-driven development

Red, then green, one slice at a time. Tests assert behaviour through a public seam, against literal expected
values, so they survive refactoring.

## Pick the seam

Each behaviour has one owning seam. Test it there, once. Before writing a test, name the seam in one line
(and, for a feature with several, list them and confirm with the user).

| Behaviour                                             | Seam                                                                  | Helpers                                                                                                                                                                             |
| ----------------------------------------------------- | --------------------------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Anchors, graph derivation, validation, patches, focus | `xpl-core` functions over a small world                               | `rust/crates/xpl-core/tests/common/mod.rs`: `make_world`, `jobrunner()`, `anchor`, `group`, `edge`, `graph_view`, `llm()`/`user()` provenance                                       |
| The same rules as the viewer runs them                | `@xpl/core` functions over a small world                              | `packages/core/test/helpers.ts`: `makeWorld`, `jobrunner()`, `anchor`, `group`, `edge`, `graphView`                                                                                 |
| Symbols, sites, references of a language              | `build_index` / `extract` on inline source                            | `rust/crates/xpl-indexer/tests/common/mod.rs`: `make_dir`, `make_repo`, `extract`, `symbols_of`, `symbol_lines`, `ref_triples`                                                      |
| A command's output, exit code, files written          | the CLI in-process (`invoke` runs `cli::run`, the code of the binary) | `rust/crates/xpl-cli/tests/common/mod.rs`: `copy_fixture`, `indexed_fixture`, `xpl`, `xpl_json`, `edit_file`, `git`                                                                 |
| What a reader sees and clicks                         | Playwright on a fixture bundle the binary built                       | `packages/viewer/e2e/helpers.ts`: `openBundle`, `byId`, `selectionOf`, `focusOf`, `watchProblems`; `window.__xpl` (`src/testHooks.ts`); `e2e/cli.ts`: `xpl`, `serve` run the binary |
| Precise references                                    | real SCIP tools, by hand                                              | `xpl index --precise require` on a fixture copy (needs the network); `XPL_TEST_SCIP_PYTHON=<scip-python> cargo test -p xpl-indexer --test snapshot`                                 |

Prefer the lowest seam that shows the behaviour. A rule in `applyPatch` is a core test, not a CLI test; the CLI
test only owns what the CLI adds (messages, exit codes, files). A rule both cores implement (§4 of
`docs/ARCHITECTURE.md`) gets a test on each side, or an e2e test that renders what the CLI wrote.

## The loop

1. **Red.** Write one test for the next small behaviour. Run it alone and watch it fail for the reason you
   expect: `(cd rust && cargo test -p xpl-core --test apply an_llm_patch_cannot_remove_user_elements)`, or
   `npx vitest run packages/core/test/graph.test.ts -t "name"` for the viewer's core. A test that never failed
   proves nothing. For a bug, the test reproduces the user's symptom on the unfixed code.
2. **Green.** The least code that passes. No speculative options.
3. **Next slice.** Let what the last cycle taught you pick the next test. Do not write all tests up front.
4. Refactor after green, with the tests as the net, as a separate step.

## Rules

- Expected values are literals or worked examples, never recomputed the way the code does it.
- No mocks of our own modules. Fakes are allowed at real seams: an injected `PreciseResolver`, a
  `GetText`, a stub viewer page (`write_viewer_stub`), an `sh` stand-in for `claude` or `gh`.
- A golden (`rust/crates/*/tests/golden/`) is a recorded answer. Change one by hand only when the behaviour
  is meant to change, and only after you read why the test failed (`rust/PORTING.md`, Tests, says how).
- Fixture repos (`fixtures/*-jobrunner`) have load-bearing line numbers: anchors and acceptance tests point
  into them. Add a new file or a new fixture rather than shifting lines; if you must edit one, regenerate its
  committed explainer (see `packages/viewer/e2e/global-setup.ts`) and fix the acceptance tests in the same change.
- A test that drives the CLI copies the fixture to a temp dir (`copy_fixture`); never write into `fixtures/`.
- Every new test passes the `test-audit` authoring gate.

## Finish

Run `test-audit` on the tests you wrote (strongly recommended before calling it done), then the checks of
`AGENTS.md` ("Done means"): `cargo test` and the other cargo checks in `rust/` for the CLI,
`npm run typecheck && npm test` for core and the viewer, plus `npm run test:e2e` when the viewer or what the
CLI writes changed. Report the red run you saw, the green run after, and what the audit changed.

Adapted from Matt Pocock's `tdd` (MIT, © 2026 Matt Pocock); see `../THIRD_PARTY.md`.
