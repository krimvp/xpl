//! Port of `packages/cli/test/bundle-boundary.test.ts` and `bundle-prune.test.ts`: the files and the index a
//! bundle embeds (`bundle_data.rs`).
//!
//! `expectSameViewer` and `syntheticRepo` come from xpl-core's tests (`prune_common`, with the world helpers it
//! builds on), as TypeScript imports them from core's.

mod common;
#[path = "../../xpl-core/tests/prune_common/mod.rs"]
mod prune_common;
#[path = "../../xpl-core/tests/common/mod.rs"]
mod world;

use std::sync::LazyLock;

use std::collections::HashSet;

use common::{
    bundle_of, clone_dir, full_index, index_files, indexed_copy, invoke, make_temp_dir_named,
    patch_path, read_file, read_json, write_viewer_stub, xpl, Invocation, InvokeOptions,
};
use prune_common::{expect_same_viewer, synthetic_repo, Stats, SyntheticRepo};
use serde_json::{json, Value};
use xpl_cli::bundle_data::{
    boundary_files, default_index_choice, embed_index, make_bundle, BundleParts, EmbedOptions,
    EmbeddedIndex, FilesChoice, IndexChoice,
};
use xpl_core::util::{json_stringify, JsonMap};
use xpl_core::{
    parse_bundle, referenced_files, serialize_bundle, Explainer, IndexModel, ReferenceKind,
    ReferencedFilesOptions, SerializeOptions, SymbolIndex,
};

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
    assert_eq!(xpl(dir, &["new", name]).code, 0);
    let applied = invoke(
        &["apply", name, "-"],
        InvokeOptions {
            cwd: Some(dir.to_string()),
            stdin: Some(
                json!({
                    "concepts": [{ "id": "concept:x", "label": "X", "summary": "What it does.", "anchors": anchors }],
                })
                .to_string(),
            ),
            ..InvokeOptions::default()
        },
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
fn the_pruned_index_is_cut_for_the_embedded_files_the_viewer_derives_the_same_as_from_the_whole_index(
) {
    let demo = clone_dir(&METRICS);
    assert_eq!(xpl(&demo, &["new", "demo"]).code, 0);
    assert_eq!(xpl(&demo, &["apply", "demo", &patch_path()]).code, 0);
    anchored_at(
        &demo,
        "narrow",
        json!([{ "file": "src/metrics.ts", "symbol": "registerMetrics", "role": "definition" }]),
    );
    let full = full_index(&demo);
    for name in ["demo", "narrow"] {
        let out = format!("{name}.html");
        let result = bundle(&demo, name, &out, &["--files", "boundary"]);
        assert_eq!(result.code, 0, "{}", result.err);
        let data = bundle_of(&read_file(&OUT, &out));
        let embedded = file_names(&data);
        let (index, explainer) = typed(&data);
        expect_same_viewer(&full, &index, &explainer, &embedded);
        // every symbol of an embedded file is in the embedded index (the code panel and the boxes need them)
        let kept: HashSet<&str> = index.symbols.iter().map(|s| s.id.as_str()).collect();
        for sym in &full.symbols {
            if embedded.contains(&sym.file) {
                assert!(kept.contains(sym.id.as_str()), "{}", sym.id);
            }
        }
    }
}

#[test]
fn an_explainer_without_anchored_symbols_adds_nothing_boundary_max_needs_files_boundary() {
    // the demo explainer anchors files and symbols whose neighbours the views already embed
    let plain = clone_dir(&METRICS);
    assert_eq!(xpl(&plain, &["new", "empty"]).code, 0);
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
    assert_eq!(xpl(&demo, &["new", "demo"]).code, 0);
    assert_eq!(xpl(&demo, &["apply", "demo", &patch_path()]).code, 0);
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

/// The bundle's index and explainer, typed.
fn typed(data: &JsonMap) -> (SymbolIndex, Explainer) {
    (
        serde_json::from_value(data["index"].clone()).expect("a symbol index"),
        Explainer::from_value(data["explainer"].clone()).expect("an explainer"),
    )
}

fn referenced(explainer: &Explainer, index: &SymbolIndex) -> Vec<String> {
    referenced_files(
        explainer,
        &IndexModel::new(index.clone()),
        &ReferencedFilesOptions::default(),
    )
    .expect("the referenced files")
}

/// A fixture's committed example explainer, after `xpl index --precise off` on a copy; `queue` is the file that
/// holds the queue and `other` the file of something anchored elsewhere.
struct Fixture {
    name: &'static str,
    queue: &'static str,
    other: &'static str,
}

const TS: Fixture = Fixture {
    name: "ts-jobrunner",
    queue: "src/queue.ts",
    other: "src/worker.ts",
};
const PY: Fixture = Fixture {
    name: "py-jobrunner",
    queue: "jobrunner/queue.py",
    other: "jobrunner/worker.py",
};
const GO: Fixture = Fixture {
    name: "go-jobrunner",
    queue: "internal/queue/queue.go",
    other: "internal/worker/worker.go",
};

fn fixture_dir(fixture: &Fixture) -> String {
    let dir = indexed_copy(fixture.name);
    let committed = read_file(
        &common::fixtures_dir(),
        &format!("{}/.explainer/jobrunner.explainer.json", fixture.name),
    );
    common::write_file(&dir, ".explainer/jobrunner.explainer.json", &committed);
    dir
}

/// `checked(name)`: bundles `name` with the pruned and with the whole index, and checks what the viewer derives
/// from each. Returns the pruned bundle and the stats.
fn checked(dir: &str, name: &str) -> (JsonMap, Stats) {
    let full = full_index(dir);
    let (_, pruned) = bundled(dir, name, &format!("{name}-pruned.html"), &[]);
    let (_, whole) = bundled(
        dir,
        name,
        &format!("{name}-whole.html"),
        &["--embed-index", "full"],
    );
    let (whole_index, whole_explainer) = typed(&whole);
    assert_eq!(whole_index, full);
    let embedded: Vec<String> = pruned["files"]
        .as_object()
        .expect("files")
        .keys()
        .cloned()
        .collect();
    let (pruned_index, pruned_explainer) = typed(&pruned);
    let stats = expect_same_viewer(&whole_index, &pruned_index, &pruned_explainer, &embedded);
    // the files the viewer needs are the same computed from the pruned index: nothing it draws was lost
    let needed = referenced(&whole_explainer, &whole_index);
    assert_eq!(referenced(&pruned_explainer, &pruned_index), needed);
    let mut sorted = embedded;
    sorted.sort();
    assert_eq!(sorted, needed);
    (pruned, stats)
}

fn the_committed_example_explainer(fixture: &Fixture) {
    let dir = fixture_dir(fixture);
    let full = full_index(&dir);
    let (pruned, stats) = checked(&dir, "jobrunner");
    assert!(stats.graphs > 30, "{stats:?}");
    assert!(stats.ghosts > 0, "{stats:?}");
    assert!(stats.stub_code > 0, "{stats:?}");
    assert!(stats.ranges > 5, "{stats:?}");
    assert_eq!(pruned["index"]["pruned"]["files"], full.files.len());
    assert!(len(&pruned["index"]["symbols"]) <= full.symbols.len());
}

fn an_explainer_of_one_file_and_a_concept_anchored_in_another(fixture: &Fixture) {
    let dir = fixture_dir(fixture);
    let full = full_index(&dir);
    assert_eq!(xpl(&dir, &["new", "narrow"]).code, 0);
    let patch = json!({
        "views": [
            { "id": "view:queue", "type": "graph", "title": "Queue", "include": [format!("file:{}", fixture.queue)] },
        ],
        "concepts": [
            {
                "id": "concept:elsewhere",
                "label": "Elsewhere",
                "anchors": [{ "file": fixture.other, "role": "definition" }],
            },
        ],
    });
    let applied = apply_stdin_to(&dir, "narrow", &patch);
    assert_eq!(applied.code, 0, "{}{}", applied.out, applied.err);
    let (pruned, stats) = checked(&dir, "narrow");
    assert!(stats.stubs > 0, "{stats:?}");
    assert!(stats.ghosts > 0, "{stats:?}");
    // a good part of the index is gone: what neither view nor code can reach
    assert!(len(&pruned["index"]["symbols"]) < full.symbols.len());
    assert!(len(&pruned["index"]["refs"]) < full.refs.len());
}

fn a_sequence_view_has_no_references_to_draw(fixture: &Fixture) {
    let dir = fixture_dir(fixture);
    let full = full_index(&dir);
    assert_eq!(xpl(&dir, &["new", "flow"]).code, 0);
    let (queue, other) = (
        format!("file:{}", fixture.queue),
        format!("file:{}", fixture.other),
    );
    let patch = json!({
        "views": [
            {
                "id": "view:flow",
                "type": "sequence",
                "title": "Flow",
                "participants": [queue, other],
                "steps": [
                    { "id": "flow:1", "from": queue, "to": other, "label": "hands over", "kind": "call" },
                ],
            },
        ],
        "tours": [
            { "id": "tour:t", "title": "T", "steps": [{ "id": "s1", "view": "view:flow", "focus": ["flow:1"] }] },
        ],
    });
    let applied = apply_stdin_to(&dir, "flow", &patch);
    assert_eq!(applied.code, 0, "{}{}", applied.out, applied.err);
    let (pruned, _) = checked(&dir, "flow");
    // the participants' code is embedded, so what touches those two files is what is kept (a read: both ends)
    let model = IndexModel::new(full.clone());
    let embedded = file_names(&pruned);
    let mut expected = vec![fixture.queue.to_string(), fixture.other.to_string()];
    expected.sort();
    assert_eq!(embedded, expected);
    let at = |id: &str| {
        model
            .file_of_symbol_id(id)
            .is_some_and(|file| embedded.iter().any(|e| e == file))
    };
    let (pruned_index, _) = typed(&pruned);
    for r in &pruned_index.refs {
        let kept = if r.kind == ReferenceKind::Read {
            at(&r.from) && at(&r.to)
        } else {
            at(&r.from) || at(&r.to)
        };
        assert!(kept, "{} {} -> {}", r.kind, r.from, r.to);
    }
    assert!(pruned_index.refs.len() < full.refs.len());
    assert!(pruned_index.symbols.len() < full.symbols.len());
}

/// `invoke(["apply", name, "-"], { cwd: dir, stdin: JSON.stringify(patch) })`.
fn apply_stdin_to(dir: &str, name: &str, patch: &Value) -> Invocation {
    invoke(
        &["apply", name, "-"],
        InvokeOptions {
            cwd: Some(dir.to_string()),
            stdin: Some(patch.to_string()),
            ..InvokeOptions::default()
        },
    )
}

#[test]
fn the_index_pruned_for_the_ts_jobrunner_explainers_the_committed_example_explainer() {
    the_committed_example_explainer(&TS);
}

#[test]
fn the_index_pruned_for_the_ts_jobrunner_explainers_an_explainer_of_one_file_and_a_concept_anchored_in_another(
) {
    an_explainer_of_one_file_and_a_concept_anchored_in_another(&TS);
}

#[test]
fn the_index_pruned_for_the_ts_jobrunner_explainers_a_sequence_view_has_no_references_to_draw() {
    a_sequence_view_has_no_references_to_draw(&TS);
}

#[test]
fn the_index_pruned_for_the_py_jobrunner_explainers_the_committed_example_explainer() {
    the_committed_example_explainer(&PY);
}

#[test]
fn the_index_pruned_for_the_py_jobrunner_explainers_an_explainer_of_one_file_and_a_concept_anchored_in_another(
) {
    an_explainer_of_one_file_and_a_concept_anchored_in_another(&PY);
}

#[test]
fn the_index_pruned_for_the_py_jobrunner_explainers_a_sequence_view_has_no_references_to_draw() {
    a_sequence_view_has_no_references_to_draw(&PY);
}

#[test]
fn the_index_pruned_for_the_go_jobrunner_explainers_the_committed_example_explainer() {
    the_committed_example_explainer(&GO);
}

#[test]
fn the_index_pruned_for_the_go_jobrunner_explainers_an_explainer_of_one_file_and_a_concept_anchored_in_another(
) {
    an_explainer_of_one_file_and_a_concept_anchored_in_another(&GO);
}

#[test]
fn the_index_pruned_for_the_go_jobrunner_explainers_a_sequence_view_has_no_references_to_draw() {
    a_sequence_view_has_no_references_to_draw(&GO);
}

// ─── embedIndex on a larger repository ──────────────────────────────────────────────────────────

static REPO: LazyLock<SyntheticRepo> = LazyLock::new(|| synthetic_repo(5, 6, 8, 64));

fn repo_files(explainer: &Explainer) -> Vec<String> {
    referenced_files(
        explainer,
        &REPO.world.model,
        &ReferencedFilesOptions::default(),
    )
    .expect("the referenced files")
}

fn embed<'a>(
    explainer: &'a Explainer,
    files: &'a [String],
    choice: Option<IndexChoice>,
) -> EmbeddedIndex<'a> {
    embed_index(&EmbedOptions {
        index: &REPO.world.index,
        model: Some(&REPO.world.model),
        explainer,
        files,
        choice,
    })
    .expect("the embedded index")
}

