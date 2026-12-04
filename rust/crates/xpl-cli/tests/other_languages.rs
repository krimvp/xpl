//! Port of `packages/cli/test/other-languages.test.ts`.
//!
//! These source-selection examples omit story text; HTML uses explicit draft preview.
//! The commands are language-agnostic: the same workflow works on the Python and Go fixtures. Nothing
//! here asserts on their symbols (the language packs are the indexer's business), only that files,
//! config keys and file-level anchors flow through index, outline, show, search, apply, validate, bundle.
//!
//! `xpl index` runs in the TypeScript CLI until it is ported (`common::build_index`), so what a test says
//! about its output holds for the starting state only. Three TypeScript tests go on from the commands that
//! are ported (outline, show, search, refs) to `new`, `apply`, `validate`, `anchors` and `bundle`: each is
//! two tests here, the second one ignored until those commands exist. What a test reads out of the bundle
//! needs `parseBundle` of core as well, which is not ported: those lines are comments at the end of it.

mod common;

use common::{
    build_index, copy_fixture, invoke, is_match, lines, read_file, read_json, write_viewer_stub,
    xpl, xpl_json, Invocation, InvokeOptions,
};
use serde_json::{json, Value};

fn text(value: &Value) -> &str {
    value.as_str().expect("a string")
}

/// `xplJson(dir, "index", "--precise", "off")`.
fn index_json(dir: &str) -> (Invocation, Value) {
    let result = build_index(dir, &["--json"]);
    let json = serde_json::from_str(&result.out)
        .unwrap_or_else(|error| panic!("stdout is not JSON ({error}): {}", result.out));
    (result, json)
}

/// The file nodes of an outline tree, in order.
fn files(node: &Value) -> Vec<&Value> {
    let mut out = Vec::new();
    if node["type"] == "file" {
        out.push(node);
    }
    for child in node["children"].as_array().map_or(&[][..], Vec::as_slice) {
        out.extend(files(child));
    }
    out
}

/// `invoke(["apply", name, "-"], { cwd: dir, stdin: JSON.stringify(patch) })`.
fn apply(dir: &str, name: &str, patch: &Value) -> Invocation {
    invoke(
        &["apply", name, "-"],
        InvokeOptions {
            cwd: Some(dir.to_string()),
            stdin: Some(patch.to_string()),
            ..InvokeOptions::default()
        },
    )
}

/// `invoke(["bundle", ...argv], { cwd: dir, env: { XPL_VIEWER_HTML: writeViewerStub() } })`.
fn bundle(dir: &str, argv: &[&str]) -> Invocation {
    let mut all = vec!["bundle"];
    all.extend_from_slice(argv);
    invoke(
        &all,
        InvokeOptions {
            cwd: Some(dir.to_string()),
            env: vec![("XPL_VIEWER_HTML".to_string(), Some(write_viewer_stub()))],
            ..InvokeOptions::default()
        },
    )
}

// ─── describe.each: py-jobrunner, go-jobrunner, rs-jobrunner ────────────────────────────────────

fn index_outline_show_and_search_work(fixture: &str, language: &str) {
    let dir = copy_fixture(fixture);
    let (indexed, json) = index_json(&dir);
    assert_eq!(indexed.code, 0);
    assert!(
        json["languages"][language]["files"]
            .as_i64()
            .expect("a number")
            > 3
    );
    assert_eq!(json["languages"]["yaml"]["files"], 1);

    let outline = xpl_json(&dir, &["outline", "--depth", "4"]);
    assert_eq!(outline.code, 0);
    let sources: Vec<&Value> = files(&outline.json["tree"])
        .into_iter()
        .filter(|f| f["kind"] == language)
        .collect();
    assert!(sources.len() > 3);

    // show a source file: offsets are line - 1
    let source = text(&sources[0]["id"]);
    let shown = xpl(&dir, &["show", source]);
    assert_eq!(shown.code, 0);
    let shown_lines = lines(&shown.out);
    assert!(is_match(
        shown_lines[0],
        &format!("^{source} \\({language}\\) ")
    ));
    assert!(is_match(shown_lines[1], r"^ *1 +0│ "));
    assert!(shown_lines.len() > 5);

    // config keys are symbols in every fixture
    let search = xpl(&dir, &["search", "retry:"]);
    assert_eq!(search.code, 0);
    assert!(is_match(
        &search.out,
        r"(?m)^config/default\.yaml:\d+ {2}sym:config/default\.yaml#retry \+0 {2}retry:$"
    ));
    let keys = xpl(&dir, &["show", "config/default.yaml#retry"]);
    assert!(keys.out.contains("maxRetries"));
}

