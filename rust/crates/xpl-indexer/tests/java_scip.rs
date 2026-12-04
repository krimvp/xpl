//! Port of `packages/indexer/test/java-scip.test.ts`: fixtures/java-jobrunner built with the recorded
//! scip-java artifact of `packages/indexer/test/data/java-jobrunner/`.

mod common;

use std::path::Path;
use std::process::Command;
use std::sync::{Arc, OnceLock};

use common::{copy_dir, empty_dir, repo_root, to_json, write_files, TempDir};
use serde_json::{json, Value};
use xpl_core::SymbolIndex;
use xpl_indexer::build::{build_index, BuildIndexOptions, BuildIndexResult};
use xpl_indexer::providers::IndexProvider;
use xpl_indexer::scip::artifact::{scip_artifact_provider, ScipArtifactOptions};

fn data(file: &str) -> std::path::PathBuf {
    repo_root()
        .join("packages/indexer/test/data/java-jobrunner")
        .join(file)
}

fn provider() -> Arc<dyn IndexProvider> {
    let artifact = Command::new("gzip")
        .arg("-dc")
        .arg(data("index.scip.gz"))
        .output()
        .expect("gzip runs")
        .stdout;
    let manifest: Value =
        serde_json::from_str(&std::fs::read_to_string(data("manifest.json")).unwrap()).unwrap();
    Arc::new(
        scip_artifact_provider(ScipArtifactOptions {
            artifact,
            manifest: Some(manifest),
            ..ScipArtifactOptions::default()
        })
        .expect("the artifact provider"),
    )
}

fn path(file: &str) -> String {
    format!("src/main/java/jobrunner/{file}.java")
}

fn id(file: &str, symbol: &str) -> String {
    format!("{}#{symbol}", path(file))
}

/// `buildIndex({ root, precise, providers })` that must succeed.
fn build(
    root: &str,
    precise: &str,
    providers: Option<Vec<Arc<dyn IndexProvider>>>,
) -> BuildIndexResult {
    build_index(BuildIndexOptions {
        precise: Some(precise),
        providers,
        ..BuildIndexOptions::new(root)
    })
    .expect("the build succeeds")
}

/// The `beforeAll`: a copy of the fixture, and its index with the artifact.
fn fixture() -> &'static (TempDir, SymbolIndex) {
    static BUILT: OnceLock<(TempDir, SymbolIndex)> = OnceLock::new();
    BUILT.get_or_init(|| {
        let root = empty_dir();
        copy_dir(
            &repo_root().join("fixtures/java-jobrunner"),
            Path::new(root.path()),
            &|_| false,
        );
        let built = build(root.path(), "require", Some(vec![provider()]));
        assert_eq!(built.warnings, Vec::<String>::new());
        (root, built.index)
    })
}

fn index() -> &'static SymbolIndex {
    &fixture().1
}

fn artifact_report(index: &SymbolIndex) -> Value {
    to_json(index)["analysis"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["provider"] == "scip-artifact")
        .unwrap()
        .clone()
}

#[test]
fn imports_the_recorded_scip_java_overloads_both_nested_class_forms_and_annotation_inclusive_ranges(
) {
    let selected = [
        id("Handler", "Handler"),
        id("Handler", "Handler.handle"),
        id("Queue", "Queue.Job"),
        id("Queue", "Queue.push"),
        id("Queue", "Queue.push~2"),
        id("Runner", "Runner.Stats"),
        id("Worker", "Worker.run"),
    ];
    let rows: Vec<Value> = index()
        .symbols
        .iter()
        .filter(|s| selected.contains(&s.id))
        .map(|s| json!([s.id, s.kind, s.parent, s.range]))
        .collect();
    assert_eq!(
        Value::Array(rows),
        json!([
            [id("Handler", "Handler"), "interface", null, { "startLine": 3, "endLine": 6 }],
            [
                id("Handler", "Handler.handle"),
                "method",
                id("Handler", "Handler"),
                { "startLine": 5, "endLine": 5 },
            ],
            [id("Queue", "Queue.Job"), "class", id("Queue", "Queue"), { "startLine": 10, "endLine": 25 }],
            [id("Queue", "Queue.push"), "method", id("Queue", "Queue"), { "startLine": 37, "endLine": 37 }],
            [id("Queue", "Queue.push~2"), "method", id("Queue", "Queue"), { "startLine": 38, "endLine": 43 }],
            [id("Runner", "Runner.Stats"), "class", id("Runner", "Runner"), { "startLine": 8, "endLine": 15 }],
            [id("Worker", "Worker.run"), "method", id("Worker", "Worker"), { "startLine": 20, "endLine": 42 }],
        ])
    );
    let languages: Vec<Value> = index()
        .files
        .iter()
        .filter(|f| f.path.ends_with(".java"))
        .map(|f| to_json(&f.language))
        .collect();
    assert_eq!(languages, vec![json!("java"); 13]);
}

