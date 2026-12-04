//! The Rust indexer against what the TypeScript indexer answered for the same inputs.
//!
//! `tests/golden/golden.mts` wrote `tests/golden/cases.json` (run `tests/golden/regenerate.sh --cases`); each
//! test here reads one section of it. The comment above a section's function in `golden.mts` says what was
//! recorded.

mod common;

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::sync::OnceLock;

use common::{
    dump_grammar, expected, git, golden_dir, indexed_files, pinned_checkout, repo_root, short_sha,
    unpack_tree, InputData, TestPack,
};
use serde::Deserialize;
use serde_json::{json, Value};
use xpl_core::util::json_stringify;
use xpl_core::{
    split_lines, AnalysisCapabilities, AnalysisProvenance, AnalysisStatus, FileLanguage,
    IndexedFile, Range, Reference,
};
use xpl_indexer::analysis::{
    extraction_reports, relationship_output, relationship_report, ExtractionOutcome, PackLanguage,
    HEURISTIC_SUPPORT, PRECISE_SUPPORT, STRUCTURE_SUPPORT,
};
use xpl_indexer::ast::{
    compare_pos, node_span, points_to_span, span_between, span_contains, span_line_count, SpanIndex,
};
use xpl_indexer::commit::{resolve_commit_id, CommitIdOptions, PathHash};
use xpl_indexer::files::{
    detect_git, discover_files, is_index_input_path, is_lockfile, language_for_path, node_join,
    posix_normalize, read_source, read_utf8, text_exclusion, DiscoverOptions, Discovery, GitInfo,
};
use xpl_indexer::hash::FileHasher;
use xpl_indexer::languages::keys::{KeyCollector, MAX_KEYS_PER_FILE, MAX_KEY_DEPTH, MAX_NESTING};
use xpl_indexer::languages::types::{ClassifiedSite, FileFacts, RepoView, Span, SymbolDraft};
use xpl_indexer::providers::{
    merge_provider, normalize_column, normalize_provider, normalize_provider_range, provider_range,
    ColumnEncoding, MergedFacts, NormalizedProvider, PreviousFacts, ProviderOutput, ProviderRange,
    ProviderRelationship, RelationshipResult,
};
use xpl_indexer::repo::SourceRepoView;
use xpl_indexer::symbols::{assemble_symbols, SymbolEntry, SymbolLookup};
use xpl_indexer::syntax::SyntaxTree;
use xpl_indexer::syntax_errors::{
    find_syntax_errors, significant_syntax_errors, syntax_error_warning, SyntaxErrorFile,
    SyntaxErrorSpot,
};
use xpl_indexer::wasm::{
    all_wasm_sources, create_parser, grammar_id, grammar_wasm, package_version, GRAMMAR_IDS,
    INDEXER_VERSION, RUNTIME_WASM,
};

fn cases() -> &'static Value {
    static CASES: OnceLock<Value> = OnceLock::new();
    CASES.get_or_init(|| expected("cases.json"))
}

fn list(value: &Value) -> &Vec<Value> {
    value
        .as_array()
        .unwrap_or_else(|| panic!("a list, not {value}"))
}

fn text(value: &Value) -> &str {
    value
        .as_str()
        .unwrap_or_else(|| panic!("a string, not {value}"))
}

fn int(value: &Value) -> i64 {
    value
        .as_i64()
        .unwrap_or_else(|| panic!("a whole number, not {value}"))
}

fn read<T: for<'de> Deserialize<'de>>(value: &Value) -> T {
    T::deserialize(value).unwrap_or_else(|error| panic!("{error}: {value}"))
}

fn to_json<T: serde::Serialize>(value: &T) -> Value {
    serde_json::to_value(value).expect("JSON")
}

/// JSON text as `JSON.stringify` writes it, key order included.
fn written<T: serde::Serialize>(value: &T) -> String {
    json_stringify(&to_json(value))
}

fn span_json(span: &Span) -> Value {
    to_json(span)
}

// ─── paths, texts, bytes ────────────────────────────────────────────────────────────────────────

#[test]
fn a_path_has_the_language_and_the_exclusions_typescript_gives_it() {
    for case in list(&cases()["paths"]) {
        let path = text(&case["path"]);
        let got = json!({
            "path": path,
            "language": language_for_path(path).as_str(),
            "lockfile": is_lockfile(path),
            "input": is_index_input_path(path),
        });
        assert_eq!(&got, case);
    }
}

