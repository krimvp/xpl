//! Port of `packages/cli/test/bundle-boundary.test.ts` and `bundle-prune.test.ts`: the files and the index a
//! bundle embeds (`bundle_data.rs`).
//!
//! The tests that check what the viewer derives from a pruned index (`expectSameViewer`) and the tests on a
//! synthetic repository carry the TypeScript test's name only and are ignored: the synthetic repository and
//! `expectSameViewer` are private helpers of `xpl-core/tests/prune.rs`, which this crate cannot reach. `differential_ready.rs` compares
//! what `bundle_data.rs` makes with what TypeScript's `xpl bundle` writes, for every committed explainer.

mod common;

use std::sync::LazyLock;

use common::{
    bundle_of, clone_dir, full_index, index_files, indexed_copy, invoke, make_temp_dir_named,
    patch_path, read_file, read_json, write_viewer_stub, xpl_ts, xpl_ts_with, Invocation,
    InvokeOptions,
};
use serde_json::{json, Value};
use xpl_cli::bundle_data::{boundary_files, default_index_choice, FilesChoice, IndexChoice};
use xpl_core::util::{json_stringify, JsonMap};
use xpl_core::{Explainer, IndexModel};

// ─── bundle-boundary.test.ts ────────────────────────────────────────────────────────────────────

static VIEWER: LazyLock<String> = LazyLock::new(write_viewer_stub);
/// Where the pages go: outside the repositories, so that they never count as a change of the working tree.
static OUT: LazyLock<String> = LazyLock::new(|| make_temp_dir_named("xpl-boundary-out-"));

/// `xpl bundle <name> -o <out> ... --root <dir>`, run in `OUT`.
fn bundle(dir: &str, name: &str, out: &str, argv: &[&str]) -> Invocation {
    let mut all = vec!["bundle", "--draft", name, "-o", out];
    all.extend_from_slice(argv);
    all.extend_from_slice(&["--root", dir]);
    invoke(
        &all,
        InvokeOptions {
            cwd: Some(OUT.clone()),
            env: vec![("XPL_VIEWER_HTML".to_string(), Some(VIEWER.clone()))],
            ..InvokeOptions::default()
        },
    )
}

/// A new explainer `name` in `dir` with one concept anchored at `anchors` (no views: only the anchors count).
fn anchored_at(dir: &str, name: &str, anchors: Value) {
    assert_eq!(xpl_ts(dir, &["new", name]).code, 0);
    let applied = xpl_ts_with(
        dir,
        &["apply", name, "-"],
        Some(
            &json!({
                "concepts": [{ "id": "concept:x", "label": "X", "summary": "What it does.", "anchors": anchors }],
            })
            .to_string(),
        ),
    );
    assert_eq!(applied.code, 0, "{}{}", applied.out, applied.err);
}

/// The fixture with the `metrics` explainer: registerMetrics (src/metrics.ts): main() calls it, it calls
/// EventBus.on (src/bus.ts), and the retry test imports and calls it.
static METRICS: LazyLock<String> = LazyLock::new(|| {
    let dir = clone_dir(&indexed_copy("ts-jobrunner"));
    anchored_at(
        &dir,
        "metrics",
        json!([{ "file": "src/metrics.ts", "symbol": "registerMetrics", "role": "definition" }]),
    );
    dir
});

fn file_names(bundle: &xpl_core::util::JsonMap) -> Vec<String> {
    let mut names: Vec<String> = bundle["files"]
        .as_object()
        .expect("files")
        .keys()
        .cloned()
        .collect();
    names.sort();
    names
}

#[test]
fn adds_the_files_of_direct_callers_callees_and_tests_and_says_so() {
    let dir = &*METRICS;
    let referenced = bundle(dir, "metrics", "ref.html", &[]);
    assert_eq!(referenced.code, 0, "{}", referenced.err);
    assert_eq!(
        file_names(&bundle_of(&read_file(&OUT, "ref.html"))),
        ["src/metrics.ts"]
    );

    let result = bundle(dir, "metrics", "b.html", &["--files", "boundary"]);
    assert!(result.err.contains("not ready"));
    assert_eq!(result.code, 0);
    assert!(common::is_match(
        &result.out,
        r"^wrote b\.html \([\d.]+ KB\): \.explainer/metrics\.explainer\.json, 4 of 12 files embedded \(referenced 1, boundary \+3: callers 1, callees 1, tests 1; [\d.]+ KB of source; --files all adds 8 files, [\d.]+ KB\), index [\d.]+ KB as JSON \([\d.]+ KB packed\), pruned from [\d.]+ KB, mode explore, draft preview$"
    ));
    let data = bundle_of(&read_file(&OUT, "b.html"));
    assert_eq!(
        file_names(&data),
        [
            "src/bus.ts",         // callee: EventBus.on
            "src/main.ts",        // caller: main()
            "src/metrics.ts",     // referenced
            "test/retry.test.ts", // test: runOne() calls it
        ]
    );
    assert_eq!(
        data["files"]["test/retry.test.ts"],
        json!(read_file(dir, "test/retry.test.ts"))
    );
}

