//! Port of `packages/cli/test/bundle.test.ts`, except its `describe("xpl ready")`, which is in `ready.rs`.
//!
//! `xpl new` and `apply` are not ported yet: they run in the TypeScript CLI (`xpl_ts`). Not ported: "says to run
//! npm run build when there is no viewer build" tests `findViewerHtml` and `viewerHtmlCandidates`, which have no
//! port (PORTING.md, Decision 12; `viewer_html.rs` tests the Rust message).

mod common;

use std::path::Path;
use std::sync::{Arc, LazyLock};

use common::{
    bundle_of, clone_dir, edit_file, indexed_copy, invoke, is_match, make_temp_dir,
    make_temp_dir_named, patch_path, read_file, read_json, write_viewer_stub, xpl_json, xpl_ts,
    xpl_ts_json, xpl_ts_with, Invocation, InvokeOptions, STUB_VIEWER_HTML,
};
use serde_json::{json, Value};
use xpl_core::{
    collect_anchors, AnalysisCapabilities, AnalysisCapability, CapabilitySupport, Error, Explainer,
    FileLanguage, BUNDLE_SCHEMA,
};
use xpl_indexer::languages::types::ConfigurationReader;
use xpl_indexer::{
    build_index, write_index, BuildIndexOptions, IndexProvider, ProviderInput, ProviderOutput,
};

static VIEWER: LazyLock<String> = LazyLock::new(write_viewer_stub);

fn viewer_env() -> Vec<(String, Option<String>)> {
    vec![("XPL_VIEWER_HTML".to_string(), Some(VIEWER.clone()))]
}

/// The example explainer, completed through apply so that it is ready (the file's `beforeAll`).
static DEMO: LazyLock<String> = LazyLock::new(|| {
    let demo = clone_dir(&indexed_copy("ts-jobrunner"));
    xpl_ts(&demo, &["new", "demo"]);
    assert_eq!(xpl_ts(&demo, &["apply", "demo", &patch_path()]).code, 0);
    // Complete the old structural example through apply: ready export requires the text status counts.
    let completed = xpl_ts_with(
        &demo,
        &["apply", "demo", "-"],
        Some(
            &json!({
                "nodes": [
                    { "id": "file:src/metrics.ts", "summary": "Counts the jobs completed by workers." },
                    { "id": "file:src/worker.ts", "summary": "Runs the assigned job with a timeout." },
                    { "id": "file:src/queue.ts", "summary": "Stores waiting jobs and schedules retries." },
                ],
                "concepts": [{
                    "id": "concept:retry-policy",
                    "summary": "Each failed attempt doubles the wait before the next one, up to maxRetries; then the job goes to the dead-letter list.",
                }],
                "views": [{
                    "id": "view:dispatch",
                    "type": "sequence",
                    "stepsUpdate": [
                        { "id": "dispatch:1", "summary": "The runner removes the next waiting job." },
                        { "id": "dispatch:2", "summary": "The worker runs the selected job." },
                        { "id": "dispatch:3", "summary": "The queue schedules a failed job for retry." },
                    ],
                }],
                "tours": [{
                    "id": "tour:intro",
                    "summary": "The scheduler sends queued jobs to workers. Failed jobs return to the queue with a delay.",
                    "stepsUpdate": [
                        {
                            "id": "t1",
                            "note": "### Scheduling\n\nScheduling is two files. Metrics counts completed work; the worker runs each job.",
                        },
                        { "id": "t2", "note": "### Failure handling\n\nThe queue retries failed jobs with backoff." },
                    ],
                }],
            })
            .to_string(),
        ),
    );
    assert_eq!(completed.code, 0, "{}", completed.err);
    demo
});

fn run_in(dir: &str, argv: &[&str], env: Vec<(String, Option<String>)>) -> Invocation {
    invoke(
        argv,
        InvokeOptions {
            cwd: Some(dir.to_string()),
            env,
            ..InvokeOptions::default()
        },
    )
}

