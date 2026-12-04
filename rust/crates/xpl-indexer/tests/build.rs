//! Port of `packages/indexer/test/build.test.ts`: `build_index` and `write_index`, and how precise
//! providers and the modes act on the index.
//!
//! The last test there ("resolvers only run when their languages occur, and the registry is honoured by
//! default") empties the provider registry for a while; it is in `tests/build_registry.rs`, its own test
//! binary, so that the tests here never see the registry without its providers.

mod common;

use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Instant;

use common::{
    assert_match, index_files, index_files_with, make_dir, make_repo, provider_facts, src, to_json,
    try_index_dir, Indexed, TestProvider,
};
use regex::Regex;
use serde_json::{json, Value};
use xpl_core::{
    hash_text, slice_lines, split_lines, FileLanguage, Range, SymbolIndex, INDEX_SCHEMA,
};
use xpl_indexer::build::{build_index, write_index, BuildIndexOptions};
use xpl_indexer::languages::types::Span;
use xpl_indexer::providers::{ClassificationRequest, IndexProvider, ProviderInput, ProviderOutput};

fn project() -> Vec<(&'static str, String)> {
    vec![
        (
            "src/queue.ts",
            src(&["export class Queue {", "  pop(): number { return 1; }", "}"]),
        ),
        (
            "src/run.ts",
            src(&[
                "import { Queue } from './queue';",
                "export function run(q: Queue) {",
                "  return q.pop();",
                "}",
            ]),
        ),
        ("config/app.yaml", "retry:\n  max: 3\n".to_string()),
        (
            "package.json",
            "{\"name\": \"x\", \"scripts\": {\"test\": \"vitest\"}}\n".to_string(),
        ),
        ("README.md", "# Project\n".to_string()),
        ("app/main.py", "def main():\n    pass\n".to_string()),
        (
            "cmd/main.go",
            "package main\n\nfunc main() {}\n".to_string(),
        ),
    ]
}

fn text_of(files: &[(&str, String)], path: &str) -> String {
    files.iter().find(|(p, _)| *p == path).unwrap().1.clone()
}

/// `buildIndex({ root, ...options })` that may fail.
fn try_build<'a>(
    root: &'a str,
    options: impl FnOnce(BuildIndexOptions<'a>) -> BuildIndexOptions<'a>,
) -> Result<SymbolIndex, xpl_core::Error> {
    build_index(options(BuildIndexOptions::new(root))).map(|built| built.index)
}

fn off(root: &str) -> SymbolIndex {
    try_index_dir(root, |o| o).expect("a build").0
}

fn off_with_commit(root: &str, commit: &str) -> SymbolIndex {
    try_index_dir(root, |o| BuildIndexOptions {
        commit: Some(commit),
        ..o
    })
    .expect("a build")
    .0
}

fn language(index: &SymbolIndex, language: &str) -> Value {
    to_json(&index.languages)[language].clone()
}

fn is_match(pattern: &str, text: &str) -> bool {
    Regex::new(pattern).unwrap().is_match(text)
}

// ─── buildIndex ───

#[test]
fn returns_a_symbol_index_with_schema_commit_tool_root_files_symbols_and_refs() {
    let index = index_files(&project());
    assert_eq!(index.schema, INDEX_SCHEMA);
    assert_eq!(index.schema, "code-explainer/index@0");
    assert!(
        is_match("^wt-[0-9a-f]{10}$", &index.commit),
        "{}",
        index.commit
    );
    assert_eq!(index.root.as_deref(), Some(index.dir.path()));
    assert!(index.warnings.is_empty(), "{:?}", index.warnings);
}

#[test]
fn lists_every_text_file_with_language_hash_and_line_count_sorted_by_path() {
    let files = project();
    let index = index_files(&files);
    assert_eq!(
        index
            .files
            .iter()
            .map(|f| format!("{}:{}", f.path, f.language.as_str()))
            .collect::<Vec<_>>(),
        [
            "README.md:text",
            "app/main.py:python",
            "cmd/main.go:go",
            "config/app.yaml:yaml",
            "package.json:json",
            "src/queue.ts:typescript",
            "src/run.ts:typescript",
        ]
    );
    let readme = index.files.iter().find(|f| f.path == "README.md").unwrap();
    assert_eq!(
        to_json(readme),
        json!({ "path": "README.md", "language": "text", "hash": hash_text("# Project\n"), "lines": 2 })
    );
    let queue = index
        .files
        .iter()
        .find(|f| f.path == "src/queue.ts")
        .unwrap();
    let text = text_of(&files, "src/queue.ts");
    assert_eq!(queue.lines as usize, split_lines(&text).len());
    assert_eq!(queue.hash, hash_text(&text));
}

