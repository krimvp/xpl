//! Port of `packages/core/test/change.test.ts`, and the comparison with TypeScript on loose input
//! (`tests/golden/source.cases.json`) and on the real indexes (`tests/golden/<name>.source.json`).
//!
//! Not ported yet, because they need modules that are not: "are left out of the head focus, and given as base
//! ranges apart" (`ExplainerModel`, `codeFocus`, `baseAnchorFocus` of focus.ts), "go through applyPatch and
//! validate, and re-resolve with the base commit" (apply.ts, validate.ts), and the three tests of
//! "validate: change" (validate.ts, apply.ts).

mod common;

use common::*;
use serde_json::{json, Value};
use xpl_core::{
    analyze_change, base_file_of, change_shape_issues, describe_change, head_paths_of, make_anchor,
    resolve_with, AnchorStatus, ChangeAnalysis, ChangeRecord, MakeAnchorOptions, ReferenceKind,
    Resolution, Span, SymbolChange, SymbolKind, TestVia, TextCache,
};

fn base() -> String {
    "a".repeat(40)
}

fn head() -> String {
    "b".repeat(40)
}

/// A tiny change: `src/app.ts` gets a new helper (lines 10-12) and an edited `serve` (line 5), `src/old.ts` is
/// deleted, `src/moved.ts` was `src/before.ts`, `src/added.ts` is new, and the test file gains a test.
fn app() -> String {
    text_with(
        20,
        &[
            (1, "export class App {"),
            (3, "  serve() {"),
            (5, "    return this.helper();"),
            (7, "  }"),
            (9, "  // a new helper"),
            (10, "  helper() {"),
            (11, "    return 1;"),
            (12, "  }"),
            (14, "  __call__() {"),
            (16, "  }"),
            (17, "}"),
            (19, "export const LIMIT = 3;"),
            (20, "start();"),
        ],
    )
}

fn app_base() -> String {
    text_with(
        17,
        &[
            (1, "export class App {"),
            (3, "  serve() {"),
            (5, "    return 0;"),
            (7, "  }"),
            (11, "  __call__() {"),
            (13, "  }"),
            (14, "}"),
            (16, "export const LIMIT = 3;"),
        ],
    )
}

fn world() -> World {
    make_world(WorldDecl {
        commit: Some("bbbbbbb".to_string()),
        files: vec![
            file("src/app.ts").text(&app()),
            file("src/main.ts").lines(10),
            file("src/moved.ts").lines(5),
            file("src/added.ts").lines(5),
            file("test/app.test.ts").lines(30),
        ],
        symbols: vec![
            sym("src/app.ts#App", 1, 17).kind(SymbolKind::Class),
            sym("src/app.ts#App.serve", 3, 7),
            sym("src/app.ts#App.helper", 10, 12),
            sym("src/app.ts#App.__call__", 14, 16),
            sym("src/app.ts#LIMIT", 19, 19).kind(SymbolKind::Variable),
            sym("src/main.ts#main", 1, 9).kind(SymbolKind::Function),
            sym("test/app.test.ts#serves", 2, 10).kind(SymbolKind::Function),
            sym("test/app.test.ts#helps", 12, 20).kind(SymbolKind::Function),
            sym("test/app.test.ts#helps.inner", 14, 16).kind(SymbolKind::Function),
        ],
        refs: vec![
            reference("src/app.ts#App.serve", "src/app.ts#App.helper", 5),
            reference("src/main.ts#main", "src/app.ts#App.serve", 3),
            reference("src/main.ts#main", "src/app.ts#App", 2),
            reference("src/main.ts#main", "src/app.ts#LIMIT", 4).kind(ReferenceKind::Read),
            reference("test/app.test.ts#serves", "src/app.ts#App.serve", 4),
            reference("test/app.test.ts#serves", "src/app.ts#App", 3),
            reference("test/app.test.ts#", "src/app.ts#App", 1).kind(ReferenceKind::Import),
        ],
    })
}

