//! Port of `packages/indexer/test/python-fixture.test.ts`.
//!
//! Integration test on the Python job-runner fixture (fixtures/py-jobrunner): the same design as the TS fixture
//! of the handoff example, written idiomatically in Python (ARCHITECTURE.md §8).

mod common;

use std::collections::BTreeMap;

use common::Fixture;
use serde_json::json;
use xpl_core::{IndexedSymbol, Reference};

fn index() -> &'static Fixture {
    common::fixture("py-jobrunner")
}

/// The symbols of the index's Python files, in index order.
fn symbols() -> Vec<IndexedSymbol> {
    index()
        .symbols
        .iter()
        .filter(|s| s.file.ends_with(".py"))
        .cloned()
        .collect()
}

fn refs_from(from: &str, to: &str, kind: &str) -> Vec<&'static Reference> {
    index().refs_from(from, to, kind)
}

fn count<T>(items: &[T], key: impl Fn(&T) -> String) -> BTreeMap<String, usize> {
    let mut out = BTreeMap::new();
    for symbol in items {
        *out.entry(key(symbol)).or_insert(0) += 1;
    }
    out
}

fn counts(pairs: &[(&str, usize)]) -> BTreeMap<String, usize> {
    pairs.iter().map(|(key, n)| (key.to_string(), *n)).collect()
}

// ─── py-jobrunner: files and symbols ────────────────────────────────────────────────────────────

#[test]
fn runner_dispatch_spans_lines_61_96() {
    let symbols = symbols();
    let dispatch = symbols
        .iter()
        .find(|s| s.id == "jobrunner/runner.py#Runner.dispatch")
        .unwrap();
    assert_eq!(dispatch.kind.as_str(), "method");
    assert_eq!(
        (dispatch.range.start_line, dispatch.range.end_line),
        (61, 96)
    );
    assert_eq!(
        dispatch.parent.as_deref(),
        Some("jobrunner/runner.py#Runner")
    );
    assert_eq!(dispatch.path, "Runner.dispatch");
}

#[test]
fn has_the_symbols_the_explainer_anchors_to_with_their_exact_ranges() {
    let symbols = symbols();
    let expected: [(&str, &str, i64, i64); 21] = [
        ("jobrunner/queue.py#Queue", "class", 32, 90),
        ("jobrunner/queue.py#Queue.pop", "method", 58, 70),
        ("jobrunner/queue.py#Queue.requeue", "method", 72, 79),
        ("jobrunner/queue.py#Queue.dead_letter", "method", 86, 90),
        ("jobrunner/queue.py#Queue.size", "method", 44, 47), // starts at its @property decorator
        ("jobrunner/queue.py#Job", "class", 10, 20),         // starts at @dataclass
        ("jobrunner/queue.py#Job.priority", "variable", 17, 17),
        ("jobrunner/worker.py#Worker", "class", 34, 64),
        ("jobrunner/worker.py#Worker.run", "method", 41, 64),
        ("jobrunner/worker.py#WorkerPool.lease", "method", 79, 82),
        ("jobrunner/worker.py#Handler", "variable", 16, 16),
        ("jobrunner/runner.py#Runner", "class", 35, 99),
        ("jobrunner/runner.py#backoff_delay", "function", 17, 19),
        (
            "jobrunner/runner.py#RunnerStats.dead_lettered",
            "variable",
            27,
            27,
        ),
        ("jobrunner/bus.py#EventBus.emit", "method", 35, 41),
        ("jobrunner/metrics.py#on_job_completed", "function", 18, 22),
        ("jobrunner/metrics.py#register_metrics", "function", 25, 27),
        (
            "jobrunner/config.py#RunnerConfig.from_config",
            "method",
            61,
            64,
        ), // @classmethod
        ("jobrunner/config.py#load_config.text", "function", 113, 114), // nested def
        (
            "jobrunner/__main__.py#demo_handlers.flaky",
            "function",
            27,
            32,
        ),
        (
            "tests/test_retry.py#RecordingQueue.requeue",
            "method",
            28,
            30,
        ),
    ];
    for (id, kind, start, end) in expected {
        let symbol = symbols
            .iter()
            .find(|s| s.id == id)
            .unwrap_or_else(|| panic!("{id}"));
        assert_eq!(
            (
                symbol.kind.as_str(),
                symbol.range.start_line,
                symbol.range.end_line
            ),
            (kind, start, end),
            "{id}"
        );
    }
}

