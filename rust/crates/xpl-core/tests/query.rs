//! Port of `packages/core/test/query.test.ts`, and the comparison with V8 on `tests/golden/regexp.cases.json`
//! and with TypeScript's `query` on the real indexes (`tests/golden/<name>.source.json`).

mod common;

use common::*;
use serde_json::{json, Value};
use xpl_core::{
    guide_catalog, query, Explainer, FileLanguage, IndexModel, PrunedCounts, QueryGuide, QueryHit,
    QueryKind, QueryOptions, QueryResult, SourceScope, SymbolIndex, TextCache, TextOrigin,
};

fn guide() -> Value {
    json!({
        "schema": "code-explainer@0",
        "title": "How does retry work?",
        "repo": { "name": "jobs", "commit": "old" },
        "index": { "path": ".explainer/index-old.json", "commit": "old" },
        "scope": { "audience": "Queue maintainers" },
        "nodes": [],
        "edges": [],
        "concepts": [
            {
                "id": "concept:retry",
                "label": "Retry policy",
                "summary": "Requeue failed jobs",
                "anchors": [],
                "provenance": { "origin": "llm" },
            },
        ],
        "views": [
            {
                "id": "view:retry",
                "title": "Retry",
                "type": "graph",
                "scope": { "root": "repo", "depth": 3, "question": "When do jobs return to the queue?" },
                "include": [],
                "provenance": { "origin": "llm" },
            },
        ],
        "tours": [
            {
                "id": "tour:retry",
                "title": "Retry lifecycle",
                "summary": "Failures wait before requeue",
                "steps": [
                    {
                        "id": "retry-wait",
                        "view": "view:retry",
                        "focus": ["concept:retry"],
                        "note": "Wait with exponential backoff",
                    },
                ],
            },
        ],
    })
}

fn explainer(value: Value) -> Explainer {
    Explainer::from_value(value).expect("an object")
}

fn world() -> World {
    make_world(WorldDecl {
        files: vec![
            file("README.md")
                .language(FileLanguage::Text)
                .text("requeue"),
            file("config.yaml")
                .language(FileLanguage::Yaml)
                .text("requeue: true"),
            file("src/queue.ts").text("// 🐈\r\n  requeue(job); requeue(other);\r\n"),
            file("src/hidden.ts").text("hidden()"),
        ],
        symbols: vec![
            sym("src/queue.ts#requeue", 2, 2),
            sym("src/hidden.ts#hidden", 1, 1),
        ],
        ..Default::default()
    })
}

fn ask(w: &World, options: &QueryOptions<'_>) -> QueryResult {
    query(&w.model, &world_texts(w), options).expect("a result")
}

fn hits(result: &QueryResult) -> Value {
    serde_json::to_value(&result.hits).expect("JSON")
}

const SOURCE: &[QueryKind] = &[QueryKind::Source];

#[test]
fn counts_matching_lines_before_limiting_with_exact_columns_and_enclosing_symbol_offsets() {
    let w = world();
    let result = ask(
        &w,
        &QueryOptions {
            pattern: "requeue",
            kinds: Some(SOURCE),
            limit: Some(1),
            ..Default::default()
        },
    );
    assert_eq!(result.total, 3);
    assert_eq!(result.matched_files, 3);
    assert_eq!(
        hits(&result),
        json!([
            {
                "kind": "source",
                "file": "src/queue.ts",
                "line": 2,
                "range": { "startLine": 2, "endLine": 2, "startCol": 3, "endCol": 9 },
                "id": "sym:src/queue.ts#requeue",
                "offset": 0,
                "text": "requeue(job); requeue(other);",
            },
        ])
    );
    let page = ask(
        &w,
        &QueryOptions {
            pattern: "requeue",
            kinds: Some(SOURCE),
            limit: Some(1),
            offset: Some(1),
            ..Default::default()
        },
    );
    assert_eq!(page.total, 3);
    assert_eq!(
        hits(&page),
        json!([
            {
                "kind": "source",
                "file": "config.yaml",
                "line": 1,
                "range": { "startLine": 1, "endLine": 1, "startCol": 1, "endCol": 7 },
                "id": "file:config.yaml",
                "offset": 0,
                "text": "requeue: true",
            },
        ])
    );
    let error = query(
        &w.model,
        &world_texts(&w),
        &QueryOptions {
            pattern: "requeue",
            offset: Some(-1),
            ..Default::default()
        },
    )
    .expect_err("a negative offset");
    assert!(error
        .message
        .contains("the search offset must be a non-negative integer"));
    let all = ask(
        &w,
        &QueryOptions {
            pattern: "requeue",
            kinds: Some(SOURCE),
            limit: Some(0),
            ..Default::default()
        },
    );
    let files: Vec<&str> = all
        .hits
        .iter()
        .map(|h| match h {
            QueryHit::Source(hit) => hit.file.as_str(),
            _ => "",
        })
        .collect();
    assert_eq!(files, ["src/queue.ts", "config.yaml", "README.md"]);
}