#[test]
fn json_lists_what_was_added_and_why() {
    let result = bundle(
        &METRICS,
        "metrics",
        "j.html",
        &["--files", "boundary", "--json"],
    );
    assert_eq!(result.code, 0);
    let json: Value = serde_json::from_str(&result.out).expect("JSON");
    let files = &json["files"];
    assert_eq!(files["embedded"], 4);
    assert_eq!(files["choice"], "boundary");
    assert_eq!(files["referenced"], 1);
    assert_eq!(
        files["boundary"],
        json!({
            // callers, tests and callees in turn, the most referenced first
            "added": [
                { "file": "src/main.ts", "reason": "caller", "refs": 1 },
                { "file": "test/retry.test.ts", "reason": "test", "refs": 2 },
                { "file": "src/bus.ts", "reason": "callee", "refs": 1 },
            ],
            "cut": [],
            "max": 40,
            "symbols": 1,
        })
    );
}

#[test]
fn boundary_max_caps_the_files_added_and_names_the_ones_cut() {
    let dir = &*METRICS;
    let result = bundle(
        dir,
        "metrics",
        "cap.html",
        &["--files", "boundary", "--boundary-max", "1"],
    );
    assert_eq!(result.code, 0);
    assert!(result.out.contains(
        "2 of 12 files embedded (referenced 1, boundary +1: callers 1, callees 0, tests 0; 2 more cut at --boundary-max 1: test/retry.test.ts, src/bus.ts;"
    ));
    assert_eq!(
        file_names(&bundle_of(&read_file(&OUT, "cap.html"))),
        ["src/main.ts", "src/metrics.ts"]
    );
    let zero = bundle(
        dir,
        "metrics",
        "zero.html",
        &["--files", "boundary", "--boundary-max", "0"],
    );
    assert!(zero
        .out
        .contains("boundary +0: callers 0, callees 0, tests 0; 3 more cut"));
    assert_eq!(
        file_names(&bundle_of(&read_file(&OUT, "zero.html"))),
        ["src/metrics.ts"]
    );
}

#[test]
fn the_cap_takes_callers_tests_and_callees_in_turn() {
    let dir = &*METRICS;
    let index = IndexModel::new(full_index(dir));
    let explainer = Explainer(
        read_json(dir, ".explainer/metrics.explainer.json")
            .as_object()
            .expect("a guide")
            .clone(),
    );
    let referenced = ["src/metrics.ts".to_string()];
    let two = boundary_files(&explainer, &index, &referenced, Some(2));
    let reasons: Vec<&str> = two.added.iter().map(|e| e.reason.as_str()).collect();
    assert_eq!(reasons, ["caller", "test"]);
    let cut: Vec<(&str, &str)> = two
        .cut
        .iter()
        .map(|e| (e.file.as_str(), e.reason.as_str()))
        .collect();
    assert_eq!(cut, [("src/bus.ts", "callee")]);
    // the referenced files are never added again
    let none = boundary_files(
        &explainer,
        &index,
        &["src/metrics.ts", "src/main.ts", "src/bus.ts"].map(String::from),
        None,
    );
    let added: Vec<&str> = none.added.iter().map(|e| e.file.as_str()).collect();
    assert_eq!(added, ["test/retry.test.ts"]);
    // an anchor in a test file draws no boundary: what a test calls is not a neighbour of the code
    let mut in_test = explainer.clone();
    in_test.0.insert(
        "concepts".to_string(),
        json!([{
            "id": "concept:t",
            "label": "T",
            "anchors": [{ "file": "test/retry.test.ts", "symbol": "runOne", "role": "test" }],
        }]),
    );
    let boundary = boundary_files(&in_test, &index, &["test/retry.test.ts".to_string()], None);
    assert!(boundary.added.is_empty());
    assert_eq!(boundary.symbols, 0);
}