fn file_level_anchors_validate_bundle_embeds_every_file(fixture: &str, language: &str) {
    let dir = copy_fixture(fixture);
    build_index(&dir, &[]);
    let outline = xpl_json(&dir, &["outline", "--depth", "4"]);
    let tree = files(&outline.json["tree"]);
    let id = text(
        &tree
            .iter()
            .find(|f| f["kind"] == language)
            .expect("a source")["id"],
    );
    let source = id.strip_prefix("file:").unwrap_or(id);

    assert_eq!(xpl(&dir, &["new", "demo"]).code, 0);
    let patch = json!({
        "concepts": [
            {
                "id": "concept:retry",
                "label": "Retries",
                "summary": "Where the retry policy is configured and implemented.",
                "anchors": [
                    { "file": "config/default.yaml", "symbol": "retry", "role": "config" },
                    { "file": source, "role": "definition" },
                ],
            },
        ],
        "views": [
            {
                "id": "view:overview",
                "type": "graph",
                "title": "Overview",
                "include": [format!("file:{source}"), "file:config/default.yaml"],
            },
        ],
    });
    let applied = apply(&dir, "demo", &patch);
    assert_eq!(applied.code, 0, "{}{}", applied.out, applied.err);
    let validated = xpl(&dir, &["validate", "demo"]);
    assert_eq!(validated.code, 0);
    assert!(validated.out.starts_with("ok:"));
    assert_eq!(
        xpl_json(&dir, &["status", "demo"]).json["views"][0]["id"],
        "view:overview"
    );

    let bundled = bundle(&dir, &["--draft", "demo", "-o", "out.html", "--root", &dir]);
    assert_eq!(bundled.code, 0);
    assert!(
        read_file(&dir, "out.html").contains("<script id=\"xpl-data\" type=\"application/json\">")
    );
    // With `parseBundle` of core (`data` is what it reads out of that script):
    //   expect(Object.keys(data.files)).toContain(source);
    //   expect(data.files["config/default.yaml"]).toBe(readFile(dir, "config/default.yaml"));
    assert_eq!(
        read_json(&dir, ".explainer/demo.explainer.json")["concepts"]
            .as_array()
            .map(Vec::len),
        Some(1)
    );
}

#[test]
fn py_jobrunner_index_outline_show_and_search_work() {
    index_outline_show_and_search_work("py-jobrunner", "python");
}

#[test]
#[ignore = "needs xpl new, apply, validate, status, bundle"]
fn py_jobrunner_file_level_anchors_validate_bundle_embeds_every_file() {
    file_level_anchors_validate_bundle_embeds_every_file("py-jobrunner", "python");
}

#[test]
fn go_jobrunner_index_outline_show_and_search_work() {
    index_outline_show_and_search_work("go-jobrunner", "go");
}

#[test]
#[ignore = "needs xpl new, apply, validate, status, bundle"]
fn go_jobrunner_file_level_anchors_validate_bundle_embeds_every_file() {
    file_level_anchors_validate_bundle_embeds_every_file("go-jobrunner", "go");
}

#[test]
fn rs_jobrunner_index_outline_show_and_search_work() {
    index_outline_show_and_search_work("rs-jobrunner", "rust");
}

#[test]
#[ignore = "needs xpl new, apply, validate, status, bundle"]
fn rs_jobrunner_file_level_anchors_validate_bundle_embeds_every_file() {
    file_level_anchors_validate_bundle_embeds_every_file("rs-jobrunner", "rust");
}

// ─── Ruby ───────────────────────────────────────────────────────────────────────────────────────