#[test]
fn a_text_is_excluded_for_the_reason_typescript_gives() {
    for case in list(&cases()["textExclusion"]) {
        let path = text(&case["path"]);
        let content = format!(
            "{}{}{}",
            text(&case["head"]),
            text(&case["unit"]).repeat(int(&case["repeat"]) as usize),
            text(&case["tail"])
        );
        let reason = text_exclusion(path, &content).map(|reason| reason.as_str());
        assert_eq!(reason, case["reason"].as_str(), "{path}");
    }
}

#[test]
fn bytes_that_are_not_utf8_decode_as_node_decodes_them() {
    for case in list(&cases()["utf8"]) {
        let hex = text(&case["hex"]);
        let bytes: Vec<u8> = (0..hex.len() / 2)
            .map(|i| u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).unwrap())
            .collect();
        let units: Vec<Value> = read_utf8(&bytes)
            .encode_utf16()
            .map(|unit| json!(unit))
            .collect();
        assert_eq!(&units, list(&case["units"]), "bytes {hex}");
    }
}

#[test]
fn paths_join_and_normalize_as_in_node() {
    let want = &cases()["nodePaths"];
    for case in list(&want["normalize"]) {
        let path = text(&case[0]);
        assert_eq!(posix_normalize(path), text(&case[1]), "normalize {path:?}");
    }
    for case in list(&want["join"]) {
        let base = text(&case[0]);
        let parts: Vec<&str> = list(&case[1]).iter().map(text).collect();
        assert_eq!(
            node_join(base, &parts),
            text(&case[2]),
            "join {base:?} {parts:?}"
        );
    }
}

// ─── discovery, hashes, commit ids ──────────────────────────────────────────────────────────────

struct Indexed {
    discovery: Discovery,
    files: Vec<IndexedFile>,
    commit: String,
}

/// What `indexedFiles` of `golden.mts` does: discovery, reading, hashing, the commit id.
fn index_of(root: &str, options: DiscoverOptions, git: Option<&GitInfo>) -> Indexed {
    let discovery = discover_files(root, &options).expect("discovery");
    let files: Vec<IndexedFile> = discovery
        .files
        .iter()
        .map(|file| {
            let source = read_source(file).expect("a discovered file is readable");
            let lines = split_lines(&source);
            IndexedFile {
                path: file.path.clone(),
                language: file.language,
                hash: FileHasher::new(&lines).hash_file(),
                lines: lines.len() as i64,
            }
        })
        .collect();
    let hashes: Vec<PathHash<'_>> = files.iter().map(PathHash::from).collect();
    let commit = resolve_commit_id(&CommitIdOptions {
        git,
        files: &hashes,
        root,
        ..CommitIdOptions::default()
    })
    .expect("a commit id");
    Indexed {
        discovery,
        files,
        commit,
    }
}

fn index_with_git(root: &str, languages: Option<Vec<FileLanguage>>) -> Indexed {
    let git = detect_git(root, None);
    let options = DiscoverOptions {
        git: Some(git.clone()),
        languages,
        ..DiscoverOptions::default()
    };
    index_of(root, options, git.as_ref())
}

fn rows(files: &[IndexedFile]) -> Value {
    files
        .iter()
        .map(|f| json!([f.path, f.language.as_str(), f.hash, f.lines]))
        .collect()
}

fn summary(indexed: &Indexed) -> Value {
    let lines: String = indexed
        .files
        .iter()
        .map(|f| format!("{}\t{}\t{}\t{}\n", f.path, f.language, f.hash, f.lines))
        .collect();
    let paths: Vec<&str> = indexed.files.iter().map(|f| f.path.as_str()).collect();
    json!({
        "usedGit": indexed.discovery.used_git,
        "count": paths.len(),
        "sha": short_sha(lines.as_bytes()),
        "first": paths[..3.min(paths.len())],
        "last": paths[paths.len().saturating_sub(3)..],
        "exclusions": to_json(&indexed.discovery.exclusions),
        "warnings": indexed.discovery.warnings,
    })
}

fn with(mut value: Value, key: &str, item: Value) -> Value {
    value[key] = item;
    value
}

#[test]
fn each_fixture_has_the_files_hashes_and_commit_id_typescript_finds() {
    let fixtures = cases()["discovery"]["fixtures"]
        .as_object()
        .expect("fixtures");
    assert_eq!(fixtures.len(), 7);
    for (name, want) in fixtures {
        let root = repo_root().join("fixtures").join(name);
        let root = root.to_str().unwrap();
        // walked, as TypeScript did on a copy outside git
        let walk = DiscoverOptions {
            git: Some(None),
            ..DiscoverOptions::default()
        };
        let walked = index_of(root, walk, None);
        let got = json!({
            "files": rows(&walked.files),
            "exclusions": to_json(&walked.discovery.exclusions),
            "warnings": walked.discovery.warnings,
            "commit": walked.commit,
        });
        assert_eq!(&got, want, "{name}");
        // through git, here in the work tree: the same files, and so the same id (a subdirectory never
        // takes the id of HEAD)
        let (git, files) = indexed_files(root);
        if git.is_some() {
            assert_eq!(&rows(&files), &want["files"], "{name} through git");
            assert_eq!(common::fixture(name).index.commit, walked.commit);
        }
    }
}

