# AGENTS.md

Guidance for coding agents (Claude Code, Codex, Cursor and others) working on this repository. Humans start
with [README.md](README.md).

## What this is

xpl is a **code explainer**. It produces an interactive page where diagrams (a box-and-arrow map, a process
flow, a sequence diagram) are linked both ways to code. Click a box, an arrow or a step and the editor
highlights the exact code. Put the cursor in code and the diagram elements that cover it light up. An LLM
(Claude, through the skill in `skill/code-explainer`) writes the explanation as data. The CLI checks every
claim against a static index of the repository, so **an explainer cannot point at code that is not there**.
That promise is what the whole design protects.

```
source ── xpl index ──→ .explainer/index-<commit>.json ──┐   static analysis; generated, git-ignored
                                                         ├──→ xpl view | xpl bundle ──→ viewer
Claude ── patch.json ── xpl apply ──→ <name>.explainer.json ┘   what Claude and the user add; committed
git ───── xpl change ───────────────↗                          a change (PR): base, head, changed files, hunks
```

Three scopes: a question about part of a project, a whole repository (C4-style levels: system, inside a
service, code), or a change between two commits (with a diff and "before" claims checked against the base).

## Repository map

| Path                            | What                                                                                                                                                                                                                                        | Read before changing it                                  |
| ------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | -------------------------------------------------------- |
| `rust/crates/xpl-core`          | `xpl-core`: the schema, anchors, graph derivation, stubs, levels, focus, validation, lint, `applyPatch`, the bundle format. No filesystem, process, clock or network access.                                                                | ARCHITECTURE §2, §4, `rust/PORTING.md`                   |
| `rust/crates/xpl-indexer`       | `xpl-indexer`: file discovery, tree-sitter language packs for TS/JS, Python, Go, Java, YAML, JSON, TOML (each grammar a crate linked in); declaration tags for Rust, Ruby, PHP; the heuristic resolver; SCIP import for precise references. | ARCHITECTURE §3, `rust/PORTING.md`                       |
| `rust/crates/xpl-cli`           | `xpl-cli`: the `xpl` binary (30 subcommands, one file each in `src/commands/`), git access, drafts, the local server, bundling. The binary embeds the viewer page and the product skill.                                                    | ARCHITECTURE §5, `skill/code-explainer/reference/cli.md` |
| `packages/core`                 | `@xpl/core`: the TypeScript library the viewer imports: schema types, graph derivation, levels, focus, model. Implements the same rules as `xpl-core`. Pure and browser-safe: **no `node:*` imports**.                                      | ARCHITECTURE §2, §4                                      |
| `packages/viewer`               | `@xpl/viewer`: React 19 + CodeMirror 6 + dagre, built by Vite to one self-contained `dist/index.html`. Read, Explore, Present and Live (`xpl live`) modes.                                                                                  | ARCHITECTURE §6                                          |
| `npm/`                          | The npm packages: `@krimvp/xpl` (a Node launcher, `npm/xpl/bin/xpl.js`) and one `@krimvp/xpl-<os>-<cpu>` per platform that holds the binary. `npm/pack.mjs` writes them.                                                                    | ARCHITECTURE §5                                          |
| `skill/code-explainer`          | **The product skill** that end users install: how Claude makes an explainer. Not instructions for working on this repo.                                                                                                                     | ARCHITECTURE §7                                          |
| `fixtures/*-jobrunner`          | Tiny real repos, one per language; ts, py and go hold committed explainers. Acceptance tests point into them by line.                                                                                                                       | ARCHITECTURE §8                                          |
| `.explainer/xpl.explainer.json` | xpl's own explainer of itself. Checked against the code by a test.                                                                                                                                                                          | `docs-sync` skill                                        |
| `docs/`                         | `ARCHITECTURE.md` (the contracts), `handoff.md` (the original brief), dated reviews (historical records).                                                                                                                                   |                                                          |
| `.claude/skills/`               | Skills for working on this repo (see below).                                                                                                                                                                                                |                                                          |

