//! Port of `packages/indexer/test/go-fixture.test.ts`.
//!
//! Integration test on the Go job-runner fixture (fixtures/go-jobrunner): the same design as the TS fixture,
//! written the way Go is written (packages under internal/, implicit interfaces, an event bus).
//!
//! Line numbers are pinned by the fixture (its README says so); `nl -ba` the files to check them.

mod common;

use std::collections::BTreeMap;

use common::Fixture;
use serde_json::json;

const RUNNER: &str = "internal/runner/runner.go";
const QUEUE: &str = "internal/queue/queue.go";
const DEAD: &str = "internal/queue/deadletter.go";
const WORKER: &str = "internal/worker/worker.go";
const POOL: &str = "internal/worker/pool.go";
const BUS: &str = "internal/bus/bus.go";
const METRICS: &str = "internal/metrics/metrics.go";
const TEST: &str = "internal/runner/retry_test.go";

fn index() -> &'static Fixture {
    common::fixture("go-jobrunner")
}

fn sym(id: &str) -> &'static xpl_core::IndexedSymbol {
    index().sym(id).unwrap_or_else(|| panic!("{id}"))
}

fn refs_from(from: &str, to: &str, kind: &str) -> Vec<&'static xpl_core::Reference> {
    index().refs_from(from, to, kind)
}

fn start_lines(refs: &[&xpl_core::Reference]) -> Vec<i64> {
    refs.iter().map(|r| r.site.start_line).collect()
}

// ─── go-jobrunner: files and symbols ───

#[test]
fn indexes_the_repository_without_warnings() {
    let index = index();
    assert!(index.warnings.is_empty(), "{:?}", index.warnings);
    let paths: Vec<&str> = index.files.iter().map(|f| f.path.as_str()).collect();
    for expected in [
        "cmd/jobrunner/main.go",
        RUNNER,
        TEST,
        QUEUE,
        DEAD,
        WORKER,
        POOL,
        BUS,
        METRICS,
        "internal/config/config.go",
        "config/default.yaml",
        "go.mod",
    ] {
        assert!(paths.contains(&expected), "{expected}");
    }
    let mut sorted = paths.clone();
    sorted.sort();
    assert_eq!(paths, sorted);
    assert!(!paths.iter().any(|p| p.starts_with(".explainer/")));
    let go = common::to_json(&index.languages)["go"].clone();
    assert_eq!(go["files"], json!(10));
    assert_eq!(go["refs"], json!("heuristic"));
    assert!(index.tool.contains("tree-sitter-go@"), "{}", index.tool);
}

#[test]
fn runner_dispatch_spans_lines_75_126_and_is_a_child_of_runner() {
    let dispatch = sym(&format!("{RUNNER}#Runner.Dispatch"));
    assert_eq!(dispatch.kind.as_str(), "method");
    assert_eq!(dispatch.path, "Runner.Dispatch");
    assert_eq!(dispatch.file, RUNNER);
    // the doc comment (73-74) is excluded
    assert_eq!(
        (dispatch.range.start_line, dispatch.range.end_line),
        (75, 126)
    );
    assert_eq!(dispatch.parent, Some(format!("{RUNNER}#Runner")));
}