/// TypeScript's `CHANGE`, as the explainer stores it.
fn change() -> Value {
    json!({
        "base": base(),
        "head": head(),
        "files": [
            {
                "path": "src/app.ts",
                "status": "modified",
                "hunks": [
                    { "oldStart": 5, "oldLines": 1, "newStart": 5, "newLines": 1 },
                    { "oldStart": 8, "oldLines": 0, "newStart": 9, "newLines": 4 },
                ],
            },
            {
                "path": "src/added.ts",
                "status": "added",
                "hunks": [{ "oldStart": 0, "oldLines": 0, "newStart": 1, "newLines": 5 }],
            },
            { "path": "src/moved.ts", "status": "renamed", "oldPath": "src/before.ts", "hunks": [] },
            {
                "path": "src/old.ts",
                "status": "deleted",
                "hunks": [{ "oldStart": 1, "oldLines": 3, "newStart": 0, "newLines": 0 }],
            },
            {
                "path": "test/app.test.ts",
                "status": "modified",
                "hunks": [{ "oldStart": 11, "oldLines": 0, "newStart": 12, "newLines": 9 }],
            },
        ],
    })
}

/// A change record as `analyze_change` takes it.
fn record(value: Value) -> ChangeRecord {
    serde_json::from_value(value).expect("a change record")
}

/// A record that changes one file.
fn one_file(path: &str, hunks: Value) -> ChangeRecord {
    record(json!({
        "base": base(),
        "head": head(),
        "files": [{ "path": path, "status": "modified", "hunks": hunks }],
    }))
}

fn base_text(path: &str) -> Option<String> {
    match path {
        "src/app.ts" => Some(app_base()),
        "src/before.ts" => Some("one\ntwo\nthree\n".to_string()),
        "src/old.ts" => Some("gone\nfor\ngood\n".to_string()),
        "test/app.test.ts" => Some(text_with(21, &[])),
        _ => None,
    }
}

fn texts(w: &World) -> TextCache<'_> {
    TextCache::with_text_at(
        |file| w.texts.get(file).cloned(),
        |commit, path| {
            if commit == base() {
                base_text(path)
            } else {
                None
            }
        },
    )
}

fn analyze(change: &ChangeRecord, w: &World) -> ChangeAnalysis {
    analyze_change(
        change,
        &w.model,
        Some(&|file: &str| w.texts.get(file).cloned()),
    )
}

fn paths(issues: &[xpl_core::ShapeIssue]) -> Vec<&str> {
    issues.iter().map(|issue| issue.path.as_str()).collect()
}

/// `{ ...change, key: value }`.
fn with(mut change: Value, key: &str, value: Value) -> Value {
    change[key] = value;
    change
}

// ─── The record ─────────────────────────────────────────────────────────────────────────────────

#[test]
fn finds_files_by_path_or_old_path_only_modified_renamed_and_deleted_files_have_a_base() {
    let change = change();
    let found = |file: &str| base_file_of(Some(&change), file);
    assert_eq!(found("src/app.ts").expect("a base")["status"], "modified");
    assert_eq!(
        found("src/before.ts").expect("a base")["path"],
        "src/moved.ts"
    );
    assert_eq!(found("src/old.ts").expect("a base")["status"], "deleted");
    assert!(found("src/added.ts").is_none());
    assert!(found("src/main.ts").is_none());
    assert_eq!(
        head_paths_of(Some(&change)),
        [
            "src/app.ts",
            "src/added.ts",
            "src/moved.ts",
            "test/app.test.ts"
        ]
    );
}

#[test]
fn checks_the_shape_full_shas_statuses_old_path_only_for_renames_whole_number_hunks_known_exclusions(
) {
    assert!(change_shape_issues(&change()).is_empty());
    let bad = change_shape_issues(&json!({
        "base": "abc",
        "head": head(),
        "files": [
            { "path": "a", "status": "moved", "hunks": [] },
            { "path": "a", "status": "renamed", "hunks": [{ "oldStart": 1 }] },
            { "path": "b", "status": "added", "oldPath": "c", "hunks": "x" },
            { "path": "d.html", "status": "modified", "hunks": [], "excluded": "oversized" },
            { "path": "e", "status": "modified", "hunks": [], "excluded": "huge" },
        ],
    }));
    assert_eq!(
        paths(&bad),
        [
            "change.base",
            "change.files[0].status",
            "change.files[1].path",
            "change.files[1].oldPath",
            "change.files[1].hunks[0]",
            "change.files[2].oldPath",
            "change.files[2].hunks",
            "change.files[4].excluded",
        ]
    );
    assert!(change_shape_issues(&json!("x"))[0]
        .message
        .contains("xpl change"));
}

