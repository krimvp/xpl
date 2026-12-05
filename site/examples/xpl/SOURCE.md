# xpl example source

- Upstream: https://github.com/krimvp/xpl
- Commit: `d07a2587a440db6df3b813c87d9c8fb3acea7e06`
- License: MIT, copied in [LICENSE.txt](LICENSE.txt) and embedded in both HTML pages.
- Authoring: [`xpl-overview.patch.json`](xpl-overview.patch.json) and
  [`xpl-checked-edits.patch.json`](xpl-checked-edits.patch.json) are the replayable patches.
- Trust: the index was built with `--precise off`, so every relationship is heuristic. The Rust crates get their
  declarations from syntax tags and only calls and imports matched by name; 6 Rust files did not parse, so
  they have no calls. TypeScript and JavaScript relationships are matched by name too. Anchors and their
  freshness were checked against the pinned source. That does not establish that every sentence is true or
  that the guides cover every path.
- Pages: `xpl-overview.html` embeds 232 of 1078 indexed files;
  `xpl-checked-edits.html` embeds 4 of 1078. Both are offline HTML bundles.

## Rebuild

Build xpl with Node 22 or newer and Rust 1.85 or newer: `npm ci && npm run build` writes the CLI to
`rust/target/release/xpl`; put it on your `PATH` as `xpl`. Check out the pinned commit in a separate clean
directory. Set `SITE` to the absolute path of this repository's `site/examples` directory. From the pinned
xpl source checkout:

```sh
xpl index --precise off
xpl new xpl-overview --title "How xpl links guides to source" --repo xpl --url https://github.com/krimvp/xpl
xpl lint xpl-overview --patch "$SITE/xpl/xpl-overview.patch.json"
xpl apply xpl-overview "$SITE/xpl/xpl-overview.patch.json"
xpl new xpl-checked-edits --title "How xpl checks and applies guide edits" --repo xpl --url https://github.com/krimvp/xpl
xpl lint xpl-checked-edits --patch "$SITE/xpl/xpl-checked-edits.patch.json"
xpl apply xpl-checked-edits "$SITE/xpl/xpl-checked-edits.patch.json"
```

For each name, run `xpl validate NAME`, `xpl status NAME`, `xpl anchors NAME tour:overview` (or
`tour:apply-command`), `xpl lint NAME`, and `xpl ready NAME`. Validation is strict by default. Export each
with `xpl bundle NAME -o /tmp/NAME.html`. From the authoring checkout, publish it with:

```sh
python3 "$SITE/publish-xpl-cobra.py" /tmp/NAME.html "$SITE/xpl/NAME.html" d07a2587a440db6df3b813c87d9c8fb3acea7e06
```

Then run `npm run site`.

The overview has a five-box reader path and a separate map of five parts: the CLI, core and indexer crates,
the viewer, and the TypeScript rules the viewer runs. Its authored arrows show direct source-backed
relationships, apart from one arrow that says the two sets of rules must agree. The checked-edits page
focuses on `xpl apply` from patch read to conditional save; export readiness, feedback, and review policies
are outside that flow.