#[test]
fn has_the_symbols_the_explainer_anchors_to_with_their_kinds_and_ranges() {
    let expected: Vec<(String, &str, i64, i64)> = vec![
        (format!("{RUNNER}#Runner"), "class", 57, 63),
        (format!("{RUNNER}#JobQueue"), "interface", 17, 22),
        (format!("{RUNNER}#JobQueue.Requeue"), "method", 19, 19),
        (format!("{RUNNER}#WorkerPool"), "interface", 25, 28),
        (format!("{RUNNER}#backoffDelay"), "function", 129, 135),
        (format!("{RUNNER}#New"), "function", 66, 71),
        (format!("{QUEUE}#Queue"), "class", 33, 41),
        (format!("{QUEUE}#Queue.Pop"), "method", 86, 108),
        (format!("{QUEUE}#Queue.Requeue"), "method", 112, 124),
        (format!("{QUEUE}#Job"), "class", 13, 21),
        (format!("{QUEUE}#ErrEmpty"), "variable", 25, 25),
        (format!("{DEAD}#Queue.DeadLetter"), "method", 16, 27),
        (format!("{DEAD}#DeadJob"), "class", 9, 13),
        (format!("{WORKER}#Worker.Run"), "method", 45, 85),
        (format!("{WORKER}#Handler"), "type", 14, 14),
        (format!("{WORKER}#Result.OK"), "method", 29, 29),
        (format!("{POOL}#Pool.Lease"), "method", 20, 27),
        (format!("{BUS}#Bus.Emit"), "method", 42, 50),
        (format!("{BUS}#Subscribe"), "function", 62, 68),
        (
            format!("{METRICS}#Metrics.OnJobCompleted"),
            "method",
            29,
            35,
        ),
        (format!("{METRICS}#Register"), "function", 38, 40),
        (format!("{TEST}#recordingQueue"), "class", 25, 32),
        (
            format!("{TEST}#TestFailsTwiceThenSucceedsIsAckedAfterTwoRequeues"),
            "function",
            102,
            123,
        ),
    ];
    for (id, kind, start, end) in expected {
        let symbol = sym(&id);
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
fn a_method_declared_in_another_file_than_its_type_is_top_level_in_its_file_with_the_same_path() {
    let dead_letter = sym(&format!("{DEAD}#Queue.DeadLetter"));
    assert_eq!(dead_letter.path, "Queue.DeadLetter");
    assert_eq!(dead_letter.parent, None);
    assert_eq!(sym(&format!("{DEAD}#Queue.Dead")).parent, None);
    assert_eq!(
        sym(&format!("{QUEUE}#Queue.Pop")).parent,
        Some(format!("{QUEUE}#Queue"))
    );
    assert_eq!(
        sym(&format!("{DEAD}#DeadJob.Err")).parent,
        Some(format!("{DEAD}#DeadJob"))
    );
}

#[test]
fn counts_of_symbols_by_kind() {
    let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
    for s in index().symbols.iter().filter(|s| s.file.ends_with(".go")) {
        *counts.entry(s.kind.as_str()).or_default() += 1;
    }
    assert_eq!(
        counts,
        BTreeMap::from([
            ("function", 29),
            ("class", 20),
            ("variable", 73),
            ("type", 3),
            ("method", 31),
            ("interface", 2),
        ])
    );
}

#[test]
fn config_default_yaml_is_indexed_by_its_own_pack_next_to_the_go_files() {
    let retry = sym("config/default.yaml#retry");
    assert_eq!(retry.kind.as_str(), "key");
    assert_eq!((retry.range.start_line, retry.range.end_line), (13, 16));
}

// ─── go-jobrunner: references from (*Runner).Dispatch ───

fn dispatch() -> String {
    format!("{RUNNER}#Runner.Dispatch")
}

#[test]
fn r_queue_pop_lands_on_the_interface_method_job_queue_pop_site_line_79() {
    let refs = refs_from(&dispatch(), &format!("{RUNNER}#JobQueue.Pop"), "call");
    assert_eq!(refs.len(), 1);
    assert_eq!(refs[0].site.start_line, 79);
    assert_eq!(refs[0].site.end_line, 79);
    assert_eq!(refs[0].resolution.as_str(), "heuristic");
    // the field is typed by the interface: statically it is not *queue.Queue
    assert!(refs_from(&dispatch(), &format!("{QUEUE}#Queue.Pop"), "call").is_empty());
}

#[test]
fn w_run_to_worker_run_through_w_err_r_pool_lease_ctx_site_line_97() {
    let refs = refs_from(&dispatch(), &format!("{WORKER}#Worker.Run"), "call");
    assert_eq!(refs.len(), 1);
    assert_eq!(refs[0].site.start_line, 97);
    // the lease itself resolves through the field type WorkerPool
    let lease = refs_from(&dispatch(), &format!("{RUNNER}#WorkerPool.Lease"), "call");
    assert_eq!(start_lines(&lease), [89]);
}

#[test]
fn the_retry_block_requeue_at_line_112_and_dead_letter_at_line_116_both_through_job_queue() {
    let requeue = refs_from(&dispatch(), &format!("{RUNNER}#JobQueue.Requeue"), "call");
    assert_eq!(start_lines(&requeue), [112]);
    let dead_letter = refs_from(
        &dispatch(),
        &format!("{RUNNER}#JobQueue.DeadLetter"),
        "call",
    );
    assert_eq!(start_lines(&dead_letter), [116]);
    assert!(refs_from(&dispatch(), &format!("{DEAD}#Queue.DeadLetter"), "call").is_empty());
    // both lie inside the retry block 108-121
    for r in requeue.iter().chain(&dead_letter) {
        assert!(r.site.start_line >= 108);
        assert!(r.site.end_line <= 121);
    }
}

#[test]
fn also_finds_the_other_calls_the_composite_literal_and_the_write_of_the_loop() {
    for to in [
        format!("{RUNNER}#JobQueue.Ack"),
        format!("{RUNNER}#WorkerPool.Release"),
        format!("{RUNNER}#Stats.record"),
        format!("{RUNNER}#Runner.logf"),
        format!("{RUNNER}#backoffDelay"),
        format!("{RUNNER}#sleep"),
        format!("{WORKER}#Result.OK"),
        format!("{WORKER}#Options"),
    ] {
        assert!(!refs_from(&dispatch(), &to, "call").is_empty(), "{to}");
    }
    assert_eq!(
        start_lines(&refs_from(
            &dispatch(),
            &format!("{RUNNER}#Stats.DeadLettered"),
            "write"
        )),
        [119]
    );
    // calls into the standard library are not references
    assert!(index()
        .refs
        .iter()
        .filter(|r| r.from == dispatch())
        .all(|r| r.to.starts_with("internal/")));
}

#[test]
fn type_refs_of_the_signature_and_the_receiver() {
    assert_eq!(
        refs_from(&dispatch(), &format!("{RUNNER}#Runner"), "type-ref").len(),
        1
    );
}

// ─── go-jobrunner: implicit interfaces ───

#[test]
fn queue_queue_implements_runner_job_queue_and_worker_pool_implements_runner_worker_pool() {
    let queue = refs_from(
        &format!("{QUEUE}#Queue"),
        &format!("{RUNNER}#JobQueue"),
        "implements",
    );
    assert_eq!(queue.len(), 1);
    // the site is the type's declaration name: `type Queue struct {` on line 33
    assert_eq!(
        common::to_json(&queue[0].site),
        json!({ "startLine": 33, "startCol": 6, "endLine": 33, "endCol": 10 })
    );
    assert_eq!(queue[0].resolution.as_str(), "heuristic");
    let pool = refs_from(
        &format!("{POOL}#Pool"),
        &format!("{RUNNER}#WorkerPool"),
        "implements",
    );
    assert_eq!(pool.len(), 1);
    assert_eq!(
        common::to_json(&pool[0].site),
        json!({ "startLine": 6, "startCol": 6, "endLine": 6, "endCol": 9 })
    );
}

#[test]
fn the_tests_recording_queue_embeds_queue_queue_it_extends_it_and_thereby_implements_job_queue() {
    let recording = format!("{TEST}#recordingQueue");
    assert_eq!(
        refs_from(&recording, &format!("{QUEUE}#Queue"), "extends").len(),
        1
    );
    assert_eq!(
        refs_from(&recording, &format!("{RUNNER}#JobQueue"), "implements").len(),
        1
    );
    // Push is promoted from the embedded Queue
    assert!(!refs_from(
        &format!("{TEST}#runOne"),
        &format!("{QUEUE}#Queue.Push"),
        "call"
    )
    .is_empty());
    assert_eq!(
        refs_from(
            &format!("{TEST}#recordingQueue.Requeue"),
            &format!("{QUEUE}#Queue.Requeue"),
            "call"
        )
        .len(),
        1
    );
}

#[test]
fn no_other_type_implements_anything() {
    let mut implemented: Vec<String> = index()
        .refs
        .iter()
        .filter(|r| r.kind.as_str() == "implements")
        .map(|r| format!("{} -> {}", r.from, r.to))
        .collect();
    implemented.sort();
    assert_eq!(
        implemented,
        [
            format!("{QUEUE}#Queue -> {RUNNER}#JobQueue"),
            format!("{TEST}#recordingQueue -> {RUNNER}#JobQueue"),
            format!("{POOL}#Pool -> {RUNNER}#WorkerPool"),
        ]
    );
}

// ─── go-jobrunner: what the static index cannot see ───

#[test]
fn there_is_no_reference_from_the_worker_package_to_metrics_the_event_bus_hides_it() {
    let worker: Vec<_> = index()
        .refs
        .iter()
        .filter(|r| {
            r.from.starts_with("internal/worker/") || r.from.starts_with("internal/worker#")
        })
        .collect();
    assert!(!worker.is_empty());
    assert!(!worker.iter().any(|r| r.to.starts_with(METRICS)));
    // the emit call is visible up to the bus
    let emit = refs_from(
        &format!("{WORKER}#Worker.Run"),
        &format!("{BUS}#Bus.Emit"),
        "call",
    );
    assert_eq!(emit.len(), 1);
    assert_eq!(emit[0].site.start_line, 83);
    // and metrics registers its handler on the bus from the other side
    assert_eq!(
        refs_from(
            &format!("{METRICS}#Register"),
            &format!("{BUS}#Subscribe"),
            "call"
        )
        .len(),
        1
    );
}

#[test]
fn on_job_completed_is_passed_to_the_bus_as_a_method_value_a_read_from_register() {
    let callers: Vec<String> = index()
        .refs
        .iter()
        .filter(|r| r.to == format!("{METRICS}#Metrics.OnJobCompleted"))
        .map(|r| format!("{} {} {}", r.from, r.kind.as_str(), r.site.start_line))
        .collect();
    assert_eq!(callers, [format!("{METRICS}#Register read 39")]);
}

// ─── go-jobrunner: packages, imports and files of one package ───

#[test]
fn an_import_is_a_reference_from_the_importing_file_to_the_main_file_of_the_package() {
    for (from, to) in [
        ("cmd/jobrunner/main.go#".to_string(), format!("{QUEUE}#")),
        ("cmd/jobrunner/main.go#".to_string(), format!("{RUNNER}#")),
        (format!("{RUNNER}#"), format!("{QUEUE}#")),
        (format!("{RUNNER}#"), format!("{WORKER}#")),
        (format!("{METRICS}#"), format!("{BUS}#")),
        (format!("{TEST}#"), format!("{METRICS}#")),
    ] {
        assert_eq!(refs_from(&from, &to, "import").len(), 1, "{from} -> {to}");
    }
    // the worker never imports metrics (and vice versa)
    assert!(!index().refs.iter().any(|r| r.kind.as_str() == "import"
        && r.from == format!("{WORKER}#")
        && r.to.starts_with("internal/metrics")));
    assert_eq!(
        index()
            .refs
            .iter()
            .filter(|r| r.kind.as_str() == "import")
            .count(),
        17
    );
}

#[test]
fn methods_and_helpers_of_the_other_files_of_a_package_resolve_deadletter_go_and_queue_go() {
    let dead_letter = format!("{DEAD}#Queue.DeadLetter");
    for (from, to, kind) in [
        (
            dead_letter.clone(),
            format!("{QUEUE}#Queue.release"),
            "call",
        ),
        (
            dead_letter.clone(),
            format!("{QUEUE}#Job.Attempts"),
            "write",
        ),
        (dead_letter.clone(), format!("{QUEUE}#Queue.dead"), "write"),
        (dead_letter.clone(), format!("{DEAD}#DeadJob"), "call"),
        (
            format!("{QUEUE}#Queue.dead"),
            format!("{DEAD}#DeadJob"),
            "type-ref",
        ),
        (
            format!("{TEST}#newRecordingQueue"),
            format!("{QUEUE}#New"),
            "call",
        ),
        // runner_test.go (package runner) calls the constructor and the loop of runner.go
        (format!("{TEST}#runOne"), format!("{RUNNER}#New"), "call"),
        (
            format!("{TEST}#runOne"),
            format!("{RUNNER}#Runner.Dispatch"),
            "call",
        ),
    ] {
        assert_eq!(refs_from(&from, &to, kind).len(), 1, "{from} -> {to}");
    }
}

#[test]
fn main_wires_the_packages_constructors_the_queue_methods_promoted_through_types_the_loop() {
    let main = "cmd/jobrunner/main.go#run";
    for to in [
        format!("{QUEUE}#New"),
        format!("{RUNNER}#New"),
        format!("{WORKER}#New"),
        format!("{POOL}#NewPool"),
        format!("{BUS}#New"),
        format!("{METRICS}#New"),
        format!("{METRICS}#Register"),
        "internal/config/config.go#Load".to_string(),
        format!("{QUEUE}#Queue.Push"),
        format!("{QUEUE}#Queue.Len"),
        format!("{QUEUE}#Queue.Acked"),
        format!("{DEAD}#Queue.Dead"),
        format!("{RUNNER}#Runner.Dispatch"),
        format!("{METRICS}#Metrics.Lines"),
    ] {
        assert!(!refs_from(main, &to, "call").is_empty(), "{to}");
    }
}

#[test]
fn summary_of_the_references_by_kind() {
    let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
    for r in &index().refs {
        *counts.entry(r.kind.as_str()).or_default() += 1;
    }
    assert_eq!(counts["implements"], 3);
    assert_eq!(counts["extends"], 1);
    assert_eq!(counts["import"], 17);
    assert!(counts["call"] > 90);
    assert!(counts["type-ref"] > 80);
    assert!(counts["write"] > 15);
}

fixture_invariants!("go-jobrunner");
