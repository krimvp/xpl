//! Port of `packages/cli/test/refs-hierarchy.test.ts`.
//!
//! `xpl refs --depth n` on a small made-up index: a subtree is printed once (and again, deeper, when the first
//! print stopped short of what a nearer occurrence needs), and `--max-children` caps every level.

mod common;

use std::collections::HashMap;

use common::{indexed_copy, is_match, lines, xpl, xpl_json};
use regex::Regex;
use serde_json::json;
use xpl_cli::ref_data::{
    build_ref_tree, ref_tree_json, render_ref_tree, RefDirection, RefEntry, RefKind, RefKinds,
    RefNode, RefTreeOptions, TreeEntry,
};
use xpl_cli::target::resolve_target;
use xpl_core::{IndexModel, Range, Resolution, Span, SymbolIndex, INDEX_SCHEMA};

/// `names` are functions of a.ts, ten lines each; `calls` are `[caller, callee]` pairs, one line apart.
fn world(names: &[&str], calls: &[(&str, &str)]) -> IndexModel {
    let line: HashMap<&str, i64> = names
        .iter()
        .enumerate()
        .map(|(i, name)| (*name, 1 + i as i64 * 10))
        .collect();
    let mut used: HashMap<&str, i64> = HashMap::new();
    let refs: Vec<_> = calls
        .iter()
        .map(|(from, to)| {
            let n = used.get(from).copied().unwrap_or(0) + 1;
            used.insert(from, n);
            let at = line[from] + n.min(8);
            json!({
                "from": format!("a.ts#{from}"),
                "to": format!("a.ts#{to}"),
                "kind": "call",
                "site": { "startLine": at, "endLine": at },
                "resolution": "precise",
            })
        })
        .collect();
    let symbols: Vec<_> = names
        .iter()
        .map(|name| {
            json!({
                "id": format!("a.ts#{name}"),
                "file": "a.ts",
                "path": name,
                "kind": "function",
                "range": { "startLine": line[name], "endLine": line[name] + 9 },
                "hash": format!("h-{name}"),
            })
        })
        .collect();
    let index: SymbolIndex = serde_json::from_value(json!({
        "schema": INDEX_SCHEMA,
        "commit": "c1",
        "tool": "test",
        "languages": {},
        "files": [{ "path": "a.ts", "language": "typescript", "hash": "h", "lines": names.len() * 10 }],
        "symbols": symbols,
        "refs": refs,
    }))
    .expect("a symbol index");
    IndexModel::new(index)
}

fn kinds_call() -> RefKinds {
    RefKinds::of([RefKind::Call])
}

/// `opts` of TypeScript's `print`: `limit` is 0 and the kinds are calls unless given.
fn options(depth: i64, max_children: Option<i64>, kinds: &RefKinds) -> RefTreeOptions<'_> {
    RefTreeOptions {
        depth,
        max_children,
        limit: 0,
        kinds: Some(kinds),
        tests: false,
    }
}

fn print(model: &IndexModel, start: &str, depth: i64, max_children: Option<i64>) -> Vec<String> {
    let target = resolve_target(model, &format!("sym:a.ts#{start}")).expect("a symbol");
    let kinds = kinds_call();
    let tree = build_ref_tree(
        model,
        &target,
        RefDirection::Out,
        options(depth, max_children, &kinds),
    );
    let mut out = Vec::new();
    render_ref_tree(
        &tree.nodes,
        RefDirection::Out,
        target.id(),
        1,
        tree.more,
        &mut out,
    );
    out
}

fn names(lines: &[String]) -> Vec<String> {
    let name = Regex::new(r"sym:a\.ts#(\w+)").expect("a pattern");
    lines
        .iter()
        .map(|l| match name.captures(l) {
            Some(found) => found[1].to_string(),
            None => l.trim().to_string(),
        })
        .collect()
}

fn count(lines: &[String], needle: &str) -> usize {
    lines.iter().filter(|l| l.contains(needle)).count()
}

// ─── refs --depth: a subtree is printed once ────────────────────────────────────────────────────

#[test]
fn marks_a_repeat_as_expanded_above_instead_of_printing_its_subtree_again() {
    // A calls B and B2; both call C; C calls D. C is expanded under B, where it is met first.
    let model = world(
        &["A", "B", "B2", "C", "D"],
        &[("A", "B"), ("A", "B2"), ("B", "C"), ("B2", "C"), ("C", "D")],
    );
    let lines = print(&model, "A", 3, None);
    assert_eq!(names(&lines), ["B", "C", "D", "B2", "C"]);
    assert!(is_match(&lines[4], r"sym:a\.ts#C .*\(expanded above\)$"));
    assert_eq!(count(&lines, "(expanded above)"), 1);
}

