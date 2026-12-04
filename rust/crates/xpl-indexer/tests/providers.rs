//! Port of `packages/indexer/test/providers.test.ts`, for what needs only `providers.rs`.
//!
//! Two tests there start from what the syntax provider (`TreeSitterProvider`) finds; here they start from the
//! facts TypeScript's syntax provider found, recorded in `tests/golden/cases.json` (`previous` of a case).
//! Left for the port of `build.rs`, because they call `buildIndex`: "preserves YAML keys whose block
//! declaration ends on a blank line", "preserves declarations and distinguishes a function value from
//! invocation", "rejects a SCIP run when source changes without shifting any positions".

mod common;

use std::collections::HashSet;
use std::sync::Arc;

use common::{expected, InputData};
use serde::Deserialize;
use serde_json::{json, Value};
use xpl_core::{
    hash_text, AnalysisCapabilities, AnalysisProvenance, Error, FileLanguage, Reference,
};
use xpl_indexer::languages::types::{ConfigurationReader, Span};
use xpl_indexer::providers::{
    index_providers, merge_provider, normalize_provider, register_provider, source_lines,
    unregister_provider, IndexProvider, MergedFacts, NormalizedProvider, PreviousFacts,
    ProviderInput, ProviderMode, ProviderOutput, ProviderSource,
};
use xpl_indexer::symbols::SymbolEntry;

const TEXT: &str = "const emoji = \"😀\"; function f() { return f; }\n";

fn input() -> InputData {
    InputData::of(&[FileLanguage::Typescript], &[("a.ts", TEXT)])
}

/// The facts of a provider that found `f` in `a.ts`.
fn output() -> Value {
    json!({
        "provider": "semantic",
        "version": "1",
        "configuration": "default",
        "tool": "semantic@1",
        "sourceHashes": { "a.ts": hash_text(TEXT) },
        "declarations": [{
            "identity": "f",
            "file": "a.ts",
            "name": "f",
            "kind": "function",
            "identifier": { "start": [0, 31], "end": [0, 32], "encoding": "utf8" },
            "declaration": { "start": [0, 22], "end": [0, 48], "encoding": "utf8" },
        }],
        "relationships": [],
        "analysis": [{
            "provider": "semantic",
            "capabilities": { "symbols": "supported", "declarationRanges": "supported" },
            "files": ["a.ts"],
            "results": [{
                "capabilities": ["symbols", "declarationRanges"],
                "status": "supported",
                "analyzedFiles": ["a.ts"],
                "limitations": [],
            }],
        }],
    })
}

fn normalize(input: &InputData, facts: &Value) -> NormalizedProvider {
    let facts = ProviderOutput::deserialize(facts).expect("provider facts");
    input
        .run(|input| normalize_provider(input, &facts))
        .expect("normalized facts")
}

fn merge(entries: &[SymbolEntry], refs: &[Reference], next: &NormalizedProvider) -> MergedFacts {
    merge_provider(
        &PreviousFacts {
            entries,
            refs,
            providers: &[],
        },
        next,
        &HashSet::new(),
    )
}

fn diagnostics(n: &NormalizedProvider) -> &[String] {
    n.analysis[0].diagnostics.as_deref().unwrap_or_default()
}

fn analyzed(n: &NormalizedProvider) -> &[String] {
    &n.analysis[0].results[0].analyzed_files
}

#[test]
fn it_rejects_identifiers_that_do_not_name_the_declaration_in_the_source_snapshot() {
    let mut facts = output();
    facts["declarations"][0]["name"] = json!("invented");
    let result = normalize(&input(), &facts);
    assert!(result.entries.is_empty());
    assert!(
        diagnostics(&result).contains(&"f: identifier does not name the declaration".to_string())
    );
}

#[test]
fn it_keeps_canonical_declaration_ids_and_hashes_whatever_the_position_encoding() {
    for (encoding, shift) in [("utf8", 0), ("utf16", 2), ("utf32", 3)] {
        let mut facts = output();
        facts["declarations"][0]["identifier"] =
            json!({ "start": [0, 31 - shift], "end": [0, 32 - shift], "encoding": encoding });
        facts["declarations"][0]["declaration"] =
            json!({ "start": [0, 22 - shift], "end": [0, 48 - shift], "encoding": encoding });
        let result = normalize(&input(), &facts);
        let entries: Vec<Value> = result
            .entries
            .iter()
            .map(|e| {
                json!({
                    "id": e.symbol.id, "range": e.symbol.range, "span": e.span, "hash": e.symbol.hash,
                })
            })
            .collect();
        assert_eq!(
            json!(entries),
            json!([{
                "id": "a.ts#f",
                "range": { "startLine": 1, "endLine": 1 },
                "span": { "startLine": 1, "endLine": 1, "startCol": 21, "endCol": 46 },
                "hash": hash_text("const emoji = \"😀\"; function f() { return f; }"),
            }]),
            "{encoding}"
        );
        assert_eq!(
            result.identifiers.get("f"),
            Some(&Span::new(1, 30, 1, 30)),
            "{encoding}"
        );
    }
}

