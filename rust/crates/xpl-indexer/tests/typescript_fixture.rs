//! Port of `packages/indexer/test/fixture.test.ts`.
//!
//! Integration test on the TS job-runner fixture (fixtures/ts-jobrunner), which reproduces the worked example
//! of docs/handoff.md exactly (ARCHITECTURE.md §8).

mod common;

use common::Fixture;
use serde_json::json;
use xpl_core::{IndexedSymbol, Range, SymbolKind};

fn index() -> &'static Fixture {
    common::fixture("ts-jobrunner")
}

fn sym(id: &str) -> Option<&'static IndexedSymbol> {
    index().sym(id)
}

fn refs_from(from: &str, to: &str, kind: &str) -> Vec<&'static xpl_core::Reference> {
    index().refs_from(from, to, kind)
}

// ─── ts-jobrunner: files and symbols ───

#[test]
fn indexes_the_repository_without_warnings() {
    assert!(index().warnings.is_empty(), "{:?}", index().warnings);
    let paths: Vec<&str> = index().files.iter().map(|f| f.path.as_str()).collect();
    for expected in [
        "src/runner.ts",
        "src/queue.ts",
        "src/worker.ts",
        "src/metrics.ts",
        "src/bus.ts",
        "src/config.ts",
        "src/main.ts",
        "config/default.yaml",
        "test/retry.test.ts",
    ] {
        assert!(paths.contains(&expected), "{expected}");
    }
    let mut sorted = paths.clone();
    sorted.sort();
    assert_eq!(paths, sorted);
    assert!(paths
        .iter()
        .all(|p| !p.starts_with(".explainer/") && !p.contains("node_modules")));
}

#[test]
fn runner_dispatch_spans_lines_42_88_the_handoff_example() {
    let dispatch = sym("src/runner.ts#Runner.dispatch").expect("defined");
    assert_eq!(dispatch.kind, SymbolKind::Method);
    assert_eq!(dispatch.range, Range::lines(42, 88));
    assert_eq!(dispatch.parent.as_deref(), Some("src/runner.ts#Runner"));
    assert_eq!(dispatch.file, "src/runner.ts");
    assert_eq!(dispatch.path, "Runner.dispatch");
}

#[test]
fn has_the_symbols_the_explainer_anchors_to() {
    for id in [
        "src/queue.ts#Queue.requeue",
        "src/queue.ts#Queue.pop",
        "src/worker.ts#Worker.run",
        "src/worker.ts#WorkerPool.lease",
        "src/metrics.ts#onJobCompleted",
        "src/runner.ts#Runner",
        "src/runner.ts#backoffDelay",
        "src/bus.ts#EventBus.emit",
    ] {
        assert!(sym(id).is_some(), "{id}");
    }
    assert_eq!(sym("src/queue.ts#Queue").unwrap().kind, SymbolKind::Class);
    assert_eq!(sym("src/queue.ts#Job").unwrap().kind, SymbolKind::Interface);
    assert_eq!(
        sym("src/metrics.ts#onJobCompleted").unwrap().kind,
        SymbolKind::Function
    );
    assert_eq!(
        sym("src/worker.ts#RunResult").unwrap().kind,
        SymbolKind::Type
    );
}

#[test]
fn config_default_yaml_retry_spans_lines_13_16_with_its_child_keys() {
    let retry = sym("config/default.yaml#retry").unwrap();
    assert_eq!(retry.kind, SymbolKind::Key);
    assert_eq!(retry.range, Range::lines(13, 16));
    let children: Vec<&IndexedSymbol> = index()
        .symbols
        .iter()
        .filter(|s| s.parent.as_deref() == Some(retry.id.as_str()))
        .collect();
    assert_eq!(
        children.iter().map(|s| s.path.as_str()).collect::<Vec<_>>(),
        ["retry.maxRetries", "retry.baseDelayMs", "retry.maxDelayMs"]
    );
    assert_eq!(
        children
            .iter()
            .map(|s| s.range.start_line)
            .collect::<Vec<_>>(),
        [14, 15, 16]
    );
}

// ─── ts-jobrunner: references from Runner.dispatch ───

const DISPATCH: &str = "src/runner.ts#Runner.dispatch";

#[test]
fn this_queue_pop_to_queue_pop_site_line_46() {
    let refs = refs_from(DISPATCH, "src/queue.ts#Queue.pop", "call");
    assert_eq!(refs.len(), 1);
    assert_eq!(refs[0].site.start_line, 46);
    assert_eq!(refs[0].site.end_line, 46);
    assert_eq!(refs[0].resolution.as_str(), "heuristic");
}

#[test]
fn worker_run_to_worker_run_through_const_worker_await_this_pool_lease_site_lines_60_61() {
    let refs = refs_from(DISPATCH, "src/worker.ts#Worker.run", "call");
    assert_eq!(refs.len(), 1);
    assert_eq!(refs[0].site.start_line, 60);
    assert_eq!(refs[0].site.end_line, 61);
    // the lease() call itself resolves through the field type WorkerPool
    assert_eq!(
        refs_from(DISPATCH, "src/worker.ts#WorkerPool.lease", "call").len(),
        1
    );
}