#[test]
fn searches_only_supplied_indexed_text_and_reports_pruned_analysis_independently_from_no_matches() {
    let w = world();
    // prune.rs is not ported yet: this is the index `pruneIndex(w.index, { files: ["src/queue.ts"] })` returns
    let index = IndexModel::new(SymbolIndex {
        symbols: w
            .index
            .symbols
            .iter()
            .filter(|s| s.file == "src/queue.ts")
            .cloned()
            .collect(),
        pruned: Some(PrunedCounts {
            files: 4,
            symbols: 2,
            refs: 0,
        }),
        ..w.index.clone()
    });
    let only_queue = TextCache::new(|f| {
        if f == "src/queue.ts" {
            w.texts.get(f).cloned()
        } else {
            None
        }
    });
    let kinds = [QueryKind::Source, QueryKind::Symbol];
    let result = query(
        &index,
        &only_queue,
        &QueryOptions {
            pattern: "hidden",
            kinds: Some(&kinds),
            text_origin: Some(TextOrigin::Supplied),
            ..Default::default()
        },
    )
    .expect("a result");
    assert_eq!(hits(&result), json!([]));
    assert_eq!(result.scope.commit, "c1");
    assert_eq!(result.scope.text_origin, TextOrigin::Supplied);
    assert_eq!(
        result.scope.indexed_files,
        ["README.md", "config.yaml", "src/hidden.ts", "src/queue.ts"]
    );
    assert_eq!(result.scope.searched_files, ["src/queue.ts"]);
    assert_eq!(
        result.scope.unavailable_files,
        ["src/hidden.ts", "config.yaml", "README.md"]
    );
    assert_eq!(
        (result.scope.symbols.retained, result.scope.symbols.total),
        (1, 2)
    );
    assert!(result.scope.analysis.is_none());
    let nothing = TextCache::new(|_| None);
    let unread = query(
        &index,
        &nothing,
        &QueryOptions {
            pattern: "requeue",
            kinds: Some(SOURCE),
            ..Default::default()
        },
    )
    .expect("a result");
    assert!(unread.scope.searched_files.is_empty());
    let found = query(
        &index,
        &world_texts(&w),
        &QueryOptions {
            pattern: "hidden",
            kinds: Some(&kinds),
            ..Default::default()
        },
    )
    .expect("a result");
    assert_eq!(
        hits(&found),
        json!([
            {
                "kind": "source",
                "file": "src/hidden.ts",
                "line": 1,
                "id": "file:src/hidden.ts",
                "offset": 0,
                "text": "hidden()",
                "range": { "startLine": 1, "endLine": 1, "startCol": 1, "endCol": 6 },
            },
        ])
    );
}

#[test]
fn retains_failed_and_unsupported_analysis_when_source_search_works_or_symbol_search_is_empty() {
    let w = world();
    let analysis = |status: &str| {
        json!([
            {
                "provider": "parser",
                "capabilities": { "symbols": "supported" },
                "files": ["src/queue.ts"],
                "results": [
                    {
                        "capabilities": ["symbols"],
                        "status": status,
                        "analyzedFiles": [],
                        "limitations": ["Could not parse this file."],
                    },
                ],
            },
        ])
    };
    let with = |status: &str| {
        let mut index = w.index.clone();
        index.analysis = Some(serde_json::from_value(analysis(status)).expect("analysis reports"));
        IndexModel::new(index)
    };
    let texts = world_texts(&w);
    let result = query(
        &with("failed"),
        &texts,
        &QueryOptions {
            pattern: "requeue",
            kinds: Some(SOURCE),
            ..Default::default()
        },
    )
    .expect("a result");
    assert_eq!(result.total, 3);
    assert_eq!(
        serde_json::to_value(&result.scope.analysis).expect("JSON"),
        analysis("failed")
    );
    let empty = query(
        &with("unsupported"),
        &texts,
        &QueryOptions {
            pattern: "missing",
            kinds: Some(&[QueryKind::Symbol]),
            ..Default::default()
        },
    )
    .expect("a result");
    assert_eq!(hits(&empty), json!([]));
    assert_eq!(
        serde_json::to_value(&empty.scope.analysis).expect("JSON")[0]["results"][0]["status"],
        "unsupported"
    );
}