#[test]
fn it_rejects_bad_evidence_instead_of_clamping_it_into_checked_evidence() {
    for (name, start, end) in [
        ("past the source", [0, 99], [0, 100]),
        ("inside a UTF-8 character", [0, 17], [0, 18]),
        ("empty evidence", [0, 31], [0, 31]),
        ("reversed lines", [1, 0], [0, 32]),
    ] {
        let mut facts = output();
        facts["declarations"][0]["identifier"] =
            json!({ "start": start, "end": end, "encoding": "utf8" });
        let result = normalize(&input(), &facts);
        assert!(result.entries.is_empty(), "{name}");
        assert!(analyzed(&result).is_empty(), "{name}");
    }
}

#[test]
fn identifier_only_facts_cannot_establish_a_checked_full_declaration_anchor() {
    let mut facts = output();
    facts["declarations"][0]
        .as_object_mut()
        .unwrap()
        .shift_remove("declaration");
    let result = normalize(&input(), &facts);
    assert_eq!(result.identifiers.get("f"), Some(&Span::new(1, 30, 1, 30)));
    assert!(result.entries.is_empty());
    assert!(analyzed(&result).is_empty());
}

#[derive(Deserialize)]
struct Previous {
    entries: Vec<SymbolEntry>,
    refs: Vec<Reference>,
    providers: Vec<AnalysisProvenance>,
}