/// `bundle(dir, ...argv)`: `xpl bundle demo <argv> --root <dir>`, in `dir`.
fn bundle(dir: &str, argv: &[&str]) -> Invocation {
    let mut all = vec!["bundle", "demo"];
    all.extend_from_slice(argv);
    all.extend_from_slice(&["--root", dir]);
    run_in(dir, &all, viewer_env())
}

/// Indexes the edited tree; returns the new index file (the explainer stays bound to its old one).
fn reindex(dir: &str) -> String {
    let result = xpl_ts_json(dir, &["index", "--precise", "off"]);
    assert_eq!(result.code, 0);
    result.json["path"].as_str().expect("a path").to_string()
}

/// The first anchor of the explainer at `symbol` (with no span), wherever it is stored.
fn anchor_of(explainer: &Value, symbol: &str) -> Value {
    let explainer = Explainer(explainer.as_object().expect("a guide").clone());
    collect_anchors(&explainer)
        .into_iter()
        .find(|site| site.anchor["symbol"] == symbol && site.anchor.get("span").is_none())
        .unwrap_or_else(|| panic!("an anchor at {symbol}"))
        .anchor
        .clone()
}

/// What the demo explainer needs: its anchors' files, its views' nodes and participants, and its ghosts.
const REFERENCED: [&str; 8] = [
    "config/default.yaml",
    "src/bus.ts",
    "src/main.ts",
    "src/metrics.ts",
    "src/queue.ts",
    "src/runner.ts",
    "src/worker.ts",
    "test/retry.test.ts",
];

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

fn exists(dir: &str, file: &str) -> bool {
    Path::new(dir).join(file).exists()
}

#[test]
fn exports_explicitly_included_guides_as_separate_bounded_snapshots_and_checks_their_readiness() {
    let dir = clone_dir(&DEMO);
    assert_eq!(
        xpl_ts(
            &dir,
            &["new", "retry.json", "--title", "When do jobs retry?"]
        )
        .code,
        0
    );
    let result = run_in(
        &dir,
        &[
            "bundle",
            "demo",
            "--out",
            "library.html",
            "--include-guides",
            "retry.json",
            "--draft",
        ],
        viewer_env(),
    );
    assert_eq!(result.code, 0, "{}", result.err);
    let library = bundle_of(&read_file(&dir, "library.html"));
    assert_eq!(library["guideId"], "demo");
    let guides: Vec<Value> = library["guides"]
        .as_array()
        .expect("guides")
        .iter()
        .map(|g| {
            json!({
                "id": g["guideId"],
                "title": g["explainer"]["title"],
                "status": g["exportInfo"]["status"],
            })
        })
        .collect();
    assert_eq!(
        guides,
        [json!({ "id": "retry.json", "title": "When do jobs retry?", "status": "draft" })]
    );
    assert_eq!(library["guides"][0]["index"]["symbols"], json!([]));
    let ready = run_in(
        &dir,
        &[
            "bundle",
            "demo",
            "--out",
            "blocked.html",
            "--include-guides",
            "retry.json",
        ],
        viewer_env(),
    );
    assert_eq!(ready.code, 1);
    assert!(!exists(&dir, "blocked.html"));
    let limit = run_in(
        &dir,
        &[
            "bundle",
            "demo",
            "--out",
            "too-many.html",
            "--include-guides",
            "a,b,c,d,e,f,g,h,i",
            "--draft",
        ],
        viewer_env(),
    );
    assert_eq!(limit.code, 2);
    assert!(limit.err.contains("at most 8"));
    edit_file(&dir, "src/metrics.ts", |text| {
        format!("{text}\n//{}", "x".repeat(21 * 1024 * 1024))
    });
    let oversized = run_in(
        &dir,
        &[
            "bundle",
            "demo",
            "--out",
            "too-large.html",
            "--include-guides",
            "retry.json",
            "--files",
            "all",
            "--draft",
        ],
        viewer_env(),
    );
    assert_eq!(oversized.code, 1);
    assert!(oversized.err.contains("20 MiB library limit"));
    assert!(!exists(&dir, "too-large.html"));
}

/// A precise provider for TypeScript that claims calls and fails.
struct CallsOnly;

impl ConfigurationReader for CallsOnly {}

