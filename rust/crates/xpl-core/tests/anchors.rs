//! Port of `packages/core/test/anchors.test.ts`, and the comparison with TypeScript on real explainers
//! (`tests/golden/<name>.source.json`) and on loose input (`tests/golden/source.cases.json`).
//!
//! TypeScript's `resolveAnchor(anchor, index, getText)` takes an index or a model, and a reader or a cache.
//! The Rust one takes the model and a `TextCache`; the helpers below build them.

mod common;

use std::cell::Cell;

use common::*;
use serde_json::{json, Value};
use xpl_core::{
    collect_anchors, hash_text, make_anchor, reresolve_explainer, resolve_anchor, Anchor,
    AnchorOwner, AnchorStatus, Concept, Edge, Explainer, IndexModel, Node, Origin, Provenance,
    Range, ResolveOptions, ResolveReport, ResolvedAnchor, SequenceStep, SequenceView, Span,
    StepKind, SymbolKind, TextCache,
};

const V1: [&str; 17] = [
    "import { x } from './x';",   //   1
    "",                           //   2
    "export class Runner {",      //   3
    "  run(job) {",               //   4
    "    const a = 1;",           //   5
    "    const b = 2;",           //   6
    "    if (a > b) {",           //   7
    "      retry(job);",          //   8
    "      log('retrying');",     //   9
    "    }",                      //   10
    "    return a + b;",          //   11
    "  }",                        //   12
    "}",                          //   13
    "",                           //   14
    "export function helper() {", //   15
    "  return 42;",               //   16
    "}",                          //   17
];

fn v1_symbols() -> Vec<SymbolDecl> {
    vec![
        sym("src/a.ts#Runner", 3, 13).kind(SymbolKind::Class),
        sym("src/a.ts#Runner.run", 4, 12),
        sym("src/a.ts#helper", 15, 17).kind(SymbolKind::Function),
    ]
}

fn world_at<S: AsRef<str>>(lines: &[S], symbols: Vec<SymbolDecl>, commit: &str) -> World {
    let text = lines
        .iter()
        .map(AsRef::as_ref)
        .collect::<Vec<&str>>()
        .join("\n");
    make_world(WorldDecl {
        commit: Some(commit.to_string()),
        files: vec![file("src/a.ts").text(&text)],
        symbols,
        ..Default::default()
    })
}

fn world<S: AsRef<str>>(lines: &[S], symbols: Vec<SymbolDecl>) -> World {
    world_at(lines, symbols, "c1")
}

fn v1() -> World {
    world(&V1, v1_symbols())
}

/// An anchor over `Runner.run` offsets 4..5 (lines 8-9 of v1): the retry call and the log call.
fn span_anchor(v1: &World) -> Anchor {
    anchor(
        v1,
        json!({ "file": "src/a.ts", "symbol": "Runner.run", "span": { "from": 4, "to": 5 }, "role": "call-site" }),
    )
}

fn lines(start_line: i64, end_line: i64) -> Range {
    Range {
        start_line,
        start_col: None,
        end_line,
        end_col: None,
    }
}

fn span(from: i64, to: i64) -> Option<Span> {
    Some(Span { from, to })
}

/// `resolveAnchor(anchor, w.index, w.getText)`.
fn resolve(anchor: &Anchor, w: &World) -> ResolvedAnchor {
    resolve_value(&stored(anchor), w)
}

fn resolve_value(anchor: &Value, w: &World) -> ResolvedAnchor {
    resolve_anchor(anchor, &w.model, &world_texts(w), None).expect("no TypeError")
}

/// `resolveAnchor(anchor, w.index, getText)`.
fn resolve_reading(
    anchor: &Anchor,
    w: &World,
    get_text: impl Fn(&str) -> Option<String>,
) -> ResolvedAnchor {
    resolve_anchor(&stored(anchor), &w.model, &TextCache::new(get_text), None)
        .expect("no TypeError")
}

/// The anchor without its cached resolution: `const { resolved, ...bare } = a`.
fn bare(anchor: &Anchor) -> Anchor {
    Anchor {
        resolved: None,
        ..anchor.clone()
    }
}

fn make_in(w: &World, input: Value) -> Result<Anchor, String> {
    make_anchor(&input, &w.model, &world_texts(w), &Default::default())
}

fn reason(resolved: &ResolvedAnchor) -> &str {
    resolved.reason.as_deref().unwrap_or("")
}

// ─── resolveAnchor: whole symbols and files ─────────────────────────────────────────────────────

#[test]
fn checks_working_tree_text_rather_than_trusting_a_stale_index_hash() {
    let v1 = v1();
    let symbol = anchor(
        &v1,
        json!({ "file": "src/a.ts", "symbol": "Runner.run", "role": "definition" }),
    );
    let file = anchor(&v1, json!({ "file": "src/a.ts", "role": "definition" }));
    let changed = V1.join("\n").replace("return a + b", "return a * b");
    assert_eq!(
        resolve_reading(&symbol, &v1, |_| Some(changed.clone())).status,
        AnchorStatus::Drifted
    );
    // Appended lines lie beyond the old file range and must still change a whole-file anchor.
    assert_eq!(
        resolve_reading(&file, &v1, |_| Some(V1.join("\n") + "\nnewCode();")).status,
        AnchorStatus::Drifted
    );
    let unread = resolve_reading(&symbol, &v1, |_| None);
    assert_eq!(unread.status, AnchorStatus::Drifted);
    assert!(reason(&unread).contains("cannot read"));
    let made = make_anchor(
        &json!({ "file": "src/a.ts", "symbol": "Runner.run", "role": "definition" }),
        &v1.model,
        &TextCache::new(|_| Some(changed.clone())),
        &Default::default(),
    );
    assert!(made.expect_err("a stale index").contains("run `xpl index`"));
}

#[test]
fn detects_a_python_return_moving_into_a_conditional_and_refuses_legacy_hashes() {
    let text = "def f(flag):\n    if flag:\n        return 1\n    return 2";
    let python = |text: &str| {
        make_world(WorldDecl {
            files: vec![file("f.py").text(text)],
            symbols: vec![sym("f.py#f", 1, 4).kind(SymbolKind::Function)],
            ..Default::default()
        })
    };
    let before = python(text);
    let made = make_in(
        &before,
        json!({ "file": "f.py", "symbol": "f", "role": "definition" }),
    )
    .expect("an anchor");
    let after = python(&text.replace("    return 2", "        return 2"));
    assert_eq!(resolve(&made, &after).status, AnchorStatus::Drifted);
    let legacy = Anchor {
        hash: "sha256:legacy".to_string(),
        ..made
    };
    let resolved = resolve(&legacy, &before);
    assert_eq!(resolved.status, AnchorStatus::Drifted);
    assert!(reason(&resolved).contains("legacy"));
}

#[test]
fn is_ok_when_the_symbol_hash_matches_no_cache() {
    let v1 = v1();
    let a = anchor(
        &v1,
        json!({ "file": "src/a.ts", "symbol": "Runner.run", "role": "definition" }),
    );
    let r = resolve(&bare(&a), &v1);
    assert_eq!(r.status, AnchorStatus::Ok);
    assert_eq!(r.range, lines(4, 12));
    assert_eq!(r.hash, a.hash);
}

#[test]
fn is_ok_when_the_cached_range_still_matches() {
    let v1 = v1();
    let a = anchor(
        &v1,
        json!({ "file": "src/a.ts", "symbol": "Runner.run", "role": "definition" }),
    );
    assert_eq!(resolve(&a, &v1).status, AnchorStatus::Ok);
}

#[test]
fn is_moved_when_the_text_is_unchanged_but_the_symbol_sits_elsewhere() {
    let v1 = v1();
    let a = anchor(
        &v1,
        json!({ "file": "src/a.ts", "symbol": "Runner.run", "role": "definition" }),
    );
    let mut rows = vec!["// new", "// new"];
    rows.extend(V1);
    let shifted = world(
        &rows,
        vec![
            sym("src/a.ts#Runner", 5, 15).kind(SymbolKind::Class),
            sym("src/a.ts#Runner.run", 6, 14),
            sym("src/a.ts#helper", 17, 19).kind(SymbolKind::Function),
        ],
    );
    let r = resolve(&a, &shifted);
    assert_eq!(r.status, AnchorStatus::Moved);
    assert_eq!(r.range, lines(6, 14));
    assert_eq!(r.hash, a.hash);
}