#[test]
fn expands_it_again_deeper_when_the_first_print_stopped_short_of_what_the_nearer_one_needs() {
    // A calls B and C; B calls C; C calls D; D calls E. Depth 3: under B, C is met on the last levels and
    // shows D only; under A it is one level nearer and must show D -> E too
    let model = world(
        &["A", "B", "C", "D", "E"],
        &[("A", "B"), ("A", "C"), ("B", "C"), ("C", "D"), ("D", "E")],
    );
    let lines = print(&model, "A", 3, None);
    assert_eq!(names(&lines), ["B", "C", "D", "C", "D", "E"]);
    assert_eq!(count(&lines, "(expanded above)"), 0);
    // the other way round: the deeper print comes first, the later, shallower one is a repeat
    let first = world(
        &["A", "B", "C", "D", "E"],
        &[("A", "C"), ("A", "B"), ("B", "C"), ("C", "D"), ("D", "E")],
    );
    let again = print(&first, "A", 3, None);
    assert_eq!(names(&again), ["C", "D", "E", "B", "C"]);
    assert!(is_match(&again[4], r"\(expanded above\)$"));
}

#[test]
fn does_not_mark_a_repeat_of_an_element_that_has_nothing_below_it() {
    // B and C both call D, which calls nothing: no subtree was printed above, so there is nothing to point back to
    let model = world(
        &["A", "B", "C", "D"],
        &[("A", "B"), ("A", "C"), ("B", "D"), ("C", "D")],
    );
    let lines = print(&model, "A", 3, None);
    assert_eq!(names(&lines), ["B", "D", "C", "D"]);
    assert_eq!(count(&lines, "(expanded above)"), 0);
    // two calls of such a function from one place, on the first level a hierarchy expands
    let twice = world(&["A", "D"], &[("A", "D"), ("A", "D")]);
    let pair = print(&twice, "A", 2, None);
    assert_eq!(names(&pair), ["D", "D"]);
    assert_eq!(count(&pair, "(expanded above)"), 0);
}

#[test]
fn marks_a_cycle_and_never_expands_the_subject_again() {
    let model = world(&["A", "B"], &[("A", "B"), ("B", "A")]);
    let lines = print(&model, "A", 4, None);
    assert_eq!(names(&lines), ["B", "A"]);
    assert!(is_match(&lines[1], r"\(cycle\)$"));
}

// ─── refs --max-children ────────────────────────────────────────────────────────────────────────

/// H calls G1..G20; G1 calls K1..K20.
fn hub() -> IndexModel {
    let mut calls: Vec<(String, String)> = Vec::new();
    let mut list = vec!["H".to_string()];
    for i in 1..=20 {
        list.push(format!("G{i}"));
        calls.push(("H".to_string(), format!("G{i}")));
    }
    for i in 1..=20 {
        list.push(format!("K{i}"));
        calls.push(("G1".to_string(), format!("K{i}")));
    }
    let list: Vec<&str> = list.iter().map(String::as_str).collect();
    let calls: Vec<(&str, &str)> = calls
        .iter()
        .map(|(from, to)| (from.as_str(), to.as_str()))
        .collect();
    world(&list, &calls)
}

#[test]
fn caps_every_level_of_a_hierarchy_root_included_and_says_how_many_were_left_out() {
    let lines = print(&hub(), "H", 2, Some(15));
    let top: Vec<&String> = lines.iter().filter(|l| is_match(l, r"^ {2}\S")).collect();
    assert_eq!(top.iter().filter(|l| l.contains("call")).count(), 15);
    assert_eq!(
        *top.last().expect("a line"),
        "  ... +5 more (--max-children 0 lists all)"
    );
    // G1's own callees: 15 shown, 5 more
    let g1 = lines
        .iter()
        .position(|l| l.contains("sym:a.ts#G1 "))
        .expect("G1");
    assert!(lines[g1 + 1..g1 + 16]
        .iter()
        .all(|l| l.starts_with("    call")));
    assert_eq!(
        lines[g1 + 16],
        "    ... +5 more (--max-children 0 lists all)"
    );
    assert_eq!(lines.len(), 15 + 1 + 15 + 1);
}

#[test]
fn does_not_cap_a_flat_list_depth_1_only_limit_cuts_that() {
    let model = hub();
    let target = resolve_target(&model, "sym:a.ts#H").expect("a symbol");
    let kinds = kinds_call();
    let tree = build_ref_tree(
        &model,
        &target,
        RefDirection::Out,
        options(1, Some(3), &kinds),
    );
    assert_eq!(tree.nodes.len(), 20);
    assert_eq!(tree.more, 0);
    let mut out = Vec::new();
    render_ref_tree(&tree.nodes, RefDirection::Out, target.id(), 1, 0, &mut out);
    assert_eq!(count(&out, "more"), 0);
}

#[test]
fn zero_or_no_value_lists_everything() {
    for max_children in [Some(0), None] {
        let lines = print(&hub(), "H", 2, max_children);
        assert_eq!(count(&lines, "call"), 20 + 20);
        assert_eq!(count(&lines, "more"), 0);
    }
}

