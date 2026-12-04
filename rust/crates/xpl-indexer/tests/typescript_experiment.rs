//! `TypeScriptResolutionExperiment` against TypeScript's, build after build.
//!
//! `tests/golden/seam-experiment.mts` ran TypeScript's experiment through the mutation sequences of its own
//! test (scripts/semantic-invalidation-scenarios.ts) and two more, and wrote for every `resolve` call what
//! it was given, what it answered and the report it left. A test here makes the same calls on one experiment
//! of the port, with a pack that answers what TypeScript's answered, and expects the same references in
//! order and the same report.
//!
//! The second part is the port of `semantic-invalidation.test.ts`, which reaches the experiment through
//! `build_index`. Its mutation sequences are `mutationScenarios` of scripts/semantic-invalidation-scenarios.ts,
//! written to `tests/golden/mutation-scenarios.json` by `regenerate.sh --seam`. The tests of
//! `extraction-cache.test.ts` that use the experiment are in tests/extraction_cache.rs.

mod common;

use std::collections::HashMap;

use common::{assert_same_list, expected, on_big_stack, seam_resolver_input, to_json};
use serde::Deserialize;
use serde_json::{json, Value};
use xpl_core::FilePath;
use xpl_indexer::languages::TYPESCRIPT_PACK;
use xpl_indexer::providers::ProviderSource;
use xpl_indexer::repo::SourceRepoView;
use xpl_indexer::resolve::heuristic::ResolverInput;
use xpl_indexer::resolve::typescript_experiment::TypeScriptResolutionExperiment;
use xpl_indexer::symbols::SymbolLookup;
use xpl_indexer::LanguagePack;

/// Make the calls of one sequence, in order, on one experiment. Returns the fallbacks TypeScript reported.
fn replay(name: &str, calls: &[Value], compare_reports: bool) -> Vec<String> {
    let mut experiment = TypeScriptResolutionExperiment::new();
    let mut fallbacks = Vec::new();
    for (at, call) in calls.iter().enumerate() {
        let what = format!("{name}, build {}", at + 1);
        let reads: Vec<(String, Option<String>)> = Vec::deserialize(&call["reads"]).expect("reads");
        let texts: HashMap<String, Option<String>> = reads.into_iter().collect();
        let pack_reads: Vec<String> = Vec::deserialize(&call["packReads"]).expect("packReads");
        let (files, entries) = seam_resolver_input(call, &call["resolver"][0], &pack_reads);
        let repo_files: Vec<FilePath> = Vec::deserialize(&call["repoFiles"]).expect("repoFiles");
        let repo = SourceRepoView::new(
            call["root"].as_str().expect("root"),
            &repo_files,
            Some(Box::new(|path| texts.get(path).cloned().flatten())),
        );
        let sources: Vec<ProviderSource> = Vec::deserialize(&call["sources"]).expect("sources");
        let identities: HashMap<String, String> =
            HashMap::deserialize(&call["identities"]).expect("identities");
        let refs = experiment
            .resolve(
                &ResolverInput {
                    files: &files,
                    resolve_files: None,
                    entries: &entries,
                    lookup: &SymbolLookup::new(&entries),
                    repo: &repo,
                    on_name_match: None,
                },
                &sources,
                &identities,
            )
            .unwrap_or_else(|error| panic!("{what}: {error}"));
        assert_same_list(
            &format!("{what}: references"),
            &to_json(&refs),
            &call["out"],
        );
        if compare_reports {
            let report = &experiment.report;
            let ours = json!({
                "resolvedFiles": report.resolved_files,
                "reusedFiles": report.reused_files,
                "fallback": report.fallback,
                "dependencyEdges": report.dependency_edges,
            });
            assert_eq!(ours, call["report"], "{what}: the report");
        }
        fallbacks.push(
            call["report"]["fallback"]
                .as_str()
                .expect("fallback")
                .to_string(),
        );
    }
    fallbacks
}