Deeper reading, in this order: [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) §0 (the decisions and why) and
§1 (layout and conventions), then the section of the package you touch. `docs/ARCHITECTURE.md` is long:
`grep -n '^##' docs/ARCHITECTURE.md` and read the section you need. The dated reviews in `docs/review-*.md`
hold the history behind many shapes (what was tried, what failed, measured accuracy and speed).

## Commands

Node 22.12 or newer and Rust 1.85 or newer. From the repo root:

```sh
npm install                    # dependency install scripts are disabled on purpose (.npmrc)
npm run build                  # the viewer page, then cargo build --release: rust/target/release/xpl
npm run typecheck              # tsc --noEmit, root, core and viewer
npm test                       # vitest: unit tests of core and the viewer (packages/*/test)
npx vitest run packages/core/test/graph.test.ts -t "name"     # one file or one test
(cd rust && cargo fmt --all --check && cargo clippy --all-targets -- -D warnings && cargo test)  # the CLI
(cd rust && cargo test -p xpl-cli --test apply_passes -- name)  # one test file of a crate, one test
npm run test:e2e               # builds the viewer, makes fixture bundles with the CLI, runs Playwright
npm run format:check           # prettier; `npm run format` to fix
npm run site                   # landing page (site/) and user docs (docs-site/) into _site/; needs uv
node rust/parity/parity.mjs --a <base xpl> --b <head xpl>   # two builds on the same commands; what differs
```

The CLI is `rust/target/release/xpl` (`alias xpl=$PWD/rust/target/release/xpl`). The viewer's e2e specs, the
screenshot scripts and `npm run site` run it too; `XPL_BIN=<binary>` names another build. Try it on a copy of
a fixture, never in `fixtures/` itself: `cp -r fixtures/ts-jobrunner /tmp/j && cd /tmp/j && xpl index && xpl
validate jobrunner`. You can also run xpl on this repository (`xpl index --precise off && xpl outline`).
`xpl index --precise require` on a fixture copy runs the real SCIP tools (needs the network).

CI (`.github/workflows/ci.yml`) runs the same checks only when started by hand from the Actions tab, so these
local checks are the gate: run them before every push.

## Invariants and gotchas

- **Package boundaries.** Logic goes in the lowest crate or package that can own it. `xpl-core` and
  `@xpl/core` stay pure: no filesystem, process, clock or network, and `@xpl/core` has no `node:*` imports
  (the viewer runs it in the browser). The viewer renders a `ViewerBundle` and nothing else.
- **Two cores, one set of rules.** The viewer's `@xpl/core` and the Rust `xpl-core` both implement the
  schema, graph derivation, levels, stubs and focus. The viewer draws what the CLI wrote, so the two must
  agree: a change to one of these rules changes both in the same commit. The e2e specs render bundles the
  CLI wrote, so they catch some disagreements; the unit tests of each side do not.
- **No build step between core and the viewer in development.** `@xpl/core` exports its TypeScript sources
  (`"exports": "./src/index.ts"`); vitest, tsx and vite read them directly. Relative imports use `.js`
  suffixes (NodeNext).
- **JavaScript semantics in Rust.** Columns count UTF-16 code units, lists keep JavaScript's sort and
  insertion order, and output matches what older versions wrote, because committed guides, indexes and the
  viewer depend on it. `rust/PORTING.md` holds the rules and the helpers (`xpl_core::util`).
- **Trust labels.** Every reference is `precise` (SCIP) or `heuristic`. Never blur the two.
- **User edits win.** Explainer elements carry provenance; an `llm` patch never overwrites `origin: "user"`
  elements or `userFields`. Changes to `applyPatch` keep this and test it.
- **Agents change the explainer file (`*.explainer.json`) only through `xpl apply` and `xpl change`; never
  hand-edit it.** Write a patch.
- **Fixture line numbers are load-bearing.** Prettier ignores `fixtures/`. Do not reformat or shift lines
  there; see the `tdd` skill if a fixture must change.