#[test]
fn names_the_indexer_and_the_grammar_versions_in_tool() {
    let index = index_files(&project());
    assert!(
        is_match(
            r"^xpl-indexer@\d+\.\d+\.\d+ web-tree-sitter@\d+\.\d+\.\d+ ",
            &index.tool
        ),
        "{}",
        index.tool
    );
    for grammar in [
        "tree-sitter-typescript@",
        "tree-sitter-yaml@",
        "tree-sitter-json@",
        "tree-sitter-python@",
        "tree-sitter-go@",
    ] {
        assert!(index.tool.contains(grammar), "{grammar}");
    }
    let pkg: Value = serde_json::from_str(
        &fs::read_to_string(common::repo_root().join("packages/indexer/package.json")).unwrap(),
    )
    .unwrap();
    let dependency = |name: &str| pkg["dependencies"][name].as_str().unwrap().to_string();
    assert!(index.tool.contains(&format!(
        "tree-sitter-typescript@{}",
        dependency("tree-sitter-typescript")
    )));
    assert!(index.tool.contains(&format!(
        "web-tree-sitter@{}",
        dependency("web-tree-sitter")
    )));
}

#[test]
fn summarises_languages_files_symbols_and_where_references_come_from() {
    let index = index_files(&project());
    assert_eq!(
        index
            .languages
            .keys()
            .map(|l| l.as_str())
            .collect::<Vec<_>>(),
        ["go", "json", "python", "text", "typescript", "yaml"]
    );
    let typescript = language(&index, "typescript");
    assert_match(&typescript, json!({ "files": 2, "refs": "heuristic" }));
    assert_eq!(
        typescript["symbols"],
        json!(index
            .symbols
            .iter()
            .filter(|s| s.file.starts_with("src/"))
            .count())
    );
    assert!(typescript["tool"]
        .as_str()
        .unwrap()
        .contains("tree-sitter-typescript@"));
    assert_eq!(
        language(&index, "yaml"),
        json!({ "files": 1, "symbols": 2, "refs": "none" })
    );
    assert_eq!(
        language(&index, "json"),
        json!({ "files": 1, "symbols": 3, "refs": "none" })
    );
    assert_eq!(
        language(&index, "text"),
        json!({ "files": 1, "symbols": 0, "refs": "none" })
    );
    // The Python and Go packs find `def main()` / `func main()` and derive heuristic references.
    let python = language(&index, "python");
    assert_match(
        &python,
        json!({ "files": 1, "symbols": 1, "refs": "heuristic" }),
    );
    assert!(python["tool"]
        .as_str()
        .unwrap()
        .contains("tree-sitter-python@"));
    assert_match(
        &language(&index, "go"),
        json!({ "files": 1, "symbols": 1, "refs": "heuristic" }),
    );
    let total: i64 = index.languages.values().map(|l| l.symbols).sum();
    assert_eq!(total as usize, index.symbols.len());
}

#[test]
fn is_deterministic_the_same_tree_gives_byte_identical_json() {
    let dir = make_dir(&project());
    let a = serde_json::to_string(&off(dir.path())).unwrap();
    let b = serde_json::to_string(&off(dir.path())).unwrap();
    assert_eq!(a, b);
}

fn paths(index: &SymbolIndex) -> Vec<&str> {
    index.files.iter().map(|f| f.path.as_str()).collect()
}

#[test]
fn restricts_to_the_requested_languages() {
    let languages = ["typescript".to_string(), "yaml".to_string()];
    let index = index_files_with(&project(), |o| BuildIndexOptions {
        languages: Some(&languages),
        ..o
    });
    assert_eq!(
        paths(&index),
        ["config/app.yaml", "src/queue.ts", "src/run.ts"]
    );
    assert_eq!(
        index
            .languages
            .keys()
            .map(|l| l.as_str())
            .collect::<Vec<_>>(),
        ["typescript", "yaml"]
    );
    assert!(index.symbols.iter().all(|s| s.file != "package.json"));
    let text = ["text".to_string()];
    let text_only = index_files_with(&project(), |o| BuildIndexOptions {
        languages: Some(&text),
        ..o
    });
    assert_eq!(paths(&text_only), ["README.md"]);
    assert!(text_only.symbols.is_empty());
}