impl IndexProvider for CallsOnly {
    fn id(&self) -> &str {
        "calls-only"
    }
    fn languages(&self) -> &[FileLanguage] {
        &[FileLanguage::Typescript]
    }
    fn capabilities(&self) -> AnalysisCapabilities {
        AnalysisCapabilities::from([(AnalysisCapability::Call, CapabilitySupport::Supported)])
    }
    fn analyze(&self, _input: &ProviderInput<'_>) -> Result<ProviderOutput, Error> {
        Err(Error::new("tool unavailable"))
    }
}

#[test]
fn retains_observed_failures_and_abilities_through_a_saved_index_and_a_pruned_packed_html_bundle() {
    let dir = clone_dir(&DEMO);
    let mut options = BuildIndexOptions::new(&dir);
    options.precise = Some("auto");
    options.providers = Some(vec![Arc::new(CallsOnly)]);
    let index = build_index(options).expect("an index").index;
    write_index(&dir, &index, None).expect("the index is written");
    assert_eq!(xpl_ts(&dir, &["new", "coverage"]).code, 0);
    let result = run_in(
        &dir,
        &["bundle", "coverage", "-o", "coverage.html", "--draft"],
        viewer_env(),
    );
    assert_eq!(result.code, 0, "{}", result.err);
    let embedded = bundle_of(&read_file(&dir, "coverage.html"))["index"].clone();
    assert_eq!(embedded["pruned"]["files"], 12);
    assert_eq!(embedded["pruned"]["symbols"], 160);
    assert_eq!(embedded["pruned"]["refs"], 297);
    assert_eq!(
        embedded["analysis"],
        serde_json::to_value(&index.analysis).expect("JSON")
    );
    let report = embedded["analysis"]
        .as_array()
        .expect("analysis")
        .iter()
        .find(|r| r["provider"] == "calls-only")
        .expect("the report of calls-only");
    let result = report["results"]
        .as_array()
        .expect("results")
        .iter()
        .find(|r| {
            r["capabilities"]
                .as_array()
                .is_some_and(|c| c.contains(&json!("call")))
        })
        .expect("a result for calls");
    assert_eq!(result["status"], "failed");
    assert_eq!(result["analyzedFiles"], json!([]));
}

#[test]
fn refuses_stale_index_validation_and_export_including_allow_drift_and_the_skip_check_environment()
{
    let dir = clone_dir(&DEMO);
    edit_file(&dir, "src/queue.ts", |text| {
        text.replace("Date.now() + delayMs", "Date.now() + delayMs + 7")
    });
    let strict = xpl_json(&dir, &["validate", "demo"]);
    assert_eq!(strict.code, 1);
    assert!(strict.json["issues"]
        .as_array()
        .expect("issues")
        .iter()
        .any(|issue| issue["path"] == "index"
            && issue["severity"] == "error"
            && issue["message"]
                .as_str()
                .is_some_and(|m| m.contains("does not match the working tree"))));
    let lenient = xpl_json(&dir, &["validate", "demo", "--lenient"]);
    assert_eq!(lenient.code, 0);
    assert!(lenient.json["issues"]
        .as_array()
        .expect("issues")
        .iter()
        .any(|issue| issue["path"] == "index" && issue["severity"] == "warning"));
    for args in [&[][..], &["--allow-drift"]] {
        let mut argv = vec!["bundle", "demo", "-o", "stale.html"];
        argv.extend_from_slice(args);
        let mut env = viewer_env();
        env.push(("XPL_SKIP_STALE_CHECK".to_string(), Some("1".to_string())));
        let result = run_in(&dir, &argv, env);
        assert_eq!(result.code, 1);
        assert!(result.err.contains("Refusing to export"));
        assert!(!exists(&dir, "stale.html"));
    }
    let skipped = run_in(
        &dir,
        &["validate", "demo"],
        vec![("XPL_SKIP_STALE_CHECK".to_string(), Some("1".to_string()))],
    );
    assert_eq!(skipped.code, 1);
}