#[test]
fn is_drifted_when_the_symbol_text_changed() {
    let v1 = v1();
    let a = anchor(
        &v1,
        json!({ "file": "src/a.ts", "symbol": "Runner.run", "role": "definition" }),
    );
    let rows: Vec<&str> = V1
        .iter()
        .map(|l| {
            if l.contains("return a + b") {
                "    return a * b;"
            } else {
                l
            }
        })
        .collect();
    let edited = world(&rows, v1_symbols());
    let r = resolve(&a, &edited);
    assert_eq!(r.status, AnchorStatus::Drifted);
    assert_eq!(r.range, lines(4, 12));
    assert_eq!(
        r.hash,
        edited
            .model
            .symbol("src/a.ts#Runner.run")
            .expect("the symbol")
            .hash
    );
    assert_ne!(r.hash, a.hash);
    assert!(reason(&r).contains("changed"));
}

#[test]
fn reports_indentation_changes_as_drift() {
    let v1 = v1();
    let a = anchor(
        &v1,
        json!({ "file": "src/a.ts", "symbol": "Runner.run", "role": "definition" }),
    );
    let rows: Vec<String> = V1
        .iter()
        .map(|l| {
            if l.starts_with("  ") {
                format!("\t{l}")
            } else {
                l.to_string()
            }
        })
        .collect();
    let reindented = world(&rows, v1_symbols());
    assert_eq!(resolve(&a, &reindented).status, AnchorStatus::Drifted);
}

fn other_world() -> World {
    make_world(WorldDecl {
        files: vec![file("src/b.ts").lines(3)],
        ..Default::default()
    })
}

#[test]
fn is_missing_when_the_file_is_gone_keeping_the_previous_range() {
    let v1 = v1();
    let a = anchor(
        &v1,
        json!({ "file": "src/a.ts", "symbol": "Runner.run", "role": "definition" }),
    );
    let r = resolve(&a, &other_world());
    assert_eq!(r.status, AnchorStatus::Missing);
    assert_eq!(r.range, lines(4, 12));
    assert_eq!(r.hash, "");
    assert!(reason(&r).contains("src/a.ts"));
}

#[test]
fn is_missing_when_the_symbol_is_gone_with_a_suggestion() {
    let v1 = v1();
    let a = anchor(
        &v1,
        json!({ "file": "src/a.ts", "symbol": "Runner.run", "role": "definition" }),
    );
    let renamed = world(
        &V1,
        vec![
            sym("src/a.ts#Runner", 3, 13).kind(SymbolKind::Class),
            sym("src/a.ts#Runner.execute", 4, 12),
        ],
    );
    let r = resolve(&a, &renamed);
    assert_eq!(r.status, AnchorStatus::Missing);
    assert!(reason(&r).contains("Runner.run"));
    let moved = world(
        &V1,
        vec![
            sym("src/a.ts#Runner", 3, 13).kind(SymbolKind::Class),
            sym("src/a.ts#Other.run", 4, 12),
        ],
    );
    assert!(reason(&resolve(&a, &moved)).contains(
        "Did you mean: sym:src/a.ts#Other.run (anchor: file: \"src/a.ts\", symbol: \"Other.run\")"
    ));
}

#[test]
fn missing_without_a_previous_range_reports_0_0() {
    let v1 = v1();
    let a = anchor(
        &v1,
        json!({ "file": "src/a.ts", "symbol": "helper", "role": "definition" }),
    );
    assert_eq!(resolve(&bare(&a), &other_world()).range, lines(0, 0));
}

#[test]
fn resolves_whole_file_anchors_against_the_file_hash() {
    let v1 = v1();
    let a = anchor(&v1, json!({ "file": "src/a.ts", "role": "config" }));
    assert_eq!(a.hash, v1.model.file("src/a.ts").expect("the file").hash);
    let r = resolve(&a, &v1);
    assert_eq!((r.status, r.range), (AnchorStatus::Ok, lines(1, 17)));
    let mut rows = V1.to_vec();
    rows.push("// tail");
    let edited = world(&rows, v1_symbols());
    assert_eq!(resolve(&a, &edited).status, AnchorStatus::Drifted);
    assert_eq!(resolve(&bare(&a), &v1).status, AnchorStatus::Ok);
}

// ─── resolveAnchor: spans ───────────────────────────────────────────────────────────────────────

#[test]
fn is_ok_at_the_expected_position() {
    let v1 = v1();
    let a = span_anchor(&v1);
    assert_eq!(a.resolved.as_ref().expect("a cache").range, lines(8, 9));
    let r = resolve(&a, &v1);
    assert_eq!(
        (r.status, r.range, &r.hash),
        (AnchorStatus::Ok, lines(8, 9), &a.hash)
    );
}

#[test]
fn is_moved_when_lines_were_inserted_above_the_span_inside_the_symbol() {
    let v1 = v1();
    let a = span_anchor(&v1);
    let mut inserted = V1[..6].to_vec();
    inserted.extend(["    const c = 3;", "    const d = 4;", "    const e = 5;"]);
    inserted.extend(&V1[6..]);
    let after = world(
        &inserted,
        vec![
            sym("src/a.ts#Runner", 3, 16).kind(SymbolKind::Class),
            sym("src/a.ts#Runner.run", 4, 15),
            sym("src/a.ts#helper", 18, 20).kind(SymbolKind::Function),
        ],
    );
    let r = resolve(&a, &after);
    assert_eq!(r.status, AnchorStatus::Moved);
    assert_eq!(r.range, lines(11, 12));
    assert_eq!(r.span, span(7, 8));
    assert_eq!(r.hash, a.hash);
}

#[test]
fn reports_blank_lines_inserted_inside_the_span_as_drift() {
    let v1 = v1();
    let a = span_anchor(&v1);
    let mut blanks = V1[..8].to_vec();
    blanks.extend(["", ""]);
    blanks.extend(&V1[8..]);
    let after = world(
        &blanks,
        vec![
            sym("src/a.ts#Runner", 3, 15).kind(SymbolKind::Class),
            sym("src/a.ts#Runner.run", 4, 14),
            sym("src/a.ts#helper", 17, 19).kind(SymbolKind::Function),
        ],
    );
    let r = resolve(&a, &after);
    assert_eq!(r.status, AnchorStatus::Drifted);
    assert_eq!(r.range, lines(8, 9));
    assert_eq!(r.span, None);
    assert_ne!(r.hash, a.hash);
}

#[test]
fn is_moved_when_the_symbol_moved_but_the_span_offsets_still_hold() {
    let v1 = v1();
    let a = span_anchor(&v1);
    let mut rows = vec!["// x", "// y"];
    rows.extend(V1);
    let shifted = world(
        &rows,
        vec![
            sym("src/a.ts#Runner", 5, 15).kind(SymbolKind::Class),
            sym("src/a.ts#Runner.run", 6, 14),
            sym("src/a.ts#helper", 17, 19).kind(SymbolKind::Function),
        ],
    );
    let r = resolve(&a, &shifted);
    assert_eq!(r.status, AnchorStatus::Moved);
    assert_eq!(r.range, lines(10, 11));
    assert_eq!(r.span, None);
    assert_eq!(resolve(&bare(&a), &shifted).status, AnchorStatus::Ok);
}

#[test]
fn is_drifted_when_the_text_in_the_span_changed_and_is_nowhere_else() {
    let v1 = v1();
    let a = span_anchor(&v1);
    let rows: Vec<&str> = V1
        .iter()
        .map(|l| {
            if l.contains("retry(job)") {
                "      retry(job, 2);"
            } else {
                l
            }
        })
        .collect();
    let edited = world(&rows, v1_symbols());
    let r = resolve(&a, &edited);
    assert_eq!(r.status, AnchorStatus::Drifted);
    assert_eq!(r.range, lines(8, 9));
    assert_eq!(r.span, None);
    assert_ne!(r.hash, a.hash);
    assert!(reason(&r).contains("src/a.ts#Runner.run +4..5"));
}

#[test]
fn clamps_the_expected_range_to_the_region_when_the_symbol_got_shorter() {
    let v1 = v1();
    let a = anchor(
        &v1,
        json!({ "file": "src/a.ts", "symbol": "Runner.run", "span": { "from": 7, "to": 8 }, "role": "usage" }),
    );
    let mut rows = V1[..8].to_vec();
    rows.extend(["  }", "}"]);
    let shorter = world(
        &rows,
        vec![
            sym("src/a.ts#Runner", 3, 10).kind(SymbolKind::Class),
            sym("src/a.ts#Runner.run", 4, 9),
        ],
    );
    let r = resolve(&a, &shorter);
    assert_eq!(r.status, AnchorStatus::Drifted);
    assert!(r.range.end_line <= 9);
    assert!(r.range.start_line >= 4);
}