/// What TypeScript's syntax provider found for the input of the golden case `name`, normalized.
fn syntax_facts(name: &str) -> Previous {
    let cases = expected("cases.json");
    let case = cases["providers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|case| case["name"] == name)
        .unwrap_or_else(|| panic!("no golden case {name:?}"));
    Previous::deserialize(&case["previous"]).expect("recorded syntax facts")
}

#[test]
fn it_keeps_syntax_symbols_under_structural_coverage_that_places_no_declaration() {
    let before =
        syntax_facts("syntax symbols stay under partial structural coverage, declarations: true");
    for (status, placed) in [("supported", false), ("partial", false), ("partial", true)] {
        let mut facts = output();
        if !placed {
            facts["declarations"] = json!([]);
        }
        facts["analysis"][0]["results"][0]["status"] = json!(status);
        let next = normalize(&input(), &facts);
        let after = merge_provider(
            &PreviousFacts {
                entries: &before.entries,
                refs: &before.refs,
                providers: &before.providers,
            },
            &next,
            &HashSet::new(),
        );
        let symbols: Vec<(&str, Option<usize>)> = after
            .entries
            .iter()
            .map(|e| (e.symbol.id.as_str(), e.symbol.provider))
            .collect();
        assert_eq!(
            symbols,
            [
                ("a.ts#emoji", Some(0)),
                ("a.ts#f", Some(if placed { 1 } else { 0 }))
            ],
            "{status}, declarations: {placed}"
        );
    }
}

#[test]
fn it_merges_only_explicitly_covered_kinds_and_files() {
    let sources = [
        ("a.ts", "export function a() { a(); return a; }\n"),
        ("b.ts", "export function b() { b(); }\n"),
    ];
    let mut snapshot = InputData::of(&[FileLanguage::Typescript], &sources);
    for file in &mut snapshot.files {
        file.lines = 2;
    }
    let before = syntax_facts("only covered kinds and files are replaced");
    let triples = |refs: &[Reference]| -> Vec<(String, String, String)> {
        refs.iter()
            .map(|r| (r.from.clone(), r.kind.to_string(), r.resolution.to_string()))
            .collect()
    };
    let triple =
        |from: &str, kind: &str| (from.to_string(), kind.to_string(), "heuristic".to_string());
    assert_eq!(
        triples(&before.refs),
        [
            triple("a.ts#a", "call"),
            triple("a.ts#a", "read"),
            triple("b.ts#b", "call")
        ]
    );
    let mut facts = json!({
        "provider": "semantic",
        "version": "2",
        "tool": "semantic@2",
        "configuration": "calls",
        "sourceHashes": { "a.ts": snapshot.files[0].hash, "b.ts": snapshot.files[1].hash },
        "declarations": [],
        "relationships": [],
        "analysis": [{
            "provider": "semantic",
            "files": ["a.ts", "b.ts"],
            "capabilities": { "call": "supported" },
            "results": [{
                "capabilities": ["call"],
                "status": "partial",
                "analyzedFiles": ["a.ts"],
                "limitations": ["Other files were not analyzed."],
            }],
        }],
    });
    let merged = |input: &InputData, facts: &Value| {
        let next = normalize(input, facts);
        merge_provider(
            &PreviousFacts {
                entries: &before.entries,
                refs: &before.refs,
                providers: &before.providers,
            },
            &next,
            &HashSet::new(),
        )
    };
    let mut with_symbols = snapshot.clone();
    with_symbols.symbols = before.entries.iter().map(|e| e.symbol.clone()).collect();
    let after = merged(&with_symbols, &facts);
    assert_eq!(after.entries, before.entries);
    assert_eq!(
        triples(&after.refs),
        [triple("a.ts#a", "read"), triple("b.ts#b", "call")]
    );
    for status in ["unsupported", "failed"] {
        facts["analysis"][0]["results"][0]["status"] = json!(status);
        assert_eq!(merged(&snapshot, &facts).refs, before.refs, "{status}");
    }
    // A stale empty result cannot erase a previously checked call either.
    facts["analysis"][0]["results"][0]["status"] = json!("supported");
    facts["sourceHashes"] = json!({ "a.ts": "stale", "b.ts": snapshot.files[1].hash });
    assert_eq!(merged(&snapshot, &facts).refs, before.refs);
}

fn with_calls(facts: &mut Value) {
    facts["analysis"][0]["capabilities"]["call"] = json!("supported");
    facts["analysis"][0]["results"][0]["capabilities"]
        .as_array_mut()
        .unwrap()
        .push(json!("call"));
}

#[test]
fn it_diagnoses_unknown_relationship_kinds_without_manufacturing_calls_or_erasing_hints() {
    let mut facts = output();
    facts["relationships"] = json!([{
        "from": "f",
        "to": "f",
        "file": "a.ts",
        "kind": "reference",
        "resolution": "precise",
        "evidence": { "start": [0, 29], "end": [0, 30], "encoding": "utf16" },
    }]);
    with_calls(&mut facts);
    let result = normalize(&input(), &facts);
    assert!(result.refs.is_empty());
    assert!(diagnostics(&result).contains(
        &"f: unknown relationship kind, endpoint or invalid source evidence".to_string()
    ));
    assert!(analyzed(&result).is_empty());
}

#[test]
fn it_keeps_one_reference_per_from_to_kind_and_site() {
    let mut facts = output();
    let call = |start: i64| {
        json!({
            "from": "f",
            "to": "f",
            "file": "a.ts",
            "kind": "call",
            "resolution": "precise",
            "evidence": { "start": [0, start], "end": [0, 43], "encoding": "utf16" },
        })
    };
    facts["relationships"] = json!([call(42), call(41), call(42)]);
    with_calls(&mut facts);
    let merged = merge(&[], &[], &normalize(&input(), &facts));
    let refs: Vec<Value> = merged
        .refs
        .iter()
        .map(|r| json!([r.from, r.to, r.kind, r.site]))
        .collect();
    assert_eq!(
        json!(refs),
        json!([
            ["a.ts#f", "a.ts#f", "call", { "startLine": 1, "startCol": 43, "endLine": 1, "endCol": 43 }],
            ["a.ts#f", "a.ts#f", "call", { "startLine": 1, "startCol": 42, "endLine": 1, "endCol": 43 }],
        ])
    );
}

#[test]
fn it_maps_duplicate_identities_and_explicit_parents_to_stable_source_ordered_canonical_ids() {
    let text = "class A {\n m() {}\n m() {}\n}\n";
    let mut snapshot = input();
    snapshot.sources[0].text = text.to_string();
    let mut facts = output();
    facts["sourceHashes"] = json!({ "a.ts": hash_text(text) });
    let method = |identity: &str, row: i64| {
        json!({
            "identity": identity,
            "file": "a.ts",
            "name": "m",
            "path": "A.m",
            "kind": "method",
            "parent": "A",
            "declaration": { "start": [row, 1], "end": [row, 7], "encoding": "utf16" },
        })
    };
    facts["declarations"] = json!([
        method("later", 2),
        {
            "identity": "A",
            "file": "a.ts",
            "name": "A",
            "kind": "class",
            "declaration": { "start": [0, 0], "end": [3, 1], "encoding": "utf16" },
        },
        method("earlier", 1),
    ]);
    let result = normalize(&snapshot, &facts);
    let identities: Vec<(&str, &str)> = result
        .identities
        .iter()
        .map(|(identity, id)| (identity.as_str(), id.as_str()))
        .collect();
    assert_eq!(
        identities,
        [
            ("A", "a.ts#A"),
            ("earlier", "a.ts#A.m"),
            ("later", "a.ts#A.m~2")
        ]
    );
    let parents: Vec<(&str, Option<&str>)> = result
        .entries
        .iter()
        .map(|e| (e.symbol.id.as_str(), e.symbol.parent.as_deref()))
        .collect();
    assert_eq!(
        parents,
        [
            ("a.ts#A", None),
            ("a.ts#A.m", Some("a.ts#A")),
            ("a.ts#A.m~2", Some("a.ts#A"))
        ]
    );

    // the same identity twice is the provider's error
    facts["declarations"] = json!([method("same", 1), method("same", 2)]);
    let facts = ProviderOutput::deserialize(&facts).unwrap();
    let error = snapshot
        .run(|input| normalize_provider(input, &facts))
        .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("duplicate provider declaration identity"),
        "{error}"
    );
}