#[test]
fn keeps_precise_artifact_type_mentions_beside_heuristic_java_inheritance_and_calls() {
    let site = |start_col: i64, end_col: i64| json!({ "startLine": 3, "startCol": start_col, "endLine": 3, "endCol": end_col });
    let echo: Vec<Value> = index()
        .refs
        .iter()
        .filter(|r| r.from == id("EchoHandler", "EchoHandler"))
        .map(|r| json!([r.to, r.kind, r.resolution, r.site]))
        .collect();
    assert_eq!(
        Value::Array(echo),
        json!([
            [
                id("BaseHandler", "BaseHandler"),
                "extends",
                "heuristic",
                site(40, 50)
            ],
            [
                id("BaseHandler", "BaseHandler"),
                "type-ref",
                "precise",
                site(40, 50)
            ],
            [
                id("Handler", "Handler"),
                "implements",
                "heuristic",
                site(63, 69)
            ],
            [
                id("Handler", "Handler"),
                "type-ref",
                "precise",
                site(63, 69)
            ],
        ])
    );
    let dispatch: Vec<Value> = index()
        .refs
        .iter()
        .filter(|r| {
            r.from == id("Runner", "Runner.dispatch")
                && (r.site.start_line == 44 || r.site.start_line == 51)
                && (r.to.ends_with(".pop") || r.to.ends_with(".run"))
        })
        .map(|r| json!([r.to, r.kind, r.resolution]))
        .collect();
    assert_eq!(
        Value::Array(dispatch),
        json!([
            [id("Queue", "Queue.pop"), "call", "heuristic"],
            [id("Worker", "Worker.run"), "call", "heuristic"],
        ])
    );
    let report = artifact_report(index());
    let relationships: Vec<Value> = report["results"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|r| {
            let caps = r["capabilities"].as_array().unwrap();
            ["call", "extends", "implements"]
                .iter()
                .any(|c| caps.contains(&json!(c)))
        })
        .map(|r| json!([r["capabilities"], r["status"], r["analyzedFiles"]]))
        .collect();
    assert_eq!(
        Value::Array(relationships),
        json!([
            [["call"], "unsupported", []],
            [["extends"], "unsupported", []],
            [["implements"], "unsupported", []],
        ])
    );
    let prefix = "scip-java maven maven/dev.xpl.fixture/java-jobrunner 1.0.0 jobrunner/";
    let diagnostics = report["diagnostics"].as_array().unwrap();
    for expected in [
        format!("{}:44:35: {prefix}Queue#pop().: occurrence classification unavailable (calls are not encoded in SCIP roles)", path("Runner")),
        format!("{}:51:33: {prefix}Worker#run().: occurrence classification unavailable (calls are not encoded in SCIP roles)", path("Runner")),
        format!("{}:17:79: {prefix}Metrics#onJobCompleted().: occurrence classification unavailable (calls are not encoded in SCIP roles)", path("Metrics")),
        format!("{}: SymbolInformation relationships omitted; implementation/override direction and class inheritance are not established by these flags", path("EchoHandler")),
    ] {
        assert!(diagnostics.contains(&json!(expected)), "{expected}");
    }
}

#[test]
fn keeps_the_syntax_record_without_inventing_unsupported_artifact_accessors() {
    let report = artifact_report(index());
    let dead: Vec<Value> = index()
        .symbols
        .iter()
        .filter(|s| s.id.starts_with(&id("Queue", "Queue.DeadJob")))
        .map(|s| json!([s.path, s.kind, s.range]))
        .collect();
    assert_eq!(
        Value::Array(dead),
        json!([["Queue.DeadJob", "class", { "startLine": 27, "endLine": 27 }]])
    );
    let unresolved: Vec<&Value> = report["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|d| {
            d.as_str()
                .unwrap()
                .contains("Queue#DeadJob#job().: external, omitted or unresolved target")
        })
        .collect();
    assert_eq!(
        unresolved,
        [&json!("src/test/java/jobrunner/RetryTest.java:38:40: scip-java maven maven/dev.xpl.fixture/java-jobrunner 1.0.0 jobrunner/Queue#DeadJob#job().: external, omitted or unresolved target")]
    );
}

#[test]
fn leaves_an_uncompiled_java_file_at_file_anchors_and_reports_incomplete_artifact_coverage() {
    let incomplete_root = empty_dir();
    copy_dir(
        Path::new(fixture().0.path()),
        Path::new(incomplete_root.path()),
        &|_| false,
    );
    write_files(
        incomplete_root.path(),
        &[(
            "src/main/java/jobrunner/Uncompiled.java",
            "class Uncompiled {}\n",
        )],
    );
    let incomplete = build(incomplete_root.path(), "require", Some(vec![provider()])).index;
    let file = incomplete
        .files
        .iter()
        .find(|f| f.path.ends_with("Uncompiled.java"))
        .unwrap();
    common::assert_match(&to_json(file), json!({ "language": "java", "lines": 2 }));
    let uncompiled = |index: &SymbolIndex| -> Vec<String> {
        index
            .symbols
            .iter()
            .filter(|s| s.file.ends_with("Uncompiled.java"))
            .map(|s| s.path.clone())
            .collect()
    };
    assert_eq!(uncompiled(&incomplete), ["Uncompiled"]);
    let report = artifact_report(&incomplete);
    let ranges = report["results"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| {
            r["capabilities"]
                .as_array()
                .unwrap()
                .contains(&json!("declarationRanges"))
        })
        .unwrap();
    assert_eq!(ranges["status"], "partial");
    assert_eq!(ranges["analyzedFiles"].as_array().unwrap().len(), 13);
    assert!(ranges["limitations"].as_array().unwrap().contains(&json!(
        "Some source files are absent, stale or have unknown positions."
    )));
    let fallback = build(incomplete_root.path(), "off", None).index;
    assert_eq!(
        fallback
            .files
            .iter()
            .filter(|f| f.path.ends_with(".java"))
            .count(),
        14
    );
    assert_eq!(uncompiled(&fallback), ["Uncompiled"]);
}