#[test]
fn every_recorded_sequence_of_builds_gives_what_typescript_gives() {
    // The experiment asks the TypeScript pack which languages are its own. Until that pack is ported it has
    // none, so the port takes every source for configuration: its references are right and its report is not.
    let compare_reports = !TYPESCRIPT_PACK.languages().is_empty();
    if !compare_reports {
        eprintln!(
            "the TypeScript pack is not ported: the reports of the experiment are not compared"
        );
    }
    let (sequences, calls, fallbacks) = on_big_stack(move || {
        let recordings = expected("seam-experiment.json");
        let recordings = recordings.as_object().expect("sequences by name");
        let mut fallbacks = Vec::new();
        for (name, calls) in recordings {
            let calls = calls.as_array().expect("calls");
            fallbacks.extend(replay(name, calls, compare_reports));
        }
        (recordings.len(), fallbacks.len(), fallbacks)
    });
    println!("{sequences} sequences, {calls} calls: equal to TypeScript");
    // a recording that lost its builds must not pass: every fallback the experiment has is in it
    for fallback in [
        "initial build",
        "",
        "repository changed",
        "file discovery changed",
        "configuration changed",
        "unsupported heuristic pack",
        "extraction identity unavailable",
    ] {
        assert!(
            fallbacks.iter().any(|f| f == fallback),
            "no build of the recording reports the fallback {fallback:?}"
        );
    }
}

// ─── semantic-invalidation.test.ts: whole builds ───

/// `buildIndex({ root, precise: "off", experimentalResolution })`, or a clean build without the cache.
fn build_experiment(
    root: &str,
    experiment: Option<&mut TypeScriptResolutionExperiment>,
    cache: bool,
) -> xpl_indexer::build::BuildIndexResult {
    xpl_indexer::build::build_index(xpl_indexer::build::BuildIndexOptions {
        precise: Some("off"),
        cache,
        experimental_resolution: experiment,
        ..xpl_indexer::build::BuildIndexOptions::new(root)
    })
    .expect("the build succeeds")
}

fn index_json(built: &xpl_indexer::build::BuildIndexResult) -> String {
    serde_json::to_string(&built.index).unwrap()
}

fn calls_from(index: &xpl_core::SymbolIndex, from: &str) -> Vec<String> {
    index
        .refs
        .iter()
        .filter(|r| r.kind.as_str() == "call" && r.from == from)
        .map(|r| r.to.clone())
        .collect()
}

/// `mutate(root, files)`: write each file, or remove it where the text is null.
fn mutate(root: &str, files: &Value) {
    for (path, text) in files.as_object().into_iter().flatten() {
        let target = std::path::Path::new(root).join(path);
        match text.as_str() {
            None => {
                let _ = std::fs::remove_file(&target);
            }
            Some(text) => {
                std::fs::create_dir_all(target.parent().unwrap()).unwrap();
                std::fs::write(&target, text).unwrap();
            }
        }
    }
}

/// `runMutationSequence(makeDir(), scenario)` for the scenario `name`.
fn run_mutation_sequence(name: &str) {
    let scenarios = common::expected("mutation-scenarios.json");
    let scenario = scenarios
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["name"] == name)
        .unwrap_or_else(|| panic!("no scenario {name}"));
    let dir = common::empty_dir();
    let root = dir.path();
    mutate(root, &scenario["files"]);
    if scenario["git"] == true {
        common::git(root, &["init", "-q"]);
    }
    let mut experiment = TypeScriptResolutionExperiment::new();
    for mutation in scenario["mutations"].as_array().unwrap() {
        let step = format!("{name}/{}", mutation["name"].as_str().unwrap());
        mutate(root, &mutation["files"]);
        let incremental = build_experiment(root, Some(&mut experiment), true);
        let clean = build_experiment(root, None, false);
        assert_eq!(
            index_json(&incremental),
            index_json(&clean),
            "{step}: whole index"
        );
        assert_eq!(incremental.warnings, clean.warnings, "{step}: warnings");
        for (from, targets) in mutation["calls"].as_object().unwrap() {
            let targets: Vec<String> = serde_json::from_value(targets.clone()).unwrap();
            assert_eq!(
                calls_from(&incremental.index, from),
                targets,
                "{step}: {from}"
            );
        }
        if let Some(fallback) = mutation["fallback"].as_str() {
            assert_eq!(experiment.report.fallback, fallback, "{step}: fallback");
        }
    }
}

#[test]
fn matches_every_whole_clean_index_through_declarations_and_reexports_mutations() {
    run_mutation_sequence("declarations-and-reexports");
}