#[test]
fn embeds_the_files_the_explainer_references_and_less_of_the_index_than_there_is() {
    let files = repo_files(&REPO.explainer);
    // a directory the viewer focuses only in part: some of its 64 files are not embedded
    let big = files
        .iter()
        .filter(|file| file.starts_with("packages/big/src/"))
        .count();
    assert!(big >= 50, "{big}");
    assert!(big < 64, "{big}");
    let embedded = embed(&REPO.explainer, &files, None);
    assert_eq!(embedded.choice, IndexChoice::Pruned);
    assert!(embedded.pruned);
    assert!(embedded.bytes < embedded.full_bytes);
    assert!(embedded.refs.embedded < embedded.refs.indexed);
    assert_eq!(embedded.refs.indexed, REPO.world.index.refs.len() as i64);
    assert_eq!(
        embedded.symbols.indexed,
        REPO.world.index.symbols.len() as i64
    );
    let size = |index: &SymbolIndex| size_of(&serde_json::to_value(index).expect("JSON")) as i64;
    assert_eq!(embedded.full_bytes, size(&REPO.world.index));
    assert_eq!(embedded.bytes, size(&embedded.index));
}

#[test]
fn the_viewer_derives_the_same_from_what_the_bundle_carries_and_needs_the_same_files() {
    let files = repo_files(&REPO.explainer);
    let embedded = embed(&REPO.explainer, &files, None);
    // through the page: serialized into the script element and read back, as the viewer does
    let bundle = make_bundle(BundleParts {
        explainer: REPO.explainer.clone(),
        index: serde_json::to_value(&*embedded.index).expect("JSON"),
        files: JsonMap::new(),
        base_files: None,
        mode: None,
        tour: None,
        server: None,
    });
    let page = parse_bundle(
        &serialize_bundle(&bundle, &SerializeOptions::default()).expect("a serialized bundle"),
    )
    .expect("a bundle");
    let index: SymbolIndex = serde_json::from_value(page["index"].clone()).expect("an index");
    let world = &REPO.world.index;
    assert_eq!(
        serde_json::to_value(&index).expect("JSON")["pruned"],
        json!({
            "files": world.files.len(),
            "symbols": world.symbols.len(),
            "refs": world.refs.len(),
        })
    );
    let stats = expect_same_viewer(world, &index, &REPO.explainer, &files);
    assert!(stats.edges > 500, "{stats:?}");
    assert!(stats.stubs > 500, "{stats:?}");
    assert!(stats.stub_code > 200, "{stats:?}");
    assert!(stats.ghosts > 300, "{stats:?}");
    assert!(stats.ranges > 500, "{stats:?}");
    assert!(stats.lookups > 500, "{stats:?}");
    assert_eq!(referenced(&REPO.explainer, &index), files);
}