#[test]
fn the_main_guard_block_of_main_py_has_no_symbols() {
    let symbols = symbols();
    let main: Vec<&str> = symbols
        .iter()
        .filter(|s| s.file == "jobrunner/__main__.py")
        .map(|s| s.path.as_str())
        .collect();
    assert_eq!(
        main,
        [
            "DEFAULT_CONFIG",
            "demo_handlers",
            "demo_handlers.echo",
            "demo_handlers.flaky",
            "demo_handlers.broken",
            "run",
            "main",
        ]
    );
}

#[test]
fn counts_of_symbols_by_kind_and_file_a_regression_net_for_the_pack() {
    let py = symbols();
    assert_eq!(
        count(&py, |s| s.kind.to_string()),
        counts(&[
            ("variable", 76),
            ("function", 19),
            ("class", 23),
            ("method", 32)
        ])
    );
    assert_eq!(
        count(&py, |s| s.file.clone()),
        counts(&[
            ("jobrunner/__init__.py", 1),
            ("jobrunner/__main__.py", 7),
            ("jobrunner/bus.py", 11),
            ("jobrunner/config.py", 36),
            ("jobrunner/metrics.py", 8),
            ("jobrunner/queue.py", 26),
            ("jobrunner/runner.py", 20),
            ("jobrunner/worker.py", 22),
            ("tests/test_retry.py", 19),
        ])
    );
}

#[test]
fn indexes_the_repository_without_warnings() {
    assert!(index().warnings.is_empty(), "{:?}", index().warnings);
    let paths: Vec<&str> = index().files.iter().map(|f| f.path.as_str()).collect();
    for expected in [
        "jobrunner/__init__.py",
        "jobrunner/__main__.py",
        "jobrunner/bus.py",
        "jobrunner/config.py",
        "jobrunner/metrics.py",
        "jobrunner/queue.py",
        "jobrunner/runner.py",
        "jobrunner/worker.py",
        "tests/test_retry.py",
        "config/default.yaml",
    ] {
        assert!(paths.contains(&expected), "{expected}");
    }
    let mut sorted = paths.clone();
    sorted.sort();
    assert_eq!(paths, sorted);
    let python = &common::to_json(&index().languages)["python"];
    common::assert_match(
        python,
        json!({ "files": 9, "symbols": 150, "refs": "heuristic" }),
    );
    assert!(python["tool"]
        .as_str()
        .unwrap()
        .contains("tree-sitter-python@"));
}

#[test]
fn config_default_yaml_retry_spans_lines_13_16_the_retry_policy_the_runner_reads() {
    let retry = index().sym("config/default.yaml#retry").unwrap();
    assert_eq!(retry.kind.as_str(), "key");
    assert_eq!((retry.range.start_line, retry.range.end_line), (13, 16));
}

// ─── py-jobrunner: references from Runner.dispatch ───

const DISPATCH: &str = "jobrunner/runner.py#Runner.dispatch";

fn lines(refs: &[&Reference]) -> Vec<(i64, i64)> {
    refs.iter()
        .map(|r| (r.site.start_line, r.site.end_line))
        .collect()
}

#[test]
fn self_queue_pop_to_queue_pop_site_line_65() {
    let refs = refs_from(DISPATCH, "jobrunner/queue.py#Queue.pop", "call");
    assert_eq!(lines(&refs), [(65, 65)]);
    assert_eq!(refs[0].resolution.as_str(), "heuristic");
}

#[test]
fn worker_run_to_worker_run_through_worker_await_self_pool_lease_site_line_77() {
    let refs = refs_from(DISPATCH, "jobrunner/worker.py#Worker.run", "call");
    assert_eq!(lines(&refs), [(77, 77)]);
    // the lease() call itself resolves through the annotated field `_pool: WorkerPool`
    let lease = refs_from(DISPATCH, "jobrunner/worker.py#WorkerPool.lease", "call");
    assert_eq!(
        lease.iter().map(|r| r.site.start_line).collect::<Vec<_>>(),
        [71]
    );
    // and so does the options object built on the same line
    assert_eq!(
        refs_from(DISPATCH, "jobrunner/worker.py#RunOptions", "call").len(),
        1
    );
}