#[test]
fn returns_exact_retained_symbol_ranges_and_stable_concept_tour_step_destinations() {
    let w = world();
    let guide = explainer(guide());
    let guides = [QueryGuide {
        id: "retry-guide",
        explainer: &guide,
    }];
    let symbols = ask(
        &w,
        &QueryOptions {
            pattern: "requeue",
            kinds: Some(&[QueryKind::Symbol]),
            ..Default::default()
        },
    );
    assert_eq!(
        hits(&symbols),
        json!([
            {
                "kind": "symbol",
                "id": "sym:src/queue.ts#requeue",
                "file": "src/queue.ts",
                "range": { "startLine": 2, "endLine": 2 },
                "text": "requeue",
            },
        ])
    );
    let concept_tour = [QueryKind::Concept, QueryKind::Tour];
    let page = ask(
        &w,
        &QueryOptions {
            pattern: "requeue",
            ignore_case: true,
            kinds: Some(&concept_tour),
            guides: &guides,
            limit: Some(1),
            offset: Some(1),
            ..Default::default()
        },
    );
    assert_eq!(page.total, 2);
    assert_eq!(
        hits(&page),
        json!([
            {
                "kind": "tour",
                "guide": "retry-guide",
                "commit": "old",
                "tour": "tour:retry",
                "text": "Retry lifecycle\nFailures wait before requeue",
            },
        ])
    );
    let phrase = ask(
        &w,
        &QueryOptions {
            pattern: "EXPONENTIAL BACKOFF",
            ignore_case: true,
            guides: &guides,
            ..Default::default()
        },
    );
    assert_eq!(
        hits(&phrase),
        json!([
            {
                "kind": "step",
                "guide": "retry-guide",
                "commit": "old",
                "tour": "tour:retry",
                "step": "retry-wait",
                "stepIndex": 0,
                "view": "view:retry",
                "focus": ["concept:retry"],
                "text": "Wait with exponential backoff",
            },
        ])
    );
    let both = ask(
        &w,
        &QueryOptions {
            pattern: "requeue",
            ignore_case: true,
            kinds: Some(&concept_tour),
            guides: &guides,
            ..Default::default()
        },
    );
    let kinds: Vec<QueryKind> = both.hits.iter().map(QueryHit::kind).collect();
    assert_eq!(kinds, [QueryKind::Concept, QueryKind::Tour]);
}

struct FirstLineOfA;

impl SourceScope for FirstLineOfA {
    fn has_file(&self, path: &str) -> bool {
        path == "a.ts"
    }
    fn has_line(&self, _path: &str, line: i64) -> bool {
        line == 1
    }
}

#[test]
fn honors_scoped_lines_regex_code_only_and_utf16_columns_without_trimming_source() {
    let w = make_world(WorldDecl {
        files: vec![file("a.ts").text("  🐈 REQUEUE\r\nrequeue\r\n")],
        ..Default::default()
    });
    let result = ask(
        &w,
        &QueryOptions {
            pattern: "requeue",
            regex: true,
            ignore_case: true,
            code_only: true,
            scope: Some(&FirstLineOfA),
            ..Default::default()
        },
    );
    assert_eq!(
        hits(&result),
        json!([
            {
                "kind": "source",
                "file": "a.ts",
                "line": 1,
                "id": "file:a.ts",
                "offset": 0,
                "text": "🐈 REQUEUE",
                "range": { "startLine": 1, "endLine": 1, "startCol": 6, "endCol": 12 },
            },
        ])
    );
    let error = query(
        &w.model,
        &world_texts(&w),
        &QueryOptions {
            pattern: "(",
            regex: true,
            ..Default::default()
        },
    )
    .expect_err("an open group");
    assert!(error.message.contains("invalid regular expression"));
}

