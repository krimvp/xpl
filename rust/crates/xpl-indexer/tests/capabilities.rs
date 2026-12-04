//! Port of `packages/indexer/test/capabilities.test.ts`.
//!
//! `build_index` owns support and observed coverage; an empty result must not imply unsupported analysis.

mod common;

use std::sync::Arc;

use common::{assert_match, index_files, make_dir, provider_facts, to_json, TestProvider};
use serde_json::{json, Value};
use xpl_core::{describe_analysis, AnalysisCapabilities, Error, FileLanguage, SymbolIndex};
use xpl_indexer::build::BuildIndexOptions;
use xpl_indexer::providers::{IndexProvider, ProviderOutput};

fn capabilities(value: Value) -> AnalysisCapabilities {
    serde_json::from_value(value).expect("capabilities")
}

/// A provider of `languages` with these capabilities whose `analyze` is `analyze`.
fn provider(
    id: &str,
    languages: &[FileLanguage],
    caps: Value,
    analyze: impl Fn(
            &xpl_indexer::providers::ProviderInput<'_>,
            &str,
            &AnalysisCapabilities,
        ) -> Result<ProviderOutput, Error>
        + Send
        + Sync
        + 'static,
) -> Arc<dyn IndexProvider> {
    let caps = capabilities(caps);
    let (own_id, own_caps) = (id.to_string(), caps.clone());
    let mut provider = TestProvider::new(id, languages, move |input| {
        analyze(input, &own_id, &own_caps)
    });
    provider.capabilities = caps;
    Arc::new(provider)
}

/// A provider whose output is `providerFacts(input, result, this)`.
fn facts_provider(id: &str, caps: Value, result: Value) -> Arc<dyn IndexProvider> {
    provider(
        id,
        &[FileLanguage::Typescript],
        caps,
        move |input, id, caps| provider_facts(input, result.clone(), id, Some(caps)),
    )
}

/// `buildIndex({ root: makeDir(files), precise, providers })`: the index and warnings, or the error.
fn build(
    files: &[(&str, &str)],
    precise: &str,
    providers: Vec<Arc<dyn IndexProvider>>,
) -> Result<(SymbolIndex, Vec<String>), Error> {
    let dir = make_dir(files);
    common::try_index_dir(dir.path(), |options| BuildIndexOptions {
        precise: Some(precise),
        providers: Some(providers),
        ..options
    })
}

fn analysis(index: &SymbolIndex, provider: &str) -> Value {
    to_json(&index.analysis)
        .as_array()
        .expect("analysis")
        .iter()
        .find(|r| r["provider"] == provider)
        .cloned()
        .unwrap_or(Value::Null)
}

/// The result of a report that covers `capability`.
fn result_for(report: &Value, capability: &str) -> Value {
    report["results"]
        .as_array()
        .expect("results")
        .iter()
        .find(|r| {
            r["capabilities"]
                .as_array()
                .unwrap()
                .contains(&json!(capability))
        })
        .cloned()
        .unwrap_or(Value::Null)
}

fn kinds_and_resolutions(index: &SymbolIndex) -> Vec<(String, String)> {
    index
        .refs
        .iter()
        .map(|r| {
            (
                r.kind.as_str().to_string(),
                r.resolution.as_str().to_string(),
            )
        })
        .collect()
}

fn language(index: &SymbolIndex, language: &str) -> Value {
    to_json(&index.languages)[language].clone()
}

#[test]
fn reports_file_anchors_config_structure_and_language_relationships_independently_even_when_empty()
{
    let index = index_files(&[
        ("notes.txt", "ordinary text\n"),
        ("empty.json", "{}\n"),
        ("empty.py", "# no symbols or references\n"),
        ("types.go", "package p\ntype Item struct {}\n"),
    ]);
    assert!(index.refs.is_empty());
    assert_match(
        &analysis(&index, "files"),
        json!({
            "capabilities": { "fileAnchors": "supported" },
            "results": [{
                "capabilities": ["fileAnchors"],
                "status": "supported",
                "analyzedFiles": ["empty.json", "empty.py", "notes.txt", "types.go"],
            }],
        }),
    );
    let json_report = analysis(&index, "json");
    assert_eq!(
        json_report["capabilities"],
        json!({ "symbols": "supported", "declarationRanges": "supported", "nesting": "supported" })
    );
    assert!(json_report["results"].as_array().unwrap().contains(&json!({
        "capabilities": ["call", "import", "extends", "implements", "type-ref", "read", "write"],
        "status": "unsupported",
        "analyzedFiles": [],
        "limitations": ["No references are found in these files."],
    })));
    let python = analysis(&index, "python");
    assert_eq!(python["capabilities"]["call"], json!("partial"));
    assert!(python["capabilities"].get("implements").is_none());
    assert_match(
        &result_for(&python, "call"),
        json!({ "status": "partial", "analyzedFiles": ["empty.py"] }),
    );
    assert_eq!(
        analysis(&index, "go")["capabilities"]["declarationRanges"],
        json!("partial")
    );
}

