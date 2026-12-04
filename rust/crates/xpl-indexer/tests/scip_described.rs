//! Port of `packages/indexer/test/scip-described.test.ts`.
//!
//! The per-file replacement rule of `build_index` (`RelationshipResult.described_files`): precise references
//! replace the heuristic ones only in the files the precise tool described. Files it did not describe
//! (build-tagged Go files, files a Python project's pyright configuration excludes, ...) keep their heuristic
//! references, and `LanguageInfo.heuristic_files` counts them. Fake resolvers, no tools.

mod common;

use common::{index_files, index_files_with, make_dir, provider_facts, to_json, TestProvider};
use serde_json::{json, Value};
use xpl_core::{FileLanguage, Reference};
use xpl_indexer::build::{build_index, BuildIndexOptions};
use xpl_indexer::providers::IndexProvider;

const QUEUE: &str = "export class Queue {\n  pop(): number {\n    return 1;\n  }\n}\n";

fn runner(name: &str) -> String {
    format!("import {{ Queue }} from \"./queue.ts\";\nexport function run{name}(q: Queue): number {{\n  return q.pop();\n}}\n")
}

fn project() -> Vec<(&'static str, String)> {
    vec![
        ("src/queue.ts", QUEUE.to_string()),
        ("src/a.ts", runner("A")),
        ("src/b.ts", runner("B")),
        ("src/c.ts", runner("C")),
        (
            "lib/y.js",
            "import { Queue } from \"../src/queue.ts\";\nexport function runY() {\n  return new Queue().pop();\n}\n"
                .to_string(),
        ),
        (
            "tools/z.py",
            "class Z:\n    def go(self):\n        return 1\n\n\ndef use():\n    return Z().go()\n"
                .to_string(),
        ),
    ]
}

const TS: [FileLanguage; 3] = [
    FileLanguage::Typescript,
    FileLanguage::Tsx,
    FileLanguage::Javascript,
];

/// `fake(options)`: a resolver that reports `refs`, and the files in `described` when given (`None`: it does
/// not report which files it described, so every file of its languages counts).
struct Fake<'a> {
    id: &'a str,
    languages: &'a [FileLanguage],
    tool: &'a str,
    refs: Vec<Value>,
    described: Option<Vec<&'a str>>,
}

impl Default for Fake<'_> {
    fn default() -> Self {
        Fake {
            id: "fake-ts",
            languages: &TS,
            tool: "fake@1",
            refs: Vec::new(),
            described: None,
        }
    }
}

impl Fake<'_> {
    fn provider(&self) -> std::sync::Arc<dyn IndexProvider> {
        let mut result = json!({ "refs": self.refs, "tool": self.tool });
        if let Some(described) = &self.described {
            result["describedFiles"] = json!(described);
        }
        let id = self.id.to_string();
        std::sync::Arc::new(TestProvider::new(self.id, self.languages, move |input| {
            provider_facts(input, result.clone(), &id, None)
        }))
    }
}

fn precise(from: &str, to: &str, kind: &str) -> Value {
    json!({
        "from": from,
        "to": to,
        "kind": kind,
        "site": { "startLine": 3, "endLine": 3, "startCol": 10, "endCol": 16 },
        "resolution": "precise",
    })
}

fn from_file<'a>(refs: &'a [Reference], file: &str) -> Vec<&'a Reference> {
    refs.iter()
        .filter(|r| r.from.starts_with(&format!("{file}#")))
        .collect()
}

fn summary(refs: &[&Reference]) -> Vec<String> {
    refs.iter()
        .map(|r| {
            format!(
                "{} {} {} -> {}",
                r.resolution.as_str(),
                r.kind.as_str(),
                r.from,
                r.to
            )
        })
        .collect()
}

fn pop() -> Value {
    precise("src/a.ts#runA", "src/queue.ts#Queue.pop", "call")
}

/// `indexFiles(files, { precise: "auto", providers })`.
fn with_providers(
    files: &[(&str, String)],
    providers: Vec<std::sync::Arc<dyn IndexProvider>>,
) -> common::Indexed {
    index_files_with(files, |options| BuildIndexOptions {
        precise: Some("auto"),
        providers: Some(providers),
        ..options
    })
}

fn language(index: &xpl_core::SymbolIndex, language: &str) -> Value {
    to_json(&index.languages)[language].clone()
}

