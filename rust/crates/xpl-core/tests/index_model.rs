//! Port of `packages/core/test/index-model.test.ts`.
//!
//! Not ported: "memoises asIndexModel per index object and passes models through". Rust has no
//! `asIndexModel` (see the header of `index_model.rs`), so there is nothing to test.

//!
//! After the ported tests: the model of real indexes against what TypeScript's model answers
//! (`tests/golden/<name>.expected.json`).

mod common;

use std::collections::HashMap;

use common::{file, jobrunner, make_world, sym, text_with, WorldDecl};
use serde_json::{json, Value};
use xpl_core::{
    is_test_file, IndexModel, IndexedFile, IndexedSymbol, Range, Reference, ReferenceKind,
    SymbolHint, SymbolKind,
};

fn paths<'a>(symbols: impl IntoIterator<Item = &'a IndexedSymbol>) -> Vec<&'a str> {
    symbols.into_iter().map(|s| s.path.as_str()).collect()
}

fn ids<'a>(symbols: impl IntoIterator<Item = &'a IndexedSymbol>) -> Vec<&'a str> {
    symbols.into_iter().map(|s| s.id.as_str()).collect()
}

#[test]
fn indexes_files_by_path_sorted() {
    let w = jobrunner();
    let m = &w.model;
    assert_eq!(
        m.files()
            .iter()
            .map(|f| f.path.as_str())
            .collect::<Vec<_>>(),
        [
            "config/default.yaml",
            "src/metrics.ts",
            "src/queue.ts",
            "src/runner.ts",
            "src/util/sleep.ts",
            "src/worker.ts",
            "test/retry.test.ts",
        ]
    );
    assert_eq!(m.file("src/queue.ts").map(|f| f.lines), Some(60));
    assert!(m.has_file("src/queue.ts"));
    assert!(!m.has_file("nope.ts"));
    assert_eq!(m.commit(), "c1");
}

#[test]
fn looks_symbols_up_by_id_and_by_file_and_path() {
    let w = jobrunner();
    let m = &w.model;
    assert_eq!(
        m.symbol("src/queue.ts#Queue.pop").map(|s| s.range),
        Some(Range::lines(5, 15))
    );
    assert_eq!(
        m.symbol_at("src/queue.ts", "Queue.pop")
            .map(|s| s.id.as_str()),
        Some("src/queue.ts#Queue.pop")
    );
    assert!(m.symbol("src/queue.ts#Nope").is_none());
    assert!(m.symbol_at("src/queue.ts", "Nope").is_none());
}

#[test]
fn lists_the_symbols_of_a_file_sorted_by_range_outer_before_inner() {
    let w = jobrunner();
    let m = &w.model;
    assert_eq!(
        paths(m.symbols_in_file("src/queue.ts")),
        [
            "Queue",
            "Queue.pop",
            "Queue.requeue",
            "Queue.ack",
            "Queue.deadLetter"
        ]
    );
    assert!(m.symbols_in_file("test/retry.test.ts").is_empty());
}

#[test]
fn knows_symbol_children_and_top_level_symbols() {
    let w = jobrunner();
    let m = &w.model;
    assert_eq!(
        paths(m.child_symbols("src/queue.ts#Queue")),
        [
            "Queue.pop",
            "Queue.requeue",
            "Queue.ack",
            "Queue.deadLetter"
        ]
    );
    assert_eq!(
        paths(m.top_level_symbols("src/runner.ts")),
        ["Runner", "backoffDelay"]
    );
    assert_eq!(
        m.parent_symbol("src/queue.ts#Queue.pop")
            .map(|s| s.id.as_str()),
        Some("src/queue.ts#Queue")
    );
    assert!(m.parent_symbol("src/queue.ts#Queue").is_none());
    assert!(m.symbol_within("src/queue.ts#Queue.pop", "src/queue.ts#Queue"));
    assert!(m.symbol_within("src/queue.ts#Queue.pop", "src/queue.ts#Queue.pop"));
    assert!(!m.symbol_within("src/queue.ts#Queue", "src/queue.ts#Queue.pop"));
}