#[test]
fn reports_partial_described_file_coverage_and_preserves_relationship_kinds_a_tool_cannot_analyze()
{
    let resolver = facts_provider(
        "calls-only",
        json!({ "call": "supported" }),
        json!({ "tool": "calls-only@1", "refs": [], "describedFiles": ["a.ts"] }),
    );
    let (index, _) = build(
        &[
            ("a.ts", "import './b';\nexport function a() {}\n"),
            ("b.ts", "export const b = 1;\n"),
        ],
        "auto",
        vec![resolver],
    )
    .unwrap();
    assert_match(
        &result_for(&analysis(&index, "calls-only"), "call"),
        json!({ "status": "partial", "analyzedFiles": ["a.ts"] }),
    );
    assert_eq!(
        kinds_and_resolutions(&index),
        [("import".to_string(), "heuristic".to_string())]
    );
}

const TWO_FUNCTIONS: &str = "export function a() {}\nexport function b() { a(); }\n";
const ALL_FAILED: &str = "precise provider \"calls-only\" failed: all advertised relationship kinds failed or were unsupported";

fn wholly_failed(precise: &str) {
    let resolver = facts_provider(
        "calls-only",
        json!({ "call": "supported" }),
        json!({
            "tool": "calls-only@1",
            "refs": [],
            "describedFiles": ["a.ts"],
            "coverage": {
                "call": { "status": "failed", "analyzedFiles": [], "limitations": ["Call analysis failed."] },
            },
        }),
    );
    let files = [("a.ts", TWO_FUNCTIONS)];
    if precise == "require" {
        let error = build(&files, precise, vec![resolver]).unwrap_err();
        assert!(error.message.contains(ALL_FAILED), "{}", error.message);
        return;
    }
    let (index, warnings) = build(&files, precise, vec![resolver]).unwrap();
    assert_eq!(
        kinds_and_resolutions(&index),
        [("call".to_string(), "heuristic".to_string())]
    );
    let typescript = language(&index, "typescript");
    assert_eq!(typescript["refs"], json!("heuristic"));
    assert!(typescript["tool"]
        .as_str()
        .unwrap()
        .starts_with("xpl-heuristic@"));
    assert_eq!(
        warnings,
        ["precise provider \"calls-only\" failed (all advertised relationship kinds failed or were unsupported); using heuristic references for typescript"]
    );
    assert_match(
        &result_for(&analysis(&index, "calls-only"), "call"),
        json!({
            "status": "failed",
            "analyzedFiles": [],
            "limitations": ["Call analysis failed.", "Files outside this analysis keep heuristic hints."],
        }),
    );
}

#[test]
fn treats_a_wholly_failed_precise_attempt_as_failure_in_auto_mode() {
    wholly_failed("auto");
}

#[test]
fn treats_a_wholly_failed_precise_attempt_as_failure_in_require_mode() {
    wholly_failed("require");
}

