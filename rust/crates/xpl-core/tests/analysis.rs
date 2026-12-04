//! Port of `packages/core/test/analysis.test.ts`.
//!
//! The TypeScript tests write reports and change records as object literals. Here the same literals are
//! JSON, read into the typed structs.
//!
//! After the ported tests: the same functions on real indexes against TypeScript's answers
//! (`tests/golden/<name>.expected.json`).

mod common;

use common::{file, make_world, sym, WorldDecl};
use serde_json::{json, Value};
use xpl_core::{
    change_omissions, describe_analysis, not_analyzed_reason, reader_coverage, AnalysisReport,
    ChangeOmission, ChangeRecord, ExclusionReason, FileLanguage, LanguageInfo, LanguageRefs,
    Ordered, ReaderCoverage, SymbolIndex, SymbolKind, HEURISTIC_REFS_LIMIT,
};

fn reports(value: Value) -> Option<Vec<Ordered<AnalysisReport>>> {
    Some(serde_json::from_value(value).expect("analysis reports"))
}

fn change(value: Value) -> ChangeRecord {
    serde_json::from_value(value).expect("a change record")
}

fn omission(text: &str, files: &[&str]) -> ChangeOmission {
    ChangeOmission {
        text: text.to_string(),
        files: files.iter().map(|f| f.to_string()).collect(),
    }
}

fn world_index(files: Vec<common::FileDecl>) -> SymbolIndex {
    make_world(WorldDecl {
        files,
        ..WorldDecl::default()
    })
    .index
}

fn one_ts_file() -> SymbolIndex {
    world_index(vec![file("a.ts")
        .language(FileLanguage::Typescript)
        .text("a\n")])
}

fn coverage(summary: &str, lines: &[&str]) -> ReaderCoverage {
    ReaderCoverage {
        summary: summary.to_string(),
        lines: lines.iter().map(|line| line.to_string()).collect(),
    }
}

#[test]
fn labels_analysis_sources_when_a_file_only_fallback_and_an_artifact_report_different_symbol_support(
) {
    let mut index = make_world(WorldDecl {
        files: vec![file("a.demo")
            .language(FileLanguage::Text)
            .text("class A {}\n")],
        symbols: vec![sym("a.demo#A", 1, 1).kind(SymbolKind::Class)],
        ..WorldDecl::default()
    })
    .index;
    index.analysis = reports(json!([
        {
            "provider": "text",
            "capabilities": {},
            "files": ["a.demo"],
            "results": [
                {
                    "capabilities": ["symbols"],
                    "status": "unsupported",
                    "analyzedFiles": [],
                    "limitations": [
                        "Only file anchors are available; named symbols and references are unavailable.",
                    ],
                },
            ],
        },
        {
            "provider": "scip-artifact",
            "capabilities": { "symbols": "partial" },
            "files": ["a.demo"],
            "results": [
                {
                    "capabilities": ["symbols"],
                    "status": "partial",
                    "analyzedFiles": ["a.demo"],
                    "limitations": ["Identifier-only declarations are omitted."],
                },
            ],
        },
    ]));
    assert_eq!(
        describe_analysis(&index).details,
        [
            "text (text): named symbols unsupported (0/1 files analyzed). Only file anchors are available; named symbols and references are unavailable.",
            "text (scip-artifact): named symbols partial (1/1 files analyzed). Identifier-only declarations are omitted.",
        ]
    );
}