#[test]
fn a_working_tree_record_has_the_index_commit_id_as_its_head_its_base_is_still_a_full_sha() {
    let worktree = with(
        with(change(), "head", json!("wt-35af5f4417")),
        "worktree",
        json!(true),
    );
    assert!(change_shape_issues(&worktree).is_empty());
    assert_eq!(describe_change(&worktree), "aaaaaaa..working tree");
    assert_eq!(
        describe_change(&record(worktree.clone())),
        "aaaaaaa..working tree"
    );
    assert_eq!(
        paths(&change_shape_issues(&with(
            with(change(), "head", json!("wt 35af")),
            "worktree",
            json!(true)
        ))),
        ["change.head"]
    );
    assert_eq!(
        paths(&change_shape_issues(&with(
            change(),
            "worktree",
            json!("yes")
        ))),
        ["change.worktree"]
    );
    assert_eq!(
        paths(&change_shape_issues(&with(
            worktree,
            "base",
            json!("wt-35af5f4417")
        ))),
        ["change.base"]
    );
}

// ─── Analysis ───────────────────────────────────────────────────────────────────────────────────

#[test]
fn a_rewritten_one_line_field_or_function_is_changed_while_a_pure_insertion_is_new() {
    let w = make_world(WorldDecl {
        files: vec![file("a.ts").text(
            "readonly signal: AbortSignal | undefined;\nfunction f() { return 2; }\nfunction added() {}",
        )],
        symbols: vec![
            sym("a.ts#signal", 1, 1).kind(SymbolKind::Variable),
            sym("a.ts#f", 2, 2).kind(SymbolKind::Function),
            sym("a.ts#added", 3, 3).kind(SymbolKind::Function),
        ],
        ..Default::default()
    });
    let change = one_file(
        "a.ts",
        json!([
            { "oldStart": 1, "oldLines": 1, "newStart": 1, "newLines": 1 },
            { "oldStart": 2, "oldLines": 1, "newStart": 2, "newLines": 1 },
            { "oldStart": 2, "oldLines": 0, "newStart": 3, "newLines": 1 },
        ]),
    );
    let analysis = analyze(&change, &w);
    let found: Vec<(&str, SymbolChange)> = analysis
        .symbols
        .iter()
        .map(|s| (s.id.as_str(), s.status))
        .collect();
    assert_eq!(
        found,
        [
            ("sym:a.ts#signal", SymbolChange::Changed),
            ("sym:a.ts#f", SymbolChange::Changed),
            ("sym:a.ts#added", SymbolChange::New),
        ]
    );
}

#[test]
fn follows_exactly_two_evidenced_calls_retaining_each_hop_and_excluding_unrelated_or_dynamic_uses()
{
    let names = [
        "changed",
        "wrapper",
        "caller",
        "unrelated",
        "outer",
        "dynamic",
    ];
    let w = make_world(WorldDecl {
        files: vec![file("app.ts").lines(12), file("app.test.ts").lines(1)],
        symbols: names
            .iter()
            .enumerate()
            .map(|(i, name)| {
                let start = i as i64 * 2 + 1;
                sym(&format!("app.ts#{name}"), start, start + 1).kind(SymbolKind::Function)
            })
            .collect(),
        refs: vec![
            reference("app.ts#wrapper", "app.ts#changed", 4).resolution(Resolution::Heuristic),
            reference("app.ts#caller", "app.ts#wrapper", 6).resolution(Resolution::Precise),
            reference("app.ts#outer", "app.ts#caller", 10),
            reference("app.ts#dynamic", "app.ts#wrapper", 12).kind(ReferenceKind::Read),
            reference("app.ts#unrelated", "app.ts#dynamic", 8),
            reference("app.ts#changed", "app.ts#wrapper", 2),
            reference("app.ts#wrapper", "app.ts#wrapper", 4),
            reference("app.test.ts#", "app.ts#wrapper", 1),
        ],
        ..Default::default()
    });
    let change = one_file(
        "app.ts",
        json!([{ "oldStart": 2, "oldLines": 1, "newStart": 2, "newLines": 1 }]),
    );
    let analysis = analyze_change(&change, &w.model, None);
    let changed = &analysis.symbols[0];
    let callers: Vec<&str> = changed.callers.iter().map(|c| c.id.as_str()).collect();
    assert_eq!(callers, ["sym:app.ts#wrapper"]);
    assert_eq!(
        serde_json::to_value(&changed.indirect_calls).expect("JSON"),
        json!({
            "paths": [
                [
                    {
                        "from": "app.ts#caller",
                        "to": "app.ts#wrapper",
                        "kind": "call",
                        "site": { "startLine": 6, "endLine": 6, "startCol": 5, "endCol": 30 },
                        "resolution": "precise",
                    },
                    {
                        "from": "app.ts#wrapper",
                        "to": "app.ts#changed",
                        "kind": "call",
                        "site": { "startLine": 4, "endLine": 4, "startCol": 5, "endCol": 30 },
                        "resolution": "heuristic",
                    },
                ],
            ],
            "truncated": false,
        })
    );
}