#[test]
fn resolves_file_relative_spans_no_symbol_and_re_finds_them_after_insertions() {
    let v1 = v1();
    let a = anchor(
        &v1,
        json!({ "file": "src/a.ts", "span": { "from": 14, "to": 16 }, "role": "config" }),
    );
    assert_eq!(a.resolved.as_ref().expect("a cache").range, lines(15, 17));
    assert_eq!(resolve(&a, &v1).status, AnchorStatus::Ok);
    let mut rows = vec!["// a", "// b", "// c"];
    rows.extend(V1);
    let after = world(
        &rows,
        vec![
            sym("src/a.ts#Runner", 6, 16).kind(SymbolKind::Class),
            sym("src/a.ts#Runner.run", 7, 15),
            sym("src/a.ts#helper", 18, 20).kind(SymbolKind::Function),
        ],
    );
    let r = resolve(&a, &after);
    assert_eq!(r.status, AnchorStatus::Moved);
    assert_eq!(r.range, lines(18, 20));
    assert_eq!(r.span, span(17, 19));
}

#[test]
fn prefers_the_match_nearest_to_the_expected_position() {
    let rows = [
        "x",
        "target();",
        "y",
        "y",
        "y",
        "target();",
        "z",
        "z",
        "z",
        "z",
        "target();",
        "w",
    ];
    let before = world(&rows, vec![]);
    let a = anchor(
        &before,
        json!({ "file": "src/a.ts", "span": { "from": 5, "to": 5 }, "role": "usage" }),
    );
    assert_eq!(a.resolved.as_ref().expect("a cache").range.start_line, 6);
    // Delete the first target line: expected position 6 now holds "z"; nearest target is the one at 5.
    let mut fewer = rows.to_vec();
    fewer.remove(1);
    let after = world(&fewer, vec![]);
    let r = resolve(&a, &after);
    assert_eq!(r.status, AnchorStatus::Moved);
    assert_eq!(r.range.start_line, 5);
    assert_eq!(r.span, span(4, 4));
}

#[test]
fn breaks_distance_ties_toward_the_earlier_line() {
    let rows = [
        "target();",
        "a",
        "b",
        "c",
        "d",
        "target();",
        "e",
        "f",
        "g",
        "h",
        "target();",
    ];
    let w = world(&rows, vec![]);
    let at = |from: i64, hash: &str| json!({ "file": "src/a.ts", "span": { "from": from, "to": from }, "role": "usage", "hash": hash });
    let target = hash_text("target();");
    // expected line 6 holds target() itself -> ok at once
    assert_eq!(resolve_value(&at(5, &target), &w).status, AnchorStatus::Ok);
    // line 3 = "b": targets at 1, 6, 11: |1-3|=2, |6-3|=3
    assert_eq!(resolve_value(&at(2, &target), &w).range.start_line, 1);
    // line 4 = "c": |1-4|=3, |6-4|=2
    assert_eq!(resolve_value(&at(3, &target), &w).range.start_line, 6);
    // line 9 = "g": |6-9|=3, |11-9|=2
    assert_eq!(resolve_value(&at(8, &target), &w).range.start_line, 11);
    let exact_tie = world(&["t();", "a", "t();", "b", "c", "d", "e"], vec![]);
    // line 2 = "a": candidates at 1 and 3, both at distance 1 -> the earlier one
    assert_eq!(
        resolve_value(&at(1, &hash_text("t();")), &exact_tie)
            .range
            .start_line,
        1
    );
}

#[test]
fn only_searches_inside_the_symbol() {
    let v1 = v1();
    let a = span_anchor(&v1); // "retry(job); log('retrying');" inside Runner.run
    let mut rows = V1[..7].to_vec();
    rows.extend(["      // gone", "      // gone"]);
    rows.extend(&V1[9..]);
    rows.extend(["  retry(job);", "  log('retrying');"]);
    let elsewhere = world(
        &rows,
        vec![
            sym("src/a.ts#Runner", 3, 13).kind(SymbolKind::Class),
            sym("src/a.ts#Runner.run", 4, 12),
        ],
    );
    assert_eq!(resolve(&a, &elsewhere).status, AnchorStatus::Drifted);
}

#[test]
fn keeps_the_cached_resolution_when_the_text_is_unavailable() {
    let v1 = v1();
    let a = span_anchor(&v1);
    let r = resolve_reading(&a, &v1, |_| None);
    assert_eq!((r.status, r.range), (AnchorStatus::Ok, lines(8, 9)));
    assert!(reason(&r).contains("unavailable"));
    assert_eq!(
        resolve_reading(&bare(&a), &v1, |_| None).status,
        AnchorStatus::Drifted
    );
}

#[test]
fn treats_an_invalid_span_as_missing() {
    let v1 = v1();
    let a = Anchor {
        span: span(5, 2),
        ..span_anchor(&v1)
    };
    let r = resolve(&a, &v1);
    assert_eq!(r.status, AnchorStatus::Missing);
    assert!(reason(&r).contains("invalid span"));
}

/// TypeScript catches a `getText` that throws. A Rust reader has no way to throw: it answers `None` for a
/// file it cannot read, and that is what this test hands in.
#[test]
fn treats_an_unreadable_file_get_text_throws_as_unavailable() {
    let v1 = v1();
    let a = span_anchor(&v1);
    let r = resolve_reading(&a, &v1, |_| None);
    assert_eq!(r.status, AnchorStatus::Ok);
    assert!(reason(&r).contains("unavailable"));
    let made = make_anchor(
        &json!({ "file": "src/a.ts", "span": { "from": 0, "to": 0 }, "role": "usage" }),
        &v1.model,
        &TextCache::new(|_| None),
        &Default::default(),
    );
    assert!(made.expect_err("no text").contains("cannot read src/a.ts"));
}

#[test]
fn treats_a_null_span_like_no_span() {
    let v1 = v1();
    let a = anchor(
        &v1,
        json!({ "file": "src/a.ts", "symbol": "helper", "role": "definition" }),
    );
    let mut value = stored(&a);
    value["span"] = Value::Null;
    assert_eq!(resolve_value(&value, &v1).status, AnchorStatus::Ok);
}

#[test]
fn accepts_a_shared_text_cache_and_reads_each_file_once() {
    let v1 = v1();
    let reads = Cell::new(0);
    let cache = TextCache::new(|f| {
        reads.set(reads.get() + 1);
        v1.texts.get(f).cloned()
    });
    let a = stored(&span_anchor(&v1));
    resolve_anchor(&a, &v1.model, &cache, None).expect("no TypeError");
    resolve_anchor(&a, &v1.model, &cache, None).expect("no TypeError");
    assert_eq!(reads.get(), 1);
}

// ─── makeAnchor ─────────────────────────────────────────────────────────────────────────────────

fn make(input: Value) -> Result<Anchor, String> {
    make_in(&v1(), input)
}

fn fail(input: Value) -> String {
    match make(input) {
        Ok(anchor) => panic!("expected an error, got {}", stored(&anchor)),
        Err(error) => error,
    }
}

#[test]
fn anchors_a_whole_symbol_with_the_symbol_hash_and_range() {
    let v1 = v1();
    let r = make(json!({ "file": "src/a.ts", "symbol": "Runner.run", "role": "definition" }));
    assert_eq!(
        stored(&r.expect("an anchor")),
        json!({
            "file": "src/a.ts",
            "symbol": "Runner.run",
            "role": "definition",
            "hash": v1.model.symbol("src/a.ts#Runner.run").expect("the symbol").hash,
            "resolved": { "commit": "c1", "range": { "startLine": 4, "endLine": 12 }, "status": "ok" },
        })
    );
}

#[test]
fn anchors_a_whole_file() {
    let v1 = v1();
    let a = make(json!({ "file": "src/a.ts", "role": "test" })).expect("an anchor");
    assert_eq!(a.hash, v1.model.file("src/a.ts").expect("the file").hash);
    assert_eq!(a.resolved.as_ref().expect("a cache").range, lines(1, 17));
    assert!(stored(&a).get("symbol").is_none());
}

#[test]
fn rejects_a_span_against_a_legacy_index_even_when_current_source_text_is_readable() {
    let v1 = v1();
    let mut legacy = v1.index.clone();
    for file in &mut legacy.files {
        file.hash = "sha256:legacy".to_string();
    }
    for symbol in &mut legacy.symbols {
        symbol.hash = "sha256:legacy".to_string();
    }
    let result = make_anchor(
        &json!({ "file": "src/a.ts", "symbol": "Runner.run", "span": { "from": 4, "to": 5 }, "role": "call-site" }),
        &IndexModel::new(legacy),
        &world_texts(&v1),
        &Default::default(),
    );
    assert!(result.expect_err("a legacy index").contains("legacy index"));
}