#[test]
fn indexes_refs_by_from_and_to_module_scopes_included() {
    let w = jobrunner();
    let m = &w.model;
    assert_eq!(m.refs_from("src/runner.ts#Runner.dispatch").len(), 7);
    assert_eq!(
        m.refs_to("src/queue.ts#Queue.requeue")
            .iter()
            .map(|r| r.from.as_str())
            .collect::<Vec<_>>(),
        ["src/runner.ts#Runner.dispatch"]
    );
    assert_eq!(
        m.refs_from("src/runner.ts#")
            .iter()
            .map(|r| r.kind)
            .collect::<Vec<_>>(),
        [ReferenceKind::Import, ReferenceKind::Import]
    );
    assert!(m.refs_from("src/nothing.ts#").is_empty());
    assert_eq!(m.refs().len(), 12);
}

#[test]
fn derives_directories_root_excluded_and_their_children() {
    let w = jobrunner();
    let m = &w.model;
    assert_eq!(m.directories(), ["config", "src", "src/util", "test"]);
    assert!(m.has_directory("src/util"));
    assert!(!m.has_directory(""));
    assert_eq!(m.dir_parent("src/util"), Some("src"));
    assert_eq!(m.dir_parent("src"), Some(""));
    assert_eq!(m.dir_parent("nope"), None);
    assert_eq!(m.dir_children("").dirs, ["config", "src", "test"]);
    assert!(m.dir_children("").files.is_empty());
    assert_eq!(m.dir_children("src").dirs, ["src/util"]);
    assert_eq!(
        m.dir_children("src").files,
        [
            "src/metrics.ts",
            "src/queue.ts",
            "src/runner.ts",
            "src/worker.ts"
        ]
    );
    assert_eq!(m.files_under("src/util"), ["src/util/sleep.ts"]);
    assert_eq!(m.files_under("src").len(), 5);
    assert_eq!(m.files_under("").len(), 7);
    assert!(m.files_under("nope").is_empty());
}

#[test]
fn finds_the_innermost_symbol_at_a_line() {
    let w = jobrunner();
    let m = &w.model;
    let at = |file: &str, line: i64| m.innermost_symbol_at(file, line).map(|s| s.path.as_str());
    assert_eq!(at("src/runner.ts", 77), Some("Runner.dispatch"));
    assert_eq!(at("src/runner.ts", 12), Some("Runner"));
    assert_eq!(at("src/runner.ts", 98), Some("backoffDelay"));
    assert_eq!(at("src/runner.ts", 5), None);
    assert_eq!(at("src/nope.ts", 5), None);
}

#[test]
fn prefers_the_deeper_symbol_when_ranges_are_equal() {
    let one = make_world(WorldDecl {
        files: vec![file("a.ts").lines(5)],
        symbols: vec![
            sym("a.ts#A", 1, 3).kind(SymbolKind::Class),
            sym("a.ts#A.m", 1, 3),
        ],
        ..WorldDecl::default()
    });
    assert_eq!(
        one.model
            .innermost_symbol_at("a.ts", 2)
            .map(|s| s.path.as_str()),
        Some("A.m")
    );
}

#[test]
fn knows_module_scopes() {
    let w = jobrunner();
    let m = &w.model;
    assert_eq!(m.module_scope_id("src/queue.ts"), "src/queue.ts#");
    assert!(m.is_module_scope("src/queue.ts#"));
    assert!(!m.is_module_scope("nope.ts#"));
    assert!(!m.is_module_scope("src/queue.ts#Queue"));
    assert_eq!(m.file_of_symbol_id("src/queue.ts#"), Some("src/queue.ts"));
    assert_eq!(
        m.file_of_symbol_id("src/queue.ts#Queue.pop"),
        Some("src/queue.ts")
    );
    assert_eq!(m.file_of_symbol_id("nope.ts#"), None);
}

