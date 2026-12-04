//! Port of the cases of `packages/indexer/test/fixture.test.ts` that read only the symbols of the TypeScript
//! files of `fixtures/ts-jobrunner`. TypeScript builds the index of the fixture; here each file goes through
//! the pack, and `common::symbols_of` assembles its drafts the way the index does.
//!
//! Left for whoever ports `build.rs` and the resolver (they read `index.files`, `index.refs`,
//! `index.languages`, or another pack's symbols):
//! - "indexes the repository without warnings"
//! - "config/default.yaml#retry spans lines 13-16 with its child keys"
//! - the four cases of "ts-jobrunner: references from Runner.dispatch"
//! - the two cases of "ts-jobrunner: what the static index cannot see"
//! - the four cases of "ts-jobrunner: imports, heritage and the test file"
//! - `describeFixtureInvariants` (four cases) and "summarises languages"

mod common;

use std::fs;

use xpl_core::{IndexedSymbol, Range, SymbolKind};
use xpl_indexer::files::read_utf8;

/// The symbols of the fixture's file `path`.
fn symbols(path: &str) -> Vec<IndexedSymbol> {
    let abs = common::repo_root().join("fixtures/ts-jobrunner").join(path);
    let source = read_utf8(&fs::read(&abs).unwrap_or_else(|e| panic!("{}: {e}", abs.display())));
    let facts = common::extract(path, &source);
    common::symbols_of(path, &source, &facts)
}

/// TypeScript's `sym(id)`.
fn sym(id: &str) -> Option<IndexedSymbol> {
    let (file, _) = id.split_once('#').unwrap();
    symbols(file).into_iter().find(|s| s.id == id)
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
