//! Port of `packages/core/test/suggestions.test.ts`: the tests that need the index model, ids.rs and
//! anchors.rs.
//!
//! Left for the porters of validate.rs and apply.rs (11 of the 31 tests):
//!
//! - a stored anchor whose symbol was renamed: "validate and reresolve carry the message, and the view of a
//!   missing or drifted step"
//! - makeAnchor and applyPatch suggest with what is known: "applyPatch takes the hint from the explainer's own
//!   whole-symbol anchors"
//! - ids in an explainer that point at a renamed symbol: "validate finds it by the size its whole-symbol
//!   anchors remember"
//! - an unknown id in an explainer says what was probably meant: all eight tests

mod common;

use common::*;
use serde_json::json;
use xpl_core::{
    describe_symbol_candidate, is_test_file, make_anchor, normalize_element_id, resolve_anchor,
    suggest_ids, AnchorStatus, DescribeCandidateOptions, IndexedSymbol, MakeAnchorOptions,
    ResolvedAnchor, SymbolHint, SymbolKind,
};

/// `JOBRUNNER` after `Runner.dispatch` was renamed to `Runner.run` (same lines, same body), with another
/// text for `src/runner.ts` when one is given.
fn renamed_decl(runner: Option<String>) -> WorldDecl {
    let decl = jobrunner_decl();
    let text = runner.unwrap_or_else(|| runner_text().replace("async dispatch()", "async run()"));
    WorldDecl {
        files: decl
            .files
            .into_iter()
            .map(|f| {
                if f.path == "src/runner.ts" {
                    f.text(&text)
                } else {
                    f
                }
            })
            .collect(),
        symbols: decl
            .symbols
            .into_iter()
            .map(|mut s| {
                if s.id == "src/runner.ts#Runner.dispatch" {
                    s.id = "src/runner.ts#Runner.run".to_string();
                }
                s
            })
            .collect(),
        refs: vec![],
        ..decl
    }
}

/// The job runner after `Runner.dispatch` was renamed to `Runner.run` (same lines, same body).
fn renamed() -> World {
    make_world(renamed_decl(None))
}

fn ids(list: Vec<&IndexedSymbol>) -> Vec<&str> {
    list.into_iter().map(|s| s.id.as_str()).collect()
}

fn lines(lines: i64) -> SymbolHint {
    SymbolHint {
        lines: Some(lines),
        ..Default::default()
    }
}

fn kind(kind: SymbolKind) -> SymbolHint {
    SymbolHint {
        kind: Some(kind),
        ..Default::default()
    }
}

const NONE: [&str; 0] = [];

// ─── describeSymbolCandidate ────────────────────────────────────────────────────────────────────

#[test]
fn spells_the_id_and_for_an_anchor_also_the_fields_it_takes() {
    let (file, path) = ("src/runner.ts", "Runner.dispatch");
    assert_eq!(
        describe_symbol_candidate(file, path, Default::default()),
        "sym:src/runner.ts#Runner.dispatch"
    );
    assert_eq!(
        describe_symbol_candidate(
            file,
            path,
            DescribeCandidateOptions {
                anchor: true,
                extra: None
            }
        ),
        r#"sym:src/runner.ts#Runner.dispatch (anchor: file: "src/runner.ts", symbol: "Runner.dispatch")"#
    );
    assert_eq!(
        describe_symbol_candidate(
            file,
            path,
            DescribeCandidateOptions {
                anchor: true,
                extra: Some(", span: {from: 1, to: 2}")
            }
        ),
        r#"sym:src/runner.ts#Runner.dispatch (anchor: file: "src/runner.ts", symbol: "Runner.dispatch", span: {from: 1, to: 2})"#
    );
}

// ─── suggestSymbols ─────────────────────────────────────────────────────────────────────────────

fn suggest<'a>(world: &'a World, path: &str, hint: &SymbolHint) -> Vec<&'a str> {
    ids(world.model.suggest_symbols("src/runner.ts", path, 5, hint))
}