#[test]
fn a_constructor_is_called_through_its_class_main_and_the_test_reach_queue_constructor() {
    let ctor = clone_dir(&METRICS);
    anchored_at(
        &ctor,
        "ctor",
        json!([{ "file": "src/queue.ts", "symbol": "Queue.constructor", "role": "definition" }]),
    );
    let result = bundle(&ctor, "ctor", "c.html", &["--files", "boundary"]);
    assert_eq!(result.code, 0);
    assert_eq!(
        file_names(&bundle_of(&read_file(&OUT, "c.html"))),
        [
            "src/main.ts", // new Queue(...)
            "src/queue.ts",
            "test/retry.test.ts", // class RecordingQueue extends Queue
        ]
    );
}

#[test]
#[ignore = "needs expectSameViewer of xpl-core/tests/prune.rs"]
fn the_pruned_index_is_cut_for_the_embedded_files_the_viewer_derives_the_same_as_from_the_whole_index(
) {
    // bundle-boundary.test.ts: bundles `demo` (the example patch) and `narrow` with --files boundary, checks
    // expectSameViewer(full, data.index, data.explainer, { embedded }) and that every symbol of an embedded
    // file is in the embedded index.
}

#[test]
fn an_explainer_without_anchored_symbols_adds_nothing_boundary_max_needs_files_boundary() {
    // the demo explainer anchors files and symbols whose neighbours the views already embed
    let plain = clone_dir(&METRICS);
    assert_eq!(xpl_ts(&plain, &["new", "empty"]).code, 0);
    let result = bundle(&plain, "empty", "e.html", &["--files", "boundary"]);
    assert!(result
        .out
        .contains("boundary +0: no anchored symbols to draw it around"));

    let dir = &*METRICS;
    let usage = bundle(dir, "metrics", "u.html", &["--boundary-max", "3"]);
    assert_eq!(usage.code, 2);
    assert!(usage.err.contains("--boundary-max needs --files boundary"));
    let bad = bundle(
        dir,
        "metrics",
        "u.html",
        &["--files", "boundary", "--boundary-max", "x"],
    );
    assert_eq!(bad.code, 2);
    let bad_choice = bundle(dir, "metrics", "u.html", &["--files", "neighbours"]);
    assert_eq!(bad_choice.code, 2);
    assert!(bad_choice
        .err
        .contains("--files must be one of referenced, boundary, all"));
}

// ─── bundle-prune.test.ts ───────────────────────────────────────────────────────────────────────

/// The fixture with the example explainer (`--embed-index`'s `beforeAll`).
static DEMO: LazyLock<String> = LazyLock::new(|| {
    let demo = clone_dir(&indexed_copy("ts-jobrunner"));
    assert_eq!(xpl_ts(&demo, &["new", "demo"]).code, 0);
    assert_eq!(xpl_ts(&demo, &["apply", "demo", &patch_path()]).code, 0);
    demo
});

/// `xpl bundle --draft <name> -o <out> ... --root <dir>` in `dir`, which must succeed, and the bundle it wrote.
fn bundled(dir: &str, name: &str, out: &str, argv: &[&str]) -> (Invocation, JsonMap) {
    let mut all = vec!["bundle", "--draft", name, "-o", out];
    all.extend_from_slice(argv);
    all.extend_from_slice(&["--root", dir]);
    let result = invoke(
        &all,
        InvokeOptions {
            cwd: Some(dir.to_string()),
            env: vec![("XPL_VIEWER_HTML".to_string(), Some(VIEWER.clone()))],
            ..InvokeOptions::default()
        },
    );
    assert_eq!(result.code, 0, "{}{}", result.err, result.out);
    let data = bundle_of(&read_file(dir, out));
    (result, data)
}

/// `Buffer.byteLength(JSON.stringify(value))`.
fn size_of(value: &Value) -> usize {
    json_stringify(value).len()
}

fn full_json() -> Value {
    serde_json::to_value(full_index(&DEMO)).expect("JSON")
}

fn len(value: &Value) -> usize {
    value.as_array().map_or(0, Vec::len)
}