#[test]
fn keeps_unsupported_kinds_separate_from_an_explicitly_analyzed_empty_result_and_tool_failure() {
    let resolver = facts_provider(
        "calls-only",
        json!({ "call": "supported" }),
        json!({
            "tool": "calls-only@1",
            "refs": [],
            "describedFiles": ["a.ts"],
            "coverage": { "call": { "status": "supported", "analyzedFiles": ["a.ts"], "limitations": [] } },
        }),
    );
    let files = [("a.ts", "export const a = 1;\n")];
    let (index, _) = build(&files, "auto", vec![resolver]).unwrap();
    let report = analysis(&index, "calls-only");
    assert_eq!(report["capabilities"], json!({ "call": "supported" }));
    assert_eq!(
        result_for(&report, "call"),
        json!({
            "capabilities": ["call"],
            "status": "supported",
            "resolution": "precise",
            "analyzedFiles": ["a.ts"],
            "limitations": [],
        })
    );
    assert_match(
        &result_for(&report, "import"),
        json!({ "status": "unsupported", "analyzedFiles": [] }),
    );
    // `resolver.analyze = async () => { throw new Error("tool unavailable"); }`
    let throwing = provider(
        "calls-only",
        &[FileLanguage::Typescript],
        json!({ "call": "supported" }),
        |_, _, _| Err(Error::new("tool unavailable")),
    );
    let (failed, _) = build(&files, "auto", vec![throwing]).unwrap();
    let report = analysis(&failed, "calls-only");
    assert_eq!(report["diagnostics"], json!(["tool unavailable"]));
    assert_match(
        &result_for(&report, "call"),
        json!({ "status": "failed", "analyzedFiles": [] }),
    );
}

fn truncated_key_structure(format: &str, source: &str) {
    let shallow = match format {
        "json" => "{\"a\":1}",
        "yaml" => "a: 1",
        _ => "a = 1",
    };
    let deep = format!("deep.{format}");
    let index = index_files(&[
        (deep.as_str(), source),
        (&format!("shallow.{format}"), shallow),
    ]);
    let report = analysis(&index, format);
    assert_eq!(
        report["capabilities"],
        json!({ "symbols": "supported", "declarationRanges": "supported", "nesting": "supported" })
    );
    let symbols: Vec<&Value> = report["results"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|r| {
            r["capabilities"]
                .as_array()
                .unwrap()
                .contains(&json!("symbols"))
        })
        .collect();
    assert_eq!(
        json!(symbols),
        json!([
            {
                "capabilities": ["symbols", "declarationRanges", "nesting"],
                "status": "supported",
                "analyzedFiles": [format!("shallow.{format}")],
                "limitations": [],
            },
            {
                "capabilities": ["symbols", "declarationRanges", "nesting"],
                "status": "partial",
                "analyzedFiles": [deep],
                "limitations": ["Keys beyond depth 6 were not indexed."],
            },
        ])
    );
    assert_eq!(
        index.warnings,
        [format!(
            "deep.{format}: Keys beyond depth 6 were not indexed."
        )]
    );
    let paths: Vec<&str> = index
        .symbols
        .iter()
        .filter(|s| s.file == deep)
        .map(|s| s.path.as_str())
        .collect();
    if format == "toml" {
        assert_eq!(paths, ["a.b.c.d.e.f"]);
    } else {
        assert_eq!(
            paths,
            ["a", "a.b", "a.b.c", "a.b.c.d", "a.b.c.d.e", "a.b.c.d.e.f"]
        );
    }
}

#[test]
fn reports_truncated_json_key_structure_as_partial_only_in_the_affected_file() {
    truncated_key_structure(
        "json",
        "{\"a\":{\"b\":{\"c\":{\"d\":{\"e\":{\"f\":{\"g\":1}}}}}}}",
    );
}

#[test]
fn reports_truncated_yaml_key_structure_as_partial_only_in_the_affected_file() {
    truncated_key_structure(
        "yaml",
        "a:\n  b:\n    c:\n      d:\n        e:\n          f:\n            g: 1\n",
    );
}

#[test]
fn reports_truncated_toml_key_structure_as_partial_only_in_the_affected_file() {
    truncated_key_structure("toml", "[a.b.c.d.e.f]\ng = 1\n[a.b.c.d.e.f.g]\nh = 1\n");
}