#[test]
fn anchors_a_span_relative_to_the_symbol_start() {
    let a = make(json!({
        "file": "src/a.ts",
        "symbol": "Runner.run",
        "span": { "from": 4, "to": 5 },
        "role": "call-site",
    }))
    .expect("an anchor");
    assert_eq!(a.span, span(4, 5));
    assert_eq!(
        a.hash,
        hash_text("      retry(job);\n      log('retrying');")
    );
    let resolved = a.resolved.expect("a cache");
    assert_eq!(
        (resolved.range, resolved.status),
        (lines(8, 9), AnchorStatus::Ok)
    );
}

#[test]
fn treats_null_fields_a_models_way_of_saying_not_given_as_absent() {
    let a = make(json!({
        "file": "src/a.ts",
        "symbol": "Runner.run",
        "role": "definition",
        "span": null,
        "find": null,
        "hash": null,
    }))
    .expect("an anchor");
    assert_eq!(a.symbol.as_deref(), Some("Runner.run"));
    assert_eq!(a.resolved.as_ref().expect("a cache").range, lines(4, 12));
    assert!(stored(&a).get("span").is_none());
    assert!(make(json!({ "file": "src/a.ts", "symbol": null, "role": "test" })).is_ok());
    assert!(make(json!({ "file": null, "role": "test" })).is_err());
}

#[test]
fn anchors_a_file_relative_span() {
    let a = make(json!({ "file": "src/a.ts", "span": { "from": 0, "to": 0 }, "role": "config" }))
        .expect("an anchor");
    assert_eq!(a.resolved.expect("a cache").range, lines(1, 1));
}

#[test]
fn produces_anchors_that_resolve_ok_immediately() {
    let v1 = v1();
    for input in [
        json!({ "file": "src/a.ts", "role": "test" }),
        json!({ "file": "src/a.ts", "symbol": "helper", "role": "definition" }),
        json!({ "file": "src/a.ts", "symbol": "Runner.run", "span": { "from": 1, "to": 6 }, "role": "usage" }),
        json!({ "file": "src/a.ts", "span": { "from": 2, "to": 4 }, "role": "usage" }),
    ] {
        let a = make(input).expect("an anchor");
        assert_eq!(resolve(&a, &v1).status, AnchorStatus::Ok);
    }
}

// ─── makeAnchor: find ───────────────────────────────────────────────────────────────────────────

fn find(text: &str) -> Result<Anchor, String> {
    make(json!({ "file": "src/a.ts", "symbol": "Runner.run", "find": text, "role": "call-site" }))
}

fn fail_find(text: &str) -> String {
    match find(text) {
        Ok(anchor) => panic!("expected an error, got {}", stored(&anchor)),
        Err(error) => error,
    }
}

fn find_in(w: &World, text: &str) -> Result<Anchor, String> {
    make_in(
        w,
        json!({ "file": "src/a.ts", "find": text, "role": "usage" }),
    )
}

#[test]
fn matches_exactly_on_one_line() {
    let a = find("retry(job);").expect("an anchor");
    assert_eq!(a.span, span(4, 4));
    assert!(stored(&a).get("find").is_none());
}

#[test]
fn matches_exactly_across_lines() {
    let a = find("retry(job);\n      log('retrying');").expect("an anchor");
    assert_eq!(a.span, span(4, 5));
    assert_eq!(
        a.hash,
        hash_text("      retry(job);\n      log('retrying');")
    );
}

#[test]
fn ignores_a_leading_or_trailing_newline_in_the_needle() {
    assert_eq!(find("\nretry(job);\n").expect("an anchor").span, span(4, 4));
}

#[test]
fn falls_back_to_whitespace_collapsed_matching_across_line_breaks_and_indentation() {
    assert_eq!(
        find("retry(job); log('retrying');")
            .expect("an anchor")
            .span,
        span(4, 5)
    );
    assert_eq!(
        find("  retry(job);\n  log('retrying');")
            .expect("an anchor")
            .span,
        span(4, 5)
    );
    assert_eq!(
        find("if  (a   >  b)  {").expect("an anchor").span,
        span(3, 3)
    );
}

#[test]
fn prefers_an_exact_match_over_the_tolerant_one() {
    let w = world(&["a  b", "a b", "x"], vec![]);
    assert_eq!(find_in(&w, "a  b").expect("an anchor").span, span(0, 0));
}

#[test]
fn errors_when_the_text_occurs_several_times_saying_how_often_and_where() {
    let e = fail_find("const");
    assert!(e.contains("occurs 2 times in src/a.ts#Runner.run"), "{e}");
    assert!(e.contains("offsets 1, 2"), "{e}");
    let spaced = world(&["  a  =  1;", "a = 1;", "b"], vec![]);
    assert!(find_in(&spaced, "a   =  1;")
        .expect_err("two places")
        .contains("occurs 2 times"));
}

#[test]
fn counts_overlapping_occurrences() {
    let w = world(&["foo();", "foo();", "foo();"], vec![]);
    assert!(find_in(&w, "foo();\nfoo();")
        .expect_err("two places")
        .contains("occurs 2 times"));
}

#[test]
fn errors_when_the_text_is_absent_hinting_at_the_first_lines_position() {
    assert!(fail_find("nonexistent()").contains("not found in src/a.ts#Runner.run"));
    let near = fail_find("retry(job);\n      somethingElse();");
    assert!(near.contains("not found"), "{near}");
    assert!(
        near.contains("its first line \"retry(job);\" occurs at offsets 4"),
        "{near}"
    );
}

#[test]
fn only_looks_inside_the_symbol() {
    assert!(fail_find("return 42;").contains("not found"));
    let a = make(json!({ "file": "src/a.ts", "find": "return 42;", "role": "usage" }))
        .expect("an anchor");
    assert_eq!(a.span, span(15, 15));
}

#[test]
fn handles_crlf_files_and_needles() {
    let crlf = make_world(WorldDecl {
        files: vec![file("src/a.ts").text("one\r\ntwo\r\nthree\r\n")],
        ..Default::default()
    });
    assert_eq!(
        find_in(&crlf, "two\r\nthree").expect("an anchor").span,
        span(1, 2)
    );
    assert_eq!(
        find_in(&crlf, "two\nthree").expect("an anchor").span,
        span(1, 2)
    );
}

#[test]
fn rejects_an_empty_needle_and_giving_both_find_and_span() {
    assert!(fail_find("   ").contains("empty"));
    let both = make(json!({
        "file": "src/a.ts",
        "symbol": "Runner.run",
        "find": "retry(job);",
        "span": { "from": 1, "to": 1 },
        "role": "usage",
    }));
    assert!(both.expect_err("both").contains("both span and find"));
}

// ─── makeAnchor: errors Claude reads ────────────────────────────────────────────────────────────

#[test]
fn unknown_file_suggests_candidates() {
    assert!(fail(json!({ "file": "a.ts", "role": "usage" })).contains("Did you mean: src/a.ts"));
    assert!(fail(json!({ "file": "nowhere/zzz.ts", "role": "usage" })).contains("not in the index"));
}

#[test]
fn unknown_symbol_suggests_the_same_last_segment_in_that_file() {
    let e = fail(json!({ "file": "src/a.ts", "symbol": "Runer.run", "role": "definition" }));
    assert!(
        e.contains("symbol \"Runer.run\" not found in src/a.ts"),
        "{e}"
    );
    assert!(
        e.contains(
            "Did you mean: sym:src/a.ts#Runner.run (anchor: file: \"src/a.ts\", symbol: \"Runner.run\")"
        ),
        "{e}"
    );
}

#[test]
fn unknown_symbol_suggests_the_same_path_in_other_files() {
    let two = make_world(WorldDecl {
        files: vec![file("src/a.ts").lines(10), file("src/b.ts").lines(10)],
        symbols: vec![sym("src/b.ts#Thing.go", 1, 5)],
        ..Default::default()
    });
    let r = make_in(
        &two,
        json!({ "file": "src/a.ts", "symbol": "Thing.go", "role": "definition" }),
    );
    assert!(r
        .expect_err("not in this file")
        .contains("src/b.ts#Thing.go"));
}

#[test]
fn unknown_symbol_without_candidates_points_at_outline() {
    assert!(
        fail(json!({ "file": "src/a.ts", "symbol": "Zzz", "role": "definition" }))
            .contains("xpl outline")
    );
}

#[test]
fn explains_the_file_symbol_mistake() {
    let e =
        fail(json!({ "file": "src/a.ts", "symbol": "src/a.ts#Runner.run", "role": "definition" }));
    assert!(e.contains("without the file part: \"Runner.run\""), "{e}");
}