#[test]
fn writes_one_html_file_with_the_xpl_data_script_and_the_payload_parses_back() {
    let demo = &*DEMO;
    let result = bundle(demo, &["-o", "out.html"]);
    assert_eq!(result.err, "");
    assert_eq!(result.code, 0);
    // the default embeds what the explainer needs, and says how much that is and what --files all would add,
    // and how much of the symbol index it kept
    assert!(
        is_match(
            &result.out,
            r"^wrote out\.html \(\d+(\.\d)? KB\): \.explainer/demo\.explainer\.json, 8 of 12 files embedded \(referenced: \d+(\.\d)? KB of source; --files all adds 4 files, \d+(\.\d)? KB\), index \d+(\.\d)? KB as JSON \(\d+(\.\d)? KB packed\), pruned from \d+(\.\d)? KB, mode explore$"
        ),
        "{}",
        result.out
    );

    let html = read_file(demo, "out.html");
    assert!(html.contains("<title>stub viewer</title>")); // the viewer page itself
    assert_eq!(html.matches("<script id=\"xpl-data\"").count(), 1);
    let data = bundle_of(&html);
    assert_eq!(data["schema"], BUNDLE_SCHEMA);
    assert_eq!(data["explainer"]["title"], "Job runner");
    let views: Vec<&Value> = data["explainer"]["views"]
        .as_array()
        .expect("views")
        .iter()
        .map(|v| &v["id"])
        .collect();
    assert_eq!(views, [&json!("view:overview"), &json!("view:dispatch")]);
    assert_eq!(
        data["index"]["commit"],
        data["explainer"]["index"]["commit"]
    );
    assert!(data["index"]["symbols"]
        .as_array()
        .expect("symbols")
        .iter()
        .any(|s| s["id"] == "src/runner.ts#Runner.dispatch"));
    assert_eq!(data["mode"], "explore");
    assert!(data.get("tour").is_none());
    assert!(data.get("server").is_none());
    // the files of the anchors and of what the views draw, with their exact text
    assert_eq!(file_names(&data), REFERENCED);
    assert_eq!(
        data["files"]["src/runner.ts"],
        json!(read_file(demo, "src/runner.ts"))
    );
    assert_eq!(
        data["files"]["config/default.yaml"],
        json!(read_file(demo, "config/default.yaml"))
    );
    // the index still lists every file: the viewer's file tree is built from it
    assert_eq!(data["index"]["files"].as_array().expect("files").len(), 12);
}

#[test]
fn files_all_embeds_every_indexed_file_and_says_so() {
    let demo = &*DEMO;
    let result = bundle(demo, &["-o", "all.html", "--files", "all"]);
    assert_eq!(result.code, 0);
    // --files all embeds the whole index as well: nothing to say about pruning
    assert!(is_match(
        &result.out,
        r"^wrote all\.html \(\d+(\.\d)? KB\): \.explainer/demo\.explainer\.json, 12 files embedded \(all: \d+(\.\d)? KB of source\), index \d+(\.\d)? KB as JSON \(\d+(\.\d)? KB packed\), mode explore$"
    ));
    let data = bundle_of(&read_file(demo, "all.html"));
    let mut indexed: Vec<String> = data["index"]["files"]
        .as_array()
        .expect("files")
        .iter()
        .map(|f| f["path"].as_str().expect("a path").to_string())
        .collect();
    indexed.sort();
    assert_eq!(file_names(&data), indexed);
    assert_eq!(
        data["files"]["src/main.ts"],
        json!(read_file(demo, "src/main.ts"))
    );
}

#[test]
fn files_referenced_is_the_default_the_same_files_as_saying_it() {
    let demo = &*DEMO;
    let explicit = bundle(demo, &["-o", "small.html", "--files", "referenced"]);
    assert_eq!(explicit.code, 0);
    assert!(explicit.out.contains("(referenced:"));
    let data = bundle_of(&read_file(demo, "small.html"));
    assert_eq!(file_names(&data), REFERENCED);
    // not referenced by any anchor, view, ghost or concept
    assert!(data["files"].get("src/config.ts").is_none());
    assert!(data["files"].get("README.md").is_none());
    let all = bundle(demo, &["-o", "all-for-size.html", "--files", "all"]);
    assert_eq!(all.code, 0);
    assert!(read_file(demo, "small.html").len() < read_file(demo, "all-for-size.html").len());
}

