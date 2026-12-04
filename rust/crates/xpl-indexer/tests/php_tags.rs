//! Port of `packages/indexer/test/php-tags.test.ts`, one test per `it`, through `common::index_tags`: the
//! tags providers, `normalize_provider` and `merge_provider`, without `build_index`.
//!
//! Left for the port of `build.ts`, and marked where they belong: `index.languages.php` (its `refs` comes
//! from `summarizeLanguages`; the counts are checked here on the files and symbols) and the rejection of
//! `precise: "require"`.

mod common;

use common::{index_tags, index_tags_files, repo_root, rows};
use serde_json::json;
use xpl_core::FileLanguage;

#[test]
fn indexes_php_namespaces_and_declarations_with_bounded_lexical_parents() {
    let source = [
        "<?php",
        "namespace Psr\\Log;",
        "interface LoggerInterface {",
        "  public function info(string $message): void;",
        "}",
        "trait Contextual {",
        "  public function context(): array { return []; }",
        "}",
        "class Runner implements LoggerInterface {",
        "  public const VERSION = 'é😀';",
        "  public function info(string $message): void {}",
        "}",
        "function normalize(string $message): string { return $message; }",
        "namespace Other;",
        "class Second {}",
        "",
    ]
    .join("\n");
    let (indexed, dir) = index_tags_files(&[("src/logger.php", &source)]);
    let index = &indexed.index;
    assert_eq!(
        rows(&index.files, |f| json!([f.path, f.language])),
        json!([["src/logger.php", "php"]])
    );
    assert_eq!(
        rows(&index.symbols, |s| json!([s.id, s.kind, s.range, s.parent])),
        json!([
            ["src/logger.php#Psr\\Log", "other", { "startLine": 2, "endLine": 13 }, null],
            [
                "src/logger.php#Psr\\Log.LoggerInterface",
                "interface",
                { "startLine": 3, "endLine": 5 },
                "src/logger.php#Psr\\Log",
            ],
            [
                "src/logger.php#Psr\\Log.LoggerInterface.info",
                "method",
                { "startLine": 4, "endLine": 4 },
                "src/logger.php#Psr\\Log.LoggerInterface",
            ],
            [
                "src/logger.php#Psr\\Log.Contextual",
                "type",
                { "startLine": 6, "endLine": 8 },
                "src/logger.php#Psr\\Log",
            ],
            [
                "src/logger.php#Psr\\Log.Contextual.context",
                "method",
                { "startLine": 7, "endLine": 7 },
                "src/logger.php#Psr\\Log.Contextual",
            ],
            [
                "src/logger.php#Psr\\Log.Runner",
                "class",
                { "startLine": 9, "endLine": 12 },
                "src/logger.php#Psr\\Log",
            ],
            [
                "src/logger.php#Psr\\Log.Runner.VERSION",
                "variable",
                { "startLine": 10, "endLine": 10 },
                "src/logger.php#Psr\\Log.Runner",
            ],
            [
                "src/logger.php#Psr\\Log.Runner.info",
                "method",
                { "startLine": 11, "endLine": 11 },
                "src/logger.php#Psr\\Log.Runner",
            ],
            [
                "src/logger.php#Psr\\Log.normalize",
                "function",
                { "startLine": 13, "endLine": 13 },
                "src/logger.php#Psr\\Log",
            ],
            ["src/logger.php#Other", "other", { "startLine": 14, "endLine": 15 }, null],
            [
                "src/logger.php#Other.Second",
                "class",
                { "startLine": 15, "endLine": 15 },
                "src/logger.php#Other",
            ],
        ])
    );
    assert_eq!(json!(index.refs), json!([]));
    let warm = index_tags(dir.path(), true);
    assert_eq!(warm.extraction.hits, 1);
    assert_eq!(warm.index.symbols, index.symbols);
}

#[test]
fn keeps_reopened_php_namespaces_distinct_and_warns_on_syntax_recovery() {
    let (indexed, _dir) = index_tags_files(&[(
        "broken.php",
        "<?php\nnamespace Jobs;\nclass First {}\nnamespace Jobs;\nclass Second {}\nclass Broken {\n",
    )]);
    let index = &indexed.index;
    assert_eq!(
        rows(&index.symbols, |s| json!([s.id, s.parent])),
        json!([
            ["broken.php#Jobs", null],
            ["broken.php#Jobs.First", "broken.php#Jobs"],
            ["broken.php#Jobs~2", null],
            ["broken.php#Jobs.Second", "broken.php#Jobs~2"],
            ["broken.php#Jobs.Broken", "broken.php#Jobs~2"],
        ])
    );
    assert_eq!(
        indexed.warnings,
        ["1 file(s) have syntax errors; symbols near these lines may be incomplete: broken.php:6"]
    );
    assert_eq!(json!(index.refs), json!([]));
    // buildIndex({ root: dir, precise: "require" }) rejects with "no precise provider is available for:
    // php": the build's
}

#[test]
fn keeps_braced_namespace_declarations_inside_their_source_scope() {
    let (indexed, _dir) = index_tags_files(&[(
        "braced.php",
        "<?php\nnamespace One { class First {} }\nnamespace Two { function second() {} }\n",
    )]);
    assert_eq!(indexed.warnings, Vec::<String>::new());
    assert_eq!(
        rows(&indexed.index.symbols, |s| json!([s.id, s.range, s.parent])),
        json!([
            ["braced.php#One", { "startLine": 2, "endLine": 2 }, null],
            ["braced.php#One.First", { "startLine": 2, "endLine": 2 }, "braced.php#One"],
            ["braced.php#Two", { "startLine": 3, "endLine": 3 }, null],
            ["braced.php#Two.second", { "startLine": 3, "endLine": 3 }, "braced.php#Two"],
        ])
    );
}

#[test]
fn indexes_the_php_jobrunner_fixture_with_source_backed_methods_and_no_relationships() {
    let root = repo_root().join("fixtures/php-jobrunner");
    let indexed = index_tags(&root.to_string_lossy(), false);
    let index = &indexed.index;
    assert_eq!(indexed.warnings, Vec::<String>::new());
    // index.languages.php is { files: 4, symbols: 13, refs: "none" }: `refs` is the build's
    let php = |path: &str| {
        index
            .files
            .iter()
            .any(|f| f.path == path && f.language == FileLanguage::Php)
    };
    assert_eq!(index.files.iter().filter(|f| php(&f.path)).count(), 4);
    assert_eq!(index.symbols.iter().filter(|s| php(&s.file)).count(), 13);
    let lines = rows(&index.symbols, |s| {
        json!([s.id, s.range.start_line, s.range.end_line, s.parent])
    });
    assert!(lines.as_array().expect("an array").contains(&json!([
        "src/Jobrunner/Runner.php#Jobrunner.Runner.drain",
        8,
        15,
        "src/Jobrunner/Runner.php#Jobrunner.Runner",
    ])));
    assert_eq!(json!(index.refs), json!([]));
}