#[test]
fn the_whole_repository_has_the_files_hashes_and_commit_id_typescript_finds() {
    let Some(checkout) = pinned_checkout() else {
        return;
    };
    let root = checkout.path();
    let want = &cases()["discovery"];

    let walked = index_with_git(root, None);
    assert_eq!(
        with(summary(&walked), "commit", json!(walked.commit)),
        want["walk"]
    );
    // without reading: every candidate the path rules let through, in the order of `localeCompare`
    let listed = discover_files(
        root,
        &DiscoverOptions {
            git: Some(None),
            content: false,
            ..DiscoverOptions::default()
        },
    )
    .unwrap();
    let lines: String = listed
        .files
        .iter()
        .map(|f| format!("{}\t{}\t{}\n", f.path, f.language, f.text.is_none()))
        .collect();
    assert_eq!(
        json!({
            "count": listed.files.len(),
            "sha": short_sha(lines.as_bytes()),
            "exclusions": to_json(&listed.exclusions),
        }),
        want["walkWithoutContent"]
    );
    let typescript = index_with_git(
        root,
        Some(vec![FileLanguage::Typescript, FileLanguage::Tsx]),
    );
    assert_eq!(
        with(summary(&typescript), "commit", json!(typescript.commit)),
        want["walkTypescript"]
    );

    // every path of the repository through the path rules
    let mut all: Vec<String> = Vec::new();
    let mut stack = vec![String::new()];
    while let Some(dir) = stack.pop() {
        for entry in fs::read_dir(format!("{root}/{dir}")).unwrap() {
            let entry = entry.unwrap();
            let path = format!("{dir}{}", entry.file_name().to_str().unwrap());
            let kind = entry.file_type().unwrap();
            if kind.is_dir() {
                stack.push(format!("{path}/"));
            } else if kind.is_file() {
                all.push(path);
            }
        }
    }
    all.sort();
    let lines: String = all
        .iter()
        .map(|p| {
            format!(
                "{p}\t{}\t{}\t{}\n",
                language_for_path(p),
                is_lockfile(p),
                is_index_input_path(p)
            )
        })
        .collect();
    assert_eq!(
        json!({ "count": all.len(), "sha": short_sha(lines.as_bytes()) }),
        want["pathRules"]
    );

    // the same files as a git repository with one commit
    git(root, &["init", "-q", "-b", "main"]);
    git(root, &["add", "-A"]);
    git(root, &["commit", "-q", "-m", "init"]);
    let clean = index_with_git(root, None);
    let head = git(root, &["rev-parse", "HEAD"]);
    assert_eq!(
        with(
            summary(&clean),
            "headCommit",
            json!(clean.commit == head[..7])
        ),
        want["git"]
    );
    let sub = index_with_git(&checkout.join("packages/indexer"), None);
    assert_eq!(
        with(summary(&sub), "commit", json!(sub.commit)),
        want["gitSubtree"]
    );
}

// ─── spans ──────────────────────────────────────────────────────────────────────────────────────

#[test]
fn spans_are_made_compared_and_searched_as_in_typescript() {
    let want = &cases()["spans"];
    let lines = split_lines(text(&want["text"]));
    for case in list(&want["points"]) {
        let args: Vec<usize> = read(&case["args"]);
        let span = points_to_span(args[0], args[1], args[2], args[3], &lines);
        assert_eq!(span_json(&span), case["span"], "points {args:?}");
    }
    let mut spans: Vec<Span> = Vec::new();
    for case in list(&want["spans"]) {
        let span: Span = read(&case["span"]);
        assert_eq!(span_line_count(&span), int(&case["lineCount"]), "{span:?}");
        let positions = [
            (span.start_line, span.start_col),
            (span.start_line, span.start_col - 1),
            (span.end_line, span.end_col),
            (span.end_line, span.end_col + 1),
            (span.start_line - 1, 5),
            (span.end_line + 1, 1),
        ];
        let contains: Vec<bool> = positions
            .iter()
            .map(|&(line, col)| span_contains(&span, line, col))
            .collect();
        assert_eq!(json!(contains), case["contains"], "{span:?}");
        spans.push(span);
    }
    let index = SpanIndex::new(spans.iter().copied().enumerate().map(|(i, s)| (s, i)));
    assert_eq!(index.size() as i64, int(&want["size"]));
    for query in list(&want["queries"]) {
        let (line, col) = (int(&query["line"]), int(&query["col"]));
        assert_eq!(
            json!(index.innermost(line, col)),
            query["innermost"],
            "innermost at {line}:{col}"
        );
        assert_eq!(
            json!(index.containing(line, col)),
            query["containing"],
            "containing at {line}:{col}"
        );
    }
    for case in list(&want["compare"]) {
        let a: Vec<i64> = read(&case["args"]);
        let sign = match compare_pos(a[0], a[1], a[2], a[3]) {
            Ordering::Less => -1,
            Ordering::Equal => 0,
            Ordering::Greater => 1,
        };
        assert_eq!(sign, int(&case["sign"]), "{a:?}");
    }
}