/// `xpl apply <name> -` in `dir`.
fn apply(dir: &str, name: &str, patch: &Value) -> Invocation {
    xpl_ts_with(dir, &["apply", name, "-"], Some(&patch.to_string()))
}

/// The files of the page `xpl bundle <name> --draft` writes.
fn files_of(dir: &str, name: &str, out: &str) -> Vec<String> {
    let result = run_in(
        dir,
        &["bundle", name, "-o", out, "--draft", "--root", dir],
        viewer_env(),
    );
    assert_eq!(result.code, 0, "{}", result.err);
    file_names(&bundle_of(&read_file(dir, out)))
}

#[test]
fn referenced_covers_the_nodes_of_graph_views_the_participants_of_sequence_views_and_the_ghosts_one_hop_out(
) {
    let dir = clone_dir(&DEMO);
    assert_eq!(xpl_ts(&dir, &["new", "other"]).code, 0);

    // a graph view of one file and nothing else, no anchors: the file, and what its dashed stubs lead to
    // (the files that call it: main, runner and the test; worker only mentions its types, which a view does
    // not draw by default; nor bus, metrics, config or the docs)
    let patch = json!({
        "views": [{ "id": "view:queue", "type": "graph", "title": "Queue", "include": ["file:src/queue.ts"] }],
    });
    assert_eq!(apply(&dir, "other", &patch).code, 0);
    assert_eq!(
        files_of(&dir, "other", "queue.html"),
        [
            "src/main.ts",
            "src/queue.ts",
            "src/runner.ts",
            "test/retry.test.ts"
        ]
    );

    // a group and a directory in a graph view: their files; a sequence view: its participants, with no anchors
    let patch = json!({
        "nodes": [{ "id": "grp:cfg", "label": "Config", "members": ["file:src/config.ts"] }],
        "views": [
            { "id": "view:queue", "type": "graph", "include": ["dir:config"] },
            {
                "id": "view:groups",
                "type": "graph",
                "title": "Groups",
                "include": ["grp:cfg", "dir:test"],
            },
            {
                "id": "view:flow",
                "type": "sequence",
                "title": "Flow",
                "participants": ["file:src/bus.ts", "file:src/metrics.ts"],
                "steps": [{
                    "id": "flow:1",
                    "from": "file:src/bus.ts",
                    "to": "file:src/metrics.ts",
                    "label": "deliver",
                    "kind": "async",
                }],
            },
        ],
    });
    assert_eq!(apply(&dir, "other", &patch).code, 0);
    let files = files_of(&dir, "other", "groups.html");
    for file in [
        "config/default.yaml", // dir:config
        "src/config.ts",       // grp:cfg
        "test/retry.test.ts",  // dir:test
        "src/bus.ts",          // participants of view:flow
        "src/metrics.ts",
    ] {
        assert!(files.iter().any(|f| f == file), "{file}");
    }
    assert!(!files.iter().any(|f| f == "README.md"));
    assert!(!files.iter().any(|f| f == "package.json"));
}

#[test]
fn embeds_what_a_dashed_stub_shows_when_clicked_and_honours_exclude_files_and_the_stub_policy() {
    let dir = clone_dir(&DEMO);
    assert_eq!(xpl_ts(&dir, &["new", "solo"]).code, 0);
    let apply_view = |view: Value| {
        let mut entry = json!({ "id": "view:solo", "type": "graph", "title": "Solo" });
        for (key, value) in view.as_object().expect("an object") {
            entry[key] = value.clone();
        }
        apply(&dir, "solo", &json!({ "views": [entry] }))
    };
    assert_eq!(
        apply_view(json!({ "include": ["file:src/queue.ts"] })).code,
        0
    );
    assert_eq!(
        files_of(&dir, "solo", "a.html"),
        [
            "src/main.ts",
            "src/queue.ts",
            "src/runner.ts",
            "test/retry.test.ts"
        ]
    );
    // the references of files the view excludes are not shown at its edge, so their files are not needed
    assert_eq!(apply_view(json!({ "excludeFiles": ["test/**"] })).code, 0);
    assert_eq!(
        files_of(&dir, "solo", "b.html"),
        ["src/main.ts", "src/queue.ts", "src/runner.ts"]
    );
    // no stubs, no ghosts: the view shows its own nodes and nothing beyond
    assert_eq!(
        apply_view(json!({ "excludeFiles": null, "stubs": { "mode": "none" } })).code,
        0
    );
    assert_eq!(files_of(&dir, "solo", "c.html"), ["src/queue.ts"]);
}