#[test]
fn bounds_the_extra_hop_results_and_inspection_work_reporting_incomplete_results() {
    let change = one_file(
        "app.ts",
        json!([{ "oldStart": 1, "oldLines": 1, "newStart": 1, "newLines": 1 }]),
    );
    let world_with = |noise: i64, count: i64| {
        let mut symbols = vec![sym("app.ts#changed", 1, 1), sym("app.ts#wrapper", 2, 2)];
        symbols.extend((0..count).map(|i| sym(&format!("app.ts#caller{i}"), i + 3, i + 3)));
        let mut refs: Vec<RefDecl> = (0..noise)
            .map(|i| reference("app.ts#wrapper", "app.ts#changed", i + 1).kind(ReferenceKind::Read))
            .collect();
        refs.push(reference("app.ts#wrapper", "app.ts#changed", 2));
        refs.extend(
            (0..count).map(|i| reference(&format!("app.ts#caller{i}"), "app.ts#wrapper", i + 3)),
        );
        make_world(WorldDecl {
            files: vec![file("app.ts").lines(1100)],
            symbols,
            refs,
            ..Default::default()
        })
    };
    let indirect = |noise: i64, count: i64| {
        analyze_change(&change, &world_with(noise, count).model, None)
            .symbols
            .remove(0)
            .indirect_calls
    };
    let result = indirect(0, 101);
    assert_eq!(result.paths.len(), 100);
    assert!(result.truncated);
    assert!(!indirect(0, 100).truncated);
    let flooded = indirect(1001, 101);
    assert!(flooded.paths.is_empty());
    assert!(flooded.truncated);
}

fn analysis() -> ChangeAnalysis {
    analyze(&record(change()), &world())
}

#[test]
fn lists_the_files_with_their_line_counts() {
    let analysis = analysis();
    let files: Vec<Value> = analysis
        .files
        .iter()
        .map(|f| json!([f.path, f.status, f.added, f.removed, f.test]))
        .collect();
    assert_eq!(
        Value::Array(files),
        json!([
            ["src/app.ts", "modified", 5, 1, false],
            ["src/added.ts", "added", 5, 0, false],
            ["src/moved.ts", "renamed", 0, 0, false],
            ["src/old.ts", "deleted", 0, 3, false],
            ["test/app.test.ts", "modified", 9, 0, true],
        ])
    );
    assert_eq!(
        serde_json::to_value(analysis.totals).expect("JSON"),
        json!({ "files": 5, "added": 19, "removed": 4 })
    );
}

#[test]
fn finds_the_changed_symbols_new_when_every_line_was_added_a_comment_between_methods_counts_for_nothing(
) {
    let analysis = analysis();
    let symbols: Vec<Value> = analysis
        .symbols
        .iter()
        .map(|s| json!([s.id, s.status, s.lines]))
        .collect();
    assert_eq!(
        Value::Array(symbols),
        json!([
            ["sym:src/app.ts#App.serve", "changed", [5]],
            ["sym:src/app.ts#App.helper", "new", [10, 11, 12]],
        ])
    );
}