#[test]
fn finds_a_renamed_method_among_its_siblings_by_size_when_the_old_size_is_known() {
    let world = renamed();
    // Runner.dispatch was 47 lines; Runner.run is 47 lines, start/stop/log are short
    assert_eq!(
        suggest(&world, "Runner.dispatch", &lines(47))[0],
        "src/runner.ts#Runner.run"
    );
    let hint = SymbolHint {
        lines: Some(47),
        kind: Some(SymbolKind::Method),
        ..Default::default()
    };
    assert_eq!(
        suggest(&world, "Runner.dispatch", &hint)[0],
        "src/runner.ts#Runner.run"
    );
}

#[test]
fn a_typo_finds_its_sibling_by_name_no_hint_needed() {
    let plain = jobrunner();
    assert_eq!(
        ids(plain
            .model
            .suggest_symbols("src/runner.ts", "Runner.dispach", 5, &Default::default())),
        ["src/runner.ts#Runner.dispatch"]
    );
}

#[test]
fn members_that_merely_share_the_class_are_not_candidates_a_similar_name_is() {
    let world = renamed();
    // nothing about Runner.dispatch fits any of Runner's other members: no candidates, not a guess list
    assert_eq!(
        suggest(&world, "Runner.dispatch", &Default::default()),
        NONE
    );
    // a similar name does
    let plain = jobrunner();
    assert_eq!(
        ids(plain
            .model
            .suggest_symbols("src/runner.ts", "Runner.stpo", 5, &Default::default())),
        ["src/runner.ts#Runner.stop"]
    );
    // top-level symbols say nothing about each other either
    assert_eq!(suggest(&world, "Zzz", &Default::default()), NONE);
}

#[test]
fn a_size_only_stands_in_for_a_name_when_it_points_at_one_sibling() {
    let w = make_world(WorldDecl {
        files: vec![file("src/q.ts").lines(60)],
        symbols: vec![
            sym("src/q.ts#Queue", 1, 59).kind(SymbolKind::Class),
            sym("src/q.ts#Queue.requeue", 2, 5),     // 4 lines
            sym("src/q.ts#Queue.deadLetter", 7, 10), // 4 lines
            sym("src/q.ts#Queue.acked", 12, 12).kind(SymbolKind::Variable),
            sym("src/q.ts#Queue.drain", 14, 43), // 30 lines
        ],
        ..Default::default()
    });
    let at =
        |path: &str, size: i64| ids(w.model.suggest_symbols("src/q.ts", path, 5, &lines(size)));
    // a deleted four-line Queue.ack: two siblings have that size, so it says nothing; `acked` fits by name
    assert_eq!(at("Queue.ack", 4), ["src/q.ts#Queue.acked"]);
    // a renamed 30-line method: exactly one sibling has that size
    assert_eq!(at("Queue.flush", 30), ["src/q.ts#Queue.drain"]);
    // tiny symbols are never matched by size
    assert!(!at("Queue.ack", 1).contains(&"src/q.ts#Queue.requeue"));
}

#[test]
fn same_kind_first_when_the_kind_is_known() {
    let w = make_world(WorldDecl {
        files: vec![file("src/a.ts").lines(40)],
        symbols: vec![
            sym("src/a.ts#Box", 1, 39).kind(SymbolKind::Class),
            sym("src/a.ts#Box.size", 2, 2).kind(SymbolKind::Variable),
            sym("src/a.ts#Box.sizeOf", 4, 8).kind(SymbolKind::Method),
        ],
        ..Default::default()
    });
    let at = |hint: SymbolHint| ids(w.model.suggest_symbols("src/a.ts", "Box.sizes", 5, &hint));
    assert_eq!(at(SymbolHint::default())[0], "src/a.ts#Box.size"); // the closer name
    assert_eq!(at(kind(SymbolKind::Method))[0], "src/a.ts#Box.sizeOf");
    assert_eq!(at(kind(SymbolKind::Variable))[0], "src/a.ts#Box.size");
}