- **`docs/` is hand-formatted.** Prettier ignores it; keep lines near 110 columns.
- **Tree-sitter grammars** are crates linked into the binary, each pinned to an exact version in
  `rust/crates/xpl-indexer/Cargo.toml`, with the `tree-sitter` runtime. The index names those versions, and
  a new one can parse differently: move a pin only with a reason, and expect the syntax goldens to change.
  Packs parse through `ParserPool` and `xpl_indexer::syntax`, which give UTF-16 positions; never hand a
  pack a `tree_sitter::Tree` of your own.
- **Goldens are recorded expectations.** `rust/crates/*/tests/golden/` holds answers the tests compare
  against. Update one by hand when a change of behaviour is meant, and only after you read why the test
  failed (`rust/PORTING.md`, Tests).
- **`.npmrc` sets `ignore-scripts=true`**, so npm also skips `pre*`/`post*` scripts of our own packages. Do
  not add any.
- **Playwright is pinned to 1.56.1** to match the preinstalled browsers (`PLAYWRIGHT_BROWSERS_PATH`). Never
  run `playwright install` in a sandbox that has them; only CI installs its own. When the preinstalled browser
  is another build than 1.56.1 expects ("Executable doesn't exist"), point at it instead:
  `XPL_CHROMIUM_PATH=/opt/pw-browsers/chromium npm run test:e2e` (the screenshot scripts read it too).
- **Keep patch files and scratch output outside the repo.** A new file in the repo changes the index commit id.
- **Docs are part of the change.** Where code and `docs/ARCHITECTURE.md` disagree, fix one of them in the
  same commit. That includes `--help` text, the product skill references, and the self-explainer:
  `cargo test -p xpl-cli --test self_explainer` fails when code under one of its anchors changes (docs and
  the skill included). Re-anchor it in the same change (`docs-sync` skill).
- **The user docs include README sections.** `docs-site/pages` pulls sections of `README.md` by heading and
  whole files of `skill/code-explainer`; renaming such a heading or a new `xpl` command without a `cli.md`
  section fails `npm run site`. The Pages workflow runs it only on release tags, so run it locally.
- **The binary embeds the viewer page and the product skill.** A release build fails without
  `packages/viewer/dist/index.html`: `npm run build` builds it first. A change to the viewer or to
  `skill/code-explainer` reaches users only through a new build of the CLI.
- **Dated records are history.** Do not edit `docs/review-*.md`, `docs/handoff.md` or `docs/analysis-*.txt`.

## Design principles

The ones this codebase is built on (ARCHITECTURE §0 has the full reasoning):

1. **Claims are checked, not trusted.** Every anchor resolves against the index and carries a hash; drift is
   detected and reported, never silently patched over.
2. **Hybrid analysis.** tree-sitter gives one symbol model for every language; SCIP upgrades references where
   its tool can run; the heuristic fills in and says so.
3. **Drafts without an LLM.** Structure (boxes, steps, anchors, tour order) comes from the index; the LLM
   writes only text, and `xpl lint` checks that text mechanically.
4. **One index, at the head.** A change explainer reads its base from git, never indexes it.
5. **Few, deep seams.** `LanguagePack`, `PreciseResolver`, `GetText`/`TextCache`, the patch format,
   `ViewerBundle`. Extend through them before adding new ones.
6. **Readers first.** Explainers go top-down (system, then a service, then code) in plain words; the viewer
   is judged by what a reader sees.

## Done means

An agent does not call work finished until each item is done or the reply says why it does not apply:

1. **Run the `test-audit` skill. This is a strong recommendation, not a formality.** Put every test the
   change adds or touches through its authoring gate, and check the tests that own the changed code: does
   each one protect behavior at its owning seam, and would it fail on the regression it claims to catch? A
   regression test must have failed before the fix. Report what the audit found, even "nothing to change".