#[test]
fn rejects_unknown_languages_missing_roots_and_files_as_roots() {
    let dir = make_dir(&project());
    let languages = ["typescript".to_string(), "cobol".to_string()];
    let message = |result: Result<SymbolIndex, xpl_core::Error>| result.unwrap_err().message;
    assert!(message(try_build(dir.path(), |o| BuildIndexOptions {
        languages: Some(&languages),
        ..o
    }))
    .contains("unknown language \"cobol\""));
    assert!(message(try_build(&dir.join("nope"), |o| o)).contains("no such directory"));
    assert!(message(try_build(&dir.join("README.md"), |o| o)).contains("not a directory"));
    assert!(message(try_build(dir.path(), |o| BuildIndexOptions {
        precise: Some("sometimes"),
        ..o
    }))
    .contains("invalid precise mode"));
}

#[test]
fn indexes_an_empty_directory() {
    let index = index_files::<&str>(&[]);
    assert!(index.files.is_empty());
    assert!(index.symbols.is_empty());
    assert!(index.refs.is_empty());
    assert!(index.languages.is_empty());
    assert!(index.warnings.is_empty());
}

/// `path.relative(process.cwd(), to)` for an absolute `to` (no symbolic links on the way).
fn relative_to_cwd(to: &str) -> String {
    let cwd = std::env::current_dir().unwrap();
    let ups = cwd.components().count() - 1;
    format!("{}{}", "../".repeat(ups), to.trim_start_matches('/'))
}

#[test]
fn resolves_a_relative_root_against_the_working_directory() {
    let dir = make_dir(&project());
    let relative = relative_to_cwd(dir.path());
    let index = off(&relative);
    assert_eq!(index.root.as_deref(), Some(dir.path()));
    assert_eq!(index.files.len(), 7);
}

#[test]
fn warns_about_files_with_syntax_errors_but_still_returns_their_symbols() {
    let index = index_files(&[
        ("ok.ts", "export const ok = 1;\n"),
        (
            "broken.ts",
            "export function fine() {}\nexport class {{{ \n",
        ),
    ]);
    assert!(index.symbol("broken.ts", "fine").is_some());
    assert_eq!(index.warnings.len(), 1);
    assert!(
        is_match(
            r"1 file\(s\) have syntax errors.*broken\.ts",
            &index.warnings[0]
        ),
        "{}",
        index.warnings[0]
    );
    let report = to_json(&index.analysis)
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["provider"] == "typescript")
        .cloned()
        .unwrap();
    assert_eq!(report["capabilities"]["symbols"], json!("supported"));
    let partial = report["results"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| {
            r["capabilities"]
                .as_array()
                .unwrap()
                .contains(&json!("symbols"))
                && r["status"] == "partial"
        })
        .cloned()
        .unwrap();
    assert_match(&partial, json!({ "analyzedFiles": ["broken.ts"] }));
}

// ─── syntax error warning ───

#[test]
fn names_each_file_with_the_lines_the_errors_start_on_and_says_symbols_near_them_may_be_incomplete()
{
    let index = index_files(&[
        ("ok.ts", "export const ok = 1;\n"),
        (
            "broken.ts",
            "export function fine() {}\nexport class {{{ \n",
        ),
        ("bad.py", "def f():\n    return 1\n\ndef g(:\n    pass\n"),
    ]);
    assert_eq!(
        index.warnings,
        ["2 file(s) have syntax errors; symbols near these lines may be incomplete: bad.py:4, broken.ts:2"]
    );
}

#[test]
fn leaves_out_jsonc_trailing_commas_and_test_data_and_keeps_the_keys() {
    let index = index_files(&[
        (
            "tsconfig.json",
            "{\n  // strict\n  \"compilerOptions\": { \"strict\": true, },\n  \"include\": [\"src\",],\n}\n",
        ),
        (
            "fuzz/testdata/fuzz/FuzzParse/seed.json",
            "go test fuzz v1\n[]byte(\"{\")\n",
        ),
        ("bad.json", "{ \"a\": 1 \"b\": 2 }\n"),
    ]);
    assert_eq!(
        index.warnings,
        ["1 file(s) have syntax errors; symbols near these lines may be incomplete: bad.json:1"]
    );
    assert!(index
        .symbol("tsconfig.json", "compilerOptions.strict")
        .is_some());
    assert!(index.symbol("tsconfig.json", "include").is_some());
}