#[test]
fn then_symbols_with_the_same_name_elsewhere_same_file_first_then_other_files_tests_last() {
    let w = make_world(WorldDecl {
        files: vec![
            file("src/a.ts").lines(60),
            file("src/b.ts").lines(30),
            file("test/a.test.ts").lines(30),
        ],
        symbols: vec![
            sym("src/a.ts#Old", 1, 20).kind(SymbolKind::Class),
            sym("src/a.ts#Other", 22, 50).kind(SymbolKind::Class),
            sym("src/a.ts#Other.go", 23, 30),
            sym("test/a.test.ts#Fake.go", 2, 8),
            sym("src/b.ts#Thing.go", 2, 8),
        ],
        ..Default::default()
    });
    let at = |path: &str| {
        ids(w
            .model
            .suggest_symbols("src/a.ts", path, 5, &Default::default()))
    };
    // Old.go is gone: same name under another parent in the file, then in other files, the test double last
    assert_eq!(
        at("Old.go"),
        [
            "src/a.ts#Other.go",
            "src/b.ts#Thing.go",
            "test/a.test.ts#Fake.go"
        ]
    );
    // ...but for an anchor in a test file, its own siblings are not pushed down
    let from_test =
        ids(w
            .model
            .suggest_symbols("test/a.test.ts", "Fake.gone", 5, &Default::default()));
    assert_eq!(from_test[0], "test/a.test.ts#Fake.go");
}

#[test]
fn a_symbol_with_the_identical_text_a_move_beats_everything_unless_the_text_is_tiny() {
    let text = [
        "class A {",
        "  walk() {}",
        "}",
        "class B {",
        "  run() {",
        "    first();",
        "    second();",
        "    third();",
        "  }",
        "  other() {}",
        "}",
    ]
    .join("\n");
    let w = make_world(WorldDecl {
        files: vec![file("src/a.ts").text(&text)],
        symbols: vec![
            sym("src/a.ts#A", 1, 3).kind(SymbolKind::Class),
            sym("src/a.ts#A.walk", 2, 2),
            sym("src/a.ts#B", 4, 11).kind(SymbolKind::Class),
            sym("src/a.ts#B.run", 5, 9),
            sym("src/a.ts#B.other", 10, 10),
        ],
        ..Default::default()
    });
    let with_hash_of = |id: &str| {
        let hint = SymbolHint {
            hash: Some(w.model.symbol(id).expect("a symbol").hash.clone()),
            ..Default::default()
        };
        ids(w.model.suggest_symbols("src/a.ts", "A.go", 3, &hint))
    };
    assert_eq!(with_hash_of("src/a.ts#B.run")[0], "src/a.ts#B.run");
    // a one-line body is not evidence
    assert!(!with_hash_of("src/a.ts#B.other").contains(&"src/a.ts#B.other"));
}

#[test]
fn is_test_file_follows_the_shared_test_file_globs() {
    assert!(is_test_file("internal/runner/retry_test.go"));
    assert!(!is_test_file("src/runner.ts"));
}

// ─── a stored anchor whose symbol was renamed ───────────────────────────────────────────────────

/// The anchor made before the rename, resolved in `after`.
fn resolved_in(after: &World, input: serde_json::Value) -> ResolvedAnchor {
    let stored = anchor(&jobrunner(), input);
    resolve_anchor(&json!(stored), &after.model, &world_texts(after), None).expect("no TypeError")
}

fn requeue_block() -> serde_json::Value {
    json!({ "file": "src/runner.ts", "symbol": "Runner.dispatch", "span": { "from": 34, "to": 36 }, "role": "call-site" })
}

#[test]
fn whole_symbol_anchors_remember_their_size_the_renamed_symbol_is_the_first_candidate() {
    let r = resolved_in(
        &renamed(),
        json!({ "file": "src/runner.ts", "symbol": "Runner.dispatch", "role": "definition" }),
    );
    assert_eq!(r.status, AnchorStatus::Missing);
    let reason = r.reason.expect("a reason");
    assert!(
        reason.starts_with(
            r#"symbol Runner.dispatch is not in src/runner.ts. Did you mean: sym:src/runner.ts#Runner.run (anchor: file: "src/runner.ts", symbol: "Runner.run")"#
        ),
        "{reason}"
    );
}