#[test]
fn keeps_literal_lower_case_substring_semantics_and_maps_expanded_casing_back_to_source_columns() {
    let w = make_world(WorldDecl {
        files: vec![file("a.ts").text("ΟΣ\nİ requeue")],
        ..Default::default()
    });
    let sigma = ask(
        &w,
        &QueryOptions {
            pattern: "σ",
            ignore_case: true,
            kinds: Some(SOURCE),
            ..Default::default()
        },
    );
    assert_eq!(hits(&sigma), json!([]));
    let found = ask(
        &w,
        &QueryOptions {
            pattern: "REQUEUE",
            ignore_case: true,
            kinds: Some(SOURCE),
            ..Default::default()
        },
    );
    assert_eq!(
        hits(&found),
        json!([
            {
                "kind": "source",
                "file": "a.ts",
                "line": 2,
                "id": "file:a.ts",
                "offset": 1,
                "text": "İ requeue",
                "range": { "startLine": 2, "endLine": 2, "startCol": 3, "endCol": 9 },
            },
        ])
    );
}

#[test]
fn catalogs_recorded_questions_audience_and_snapshot_without_inferring_scope_from_filenames() {
    let guide = explainer(guide());
    let catalog = guide_catalog(&[QueryGuide {
        id: "random-name",
        explainer: &guide,
    }]);
    assert_eq!(
        serde_json::to_value(&catalog).expect("JSON"),
        json!([
            {
                "id": "random-name",
                "title": "How does retry work?",
                "audience": "Queue maintainers",
                "questions": ["When do jobs return to the queue?"],
                "roots": ["repo"],
                "commit": "old",
                "indexCommit": "old",
                "kind": "question",
            },
        ])
    );
}

#[test]
fn catalogs_repository_subsystem_and_change_guides_from_their_recorded_scope() {
    let with = |mut base: Value, key: &str, value: Value| {
        base[key] = value;
        base
    };
    let view = |scope: Value| json!([with(guide()["views"][0].clone(), "scope", scope)]);
    let repo = with(
        guide(),
        "views",
        view(json!({ "root": "repo", "depth": 1 })),
    );
    let subsystem = with(
        repo.clone(),
        "views",
        view(json!({ "root": "dir:src/queue", "depth": 2 })),
    );
    let change = with(
        subsystem.clone(),
        "change",
        json!({ "base": "base-sha", "head": "head-sha", "files": [] }),
    );
    let none = with(guide(), "views", json!([]));
    let explainers = [
        explainer(repo),
        explainer(subsystem),
        explainer(change),
        explainer(none),
    ];
    let guides: Vec<QueryGuide<'_>> = ["a", "b", "c", "d"]
        .iter()
        .zip(&explainers)
        .map(|(id, explainer)| QueryGuide { id, explainer })
        .collect();
    let summary: Vec<Value> = guide_catalog(&guides)
        .iter()
        .map(|g| json!({ "kind": g.kind, "roots": g.roots, "change": g.change }))
        .collect();
    assert_eq!(
        Value::Array(summary),
        json!([
            { "kind": "repository", "roots": ["repo"], "change": null },
            { "kind": "subsystem", "roots": ["dir:src/queue"], "change": null },
            { "kind": "change", "roots": ["dir:src/queue"], "change": { "base": "base-sha", "head": "head-sha" } },
            { "kind": "unknown", "roots": [], "change": null },
        ])
    );
}

// ─── Compared with V8 ───────────────────────────────────────────────────────────────────────────

/// The hits of a regular expression over the lines of `regexp.cases.json`, as the golden file writes them:
/// `[line, startCol, endCol]`, or the message of the error.
fn regexp_hits(world: &World, pattern: &str, ignore_case: bool) -> Result<Value, String> {
    let texts = world_texts(world);
    let options = QueryOptions {
        pattern,
        regex: true,
        ignore_case,
        kinds: Some(SOURCE),
        limit: Some(0),
        ..Default::default()
    };
    let result = query(&world.model, &texts, &options).map_err(|error| error.message)?;
    Ok(Value::Array(
        result
            .hits
            .iter()
            .map(|hit| match hit {
                QueryHit::Source(hit) => json!([hit.line, hit.range.start_col, hit.range.end_col]),
                other => panic!("a source hit, not {other:?}"),
            })
            .collect(),
    ))
}

