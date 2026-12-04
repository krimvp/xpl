//! Port of `packages/cli/test/bundle-boundary.test.ts` and `bundle-prune.test.ts`: the files and the index a
//! bundle embeds (`bundle_data.rs`).
//!
//! Most of their tests run `xpl bundle`, which is not ported yet: they are ignored. The boundary tests carry their
//! body, to run with `xpl` once `bundle` is ported. The command tests of bundle-prune.test.ts and its tests on a
//! synthetic repository carry the TypeScript test's name only: the synthetic repository and `expectSameViewer`
//! are helpers of `xpl-core/tests/prune.rs`, which this crate cannot reach. `differential_ready.rs` compares
//! what `bundle_data.rs` makes with what TypeScript's `xpl bundle` writes, for every committed explainer.

mod common;

use std::sync::LazyLock;

use common::{
    bundle_of, clone_dir, full_index, indexed_copy, invoke, make_temp_dir_named, read_file,
    read_json, write_viewer_stub, xpl_ts, xpl_ts_with, Invocation, InvokeOptions,
};
use serde_json::{json, Value};
use xpl_cli::bundle_data::{boundary_files, default_index_choice, FilesChoice, IndexChoice};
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
#[ignore = "needs xpl bundle"]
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
#[ignore = "needs xpl bundle"]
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
#[ignore = "needs xpl bundle"]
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
#[ignore = "needs xpl bundle"]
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
#[ignore = "needs xpl bundle, and expectSameViewer of xpl-core/tests/prune.rs"]
fn the_pruned_index_is_cut_for_the_embedded_files_the_viewer_derives_the_same_as_from_the_whole_index(
) {
    // bundle-boundary.test.ts: bundles `demo` (the example patch) and `narrow` with --files boundary, checks
    // expectSameViewer(full, data.index, data.explainer, { embedded }) and that every symbol of an embedded
    // file is in the embedded index.
}

#[test]
#[ignore = "needs xpl bundle"]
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

#[test]
#[ignore = "needs xpl bundle"]
fn embeds_a_pruned_index_by_default_marked_with_the_counts_of_the_full_one() {}

#[test]
#[ignore = "needs xpl bundle"]
fn files_all_embeds_the_whole_index_unmarked() {}

#[test]
#[ignore = "needs xpl bundle"]
fn embed_index_full_keeps_the_whole_index_next_to_the_referenced_files() {}

#[test]
#[ignore = "needs xpl bundle"]
fn embed_index_pruned_with_files_all_embeds_every_file_and_finds_nothing_to_prune() {}

#[test]
#[ignore = "needs xpl bundle"]
fn json_reports_what_was_embedded_of_the_index() {}

#[test]
#[ignore = "needs xpl bundle"]
fn rejects_a_value_that_is_not_full_or_pruned_and_leaves_index_to_pick_the_index_file() {}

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
#[ignore = "needs xpl bundle, and expectSameViewer of xpl-core/tests/prune.rs"]
fn the_index_pruned_for_the_fixture_explainers_the_committed_example_explainer() {}

#[test]
#[ignore = "needs xpl bundle, and expectSameViewer of xpl-core/tests/prune.rs"]
fn the_index_pruned_for_the_fixture_explainers_an_explainer_of_one_file_and_a_concept_anchored_in_another(
) {
}

#[test]
#[ignore = "needs xpl bundle, and expectSameViewer of xpl-core/tests/prune.rs"]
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