#[test]
fn self_queue_requeue_to_queue_requeue_line_90_and_dead_letter_line_92_inside_the_retry_block_86_94(
) {
    let requeue = refs_from(DISPATCH, "jobrunner/queue.py#Queue.requeue", "call");
    assert_eq!(lines(&requeue), [(90, 90)]);
    let dead_letter = refs_from(DISPATCH, "jobrunner/queue.py#Queue.dead_letter", "call");
    assert_eq!(lines(&dead_letter), [(92, 92)]);
    for r in requeue.iter().chain(&dead_letter) {
        assert!(r.site.start_line >= 86);
        assert!(r.site.end_line <= 94);
    }
}

#[test]
fn also_finds_the_other_calls_of_the_loop_and_the_counter_it_writes() {
    let expected: [(&str, &str, &[i64]); 6] = [
        ("jobrunner/queue.py#Queue.ack", "call", &[83]),
        ("jobrunner/worker.py#WorkerPool.release", "call", &[79]),
        ("jobrunner/runner.py#Runner._log", "call", &[74, 94, 96]),
        ("jobrunner/runner.py#RunnerStats.record", "call", &[80]),
        ("jobrunner/runner.py#backoff_delay", "call", &[89]),
        (
            "jobrunner/runner.py#RunnerStats.dead_lettered",
            "write",
            &[93],
        ),
    ];
    for (to, kind, want) in expected {
        assert_eq!(
            refs_from(DISPATCH, to, kind)
                .iter()
                .map(|r| r.site.start_line)
                .collect::<Vec<_>>(),
            want,
            "{to}"
        );
    }
}

#[test]
fn references_nothing_else_the_whole_of_dispatch_is_these_38_references_13_calls_24_reads_1_write()
{
    let from: Vec<&Reference> = index().refs.iter().filter(|r| r.from == DISPATCH).collect();
    assert_eq!(
        count(&from, |r| r.kind.as_str().to_string()),
        counts(&[("call", 13), ("read", 24), ("write", 1)])
    );
    assert_eq!(from.len(), 38);
}

#[test]
fn reads_the_fields_of_the_job_the_result_and_the_configuration_and_the_runners_own_fields_init_sets(
) {
    let mut reads: Vec<&str> = index()
        .refs
        .iter()
        .filter(|r| r.from == DISPATCH && r.kind.as_str() == "read")
        .map(|r| &r.to[r.to.find('#').unwrap() + 1..])
        .collect();
    reads.sort();
    assert_eq!(
        reads,
        [
            "Job.attempts",
            "Job.attempts",
            "Job.id",
            "Job.id",
            "RetryConfig.max_retries",
            "RunResult.error",
            "RunResult.ok",
            "Runner._config",
            "Runner._config",
            "Runner._config",
            "Runner._config",
            "Runner._pool",
            "Runner._pool",
            "Runner._queue",
            "Runner._queue",
            "Runner._queue",
            "Runner._queue",
            "Runner._running",
            "Runner.stats",
            "Runner.stats",
            "RunnerConfig.idle_delay_ms",
            "RunnerConfig.retry",
            "RunnerConfig.retry",
            "RunnerConfig.timeout_ms",
        ]
    );
}

// ─── py-jobrunner: what the static index cannot see ───

#[test]
fn there_is_no_reference_from_worker_py_to_metrics_py_the_event_bus_hides_it() {
    let worker: Vec<&Reference> = index()
        .refs
        .iter()
        .filter(|r| r.from.starts_with("jobrunner/worker.py#"))
        .collect();
    assert!(!worker.is_empty());
    assert!(!worker
        .iter()
        .any(|r| r.to.starts_with("jobrunner/metrics.py#")));
    // the emit call is visible up to the bus
    let emit = refs_from(
        "jobrunner/worker.py#Worker.run",
        "jobrunner/bus.py#EventBus.emit",
        "call",
    );
    assert_eq!(
        emit.iter().map(|r| r.site.start_line).collect::<Vec<_>>(),
        [63]
    );
    // and metrics registers its handler on the bus from the other side
    assert_eq!(
        refs_from(
            "jobrunner/metrics.py#register_metrics",
            "jobrunner/bus.py#EventBus.on",
            "call"
        )
        .len(),
        1
    );
    // the call inside the lambda
    assert_eq!(
        refs_from(
            "jobrunner/metrics.py#register_metrics",
            "jobrunner/metrics.py#on_job_completed",
            "call"
        )
        .len(),
        1
    );
}