/// The patterns of a section that do not answer as V8 does: `/pattern/flags`, and both answers.
fn regexps_that_differ(section: &str) -> Vec<(String, String)> {
    let lines = golden_list("regexp.cases.json", "lines").remove(0);
    let world = make_world(WorldDecl {
        files: vec![file("lines.txt")
            .text(&strings(&lines).join("\n"))
            .language(FileLanguage::Text)],
        ..Default::default()
    });
    let mut wrong = Vec::new();
    for case in golden_list("regexp.cases.json", section) {
        let pattern = case[0].as_str().expect("a pattern");
        let ignore_case = case[1].as_bool().expect("a flag");
        let expected = match case[2].as_str() {
            Some(message) => Err(message.to_string()),
            None => Ok(case[3].clone()),
        };
        let actual = regexp_hits(&world, pattern, ignore_case);
        if actual != expected {
            let show =
                |answer: Result<Value, String>| answer.map_or_else(|e| e, |hits| hits.to_string());
            wrong.push((
                format!("/{pattern}/{}", if ignore_case { "i" } else { "" }),
                format!("\n   rust: {}\n   v8:   {}", show(actual), show(expected)),
            ));
        }
    }
    wrong
}

/// What `src/query/js_regexp.rs` lists under "Not covered", on the patterns written by hand. A pattern that
/// leaves this list was fixed: take it out here and in that comment.
const KNOWN_GAPS: &[&str] = &[
    // a repeat count the Rust engines cannot compile
    "/a{99999999999}/",
    "/a{99999999999}/i",
    // a backreference with `i` compares the text exactly
    "/(?<n>a)\\k<n>/i",
    "/(a)\\1/i",
    "/(a|b)\\1/i",
    "/(\\w)\\1/i",
    "/(\\w+) \\1/i",
    "/(?:(a)|b)\\1/i",
    "/(?<=(a))\\1/i",
    // a lookbehind without a fixed length
    "/(?<!a+)b/",
    "/(?<!a+)b/i",
    "/(?<=a*)b/",
    "/(?<=a*)b/i",
    "/(?<=\\w+ )bar/",
    "/(?<=\\w+ )bar/i",
    // V8 refuses a repeat that matched nothing
    "/(?:|a)+/",
    "/(?:|a)+/i",
    // V8 forgets the groups of a repeated part on every repeat
    "/(?:(a)|b)*\\1/",
    "/(?:(a)|b)*\\1/i",
    "/(?:(a)|(b))+\\1\\2/",
    "/(?:(a)|(b))+\\1\\2/i",
    // V8 reads a lookbehind right to left
    "/(?<=\\1(a))b/",
    "/(?<=\\1(a))b/i",
    "/(?<=(a)\\1)b/",
    "/(?<=(a)\\1)b/i",
];

#[test]
fn golden_regular_expressions_written_by_hand_answer_as_v8_does_but_for_the_known_gaps() {
    let wrong = regexps_that_differ("written");
    let unexpected: Vec<String> = wrong
        .iter()
        .filter(|(pattern, _)| !KNOWN_GAPS.contains(&pattern.as_str()))
        .map(|(pattern, answers)| format!("{pattern}{answers}"))
        .collect();
    assert!(
        unexpected.is_empty(),
        "differ from V8:\n{}",
        unexpected.join("\n")
    );
    let fixed: Vec<&&str> = KNOWN_GAPS
        .iter()
        .filter(|gap| !wrong.iter().any(|(pattern, _)| pattern == **gap))
        .collect();
    assert!(fixed.is_empty(), "no longer gaps: {fixed:?}");
}

#[test]
fn golden_regular_expressions_made_from_a_grammar_answer_as_v8_does() {
    let wrong: Vec<String> = regexps_that_differ("made")
        .into_iter()
        .map(|(pattern, answers)| format!("{pattern}{answers}"))
        .collect();
    assert!(wrong.is_empty(), "differ from V8:\n{}", wrong.join("\n"));
}

// ─── Compared with TypeScript's `query`: tests/golden/source.cases.json and <name>.source.json ───