#[test]
fn rejects_spans_outside_the_symbol_saying_the_valid_offsets() {
    let e = fail(json!({
        "file": "src/a.ts",
        "symbol": "Runner.run",
        "span": { "from": 2, "to": 20 },
        "role": "usage",
    }));
    assert!(e.contains("outside src/a.ts#Runner.run"), "{e}");
    assert!(e.contains("offsets 0..8"), "{e}");
}

#[test]
fn rejects_malformed_spans_roles_fields_and_blank_only_spans() {
    assert!(
        fail(json!({ "file": "src/a.ts", "span": { "from": 3, "to": 1 }, "role": "usage" }))
            .contains("0 <= from <= to")
    );
    assert!(
        fail(json!({ "file": "src/a.ts", "span": { "from": 1.5, "to": 2 }, "role": "usage" }))
            .contains("integers")
    );
    assert!(
        fail(json!({ "file": "src/a.ts", "role": "nope" })).contains("anchor.role must be one of")
    );
    assert!(fail(json!({ "file": "src/a.ts" })).contains("(missing)"));
    assert!(
        fail(json!({ "file": "src/a.ts", "role": "usage", "bogus": 1 }))
            .contains("unknown anchor field \"bogus\"")
    );
    assert!(fail(json!({ "file": "", "role": "usage" })).contains("anchor.file"));
    assert!(fail(Value::Null).contains("must be an object"));
    let blank = world(&["a", "", "", "b"], vec![]);
    let r = make_in(
        &blank,
        json!({ "file": "src/a.ts", "span": { "from": 1, "to": 2 }, "role": "usage" }),
    );
    assert!(r.expect_err("blank lines").contains("only blank lines"));
}

#[test]
fn rejects_values_of_the_wrong_type() {
    assert!(
        fail(json!({ "file": "src/a.ts", "role": "usage", "symbol": 3 })).contains("anchor.symbol")
    );
    assert!(
        fail(json!({ "file": "src/a.ts", "role": "usage", "find": 3 })).contains("anchor.find")
    );
    assert!(
        fail(json!({ "file": "src/a.ts", "role": "usage", "hash": 3 })).contains("anchor.hash")
    );
    assert!(
        fail(json!({ "file": "src/a.ts", "role": "usage", "span": "1..2" }))
            .contains("anchor.span")
    );
}

#[test]
fn rejects_a_stale_hash_and_accepts_a_current_one() {
    let good = make(json!({ "file": "src/a.ts", "symbol": "helper", "role": "definition" }))
        .expect("an anchor");
    let hash = good.hash;
    assert!(make(
        json!({ "file": "src/a.ts", "symbol": "helper", "role": "definition", "hash": hash })
    )
    .is_ok());
    let stale = fail(json!({
        "file": "src/a.ts",
        "symbol": "helper",
        "role": "definition",
        "hash": "sha256:000000000000",
    }));
    assert!(stale.contains("stale"), "{stale}");
    assert!(stale.contains(&hash), "{stale}");
    let span_hash = hash_text("  return 42;");
    assert!(make(json!({
        "file": "src/a.ts",
        "symbol": "helper",
        "span": { "from": 1, "to": 1 },
        "role": "usage",
        "hash": span_hash,
    }))
    .is_ok());
    assert!(fail(json!({
        "file": "src/a.ts",
        "symbol": "helper",
        "span": { "from": 1, "to": 1 },
        "role": "usage",
        "hash": hash,
    }))
    .contains("stale"));
}

#[test]
fn cannot_hash_a_span_without_the_file_text() {
    let v1 = v1();
    let unread = TextCache::new(|_| None);
    let r = make_anchor(
        &json!({ "file": "src/a.ts", "span": { "from": 0, "to": 0 }, "role": "usage" }),
        &v1.model,
        &unread,
        &Default::default(),
    );
    assert!(r.expect_err("no text").contains("cannot read src/a.ts"));
    assert!(make_anchor(
        &json!({ "file": "src/a.ts", "role": "usage" }),
        &v1.model,
        &unread,
        &Default::default()
    )
    .is_err());
}

// ─── reresolveExplainer ─────────────────────────────────────────────────────────────────────────

struct Anchors {
    run_def: Anchor,
    retry: Anchor,
    helper: Anchor,
    tail: Anchor,
    top: Anchor,
}

fn anchors() -> Anchors {
    let v1 = v1();
    Anchors {
        run_def: anchor(
            &v1,
            json!({ "file": "src/a.ts", "symbol": "Runner.run", "role": "definition" }),
        ),
        retry: span_anchor(&v1),
        helper: anchor(
            &v1,
            json!({ "file": "src/a.ts", "symbol": "helper", "role": "definition" }),
        ),
        tail: anchor(
            &v1,
            json!({ "file": "src/a.ts", "span": { "from": 14, "to": 16 }, "role": "config" }),
        ),
        top: anchor(
            &v1,
            json!({ "file": "src/a.ts", "span": { "from": 0, "to": 0 }, "role": "config" }),
        ),
    }
}

/// v2: one line inserted inside Runner.run, above the span; everything below moves down by one.
fn v2() -> World {
    let mut inserted = V1[..6].to_vec();
    inserted.push("    const c = 3;");
    inserted.extend(&V1[6..]);
    world_at(
        &inserted,
        vec![
            sym("src/a.ts#Runner", 3, 14).kind(SymbolKind::Class),
            sym("src/a.ts#Runner.run", 4, 13),
            sym("src/a.ts#helper", 16, 18).kind(SymbolKind::Function),
        ],
        "c2",
    )
}

fn explainer() -> Explainer {
    let a = anchors();
    let origin = |origin: Origin| Provenance {
        origin,
        commit: None,
        user_fields: None,
    };
    let gone_file = Anchor {
        file: "src/gone.ts".to_string(),
        ..a.run_def.clone()
    };
    explainer_with(json!({
        "nodes": [stored(&Node {
            anchors: vec![Anchor { symbol: Some("gone".to_string()), ..a.helper.clone() }],
            ..group("grp:g", &["file:src/a.ts"])
        })],
        "edges": [stored(&Edge {
            provenance: origin(Origin::Static),
            ..edge("edge:e", "file:src/a.ts", "file:src/a.ts", vec![a.helper.clone()])
        })],
        "concepts": [
            stored(&Concept {
                provenance: Provenance {
                    origin: Origin::Llm,
                    user_fields: Some(vec!["summary".to_string()]),
                    commit: Some("c1".to_string()),
                },
                ..concept("concept:llm-drifted", vec![a.run_def.clone()])
            }),
            stored(&Concept { provenance: user(), ..concept("concept:user-drifted", vec![a.run_def.clone()]) }),
            stored(&concept("concept:moved", vec![a.retry.clone(), a.tail.clone()])),
            stored(&concept("concept:fine", vec![a.helper.clone(), a.top.clone()])),
        ],
        "views": [stored(&SequenceView {
            provenance: llm(),
            ..sequence_view(
                "view:s",
                &["file:src/a.ts"],
                vec![SequenceStep {
                    id: "s:1".to_string(),
                    from: "file:src/a.ts".to_string(),
                    to: "file:src/a.ts".to_string(),
                    label: "x".to_string(),
                    kind: StepKind::Call,
                    edge: None,
                    anchors: vec![gone_file.clone()],
                    summary: None,
                    shape: None,
                    next: None,
                }],
            )
        })],
        "tours": [
            {
                "id": "tour:t",
                "title": "T",
                "steps": [
                    { "id": "t1", "view": "view:s", "focus": [], "code": [stored(&a.retry), stored(&gone_file)] },
                ],
            },
        ],
    }))
}

fn reresolve(explainer: &Explainer, w: &World) -> (Explainer, ResolveReport) {
    reresolve_explainer(
        explainer,
        &w.model,
        &world_texts(w),
        &ResolveOptions::default(),
    )
    .expect("no TypeError")
}

fn report(explainer: &Explainer) -> ResolveReport {
    reresolve(explainer, &v2()).1
}

fn drifted_ids(report: &ResolveReport) -> Vec<&str> {
    report
        .drifted
        .iter()
        .map(|d| d.element_id.as_str())
        .collect()
}

fn other_ids(report: &ResolveReport) -> Vec<&str> {
    report
        .drifted_other
        .iter()
        .map(|d| d.element_id.as_str())
        .collect()
}