#[test]
fn span_anchors_are_found_by_their_text_it_now_sits_in_runner_run_at_the_same_offsets() {
    let r = resolved_in(&renamed(), requeue_block());
    assert_eq!(r.status, AnchorStatus::Missing);
    let reason = r.reason.expect("a reason");
    assert!(
        reason.contains(
            r#"the anchored lines now sit in sym:src/runner.ts#Runner.run (anchor: file: "src/runner.ts", symbol: "Runner.run", span: {from: 34, to: 36})"#
        ),
        "{reason}"
    );
    // the candidates that follow do not repeat it
    assert_eq!(reason.matches("Runner.run\"").count(), 1, "{reason}");
}

#[test]
fn finds_the_text_after_the_code_moved_to_another_symbol_at_its_new_offsets() {
    // dispatch is gone; its requeue block now lives in Runner.stop (lines 30-40), at lines 33-35
    let original = runner_text();
    let original: Vec<&str> = original.split('\n').collect();
    let mut lines: Vec<String> = original.iter().map(|line| line.to_string()).collect();
    for n in 76..=78 {
        lines[n - 1] = format!("// {n}");
    }
    for (i, text) in original[75..78].iter().enumerate() {
        lines[33 + i - 1] = text.to_string();
    }
    let decl = jobrunner_decl();
    let moved = make_world(WorldDecl {
        files: decl
            .files
            .into_iter()
            .map(|f| {
                if f.path == "src/runner.ts" {
                    f.text(&lines.join("\n"))
                } else {
                    f
                }
            })
            .collect(),
        symbols: decl
            .symbols
            .into_iter()
            .filter(|s| !s.id.ends_with("Runner.dispatch"))
            .collect(),
        refs: vec![],
        ..decl
    });
    let r = resolved_in(&moved, requeue_block());
    // the block is now at lines 33-35, inside Runner.stop (30-40): offsets 3..5
    assert_eq!(r.status, AnchorStatus::Missing);
    let reason = r.reason.expect("a reason");
    assert!(
        reason.contains(
            r#"the anchored lines now sit in sym:src/runner.ts#Runner.stop (anchor: file: "src/runner.ts", symbol: "Runner.stop", span: {from: 3, to: 5})"#
        ),
        "{reason}"
    );
}

#[test]
fn no_relocation_when_the_text_is_gone_too() {
    let text = runner_text()
        .replace("async dispatch()", "async run()")
        .replace(
            "await this.queue.requeue(",
            "await this.queue.requeueLater(",
        );
    let edited = make_world(renamed_decl(Some(text)));
    let r = resolved_in(&edited, requeue_block());
    // a span says nothing about the size of the symbol it was in, and its text is gone: nothing to go by
    assert_eq!(
        r.reason.as_deref(),
        Some("symbol Runner.dispatch is not in src/runner.ts")
    );
}

// ─── makeAnchor and applyPatch suggest with what is known ───────────────────────────────────────