#[test]
fn nothing_calls_on_job_completed_from_outside_metrics_py() {
    assert!(!index()
        .refs
        .iter()
        .any(|r| r.to == "jobrunner/metrics.py#on_job_completed"
            && !r.from.starts_with("jobrunner/metrics.py#")));
}

// ─── py-jobrunner: imports, heritage, the demo and the tests ───

#[test]
fn import_refs_go_from_the_module_scope_to_the_imported_symbols_relative_imports_resolved() {
    for (from, to) in [
        ("jobrunner/runner.py#", "jobrunner/queue.py#Queue"),
        ("jobrunner/runner.py#", "jobrunner/worker.py#WorkerPool"),
        ("jobrunner/runner.py#", "jobrunner/config.py#RetryConfig"),
        ("jobrunner/__main__.py#", "jobrunner/runner.py#Runner"),
        // the package re-exports, and imports from the package's absolute dotted name work too
        ("jobrunner/__init__.py#", "jobrunner/queue.py#Queue"),
        ("tests/test_retry.py#", "jobrunner/runner.py#backoff_delay"),
    ] {
        assert_eq!(refs_from(from, to, "import").len(), 1, "{from} -> {to}");
    }
    // only the six in-repo names are imported references; asyncio, time, collections, dataclasses are not
    assert_eq!(
        index()
            .refs
            .iter()
            .filter(|r| r.from == "jobrunner/runner.py#" && r.kind.as_str() == "import")
            .count(),
        6
    );
}

#[test]
fn the_tests_recording_queue_extends_queue_and_calls_super_requeue_and_super_init() {
    for (from, to, kind) in [
        (
            "tests/test_retry.py#RecordingQueue",
            "jobrunner/queue.py#Queue",
            "extends",
        ),
        (
            "tests/test_retry.py#RecordingQueue.requeue",
            "jobrunner/queue.py#Queue.requeue",
            "call",
        ),
        (
            "tests/test_retry.py#RecordingQueue.__init__",
            "jobrunner/queue.py#Queue.__init__",
            "call",
        ),
    ] {
        assert_eq!(refs_from(from, to, kind).len(), 1, "{from} -> {to}");
    }
}

#[test]
fn the_demo_wires_everything_run_constructs_and_calls_the_pieces_the_main_guard_calls_main_from_module_scope(
) {
    for to in [
        "jobrunner/queue.py#Queue",
        "jobrunner/runner.py#Runner",
        "jobrunner/worker.py#Worker",
        "jobrunner/worker.py#WorkerPool",
        "jobrunner/bus.py#EventBus",
        "jobrunner/queue.py#Queue.push",
        "jobrunner/runner.py#Runner.start",
        "jobrunner/runner.py#Runner.stop",
        "jobrunner/config.py#RunnerConfig.from_config",
        "jobrunner/config.py#load_config",
    ] {
        assert!(
            !refs_from("jobrunner/__main__.py#run", to, "call").is_empty(),
            "{to}"
        );
    }
    assert_eq!(
        refs_from(
            "jobrunner/__main__.py#",
            "jobrunner/__main__.py#main",
            "call"
        )
        .len(),
        1
    );
}

#[test]
fn annotations_become_type_references_dataclass_fields_included() {
    assert_eq!(
        refs_from(
            "jobrunner/queue.py#Queue.pop",
            "jobrunner/queue.py#Job",
            "type-ref"
        )
        .iter()
        .map(|r| r.site.start_line)
        .collect::<Vec<_>>(),
        [58]
    );
    assert_eq!(
        refs_from(
            "jobrunner/config.py#Config.retry",
            "jobrunner/config.py#RetryConfig",
            "type-ref"
        )
        .len(),
        1
    );
    assert_eq!(
        refs_from(
            "jobrunner/queue.py#DeadJob.job",
            "jobrunner/queue.py#Job",
            "type-ref"
        )
        .len(),
        1
    );
}

#[test]
fn counts_of_references_by_kind_a_regression_net_for_the_pack() {
    assert_eq!(
        count(&index().refs, |r| r.kind.as_str().to_string()),
        counts(&[
            ("import", 44),
            ("type-ref", 52), // two classes used as values: type references, as in precise mode
            ("call", 94),     // `queue.size` reads a property: a call of its getter
            ("write", 11),    // `self.x = ...` outside `__init__` writes the field `__init__` set
            ("extends", 1),
            ("read", 122), // includes the callback passed to the event bus
        ])
    );
}

fixture_invariants!("py-jobrunner");