#[test]
fn embeds_a_pruned_index_by_default_marked_with_the_counts_of_the_full_one() {
    let full = full_json();
    let (result, data) = bundled(&DEMO, "demo", "pruned.html", &[]);
    let pruned = &data["index"];
    assert_eq!(
        pruned["pruned"],
        json!({
            "files": len(&full["files"]),
            "symbols": len(&full["symbols"]),
            "refs": len(&full["refs"]),
        })
    );
    // every file stays, and so does everything else the index says about itself
    assert_eq!(pruned["files"], full["files"]);
    for key in ["schema", "commit", "tool", "languages"] {
        assert_eq!(pruned[key], full[key], "{key}");
    }
    assert!(len(&pruned["symbols"]) < len(&full["symbols"]));
    assert!(len(&pruned["refs"]) < len(&full["refs"]));
    // what is kept is an unchanged selection of the full index, in its order
    let symbols: std::collections::HashSet<String> = full["symbols"]
        .as_array()
        .expect("symbols")
        .iter()
        .map(json_stringify)
        .collect();
    for symbol in pruned["symbols"].as_array().expect("symbols") {
        assert!(symbols.contains(&json_stringify(symbol)));
    }
    // the summary line says what that saved
    assert!(
        common::is_match(
            &result.out,
            r"index (\d+(?:\.\d)? (?:B|KB|MB)) as JSON \((\d+(?:\.\d)? (?:B|KB|MB)) packed\), pruned from (\d+(?:\.\d)? (?:B|KB|MB))"
        ),
        "{}",
        result.out
    );
    // and the explainer is exactly what the file holds
    assert_eq!(
        data["explainer"],
        read_json(&DEMO, ".explainer/demo.explainer.json")
    );
}

#[test]
fn files_all_embeds_the_whole_index_unmarked() {
    let (result, data) = bundled(&DEMO, "demo", "all.html", &["--files", "all"]);
    assert_eq!(data["index"], full_json());
    assert!(data["index"].get("pruned").is_none());
    assert!(common::is_match(
        &result.out,
        r", index \d+(\.\d)? KB as JSON \(\d+(\.\d)? KB packed\), mode explore, draft preview$"
    ));
    assert!(!result.out.contains("pruned"));
}

#[test]
fn embed_index_full_keeps_the_whole_index_next_to_the_referenced_files() {
    let (result, data) = bundled(&DEMO, "demo", "keep.html", &["--embed-index", "full"]);
    assert_eq!(data["index"], full_json());
    assert_eq!(data["files"].as_object().expect("files").len(), 8);
    assert!(result.out.contains("8 of 12 files embedded"));
    assert!(!result.out.contains("pruned"));
    // it is the bigger page
    let (_, pruned) = bundled(&DEMO, "demo", "smaller.html", &[]);
    assert!(read_file(&DEMO, "smaller.html").len() < read_file(&DEMO, "keep.html").len());
    assert!(len(&pruned["index"]["refs"]) < len(&data["index"]["refs"]));
}

#[test]
fn embed_index_pruned_with_files_all_embeds_every_file_and_finds_nothing_to_prune() {
    let full = full_json();
    let (result, data) = bundled(
        &DEMO,
        "demo",
        "nothing.html",
        &["--files", "all", "--embed-index", "pruned"],
    );
    assert_eq!(data["files"].as_object().expect("files").len(), 12);
    // every file's code is there, so everything its symbols and references say is kept
    assert_eq!(len(&data["index"]["symbols"]), len(&full["symbols"]));
    assert_eq!(len(&data["index"]["refs"]), len(&full["refs"]));
    assert!(data["index"].get("pruned").is_none());
    assert!(!result.out.contains("pruned from"));
}

#[test]
fn json_reports_what_was_embedded_of_the_index() {
    let full = full_json();
    let (result, data) = bundled(&DEMO, "demo", "j.html", &["--json"]);
    let json: Value = serde_json::from_str(&result.out).expect("JSON");
    let index = &json["index"];
    assert_eq!(index["commit"], full["commit"]);
    assert_eq!(index["choice"], "pruned");
    assert_eq!(index["pruned"], true);
    assert_eq!(index["bytes"], size_of(&data["index"]));
    assert_eq!(index["fullBytes"], size_of(&full));
    assert_eq!(
        index["symbols"],
        json!({ "embedded": len(&data["index"]["symbols"]), "indexed": len(&full["symbols"]) })
    );
    assert_eq!(
        index["refs"],
        json!({ "embedded": len(&data["index"]["refs"]), "indexed": len(&full["refs"]) })
    );
    assert!(common::is_match(
        index["path"].as_str().expect("a path"),
        r"^\.explainer/index-.+\.json$"
    ));
    let bytes = index["bytes"].as_f64().expect("a number");
    assert!(bytes < index["fullBytes"].as_f64().expect("a number"));
    // the page holds it packed, and that is what the size says
    assert!(index["packedBytes"].as_f64().expect("a number") < bytes / 2.0);
    assert!(read_file(&DEMO, "j.html").contains("\"packing\":\"xpl-index-pack@1\""));

    let (whole, _) = bundled(&DEMO, "demo", "j2.html", &["--json", "--files", "all"]);
    let whole: Value = serde_json::from_str(&whole.out).expect("JSON");
    assert_eq!(whole["index"]["choice"], "full");
    assert_eq!(whole["index"]["pruned"], false);
    assert_eq!(whole["index"]["bytes"], size_of(&full));
    assert_eq!(whole["index"]["fullBytes"], size_of(&full));
    assert_eq!(
        whole["index"]["symbols"],
        json!({ "embedded": len(&full["symbols"]), "indexed": len(&full["symbols"]) })
    );
    assert_eq!(
        whole["index"]["refs"],
        json!({ "embedded": len(&full["refs"]), "indexed": len(&full["refs"]) })
    );
}