#[test]
fn re_resolves_every_anchor_and_reports_counts_by_status() {
    let v2 = v2();
    let input = explainer();
    let frozen = serde_json::to_string(&input.0).expect("JSON");
    let (out, report) = reresolve_explainer(
        &input,
        &v2.model,
        &world_texts(&v2),
        &ResolveOptions {
            index_path: Some(".explainer/index-c2.json".to_string()),
        },
    )
    .expect("no TypeError");
    assert_eq!(serde_json::to_string(&input.0).expect("JSON"), frozen); // never mutates the input
    assert_eq!(report.commit, "c2");
    assert_eq!(report.total, 11);
    let counts = report.counts;
    assert_eq!(
        (counts.ok, counts.moved, counts.drifted, counts.missing),
        (1, 5, 2, 3)
    );
    assert_eq!(report.moved, 5);
    assert_eq!(
        out.0["index"],
        json!({ "path": ".explainer/index-c2.json", "commit": "c2" })
    );
    assert_eq!(
        out.0["repo"],
        json!({ "name": "acme/jobrunner", "commit": "c2" })
    );
}

#[test]
fn keeps_the_index_path_when_none_is_given() {
    let (out, _) = reresolve(&explainer(), &v2());
    assert_eq!(
        out.0["index"],
        json!({ "path": ".explainer/index-c1.json", "commit": "c2" })
    );
}

fn concept_anchors<'a>(explainer: &'a Explainer, id: &str) -> &'a Value {
    let concept = explainer
        .concepts()
        .iter()
        .find(|c| c["id"] == id)
        .unwrap_or_else(|| panic!("no concept {id}"));
    &concept["anchors"]
}

#[test]
fn rewrites_resolved_updates_span_for_content_moved_anchors_and_leaves_hashes_alone() {
    let a = anchors();
    let (out, _) = reresolve(&explainer(), &v2());
    let moved = concept_anchors(&out, "concept:moved");
    let (retry, tail) = (&moved[0], &moved[1]);
    assert_eq!(
        retry["resolved"],
        json!({ "commit": "c2", "range": { "startLine": 9, "endLine": 10 }, "status": "moved" })
    );
    assert_eq!(retry["span"], json!({ "from": 5, "to": 6 }));
    assert_eq!(retry["hash"], json!(a.retry.hash));
    assert_eq!(
        tail["resolved"],
        json!({ "commit": "c2", "range": { "startLine": 16, "endLine": 18 }, "status": "moved" })
    );
    assert_eq!(tail["span"], json!({ "from": 15, "to": 17 }));
    let drifted = &concept_anchors(&out, "concept:llm-drifted")[0];
    assert_eq!(drifted["resolved"]["status"], "drifted");
    assert_eq!(drifted["hash"], json!(a.run_def.hash)); // still stale until the element is re-explained
    let fine = concept_anchors(&out, "concept:fine");
    let (helper, top) = (&fine[0], &fine[1]);
    assert_eq!(
        helper["resolved"],
        json!({ "commit": "c2", "range": { "startLine": 16, "endLine": 18 }, "status": "moved" })
    );
    assert_eq!(
        top["resolved"],
        json!({ "commit": "c2", "range": { "startLine": 1, "endLine": 1 }, "status": "ok" })
    );
    // a whole-symbol anchor that moved keeps its (absent) span
    assert!(helper.get("span").is_none());
}

#[test]
fn re_resolving_twice_in_a_row_settles_moved_anchors_become_ok() {
    let v2 = v2();
    let (first, _) = reresolve(&explainer(), &v2);
    let (_, second) = reresolve(&first, &v2);
    assert_eq!(second.counts.moved, 0);
    assert_eq!(second.counts.ok, 6);
    assert_eq!(second.counts.drifted, 2);
}

#[test]
fn lists_drifted_llm_elements_with_their_anchors_and_user_fields_skips_user_elements() {
    let report = report(&explainer());
    assert_eq!(drifted_ids(&report), ["concept:llm-drifted"]);
    let d = &report.drifted[0];
    assert_eq!(d.user_fields, ["summary"]);
    assert_eq!(d.owner, AnchorOwner::Concept);
    assert_eq!(d.anchors.len(), 1);
    assert_eq!(d.anchors[0].path, "concepts[0].anchors[0]");
    assert_eq!(
        d.anchors[0].anchor,
        json!({ "file": "src/a.ts", "symbol": "Runner.run", "role": "definition" })
    );
    assert_eq!(d.anchors[0].range, lines(4, 13));
    assert_eq!(
        serde_json::to_value(&report.drifted_other).expect("JSON"),
        json!([{ "elementId": "concept:user-drifted", "origin": "user", "paths": ["concepts[1].anchors[0]"] }])
    );
}

#[test]
fn lists_every_missing_anchor_with_its_element_id_whatever_the_origin() {
    let report = report(&explainer());
    let places: Vec<(&str, AnchorOwner, &str)> = report
        .missing
        .iter()
        .map(|m| (m.element_id.as_str(), m.owner, m.path.as_str()))
        .collect();
    assert_eq!(
        places,
        [
            ("grp:g", AnchorOwner::Node, "nodes[0].anchors[0]"),
            ("s:1", AnchorOwner::Step, "views[0].steps[0].anchors[0]"),
            (
                "tour:t/t1",
                AnchorOwner::TourStep,
                "tours[0].steps[0].code[1]"
            ),
        ]
    );
    assert!(report.missing[0].reason.contains("gone"));
    assert_eq!(
        report.missing[1].anchor,
        json!({ "file": "src/gone.ts", "symbol": "Runner.run", "role": "definition" })
    );
}

#[test]
fn puts_drifted_anchors_of_static_elements_aside_and_drifted_tour_steps_with_the_llm_ones() {
    let a = anchors();
    let mut ex = explainer();
    ex.0["edges"][0]["anchors"] = json!([stored(&a.run_def)]);
    ex.0["tours"][0]["steps"][0]["code"] = json!([stored(&a.run_def)]);
    let report = report(&ex);
    let mut other = other_ids(&report);
    other.sort();
    assert_eq!(other, ["concept:user-drifted", "edge:e"]);
    let drifted: Vec<(&str, AnchorOwner)> = report
        .drifted
        .iter()
        .map(|d| (d.element_id.as_str(), d.owner))
        .collect();
    assert_eq!(
        drifted,
        [
            ("concept:llm-drifted", AnchorOwner::Concept),
            ("tour:t/t1", AnchorOwner::TourStep)
        ]
    );
}

#[test]
fn uses_the_tours_provenance_for_the_code_of_its_steps_a_users_tour_is_not_the_llms_to_re_explain()
{
    let a = anchors();
    let mut ex = explainer();
    ex.0["tours"][0]["steps"][0]["code"] = json!([stored(&a.run_def)]); // drifted in v2
                                                                        // a tour without provenance predates it and counts as the llm's
    assert!(drifted_ids(&report(&ex)).contains(&"tour:t/t1"));
    ex.0["tours"][0]["provenance"] = json!({ "origin": "llm", "commit": "c1" });
    assert!(drifted_ids(&report(&ex)).contains(&"tour:t/t1"));
    ex.0["tours"][0]["provenance"] = json!({ "origin": "user" });
    assert!(!drifted_ids(&report(&ex)).contains(&"tour:t/t1"));
    assert!(other_ids(&report(&ex)).contains(&"tour:t/t1"));
    // the fields the user edited travel with the anchors, like a view's steps
    ex.0["tours"][0]["provenance"] = json!({ "origin": "llm", "userFields": ["steps"] });
    let sites = collect_anchors(&ex);
    let site = sites
        .iter()
        .find(|s| s.element_id == "tour:t/t1")
        .expect("the step");
    assert_eq!(site.owner, AnchorOwner::TourStep);
    assert_eq!(site.origin(), Some(Origin::Llm));
    assert_eq!(site.user_fields, ["steps"]);
}

#[test]
fn collect_anchors_skips_null_or_text_where_a_step_belongs_and_keeps_the_paths_of_the_others() {
    let a = anchors();
    let mut ex = explainer();
    ex.0["tours"][0]["steps"][0]["code"] = json!([stored(&a.run_def)]);
    let steps = ex.0["tours"][0]["steps"].as_array_mut().expect("steps");
    steps.insert(0, json!("text"));
    steps.insert(0, Value::Null);
    ex.0["tours"]
        .as_array_mut()
        .expect("tours")
        .push(json!({ "id": "tour:broken", "title": "Broken", "steps": "nope" }));
    let sites = collect_anchors(&ex);
    let site = sites
        .iter()
        .find(|s| s.element_id == "tour:t/t1")
        .expect("the step");
    assert_eq!(site.path, "tours[0].steps[2].code[0]");
}

#[test]
fn uses_the_views_origin_for_sequence_steps() {
    let a = anchors();
    let mut ex = explainer();
    assert_eq!(ex.0["views"][0]["type"], "sequence");
    ex.0["views"][0]["steps"][0]["anchors"] = json!([stored(&a.run_def)]);
    assert!(drifted_ids(&report(&ex)).contains(&"s:1"));
    ex.0["views"][0]["provenance"] = stored(&user());
    let out = report(&ex);
    assert!(!drifted_ids(&out).contains(&"s:1"));
    assert!(other_ids(&out).contains(&"s:1"));
}