#[test]
fn lists_at_most_three_lines_per_file_and_five_files() {
    let names: Vec<String> = (0..7).map(|i| format!("f{i}.ts")).collect();
    let files: Vec<(&str, &str)> = names
        .iter()
        .map(|n| {
            (
                n.as_str(),
                "const a = ;\nconst b = ;\nconst c = ;\nconst d = ;\n",
            )
        })
        .collect();
    let index = index_files(&files);
    assert_eq!(index.warnings.len(), 1);
    assert_eq!(
        index.warnings[0],
        format!(
            "7 file(s) have syntax errors; symbols near these lines may be incomplete: {}, and 2 more",
            (0..5)
                .map(|i| format!("f{i}.ts:1,2,3,…"))
                .collect::<Vec<_>>()
                .join(", ")
        )
    );
}

#[test]
fn does_not_count_a_labelled_tuple_element_named_like_a_type_keyword_a_valid_form_the_grammar_cannot_read(
) {
    // tree-sitter-typescript 0.23.2 reports an ERROR inside the tuple for these; nothing else is affected
    let source = [
        "export type A = [symbol: string];",
        "export type B = [string: string, number: number];",
        "export interface I { pair: [any: number, rest?: string]; other: number }",
        "export function f(x: [void: void]): [never: never] { return x as never; }",
        "export class C { field: readonly [object: object] = [{}]; m(): Array<[symbol: string]> { return []; } }",
        "export const g = (arg: [boolean: boolean]) => arg;",
        "",
    ]
    .join("\n");
    let index = index_files(&[("tuples.ts", source)]);
    assert!(index.warnings.is_empty(), "{:?}", index.warnings);
    assert_eq!(
        index
            .symbols
            .iter()
            .map(|s| s.path.as_str())
            .collect::<Vec<_>>(),
        ["A", "B", "I", "I.pair", "I.other", "f", "C", "C.field", "C.m", "g"]
    );
}

#[test]
fn still_reports_the_real_errors_of_a_file_that_also_has_such_tuples_by_their_own_lines() {
    let source = [
        "export type A = [symbol: string];", // 1: harmless
        "export function ok() {}",           // 2
        "export const broken = ;",           // 3: a real error
        "export type B = [string: string];", // 4: harmless
        "",
    ]
    .join("\n");
    let index = index_files(&[("mixed.ts", source)]);
    assert_eq!(
        index.warnings,
        ["1 file(s) have syntax errors; symbols near these lines may be incomplete: mixed.ts:3"]
    );
}

#[test]
fn an_error_directly_in_an_interface_body_is_a_real_one_a_member_may_be_missing() {
    let source = [
        "export interface I {",
        "  a: number",
        "  b: ;",
        "  c: string;",
        "}",
        "",
    ]
    .join("\n");
    let index = index_files(&[("iface.ts", source)]);
    assert_eq!(index.warnings.len(), 1);
    assert!(
        is_match(r"have syntax errors.*iface\.ts:3", &index.warnings[0]),
        "{}",
        index.warnings[0]
    );
}

#[test]
fn reports_no_warning_for_a_clean_file_and_none_for_a_broken_file_of_a_language_that_is_not_parsed()
{
    let index = index_files(&[
        (
            "clean.ts",
            "export const x: [a: number, b: string] = [1, 'b'];\n",
        ),
        ("notes.txt", "export class {{{ not code"),
    ]);
    assert!(index.warnings.is_empty(), "{:?}", index.warnings);
}

#[test]
fn indexes_files_with_crlf_line_endings_and_a_bom_keeping_ranges_and_hashes_consistent() {
    let crlf = "export class A {\r\n  m() {}\r\n}\r\n";
    let bom = "\u{feff}export const b = 1;\n";
    let index = index_files(&[("crlf.ts", crlf), ("bom.ts", bom)]);
    let a = index.symbol("crlf.ts", "A").unwrap();
    assert_eq!(a.range, Range::lines(1, 3));
    assert_eq!(
        index.symbol("crlf.ts", "A.m").unwrap().range,
        Range::lines(2, 2)
    );
    assert_eq!(a.hash, hash_text(&slice_lines(crlf, &Range::lines(1, 3))));
    assert!(index.symbol("bom.ts", "b").is_some());
    assert_eq!(
        index
            .files
            .iter()
            .find(|f| f.path == "crlf.ts")
            .unwrap()
            .lines,
        4
    );
}

#[test]
fn columns_count_utf16_code_units_also_after_astral_characters() {
    let source = "const s = '😀é'; foo();\n";
    let index = index_files(&[("u.ts", format!("{source}function foo() {{}}\n"))]);
    let call = index
        .refs
        .iter()
        .find(|r| r.kind.as_str() == "call")
        .unwrap();
    let utf16_index = |needle: &str| {
        source[..source.find(needle).unwrap()]
            .encode_utf16()
            .count() as i64
    };
    assert_eq!(call.site.start_col, Some(utf16_index("foo") + 1));
    assert_eq!(
        call.site.end_col,
        Some(utf16_index("foo();") + "foo()".len() as i64)
    );
}

