//! Port of `packages/indexer/test/framework.test.ts`: spans, the span index, symbol assembly and lookup.
//!
//! Not ported: "handles many spans quickly", a clock in a test.

use std::collections::HashMap;

use xpl_core::{hash_text, slice_lines, split_lines, IndexedSymbol, Range, SymbolKind};
use xpl_indexer::ast::{points_to_span, span_contains, SpanIndex};
use xpl_indexer::languages::types::{Span, SymbolDraft};
use xpl_indexer::symbols::{assemble_symbols, SymbolEntry, SymbolLookup};

const fn span(start_line: i64, start_col: i64, end_line: i64, end_col: i64) -> Span {
    Span::new(start_line, start_col, end_line, end_col)
}

// ─── pointsToSpan ───────────────────────────────────────────────────────────────────────────────

const LINES: [&str; 5] = ["const a = 1;", "", "function f() {", "}", ""];

#[test]
fn points_convert_0_based_rows_and_columns_with_an_exclusive_end_to_1_based_inclusive() {
    // `const` on row 0: columns 0..5 (exclusive)
    assert_eq!(points_to_span(0, 0, 0, 5, &LINES), span(1, 1, 1, 5));
    // `f` in `function f`: row 2, columns 9..10
    assert_eq!(points_to_span(2, 9, 2, 10, &LINES), span(3, 10, 3, 10));
}

#[test]
fn a_node_that_ends_at_column_0_of_a_later_row_ends_at_the_end_of_the_previous_line() {
    assert_eq!(points_to_span(2, 0, 4, 0, &LINES), span(3, 1, 4, 1)); // `}` line has length 1
    assert_eq!(points_to_span(0, 0, 1, 0, &LINES), span(1, 1, 1, 12));
}

#[test]
fn zero_width_nodes_are_widened_to_one_column_and_empty_last_lines_get_column_1() {
    assert_eq!(points_to_span(0, 3, 0, 3, &LINES), span(1, 4, 1, 4));
    assert_eq!(points_to_span(0, 0, 2, 0, &LINES), span(1, 1, 2, 1));
}

#[test]
fn a_column_counts_utf16_code_units() {
    // a row that ends at column 0 of the next: the end is the length of the line in code units
    assert_eq!(points_to_span(0, 0, 1, 0, &["a😀é", ""]), span(1, 1, 1, 4));
}

// ─── spanContains ───────────────────────────────────────────────────────────────────────────────

#[test]
fn span_contains_is_inclusive_on_both_ends_and_line_aware() {
    let s = span(2, 5, 4, 3);
    assert!(span_contains(&s, 2, 5));
    assert!(!span_contains(&s, 2, 4));
    assert!(span_contains(&s, 3, 1));
    assert!(span_contains(&s, 3, 999));
    assert!(span_contains(&s, 4, 3));
    assert!(!span_contains(&s, 4, 4));
    assert!(!span_contains(&s, 1, 9));
    assert!(!span_contains(&s, 5, 1));
}

// ─── SpanIndex ──────────────────────────────────────────────────────────────────────────────────

#[test]
fn the_span_index_finds_the_innermost_of_nested_spans_in_any_input_order() {
    let index = SpanIndex::new([
        (span(3, 3, 5, 4), "method"),
        (span(1, 1, 10, 1), "class"),
        (span(4, 5, 4, 20), "nested"),
        (span(12, 1, 14, 1), "other"),
    ]);
    assert_eq!(index.innermost(4, 10), Some(&"nested"));
    assert_eq!(index.innermost(4, 21), Some(&"method"));
    assert_eq!(index.innermost(5, 1), Some(&"method"));
    assert_eq!(index.innermost(6, 1), Some(&"class"));
    assert_eq!(index.innermost(1, 1), Some(&"class"));
    assert_eq!(index.innermost(11, 1), None);
    assert_eq!(index.innermost(13, 1), Some(&"other"));
    assert_eq!(index.innermost(15, 1), None);
    assert_eq!(index.containing(4, 10), [&"nested", &"method", &"class"]);
    assert_eq!(index.size(), 4);
}