// ─── precise references replace heuristic ones per file ───

#[test]
fn heuristic_references_of_described_files_are_replaced_dropped_when_the_tool_has_none_those_of_other_files_stay(
) {
    let baseline = index_files(&project());
    assert_eq!(from_file(&baseline.refs, "src/a.ts").len(), 3);
    assert_eq!(from_file(&baseline.refs, "src/c.ts").len(), 3);

    let index = with_providers(
        &project(),
        vec![Fake {
            languages: &[FileLanguage::Typescript],
            described: Some(vec!["src/queue.ts", "src/a.ts", "src/b.ts"]),
            refs: vec![pop()],
            ..Fake::default()
        }
        .provider()],
    );
    assert!(index.warnings.is_empty(), "{:?}", index.warnings);
    // a.ts: only what the tool says; b.ts: described, nothing confirmed, so nothing left
    assert_eq!(
        summary(&from_file(&index.refs, "src/a.ts")),
        ["precise call src/a.ts#runA -> src/queue.ts#Queue.pop"]
    );
    assert!(from_file(&index.refs, "src/b.ts").is_empty());
    // c.ts was not described: its heuristic references are the heuristic resolver's own, untouched
    assert_eq!(
        to_json(&from_file(&index.refs, "src/c.ts")),
        to_json(&from_file(&baseline.refs, "src/c.ts"))
    );
    assert!(from_file(&index.refs, "src/c.ts")
        .iter()
        .all(|r| r.resolution.as_str() == "heuristic"));
    // other languages are untouched
    for file in ["lib/y.js", "tools/z.py"] {
        assert_eq!(
            to_json(&from_file(&index.refs, file)),
            to_json(&from_file(&baseline.refs, file))
        );
    }
    let typescript = language(&index, "typescript");
    assert_eq!(typescript["refs"], json!("precise"));
    assert_eq!(typescript["tool"], json!("fake@1"));
    assert_eq!(typescript["heuristicFiles"], json!(1)); // c.ts
    assert_eq!(language(&index, "javascript")["refs"], json!("heuristic"));
    assert_eq!(language(&index, "python")["refs"], json!("heuristic"));
}

#[test]
fn keeps_the_references_sorted_when_precise_and_heuristic_ones_are_mixed() {
    let index = with_providers(
        &project(),
        vec![Fake {
            languages: &[FileLanguage::Typescript],
            described: Some(vec!["src/queue.ts", "src/b.ts"]),
            ..Fake::default()
        }
        .provider()],
    );
    let files: Vec<&str> = index
        .refs
        .iter()
        .map(|r| r.from.split_once('#').unwrap().0)
        .collect();
    let mut sorted = files.clone();
    sorted.sort();
    assert_eq!(files, sorted);
    let mut distinct = files.clone();
    distinct.dedup();
    assert_eq!(distinct, ["lib/y.js", "src/a.ts", "src/c.ts", "tools/z.py"]);
}

/// The `it.each` of "the precise references replace all of the language": no describedFiles, every file of
/// the resolver's languages is replaced, as before; a tool that described every file is the same, and leaves
/// heuristicFiles absent (not zero).
fn replace_all_of_the_language(described: Option<Vec<&str>>) {
    let index = with_providers(
        &project(),
        vec![Fake {
            languages: &[FileLanguage::Typescript],
            refs: vec![pop()],
            described,
            ..Fake::default()
        }
        .provider()],
    );
    let src: Vec<&Reference> = index
        .refs
        .iter()
        .filter(|r| r.from.starts_with("src/"))
        .collect();
    assert_eq!(
        summary(&src),
        ["precise call src/a.ts#runA -> src/queue.ts#Queue.pop"]
    );
    let typescript = language(&index, "typescript");
    assert_eq!(typescript["refs"], json!("precise"));
    assert_eq!(typescript["tool"], json!("fake@1"));
    assert!(typescript.get("heuristicFiles").is_none());
}

#[test]
fn no_described_files_the_precise_references_replace_all_of_the_language() {
    replace_all_of_the_language(None);
}

#[test]
fn every_file_described_the_precise_references_replace_all_of_the_language() {
    replace_all_of_the_language(Some(vec![
        "src/queue.ts",
        "src/a.ts",
        "src/b.ts",
        "src/c.ts",
    ]));
}