fn spot_json(spots: &[SyntaxErrorSpot]) -> Value {
    spots
        .iter()
        .map(|spot| json!({ "line": spot.line, "inType": spot.in_type }))
        .collect()
}

fn error_file_json(file: Option<SyntaxErrorFile>) -> Value {
    file.map_or(Value::Null, |f| json!({ "file": f.file, "lines": f.lines }))
}

#[test]
fn every_node_of_the_sample_files_has_the_span_typescript_gives_it() {
    let tree = unpack_tree("syntax-sample");
    let dir = &tree.root;
    let want = list(&cases()["nodeSpans"]);
    assert_eq!(want.len(), 29);
    for case in want {
        let name = text(&case["file"]);
        let grammar = dump_grammar(name).expect("a sample file has a grammar");
        let source = read_utf8(&fs::read(dir.join(name)).unwrap());
        let lines = split_lines(&source);
        let mut parser = create_parser(grammar);
        let tree = SyntaxTree::parse(&mut parser, &source).expect("a tree");
        let show = |s: Span| {
            format!(
                "{}:{}-{}:{}",
                s.start_line, s.start_col, s.end_line, s.end_col
            )
        };
        let mut rows: Vec<String> = Vec::new();
        let mut stack = vec![tree.root_node()];
        while let Some(node) = stack.pop() {
            let mut row = show(node_span(node, &lines));
            let children = node.children();
            if children.len() > 1 {
                let between = span_between(children[0], children[children.len() - 1], &lines);
                row = format!("{row} {}", show(between));
            }
            rows.push(row);
            stack.extend(children.into_iter().rev());
        }
        let spots = find_syntax_errors(tree.root_node(), None);
        let got = json!({
            "file": name,
            "nodes": rows.len(),
            "sha": short_sha(rows.join("\n").as_bytes()),
            "errors": spot_json(&spots),
            "significant": error_file_json(significant_syntax_errors(name, &spots)),
        });
        assert_eq!(&got, case, "{name}");
    }
}

#[test]
fn syntax_errors_are_counted_and_worded_as_in_typescript() {
    let want = &cases()["syntaxErrors"];
    for case in list(&want["significant"]) {
        let spots: Vec<SyntaxErrorSpot> = list(&case["spots"])
            .iter()
            .map(|spot| SyntaxErrorSpot {
                line: int(&spot["line"]),
                in_type: spot["inType"].as_bool().unwrap(),
            })
            .collect();
        let file = text(&case["file"]);
        assert_eq!(
            error_file_json(significant_syntax_errors(file, &spots)),
            case["result"]
        );
    }
    for case in list(&want["warnings"]) {
        let files: Vec<SyntaxErrorFile> = list(&case["files"])
            .iter()
            .map(|file| SyntaxErrorFile {
                file: text(&file["file"]).to_string(),
                lines: read(&file["lines"]),
            })
            .collect();
        assert_eq!(syntax_error_warning(&files), text(&case["warning"]));
    }
}

// ─── symbols ────────────────────────────────────────────────────────────────────────────────────

#[test]
fn drafts_become_the_symbols_typescript_makes_of_them() {
    let want = &cases()["symbols"];
    let lines = split_lines(text(&want["text"]));
    let mut all: Vec<SymbolEntry> = Vec::new();
    for case in list(&want["cases"]) {
        let drafts: Vec<SymbolDraft> = read(&case["drafts"]);
        let assembled = assemble_symbols(text(&case["file"]), &lines, &drafts);
        assert_eq!(
            written(&assembled.entries),
            json_stringify(&case["entries"]),
            "{}",
            case["name"]
        );
        all.extend(assembled.entries);
    }
    let lookup = SymbolLookup::new(&all);
    for query in list(&want["queries"]) {
        let (file, line) = (text(&query["file"]), int(&query["line"]));
        let col = query["col"].as_i64();
        let got = json!({
            "file": file,
            "line": line,
            "col": col,
            "innermost": lookup.innermost(file, line, col).map(|s| s.id.as_str()),
            "from": lookup.from_id(file, line, col),
        });
        assert_eq!(&got, query);
    }
    for case in list(&want["get"]) {
        let id = text(&case["id"]);
        assert_eq!(to_json(&lookup.get(id)), case["symbol"], "{id}");
        assert_eq!(to_json(&lookup.entry(id)), case["entry"], "{id}");
    }
}