#[test]
fn gives_direct_callers_outside_tests_and_the_tests_that_reference_a_symbol() {
    let analysis = analysis();
    let serve = &analysis.symbols[0];
    let callers: Vec<Value> = serve
        .callers
        .iter()
        .map(|c| json!([c.id, c.lines]))
        .collect();
    assert_eq!(
        Value::Array(callers),
        json!([["sym:src/main.ts#main", [3]]])
    );
    assert_eq!(serve.tests.len(), 1);
    assert_eq!(
        (serve.tests[0].id.as_str(), serve.tests[0].refs),
        ("sym:test/app.test.ts#serves", 1)
    );
    assert_eq!(serve.tests[0].via, None);
    let helper = &analysis.symbols[1];
    // the caller is part of the change itself
    assert_eq!(helper.callers.len(), 1);
    assert_eq!(helper.callers[0].id, "sym:src/app.ts#App.serve");
    assert_eq!(helper.callers[0].changed, Some(SymbolChange::Changed));
}

#[test]
fn a_test_reaches_a_symbol_through_one_of_its_callers_or_by_building_the_class_of_a_method() {
    let analysis = analysis();
    // `serves` calls App.serve, which calls the changed App.helper: one call between them
    let helper = &analysis.symbols[1];
    assert_eq!(helper.tests.len(), 1);
    assert_eq!(helper.tests[0].id, "sym:test/app.test.ts#serves");
    assert_eq!(helper.tests[0].via, Some(TestVia::Call));
    assert_eq!(
        helper.tests[0].through.as_deref(),
        Some("sym:src/app.ts#App.serve")
    );
    assert!(analysis.untested.is_empty());
    // a test that only builds App may run the method: a guess
    let builds = make_world(WorldDecl {
        commit: Some("bbbbbbb".to_string()),
        files: vec![
            file("src/app.ts").text(&app()),
            file("test/app.test.ts").lines(30),
        ],
        symbols: vec![
            sym("src/app.ts#App", 1, 17).kind(SymbolKind::Class),
            sym("src/app.ts#App.serve", 3, 7),
            sym("src/app.ts#App.helper", 10, 12),
            sym("test/app.test.ts#serves", 2, 10).kind(SymbolKind::Function),
        ],
        refs: vec![reference("test/app.test.ts#serves", "src/app.ts#App", 3)],
    });
    let result = analyze(&record(change()), &builds);
    let tests = &result.symbols[1].tests;
    assert_eq!(tests.len(), 1);
    assert_eq!(
        (tests[0].id.as_str(), tests[0].via, tests[0].refs),
        ("sym:test/app.test.ts#serves", Some(TestVia::Instance), 1)
    );
}

#[test]
fn lists_the_tests_the_change_touches_not_the_helpers_nested_in_them() {
    let analysis = analysis();
    let tests: Vec<(&str, SymbolChange)> = analysis
        .test_symbols
        .iter()
        .map(|s| (s.id.as_str(), s.status))
        .collect();
    assert_eq!(tests, [("sym:test/app.test.ts#helps", SymbolChange::New)]);
}

#[test]
fn a_method_run_through_an_instance_gets_the_code_that_builds_its_class_as_a_guess() {
    let w = world();
    let change = one_file(
        "src/app.ts",
        json!([{ "oldStart": 12, "oldLines": 1, "newStart": 15, "newLines": 1 }]),
    );
    let analysis = analyze(&change, &w);
    let call = &analysis.symbols[0];
    assert_eq!(call.id, "sym:src/app.ts#App.__call__");
    assert!(call.callers.is_empty());
    assert_eq!(call.via_instance.len(), 1);
    let builder = &call.via_instance[0];
    assert_eq!(builder.id, "sym:src/main.ts#main");
    assert_eq!(builder.via, Some(xpl_core::CallerVia::Instance));
    assert_eq!(builder.lines, [2]);
    // a test that builds the class counts (the import of the whole file does not add a second entry)
    assert_eq!(call.tests.len(), 1);
    assert_eq!(call.tests[0].id, "sym:test/app.test.ts#serves");
    assert_eq!(call.tests[0].via, Some(TestVia::Instance));
}