/// The statuses of the results of one provider in `index --json`.
fn statuses(indexed: &Value, provider: &str) -> Vec<String> {
    let report = indexed["analysis"]
        .as_array()
        .expect("the analysis")
        .iter()
        .find(|report| report["provider"] == provider)
        .expect("the provider");
    report["results"]
        .as_array()
        .expect("the results")
        .iter()
        .map(|result| text(&result["status"]).to_string())
        .collect()
}

#[test]
fn ruby_declarations_can_be_outlined_anchored_and_bundled_with_their_support_limits() {
    let dir = copy_fixture("rb-jobrunner");
    let (indexed, json) = index_json(&dir);
    assert_eq!(indexed.code, 0);
    assert_eq!(
        json["languages"]["ruby"],
        json!({ "files": 4, "symbols": 16, "refs": "none" })
    );
    assert_eq!(statuses(&json, "ruby-tags"), ["partial", "unsupported"]);

    let outlined = xpl(
        &dir,
        &[
            "outline",
            "--under",
            "lib/jobrunner/runner.rb",
            "--depth",
            "4",
        ],
    );
    assert!(outlined
        .out
        .contains("sym:lib/jobrunner/runner.rb#Jobrunner.Runner.drain"));
    let shown = xpl(
        &dir,
        &["show", "lib/jobrunner/runner.rb#Jobrunner.Runner.drain"],
    );
    assert!(lines(&shown.out)[0].contains("(method) lib/jobrunner/runner.rb:7-11"));
    let searched = xpl(&dir, &["search", "results <<", "--code"]);
    assert!(searched
        .out
        .contains("sym:lib/jobrunner/runner.rb#Jobrunner.Runner.drain"));
}

/// The second half of the Ruby test: from `xpl new` on.
#[test]
#[ignore = "needs xpl new, apply, validate, bundle"]
fn ruby_declarations_can_be_outlined_anchored_and_bundled_with_their_support_limits_from_new_on() {
    let dir = copy_fixture("rb-jobrunner");
    build_index(&dir, &[]);
    assert_eq!(xpl(&dir, &["new", "ruby-demo"]).code, 0);
    let patch = json!({
        "concepts": [
            {
                "id": "concept:drain",
                "label": "Queue draining",
                "summary": "The runner calls each queued job and collects its result.",
                "anchors": [
                    {
                        "file": "lib/jobrunner/runner.rb",
                        "symbol": "Jobrunner.Runner.drain",
                        "role": "definition",
                    },
                ],
            },
        ],
        "views": [
            {
                "id": "view:overview",
                "type": "graph",
                "title": "Queue",
                "include": ["sym:lib/jobrunner/runner.rb#Jobrunner.Runner.drain"],
            },
        ],
    });
    let applied = apply(&dir, "ruby-demo", &patch);
    assert_eq!(applied.code, 0, "{}{}", applied.out, applied.err);
    assert_eq!(xpl(&dir, &["validate", "ruby-demo"]).code, 0);
    let bundled = bundle(
        &dir,
        &["--draft", "ruby-demo", "-o", "out.html", "--root", &dir],
    );
    assert_eq!(bundled.code, 0);
    // With `parseBundle` of core:
    //   expect(data.files["lib/jobrunner/runner.rb"]).toBe(readFile(dir, "lib/jobrunner/runner.rb"));
}

// ─── PHP ────────────────────────────────────────────────────────────────────────────────────────

#[test]
fn php_declarations_can_be_outlined_anchored_and_bundled_with_their_support_limits() {
    let dir = copy_fixture("php-jobrunner");
    let (indexed, json) = index_json(&dir);
    assert_eq!(indexed.code, 0);
    assert_eq!(
        json["languages"]["php"],
        json!({ "files": 4, "symbols": 13, "refs": "none" })
    );
    assert_eq!(statuses(&json, "php-tags"), ["partial", "unsupported"]);

    let outlined = xpl(
        &dir,
        &[
            "outline",
            "--under",
            "src/Jobrunner/Runner.php",
            "--depth",
            "4",
        ],
    );
    assert!(outlined
        .out
        .contains("sym:src/Jobrunner/Runner.php#Jobrunner.Runner.drain"));
    let shown = xpl(
        &dir,
        &["show", "src/Jobrunner/Runner.php#Jobrunner.Runner.drain"],
    );
    assert!(lines(&shown.out)[0].contains("(method) src/Jobrunner/Runner.php:8-15"));
    let searched = xpl(&dir, &["search", "results[]", "--code"]);
    assert!(searched
        .out
        .contains("sym:src/Jobrunner/Runner.php#Jobrunner.Runner.drain"));
}