#[test]
fn embeds_the_whole_index_when_asked_as_the_same_object() {
    let files = repo_files(&REPO.explainer);
    let embedded = embed(&REPO.explainer, &files, Some(IndexChoice::Full));
    assert!(std::ptr::eq(&*embedded.index, &REPO.world.index));
    assert!(!embedded.pruned);
    assert_eq!(embedded.bytes, embedded.full_bytes);
}

#[test]
fn prunes_most_of_the_index_of_a_narrow_explainer_of_it() {
    let mut narrow = REPO.explainer.clone();
    let quiet: Vec<Value> = narrow.0["views"]
        .as_array()
        .expect("the views")
        .iter()
        .filter(|view| view["id"] == "view:quiet")
        .cloned()
        .collect();
    narrow.0.insert("views".to_string(), Value::Array(quiet));
    for field in ["tours", "nodes", "edges", "concepts"] {
        narrow.0.insert(field.to_string(), json!([]));
    }
    let files = repo_files(&narrow);
    let embedded = embed(&narrow, &files, None);
    assert!(
        (embedded.bytes as f64) < embedded.full_bytes as f64 * 0.15,
        "{} of {}",
        embedded.bytes,
        embedded.full_bytes
    );
    expect_same_viewer(&REPO.world.index, &embedded.index, &narrow, &files);
}