#[test]
fn suggests_symbols_same_last_segment_in_the_file_same_path_elsewhere() {
    let w = jobrunner();
    let m = &w.model;
    // TypeScript's defaults: limit 5, no hint
    let suggest = |file: &str, path: &str| m.suggest_symbols(file, path, 5, &SymbolHint::default());
    assert_eq!(
        ids(suggest("src/runner.ts", "Foo.dispatch")),
        ["src/runner.ts#Runner.dispatch"]
    );
    assert_eq!(
        suggest("src/runner.ts", "runner.DISPATCH")
            .first()
            .map(|s| s.id.as_str()),
        Some("src/runner.ts#Runner.dispatch")
    );
    assert_eq!(
        ids(suggest("src/worker.ts", "Queue.pop")),
        ["src/queue.ts#Queue.pop"]
    );
    assert!(suggest("src/runner.ts", "Nothing.like.this").is_empty());
    assert_eq!(
        m.suggest_symbols("src/queue.ts", "X.pop", 1, &SymbolHint::default())
            .len(),
        1
    );
}

#[test]
fn suggests_files_by_base_name_and_by_substring() {
    let w = jobrunner();
    let m = &w.model;
    assert_eq!(m.suggest_files("queue.ts", 5), ["src/queue.ts"]);
    assert_eq!(m.suggest_files("lib/queue.ts", 5), ["src/queue.ts"]);
    assert_eq!(m.suggest_files("sleep", 5), ["src/util/sleep.ts"]);
    assert!(m.suggest_files("zzz", 5).is_empty());
}

#[test]
fn ignores_duplicate_paths_and_ids_first_wins_and_tolerates_dangling_parents() {
    let w = jobrunner();
    let mut index = w.index.clone();
    index.files.push(IndexedFile {
        lines: 999,
        ..w.index.files[0].clone()
    });
    index.symbols.push(IndexedSymbol {
        range: Range::lines(1, 2),
        ..w.index.symbols[0].clone()
    });
    index.symbols.push(IndexedSymbol {
        id: "src/queue.ts#Orphan".to_string(),
        file: "src/queue.ts".to_string(),
        path: "Orphan".to_string(),
        kind: SymbolKind::Function,
        range: Range::lines(56, 57),
        hash: "sha256:000000000000".to_string(),
        parent: Some("src/queue.ts#Gone".to_string()),
        provider: None,
    });
    let dup = IndexModel::new(index);
    assert_eq!(dup.files().len(), w.index.files.len());
    assert_eq!(dup.symbols().len(), w.index.symbols.len() + 1);
    assert_eq!(
        dup.symbol(&w.index.symbols[0].id).map(|s| s.range),
        Some(w.index.symbols[0].range)
    );
    assert!(paths(dup.top_level_symbols("src/queue.ts")).contains(&"Orphan"));
}

#[test]
fn accepts_an_index_without_refs() {
    let tiny = make_world(WorldDecl {
        files: vec![file("a.ts").text(&text_with(3, &[]))],
        ..WorldDecl::default()
    });
    assert!(tiny.model.refs().is_empty());
    assert!(tiny.model.directories().is_empty());
    assert_eq!(tiny.model.dir_children("").files, ["a.ts"]);
}

// ─── Compared with TypeScript ───────────────────────────────────────────────────────────────────

/// Every golden index with its model and TypeScript's answers about it.
fn golden_models() -> Vec<(String, IndexModel, Value)> {
    common::golden_indexes()
        .into_iter()
        .map(|(name, text)| {
            let model = IndexModel::new(common::read_index(&text));
            let expected = common::expected(&name);
            (name, model, expected)
        })
        .collect()
}