#[test]
fn the_key_collector_keeps_and_warns_as_in_typescript() {
    let want = &cases()["keys"];
    let span = Span::new(1, 1, 1, 4);
    let mut collector = KeyCollector::new();
    let added = [
        collector.add("a", span, None),
        collector.add("a.b", Span::new(2, 1, 2, 4), Some("a")),
    ];
    let drafts = to_json(&collector.drafts);
    let quiet = collector.warnings();
    for i in 0..MAX_KEYS_PER_FILE + 5 {
        collector.add(&format!("k{i}"), span, None);
    }
    collector.depth_limited = true;
    collector.nesting_limited = true;
    let got = json!({
        "added": added,
        "drafts": drafts,
        "quiet": quiet,
        "limits": [MAX_KEY_DEPTH, MAX_KEYS_PER_FILE, MAX_NESTING],
        "kept": collector.drafts.len(),
        "skipped": collector.skipped,
        "warnings": collector.warnings(),
    });
    assert_eq!(&got, want);
}

#[test]
fn the_repository_view_lists_and_reads_as_in_typescript() {
    let want = &cases()["repoView"];
    let paths: Vec<String> = read(&want["paths"]);
    let view = SourceRepoView::new("/nowhere", &paths, None);
    let files: Vec<&String> = view.files().iter().collect();
    assert_eq!(json!(files), want["files"]);
    for case in list(&want["dirs"]) {
        let dir = text(&case["dir"]);
        assert_eq!(json!(view.files_in_dir(dir)), case["files"], "dir {dir:?}");
    }
    let fixture = repo_root().join("fixtures/ts-jobrunner");
    let disk = SourceRepoView::new(
        fixture.to_str().unwrap(),
        &["package.json".to_string()],
        None,
    );
    for case in list(&want["read"]) {
        let path = text(&case["path"]);
        let sha = disk.read_text(path).map(|t| short_sha(t.as_bytes()));
        assert_eq!(json!(sha), case["sha"], "read {path:?}");
        // the answer is kept: a second read is the same
        let again = disk.read_text(path).map(|t| short_sha(t.as_bytes()));
        assert_eq!(json!(again), case["sha"], "read {path:?} again");
    }
    // a supplied reader owns its namespace
    let reader = SourceRepoView::new(
        "/nowhere",
        &[],
        Some(Box::new(|path: &str| {
            (path == "../up.json").then(|| "up".to_string())
        })),
    );
    assert_eq!(reader.read_text("../up.json").as_deref(), Some("up"));
    assert_eq!(reader.read_text("other.json"), None);
}

// ─── provider facts ─────────────────────────────────────────────────────────────────────────────

#[test]
fn provider_positions_convert_as_in_typescript() {
    let want = &cases()["ranges"];
    let lines = split_lines(text(&want["text"]));
    for case in list(&want["columns"]) {
        let (row, offset) = (int(&case[0]), int(&case[1]));
        let encoding = ColumnEncoding::parse(text(&case[2])).unwrap();
        assert_eq!(
            json!(normalize_column(&lines, row, offset, encoding)),
            case[3],
            "column {row} {offset} {encoding}"
        );
    }
    for case in list(&want["ranges"]) {
        let range: ProviderRange = read(&case["range"]);
        assert_eq!(
            to_json(&normalize_provider_range(&lines, &range)),
            case["span"],
            "{range:?}"
        );
    }
    for case in list(&want["back"]) {
        let range: Range = read(&case["range"]);
        match provider_range(&range, &lines) {
            Ok(provider) => assert_eq!(to_json(&provider), case["provider"], "{range:?}"),
            Err(error) => assert_eq!(json!(error.to_string()), case["error"], "{range:?}"),
        }
    }
}

fn pairs<V: serde::Serialize>(map: &indexmap::IndexMap<String, V>) -> Value {
    map.iter().map(|(key, value)| json!([key, value])).collect()
}

/// A normalized provider as `golden.mts` writes one. Entries compare without their key order (it is not
/// part of the index); references and reports are compared as text below.
fn normalized_json(n: &NormalizedProvider) -> Value {
    json!({
        "providers": n.providers,
        "entries": n.entries,
        "refs": n.refs,
        "identities": pairs(&n.identities),
        "identifiers": pairs(&n.identifiers),
        "analysis": n.analysis,
    })
}