#[test]
fn this_queue_requeue_to_queue_requeue_site_lines_76_78() {
    let refs = refs_from(DISPATCH, "src/queue.ts#Queue.requeue", "call");
    assert_eq!(refs.len(), 1);
    assert_eq!(refs[0].site.start_line, 76);
    assert_eq!(refs[0].site.end_line, 78);
}

#[test]
fn also_finds_the_other_calls_of_the_loop() {
    for to in [
        "src/queue.ts#Queue.ack",
        "src/queue.ts#Queue.deadLetter",
        "src/worker.ts#WorkerPool.release",
        "src/runner.ts#Runner.log",
        "src/runner.ts#RunnerStats.record",
        "src/runner.ts#backoffDelay",
    ] {
        assert!(!refs_from(DISPATCH, to, "call").is_empty(), "{to}");
    }
}

// ─── ts-jobrunner: what the static index cannot see ───

#[test]
fn there_is_no_reference_from_worker_ts_to_metrics_ts_the_event_bus_hides_it() {
    let worker: Vec<_> = index()
        .refs
        .iter()
        .filter(|r| r.from.starts_with("src/worker.ts#"))
        .collect();
    assert!(!worker.is_empty());
    assert!(!worker.iter().any(|r| r.to.starts_with("src/metrics.ts#")));
    // the emit call is visible up to the bus
    assert_eq!(
        refs_from(
            "src/worker.ts#Worker.run",
            "src/bus.ts#EventBus.emit",
            "call"
        )
        .len(),
        1
    );
    // and metrics registers its handler on the bus from the other side
    assert_eq!(
        refs_from(
            "src/metrics.ts#registerMetrics",
            "src/bus.ts#EventBus.on",
            "call"
        )
        .len(),
        1
    );
    assert_eq!(
        refs_from(
            "src/metrics.ts#registerMetrics",
            "src/metrics.ts#onJobCompleted",
            "call"
        )
        .len(),
        1
    );
}

#[test]
fn nothing_calls_on_job_completed_from_outside_metrics_ts() {
    assert!(
        !index()
            .refs
            .iter()
            .any(|r| r.to == "src/metrics.ts#onJobCompleted"
                && !r.from.starts_with("src/metrics.ts#"))
    );
}

// ─── ts-jobrunner: imports, heritage and the test file ───

#[test]
fn import_refs_go_from_the_module_scope_to_the_imported_symbols() {
    for to in [
        "src/runner.ts#Runner",
        "src/queue.ts#Queue",
        "src/worker.ts#WorkerPool",
    ] {
        assert_eq!(refs_from("src/main.ts#", to, "import").len(), 1, "{to}");
    }
}

#[test]
fn import_type_is_a_type_reference_not_an_import_runner_ts_only_depends_on_queue_ts_and_worker_ts_at_compile_time(
) {
    for to in [
        "src/queue.ts#Queue",
        "src/queue.ts#Job",
        "src/worker.ts#WorkerPool",
    ] {
        assert_eq!(refs_from("src/runner.ts#", to, "type-ref").len(), 1, "{to}");
        assert_eq!(refs_from("src/runner.ts#", to, "import").len(), 0, "{to}");
    }
    assert!(!index()
        .refs
        .iter()
        .any(|r| r.kind.as_str() == "import" && r.from == "src/runner.ts#"));
}

#[test]
fn the_tests_recording_queue_extends_queue_and_calls_super_requeue() {
    assert_eq!(
        refs_from(
            "test/retry.test.ts#RecordingQueue",
            "src/queue.ts#Queue",
            "extends"
        )
        .len(),
        1
    );
    assert_eq!(
        refs_from(
            "test/retry.test.ts#RecordingQueue.requeue",
            "src/queue.ts#Queue.requeue",
            "call"
        )
        .len(),
        1
    );
}

#[test]
fn the_demo_wires_everything_main_constructs_and_calls_the_pieces() {
    for to in [
        "src/queue.ts#Queue",
        "src/runner.ts#Runner",
        "src/worker.ts#Worker",
        "src/worker.ts#WorkerPool",
        "src/bus.ts#EventBus",
        "src/queue.ts#Queue.push",
        "src/runner.ts#Runner.start",
        "src/runner.ts#Runner.stop",
    ] {
        assert!(
            !refs_from("src/main.ts#main", to, "call").is_empty(),
            "{to}"
        );
    }
}

fixture_invariants!("ts-jobrunner");

// ─── ts-jobrunner: languages ───

#[test]
fn summarises_languages() {
    let languages = common::to_json(&index().languages);
    common::assert_match(&languages["typescript"], json!({ "refs": "heuristic" }));
    common::assert_match(&languages["yaml"], json!({ "files": 1, "refs": "none" }));
    assert!(languages["typescript"]["files"].as_i64().unwrap() >= 8);
    assert!(index().tool.contains("tree-sitter-typescript@"));
}