fn id_or_null(symbol: Option<&IndexedSymbol>) -> Value {
    symbol.map_or(Value::Null, |s| json!(s.id))
}

#[test]
fn the_lists_and_directories_of_a_real_index_are_those_of_the_typescript_model() {
    for (name, m, expected) in golden_models() {
        let model = &expected["model"][0];
        assert_eq!(m.commit(), model["commit"], "{name}");
        let files: Vec<&str> = m.files().iter().map(|f| f.path.as_str()).collect();
        assert_eq!(files, common::strings(&model["files"]), "{name}: files");
        assert_eq!(m.symbols().len() as u64, model["symbolCount"], "{name}");
        assert_eq!(m.refs().len() as u64, model["refCount"], "{name}");
        assert_eq!(
            m.directories(),
            common::strings(&model["directories"]),
            "{name}"
        );
        // a sample of the symbols, in the model's order
        let mut ours = m.symbols().iter().map(|s| s.id.as_str());
        for wanted in common::strings(&model["symbols"]) {
            assert!(
                ours.any(|id| id == wanted),
                "{name}: {wanted} is missing or out of order"
            );
        }

        let dirs = expected["dirs"].as_array().expect("dirs");
        assert_eq!(dirs.len(), m.directories().len() + 2);
        for case in dirs {
            let dir = case["dir"].as_str().expect("dir");
            assert_eq!(m.has_directory(dir), case["has"] == true, "{name}: {dir:?}");
            assert_eq!(
                m.dir_parent(dir),
                case["parent"].as_str(),
                "{name}: {dir:?}"
            );
            let children = m.dir_children(dir);
            assert_eq!(
                children.dirs,
                common::strings(&case["children"]["dirs"]),
                "{name}: {dir:?}"
            );
            assert_eq!(
                children.files,
                common::strings(&case["children"]["files"]),
                "{name}: {dir:?}"
            );
            assert_eq!(
                m.files_under(dir),
                common::strings(&case["under"]),
                "{name}: {dir:?}"
            );
        }
    }
}

#[test]
fn the_symbols_and_references_of_a_real_index_are_found_as_the_typescript_model_finds_them() {
    let mut full = 0;
    for (name, m, expected) in golden_models() {
        let (Some(files), Some(symbols)) =
            (expected["files"].as_array(), expected["symbols"].as_array())
        else {
            continue; // an index that only gets the short questions (golden.mts, FULL)
        };
        full += 1;
        // a reference is named by its place in `index.refs`
        let place: HashMap<*const Reference, usize> = m
            .refs()
            .iter()
            .enumerate()
            .map(|(n, r)| (r as *const Reference, n))
            .collect();
        let places = |refs: xpl_core::Subset<'_, Reference>| -> Value {
            json!(refs
                .iter()
                .map(|r| place[&(r as *const Reference)])
                .collect::<Vec<usize>>())
        };
        let ids = |list: xpl_core::Subset<'_, IndexedSymbol>| -> Value {
            json!(list.iter().map(|s| s.id.as_str()).collect::<Vec<&str>>())
        };
        for case in files {
            let path = case["path"].as_str().expect("path");
            let scope = format!("{path}#");
            assert_eq!(m.has_file(path), case["has"] == true, "{name}: {path}");
            assert_eq!(
                m.file(path).map(|f| f.lines),
                case["lines"].as_i64(),
                "{name}: {path}"
            );
            assert_eq!(
                ids(m.symbols_in_file(path)),
                case["inFile"],
                "{name}: {path}"
            );
            assert_eq!(
                ids(m.top_level_symbols(path)),
                case["top"],
                "{name}: {path}"
            );
            assert_eq!(
                json!([
                    m.module_scope_id(path),
                    m.is_module_scope(&scope),
                    m.file_of_symbol_id(&scope)
                ]),
                case["moduleScope"],
                "{name}: {path}"
            );
            assert_eq!(places(m.refs_from(&scope)), case["from"], "{name}: {path}");
            // lines 0, 1, 4, 7, ... up to past the end
            for (n, wanted) in case["innermost"]
                .as_array()
                .expect("innermost")
                .iter()
                .enumerate()
            {
                let line = if n == 0 { 0 } else { n as i64 * 3 - 2 };
                assert_eq!(
                    id_or_null(m.innermost_symbol_at(path, line)),
                    *wanted,
                    "{name}: innermostSymbolAt({path}, {line})"
                );
            }
        }
        for case in symbols {
            let id = case["id"].as_str().expect("id");
            let symbol = m
                .symbol(id)
                .unwrap_or_else(|| panic!("{name}: no symbol {id}"));
            let top = case["top"].as_str().expect("top");
            assert_eq!(
                id_or_null(m.symbol_at(&symbol.file, &symbol.path)),
                case["at"],
                "{name}: {id}"
            );
            assert_eq!(ids(m.child_symbols(id)), case["children"], "{name}: {id}");
            assert_eq!(
                id_or_null(m.parent_symbol(id)),
                case["parent"],
                "{name}: {id}"
            );
            assert_eq!(
                json!([
                    m.symbol_within(id, id),
                    m.symbol_within(id, top),
                    m.symbol_within(top, id),
                    m.symbol_within(id, "nope#x"),
                ]),
                case["within"],
                "{name}: {id}"
            );
            assert_eq!(
                m.file_of_symbol_id(id),
                case["fileOf"].as_str(),
                "{name}: {id}"
            );
            assert_eq!(places(m.refs_from(id)), case["from"], "{name}: {id}");
            assert_eq!(places(m.refs_to(id)), case["to"], "{name}: {id}");
        }
    }
    assert!(full >= 3, "three fixtures are asked in full");
}

