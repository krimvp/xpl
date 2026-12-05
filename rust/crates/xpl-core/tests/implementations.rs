//! The lookups of overrides and implementations, and the same lookups against the recorded answers on the
//! real indexes (`tests/golden/<name>.source.json`).

mod common;

use common::*;
use serde_json::{json, Value};
use xpl_core::{
    implementations_of, implemented_by, overridden_by, overrides_of, FileLanguage, Implementation,
    IndexModel, ReferenceKind, Resolution, SymbolKind,
};

/// A Go-shaped repository: an interface with three methods in runner/, an implementation in queue/ whose
/// `Ack` sits in another file of the package, and a test double next to the interface.
fn go() -> World {
    let go_file = |path: &str, lines: i64| file(path).lines(lines).language(FileLanguage::Go);
    let method = |id: &str, start: i64, end: i64| sym(id, start, end).kind(SymbolKind::Method);
    let class = |id: &str, start: i64, end: i64| sym(id, start, end).kind(SymbolKind::Class);
    make_world(WorldDecl {
        files: vec![
            go_file("runner/runner.go", 10),
            go_file("runner/retry_test.go", 20),
            go_file("queue/queue.go", 30),
            go_file("queue/extra.go", 10),
            go_file("other/other.go", 10),
        ],
        symbols: vec![
            sym("runner/runner.go#JobQueue", 1, 5).kind(SymbolKind::Interface),
            method("runner/runner.go#JobQueue.Pop", 2, 2),
            method("runner/runner.go#JobQueue.Requeue", 3, 3),
            method("runner/runner.go#JobQueue.Ack", 4, 4),
            class("queue/queue.go#Queue", 1, 4),
            method("queue/queue.go#Queue.Pop", 6, 12).parent("queue/queue.go#Queue"),
            method("queue/queue.go#Queue.Requeue", 14, 20),
            method("queue/extra.go#Queue.Ack", 1, 5),
            class("runner/retry_test.go#recordingQueue", 1, 3),
            method("runner/retry_test.go#recordingQueue.Requeue", 5, 8),
            class("other/other.go#Thing", 1, 3),
            method("other/other.go#Thing.Pop", 5, 8),
        ],
        refs: vec![
            reference("queue/queue.go#Queue", "runner/runner.go#JobQueue", 1)
                .kind(ReferenceKind::Implements),
            reference(
                "runner/retry_test.go#recordingQueue",
                "runner/runner.go#JobQueue",
                1,
            )
            .kind(ReferenceKind::Implements)
            .resolution(Resolution::Heuristic),
        ],
        ..Default::default()
    })
}

fn ids(list: &[Implementation]) -> Vec<&str> {
    list.iter().map(|i| i.id.as_str()).collect()
}

fn as_json(list: &[Implementation]) -> Value {
    serde_json::to_value(list).expect("JSON")
}

const NONE: [&str; 0] = [];

// ─── implementationsOf ──────────────────────────────────────────────────────────────────────────

#[test]
fn an_interface_the_types_that_implement_it() {
    let go = go();
    // sorted by file
    assert_eq!(
        as_json(&implementations_of(&go.model, "runner/runner.go#JobQueue")),
        json!([
            { "id": "queue/queue.go#Queue", "resolution": "precise" },
            { "id": "runner/retry_test.go#recordingQueue", "resolution": "heuristic" },
        ])
    );
}

#[test]
fn an_interface_method_the_same_named_methods_of_the_implementing_types() {
    let go = go();
    assert_eq!(
        ids(&implementations_of(
            &go.model,
            "runner/runner.go#JobQueue.Requeue"
        )),
        [
            "queue/queue.go#Queue.Requeue",
            "runner/retry_test.go#recordingQueue.Requeue"
        ]
    );
    assert_eq!(
        ids(&implementations_of(
            &go.model,
            "runner/runner.go#JobQueue.Pop"
        )),
        ["queue/queue.go#Queue.Pop"]
    );
}

#[test]
fn finds_a_method_declared_in_another_file_of_the_package_but_not_in_another_package() {
    let go = go();
    assert_eq!(
        ids(&implementations_of(
            &go.model,
            "runner/runner.go#JobQueue.Ack"
        )),
        ["queue/extra.go#Queue.Ack"]
    );
    // Thing.Pop has the same name and lives elsewhere, but Thing implements nothing
    assert!(!ids(&implementations_of(
        &go.model,
        "runner/runner.go#JobQueue.Pop"
    ))
    .contains(&"other/other.go#Thing.Pop"));
}

#[test]
fn carries_the_resolution_of_the_implements_reference_the_answer_rests_on() {
    let go = go();
    let requeue = implementations_of(&go.model, "runner/runner.go#JobQueue.Requeue");
    let resolutions: Vec<Resolution> = requeue.iter().map(|i| i.resolution).collect();
    assert_eq!(resolutions, [Resolution::Precise, Resolution::Heuristic]);
}