#[test]
fn a_file_the_tool_produced_references_for_counts_as_described_even_when_it_is_not_listed() {
    let index = with_providers(
        &project(),
        vec![Fake {
            languages: &[FileLanguage::Typescript],
            described: Some(vec!["src/queue.ts"]),
            refs: vec![pop()],
            ..Fake::default()
        }
        .provider()],
    );
    assert_eq!(
        summary(&from_file(&index.refs, "src/a.ts")),
        ["precise call src/a.ts#runA -> src/queue.ts#Queue.pop"]
    );
    // b.ts and c.ts are not described: heuristic
    assert_eq!(from_file(&index.refs, "src/b.ts").len(), 3);
    assert_eq!(from_file(&index.refs, "src/c.ts").len(), 3);
    assert_eq!(language(&index, "typescript")["heuristicFiles"], json!(2));
}

/// TypeScript passes a `Set` and a generator; a Rust provider gives a `Vec` (the list is all the type has),
/// so the two orders of the same files stand in for the two iterables.
#[test]
fn described_files_may_be_any_iterable() {
    for described in [
        vec!["src/queue.ts", "src/a.ts"],
        vec!["src/a.ts", "src/queue.ts"],
    ] {
        let index = with_providers(
            &project(),
            vec![Fake {
                languages: &[FileLanguage::Typescript],
                described: Some(described),
                refs: vec![pop()],
                ..Fake::default()
            }
            .provider()],
        );
        assert_eq!(language(&index, "typescript")["heuristicFiles"], json!(2));
        assert_eq!(from_file(&index.refs, "src/b.ts").len(), 3);
    }
}

#[test]
fn precise_references_from_files_of_other_languages_are_still_ignored() {
    let stray = precise("tools/z.py#use", "tools/z.py#Z", "call");
    let index = with_providers(
        &project(),
        vec![Fake {
            languages: &[FileLanguage::Typescript],
            described: Some(vec!["src/queue.ts", "src/a.ts"]),
            refs: vec![pop(), stray],
            ..Fake::default()
        }
        .provider()],
    );
    assert!(!index
        .refs
        .iter()
        .any(|r| r.resolution.as_str() == "precise" && r.from.starts_with("tools/")));
    assert_eq!(language(&index, "python")["refs"], json!("heuristic"));
}

// ─── a tool that described nothing ───

fn nothing() -> std::sync::Arc<dyn IndexProvider> {
    Fake {
        languages: &[FileLanguage::Typescript],
        described: Some(Vec::new()),
        ..Fake::default()
    }
    .provider()
}

#[test]
fn auto_is_treated_as_failed_the_language_keeps_its_heuristic_references() {
    let index = with_providers(&project(), vec![nothing()]);
    assert_eq!(
        index.warnings,
        ["precise provider \"fake-ts\" failed (the tool described none of the 4 typescript file(s)); using heuristic references for typescript"]
    );
    assert_eq!(language(&index, "typescript")["refs"], json!("heuristic"));
    assert!(index
        .refs
        .iter()
        .all(|r| r.resolution.as_str() == "heuristic"));
}

#[test]
fn require_fails_the_build() {
    // require needs a resolver for every language with references: keep to the TypeScript files
    let ts_only: Vec<(&str, String)> = project()
        .into_iter()
        .filter(|(path, _)| path.starts_with("src/"))
        .collect();
    let dir = make_dir(&ts_only);
    let Err(error) = build_index(BuildIndexOptions {
        precise: Some("require"),
        providers: Some(vec![nothing()]),
        ..BuildIndexOptions::new(dir.path())
    }) else {
        panic!("the build succeeded");
    };
    assert!(
        error.message.contains(
            "precise provider \"fake-ts\" failed: the tool described none of the 4 typescript file(s)"
        ),
        "{}",
        error.message
    );
}

// ─── languages of one resolver are judged separately ───

#[test]
fn a_language_none_of_whose_files_was_described_stays_heuristic_while_the_resolvers_other_languages_are_precise(
) {
    let index = with_providers(
        &project(),
        vec![Fake {
            described: Some(vec!["src/queue.ts", "src/a.ts", "src/b.ts", "src/c.ts"]),
            refs: vec![pop()],
            ..Fake::default()
        }
        .provider()],
    );
    let typescript = language(&index, "typescript");
    assert_eq!(typescript["refs"], json!("precise"));
    assert_eq!(typescript["tool"], json!("fake@1"));
    let javascript = language(&index, "javascript");
    assert_eq!(javascript["refs"], json!("heuristic"));
    assert!(javascript["tool"]
        .as_str()
        .unwrap()
        .contains("xpl-heuristic"));
    assert!(javascript.get("heuristicFiles").is_none());
    assert_eq!(from_file(&index.refs, "lib/y.js").len(), 3);
}