#[test]
fn rejects_a_value_that_is_not_full_or_pruned_and_leaves_index_to_pick_the_index_file() {
    let demo = &*DEMO;
    let in_demo = |argv: &[&str]| {
        invoke(
            argv,
            InvokeOptions {
                cwd: Some(demo.clone()),
                env: vec![("XPL_VIEWER_HTML".to_string(), Some(VIEWER.clone()))],
                ..InvokeOptions::default()
            },
        )
    };
    let bad = in_demo(&[
        "bundle",
        "--draft",
        "demo",
        "-o",
        "x.html",
        "--embed-index",
        "some",
        "--root",
        demo,
    ]);
    assert_eq!(bad.code, 2);
    assert!(bad
        .err
        .contains("--embed-index must be one of full, pruned (got \"some\")"));
    // `--index` is the global option that names an index file, for bundle as for every command
    let file = index_files(demo).remove(0);
    let (_, chosen) = bundled(
        demo,
        "demo",
        "chosen.html",
        &["--index", &format!(".explainer/{file}")],
    );
    assert_eq!(chosen["index"]["commit"], full_json()["commit"]);
    let wrong = in_demo(&[
        "bundle", "--draft", "demo", "-o", "x.html", "--index", "pruned", "--root", demo,
    ]);
    assert_eq!(wrong.code, 1);
    assert!(wrong.err.contains("index file \"pruned\" not found"));
    // the help says so
    let help = invoke(&["bundle", "--draft", "--help"], InvokeOptions::default());
    assert!(help.out.contains("--embed-index full|pruned"));
    assert!(help.out.contains("--index <path>"));
}

#[test]
fn chooses_full_for_files_all_and_pruned_otherwise() {
    assert_eq!(default_index_choice(FilesChoice::All), IndexChoice::Full);
    assert_eq!(
        default_index_choice(FilesChoice::Referenced),
        IndexChoice::Pruned
    );
}

/// `for (const fixture of FIXTURES)`: three tests per fixture.
#[test]
#[ignore = "needs expectSameViewer of xpl-core/tests/prune.rs"]
fn the_index_pruned_for_the_fixture_explainers_the_committed_example_explainer() {}

#[test]
#[ignore = "needs expectSameViewer of xpl-core/tests/prune.rs"]
fn the_index_pruned_for_the_fixture_explainers_an_explainer_of_one_file_and_a_concept_anchored_in_another(
) {
}

#[test]
#[ignore = "needs expectSameViewer of xpl-core/tests/prune.rs"]
fn the_index_pruned_for_the_fixture_explainers_a_sequence_view_has_no_references_to_draw() {}

#[test]
#[ignore = "needs syntheticRepo of xpl-core/tests/prune.rs"]
fn embeds_the_files_the_explainer_references_and_less_of_the_index_than_there_is() {}

#[test]
#[ignore = "needs syntheticRepo and expectSameViewer of xpl-core/tests/prune.rs"]
fn the_viewer_derives_the_same_from_what_the_bundle_carries_and_needs_the_same_files() {}

#[test]
#[ignore = "needs syntheticRepo of xpl-core/tests/prune.rs"]
fn embeds_the_whole_index_when_asked_as_the_same_object() {}

#[test]
#[ignore = "needs syntheticRepo and expectSameViewer of xpl-core/tests/prune.rs"]
fn prunes_most_of_the_index_of_a_narrow_explainer_of_it() {}