#[test]
fn the_span_index_distinguishes_siblings_that_share_a_line_by_column() {
    let index = SpanIndex::new([
        (span(1, 1, 1, 30), "outer"),
        (span(1, 3, 1, 10), "a"),
        (span(1, 12, 1, 20), "b"),
    ]);
    assert_eq!(index.innermost(1, 5), Some(&"a"));
    assert_eq!(index.innermost(1, 15), Some(&"b"));
    assert_eq!(index.innermost(1, 11), Some(&"outer"));
    assert_eq!(index.innermost(1, 25), Some(&"outer"));
}

#[test]
fn the_span_index_treats_the_later_of_identical_spans_as_inner_and_may_be_empty() {
    let same = SpanIndex::new([(span(1, 1, 1, 9), "first"), (span(1, 1, 1, 9), "second")]);
    assert_eq!(same.innermost(1, 5), Some(&"second"));
    let empty: SpanIndex<&str> = SpanIndex::new([]);
    assert_eq!(empty.innermost(1, 1), None);
}

// ─── assembleSymbols ────────────────────────────────────────────────────────────────────────────

fn draft(path: &str, start_line: i64, end_line: i64) -> SymbolDraft {
    SymbolDraft::new(path, SymbolKind::Function, span(start_line, 1, end_line, 2))
}

fn child(path: &str, start_line: i64, end_line: i64, parent: &str) -> SymbolDraft {
    SymbolDraft {
        kind: SymbolKind::Method,
        parent_path: Some(parent.to_string()),
        ..draft(path, start_line, end_line)
    }
}

fn class(path: &str, start_line: i64, end_line: i64) -> SymbolDraft {
    SymbolDraft {
        kind: SymbolKind::Class,
        ..draft(path, start_line, end_line)
    }
}

const TEXT: &str = "l1\nl2\nl3\nl4\nl5\nl6\n";

fn assemble(file: &str, drafts: &[SymbolDraft]) -> Vec<SymbolEntry> {
    assemble_symbols(file, &split_lines(TEXT), drafts).entries
}

fn by_path(entries: &[SymbolEntry]) -> HashMap<&str, &IndexedSymbol> {
    entries
        .iter()
        .map(|e| (e.symbol.path.as_str(), &e.symbol))
        .collect()
}

fn lines_of(start_line: i64, end_line: i64) -> Range {
    Range {
        start_line,
        end_line,
        ..Range::default()
    }
}

#[test]
fn assembly_sorts_drafts_by_position_builds_ids_whole_line_ranges_and_hashes_of_the_full_lines() {
    let entries = assemble("f.ts", &[draft("b", 4, 5), draft("a", 1, 3)]);
    let ids: Vec<&str> = entries.iter().map(|e| e.symbol.id.as_str()).collect();
    assert_eq!(ids, ["f.ts#a", "f.ts#b"]);
    let a = &entries[0].symbol;
    assert_eq!(a.range, lines_of(1, 3));
    assert_eq!(a.file, "f.ts");
    assert_eq!(a.path, "a");
    assert_eq!(a.hash, hash_text(&slice_lines(TEXT, &lines_of(1, 3))));
    assert_eq!(entries[0].span, span(1, 1, 3, 2)); // columns are kept internally
    assert_eq!(entries[0].base_path, "a");
}

#[test]
fn assembly_numbers_duplicate_paths_in_source_order_and_remembers_the_pre_dedup_path() {
    let entries = assemble(
        "f.ts",
        &[
            draft("x", 5, 5),
            draft("x", 1, 1),
            draft("x", 3, 3),
            draft("y", 2, 2),
        ],
    );
    let paths: Vec<&str> = entries.iter().map(|e| e.symbol.path.as_str()).collect();
    assert_eq!(paths, ["x", "y", "x~2", "x~3"]);
    let base: Vec<&str> = entries.iter().map(|e| e.base_path.as_str()).collect();
    assert_eq!(base, ["x", "y", "x", "x"]);
}

#[test]
fn assembly_resolves_a_parent_path_to_the_draft_that_contains_the_child() {
    let entries = assemble(
        "f.ts",
        &[
            class("A", 1, 2),
            class("A", 3, 5),
            child("A.m", 4, 4, "A"),
            child("A.n", 1, 1, "A"),
        ],
    );
    let symbols = by_path(&entries);
    assert_eq!(symbols["A.m"].parent.as_deref(), Some("f.ts#A~2"));
    assert_eq!(symbols["A.n"].parent.as_deref(), Some("f.ts#A"));
}