#[test]
fn prints_the_output_path_as_given_relative_as_typed_absolute_when_absolute() {
    let demo = &*DEMO;
    let relative = bundle(demo, &["-o", "./nested-as-typed.html"]);
    assert!(relative.out.starts_with("wrote ./nested-as-typed.html ("));
    let target = format!("{demo}/abs.html");
    let absolute = bundle(demo, &["-o", &target]);
    assert!(absolute.out.starts_with(&format!("wrote {target} (")));
    assert!(Path::new(&target).exists());
    let json: Value =
        serde_json::from_str(&bundle(demo, &["-o", &target, "--json"]).out).expect("JSON");
    assert_eq!(json["path"], target);
    assert_eq!(json["absolutePath"], target);
    let as_typed: Value =
        serde_json::from_str(&bundle(demo, &["-o", "./j2.html", "--json"]).out).expect("JSON");
    assert_eq!(as_typed["path"], "./j2.html");
    assert_eq!(as_typed["absolutePath"], format!("{demo}/j2.html"));
}

#[test]
fn mode_present_and_tour_set_the_initial_mode_and_tour() {
    let demo = &*DEMO;
    bundle(demo, &["-o", "present.html", "--mode", "present"]);
    let present = bundle_of(&read_file(demo, "present.html"));
    assert_eq!(present["mode"], "present");
    assert!(present.get("tour").is_none());

    let with_tour = bundle(demo, &["-o", "tour.html", "--tour", "intro"]);
    assert_eq!(with_tour.code, 0);
    assert!(with_tour.out.contains("mode present, tour tour:intro"));
    let data = bundle_of(&read_file(demo, "tour.html"));
    assert_eq!(data["mode"], "present");
    assert_eq!(data["tour"], "tour:intro");

    bundle(
        demo,
        &[
            "-o",
            "tour2.html",
            "--tour",
            "tour:intro",
            "--mode",
            "explore",
        ],
    );
    let data = bundle_of(&read_file(demo, "tour2.html"));
    assert_eq!(data["mode"], "explore");
    assert_eq!(data["tour"], "tour:intro");

    let unknown = bundle(demo, &["-o", "x.html", "--tour", "nope"]);
    assert_eq!(unknown.code, 1);
    assert!(unknown.err.contains("no tour \"nope\""));
    assert!(unknown.err.contains("tours: tour:intro"));
    let typo = bundle(demo, &["-o", "x.html", "--tour", "intr"]);
    assert!(typo
        .err
        .contains("no tour \"intr\" in .explainer/demo.explainer.json. Did you mean: tour:intro?"));
    assert!(!exists(demo, "x.html"));
}

#[test]
fn escapes_source_text_so_it_cannot_break_out_of_the_script_element() {
    let dir = clone_dir(&DEMO);
    let hostile = "const a = \"</script><script>alert(1)</script>\"; // <!--  ";
    edit_file(&dir, "src/bus.ts", |text| format!("{text}\n{hostile}\n"));
    let index = reindex(&dir);
    let result = bundle(
        &dir,
        &["-o", "out.html", "--index", &index, "--allow-drift"],
    );
    assert_eq!(result.code, 0, "{}", result.err);
    let html = read_file(&dir, "out.html");
    assert!(!html.contains("<script>alert(1)"));
    assert_eq!(html.matches("</script>").count(), 1);
    assert!(bundle_of(&html)["files"]["src/bus.ts"]
        .as_str()
        .expect("the text")
        .contains(hostile));
}