#[derive(Deserialize)]
struct Previous {
    entries: Vec<SymbolEntry>,
    refs: Vec<Reference>,
    providers: Vec<AnalysisProvenance>,
}

#[test]
fn provider_facts_normalize_and_merge_as_in_typescript() {
    let want = list(&cases()["providers"]);
    assert!(want.len() >= 30, "{} cases", want.len());
    let mut errors = 0;
    let mut merges = 0;
    for case in want {
        let name = text(&case["name"]);
        let input: InputData = read(&case["input"]);
        let output: ProviderOutput = read(&case["output"]);
        // what was read is what was recorded: the facts lose nothing on the way in
        assert_eq!(to_json(&output), case["output"], "{name}");
        let normalized = match input.run(|input| normalize_provider(input, &output)) {
            Ok(normalized) => normalized,
            Err(error) => {
                assert_eq!(
                    json!({ "error": error.to_string() }),
                    case["normalized"],
                    "{name}"
                );
                errors += 1;
                continue;
            }
        };
        let got = normalized_json(&normalized);
        let expect = &case["normalized"];
        assert_eq!(&got, expect, "{name}");
        for key in ["refs", "analysis", "providers", "identities", "identifiers"] {
            assert_eq!(
                json_stringify(&got[key]),
                json_stringify(&expect[key]),
                "{name}: {key} as written"
            );
        }
        if case.get("previous").is_none() {
            continue;
        }
        merges += 1;
        let previous: Previous = read(&case["previous"]);
        let keep: HashSet<usize> = read(&case["keep"]);
        let merged = merge_provider(
            &PreviousFacts {
                entries: &previous.entries,
                refs: &previous.refs,
                providers: &previous.providers,
            },
            &normalized,
            &keep,
        );
        assert_eq!(to_json(&merged), case["merged"], "{name}: merged");
        assert_eq!(
            written(&merged.refs),
            json_stringify(&case["merged"]["refs"]),
            "{name}: merged refs as written"
        );
    }
    assert_eq!(errors, 1, "one case is the error of a duplicate identity");
    assert!(merges >= 12, "{merges} merges");
}

/// The lines `golden.mts` hashes for a fixture: an entry with sorted keys, a reference as written.
fn fixture_lines(
    normalized: &NormalizedProvider,
    merged: &MergedFacts,
) -> Vec<(&'static str, String)> {
    let entries = |entries: &[SymbolEntry]| -> String {
        entries
            .iter()
            .map(|e| json_stringify(&common::sorted_keys(&to_json(e))) + "\n")
            .collect()
    };
    let refs = |refs: &[Reference]| -> String { refs.iter().map(|r| written(r) + "\n").collect() };
    let pair_lines = |pairs: Value| -> String {
        list(&pairs)
            .iter()
            .map(|p| json_stringify(p) + "\n")
            .collect()
    };
    vec![
        ("entries", entries(&normalized.entries)),
        ("refs", refs(&normalized.refs)),
        ("identities", pair_lines(pairs(&normalized.identities))),
        ("identifiers", pair_lines(pairs(&normalized.identifiers))),
        ("mergedEntries", entries(&merged.entries)),
        ("mergedRefs", refs(&merged.refs)),
    ]
}