// ─── Compared with TypeScript: tests/golden/source.cases.json ───────────────────────────────────

const CASES: &str = "source.cases.json";

/// The worlds of `source.cases.json`: the files as indexed, the same files after an edit, and the base of
/// the change record.
struct Golden {
    model: IndexModel,
    texts: Value,
    edited_model: IndexModel,
    edited_texts: Value,
    base_texts: Value,
    change: Value,
}

fn golden() -> Golden {
    let one = |section: &str| golden_list(CASES, section).remove(0);
    Golden {
        model: model_of(&one("anchors.index")),
        texts: one("anchors.texts"),
        edited_model: model_of(&one("anchors.editedIndex")),
        edited_texts: one("anchors.editedTexts"),
        base_texts: one("anchors.baseTexts"),
        change: one("anchors.change"),
    }
}

impl Golden {
    /// The files of `texts`, and the base files at the commit `base` names.
    fn cache<'a>(&'a self, texts: &'a Value, base: &'a str) -> TextCache<'a> {
        TextCache::with_text_at(
            move |file| text_in(texts, file),
            move |commit, path| {
                if commit == base {
                    text_in(&self.base_texts, path)
                } else {
                    None
                }
            },
        )
    }
}

/// A `ResolvedAnchor` of TypeScript that holds what the type says: a status, a range of whole lines, a hash.
fn is_typed(resolved: &Value) -> bool {
    let line = |key: &str| resolved["range"][key].as_i64().is_some();
    resolved["status"]
        .as_str()
        .is_some_and(|status| AnchorStatus::parse(status).is_some())
        && line("startLine")
        && line("endLine")
        && resolved["hash"].is_string()
}

/// A site or a report entry of TypeScript as Rust types it: the element id printed (an id that is no text
/// reads as JavaScript prints it, a missing one as `undefined`), and of `userFields` the texts.
fn typed_entry(entry: &Value) -> Value {
    let mut out = serde_json::Map::new();
    let Some(fields) = entry.as_object() else {
        return entry.clone();
    };
    for (key, value) in fields {
        // `path` comes before the id in a site, nothing does in a report entry
        if out.is_empty() && key != "path" && key != "elementId" {
            out.insert("elementId".to_string(), json!("undefined"));
        }
        let value = match key.as_str() {
            "elementId" => json!(xpl_core::util::js_string(Some(value))),
            "userFields" => {
                json!(value.as_array().map_or(Vec::new(), |list| list
                    .iter()
                    .filter(|v| v.is_string())
                    .collect()))
            }
            _ => value.clone(),
        };
        out.insert(key.clone(), value);
        if key == "path" && !fields.contains_key("elementId") {
            out.insert("elementId".to_string(), json!("undefined"));
        }
    }
    Value::Object(out)
}

fn typed_entries(list: &Value) -> Value {
    Value::Array(
        list.as_array()
            .expect("a list")
            .iter()
            .map(typed_entry)
            .collect(),
    )
}

fn typed_report(report: &Value) -> Value {
    let mut report = report.clone();
    for key in ["drifted", "driftedOther", "missing"] {
        report[key] = typed_entries(&report[key]);
    }
    report
}

fn made_json(made: Result<Anchor, String>) -> Value {
    match made {
        Ok(anchor) => json!({ "ok": true, "anchor": anchor }),
        Err(error) => json!({ "ok": false, "error": error }),
    }
}

#[test]
fn golden_make_anchor_answers_as_typescript_does() {
    let g = golden();
    let base = "a".repeat(40);
    let mut differences = Differences::default();
    for case in golden_list(CASES, "anchors.made") {
        let input = &case[0];
        let texts = g.cache(&g.texts, &base);
        let plain = make_anchor(input, &g.model, &texts, &Default::default());
        differences.same(
            || format!("makeAnchor({input})"),
            &made_json(plain),
            &case[1],
        );
        let options = xpl_core::MakeAnchorOptions {
            change: Some(&g.change),
            ..Default::default()
        };
        let with_change = make_anchor(input, &g.model, &texts, &options);
        differences.same(
            || format!("makeAnchor({input}) with the change"),
            &made_json(with_change),
            &case[2],
        );
        let unread = make_anchor(
            input,
            &g.model,
            &TextCache::new(|_| None),
            &Default::default(),
        );
        differences.same(
            || format!("makeAnchor({input}) without text"),
            &made_json(unread),
            &case[3],
        );
    }
    differences.finish();
}

#[test]
fn golden_resolve_with_answers_as_typescript_does_on_stored_and_loose_anchors() {
    let g = golden();
    let base = "a".repeat(40);
    let other = "c".repeat(40);
    let mut other_change = g.change.clone();
    other_change["base"] = json!(other);
    let shifted = TextCache::with_text_at(
        |file| text_in(&g.edited_texts, file),
        |commit, path| {
            (commit == other && path == "src/a.ts")
                .then(|| format!("x\ny\n{}", text_in(&g.base_texts, path).expect("the base")))
        },
    );
    let unread = TextCache::new(|_| None);
    let mut differences = Differences::default();
    let (mut type_errors, mut echoed) = (0, 0);
    for case in golden_list(CASES, "anchors.resolved") {
        let anchor = &case[0];
        // TypeScript hands back a `file` that is no text as it is; Rust prints it (JSON has no `undefined`)
        let file = anchor.get("file").filter(|_| !case[1].is_string());
        let described = json!(xpl_core::util::js_string(
            file.or(Some(&case[1]).filter(|text| text.is_string()))
        ));
        differences.same(
            || format!("describeAnchor({anchor})"),
            &json!(xpl_core::describe_anchor(anchor)),
            &described,
        );
        differences.same(
            || format!("isBaseAnchor({anchor})"),
            &json!(xpl_core::is_base_anchor(anchor)),
            &case[2],
        );
        let texts = g.cache(&g.texts, &base);
        let edited = g.cache(&g.edited_texts, &base);
        let answers = [
            (
                "the change",
                xpl_core::resolve_with(anchor, &g.model, &texts, Some(&g.change)),
            ),
            (
                "no change",
                xpl_core::resolve_with(anchor, &g.model, &texts, None),
            ),
            (
                "edited files",
                xpl_core::resolve_with(anchor, &g.edited_model, &edited, Some(&g.change)),
            ),
            (
                "another base",
                xpl_core::resolve_with(anchor, &g.edited_model, &shifted, Some(&other_change)),
            ),
            (
                "no text",
                xpl_core::resolve_with(anchor, &g.model, &unread, Some(&g.change)),
            ),
        ];
        for (n, (what, answer)) in answers.into_iter().enumerate() {
            let expected = &case[3 + n];
            let answer = match answer {
                Ok(answer) => answer,
                Err(error) => {
                    // a `file` or a `symbol` that is no text: the TypeError of TypeScript, with its message
                    differences.same(
                        || format!("the error of resolveWith({anchor}), {what}"),
                        &json!({ "throws": error.message }),
                        expected,
                    );
                    if n == 0 {
                        // `reresolveExplainer` throws what `resolveWith` throws
                        let holder = explainer_with(json!({
                            "concepts": [{ "id": "concept:holder", "label": "holder", "anchors": [anchor] }],
                        }));
                        let failed = reresolve_explainer(
                            &holder,
                            &g.model,
                            &texts,
                            &ResolveOptions::default(),
                        )
                        .expect_err("the TypeError of its anchor");
                        assert_eq!(failed.message, error.message);
                    }
                    type_errors += 1;
                    continue;
                }
            };
            if thrown(expected).is_some() {
                differences.same(
                    || format!("resolveWith({anchor}), {what}"),
                    &json!(answer),
                    expected,
                );
                continue;
            }
            if !is_typed(expected) {
                // junk in the cached resolution or the hash comes back as it is in TypeScript: Rust gives a
                // typed answer (anchors.rs says which), and the reason is the same
                differences.same(
                    || format!("the reason of resolveWith({anchor}), {what}"),
                    &json!(answer.reason),
                    expected.get("reason").unwrap_or(&Value::Null),
                );
                echoed += 1;
                continue;
            }
            differences.same(
                || format!("resolveWith({anchor}), {what}"),
                &json!(answer),
                expected,
            );
        }
    }
    assert!(type_errors > 0 && echoed > 0);
    differences.finish();
}

