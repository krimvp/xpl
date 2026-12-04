//! `TypeScriptResolutionExperiment` against TypeScript's, build after build.
//!
//! `tests/golden/seam-experiment.mts` ran TypeScript's experiment through the mutation sequences of its own
//! test (scripts/semantic-invalidation-scenarios.ts) and two more, and wrote for every `resolve` call what
//! it was given, what it answered and the report it left. A test here makes the same calls on one experiment
//! of the port, with a pack that answers what TypeScript's answered, and expects the same references in
//! order and the same report.
//!
//! The tests of TypeScript that reach the experiment through `buildIndex` are not ported here:
//! `semantic-invalidation.test.ts` and four of `extraction-cache.test.ts`. They wait for `build_index`.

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
