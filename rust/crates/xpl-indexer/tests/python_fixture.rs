//! Port of the symbol cases of `packages/indexer/test/python-fixture.test.ts`: the Python job-runner fixture
//! (fixtures/py-jobrunner), the same design as the TS fixture of the handoff example, written idiomatically
//! in Python (ARCHITECTURE.md §8).
//!
//! TypeScript reads everything in that file from `buildIndex`. The symbols of a file come from its own facts,
//! so the four cases about symbols are here, on `assemble_symbols` of each file. Left for whoever ports
//! `build.ts` and the resolver:
//! - "indexes the repository without warnings" (`index.files`, `index.languages.python`);
//! - "config/default.yaml#retry spans lines 13-16" (the YAML pack);
//! - every case of "references from Runner.dispatch" (6), "what the static index cannot see" (2) and
//!   "imports, heritage, the demo and the tests" (5): they read `index.refs`;
//! - `describeFixtureInvariants(fixture, ...)`.

mod common;

use std::collections::BTreeMap;
use std::fs;

use common::{extract, repo_root, symbols_of};
use xpl_core::IndexedSymbol;

const FILES: [&str; 9] = [
    "jobrunner/__init__.py",
    "jobrunner/__main__.py",
    "jobrunner/bus.py",
    "jobrunner/config.py",
    "jobrunner/metrics.py",
    "jobrunner/queue.py",
    "jobrunner/runner.py",
    "jobrunner/worker.py",
    "tests/test_retry.py",
];

/// The symbols of the fixture's Python files, in the order of the index: by file, then as assembled.
fn symbols() -> Vec<IndexedSymbol> {
    let fixture = repo_root().join("fixtures/py-jobrunner");
    assert!(fixture.exists(), "fixture missing: {}", fixture.display());
    let mut all = Vec::new();
    for file in FILES {
        let source = fs::read_to_string(fixture.join(file)).unwrap();
        all.extend(symbols_of(file, &source, &extract(file, &source)));
    }
    all
}

fn count(
    symbols: &[IndexedSymbol],
    key: impl Fn(&IndexedSymbol) -> String,
) -> BTreeMap<String, usize> {
    let mut out = BTreeMap::new();
    for symbol in symbols {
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