#[test]
fn a_later_resolver_still_gets_the_language_the_first_one_left_out() {
    let index = with_providers(
        &project(),
        vec![
            Fake {
                id: "fake-ts",
                described: Some(vec!["src/queue.ts", "src/a.ts", "src/b.ts", "src/c.ts"]),
                refs: vec![pop()],
                ..Fake::default()
            }
            .provider(),
            Fake {
                id: "fake-js",
                languages: &[FileLanguage::Javascript],
                tool: "fake-js@2",
                described: Some(vec!["lib/y.js"]),
                refs: vec![precise("lib/y.js#runY", "src/queue.ts#Queue.pop", "call")],
            }
            .provider(),
        ],
    );
    assert_eq!(language(&index, "typescript")["tool"], json!("fake@1"));
    let javascript = language(&index, "javascript");
    assert_eq!(javascript["refs"], json!("precise"));
    assert_eq!(javascript["tool"], json!("fake-js@2"));
    assert_eq!(
        summary(&from_file(&index.refs, "lib/y.js")),
        ["precise call lib/y.js#runY -> src/queue.ts#Queue.pop"]
    );
}

// ─── build-tagged Go files (the motivating case) ───

#[test]
fn keeps_the_heuristic_references_of_the_file_the_tool_did_not_describe_drops_the_rest_of_the_heuristic_ones(
) {
    let go: Vec<(&str, String)> = vec![
        ("go.mod", "module example.com/m\n\ngo 1.22\n".to_string()),
        (
            "a/a.go",
            "package a\n\ntype Store interface {\n\tGet() int\n}\n".to_string(),
        ),
        (
            "b/b.go",
            "package b\n\nimport \"example.com/m/a\"\n\ntype Mem struct{}\n\nfunc (Mem) Get() int { return 1 }\n\nfunc Use(s a.Store) int { return s.Get() }\n"
                .to_string(),
        ),
        // scip-go builds for the host platform: this file is not part of any package it loads
        (
            "b/b_windows.go",
            "//go:build windows\n\npackage b\n\nfunc onlyWindows() int { return Mem{}.Get() }\n"
                .to_string(),
        ),
    ];
    let mut call = precise("b/b.go#Use", "a/a.go#Store.Get", "call");
    call["site"] = json!({ "startLine": 9, "endLine": 9, "startCol": 34, "endCol": 40 });
    let resolver = Fake {
        id: "fake-go",
        languages: &[FileLanguage::Go],
        tool: "fake-go@1",
        described: Some(vec!["a/a.go", "b/b.go"]),
        refs: vec![
            call,
            json!({
                "from": "b/b.go#Mem",
                "to": "a/a.go#Store",
                "kind": "implements",
                "site": { "startLine": 5, "endLine": 5, "startCol": 6, "endCol": 8 },
                "resolution": "precise",
            }),
        ],
    };

    let baseline = index_files(&go);
    let index = with_providers(&go, vec![resolver.provider()]);
    let mut b = summary(&from_file(&index.refs, "b/b.go"));
    b.sort();
    assert_eq!(
        b,
        [
            "precise call b/b.go#Use -> a/a.go#Store.Get",
            "precise implements b/b.go#Mem -> a/a.go#Store",
        ]
    );
    // the tool saw b.go and did not confirm the import or the type-refs: they are gone
    assert!(from_file(&baseline.refs, "b/b.go").len() > 2);
    let windows = from_file(&index.refs, "b/b_windows.go");
    assert_eq!(
        to_json(&windows),
        to_json(&from_file(&baseline.refs, "b/b_windows.go"))
    );
    assert!(!windows.is_empty());
    assert!(windows.iter().all(|r| r.resolution.as_str() == "heuristic"));
    let language = language(&index, "go");
    assert_eq!(language["refs"], json!("precise"));
    assert_eq!(language["tool"], json!("fake-go@1"));
    assert_eq!(language["heuristicFiles"], json!(1));
}