#[test]
fn lists_only_observed_limits_for_changed_head_files_one_plain_line_per_reason_with_its_files() {
    let mut index = world_index(vec![
        file("a.ts")
            .language(FileLanguage::Typescript)
            .text("export const a = 1;\n"),
        file("b.ts")
            .language(FileLanguage::Typescript)
            .text("export const b = 1;\n"),
    ]);
    index.analysis = reports(json!([
        {
            "provider": "scip",
            "capabilities": { "call": "supported", "import": "supported" },
            "files": ["a.ts", "b.ts"],
            "results": [
                {
                    "capabilities": ["call"],
                    "status": "partial",
                    "analyzedFiles": ["a.ts"],
                    "limitations": ["Indirect calls are not resolved."],
                },
                {
                    "capabilities": ["import"],
                    "status": "supported",
                    "analyzedFiles": ["a.ts", "b.ts"],
                    "limitations": [],
                },
            ],
        },
    ]));
    let first = change(json!({
        "base": "a",
        "head": "b",
        "files": [
            { "path": "a.ts", "status": "modified", "hunks": [] },
            { "path": "missing.ts", "status": "added", "hunks": [] },
            { "path": "old.ts", "status": "deleted", "hunks": [] },
            { "path": "site/a.html", "status": "modified", "hunks": [], "excluded": "oversized" },
            {
                "path": ".explainer/x.explainer.json",
                "status": "modified",
                "hunks": [],
                "excluded": "generated",
            },
            { "path": "site/b.html", "status": "added", "hunks": [], "excluded": "oversized" },
            { "path": "big.bin", "status": "deleted", "hunks": [], "excluded": "binary" },
        ],
    }));
    assert_eq!(
        change_omissions(&first, &index),
        [
            omission(
                "2 files over the 1 MB size limit were not analyzed.",
                &["site/a.html", "site/b.html"]
            ),
            omission(
                "1 file made by xpl itself (guides, patches, exported pages) was not analyzed.",
                &[".explainer/x.explainer.json"]
            ),
            omission(
                "1 file missing from the index was not analyzed.",
                &["missing.ts"]
            ),
            omission(
                "2 removed files were not analyzed: the index holds the code after the change only.",
                &["old.ts", "big.bin"]
            ),
            omission(
                "scip report: calls partial; 1 of 1 changed paths in its scope analyzed. Reported limit: Indirect calls are not resolved.",
                &[]
            ),
        ]
    );
    let only_b = change(json!({
        "base": "a",
        "head": "b",
        "files": [{ "path": "b.ts", "status": "modified", "hunks": [] }],
    }));
    assert_eq!(
        change_omissions(&only_b, &index),
        [omission(
            "scip report: calls partial; 0 of 1 changed paths in its scope analyzed. Reported limit: Indirect calls are not resolved.",
            &[]
        )]
    );
    // many files with one reason stay one line, every file named in it
    let names: Vec<String> = (0..7).map(|n| format!("missing-{n}.ts")).collect();
    let many = change(json!({
        "base": "a",
        "head": "b",
        "files": names
            .iter()
            .map(|path| json!({ "path": path, "status": "added", "hunks": [] }))
            .collect::<Vec<Value>>(),
    }));
    assert_eq!(
        change_omissions(&many, &index),
        [ChangeOmission {
            text: "7 files missing from the index were not analyzed.".to_string(),
            files: names,
        }]
    );
}

#[test]
fn drops_the_name_matching_hint_of_a_language_whose_references_a_language_tool_checked() {
    let mut index = one_ts_file();
    let heuristic = |provider: &str, limit: &str| {
        json!({
            "provider": provider,
            "capabilities": { "call": "partial" },
            "files": ["a.ts"],
            "results": [
                {
                    "capabilities": ["call"],
                    "status": "partial",
                    "analyzedFiles": ["a.ts"],
                    "limitations": [limit],
                },
            ],
        })
    };
    index.analysis = reports(json!([
        heuristic("typescript", HEURISTIC_REFS_LIMIT),
        heuristic("scip-typescript", "Indirect calls are not resolved."),
    ]));
    let change = change(json!({
        "base": "a",
        "head": "b",
        "files": [{ "path": "a.ts", "status": "modified", "hunks": [] }],
    }));
    let named = "typescript report: calls partial; 1 of 1 changed paths in its scope analyzed. Reported limit: References matched by name are hints; some can be missing.";
    let scip = "scip-typescript report: calls partial; 1 of 1 changed paths in its scope analyzed. Reported limit: Indirect calls are not resolved.";
    let language = |refs: LanguageRefs| LanguageInfo {
        files: 1,
        symbols: 0,
        refs,
        tool: None,
        heuristic_files: None,
    };
    let texts = |index: &SymbolIndex| -> Vec<String> {
        change_omissions(&change, index)
            .into_iter()
            .map(|omission| omission.text)
            .collect()
    };
    index
        .languages
        .insert("typescript".to_string(), language(LanguageRefs::Heuristic));
    assert_eq!(texts(&index), [named, scip]);
    index
        .languages
        .insert("typescript".to_string(), language(LanguageRefs::Precise));
    assert_eq!(texts(&index), [scip]);
}

#[test]
fn identifies_a_reused_index_before_reporting_its_coverage() {
    let mut index = one_ts_file();
    index.commit = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_string();
    let change = change(json!({
        "base": "c".repeat(40),
        "head": "b".repeat(40),
        "files": [{ "path": "a.ts", "status": "modified", "hunks": [] }],
    }));
    assert_eq!(
        change_omissions(&change, &index),
        [omission(
            "The index is of commit aaaaaaa, not of the change's last commit bbbbbbb: what it says about the changed code may be out of date.",
            &[]
        )]
    );
}

#[test]
fn does_not_turn_missing_coverage_or_an_empty_result_into_a_claim_of_complete_analysis() {
    let mut index = one_ts_file();
    let change = change(json!({
        "base": "a",
        "head": "b",
        "files": [{ "path": "a.ts", "status": "modified", "hunks": [] }],
    }));
    assert_eq!(change_omissions(&change, &index), []);
    index.analysis = Some(Vec::new());
    assert_eq!(change_omissions(&change, &index), []);
}

