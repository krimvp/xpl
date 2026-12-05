# Contributing

Thanks for helping improve xpl. Before opening a pull request, read the relevant section of
[docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) and follow the repository guidance in [AGENTS.md](AGENTS.md).

## Set up

Use Node 22.12 or newer and Rust 1.85 or newer. Install dependencies with `npm install`. The repository sets
`ignore-scripts=true` so package install hooks do not run. `npm run build` builds the viewer page, then the
CLI, which embeds the page: `rust/target/release/xpl`.

Run these checks before pushing:

```sh
npm run typecheck
npm test
npm run format:check
(cd rust && cargo fmt --all --check && cargo clippy --all-targets -- -D warnings && cargo test)
```

Run `npm run test:e2e` for viewer changes and for changes to what the CLI writes or serves. CI runs only
when a maintainer starts it, so these local checks are the gate for pull requests.

## Keep in mind

- Fixture line numbers are used by tests and by the committed guides. Do not reformat files in `fixtures/`.
- Files in `docs/` are hand-formatted; keep their existing style.
- Do not hand-edit `*.explainer.json`. Use `xpl apply` or `xpl change`.
- A change to code that xpl's own guide (`.explainer/xpl.explainer.json`) links to may need new code links.
  `cargo test -p xpl-cli --test self_explainer` names the links that went stale.
- Tree-sitter grammar crates are pinned to exact versions in `rust/crates/xpl-indexer/Cargo.toml`. Move a
  pin only with a reason: the index names the versions, and a new one can parse differently.
- Playwright is pinned to 1.56.1. Use the browsers of that version. In a sandbox that already has them, do not
  run `playwright install`.

## Pull requests

Use [the pull request template](.github/pull_request_template.md). Explain what changes for a user, then list
the checks you ran. Add before-and-after screenshots for viewer changes and changes that affect what a map
shows at system, service or code level. `scripts/needs-screenshots.sh` says whether a change needs them.

Use a conventional commit subject scoped to the package, such as `fix(indexer): keep heuristic references
labelled`. Open a branch from `main`, and follow the required checks and reviews shown by GitHub. Release tags
use the `v*` format and are created by maintainers as part of a release.

For a pull request from a fork, a maintainer must approve the workflow run before CI uses the self-hosted
runner. Maintainers review workflow changes before approving it.

## More detail

- [AGENTS.md](AGENTS.md) has the full commands, invariants and review process.
- [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) describes the package boundaries and system design.
- [rust/PORTING.md](rust/PORTING.md) holds the rules the Rust code follows to keep the files and output of
  earlier versions.
- [SECURITY.md](SECURITY.md) explains how to report a vulnerability.