#[test]
fn a_cut_list_keeps_the_first_ones_in_source_order_and_counts_the_rest_in_the_json_tree() {
    let model = hub();
    let target = resolve_target(&model, "sym:a.ts#H").expect("a symbol");
    let kinds = kinds_call();
    let tree = build_ref_tree(
        &model,
        &target,
        RefDirection::Out,
        options(2, Some(2), &kinds),
    );
    assert_eq!(tree.total, 20); // the subject's own count is not the cut one
    let ids: Vec<&str> = tree.nodes.iter().map(|n| n.entry.id()).collect();
    assert_eq!(ids, ["sym:a.ts#G1", "sym:a.ts#G2"]);
    assert_eq!(tree.more, 18);
    let json = ref_tree_json(&tree.nodes);
    assert_eq!(json[0]["id"], "sym:a.ts#G1");
    assert_eq!(json[0]["moreChildren"], 18);
    assert_eq!(json[0]["children"].as_array().expect("children").len(), 2);
    assert!(json[1].get("moreChildren").is_none()); // G2 calls nothing
}

#[test]
fn the_budget_of_limit_still_applies_and_a_cut_list_does_not_hide_the_cut() {
    let model = hub();
    let target = resolve_target(&model, "sym:a.ts#H").expect("a symbol");
    let kinds = kinds_call();
    let tree = build_ref_tree(
        &model,
        &target,
        RefDirection::Out,
        RefTreeOptions {
            limit: 5,
            ..options(2, Some(15), &kinds)
        },
    );
    assert!(tree.truncated);
}

// ─── xpl refs --max-children ────────────────────────────────────────────────────────────────────

#[test]
fn is_in_the_usage_and_the_help_defaults_to_15_and_reaches_the_output_and_the_json() {
    let dir = indexed_copy("ts-jobrunner");
    const DISPATCH: &str = "sym:src/runner.ts#Runner.dispatch";
    let help = xpl(&dir, &["refs", "--help"]);
    assert!(help.out.contains("[--max-children <n>]"));
    assert!(help.out.contains("--max-children <n>"));
    let capped = xpl(
        &dir,
        &[
            "refs",
            DISPATCH,
            "--depth",
            "2",
            "--kind",
            "call",
            "--max-children",
            "1",
        ],
    );
    let shown = lines(&capped.out);
    assert_eq!(
        shown.iter().filter(|l| is_match(l, r"^ {2}call ")).count(),
        1
    );
    assert!(shown
        .iter()
        .any(|l| is_match(l, r"^ {2}\.\.\. \+\d+ more \(--max-children 0 lists all\)$")));
    // the header still counts what there is: `/^out \((?!1\))\d+\):$/`
    assert!(is_match(shown[1], r"^out \(\d+\):$"));
    assert_ne!(shown[1], "out (1):");
    let flat = xpl(
        &dir,
        &["refs", DISPATCH, "--kind", "call", "--max-children", "1"],
    );
    assert!(!flat.out.contains("more (--max-children"));
    assert!(
        lines(&flat.out)
            .iter()
            .filter(|l| is_match(l, r"^ {2}call "))
            .count()
            > 3
    );
    let all = xpl(
        &dir,
        &[
            "refs",
            DISPATCH,
            "--depth",
            "2",
            "--kind",
            "call",
            "--max-children",
            "0",
        ],
    );
    assert!(!all.out.contains("more (--max-children"));
    let json = xpl_json(
        &dir,
        &[
            "refs",
            DISPATCH,
            "--depth",
            "2",
            "--kind",
            "call",
            "--max-children",
            "1",
        ],
    );
    assert_eq!(json.json["out"].as_array().expect("out").len(), 1);
    assert!(json.json["moreChildren"]["out"].as_i64().expect("a number") > 1);
    assert!(json.json["totals"]["out"].as_i64().expect("a number") > 2);
    let bad = xpl(&dir, &["refs", DISPATCH, "--max-children", "lots"]);
    assert_eq!(bad.code, 2);
}

// ─── renderRefTree on a very large tree ─────────────────────────────────────────────────────────

#[test]
fn prints_more_lines_than_a_call_takes_arguments_without_overflowing_the_stack() {
    let entry = TreeEntry::Ref(RefEntry {
        kind: RefKind::Call,
        id: "sym:a.py#f".to_string(),
        from: "sym:a.py#f".to_string(),
        to: "sym:a.py#g".to_string(),
        file: "a.py".to_string(),
        site: Range {
            start_line: 1,
            start_col: None,
            end_line: 1,
            end_col: None,
        },
        offset: Span { from: 0, to: 0 },
        resolution: Resolution::Heuristic,
    });
    let leaf = RefNode {
        entry: entry.clone(),
        note: None,
        children: None,
        more_impls: 0,
        more_children: 0,
    };
    let root = RefNode {
        children: Some(vec![leaf.clone(); 200_000]),
        ..leaf
    };
    let mut out = Vec::new();
    render_ref_tree(&[root], RefDirection::In, "sym:a.py#g", 1, 0, &mut out);
    assert_eq!(out.len(), 200_001);
}