#[test]
fn the_syntax_facts_of_each_fixture_normalize_and_merge_as_in_typescript() {
    let fixtures = cases()["fixtureProviders"].as_object().expect("fixtures");
    assert_eq!(fixtures.len(), 7);
    let mut entries = 0;
    let mut references = 0;
    for (name, case) in fixtures {
        // the sources are the fixture's files, read as the build reads them
        let root = repo_root().join("fixtures").join(name);
        let root = root.to_str().unwrap();
        let options = DiscoverOptions {
            git: Some(None),
            ..DiscoverOptions::default()
        };
        let discovery = discover_files(root, &options).unwrap();
        let sources: Vec<(String, String)> = discovery
            .files
            .iter()
            .map(|f| (f.path.clone(), read_source(f).unwrap()))
            .collect();
        let borrowed: Vec<(&str, &str)> = sources
            .iter()
            .map(|(path, text)| (path.as_str(), text.as_str()))
            .collect();
        let languages: Vec<FileLanguage> = read(&case["languages"]);
        let input = InputData::of(&languages, &borrowed);
        assert_eq!(input.files.len() as i64, int(&case["files"]), "{name}");

        // relationships are stored as rows
        let mut output_json = case["output"].clone();
        output_json["relationships"] = list(&case["output"]["relationships"])
            .iter()
            .map(|row| {
                json!({
                    "from": row[0], "to": row[1], "kind": row[2], "file": row[3],
                    "evidence": { "start": [row[4], row[5]], "end": [row[6], row[7]], "encoding": "utf16" },
                    "resolution": row[8],
                })
            })
            .collect();
        let output: ProviderOutput = read(&output_json);
        let _: &Vec<ProviderRelationship> = &output.relationships;

        let normalized = input
            .run(|input| normalize_provider(input, &output))
            .unwrap_or_else(|error| panic!("{name}: {error}"));
        let merged = merge_provider(
            &PreviousFacts {
                entries: &[],
                refs: &[],
                providers: &[],
            },
            &normalized,
            &HashSet::new(),
        );
        let want = &case["result"];
        assert_eq!(to_json(&normalized.providers), want["providers"], "{name}");
        assert_eq!(
            written(&normalized.analysis),
            json_stringify(&want["analysis"]),
            "{name}: analysis"
        );
        assert_eq!(
            to_json(&merged.providers),
            want["mergedProviders"],
            "{name}"
        );
        for (list_name, lines) in fixture_lines(&normalized, &merged) {
            let count = lines.matches('\n').count() as i64;
            if short_sha(lines.as_bytes()) != text(&want["sha"][list_name])
                || count != int(&want["counts"][list_name])
            {
                let dir = std::env::temp_dir().join("xpl-indexer-golden-lines");
                fs::create_dir_all(&dir).unwrap();
                let file = dir.join(format!("{name}.{list_name}.rust.txt"));
                fs::write(&file, &lines).unwrap();
                panic!(
                    "{name}: the {list_name} differ from TypeScript's ({count} lines, {} there). \
                     Rust's lines are in {}; for TypeScript's, run regenerate.sh --cases with \
                     XPL_GOLDEN_LINES={} and diff the two files",
                    want["counts"][list_name],
                    file.display(),
                    dir.display()
                );
            }
        }
        entries += normalized.entries.len();
        references += normalized.refs.len();
    }
    // the fixtures hold real code: this is not a comparison of empty lists
    assert!(
        entries > 600 && references > 1100,
        "{entries} entries, {references} references"
    );
}

// ─── the facts of a pack ────────────────────────────────────────────────────────────────────────

/// `tests/golden/facts.json` holds what the TypeScript packs extracted (`facts.mts`). No pack is ported
/// in this layer, so this compares no pack: it checks that `FileFacts` and `ClassifiedSite` can hold what
/// TypeScript's packs produce, and write it back unchanged. A field the Rust types lack would be dropped
/// on the way in and missed on the way out.
///
/// XPL_FACTS_DIR names a directory with more such files (`regenerate.sh --facts <dir> <out.json>`).
#[test]
fn the_fact_types_hold_everything_the_typescript_packs_extract() {
    let mut files = vec![golden_dir().join("facts.json")];
    if let Ok(dir) = std::env::var("XPL_FACTS_DIR") {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().is_some_and(|e| e == "json") {
                files.push(path);
            }
        }
    }
    let (mut count, mut symbols, mut sites, mut classified) = (0, 0, 0, 0);
    let mut packs: HashSet<String> = HashSet::new();
    for file in files {
        let all: Value = serde_json::from_str(&fs::read_to_string(&file).unwrap()).unwrap();
        for (path, row) in all.as_object().unwrap() {
            let facts: FileFacts = read(&row["facts"]);
            assert_eq!(
                to_json(&facts),
                common::ts_facts(row["facts"].clone()),
                "{path}"
            );
            for site in list(&row["classified"]) {
                if site[2].is_null() {
                    continue;
                }
                let read_back: ClassifiedSite = read(&site[2]);
                assert_eq!(
                    to_json(&read_back),
                    common::ts_facts(site[2].clone()),
                    "{path}"
                );
                classified += 1;
            }
            count += 1;
            symbols += facts.symbols.len();
            sites += facts.sites.len();
            packs.insert(text(&row["pack"]).to_string());
        }
    }
    assert_eq!(packs.len(), 7, "every pack has a file: {packs:?}");
    assert!(
        count >= 34 && symbols > 100 && sites > 100 && classified > 100,
        "{count} files, {symbols} symbols, {sites} sites, {classified} classified sites"
    );
}

// ─── analysis reports ───────────────────────────────────────────────────────────────────────────

fn capabilities(value: &Value) -> AnalysisCapabilities {
    read(value)
}