#[test]
fn a_variables_users_are_its_readers_module_level_lines_are_reported_apart() {
    let w = world();
    let change = one_file(
        "src/app.ts",
        json!([
            { "oldStart": 16, "oldLines": 1, "newStart": 19, "newLines": 1 },
            { "oldStart": 17, "oldLines": 0, "newStart": 20, "newLines": 1 },
        ]),
    );
    let result = analyze(&change, &w);
    let ids: Vec<&str> = result.symbols.iter().map(|s| s.id.as_str()).collect();
    assert_eq!(ids, ["sym:src/app.ts#LIMIT"]);
    let callers = &result.symbols[0].callers;
    assert_eq!(callers.len(), 1);
    assert_eq!(callers[0].id, "sym:src/main.ts#main");
    assert_eq!(callers[0].kinds, [ReferenceKind::Read]);
    assert_eq!(result.files[0].outside, [20]);
}

// ─── Base anchors ───────────────────────────────────────────────────────────────────────────────

fn make_base(w: &World, input: Value, change: Option<&Value>) -> Result<xpl_core::Anchor, String> {
    make_anchor(
        &input,
        &w.model,
        &texts(w),
        &MakeAnchorOptions {
            change,
            ..Default::default()
        },
    )
}

#[test]
fn are_made_from_find_or_a_span_in_the_base_file_store_the_base_lines_and_commit() {
    let w = world();
    let change = change();
    let made = make_base(
        &w,
        json!({ "file": "src/app.ts", "at": "base", "find": "return 0;", "role": "usage" }),
        Some(&change),
    )
    .expect("an anchor");
    assert_eq!(
        stored(&made),
        json!({
            "file": "src/app.ts",
            "at": "base",
            "span": { "from": 4, "to": 4 },
            "role": "usage",
            "hash": made.hash,
            "resolved": { "commit": base(), "range": { "startLine": 5, "endLine": 5 }, "status": "ok" },
        })
    );
    // a renamed file may be named by its old path; it is stored under its new one
    let renamed = make_base(
        &w,
        json!({ "file": "src/before.ts", "at": "base", "span": { "from": 1, "to": 2 }, "role": "definition" }),
        Some(&change),
    )
    .expect("an anchor");
    assert_eq!(renamed.file, "src/moved.ts");
    // a deleted file has a base too, but no head
    assert!(make_base(
        &w,
        json!({ "file": "src/old.ts", "at": "base", "find": "gone", "role": "usage" }),
        Some(&change)
    )
    .is_ok());
}

#[test]
fn are_rejected_with_a_plain_reason_no_record_a_symbol_an_added_or_unchanged_file_a_miss() {
    let w = world();
    let change = change();
    let err = |mut input: Value, change: Option<&Value>| {
        input["role"] = json!("usage");
        input["at"] = json!("base");
        make_base(&w, input, change).err().unwrap_or_default()
    };
    assert!(
        err(json!({ "file": "src/app.ts", "find": "return 0;" }), None)
            .contains("no change record")
    );
    assert!(err(
        json!({ "file": "src/app.ts", "symbol": "App.serve" }),
        Some(&change)
    )
    .contains("cannot name a symbol"));
    assert!(err(
        json!({ "file": "src/added.ts", "span": { "from": 0, "to": 0 } }),
        Some(&change)
    )
    .contains("was added"));
    assert!(err(
        json!({ "file": "src/main.ts", "span": { "from": 0, "to": 0 } }),
        Some(&change)
    )
    .contains("anchor it without \"at\""));
    assert!(err(
        json!({ "file": "src/app.ts", "find": "helper()" }),
        Some(&change)
    )
    .contains("xpl show --at base"));
    assert!(err(
        json!({ "file": "src/app.ts", "span": { "from": 30, "to": 31 } }),
        Some(&change)
    )
    .contains("offsets 0..16"));
    let head = make_base(
        &w,
        json!({ "file": "src/app.ts", "at": "head", "role": "usage" }),
        None,
    );
    assert!(head
        .expect_err("at: head")
        .contains("anchor.at must be \"base\""));
}