#[test]
fn nothing_implements_a_concrete_method_a_function_or_an_unknown_id() {
    let go = go();
    assert_eq!(
        ids(&implementations_of(&go.model, "queue/queue.go#Queue.Pop")),
        NONE
    );
    assert_eq!(
        ids(&implementations_of(&go.model, "queue/queue.go#Queue")),
        NONE
    );
    assert_eq!(
        ids(&implementations_of(&go.model, "queue/queue.go#nope")),
        NONE
    );
}

#[test]
fn uses_member_level_implements_references_precise_indexes_as_they_are() {
    let ts = make_world(WorldDecl {
        files: vec![file("src/base.ts").lines(10), file("src/impl.ts").lines(10)],
        symbols: vec![
            sym("src/base.ts#Base", 1, 5).kind(SymbolKind::Class),
            sym("src/base.ts#Base.run", 2, 2).kind(SymbolKind::Method),
            sym("src/impl.ts#Impl", 1, 8).kind(SymbolKind::Class),
            sym("src/impl.ts#Impl.exec", 2, 4).kind(SymbolKind::Method),
        ],
        // no type-level reference, and a different name: only the member-level one links them
        refs: vec![
            reference("src/impl.ts#Impl.exec", "src/base.ts#Base.run", 2)
                .kind(ReferenceKind::Implements),
        ],
        ..Default::default()
    });
    assert_eq!(
        as_json(&implementations_of(&ts.model, "src/base.ts#Base.run")),
        json!([{ "id": "src/impl.ts#Impl.exec", "resolution": "precise" }])
    );
    assert_eq!(
        as_json(&implemented_by(&ts.model, "src/impl.ts#Impl.exec")),
        json!([{ "id": "src/base.ts#Base.run", "resolution": "precise" }])
    );
}

#[test]
fn an_interface_that_extends_another_passes_its_implementers_on_and_cycles_end() {
    let method = |id: &str, start: i64, end: i64| sym(id, start, end).kind(SymbolKind::Method);
    let io = make_world(WorldDecl {
        files: vec![file("io.go").lines(40).language(FileLanguage::Go)],
        symbols: vec![
            sym("io.go#Reader", 1, 3).kind(SymbolKind::Interface),
            method("io.go#Reader.Read", 2, 2),
            sym("io.go#ReadCloser", 5, 8).kind(SymbolKind::Interface),
            method("io.go#ReadCloser.Close", 7, 7),
            sym("io.go#File", 10, 12).kind(SymbolKind::Class),
            method("io.go#File.Read", 14, 18),
            method("io.go#File.Close", 20, 24),
        ],
        refs: vec![
            reference("io.go#ReadCloser", "io.go#Reader", 6).kind(ReferenceKind::Extends),
            reference("io.go#File", "io.go#ReadCloser", 10).kind(ReferenceKind::Implements),
            // a nonsense cycle must not hang
            reference("io.go#Reader", "io.go#ReadCloser", 1).kind(ReferenceKind::Extends),
        ],
        ..Default::default()
    });
    assert_eq!(
        ids(&implementations_of(&io.model, "io.go#Reader")),
        ["io.go#File"]
    );
    assert_eq!(
        ids(&implementations_of(&io.model, "io.go#Reader.Read")),
        ["io.go#File.Read"]
    );
    assert_eq!(
        ids(&implementations_of(&io.model, "io.go#ReadCloser.Close")),
        ["io.go#File.Close"]
    );
    // the interface that extends is not an implementation of its parent
    assert!(!ids(&implementations_of(&io.model, "io.go#Reader")).contains(&"io.go#ReadCloser"));
    // and the way back: File.Read implements Reader.Read (through the interface File implements)
    assert_eq!(
        ids(&implemented_by(&io.model, "io.go#File.Read")),
        ["io.go#Reader.Read"]
    );
    assert_eq!(
        ids(&implemented_by(&io.model, "io.go#File.Close")),
        ["io.go#ReadCloser.Close"]
    );
}

// ─── implementedBy ──────────────────────────────────────────────────────────────────────────────

#[test]
fn a_method_the_interface_methods_it_implements() {
    let go = go();
    assert_eq!(
        as_json(&implemented_by(&go.model, "queue/queue.go#Queue.Requeue")),
        json!([{ "id": "runner/runner.go#JobQueue.Requeue", "resolution": "precise" }])
    );
    assert_eq!(
        ids(&implemented_by(&go.model, "queue/queue.go#Queue.Pop")),
        ["runner/runner.go#JobQueue.Pop"]
    );
}

#[test]
fn finds_the_owner_of_a_method_that_sits_in_another_file_than_its_type() {
    let go = go();
    assert_eq!(
        ids(&implemented_by(&go.model, "queue/extra.go#Queue.Ack")),
        ["runner/runner.go#JobQueue.Ack"]
    );
}