#[test]
fn a_provider_that_covers_declarations_but_not_nesting_cannot_remove_an_existing_parent() {
    let text = "class A { m() {} }\n";
    let mut snapshot = input();
    snapshot.sources[0].text = text.to_string();
    let mut facts = output();
    facts["sourceHashes"] = json!({ "a.ts": hash_text(text) });
    facts["analysis"][0]["capabilities"]["nesting"] = json!("supported");
    facts["analysis"][0]["results"][0]["capabilities"] =
        json!(["symbols", "declarationRanges", "nesting"]);
    facts["declarations"] = json!([
        {
            "identity": "A",
            "file": "a.ts",
            "name": "A",
            "kind": "class",
            "declaration": { "start": [0, 0], "end": [0, 18], "encoding": "utf16" },
        },
        {
            "identity": "m",
            "file": "a.ts",
            "name": "m",
            "path": "A.m",
            "kind": "method",
            "parent": "A",
            "declaration": { "start": [0, 10], "end": [0, 16], "encoding": "utf16" },
        },
    ]);
    let before = normalize(&snapshot, &facts);
    assert_eq!(before.entries[1].symbol.parent.as_deref(), Some("a.ts#A"));
    facts["analysis"][0]["capabilities"]
        .as_object_mut()
        .unwrap()
        .shift_remove("nesting");
    facts["analysis"][0]["results"][0]["capabilities"] = json!(["symbols", "declarationRanges"]);
    facts["declarations"][1]
        .as_object_mut()
        .unwrap()
        .shift_remove("parent");
    let after = merge(&before.entries, &before.refs, &normalize(&snapshot, &facts));
    assert_eq!(after.entries[1].symbol.parent.as_deref(), Some("a.ts#A"));
}

// ─── sourceLines, the registry ──────────────────────────────────────────────────────────────────

#[test]
fn source_lines_splits_a_source_on_first_use_and_fails_as_typescript_does_for_an_unknown_path() {
    let sources = [ProviderSource {
        path: "a.ts".to_string(),
        language: FileLanguage::Typescript,
        text: "one\r\ntwo\n".to_string(),
    }];
    let lines = source_lines(&sources);
    assert_eq!(&*lines.get("a.ts").unwrap(), ["one", "two", ""]);
    assert_eq!(&*lines.get("a.ts").unwrap(), ["one", "two", ""]);
    assert_eq!(
        lines.get("b.ts").unwrap_err().to_string(),
        "Cannot read properties of undefined (reading 'split')"
    );
}

struct Fake(&'static str, ProviderMode);

impl ConfigurationReader for Fake {}

impl IndexProvider for Fake {
    fn mode(&self) -> ProviderMode {
        self.1
    }
    fn id(&self) -> &str {
        self.0
    }
    fn languages(&self) -> &[FileLanguage] {
        &[FileLanguage::Typescript]
    }
    fn capabilities(&self) -> AnalysisCapabilities {
        AnalysisCapabilities::new()
    }
    fn analyze(&self, _input: &ProviderInput<'_>) -> Result<ProviderOutput, Error> {
        Err(Error::new("not analyzed"))
    }
}

#[test]
fn a_registered_provider_replaces_the_one_with_its_id_and_keeps_its_place() {
    let ids = || -> Vec<(String, ProviderMode)> {
        index_providers()
            .iter()
            .filter(|p| p.id().starts_with("registry-test-"))
            .map(|p| (p.id().to_string(), p.mode()))
            .collect()
    };
    register_provider(Arc::new(Fake("registry-test-a", ProviderMode::Semantic)));
    register_provider(Arc::new(Fake("registry-test-b", ProviderMode::Semantic)));
    register_provider(Arc::new(Fake("registry-test-a", ProviderMode::Syntax)));
    assert_eq!(
        ids(),
        [
            ("registry-test-a".to_string(), ProviderMode::Syntax),
            ("registry-test-b".to_string(), ProviderMode::Semantic)
        ]
    );
    assert!(unregister_provider("registry-test-a"));
    assert!(!unregister_provider("registry-test-a"));
    assert_eq!(
        ids(),
        [("registry-test-b".to_string(), ProviderMode::Semantic)]
    );
    assert!(unregister_provider("registry-test-b"));
}