#[test]
fn gives_readers_one_plain_line_per_language_in_the_words_of_the_diagrams() {
    let mut index = world_index(vec![
        file("src/a.ts").language(FileLanguage::Typescript),
        file("src/b.tsx").language(FileLanguage::Tsx),
        file("src/main.rs").language(FileLanguage::Rust),
        file("cmd/main.go").language(FileLanguage::Go),
        file("pkg/q.go").language(FileLanguage::Go),
        file("config.yaml").language(FileLanguage::Yaml),
        file("package.json").language(FileLanguage::Json),
        file("README.md").language(FileLanguage::Text),
    ]);
    // TypeScript's `all("partial", files)` with `resolution: "heuristic"` spread over it
    let all_heuristic = |files: Value| {
        json!({
            "capabilities": [
                "symbols",
                "declarationRanges",
                "nesting",
                "call",
                "import",
                "extends",
                "implements",
                "type-ref",
                "read",
                "write",
            ],
            "status": "partial",
            "analyzedFiles": files,
            "limitations": [],
            "resolution": "heuristic",
        })
    };
    index.analysis = reports(json!([
        {
            "provider": "typescript",
            "capabilities": {},
            "files": ["src/a.ts", "src/b.tsx"],
            "results": [
                {
                    "capabilities": ["symbols", "declarationRanges", "nesting"],
                    "status": "supported",
                    "analyzedFiles": ["src/a.ts", "src/b.tsx"],
                    "limitations": [],
                },
                all_heuristic(json!(["src/a.ts", "src/b.tsx"])),
            ],
        },
        {
            "provider": "rust-tags",
            "capabilities": {},
            "files": ["src/main.rs"],
            "results": [
                {
                    "capabilities": ["symbols", "call", "import"],
                    "status": "partial",
                    "analyzedFiles": ["src/main.rs"],
                    "limitations": [],
                },
                {
                    "capabilities": ["extends", "implements", "type-ref", "read", "write"],
                    "status": "unsupported",
                    "analyzedFiles": [],
                    "limitations": [],
                },
            ],
        },
        {
            "provider": "go",
            "capabilities": {},
            "files": ["cmd/main.go", "pkg/q.go"],
            "results": [all_heuristic(json!(["cmd/main.go", "pkg/q.go"]))],
        },
        {
            "provider": "scip-go",
            "capabilities": {},
            "files": ["cmd/main.go", "pkg/q.go"],
            "results": [
                {
                    "capabilities": ["call", "import", "extends", "implements", "type-ref", "read", "write"],
                    "status": "supported",
                    "analyzedFiles": ["cmd/main.go"],
                    "limitations": [],
                    "resolution": "precise",
                },
            ],
        },
        {
            "provider": "yaml",
            "capabilities": {},
            "files": ["config.yaml"],
            "results": [
                {
                    "capabilities": ["symbols"],
                    "status": "supported",
                    "analyzedFiles": ["config.yaml"],
                    "limitations": [],
                },
            ],
        },
        {
            "provider": "text",
            "capabilities": {},
            "files": ["README.md"],
            "results": [
                {
                    "capabilities": ["symbols", "call"],
                    "status": "unsupported",
                    "analyzedFiles": [],
                    "limitations": [],
                },
            ],
        },
    ]));
    assert_eq!(
        reader_coverage(&index),
        coverage(
            "What xpl could read: 8 files. Some languages only in part.",
            &[
                "Go (2 files): names in part; arrows checked by a language tool in 1 file, matched by name in the rest, so some can be missing.",
                "Rust (1 file): names in part; calls and imports matched by name, so some can be missing; no inherits, implements, type uses, reads or writes.",
                "TypeScript (2 files): names in full; arrows matched by name, so some can be missing.",
                "JSON, YAML (2 files): keys only; no arrows.",
                "Text (1 file): the whole file only.",
            ]
        )
    );
}

#[test]
fn says_what_xpl_could_read_in_a_summary_alone_when_the_index_recorded_nothing() {
    let mut index = world_index(vec![file("a.ts")]);
    index.analysis = None;
    assert_eq!(
        reader_coverage(&index),
        coverage(
            "What xpl could read was not recorded (an older index).",
            &[]
        )
    );
}

#[test]
fn says_in_the_summary_that_arrows_are_matched_by_name_when_every_language_is_read_in_full_that_way(
) {
    let mut index = world_index(vec![file("src/A.java").language(FileLanguage::Java)]);
    index.analysis = reports(json!([
        {
            "provider": "java",
            "capabilities": {},
            "files": ["src/A.java"],
            "results": [
                {
                    "capabilities": ["symbols", "declarationRanges", "nesting"],
                    "status": "supported",
                    "analyzedFiles": ["src/A.java"],
                    "limitations": [],
                },
                {
                    "capabilities": ["call", "import", "extends", "implements", "type-ref", "read", "write"],
                    "status": "partial",
                    "analyzedFiles": ["src/A.java"],
                    "limitations": [],
                    "resolution": "heuristic",
                },
            ],
        },
    ]));
    assert_eq!(
        reader_coverage(&index),
        coverage(
            "What xpl could read: 1 file. Some arrows are matched by name and can be missing.",
            &["Java (1 file): names in full; arrows matched by name, so some can be missing."]
        )
    );
}