#[test]
fn a_type_the_interfaces_it_implements_nothing_for_what_implements_nothing() {
    let go = go();
    assert_eq!(
        ids(&implemented_by(&go.model, "queue/queue.go#Queue")),
        ["runner/runner.go#JobQueue"]
    );
    assert_eq!(
        ids(&implemented_by(&go.model, "other/other.go#Thing.Pop")),
        NONE
    );
    assert_eq!(
        ids(&implemented_by(&go.model, "runner/runner.go#JobQueue.Pop")),
        NONE
    );
    assert_eq!(ids(&implemented_by(&go.model, "nope#x")), NONE);
}

#[test]
fn does_not_list_an_interface_method_the_type_has_no_counterpart_for() {
    let go = go();
    // recordingQueue has no Pop or Ack: only its Requeue implements something
    assert_eq!(
        ids(&implemented_by(
            &go.model,
            "runner/retry_test.go#recordingQueue.Requeue"
        )),
        ["runner/runner.go#JobQueue.Requeue"]
    );
}

// ─── overrides (base classes of TS and Python; not Go) ──────────────────────────────────────────

fn classes(language: FileLanguage) -> IndexModel {
    let name = language.as_str();
    let id = |path: &str| format!("a.{name}#{path}");
    let class =
        |path: &str, start: i64, end: i64| sym(&id(path), start, end).kind(SymbolKind::Class);
    let method =
        |path: &str, start: i64, end: i64| sym(&id(path), start, end).kind(SymbolKind::Method);
    let extends = |from: &str, to: &str, line: i64| {
        reference(&id(from), &id(to), line).kind(ReferenceKind::Extends)
    };
    make_world(WorldDecl {
        files: vec![file(&format!("a.{name}")).lines(40).language(language)],
        symbols: vec![
            class("Node", 1, 9),
            method("Node.visit", 2, 3),
            method("Node.constructor", 4, 5),
            method("Node.walk", 6, 8),
            class("Leaf", 10, 19),
            method("Leaf.visit", 11, 12),
            method("Leaf.constructor", 13, 14),
            class("Red", 20, 29),
            method("Red.visit", 21, 22),
            class("Odd", 30, 39),
            method("Odd.walk", 31, 32),
        ],
        refs: vec![
            // Red extends Leaf extends Node; Odd extends Leaf; a cycle back to Node does not loop
            extends("Leaf", "Node", 10),
            extends("Red", "Leaf", 20),
            extends("Odd", "Leaf", 30),
            extends("Node", "Red", 1),
        ],
        ..Default::default()
    })
    .model
}

#[test]
fn lists_the_overrides_in_every_subclass_below_and_the_nearest_base_method_above() {
    let m = classes(FileLanguage::Typescript);
    assert_eq!(
        ids(&overrides_of(&m, "a.typescript#Node.visit")),
        ["a.typescript#Leaf.visit", "a.typescript#Red.visit"]
    );
    assert_eq!(
        ids(&overrides_of(&m, "a.typescript#Node.walk")),
        ["a.typescript#Odd.walk"]
    );
    assert_eq!(
        ids(&overridden_by(&m, "a.typescript#Red.visit")),
        ["a.typescript#Leaf.visit"]
    );
    assert_eq!(
        ids(&overridden_by(&m, "a.typescript#Odd.walk")),
        ["a.typescript#Node.walk"]
    );
    assert_eq!(ids(&overridden_by(&m, "a.typescript#Node.walk")), NONE);
}

#[test]
fn leaves_out_constructors_go_embedding_is_not_overriding_and_what_is_not_a_method() {
    let m = classes(FileLanguage::Typescript);
    assert_eq!(
        ids(&overrides_of(&m, "a.typescript#Node.constructor")),
        NONE
    );
    assert_eq!(
        ids(&overridden_by(&m, "a.typescript#Leaf.constructor")),
        NONE
    );
    assert_eq!(ids(&overrides_of(&m, "a.typescript#Node")), NONE);
    assert_eq!(
        overrides_of(&classes(FileLanguage::Python), "a.python#Node.visit").len(),
        2
    );
    assert_eq!(
        ids(&overrides_of(&classes(FileLanguage::Go), "a.go#Node.visit")),
        NONE
    );
}

// ─── Compared with the recorded answers on the real indexes: tests/golden/<name>.source.json ────

#[test]
fn golden_the_four_lookups_answer_as_typescript_does_on_the_real_indexes() {
    let mut differences = Differences::default();
    for source in golden_sources() {
        for case in source.list("implementations") {
            let id = case[0].as_str().expect("an id");
            let answers = [
                ("implementationsOf", implementations_of(&source.index, id)),
                ("implementedBy", implemented_by(&source.index, id)),
                ("overridesOf", overrides_of(&source.index, id)),
                ("overriddenBy", overridden_by(&source.index, id)),
            ];
            for (n, (what, answer)) in answers.iter().enumerate() {
                differences.same_text(
                    || format!("{what}({id}) in {}", source.name),
                    &as_json(answer),
                    &case[1 + n],
                );
            }
        }
    }
    differences.finish();
}