fn unsupported_outcomes(analyzed_files: &[&str], failed_import: bool, precise: &str) {
    let caps = if failed_import {
        json!({ "call": "supported", "import": "supported" })
    } else {
        json!({ "call": "supported" })
    };
    let mut coverage = json!({
        "call": {
            "status": "unsupported",
            "analyzedFiles": analyzed_files,
            "limitations": ["Call analysis is unavailable for this project."],
        },
    });
    if failed_import {
        coverage["import"] = json!({
            "status": "failed",
            "analyzedFiles": [],
            "limitations": ["Import analysis failed."],
        });
    }
    let resolver = facts_provider(
        "calls-only",
        caps.clone(),
        json!({ "tool": "calls-only@1", "refs": [], "describedFiles": ["a.ts"], "coverage": coverage }),
    );
    let files = [("a.ts", TWO_FUNCTIONS)];
    if precise == "require" {
        let error = build(&files, precise, vec![resolver]).unwrap_err();
        assert!(error.message.contains(ALL_FAILED), "{}", error.message);
        return;
    }
    let (index, warnings) = build(&files, precise, vec![resolver]).unwrap();
    assert_eq!(
        kinds_and_resolutions(&index),
        [("call".to_string(), "heuristic".to_string())]
    );
    let typescript = language(&index, "typescript");
    assert_eq!(typescript["refs"], json!("heuristic"));
    assert!(typescript["tool"]
        .as_str()
        .unwrap()
        .starts_with("xpl-heuristic@"));
    assert_eq!(
        warnings,
        ["precise provider \"calls-only\" failed (all advertised relationship kinds failed or were unsupported); using heuristic references for typescript"]
    );
    let report = analysis(&index, "calls-only");
    assert_eq!(report["capabilities"], caps);
    assert_match(
        &result_for(&report, "call"),
        json!({
            "status": "unsupported",
            "analyzedFiles": analyzed_files,
            "limitations": ["Call analysis is unavailable for this project."],
        }),
    );
    assert_eq!(
        result_for(&report, "import")["status"],
        json!(if failed_import {
            "failed"
        } else {
            "unsupported"
        })
    );
}

#[test]
fn preserves_unsupported_outcomes_and_rejects_unusable_precise_analysis_auto_no_files_no_failed_import(
) {
    unsupported_outcomes(&[], false, "auto");
}

#[test]
fn preserves_unsupported_outcomes_and_rejects_unusable_precise_analysis_require_no_files_no_failed_import(
) {
    unsupported_outcomes(&[], false, "require");
}

#[test]
fn preserves_unsupported_outcomes_and_rejects_unusable_precise_analysis_auto_a_ts_no_failed_import()
{
    unsupported_outcomes(&["a.ts"], false, "auto");
}

#[test]
fn preserves_unsupported_outcomes_and_rejects_unusable_precise_analysis_require_a_ts_no_failed_import(
) {
    unsupported_outcomes(&["a.ts"], false, "require");
}

#[test]
fn preserves_unsupported_outcomes_and_rejects_unusable_precise_analysis_auto_no_files_failed_import(
) {
    unsupported_outcomes(&[], true, "auto");
}

#[test]
fn preserves_unsupported_outcomes_and_rejects_unusable_precise_analysis_require_no_files_failed_import(
) {
    unsupported_outcomes(&[], true, "require");
}

fn nesting_safety_limit(format: &str) {
    let leaf = match format {
        "json" => "{\"lost\":1}",
        "yaml" => "{lost: 1}",
        _ => "{lost = 1}",
    };
    let nested = format!("{}{leaf}{}", "[".repeat(65), "]".repeat(65));
    let source = match format {
        "json" => format!("{{\"root\":{nested}}}"),
        "yaml" => format!("root: {nested}"),
        _ => format!("root = {nested}"),
    };
    let deep = format!("deep.{format}");
    let index = index_files(&[(deep.as_str(), source)]);
    assert_eq!(
        index
            .symbols
            .iter()
            .map(|s| s.path.as_str())
            .collect::<Vec<_>>(),
        ["root"]
    );
    assert_eq!(
        result_for(&analysis(&index, format), "symbols"),
        json!({
            "capabilities": ["symbols", "declarationRanges", "nesting"],
            "status": "partial",
            "analyzedFiles": [deep],
            "limitations": ["Structure beyond nesting depth 64 was not indexed."],
        })
    );
    assert_eq!(
        index.warnings,
        [format!(
            "deep.{format}: Structure beyond nesting depth 64 was not indexed."
        )]
    );
}

#[test]
fn reports_the_json_nesting_safety_limit_as_partial() {
    nesting_safety_limit("json");
}

#[test]
fn reports_the_yaml_nesting_safety_limit_as_partial() {
    nesting_safety_limit("yaml");
}

#[test]
fn reports_the_toml_nesting_safety_limit_as_partial() {
    nesting_safety_limit("toml");
}