/// The second half of the PHP test: from `xpl new` on.
#[test]
#[ignore = "needs xpl new, apply, validate, bundle"]
fn php_declarations_can_be_outlined_anchored_and_bundled_with_their_support_limits_from_new_on() {
    let dir = copy_fixture("php-jobrunner");
    build_index(&dir, &[]);
    assert_eq!(xpl(&dir, &["new", "php-demo"]).code, 0);
    let patch = json!({
        "concepts": [
            {
                "id": "concept:drain",
                "label": "Queue draining",
                "summary": "The runner collects each queued job's result.",
                "anchors": [
                    {
                        "file": "src/Jobrunner/Runner.php",
                        "symbol": "Jobrunner.Runner.drain",
                        "role": "definition",
                    },
                ],
            },
        ],
        "views": [
            {
                "id": "view:overview",
                "type": "graph",
                "title": "Queue",
                "include": ["sym:src/Jobrunner/Runner.php#Jobrunner.Runner.drain"],
            },
        ],
    });
    let applied = apply(&dir, "php-demo", &patch);
    assert_eq!(applied.code, 0, "{}{}", applied.out, applied.err);
    assert_eq!(xpl(&dir, &["validate", "php-demo"]).code, 0);
    let bundled = bundle(
        &dir,
        &["--draft", "php-demo", "-o", "out.html", "--root", &dir],
    );
    assert_eq!(bundled.code, 0);
    // With `parseBundle` of core:
    //   expect(data.files["src/Jobrunner/Runner.php"]).toBe(readFile(dir, "src/Jobrunner/Runner.php"));
}

// ─── Rust ───────────────────────────────────────────────────────────────────────────────────────

#[test]
fn rust_symbols_and_heuristic_calls_can_be_shown_followed_and_exported() {
    let dir = copy_fixture("rs-jobrunner");
    let indexed = build_index(&dir, &["--verbose"]);
    assert_eq!(indexed.code, 0);
    assert!(indexed.out.contains(
        "rust (rust-tags): named symbols, full declaration ranges, nesting partial (9/9 files analyzed)"
    ));
    // without --verbose, one plain line says the same
    assert!(build_index(&dir, &[])
        .out
        .contains("\nrust: some symbols can be missing (partial extraction).\n"));
    let outlined = xpl(
        &dir,
        &["outline", "--under", "src/runner.rs", "--depth", "4"],
    );
    assert_eq!(outlined.code, 0);
    assert!(outlined.out.contains("impl Runner<Q>.dispatch"));
    let shown = xpl(&dir, &["show", "sym:src/runner.rs#impl Runner<Q>.dispatch"]);
    assert_eq!(shown.code, 0);
    assert!(lines(&shown.out)[0].contains("(method) src/runner.rs:65-101"));
    assert!(is_match(
        &shown.out,
        r"(?m)^ *65 +0│ +pub fn dispatch\(&mut self\) \{$"
    ));
    let refs = xpl(
        &dir,
        &["refs", "sym:src/runner.rs#impl Runner<Q>.dispatch", "--out"],
    );
    assert_eq!(refs.code, 0);
    assert!(refs.out.contains("out (10):"));
    assert!(refs
        .out
        .contains("JobQueue.pop  (src/runner.rs:67, heuristic)"));
    assert!(refs
        .out
        .contains("impl Worker.run  (src/runner.rs:78, heuristic)"));
    assert!(refs
        .out
        .contains("JobQueue.requeue  (src/runner.rs:87, heuristic)"));
}