#[test]
fn resolve_against_the_record_ok_moved_after_a_new_base_missing_without_a_record() {
    let w = world();
    let change = change();
    let made = make_base(
        &w,
        json!({ "file": "src/app.ts", "at": "base", "find": "return 0;", "role": "usage" }),
        Some(&change),
    )
    .expect("an anchor");
    let anchor = stored(&made);
    assert_eq!(
        resolve_with(&anchor, &w.model, &texts(&w), Some(&change))
            .expect("no TypeError")
            .status,
        AnchorStatus::Ok
    );
    assert_eq!(
        resolve_with(&anchor, &w.model, &texts(&w), None)
            .expect("no TypeError")
            .status,
        AnchorStatus::Missing
    );
    // another base, where the same line sits two lines lower
    let other = "c".repeat(40);
    let shifted = TextCache::with_text_at(
        |file| w.texts.get(file).cloned(),
        |commit, path| {
            (commit == other && path == "src/app.ts").then(|| format!("x\ny\n{}", app_base()))
        },
    );
    let moved = resolve_with(
        &anchor,
        &w.model,
        &shifted,
        Some(&with(change.clone(), "base", json!(other))),
    )
    .expect("no TypeError");
    assert_eq!(moved.status, AnchorStatus::Moved);
    assert_eq!(moved.span, Some(Span { from: 6, to: 6 }));
    // gone from the base: drifted
    let gone = TextCache::with_text_at(
        |file| w.texts.get(file).cloned(),
        |_, _| Some(text_with(17, &[])),
    );
    assert_eq!(
        resolve_with(&anchor, &w.model, &gone, Some(&change))
            .expect("no TypeError")
            .status,
        AnchorStatus::Drifted
    );
}

// ─── Compared with TypeScript: tests/golden/source.cases.json ───────────────────────────────────

const CASES: &str = "source.cases.json";

#[test]
fn golden_short_sha_and_the_constants_are_typescripts() {
    for case in golden_list(CASES, "change.shas") {
        assert_eq!(
            json!(xpl_core::short_sha(case[0].as_str().expect("a sha"))),
            case[1]
        );
    }
    let constants = golden_list(CASES, "change.constants").remove(0);
    assert_eq!(json!(xpl_core::CHANGE_STATUSES), constants["statuses"]);
    assert_eq!(
        json!(xpl_core::INSTANCE_ENTRY_METHODS),
        constants["instanceEntryMethods"]
    );
    assert_eq!(
        json!(xpl_core::CONSTRUCTOR_METHODS),
        constants["constructorMethods"]
    );
    assert_eq!(json!(xpl_core::ANCHOR_ROLES), constants["anchorRoles"]);
    assert_eq!(
        json!(xpl_core::NO_CHANGE_RECORD),
        constants["noChangeRecord"]
    );
}

#[test]
fn golden_change_shape_issues_answers_as_typescript_does_on_loose_values() {
    let mut differences = Differences::default();
    for case in golden_list(CASES, "change.shapes") {
        differences.same_text(
            || format!("changeShapeIssues({})", case[0]),
            &json!(change_shape_issues(&case[0])),
            &case[1],
        );
    }
    differences.finish();
}

#[test]
fn golden_the_helpers_that_read_a_record_answer_as_typescript_does() {
    let mut differences = Differences::default();
    for case in golden_list(CASES, "change.records") {
        let change = Some(&case["change"]).filter(|change| !change.is_null());
        let what = |name: &str| format!("{name} of {}", case["change"]);
        if let Some(change) = change {
            differences.same(
                || what("describeChange"),
                &json!(describe_change(change)),
                &case["describe"],
            );
            differences.same(
                || what("changeHeadText"),
                &json!(xpl_core::change_head_text(change)),
                &case["headText"],
            );
            // the typed record reads the same
            let typed = record(change.clone());
            differences.same(
                || what("describeChange, typed"),
                &json!(describe_change(&typed)),
                &case["describe"],
            );
            for entry in case["matches"].as_array().expect("matches") {
                let commit = entry[0].as_str().expect("a commit");
                differences.same(
                    || format!("changeMatchesIndex({commit}) of {change}"),
                    &json!(xpl_core::change_matches_index(change, commit)),
                    &entry[1],
                );
            }
        }
        differences.same(
            || what("baseVersionFiles"),
            &json!(xpl_core::base_version_files(change)),
            &case["baseVersionFiles"],
        );
        differences.same(
            || what("headPathsOf"),
            &json!(head_paths_of(change)),
            &case["headPaths"],
        );
        for entry in case["files"].as_array().expect("files") {
            let file = entry["file"].as_str().expect("a file");
            let found = xpl_core::changed_file(change, file);
            let actual = json!({
                "file": file,
                "changed": found,
                "base": base_file_of(change, file),
                "hasBase": found.map(xpl_core::has_base_version),
                "basePath": found.map(xpl_core::base_path_of),
                "noBase": change.map(|change| xpl_core::describe_no_base(change, file)),
            });
            differences.same(|| format!("{file} in {}", case["change"]), &actual, entry);
        }
    }
    differences.finish();
}