#[test]
fn resolves_o_against_the_working_directory_not_the_root() {
    let demo = &*DEMO;
    let elsewhere = make_temp_dir();
    let result = run_in(
        &elsewhere,
        &["bundle", "demo", "-o", "here.html", "--root", demo],
        viewer_env(),
    );
    assert_eq!(result.code, 0);
    assert!(result.out.contains("wrote here.html"));
    assert!(exists(&elsewhere, "here.html"));
    assert!(!exists(demo, "here.html"));
}

#[test]
fn json_describes_the_result() {
    let demo = &*DEMO;
    let result = bundle(demo, &["-o", "j.html", "--json"]);
    let json: Value = serde_json::from_str(&result.out).expect("JSON");
    assert_eq!(result.code, 0);
    assert_eq!(json["ok"], true);
    assert_eq!(json["path"], "j.html");
    assert_eq!(json["mode"], "explore");
    assert_eq!(json["files"]["embedded"], 8);
    assert_eq!(json["files"]["choice"], "referenced");
    assert_eq!(json["files"]["indexed"], 12);
    let embedded_bytes = json["files"]["embeddedBytes"].as_i64().expect("a number");
    assert!(embedded_bytes > 1000);
    assert!(json["files"]["indexedBytes"].as_i64().expect("a number") > embedded_bytes);
    assert_eq!(json["bytes"], read_file(demo, "j.html").len());
    assert!(json["index"]["commit"]
        .as_str()
        .expect("a commit")
        .starts_with("wt-"));
}

#[test]
fn re_resolves_the_anchors_code_that_moved_is_highlighted_at_its_new_lines_status_moved_not_a_stale_ok(
) {
    let dir = clone_dir(&DEMO);
    // three lines above onJobCompleted: its text (and hash) is the same, at new lines
    edit_file(&dir, "src/metrics.ts", |text| {
        format!("// one\n// two\n// three\n{text}")
    });
    let index = reindex(&dir);
    let stored = read_json(&dir, ".explainer/demo.explainer.json");
    let before = anchor_of(&stored, "onJobCompleted");
    assert_eq!(before["resolved"]["status"], "ok"); // the cache in the file still says the old lines

    let result = bundle(&dir, &["-o", "moved.html", "--index", &index]);
    assert_eq!(result.err, "");
    assert_eq!(result.code, 0);
    let data = bundle_of(&read_file(&dir, "moved.html"));
    let after = anchor_of(&data["explainer"], "onJobCompleted");
    let symbol = data["index"]["symbols"]
        .as_array()
        .expect("symbols")
        .iter()
        .find(|s| s["id"] == "src/metrics.ts#onJobCompleted")
        .expect("the symbol");
    assert_eq!(after["hash"], symbol["hash"]);
    assert_eq!(after["resolved"]["status"], "moved");
    assert_eq!(
        after["resolved"]["range"]["startLine"],
        symbol["range"]["startLine"]
    );
    assert_eq!(
        after["resolved"]["range"]["startLine"].as_i64(),
        before["resolved"]["range"]["startLine"]
            .as_i64()
            .map(|line| line + 3)
    );
    // nothing is written back
    assert_eq!(read_json(&dir, ".explainer/demo.explainer.json"), stored);
}

#[test]
fn refuses_an_explainer_whose_anchors_drifted_and_allow_drift_writes_it_with_the_drift_on_the_page()
{
    let dir = clone_dir(&DEMO);
    edit_file(&dir, "src/queue.ts", |text| {
        text.replace(
            "const job: Job | undefined = due[0];",
            "const job: Job | undefined = due.at(0);",
        )
    });
    let index = reindex(&dir);

    let refused = bundle(&dir, &["-o", "drift.html", "--index", &index]);
    assert_eq!(refused.code, 1);
    assert!(refused.err.contains(
        ".explainer/demo.explainer.json does not match the code: 1 anchor drifted (its code changed), so the page would point at the wrong code"
    ));
    assert!(refused.err.contains("run `xpl resolve demo --write`"));
    assert!(refused.err.contains("--allow-drift"));
    assert!(!exists(&dir, "drift.html"));

    let allowed = bundle(
        &dir,
        &[
            "-o",
            "drift.html",
            "--index",
            &index,
            "--allow-drift",
            "--json",
        ],
    );
    assert_eq!(allowed.code, 0);
    let json: Value = serde_json::from_str(&allowed.out).expect("JSON");
    assert_eq!(json["anchors"]["drifted"], 1);
    assert_eq!(json["anchors"]["missing"], 0);
    let warnings: Vec<&str> = json["warnings"]
        .as_array()
        .expect("warnings")
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert!(warnings
        .join("\n")
        .contains("1 anchor drifted (its code changed): the page says so"));
    let data = bundle_of(&read_file(&dir, "drift.html"));
    assert_eq!(
        anchor_of(&data["explainer"], "Queue.pop")["resolved"]["status"],
        "drifted"
    );
}