#[test]
fn says_every_arrow_is_checked_by_a_language_tool_with_no_warning_when_one_supported_result_outranks_a_partial_one(
) {
    let mut index = world_index(vec![file("src/A.java").language(FileLanguage::Java)]);
    let result = |status: &str, capabilities: &[&str], precise: bool| {
        let mut result = json!({
            "capabilities": capabilities,
            "status": status,
            "analyzedFiles": ["src/A.java"],
            "limitations": [],
        });
        if precise {
            result["resolution"] = json!("precise");
        }
        result
    };
    index.analysis = reports(json!([
        {
            "provider": "java",
            "capabilities": {},
            "files": ["src/A.java"],
            "results": [
                // a partial read first, then a full one: the full one counts
                result("partial", &["symbols", "declarationRanges", "nesting"], false),
                result("supported", &["symbols", "declarationRanges", "nesting"], false),
                result(
                    "supported",
                    &["call", "import", "extends", "implements", "type-ref", "read", "write"],
                    true,
                ),
            ],
        },
    ]));
    assert_eq!(
        reader_coverage(&index),
        coverage(
            "What xpl could read: 1 file.",
            &["Java (1 file): names in full; arrows checked by a language tool."]
        )
    );
}

#[test]
fn says_a_language_has_no_names_when_its_symbol_pass_failed() {
    let mut index = world_index(vec![file("a.py").language(FileLanguage::Python)]);
    index.analysis = reports(json!([
        {
            "provider": "python",
            "capabilities": {},
            "files": ["a.py"],
            "results": [
                {
                    "capabilities": ["symbols", "declarationRanges", "nesting"],
                    "status": "failed",
                    "analyzedFiles": [],
                    "limitations": [],
                },
            ],
        },
    ]));
    assert_eq!(
        reader_coverage(&index),
        coverage(
            "What xpl could read: 1 file. The analysis failed in part.",
            &["Python (1 file): no names; no arrows; the analysis failed in part."]
        )
    );
}

// ─── Compared with TypeScript ───────────────────────────────────────────────────────────────────

/// Every fixture is another language, so another set of reports: tree-sitter packs, tag queries, data files.
#[test]
fn the_coverage_of_a_real_index_reads_as_typescript_writes_it() {
    for (name, text) in common::golden_indexes() {
        let index = common::read_index(&text);
        let expected = common::expected(&name);
        let wanted = &expected["analysis"][0];
        let described = describe_analysis(&index);
        assert_eq!(described.summary, wanted["describe"]["summary"], "{name}");
        assert_eq!(
            described.details,
            common::strings(&wanted["describe"]["details"]),
            "{name}"
        );
        let read = reader_coverage(&index);
        assert_eq!(read.summary, wanted["reader"]["summary"], "{name}");
        assert_eq!(
            read.lines,
            common::strings(&wanted["reader"]["lines"]),
            "{name}"
        );
    }
}

/// Five change records per index: files that are there, renamed, removed, left out for every reason, a
/// working-tree change, a change of another commit, and every file at once.
#[test]
fn what_a_change_guide_did_not_check_on_a_real_index_reads_as_typescript_writes_it() {
    for (name, text) in common::golden_indexes() {
        let index = common::read_index(&text);
        let expected = common::expected(&name);
        let cases = expected["omissions"].as_array().expect("omissions");
        assert_eq!(cases.len(), 5);
        for case in cases {
            let record = change(case[0].clone());
            let ours: Vec<Value> = change_omissions(&record, &index)
                .into_iter()
                .map(|omission| json!({ "text": omission.text, "files": omission.files }))
                .collect();
            assert_eq!(
                json!(ours),
                case[1],
                "{name}: changeOmissions({})",
                case[0]["head"]
            );
        }
    }
}

#[test]
fn a_file_the_index_lacks_gets_the_reason_typescript_gives() {
    let cases = common::cases("constants");
    let reasons = cases["notAnalyzed"].as_array().expect("notAnalyzed");
    assert_eq!(reasons.len(), ExclusionReason::ALL.len() + 1);
    for case in reasons {
        let excluded = case[0]
            .as_str()
            .map(|reason| ExclusionReason::parse(reason).expect("a reason"));
        assert_eq!(not_analyzed_reason(excluded), case[1], "{}", case[0]);
    }
}