2. `npm run typecheck`, `npm test`, `npm run format:check` pass. For changes under `rust/`,
   `cargo fmt --all --check`, `cargo clippy --all-targets -- -D warnings` and `cargo test` pass in `rust/`.
   `npm run test:e2e` passes for viewer changes and for a change to what the CLI writes or serves (an index,
   an explainer, a bundle, the server's API). For a change to what a command prints or writes, compare the
   builds before and after it with `rust/parity/` (its README).
3. Docs, `--help` text, the product skill and `.explainer/xpl.explainer.json` match the code (`docs-sync`).
4. Screenshots are published and in the PR description when `scripts/needs-screenshots.sh` says so.
5. The reply says what changed for a user of xpl, what you ran to prove it, and what you did not check.

## Automation

Do yourself everything a tool can do; ask the user only for decisions, never to run a step.

- **CI** (`.github/workflows/ci.yml`): typecheck, unit tests, format, e2e and the Rust checks, only when
  started by hand from the Actions tab, to save cost. Its PR screenshot job no longer runs; take screenshots
  with the scripts below.
- **Scripts**: `scripts/needs-screenshots.sh` (are screenshots required?), `scripts/pr-screenshots.sh`
  (take them; `--publish` also pushes them and prints the PR section), `scripts/publish-pr-shots.sh` (push a
  compare directory to `pr-assets`). The `pr-assets` branch only holds screenshots; push to it freely.
- **Claude Code hooks** (`.claude/hooks/`, registered in `.claude/settings.json`): `session-start.sh`
  installs dependencies, builds the viewer and the CLI (`rust/target/release/xpl`) and fetches `origin/main`
  in cloud sessions;
  `format-on-edit.sh` runs prettier on every file an agent edits; `stop-check.sh` stops an agent once per
  state of the change, before it finishes, with the "Done means" list above filled in for its diff (which
  tests changed, whether screenshots are required). Agents without these hooks run the same steps by hand.

## Pull requests

- Use `.github/pull_request_template.md`. Lead with what changes for a user of xpl, then the proof you ran.
- **Screenshots are required** in the PR description, Before and After, when a change touches the viewer's
  UI or UX, **or can affect abstraction levels**: what a map shows at the system, service or code level,
  grouping and zoom (`opens`, trails), stubs, lifted or derived edges, `xpl draft repo` levels, or which
  package owns what. `scripts/needs-screenshots.sh` says whether a change needs them.
  `scripts/pr-screenshots.sh origin/main --publish` (the `pr-screenshots` skill) photographs base and head
  the same way, publishes the changed shots side by side and prints the Screenshots section to paste. Do it
  without asking.
  Above each Before/After image, add one or two sentences explaining what changed and what the reviewer
  should look for. Describe the previous behavior and the expected behavior after the change, including
  where to look when the difference is subtle.
- Commits: conventional, scoped by package or crate (`fix(indexer):`, `feat(viewer):`, `docs(explainer):`),
  with the subject stating the new behavior in plain words (see recent `git log`).
- Never push to `main` directly, never force-push a shared branch, never skip or loosen a test to get green.

## Skills

Project skills live in `.claude/skills/` (`.agents/skills` links to the same place). Start with
`xpl-engineering`, which routes to the rest:

| Skill                         | Use for                                                                                |
| ----------------------------- | -------------------------------------------------------------------------------------- |
| `xpl-engineering`             | Principles and routing for any change here                                             |
| `how`                         | Explaining a subsystem from the code; grounding before a change                        |
| `architect`                   | Designing changes across packages, schema, patch format, CLI, map levels               |
| `tdd`                         | Test-first work at the right seam (core world, indexer snippet, CLI in-process, e2e)   |
| `diagnose`                    | Hard bugs, wrong references, flaky tests, slowness                                     |
| `test-audit`                  | The bar for adding, keeping or deleting tests                                          |
| `ponytail`, `ponytail-review` | The smallest solution; reviewing a diff for what to cut                                |
| `docs-sync`                   | Keeping ARCHITECTURE, README, help text, the product skill and the self-explainer true |
| `pr-screenshots`              | Before/after images for UI and abstraction-level changes                               |
| `open-pr`                     | The checklist before pushing and opening a PR                                          |
| `writing`                     | Docs, commits, PR bodies, comments                                                     |
| `code-explainer`              | The product skill itself (linked), to explain this repo or a PR of it with xpl         |