#[test]
fn analysis_reports_are_what_typescript_writes() {
    let want = &cases()["analysis"];
    assert_eq!(
        written(&*STRUCTURE_SUPPORT),
        json_stringify(&want["support"]["structure"])
    );
    assert_eq!(
        written(&*HEURISTIC_SUPPORT),
        json_stringify(&want["support"]["heuristic"])
    );
    assert_eq!(
        written(&*PRECISE_SUPPORT),
        json_stringify(&want["support"]["precise"])
    );

    for (i, case) in list(&want["extraction"]).iter().enumerate() {
        let files: Vec<IndexedFile> = read(&case["files"]);
        let packs: Vec<(TestPack, FileLanguage)> = list(&case["packs"])
            .iter()
            .map(|pack| {
                let language: FileLanguage = read(&pack["language"]);
                let id: &'static str = Box::leak(text(&pack["id"]).to_string().into_boxed_str());
                let pack = TestPack {
                    id,
                    languages: Box::leak(vec![language].into_boxed_slice()),
                    capabilities: capabilities(&pack["capabilities"]),
                };
                (pack, language)
            })
            .collect();
        let pack_languages: Vec<PackLanguage<'_>> = packs
            .iter()
            .map(|(pack, language)| PackLanguage {
                pack,
                language: *language,
            })
            .collect();
        let outcomes: HashMap<String, ExtractionOutcome> = case["outcomes"]
            .as_object()
            .unwrap()
            .iter()
            .map(|(file, outcome)| {
                let status: AnalysisStatus = read(&outcome["status"]);
                let outcome = ExtractionOutcome {
                    status,
                    limitations: read(&outcome["limitations"]),
                    diagnostics: outcome.get("diagnostics").map(read),
                };
                (file.clone(), outcome)
            })
            .collect();
        let reports = extraction_reports(&files, &pack_languages, &outcomes);
        assert_eq!(
            written(&reports),
            json_stringify(&case["reports"]),
            "extraction case {i}"
        );
    }

    for case in list(&want["reports"]) {
        let id = text(&case["id"]);
        let output: Option<RelationshipResult> = read(&case["output"]);
        let report = relationship_report(
            id,
            &capabilities(&case["capabilities"]),
            read(&case["files"]),
            output.as_ref(),
            read(&case["diagnostics"]),
        );
        assert_eq!(written(&report), json_stringify(&case["report"]), "{id}");
    }

    let relationship = &want["relationship"];
    let input: InputData = read(&relationship["input"]);
    for case in list(&relationship["outputs"]) {
        let id = text(&case["id"]);
        let result: RelationshipResult = read(&case["result"]);
        let output = input.run(|input| {
            relationship_output(
                input,
                id,
                &PRECISE_SUPPORT,
                &result,
                read(&case["diagnostics"]),
            )
        });
        match output {
            Ok(output) => assert_eq!(written(&output), json_stringify(&case["output"]), "{id}"),
            Err(error) => assert_eq!(json!(error.to_string()), case["error"], "{id}"),
        }
    }
    // a reference from a file that is no source: TypeScript throws, Rust returns the same message
    let stray = &relationship["stray"];
    let mut with_gone = input.clone();
    with_gone.files.push(IndexedFile {
        path: "gone.ts".to_string(),
        language: FileLanguage::Typescript,
        hash: "h".to_string(),
        lines: 1,
    });
    let result: RelationshipResult = read(&stray["result"]);
    let error = with_gone
        .run(|input| relationship_output(input, "stray", &PRECISE_SUPPORT, &result, Vec::new()))
        .expect_err("no source to take the evidence from");
    assert_eq!(json!(error.to_string()), stray["error"]);
}

// ─── versions ───────────────────────────────────────────────────────────────────────────────────

#[test]
fn the_grammar_tables_and_versions_are_those_of_the_typescript_package() {
    let want = &cases()["versions"];
    assert_eq!(INDEXER_VERSION, text(&want["indexer"]));
    let grammars: Vec<Value> = GRAMMAR_IDS
        .iter()
        .map(|&id| {
            let wasm = grammar_wasm(id);
            json!({
                "id": id.as_str(),
                "pkg": wasm.pkg,
                "file": wasm.file,
                "version": package_version(wasm.pkg),
            })
        })
        .collect();
    assert_eq!(&grammars, list(&want["grammars"]));
    assert_eq!(
        json!({
            "pkg": RUNTIME_WASM.pkg,
            "file": RUNTIME_WASM.file,
            "version": package_version(RUNTIME_WASM.pkg),
        }),
        want["runtime"]
    );
    let all: Vec<Value> = all_wasm_sources()
        .iter()
        .map(|wasm| json!({ "pkg": wasm.pkg, "file": wasm.file }))
        .collect();
    assert_eq!(&all, list(&want["all"]));
    assert_eq!(
        grammar_id("cobol").unwrap_err().to_string(),
        text(&want["unknownGrammar"])
    );
}