#[test]
fn make_anchor_uses_the_symbol_hint_option_and_prints_both_forms() {
    let after = renamed();
    let input =
        json!({ "file": "src/runner.ts", "symbol": "Runner.dispatch", "role": "definition" });
    let bare = make_anchor(
        &input,
        &after.model,
        &world_texts(&after),
        &Default::default(),
    );
    let hint = |_: &str, _: &str| Some(lines(47));
    let options = MakeAnchorOptions {
        symbol_hint: Some(&hint),
        ..Default::default()
    };
    let hinted = make_anchor(&input, &after.model, &world_texts(&after), &options);
    assert!(bare.is_err());
    let error = hinted.expect_err("no such symbol");
    assert!(
        error.contains(r#"Did you mean: sym:src/runner.ts#Runner.run (anchor: file: "src/runner.ts", symbol: "Runner.run")"#),
        "{error}"
    );
    // the size fits only Runner.run, so the siblings that merely share the class are left out
    assert!(!error.contains("Runner.start"), "{error}");
}

// ─── normalizeElementId suggests ids ────────────────────────────────────────────────────────────

#[test]
fn prints_the_sym_form_so_it_can_be_pasted_where_an_id_goes() {
    let w = jobrunner();
    let error = normalize_element_id("src/queue.ts#Queue.pup", &w.model, Default::default())
        .expect_err("no such symbol");
    assert!(
        error
            .error
            .contains("Did you mean: sym:src/queue.ts#Queue.pop"),
        "{}",
        error.error
    );
    assert_eq!(
        error.candidates.expect("candidates")[0],
        "sym:src/queue.ts#Queue.pop"
    );
}

// ─── suggestIds ─────────────────────────────────────────────────────────────────────────────────

const KNOWN: [&str; 13] = [
    "grp:scheduling",
    "grp:retry-engine",
    "concept:retry-policy",
    "concept:idempotency",
    "edge:job-completed",
    "view:overview",
    "view:dispatch",
    "tour:intro",
    "dispatch:1",
    "dispatch:2",
    "apply-flow:1",
    "apply-flow:4",
    "file:src/queue.ts",
];

fn suggested(wanted: &str) -> Vec<String> {
    suggest_ids(wanted, KNOWN, 3)
}

#[test]
fn offers_the_same_kind_with_a_similar_slug_a_longer_name_a_typo_another_case() {
    assert_eq!(suggested("concept:retry"), ["concept:retry-policy"]);
    assert_eq!(suggested("grp:sched"), ["grp:scheduling"]);
    assert_eq!(suggested("edge:job-complete"), ["edge:job-completed"]);
    assert_eq!(suggested("view:Overview"), ["view:overview"]);
    assert_eq!(suggested("tour:intro2"), ["tour:intro"]);
}

#[test]
fn offers_the_right_slug_under_another_kind_after_the_same_kind() {
    assert_eq!(suggested("grp:retry-policy"), ["concept:retry-policy"]);
    assert_eq!(suggested("concept:retry-engine"), ["grp:retry-engine"]);
    assert_eq!(
        suggest_ids(
            "grp:retry-policy",
            ["concept:retry-policy", "grp:retry-policies"],
            3
        ),
        ["grp:retry-policies", "concept:retry-policy"]
    );
}

#[test]
fn takes_text_without_a_known_prefix_as_a_slug_of_any_kind() {
    assert_eq!(suggested("retry-policy"), ["concept:retry-policy"]);
    assert_eq!(suggested("group:scheduling"), ["grp:scheduling"]);
    assert_eq!(suggested("overview"), ["view:overview"]);
}

#[test]
fn a_step_the_step_with_the_same_number_in_a_view_of_a_similar_name() {
    assert_eq!(suggested("apply:4"), ["apply-flow:4"]);
    assert_eq!(suggested("dispach:2"), ["dispatch:2"]);
    // a number nobody has, and a view nobody has: nothing worth saying
    assert_eq!(suggested("dispatch:9"), NONE);
    assert_eq!(suggested("zzz:1"), NONE);
}

#[test]
fn is_quiet_when_nothing_is_close_never_offers_the_id_itself_and_honours_the_limit() {
    assert_eq!(suggested("concept:zzz"), NONE);
    assert_eq!(suggested("view:overview"), NONE);
    assert_eq!(suggested(""), NONE);
    let many: Vec<String> = ["a1", "a2", "a3", "a4"]
        .iter()
        .map(|slug| format!("grp:{slug}"))
        .collect();
    assert_eq!(suggest_ids("grp:a", &many, 3).len(), 3);
    assert_eq!(suggest_ids("grp:a", &many, 2).len(), 2);
    // structural ids belong to the index (normalizeElementId): never offered here
    assert_eq!(suggested("file:src/queue"), NONE);
}
