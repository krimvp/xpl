//! The syntax layer against web-tree-sitter (PORTING.md, Decisions 9): every node of every sample and
//! fixture file must come out of `src/syntax.rs` as TypeScript sees it. `golden/syntax-dump.mts` wrote, per
//! file, the number of nodes and a hash of the dump; `common::syntax_dump` writes the same dump here.
//!
//! To find a difference: `golden/regenerate.sh --syntax-diff <directory> <file>` prints the first lines
//! that differ.

mod common;

use std::path::Path;

use common::{dump_grammar, expected, on_big_stack, repo_root, syntax_dump, syntax_dump_file};
use serde_json::Value;
use xpl_indexer::parse::{check_tree_depth, ParserPool, MAX_TREE_DEPTH};
use xpl_indexer::syntax::{Point, SyntaxTree};
use xpl_indexer::wasm::{create_parser, grammar_id, is_grammar_id, GrammarId, GRAMMAR_IDS};

/// Compare every file of a golden list with the Rust dump. `strict`: a file that changed since the list was
/// written is a failure (else it is skipped). Returns (files compared, nodes compared).
fn compare(list: &Value, root: &Path, strict: bool) -> (usize, usize) {
    let mut files = 0;
    let mut nodes = 0;
    let mut wrong: Vec<String> = Vec::new();
    for record in list.as_array().expect("a list of files") {
        let path = record["path"].as_str().expect("path");
        let grammar =
            GrammarId::parse(record["grammar"].as_str().expect("grammar")).expect("a grammar");
        assert_eq!(dump_grammar(path), Some(grammar), "{path}");
        let abs = root.join(path);
        if !strict && !abs.is_file() {
            continue;
        }
        let (source, count, dump) = syntax_dump_file(&abs, grammar);
        if source != record["source"] {
            assert!(
                !strict,
                "{path} changed since the golden was written: run tests/golden/regenerate.sh"
            );
            continue;
        }
        files += 1;
        nodes += count;
        if record["nodes"] != count || record["dump"] != dump.as_str() {
            wrong.push(format!(
                "{path}: {count} nodes, dump {dump}; TypeScript: {record}"
            ));
        }
    }
    assert!(
        wrong.is_empty(),
        "{} file(s) differ:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
    (files, nodes)
}

#[test]
fn every_node_of_the_sample_files_is_what_web_tree_sitter_gives() {
    let tree = common::unpack_tree("syntax-sample");
    let (files, nodes) = compare(&expected("syntax-sample.json"), &tree.root, true);
    // the sample holds a file for every grammar
    let grammars: Vec<&str> = expected("syntax-sample.json")
        .as_array()
        .unwrap()
        .iter()
        .map(|record| record["grammar"].as_str().unwrap().to_string())
        .map(|grammar| GrammarId::parse(&grammar).unwrap().as_str())
        .collect();
    for id in GRAMMAR_IDS {
        assert!(grammars.contains(&id.as_str()), "no sample file for {id}");
    }
    assert!(files >= 29 && nodes > 1000, "{files} files, {nodes} nodes");
}

#[test]
fn every_node_of_the_fixtures_is_what_web_tree_sitter_gives() {
    let (files, _) = compare(
        &expected("syntax-fixtures.json"),
        &repo_root().join("fixtures"),
        true,
    );
    assert!(files > 50, "{files} files");
}

/// The whole repository, about 900 files and 3 million nodes: over a minute in a debug build, so it runs only
/// when asked for (`cargo test -p xpl-indexer --test syntax -- --ignored --nocapture`). `regenerate.sh` writes
/// the list from the HEAD commit of its checkout and git ignores it. The files are read from this checkout,
/// or from the directory `XPL_SYNTAX_ROOT` names; a file that changed since the list was written is skipped.
#[test]
#[ignore = "compares with web-tree-sitter on every file of this repository: needs tests/golden/syntax-xpl.json, which regenerate.sh writes with Node (git-ignored)"]
fn every_node_of_this_repository_is_what_web_tree_sitter_gives() {
    let list = expected("syntax-xpl.json");
    let root = std::env::var("XPL_SYNTAX_ROOT").map_or_else(|_| repo_root(), Into::into);
    let (files, nodes) = compare(&list, &root, false);
    println!(
        "compared {files} of {} files, {nodes} nodes of the repository",
        list.as_array().map_or(0, Vec::len)
    );
}

#[test]
fn positions_count_utf16_code_units() {
    // packages/indexer/test/wasm.test.ts, "positions are UTF-16 code unit offsets"
    let source = "const s = \"😀é\"; const target = 1;";
    let mut parser = create_parser(GrammarId::Typescript);
    let tree = SyntaxTree::parse(&mut parser, source).unwrap();
    let names = tree.root_node().descendants_of_type(&["identifier"]);
    let target = names.iter().find(|n| n.text() == "target").expect("target");
    // 😀 is two code units and four bytes, é one unit and two bytes: unit 23 is byte 26
    assert_eq!(target.start_index(), 23);
    assert_eq!(target.start_position(), Point::new(0, 23));
    assert_eq!(target.end_index(), 29);
    assert_eq!(source.find("target"), Some(26));
}

#[test]
fn every_grammar_parses_its_language() {
    // packages/indexer/test/wasm.test.ts: one sample per grammar, its root type and a node it must contain
    let samples: [(GrammarId, &str, &str, &str); 11] = [
        (
            GrammarId::Typescript,
            "const x: number = 1;",
            "program",
            "type_annotation",
        ),
        (
            GrammarId::Tsx,
            "const a = <div>{x}</div>;",
            "program",
            "jsx_element",
        ),
        (
            GrammarId::Python,
            "def f(x):\n    return x\n",
            "module",
            "function_definition",
        ),
        (
            GrammarId::Rust,
            "fn f() -> u8 { 1 }",
            "source_file",
            "function_item",
        ),
        (GrammarId::Ruby, "def f(x)\n  x\nend\n", "program", "method"),
        (
            GrammarId::Go,
            "package main\nfunc f() {}\n",
            "source_file",
            "function_declaration",
        ),
        (
            GrammarId::Java,
            "class A { void f() {} }",
            "program",
            "method_declaration",
        ),
        (
            GrammarId::Php,
            "<?php function f() {} ?>",
            "program",
            "function_definition",
        ),
        (
            GrammarId::Yaml,
            "a:\n  b: 1\n",
            "stream",
            "block_mapping_pair",
        ),
        (GrammarId::Json, "{\"a\": [1]}", "document", "pair"),
        (GrammarId::Toml, "[a]\nb = 1\n", "document", "table"),
    ];
    let pool = ParserPool::new();
    for (grammar, source, root, inner) in samples {
        let tree = pool.parse(grammar, source).unwrap();
        assert_eq!(tree.root_node().kind(), root, "{grammar}");
        assert!(!tree.root_node().has_error(), "{grammar}");
        assert!(
            !tree.root_node().descendants_of_type(&[inner]).is_empty(),
            "{grammar}: no {inner}"
        );
    }
}

#[test]
fn an_unknown_grammar_is_named_in_the_error() {
    assert_eq!(grammar_id("go").unwrap(), GrammarId::Go);
    assert!(is_grammar_id("tsx") && !is_grammar_id("cobol") && !is_grammar_id("TSX"));
    assert_eq!(
        grammar_id("cobol").unwrap_err().message,
        "unknown grammar \"cobol\" (expected one of typescript, tsx, python, rust, ruby, go, java, php, yaml, json, toml)"
    );
}

#[test]
fn twenty_thousand_nested_brackets_are_an_error_not_a_crash() {
    // PORTING.md, Decisions 14. The tree is built and measured without recursion, on a small test thread.
    let source = format!("const x = {}1{};", "[".repeat(20_000), "]".repeat(20_000));
    let mut parser = create_parser(GrammarId::Typescript);
    let tree = SyntaxTree::parse(&mut parser, &source).unwrap();
    assert!(tree.max_depth() > 20_000);
    assert_eq!(
        check_tree_depth(&tree, MAX_TREE_DEPTH).unwrap_err().message,
        "Maximum call stack size exceeded"
    );
    // the dump walks with a stack of its own, so even this tree can be read through the layer
    let (nodes, _) =
        on_big_stack(move || syntax_dump(GrammarId::Typescript, &source[..2_000 + 11]));
    assert!(nodes > 2_000);
}