#[test]
fn a_parent_that_does_not_contain_the_child_still_applies_and_a_missing_parent_leaves_none() {
    let entries = assemble(
        "f.go",
        &[
            class("Runner", 1, 2),
            child("Runner.Dispatch", 4, 6, "Runner"),
            child("Other.Method", 3, 3, "Other"),
        ],
    );
    let symbols = by_path(&entries);
    assert_eq!(
        symbols["Runner.Dispatch"].parent.as_deref(),
        Some("f.go#Runner")
    );
    assert_eq!(symbols["Other.Method"].parent, None);
    assert_eq!(symbols["Runner"].parent, None);
}

#[test]
fn assembly_drops_drafts_with_an_empty_path_and_clamps_inverted_ranges() {
    let entries = assemble("f.ts", &[draft("", 1, 1), draft("ok", 2, 1)]);
    let paths: Vec<&str> = entries.iter().map(|e| e.symbol.path.as_str()).collect();
    assert_eq!(paths, ["ok"]);
    assert_eq!(entries[0].symbol.range, lines_of(2, 2));
}

#[test]
fn hashes_preserve_indentation_and_blank_lines_like_anchors_do() {
    let hash = |file: &str, lines: &[&str], end: i64| {
        assemble_symbols(file, lines, &[draft("s", 1, end)]).entries[0]
            .symbol
            .hash
            .clone()
    };
    assert_ne!(
        hash("a.ts", &["  x = 1", "", "y = 2"], 3),
        hash("b.ts", &["x = 1", "y = 2"], 2)
    );
}

// ─── SymbolLookup ───────────────────────────────────────────────────────────────────────────────

fn lookup() -> SymbolLookup {
    let lines = split_lines("class A { m() {} n() {} }\nfunction f() {\n  g();\n}\n");
    let method = |path: &str, range: Span| SymbolDraft {
        parent_path: Some("A".to_string()),
        ..SymbolDraft::new(path, SymbolKind::Method, range)
    };
    let entries = assemble_symbols(
        "f.ts",
        &lines,
        &[
            SymbolDraft::new("A", SymbolKind::Class, span(1, 1, 1, 25)),
            method("A.m", span(1, 11, 1, 16)),
            method("A.n", span(1, 18, 1, 23)),
            SymbolDraft::new("f", SymbolKind::Function, span(2, 1, 4, 1)),
        ],
    )
    .entries;
    SymbolLookup::new(&entries)
}

#[test]
fn the_lookup_finds_the_innermost_symbol_at_a_position_telling_same_line_symbols_apart() {
    let lookup = lookup();
    let path = |file: &str, line: i64, col: i64| {
        lookup
            .innermost(file, line, Some(col))
            .map(|s| s.path.as_str())
    };
    assert_eq!(path("f.ts", 1, 12), Some("A.m"));
    assert_eq!(path("f.ts", 1, 19), Some("A.n"));
    assert_eq!(path("f.ts", 1, 17), Some("A"));
    assert_eq!(path("f.ts", 3, 3), Some("f"));
    assert_eq!(path("f.ts", 5, 1), None);
    assert_eq!(path("missing.ts", 1, 1), None);
}

#[test]
fn from_id_falls_back_to_the_module_scope_and_get_and_entry_look_up_by_id() {
    let lookup = lookup();
    assert_eq!(lookup.from_id("f.ts", 3, Some(3)), "f.ts#f");
    assert_eq!(lookup.from_id("f.ts", 9, Some(1)), "f.ts#");
    assert_eq!(
        lookup.get("f.ts#A.m").map(|s| s.kind),
        Some(SymbolKind::Method)
    );
    assert_eq!(
        lookup.entry("f.ts#A.m").map(|e| e.span),
        Some(span(1, 11, 1, 16))
    );
    assert!(lookup.get("f.ts#nope").is_none());
}

#[test]
fn line_only_queries_use_whole_lines() {
    let lookup = lookup();
    let path = |line: i64| {
        lookup
            .innermost("f.ts", line, None)
            .map(|s| s.path.as_str())
    };
    assert_eq!(path(3), Some("f"));
    assert_eq!(path(1), Some("A"));
}