/// The second half of the Rust test: from `xpl new` on.
#[test]
#[ignore = "needs xpl new, apply, validate, anchors, bundle"]
fn rust_symbols_and_heuristic_calls_can_be_shown_followed_and_exported_from_new_on() {
    let dir = copy_fixture("rs-jobrunner");
    build_index(&dir, &[]);
    assert_eq!(xpl(&dir, &["new", "rust"]).code, 0);
    let applied = apply(
        &dir,
        "rust",
        &json!({
            "concepts": [
                {
                    "id": "concept:dispatch",
                    "label": "Dispatch",
                    "summary": "Runs queued jobs and retries failed attempts.",
                    "anchors": [
                        { "file": "src/runner.rs", "symbol": "impl Runner<Q>.dispatch", "role": "definition" },
                    ],
                },
            ],
            "views": [
                {
                    "id": "view:rust",
                    "type": "graph",
                    "title": "Dispatch",
                    "include": ["sym:src/runner.rs#impl Runner<Q>.dispatch"],
                },
            ],
        }),
    );
    assert_eq!(applied.code, 0, "{}{}", applied.out, applied.err);
    assert_eq!(xpl(&dir, &["validate", "rust"]).code, 0);
    let anchors = xpl(&dir, &["anchors", "rust", "concept:dispatch"]);
    assert_eq!(anchors.code, 0);
    assert!(anchors.out.contains("src/runner.rs"));
    let bundled = bundle(&dir, &["--draft", "rust", "-o", "rust.html"]);
    assert_eq!(bundled.code, 0, "{}{}", bundled.out, bundled.err);
    // With `parseBundle` of core:
    //   expect(data.files["src/runner.rs"]).toBe(readFile(dir, "src/runner.rs"));
    //   expect(
    //     data.index.symbols.find((s) => s.id === "src/runner.rs#impl Runner<Q>.dispatch"),
    //   ).toMatchObject({
    //     range: { startLine: 65, endLine: 101 },
    //     parent: "src/runner.rs#impl Runner<Q>",
    //   });
    //   expect(data.index.languages.rust).toEqual({
    //     files: 9,
    //     symbols: 140,
    //     refs: "heuristic",
    //     tool: "tree-sitter-rust@0.24.0/query-v6",
    //   });
    //   expect(data.index.refs.filter((ref) => ref.from.endsWith(".dispatch"))).toHaveLength(10);
    //   expect(
    //     data.index.analysis?.find(
    //       (r) => r.provider === "rust-tags" && r.files.includes("src/runner.rs"),
    //     )?.results,
    //   ).toMatchObject([
    //     { status: "partial", analyzedFiles: expect.arrayContaining(["src/runner.rs"]) },
    //     { status: "partial", analyzedFiles: expect.arrayContaining(["src/runner.rs"]) },
    //     { status: "unsupported", analyzedFiles: [] },
    //   ]);
}

#[test]
fn search_code_finds_rust_dispatch_hits_with_their_enclosing_symbols() {
    let dir = copy_fixture("rs-jobrunner");
    assert_eq!(build_index(&dir, &[]).code, 0);
    let result = xpl_json(&dir, &["search", "dispatch", "--code"]);
    assert_eq!(result.code, 0, "{}{}", result.out, result.err);
    assert_eq!(result.json["searched"], 9);
    assert_eq!(result.json["total"], 4);
    let hits: Vec<Value> = result.json["hits"]
        .as_array()
        .expect("the hits")
        .iter()
        .map(|hit| json!([hit["file"], hit["line"], hit["id"]]))
        .collect();
    assert_eq!(
        hits,
        [
            json!([
                "src/runner.rs",
                58,
                "sym:src/runner.rs#impl Runner<Q>.start"
            ]),
            json!([
                "src/runner.rs",
                65,
                "sym:src/runner.rs#impl Runner<Q>.dispatch"
            ]),
            json!([
                "src/runner.rs",
                74,
                "sym:src/runner.rs#impl Runner<Q>.dispatch"
            ]),
            json!([
                "src/runner.rs",
                100,
                "sym:src/runner.rs#impl Runner<Q>.dispatch"
            ]),
        ]
    );
}