#[test]
fn usage_and_environment_errors() {
    let demo = &*DEMO;
    let no_out = bundle(demo, &[]);
    assert_eq!(no_out.code, 2);
    assert!(no_out.err.contains("missing -o <out.html>"));
    let bad_files = bundle(demo, &["-o", "x.html", "--files", "some"]);
    assert_eq!(bad_files.code, 2);
    let bad_mode = bundle(demo, &["-o", "x.html", "--mode", "loud"]);
    assert_eq!(bad_mode.code, 2);
    let no_explainer = bundle(demo, &["nope", "-o", "x.html"]);
    assert_eq!(no_explainer.code, 2); // two positionals: unexpected argument
    let missing_viewer = run_in(
        demo,
        &["bundle", "demo", "-o", "x.html", "--root", demo],
        vec![(
            "XPL_VIEWER_HTML".to_string(),
            Some("/no/such/viewer.html".to_string()),
        )],
    );
    assert_eq!(missing_viewer.code, 1);
    assert!(missing_viewer
        .err
        .contains("XPL_VIEWER_HTML points to /no/such/viewer.html"));
}

/// `it.skipIf(!viewerEnvBuilt())`: a Rust build carries the page when the viewer was built first.
#[test]
fn uses_the_real_viewer_build_when_it_exists_no_xpl_viewer_html() {
    if xpl_cli::embedded::viewer_html().is_none() {
        return;
    }
    let demo = &*DEMO;
    let result = run_in(
        demo,
        &["bundle", "demo", "-o", "real.html", "--root", demo],
        vec![("XPL_VIEWER_HTML".to_string(), None)],
    );
    assert_eq!(result.code, 0);
    let html = read_file(demo, "real.html");
    assert!(html.len() > STUB_VIEWER_HTML.len() * 10);
    assert_eq!(bundle_of(&html)["explainer"]["title"], "Job runner");
    assert!(html.contains("xpl-data"));
}

// ─── xpl bundle: what the reader would see by mistake ───────────────────────────────────────────

#[test]
fn refuses_unfinished_text_before_writing_ready_html_with_an_explicit_draft_path() {
    let dir = clone_dir(&DEMO);
    let scratch = make_temp_dir_named("xpl-bundle-todo-");
    let patch = format!("{scratch}/todo-patch.json");
    std::fs::write(
        &patch,
        json!({
            "concepts": [{ "id": "concept:todo", "label": "Retries", "summary": "TODO: say what it does" }],
        })
        .to_string(),
    )
    .expect("the patch");
    assert_eq!(xpl_ts(&dir, &["apply", "demo", &patch]).code, 0);
    let out = format!("{scratch}/page.html");
    let r = bundle(&dir, &["-o", &out]);
    assert_eq!(r.code, 1);
    assert!(r.err.contains("todo-left"));
    // One line per finding: the message, then the fix, never glued together.
    assert!(is_match(
        &r.err,
        r"concept:todo, field summary \(todo-left\): [^\n]+; fix: [^\n]+"
    ));
    assert!(!Path::new(&out).exists());
    let draft = bundle(&dir, &["-o", &out, "--draft"]);
    assert_eq!(draft.code, 0);
    let info = &bundle_of(&std::fs::read_to_string(&out).expect("the page"))["exportInfo"];
    assert_eq!(info["status"], "draft");
    assert_eq!(info["report"]["ready"], false);
    assert_eq!(info["report"]["scope"], "workspace");
}