/// Typos, wrong case, another file, a rename with the old size, a move with the old hash: the candidates
/// and their order are TypeScript's. The scores are fractions, so this also holds the arithmetic in place.
#[test]
fn suggestions_for_missing_symbols_and_files_are_those_of_the_typescript_model_in_the_same_order() {
    let mut asked = 0;
    for (name, m, expected) in golden_models() {
        let (Some(symbols), Some(files)) = (
            expected["suggestSymbols"].as_array(),
            expected["suggestFiles"].as_array(),
        ) else {
            continue;
        };
        for case in symbols {
            let (file, path) = (
                case[0].as_str().expect("file"),
                case[1].as_str().expect("path"),
            );
            let limit = case[2].as_u64().expect("limit") as usize;
            let hint = SymbolHint {
                kind: case[3]["kind"].as_str().and_then(SymbolKind::parse),
                lines: case[3]["lines"].as_i64(),
                hash: case[3]["hash"].as_str().map(str::to_string),
            };
            let ours: Vec<&str> = m
                .suggest_symbols(file, path, limit, &hint)
                .iter()
                .map(|s| s.id.as_str())
                .collect();
            assert_eq!(
                ours,
                common::strings(&case[4]),
                "{name}: suggestSymbols({file:?}, {path:?}, {limit}, {})",
                case[3]
            );
            asked += 1;
        }
        for case in files {
            let input = case[0].as_str().expect("input");
            let limit = case[1].as_u64().expect("limit") as usize;
            assert_eq!(
                m.suggest_files(input, limit),
                common::strings(&case[2]),
                "{name}: suggestFiles({input:?}, {limit})"
            );
            asked += 1;
        }
    }
    assert!(
        asked > 900,
        "three fixtures are asked in full, {asked} questions were"
    );
}

#[test]
fn test_files_are_told_from_production_code_as_in_typescript() {
    let cases = common::cases("glob");
    for case in cases["isTestFile"].as_array().expect("isTestFile") {
        let path = case[0].as_str().expect("path");
        assert_eq!(is_test_file(path), case[1] == true, "isTestFile({path:?})");
    }
}