#[test]
fn matches_every_whole_clean_index_through_types_and_inheritance_mutations() {
    run_mutation_sequence("types-and-inheritance");
}

#[test]
fn matches_every_whole_clean_index_through_configuration_mutations() {
    run_mutation_sequence("configuration");
}

#[test]
fn matches_every_whole_clean_index_through_discovery_and_absent_targets_mutations() {
    run_mutation_sequence("discovery-and-absent-targets");
}

#[test]
fn matches_every_whole_clean_index_through_name_candidates_without_import_edges_mutations() {
    run_mutation_sequence("name-candidates-without-import-edges");
}

#[test]
fn matches_every_whole_clean_index_through_unknown_coverage_and_diagnostics_mutations() {
    run_mutation_sequence("unknown-coverage-and-diagnostics");
}

#[test]
fn reuses_unchanged_typescript_references_and_invalidates_an_unchanged_caller_after_declaration_removal(
) {
    let dir = common::make_dir(&[
        ("lib/a.ts", "export function run() {}"),
        (
            "app/caller.ts",
            "import { run } from \"../lib/a\"; export function caller() { run(); }",
        ),
        ("isolated/a.ts", "export function isolated() {}"),
    ]);
    let root = dir.path();
    let mut experiment = TypeScriptResolutionExperiment::new();
    let calls = |index: &xpl_core::SymbolIndex| -> Vec<String> {
        index
            .refs
            .iter()
            .filter(|r| r.kind.as_str() == "call")
            .map(|r| r.to.clone())
            .collect()
    };
    let first = build_experiment(root, Some(&mut experiment), true);
    assert_eq!(calls(&first.index), ["lib/a.ts#run"]);
    let warm = build_experiment(root, Some(&mut experiment), true);
    assert_eq!(
        experiment.report.reused_files,
        ["app/caller.ts", "isolated/a.ts", "lib/a.ts"]
    );
    assert_eq!(index_json(&warm), index_json(&first));
    common::write_files(root, &[("lib/a.ts", "export function removed() {}")]);
    let changed = build_experiment(root, Some(&mut experiment), true);
    assert_eq!(
        experiment.report.resolved_files,
        ["app/caller.ts", "lib/a.ts"]
    );
    assert_eq!(experiment.report.reused_files, ["isolated/a.ts"]);
    assert_eq!(calls(&changed.index), Vec::<String>::new());
    let clean = build_experiment(root, None, false);
    assert_eq!(index_json(&changed), index_json(&clean));
    assert_eq!(changed.warnings, clean.warnings);
}

/// `it.each(["disabled", "directory alias"])("uses full resolution when extraction identity is %s")`.
fn uses_full_resolution_when_extraction_identity_is(mode: &str) {
    let dir = common::make_repo(
        &[
            ("a.ts", "export function run() { run(); }"),
            ("shared/source.ts", "export const source = 1;"),
        ],
        true,
    );
    let root = dir.path();
    let mut experiment = TypeScriptResolutionExperiment::new();
    build_experiment(root, Some(&mut experiment), true);
    build_experiment(root, Some(&mut experiment), true);
    assert_eq!(experiment.report.resolved_files, Vec::<String>::new());
    if mode == "directory alias" {
        // Point the cache parent at a source directory. No semantic identity may survive the bypass.
        let cache = dir.join(".explainer/cache");
        std::fs::remove_dir_all(&cache).unwrap();
        std::os::unix::fs::symlink(dir.join("shared"), &cache).unwrap();
    }
    let fresh = build_experiment(root, Some(&mut experiment), mode != "disabled");
    assert_eq!(
        experiment.report.fallback,
        "extraction identity unavailable"
    );
    assert_eq!(experiment.report.reused_files, Vec::<String>::new());
    let clean = build_experiment(root, None, false);
    assert_eq!(index_json(&fresh), index_json(&clean));
    assert_eq!(fresh.warnings, clean.warnings);
}

#[test]
fn uses_full_resolution_when_extraction_identity_is_disabled() {
    uses_full_resolution_when_extraction_identity_is("disabled");
}

#[test]
fn uses_full_resolution_when_extraction_identity_is_directory_alias() {
    uses_full_resolution_when_extraction_identity_is("directory alias");
}