/// `query` with the options the TypeScript recorder wrote (their JavaScript names), as the JSON TypeScript answers, or
/// `{ "throws": message }`.
fn answer(
    ask: &Value,
    index: &IndexModel,
    texts: &TextCache<'_>,
    guides: &[QueryGuide<'_>],
) -> Value {
    let kinds: Option<Vec<QueryKind>> = ask.get("kinds").map(|kinds| {
        strings(kinds)
            .into_iter()
            .map(|kind| QueryKind::parse(kind).expect("a kind"))
            .collect()
    });
    let options = QueryOptions {
        pattern: ask["pattern"].as_str().expect("a pattern"),
        regex: ask["regex"].as_bool().unwrap_or(false),
        ignore_case: ask["ignoreCase"].as_bool().unwrap_or(false),
        kinds: kinds.as_deref(),
        limit: ask
            .get("limit")
            .map(|limit| limit.as_i64().expect("a limit")),
        offset: ask
            .get("offset")
            .map(|offset| offset.as_i64().expect("an offset")),
        code_only: ask["codeOnly"].as_bool().unwrap_or(false),
        scope: None,
        guides,
        text_origin: ask
            .get("textOrigin")
            .map(|origin| TextOrigin::parse(origin.as_str().expect("text")).expect("an origin")),
    };
    match query(index, texts, &options) {
        Ok(result) => json!(result),
        Err(error) => json!({ "throws": error.message }),
    }
}

#[test]
fn golden_query_and_guide_catalog_answer_as_typescript_does_on_a_small_world() {
    let one = |section: &str| golden_list("source.cases.json", section).remove(0);
    let texts = one("query.texts");
    let indexes = [
        ("plain", model_of(&one("query.index"))),
        ("pruned", model_of(&one("query.pruned"))),
        ("analysed", model_of(&one("query.analysed"))),
    ];
    let stored: Vec<(String, Explainer)> = golden_list("source.cases.json", "query.guides")
        .into_iter()
        .map(|guide| {
            (
                guide["id"].as_str().expect("an id").to_string(),
                explainer(guide["explainer"].clone()),
            )
        })
        .collect();
    let guides: Vec<QueryGuide<'_>> = stored
        .iter()
        .map(|(id, explainer)| QueryGuide { id, explainer })
        .collect();

    let mut differences = Differences::default();
    differences.same_text(
        || "guideCatalog".to_string(),
        &json!(guide_catalog(&guides)),
        &one("query.catalog"),
    );
    for case in golden_list("source.cases.json", "query.answers") {
        let which = case[0].as_str().expect("an index");
        let index = &indexes
            .iter()
            .find(|(name, _)| *name == which)
            .expect("a known index")
            .1;
        let all_text = case[2].as_bool().expect("a flag");
        let cache = TextCache::new(|file| {
            if all_text || file != "src/uni.ts" {
                text_in(&texts, file)
            } else {
                None
            }
        });
        differences.same_text(
            || {
                format!(
                    "query({}) on the {which} index, all text: {all_text}",
                    case[1]
                )
            },
            &answer(&case[1], index, &cache, &guides),
            &case[3],
        );
    }
    differences.finish();
}

#[test]
fn golden_query_answers_as_typescript_does_on_the_real_indexes() {
    let mut differences = Differences::default();
    for source in golden_sources() {
        let name = &source.name;
        let guides: Vec<QueryGuide<'_>> = source
            .explainer
            .iter()
            .map(|explainer| QueryGuide {
                id: name,
                explainer,
            })
            .collect();
        differences.same_text(
            || format!("guideCatalog of {name}"),
            &json!(guide_catalog(&guides)),
            &source.list("catalog")[0],
        );
        let scopes = source.list("queryScopes").remove(0);
        for case in source.list("queries") {
            let reader = case[1].as_str().expect("a reader");
            let mut expected = case[2].clone();
            // the TypeScript recorder keeps the scope once for each reader where it is the same for every ask
            if expected["scope"].is_string() {
                expected["scope"] = scopes[reader].clone();
            }
            differences.same_text(
                || format!("query({}) in {name}, {reader} texts", case[0]),
                &answer(&case[0], &source.index, &source.texts(reader), &guides),
                &expected,
            );
        }
    }
    differences.finish();
}