/// The value with every range written in the order the typed `Range` has. TypeScript's test helper writes
/// the site of a reference as `{startLine, endLine, startCol, endCol}`; the indexer and Rust write the
/// columns next to their lines.
fn ranges_as_typed(value: &Value) -> Value {
    match value {
        Value::Array(items) => Value::Array(items.iter().map(ranges_as_typed).collect()),
        Value::Object(fields)
            if fields.contains_key("startLine") && fields.contains_key("endLine") =>
        {
            json!(serde_json::from_value::<xpl_core::Range>(value.clone()).expect("a range"))
        }
        Value::Object(fields) => Value::Object(
            fields
                .iter()
                .map(|(key, value)| (key.clone(), ranges_as_typed(value)))
                .collect(),
        ),
        other => other.clone(),
    }
}

#[test]
fn golden_analyze_change_answers_as_typescript_does() {
    let model = model_of(&golden_list(CASES, "change.index").remove(0));
    let texts = golden_list(CASES, "change.texts").remove(0);
    let mut differences = Differences::default();
    for case in golden_list(CASES, "change.analyses") {
        let change = record(case[0].clone());
        let read = |file: &str| text_in(&texts, file);
        let with_text = case[1].as_bool().expect("a flag");
        let analysis = analyze_change(&change, &model, if with_text { Some(&read) } else { None });
        differences.same_text(
            || format!("analyzeChange({}), text: {with_text}", case[0]),
            &json!(analysis),
            &ranges_as_typed(&case[2]),
        );
    }
    for case in golden_list(CASES, "change.statusOfRange") {
        let file: xpl_core::ChangedFile =
            serde_json::from_value(case[0].clone()).expect("a changed file");
        let range: xpl_core::Range = serde_json::from_value(case[1].clone()).expect("a range");
        differences.same(
            || format!("changeStatusOfRange({}, {})", case[0], case[1]),
            &json!(xpl_core::change_status_of_range(&file, &range)),
            &case[2],
        );
    }
    differences.finish();
}

// ─── Compared with TypeScript on the real indexes: tests/golden/<name>.source.json ──────────────

#[test]
fn golden_analyze_change_answers_as_typescript_does_on_the_real_indexes() {
    let mut differences = Differences::default();
    for source in golden_sources() {
        for case in source.list("analyses") {
            let record: ChangeRecord =
                serde_json::from_value(case[0].clone()).expect("a change record");
            let reader = case[1].as_str().expect("a reader");
            let read = |file: &str| source.read(reader, file);
            let analysis = analyze_change(
                &record,
                &source.index,
                (reader != "none").then_some(&read as &xpl_core::GetText<'_>),
            );
            differences.same_text(
                || {
                    format!(
                        "analyzeChange of {} files in {}, {reader} texts",
                        record.files.len(),
                        source.name
                    )
                },
                &json!(analysis),
                &case[2],
            );
        }
        for case in source.list("statusOfRange") {
            let file: xpl_core::ChangedFile =
                serde_json::from_value(case[0].clone()).expect("a changed file");
            let range: xpl_core::Range = serde_json::from_value(case[1].clone()).expect("a range");
            differences.same(
                || {
                    format!(
                        "changeStatusOfRange({}, {}) in {}",
                        case[0], case[1], source.name
                    )
                },
                &json!(xpl_core::change_status_of_range(&file, &range)),
                &case[2],
            );
        }
    }
    differences.finish();
}