/// A provider that returns its output object directly, as the object literals of these tests do.
fn literal_provider(
    id: &str,
    languages: &[FileLanguage],
    caps: Value,
    output: impl Fn(&xpl_indexer::providers::ProviderInput<'_>, &str, &AnalysisCapabilities) -> Value
        + Send
        + Sync
        + 'static,
) -> Arc<dyn IndexProvider> {
    provider(id, languages, caps, move |input, id, caps| {
        Ok(serde_json::from_value(output(input, id, caps)).expect("a provider output"))
    })
}

fn source_hashes(input: &xpl_indexer::providers::ProviderInput<'_>) -> Value {
    Value::Object(
        input
            .files
            .iter()
            .map(|f| (f.path.clone(), json!(f.hash)))
            .collect(),
    )
}

fn heuristic_analysis_remains_heuristic(precise: &str, empty: bool) {
    let syntax = literal_provider(
        "syntax-calls",
        &[FileLanguage::Typescript],
        json!({ "call": "partial" }),
        move |input, id, caps| {
            let relationships = if empty {
                json!([])
            } else {
                json!([{
                    "from": "a.ts#b",
                    "to": "a.ts#a",
                    "kind": "call",
                    "file": "a.ts",
                    "resolution": "heuristic",
                    "evidence": { "start": [1, 21], "end": [1, 24], "encoding": "utf16" },
                }])
            };
            json!({
                "provider": id,
                "version": "1",
                "configuration": "default",
                "tool": "syntax-calls@1",
                "sourceHashes": source_hashes(input),
                "declarations": [],
                "relationships": relationships,
                "analysis": [{
                    "provider": id,
                    "capabilities": caps,
                    "files": ["a.ts"],
                    "results": [{
                        "capabilities": ["call"],
                        "status": "partial",
                        "resolution": "heuristic",
                        "analyzedFiles": ["a.ts"],
                        "limitations": ["Syntax-only resolution."],
                    }],
                }],
            })
        },
    );
    let files = [("a.ts", TWO_FUNCTIONS)];
    if precise == "require" {
        let error = build(&files, precise, vec![syntax]).unwrap_err();
        assert!(
            error
                .message
                .contains("no usable precise relationship analysis")
                && error.message.contains("typescript"),
            "{}",
            error.message
        );
        return;
    }
    let (index, warnings) = build(&files, precise, vec![syntax]).unwrap();
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(language(&index, "typescript")["refs"], json!("heuristic"));
    let resolutions: Vec<&str> = index.refs.iter().map(|r| r.resolution.as_str()).collect();
    assert_eq!(resolutions, if empty { vec![] } else { vec!["heuristic"] });
}

#[test]
fn heuristic_provider_analysis_remains_heuristic_auto_not_empty() {
    heuristic_analysis_remains_heuristic("auto", false);
}

#[test]
fn heuristic_provider_analysis_remains_heuristic_require_not_empty() {
    heuristic_analysis_remains_heuristic("require", false);
}

#[test]
fn heuristic_provider_analysis_remains_heuristic_auto_empty() {
    heuristic_analysis_remains_heuristic("auto", true);
}

#[test]
fn heuristic_provider_analysis_remains_heuristic_require_empty() {
    heuristic_analysis_remains_heuristic("require", true);
}

#[test]
fn empty_precise_relationship_coverage_applies_only_to_its_analyzed_language() {
    let mixed = || {
        literal_provider(
            "mixed",
            &[FileLanguage::Typescript, FileLanguage::Python],
            json!({ "call": "partial", "symbols": "supported" }),
            |input, id, caps| {
                json!({
                    "provider": id,
                    "version": "1",
                    "configuration": "default",
                    "tool": "mixed@1",
                    "sourceHashes": source_hashes(input),
                    "declarations": [],
                    "relationships": [],
                    "analysis": [{
                        "provider": id,
                        "capabilities": caps,
                        "files": ["a.ts", "b.py"],
                        "results": [
                            {
                                "capabilities": ["call"],
                                "status": "partial",
                                "resolution": "precise",
                                "analyzedFiles": ["a.ts"],
                                "limitations": [],
                            },
                            {
                                "capabilities": ["symbols"],
                                "status": "supported",
                                "analyzedFiles": ["b.py"],
                                "limitations": [],
                            },
                        ],
                    }],
                })
            },
        )
    };
    let files = [("a.ts", "export const a = 1;\n"), ("b.py", "a = 1\n")];
    let (index, warnings) = build(&files, "auto", vec![mixed()]).unwrap();
    assert!(warnings.is_empty(), "{warnings:?}");
    assert!(index.refs.is_empty());
    assert_eq!(
        [
            language(&index, "typescript")["refs"].clone(),
            language(&index, "python")["refs"].clone()
        ],
        [json!("precise"), json!("heuristic")]
    );
    let error = build(&files, "require", vec![mixed()]).unwrap_err();
    assert!(
        error
            .message
            .contains("no usable precise relationship analysis")
            && error.message.contains("python"),
        "{}",
        error.message
    );
}

#[test]
fn reports_every_advertised_structural_capability_as_failed_when_its_provider_throws() {
    let artifact = provider(
        "declaration-artifact",
        &[FileLanguage::Typescript],
        json!({ "symbols": "supported", "declarationRanges": "partial", "nesting": "supported" }),
        |_, _, _| Err(Error::new("artifact unreadable")),
    );
    let (index, _) = build(
        &[("a.ts", "export function a() {}\n")],
        "auto",
        vec![artifact],
    )
    .unwrap();
    assert_eq!(
        index
            .symbols
            .iter()
            .map(|s| s.id.as_str())
            .collect::<Vec<_>>(),
        ["a.ts#a"]
    );
    assert_match(
        &analysis(&index, "declaration-artifact"),
        json!({
            "diagnostics": ["artifact unreadable"],
            "results": [{
                "capabilities": ["symbols", "declarationRanges", "nesting"],
                "status": "failed",
                "analyzedFiles": [],
            }],
        }),
    );
    assert!(describe_analysis(&index).details.contains(
        &"typescript (declaration-artifact): named symbols, full declaration ranges, nesting failed (0/1 files analyzed). Provider analysis failed; previous checked facts remain."
            .to_string()
    ));
}

fn later_empty_replacement(resolution: Option<&'static str>) {
    let coverage =
        json!({ "call": { "status": "supported", "analyzedFiles": ["a.ts"], "limitations": [] } });
    let later = {
        let coverage = coverage.clone();
        provider(
            "later",
            &[FileLanguage::Typescript],
            json!({ "call": "supported" }),
            move |input, id, caps| {
                let output = provider_facts(
                    input,
                    json!({ "tool": "later@1", "refs": [], "describedFiles": ["a.ts"], "coverage": coverage }),
                    id,
                    Some(caps),
                )?;
                let mut output = to_json(&output);
                let call = output["analysis"][0]["results"]
                    .as_array_mut()
                    .unwrap()
                    .iter_mut()
                    .find(|r| {
                        r["capabilities"]
                            .as_array()
                            .unwrap()
                            .contains(&json!("call"))
                    })
                    .unwrap();
                match resolution {
                    Some(resolution) => call["resolution"] = json!(resolution),
                    None => {
                        call.as_object_mut().unwrap().shift_remove("resolution");
                    }
                }
                Ok(serde_json::from_value(output).expect("a provider output"))
            },
        )
    };
    let earlier = || {
        facts_provider(
            "earlier",
            json!({ "call": "supported" }),
            json!({ "tool": "earlier@1", "refs": [], "describedFiles": ["a.ts"], "coverage": coverage }),
        )
    };
    let files = [("a.ts", "export const a = 1;\n")];
    let (precise, _) = build(&files, "require", vec![earlier()]).unwrap();
    assert_eq!(language(&precise, "typescript")["refs"], json!("precise"));
    let (replaced, _) = build(&files, "auto", vec![earlier(), later.clone()]).unwrap();
    assert_eq!(
        language(&replaced, "typescript")["refs"],
        json!("heuristic")
    );
    let error = build(&files, "require", vec![earlier(), later]).unwrap_err();
    assert!(
        error
            .message
            .contains("no usable precise relationship analysis")
            && error.message.contains("typescript"),
        "{}",
        error.message
    );
}

#[test]
fn a_later_empty_replacement_with_heuristic_resolution_cannot_inherit_earlier_precise_analysis() {
    later_empty_replacement(Some("heuristic"));
}

#[test]
fn a_later_empty_replacement_with_undefined_resolution_cannot_inherit_earlier_precise_analysis() {
    later_empty_replacement(None);
}