#[test]
fn indexes_1000_files_in_seconds() {
    let names: Vec<(String, String)> = (0..1000)
        .map(|i| {
            let next = (i + 1) % 1000;
            (
                format!("src/m{i}.ts"),
                src(&[
                    &format!("import {{ C{next} }} from './m{next}';"),
                    &format!("export class C{i} {{"),
                    &format!("  private peer: C{next} = new C{next}();"),
                    "  private count = 0;",
                    "  run(n: number): number {",
                    "    this.count += n;",
                    "    return this.peer.run(this.count);",
                    "  }",
                    "  helper() { return this.run(1); }",
                    "}",
                    &format!("export function make{i}(): C{i} {{ return new C{i}(); }}"),
                ]),
            )
        })
        .collect();
    let files: Vec<(&str, &str)> = names
        .iter()
        .map(|(p, t)| (p.as_str(), t.as_str()))
        .collect();
    let dir = make_dir(&files);
    let started = Instant::now();
    let index = off(dir.path());
    let elapsed = started.elapsed();
    assert_eq!(index.files.len(), 1000);
    assert!(index.symbols.len() >= 6000);
    assert!(index.refs.iter().any(|r| r.from == "src/m7.ts#C7.run"
        && r.to == "src/m8.ts#C8.run"
        && r.kind.as_str() == "call"));
    // typically 1-3 s; generous for slow CI machines
    assert!(elapsed.as_millis() < 20_000, "{elapsed:?}");
}