#[test]
fn golden_collect_anchors_and_reresolve_explainer_answer_as_typescript_does_on_odd_explainers() {
    let g = golden();
    let base = "a".repeat(40);
    let mut differences = Differences::default();
    for (n, case) in golden_list(CASES, "anchors.explainers").iter().enumerate() {
        let explainer = Explainer::from_value(case["explainer"].clone()).expect("an object");
        let sites: Vec<Value> = collect_anchors(&explainer)
            .iter()
            .map(|site| {
                json!({
                    "path": site.path,
                    "elementId": site.element_id,
                    "owner": site.owner,
                    "origin": site.origin_value,
                    "userFields": site.user_fields,
                    "viewId": site.view_id,
                    "anchor": site.anchor,
                })
            })
            .collect();
        differences.same(
            || format!("collectAnchors of explainer {n}"),
            &Value::Array(sites),
            &typed_entries(&case["sites"]),
        );

        let edited = g.cache(&g.edited_texts, &base);
        let (out, report) = reresolve_explainer(
            &explainer,
            &g.edited_model,
            &edited,
            &ResolveOptions::default(),
        )
        .expect("no TypeError");
        differences.same_text(
            || format!("reresolveExplainer of explainer {n}"),
            &json!({ "explainer": out.0, "report": report }),
            &json!({ "explainer": case["reresolved"]["explainer"], "report": typed_report(&case["reresolved"]["report"]) }),
        );

        let texts = g.cache(&g.texts, &base);
        let options = ResolveOptions {
            index_path: Some(".explainer/index-new.json".to_string()),
        };
        let (out, report) =
            reresolve_explainer(&explainer, &g.model, &texts, &options).expect("no TypeError");
        differences.same_text(
            || format!("reresolveExplainer of explainer {n} with a path"),
            &json!({
                "hash": hash_text(&xpl_core::util::json_stringify(&Value::Object(out.0.clone()))),
                "index": out.0.get("index"),
                "repo": out.0.get("repo"),
                "report": report,
            }),
            &json!({
                "hash": case["withPath"]["hash"],
                "index": case["withPath"]["index"],
                "repo": case["withPath"]["repo"],
                "report": typed_report(&case["withPath"]["report"]),
            }),
        );

        let unread = TextCache::new(|_| None);
        let (_, report) = reresolve_explainer(
            &explainer,
            &g.edited_model,
            &unread,
            &ResolveOptions::default(),
        )
        .expect("no TypeError");
        differences.same_text(
            || format!("report of explainer {n} without text"),
            &json!(report),
            &typed_report(&case["unread"]),
        );

        let hint = xpl_core::stored_symbol_hints(&explainer);
        let hints: Vec<Value> = case["hints"]
            .as_array()
            .expect("hints")
            .iter()
            .map(|entry| {
                let (file, symbol) = (
                    entry[0].as_str().expect("a file"),
                    entry[1].as_str().expect("a symbol"),
                );
                let found = hint(file, symbol).map(|hint| {
                    let mut out = serde_json::Map::new();
                    if let Some(lines) = hint.lines {
                        out.insert("lines".to_string(), json!(lines));
                    }
                    if let Some(hash) = hint.hash {
                        out.insert("hash".to_string(), json!(hash));
                    }
                    Value::Object(out)
                });
                json!([file, symbol, found])
            })
            .collect();
        differences.same(
            || format!("storedSymbolHints of explainer {n}"),
            &Value::Array(hints),
            &case["hints"],
        );
    }
    differences.finish();
}

#[test]
fn golden_a_stored_hint_steers_the_candidates_of_a_symbol_that_is_gone() {
    let g = golden();
    let base = "a".repeat(40);
    let explainer = Explainer::from_value(golden_list(CASES, "anchors.hintExplainer").remove(0))
        .expect("an object");
    let hint = xpl_core::stored_symbol_hints(&explainer);
    let mut differences = Differences::default();
    for case in golden_list(CASES, "anchors.hinted") {
        let texts = g.cache(&g.edited_texts, &base);
        let options = xpl_core::MakeAnchorOptions {
            symbol_hint: Some(&hint),
            ..Default::default()
        };
        let hinted = make_anchor(&case[0], &g.edited_model, &texts, &options);
        differences.same(
            || format!("makeAnchor({}) with hints", case[0]),
            &made_json(hinted),
            &case[1],
        );
        let plain = make_anchor(&case[0], &g.edited_model, &texts, &Default::default());
        differences.same(
            || format!("makeAnchor({})", case[0]),
            &made_json(plain),
            &case[2],
        );
    }
    differences.finish();
}

// ─── Compared with TypeScript on the real indexes: tests/golden/<name>.source.json ──────────────

#[test]
fn golden_make_anchor_answers_as_typescript_does_on_the_real_indexes() {
    let mut differences = Differences::default();
    for source in golden_sources() {
        let (real, none) = (source.texts("real"), source.texts("none"));
        for case in source.list("made") {
            let input = &case[0];
            let made = make_anchor(input, &source.index, &real, &Default::default());
            differences.same_text(
                || format!("makeAnchor({input}) in {}", source.name),
                &made_json(made),
                &case[1],
            );
            let unread = make_anchor(input, &source.index, &none, &Default::default());
            differences.same_text(
                || format!("makeAnchor({input}) in {} without text", source.name),
                &made_json(unread),
                &case[2],
            );
        }
    }
    differences.finish();
}

#[test]
fn golden_every_anchor_of_the_committed_explainers_resolves_as_in_typescript() {
    const READERS: [&str; 3] = ["real", "none", "shifted"];
    let mut differences = Differences::default();
    let mut explainers = 0;
    for source in golden_sources() {
        let Some(explainer) = &source.explainer else {
            continue;
        };
        explainers += 1;
        let name = &source.name;
        let sites = collect_anchors(explainer);
        let listed: Vec<Value> = sites
            .iter()
            .map(|site| {
                json!([
                    site.element_id,
                    site.path,
                    site.origin_value,
                    site.user_fields
                ])
            })
            .collect();
        differences.same(
            || format!("collectAnchors of {name}"),
            &Value::Array(listed),
            &json!(source.list("sites")),
        );

        let resolved = source.list("resolved");
        assert_eq!(sites.len(), resolved.len(), "{name}");
        for (site, case) in sites.iter().zip(&resolved) {
            assert_eq!(site.anchor, &case[0], "{name}");
            let anchor = site.anchor;
            differences.same(
                || format!("describeAnchor({anchor})"),
                &json!(xpl_core::describe_anchor(anchor)),
                &case[1],
            );
            for (n, reader) in READERS.iter().enumerate() {
                let answer = xpl_core::resolve_with(
                    anchor,
                    &source.index,
                    &source.texts(reader),
                    explainer.get("change"),
                )
                .expect("no TypeError");
                differences.same_text(
                    || format!("resolveWith({anchor}) in {name}, {reader} texts"),
                    &json!(answer),
                    &case[2 + n],
                );
            }
        }

        let hint = xpl_core::stored_symbol_hints(explainer);
        for case in source.list("hints") {
            let (file, symbol) = (
                case[0].as_str().expect("a file"),
                case[1].as_str().expect("a symbol"),
            );
            let found =
                hint(file, symbol).map(|hint| json!({ "lines": hint.lines, "hash": hint.hash }));
            differences.same(
                || format!("the stored hint of {file}#{symbol} in {name}"),
                &json!(found),
                &case[2],
            );
        }

        let hash_of = |explainer: &Explainer| {
            hash_text(&xpl_core::util::json_stringify(&Value::Object(
                explainer.0.clone(),
            )))
        };
        for case in source.list("reresolved") {
            let reader = case[0].as_str().expect("a reader");
            let options = ResolveOptions {
                index_path: case[1].as_str().map(str::to_string),
            };
            let (out, report) =
                reresolve_explainer(explainer, &source.index, &source.texts(reader), &options)
                    .expect("no TypeError");
            differences.same_text(
                || {
                    format!(
                        "reresolveExplainer of {name}, {reader} texts, path {}",
                        case[1]
                    )
                },
                &json!([hash_of(&out), report]),
                &json!([case[2], case[3]]),
            );
        }
        let shifted = source.texts("shifted");
        let (once, _) = reresolve_explainer(
            explainer,
            &source.index,
            &shifted,
            &ResolveOptions::default(),
        )
        .expect("no TypeError");
        let (twice, report) =
            reresolve_explainer(&once, &source.index, &shifted, &ResolveOptions::default())
                .expect("no TypeError");
        differences.same_text(
            || format!("the second reresolveExplainer of {name} over shifted texts"),
            &json!([hash_of(&twice), report]),
            &source.list("settled")[0],
        );
    }
    assert!(
        explainers >= 3,
        "the ts, py and go fixtures have a committed explainer"
    );
    differences.finish();
}