#[test]
fn indexes_json_files_with_thousands_of_keys_on_one_long_line_in_seconds() {
    // Minified golden files: the index keeps 2000 keys of each, all on one 700 KB line.
    let keys: Vec<String> = (0..16_000)
        .map(|i| format!(r#""key{i}":{{"a":{i},"b":"{}"}}"#, "x".repeat(20)))
        .collect();
    let text = format!("{{{}}}\n", keys.join(","));
    let names: Vec<String> = (0..6).map(|i| format!("golden/case{i}.json")).collect();
    let files: Vec<(&str, &str)> = names.iter().map(|p| (p.as_str(), text.as_str())).collect();
    let dir = make_dir(&files);
    let started = Instant::now();
    let index = off(dir.path());
    let elapsed = started.elapsed();
    let first = index
        .symbols
        .iter()
        .filter(|s| s.file == "golden/case0.json");
    assert_eq!(first.count(), 2000);
    assert!(elapsed.as_millis() < 8_000, "{elapsed:?}");
}

// ─── writeIndex ───

fn read(path: impl AsRef<Path>) -> String {
    fs::read_to_string(path).unwrap()
}

#[test]
fn writes_explainer_index_commit_json_as_one_line_of_json_and_a_gitignore_for_indexes_cache_entries_and_revision_journals(
) {
    let dir = make_dir(&project());
    let index = off_with_commit(dir.path(), "abc1234");
    let path = write_index(dir.path(), &index, None).unwrap();
    assert_eq!(path, dir.join(".explainer/index-abc1234.json"));
    let text = read(&path);
    assert_eq!(
        text,
        format!("{}\n", serde_json::to_string(&index).unwrap())
    );
    assert!(text.starts_with("{\"schema\":\"code-explainer/index@0\""));
    assert_eq!(
        serde_json::from_str::<Value>(&text).unwrap(),
        to_json(&index)
    );
    assert_eq!(
        read(dir.join(".explainer/.gitignore")),
        "index-*.json\ncache/\nrevisions/\n"
    );
}

#[test]
fn works_for_relative_roots() {
    let dir = make_dir(&project());
    let index = off_with_commit(dir.path(), "c1");
    let path = write_index(&relative_to_cwd(dir.path()), &index, None).unwrap();
    assert_eq!(path, dir.join(".explainer/index-c1.json"));
    assert!(Path::new(&path).exists());
}

#[test]
fn keeps_a_customised_gitignore_adding_each_pattern_once() {
    let dir = make_dir(&[(".explainer/.gitignore", "requests.json")]);
    let index = off_with_commit(dir.path(), "c1");
    write_index(dir.path(), &index, None).unwrap();
    write_index(dir.path(), &index, None).unwrap();
    let gitignore = dir.join(".explainer/.gitignore");
    assert_eq!(
        read(&gitignore),
        "requests.json\nindex-*.json\ncache/\nrevisions/\n"
    );
    fs::write(&gitignore, "a\nindex-*.json\nb\n").unwrap();
    write_index(dir.path(), &index, None).unwrap();
    assert_eq!(read(&gitignore), "a\nindex-*.json\nb\ncache/\nrevisions/\n");
}

#[test]
fn overwrites_the_same_commit_concurrently_leaves_other_indexes_and_leaves_no_temp_files() {
    let dir = make_dir(&project());
    let one = off_with_commit(dir.path(), "c1");
    let two = off_with_commit(dir.path(), "c2");
    write_index(dir.path(), &one, None).unwrap();
    write_index(dir.path(), &two, None).unwrap();
    fs::write(dir.join("README.md"), "# Changed\n").unwrap();
    let changed = off_with_commit(dir.path(), "c1");
    std::thread::scope(|scope| {
        let writers: Vec<_> = (0..2)
            .map(|_| scope.spawn(|| write_index(dir.path(), &changed, None).unwrap()))
            .collect();
        for writer in writers {
            writer.join().unwrap();
        }
    });
    let mut entries: Vec<String> = fs::read_dir(dir.join(".explainer"))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    entries.sort();
    assert_eq!(
        entries,
        [".gitignore", "cache", "index-c1.json", "index-c2.json"]
    );
    let written: SymbolIndex =
        serde_json::from_str(&read(dir.join(".explainer/index-c1.json"))).unwrap();
    assert_eq!(
        written
            .files
            .iter()
            .find(|f| f.path == "README.md")
            .unwrap()
            .hash,
        hash_text("# Changed\n")
    );
}

#[test]
fn refuses_commit_ids_that_are_not_safe_file_names() {
    let dir = make_dir(&project());
    let mut index = off(dir.path());
    index.commit = "../evil".to_string();
    let error = write_index(dir.path(), &index, None).unwrap_err();
    assert!(
        error.message.contains("invalid commit id"),
        "{}",
        error.message
    );
}

#[test]
fn the_written_index_does_not_change_what_the_next_build_indexes() {
    let dir = make_repo(&project(), true);
    let first = off(dir.path());
    write_index(dir.path(), &first, None).unwrap();
    let second = off(dir.path());
    assert_eq!(to_json(&second.files), to_json(&first.files));
    assert_eq!(second.commit, first.commit);
}

// ─── precise providers (registry and modes) ───

type Analyze =
    Box<dyn Fn(&ProviderInput<'_>) -> Result<ProviderOutput, xpl_core::Error> + Send + Sync>;

/// `fake(overrides)`: a TypeScript resolver whose default `analyze` reports one call, and one for a Python
/// file that it was not asked for (to be ignored).
fn fake(id: &str, languages: &[FileLanguage], analyze: Option<Analyze>) -> Arc<dyn IndexProvider> {
    let own = id.to_string();
    let analyze = analyze.unwrap_or_else(|| {
        Box::new(move |input: &ProviderInput<'_>| {
            let r = json!({
                "from": "src/run.ts#run",
                "to": "src/queue.ts#Queue",
                "kind": "call",
                "site": { "startLine": 3, "endLine": 3, "startCol": 1, "endCol": 5 },
                "resolution": "precise",
            });
            // a resolver must only produce refs for the languages it was asked for: this one is ignored
            let mut stray = r.clone();
            stray["from"] = json!("app/main.py#main");
            let refs = if input.languages.is_empty() {
                json!([])
            } else {
                json!([r, stray])
            };
            provider_facts(
                input,
                json!({ "refs": refs, "tool": "fake-scip@1.2.3" }),
                &own,
                None,
            )
        })
    });
    Arc::new(TestProvider::new(id, languages, analyze))
}

const TS: [FileLanguage; 3] = [
    FileLanguage::Typescript,
    FileLanguage::Tsx,
    FileLanguage::Javascript,
];

fn ts_fake() -> Arc<dyn IndexProvider> {
    fake("fake-ts", &TS, None)
}

/// `precise: "require"` needs a resolver for every language with references, and the Python and Go packs
/// derive heuristic references now: the tests of the fake TypeScript resolver index the TypeScript part only.
fn ts_only() -> Vec<(&'static str, String)> {
    project()
        .into_iter()
        .filter(|(path, _)| !path.starts_with("app/") && !path.starts_with("cmd/"))
        .collect()
}

fn with<'a>(
    precise: &'a str,
    providers: Vec<Arc<dyn IndexProvider>>,
) -> impl FnOnce(BuildIndexOptions<'a>) -> BuildIndexOptions<'a> {
    move |o| BuildIndexOptions {
        precise: Some(precise),
        providers: Some(providers),
        ..o
    }
}

fn build_files(
    files: &[(&str, String)],
    precise: &str,
    providers: Vec<Arc<dyn IndexProvider>>,
) -> Result<(SymbolIndex, Vec<String>), xpl_core::Error> {
    let dir = make_dir(files);
    try_index_dir(dir.path(), with(precise, providers))
}

#[test]
fn auto_with_no_resolver_uses_heuristic_references_silently() {
    let index: Indexed = index_files_with(&project(), with("auto", vec![]));
    assert!(index.warnings.is_empty(), "{:?}", index.warnings);
    assert_eq!(language(&index, "typescript")["refs"], json!("heuristic"));
    assert!(!index.refs.is_empty());
    assert!(index
        .refs
        .iter()
        .all(|r| r.resolution.as_str() == "heuristic"));
}

#[test]
fn require_with_no_resolver_fails_with_a_clear_message_naming_the_languages() {
    let error = build_files(&project(), "require", vec![]).unwrap_err();
    assert!(
        is_match(
            "precise references are required.*no precise provider is available for: go, python, typescript",
            &error.message
        ),
        "{}",
        error.message
    );
}

#[test]
fn require_does_not_complain_about_repositories_that_have_nothing_to_resolve() {
    let dir = make_dir(&[
        ("a.yaml", "a: 1\n"),
        ("b.json", "{}\n"),
        ("c.md", "x\n"),
        ("d.txt", "x = 1\n"),
    ]);
    let index = try_build(dir.path(), |o| BuildIndexOptions {
        precise: Some("require"),
        ..o
    })
    .unwrap();
    assert_eq!(index.files.len(), 4);
}

/// A resolver that counts its runs and reports nothing.
fn counting(
    id: &str,
    languages: &[FileLanguage],
    calls: &Arc<AtomicUsize>,
) -> Arc<dyn IndexProvider> {
    let calls = calls.clone();
    let own = id.to_string();
    fake(
        id,
        languages,
        Some(Box::new(move |input| {
            calls.fetch_add(1, Ordering::SeqCst);
            provider_facts(input, json!({ "refs": [], "tool": "x" }), &own, None)
        })),
    )
}

#[test]
fn off_never_runs_a_resolver() {
    let calls = Arc::new(AtomicUsize::new(0));
    index_files_with(
        &project(),
        with("off", vec![counting("fake-ts", &TS, &calls)]),
    );
    assert_eq!(calls.load(Ordering::SeqCst), 0);
}

#[test]
fn keeps_the_innermost_heuristic_reference_at_a_position_the_tool_saw_but_could_not_link() {
    let files = [
        (
            "src/api.ts",
            "export function lte(n: number) { return n; }\nexport function wrap(n: number) { return n; }\n"
                .to_string(),
        ),
        (
            "src/use.ts",
            "import * as api from './api';\nexport function go() { return api.wrap(api.lte(1)); }\n"
                .to_string(),
        ),
    ];
    // the tool links neither call; it saw `lte` (line 2, column 44) but not `wrap`
    let blind_at = fake(
        "fake-ts",
        &TS,
        Some(Box::new(|input| {
            provider_facts(
                input,
                json!({ "refs": [], "tool": "fake-scip@1", "blind": [{ "file": "src/use.ts", "line": 2, "col": 44 }] }),
                "fake-ts",
                None,
            )
        })),
    );
    let index = index_files_with(&files, with("auto", vec![blind_at]));
    assert_eq!(
        index
            .refs
            .iter()
            .filter(|r| r.kind.as_str() == "call")
            .map(|r| format!("{} -> {} ({})", r.from, r.to, r.resolution.as_str()))
            .collect::<Vec<_>>(),
        ["src/use.ts#go -> src/api.ts#lte (heuristic)"]
    );
}

#[test]
fn a_resolver_replaces_the_heuristic_references_of_its_languages_and_marks_them_precise() {
    let index = index_files_with(&project(), with("auto", vec![ts_fake()]));
    assert!(index.warnings.is_empty(), "{:?}", index.warnings);
    assert_match(
        &language(&index, "typescript"),
        json!({ "refs": "precise", "tool": "fake-scip@1.2.3" }),
    );
    let from_ts: Vec<_> = index
        .refs
        .iter()
        .filter(|r| r.from.starts_with("src/"))
        .collect();
    assert_eq!(
        to_json(&from_ts),
        json!([{
            "provider": 1,
            "from": "src/run.ts#run",
            "to": "src/queue.ts#Queue",
            "kind": "call",
            "site": { "startLine": 3, "endLine": 3, "startCol": 1, "endCol": 5 },
            "resolution": "precise",
        }])
    );
    // refs the resolver produced for a language it does not own are ignored
    assert!(!index.refs.iter().any(|r| r.from.starts_with("app/")));
    // languages without references stay "none"
    assert_eq!(language(&index, "yaml")["refs"], json!("none"));
}

#[test]
fn hands_the_resolver_everything_a_scip_importer_needs() {
    // TypeScript keeps the input and asserts after the build; here the input borrows from the build, so
    // `analyze` notes what the assertions read.
    let seen: Arc<Mutex<Option<Value>>> = Arc::new(Mutex::new(None));
    let noted = seen.clone();
    let resolver = fake(
        "fake-ts",
        &TS,
        Some(Box::new(move |input| {
            let classify = input.classify.expect("classify");
            let classified = classify(
                "src/run.ts",
                &[ClassificationRequest {
                    span: Span::new(3, 12, 3, 12),
                    module_files: vec![],
                }],
            )?
            .and_then(|c| c.into_iter().next())
            .and_then(|c| c.site);
            let mut languages: Vec<&str> = input.languages.iter().map(|l| l.as_str()).collect();
            languages.sort();
            *noted.lock().unwrap_or_else(PoisonError::into_inner) = Some(json!({
                "languages": languages,
                "files": input.files.iter().map(|f| f.path.clone()).collect::<Vec<_>>(),
                "symbols": input.symbols.len(),
                "innermost": input.lookup.innermost("src/queue.ts", 2, Some(3)).map(|s| s.id.clone()),
                "fromId": input.lookup.from_id("src/run.ts", 1, Some(1)),
                "queue": (input.read_text)("src/queue.ts"),
                "missing": (input.read_text)("missing.ts"),
                "readme": classify("README.md", &[])?.is_none(),
                "classified": classified.map(|c| c.kind.as_str().to_string()),
                "root": input.root,
            }));
            provider_facts(
                input,
                json!({ "refs": [], "tool": "fake-scip@1" }),
                "fake-ts",
                None,
            )
        })),
    );
    let files = project();
    index_files_with(&files, with("auto", vec![resolver]));
    let input = seen
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take()
        .expect("analyze ran");
    assert_eq!(input["languages"], json!(["typescript"]));
    assert!(input["files"]
        .as_array()
        .unwrap()
        .contains(&json!("README.md")));
    assert!(input["symbols"].as_u64().unwrap() > 0);
    assert_eq!(input["innermost"], json!("src/queue.ts#Queue.pop"));
    assert_eq!(input["fromId"], json!("src/run.ts#"));
    assert_eq!(input["queue"], json!(text_of(&files, "src/queue.ts")));
    assert_eq!(input["missing"], Value::Null);
    assert_eq!(input["readme"], json!(true)); // text has no language pack
    assert_eq!(input["classified"], json!("call")); // `q.pop()` at 3:12
    assert!(input["root"].as_str().unwrap().contains("xpl-indexer-"));
}

#[test]
fn auto_a_failing_resolver_becomes_a_warning_and_the_language_keeps_heuristic_references() {
    let resolver = fake(
        "fake-ts",
        &TS,
        Some(Box::new(|input| {
            (input.warn)("indexing took a while");
            Err(xpl_core::Error::new("scip-typescript not found"))
        })),
    );
    let index = index_files_with(&project(), with("auto", vec![resolver]));
    assert_eq!(
        index.warnings,
        [
            "indexing took a while",
            "precise provider \"fake-ts\" failed (scip-typescript not found); using heuristic references for typescript",
        ]
    );
    assert_eq!(language(&index, "typescript")["refs"], json!("heuristic"));
    assert!(index
        .refs
        .iter()
        .all(|r| r.resolution.as_str() == "heuristic"));
}

#[test]
fn require_a_failing_resolver_aborts_the_build() {
    let resolver = fake(
        "fake-ts",
        &TS,
        Some(Box::new(|_| Err(xpl_core::Error::new("boom")))),
    );
    let error = build_files(&ts_only(), "require", vec![resolver]).unwrap_err();
    assert!(
        error
            .message
            .contains("precise provider \"fake-ts\" failed: boom"),
        "{}",
        error.message
    );
}

#[test]
fn require_satisfied_when_every_language_with_references_has_a_resolver() {
    let (index, _) = build_files(&ts_only(), "require", vec![ts_fake()]).unwrap();
    assert_eq!(language(&index, "typescript")["refs"], json!("precise"));
}
