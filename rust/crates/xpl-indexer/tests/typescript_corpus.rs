//! The TypeScript pack against TypeScript's own answers, on whole files.
//!
//! For every file of a corpus the test compares, as JSON:
//!
//! - `extract` with what TypeScript's pack extracted (`tests/golden/facts.mts`);
//! - `classify_site` at the start of every site of those facts (the same file), and at the start of every
//!   word and quote and a few positions outside the text (`tests/golden/typescript-answers.mts`);
//! - `resolve_module` for every module the file imports or exports from, and a few no file names (the same
//!   file), over a repository view of the corpus;
//! - the parent of every node as `ts_scope::Parents` has it with the parent the tree gives.
//!
//! Two corpora are committed: `tests/golden/typescript-sample/` (the cases a real repository rarely has) and
//! the `ts-jobrunner` fixture. `tests/golden/typescript-corpus.sh` writes the same for whole repositories
//! into `rust/target/typescript-corpus/`; the last test here compares them and skips when they are not there.

mod common;

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;
use xpl_core::{FileLanguage, FilePath};
use xpl_indexer::files::read_utf8;
use xpl_indexer::languages::ts_scope::Parents;
use xpl_indexer::parse::{parse_file, ParserPool};
use xpl_indexer::repo::SourceRepoView;
use xpl_indexer::syntax::Node;

/// What comparing one corpus found.
#[derive(Default)]
struct Outcome {
    files: usize,
    equal: usize,
    positions: usize,
    modules: usize,
    nodes: usize,
    differences: Vec<String>,
}

fn read_json(path: &Path) -> Value {
    let text = fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// Where two JSON values first differ, as a path and the two values there.
fn first_difference(path: &str, ours: &Value, theirs: &Value) -> Option<String> {
    if ours == theirs {
        return None;
    }
    match (ours, theirs) {
        (Value::Array(a), Value::Array(b)) => {
            for (i, (x, y)) in a.iter().zip(b).enumerate() {
                if let Some(found) = first_difference(&format!("{path}[{i}]"), x, y) {
                    return Some(found);
                }
            }
            Some(format!(
                "{path}: {} items in Rust, {} in TypeScript; the first extra one: {}",
                a.len(),
                b.len(),
                a.get(b.len()).or(b.get(a.len())).unwrap_or(&Value::Null)
            ))
        }
        (Value::Object(a), Value::Object(b)) => {
            for (key, x) in a {
                match b.get(key) {
                    Some(y) => {
                        if let Some(found) = first_difference(&format!("{path}.{key}"), x, y) {
                            return Some(found);
                        }
                    }
                    None => return Some(format!("{path}.{key}: only in Rust: {x}")),
                }
            }
            let missing = b.keys().find(|key| !a.contains_key(*key));
            missing.map(|key| format!("{path}.{key}: only in TypeScript: {}", b[key]))
        }
        _ => Some(format!("{path}: Rust {ours}, TypeScript {theirs}")),
    }
}

/// The positions `typescript-answers.mts` asks at: the start of every word and every quote, and a few
/// outside the text. Columns count UTF-16 code units.
fn positions_of(lines: &[&str]) -> Vec<(i64, i64)> {
    let word = |code: u16| {
        code > 127
            || (48..=57).contains(&code)
            || (65..=90).contains(&code)
            || (97..=122).contains(&code)
            || code == 95
            || code == 36
            || code == 35
    };
    let quote = |code: u16| code == 34 || code == 39 || code == 96;
    let mut positions = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        let mut in_word = false;
        for (j, code) in line.encode_utf16().enumerate() {
            let is_word = word(code);
            if (is_word && !in_word) || quote(code) {
                positions.push((i as i64 + 1, j as i64 + 1));
            }
            in_word = is_word;
        }
    }
    let last = lines.len() as i64;
    let width = lines.first().map_or(0, |line| line.encode_utf16().count()) as i64;
    positions.extend([
        (0, 0),
        (0, 1),
        (1, 0),
        (1, width + 1),
        (1, width + 5),
        (last + 1, 1),
        (last + 5, 3),
    ]);
    positions
}

/// The number of nodes below `root`, after checking the parent of each.
fn check_parents(file: &str, root: Node<'_>) -> usize {
    let parents = Parents::of_tree(root);
    assert!(
        parents.parent(root).is_none(),
        "{file}: the root has no parent"
    );
    let mut count = 1;
    let mut stack = vec![root];
    while let Some(node) = stack.pop() {
        for child in node.children() {
            count += 1;
            assert!(
                parents.parent(child) == child.parent(),
                "{file}: the parent of the {} at {} is the {:?} in the table and the {:?} in the tree",
                child.kind(),
                child.start_index(),
                parents.parent(child).map(|p| (p.kind(), p.start_index())),
                child.parent().map(|p| (p.kind(), p.start_index())),
            );
            stack.push(child);
        }
    }
    count
}

/// Compare every file of `facts` and of `answers` with what the pack gives for the sources in `dir`.
fn compare(dir: &Path, facts: &Value, answers: &Value) -> Outcome {
    let mut outcome = Outcome::default();
    let pool = ParserPool::new();
    let dense = answers["rows"].as_object().expect("an object");
    let files: Vec<FilePath> = serde_json::from_value(answers["files"].clone()).unwrap();
    let repo = SourceRepoView::new(dir.to_str().unwrap(), &files, None);
    for (path, row) in facts.as_object().expect("an object") {
        if row["pack"] != "typescript" {
            continue;
        }
        outcome.files += 1;
        let abs = dir.join(path);
        let bytes = fs::read(&abs).unwrap_or_else(|e| panic!("{}: {e}", abs.display()));
        assert_eq!(
            common::short_sha(&bytes),
            row["sha"].as_str().unwrap(),
            "{path} is not the file TypeScript read: write the golden files again \
             (tests/golden/typescript-corpus.sh)"
        );
        let source = read_utf8(&bytes);
        let language: FileLanguage = serde_json::from_value(row["language"].clone()).unwrap();
        let parsed = parse_file(&pool, path, language, &source)
            .unwrap_or_else(|e| panic!("{path}: {e}"))
            .expect("a pack");
        let ctx = parsed.ctx();
        let mut found: Vec<String> = Vec::new();

        let extracted = parsed
            .pack
            .extract(&ctx)
            .unwrap_or_else(|e| panic!("{path}: {e}"));
        let ours = serde_json::to_value(&extracted).unwrap();
        let theirs = common::ts_facts(row["facts"].clone());
        found.extend(first_difference("facts", &ours, &theirs));

        let classified = |line: i64, col: i64| {
            let site = parsed.pack.classify_site(&ctx, line, col);
            serde_json::to_value(site).unwrap()
        };
        for item in row["classified"].as_array().unwrap() {
            let (line, col) = (item[0].as_i64().unwrap(), item[1].as_i64().unwrap());
            let theirs = common::ts_facts(item[2].clone());
            found.extend(first_difference(
                &format!("classify_site({line}, {col})"),
                &classified(line, col),
                &theirs,
            ));
            outcome.positions += 1;
        }

        let dense_row = dense
            .get(path)
            .unwrap_or_else(|| panic!("{path}: no answers at every word"));
        assert_eq!(dense_row["sha"], row["sha"], "{path}");
        for item in dense_row["resolved"].as_array().unwrap() {
            let spec = item[0].as_str().unwrap();
            let ours = parsed.pack.resolve_module(spec, path, &repo);
            found.extend(first_difference(
                &format!("resolve_module({spec:?})"),
                &serde_json::to_value(&ours).unwrap(),
                &item[1],
            ));
            outcome.modules += 1;
        }
        let mut answers = dense_row["classified"]
            .as_array()
            .unwrap()
            .iter()
            .peekable();
        let positions = positions_of(ctx.lines);
        assert_eq!(
            positions.len() as u64,
            dense_row["positions"].as_u64().unwrap(),
            "{path}: the positions TypeScript asked at"
        );
        for (line, col) in positions {
            let theirs = match answers.peek() {
                Some(answer) if answer[0] == line && answer[1] == col => {
                    common::ts_facts(answers.next().unwrap()[2].clone())
                }
                _ => Value::Null,
            };
            found.extend(first_difference(
                &format!("classify_site({line}, {col})"),
                &classified(line, col),
                &theirs,
            ));
            outcome.positions += 1;
        }
        assert!(answers.next().is_none(), "{path}: an answer at no position");

        outcome.nodes += check_parents(path, ctx.tree.root_node());

        if found.is_empty() {
            outcome.equal += 1;
        } else {
            let more = found.len() - 1;
            outcome
                .differences
                .push(format!("{path}: {} (and {more} more)", found[0]));
        }
    }
    outcome
}

fn assert_equal(name: &str, outcome: &Outcome) {
    eprintln!(
        "{name}: {} files compared, {} equal; {} positions classified, {} modules resolved, {} parents checked",
        outcome.files, outcome.equal, outcome.positions, outcome.modules, outcome.nodes
    );
    assert!(
        outcome.differences.is_empty(),
        "{name}: {} of {} files differ from TypeScript:\n{}",
        outcome.differences.len(),
        outcome.files,
        outcome.differences.join("\n")
    );
}

#[test]
fn the_edge_sample_gives_what_typescript_gives() {
    let golden = common::golden_dir();
    let outcome = compare(
        &golden.join("typescript-sample"),
        &common::expected("typescript-sample.facts.json"),
        &common::expected("typescript-sample.answers.json"),
    );
    assert_equal("typescript-sample", &outcome);
    assert!(outcome.files >= 30, "{} files", outcome.files);
}

#[test]
fn the_jobrunner_fixture_gives_what_typescript_gives() {
    let outcome = compare(
        &common::repo_root().join("fixtures/ts-jobrunner"),
        &common::expected("typescript-jobrunner.facts.json"),
        &common::expected("typescript-jobrunner.answers.json"),
    );
    assert_equal("ts-jobrunner", &outcome);
    assert_eq!(outcome.files, 8);
}

/// Where `tests/golden/typescript-corpus.sh` writes: XPL_TS_CORPUS, or `rust/target/typescript-corpus`.
fn corpus_dir() -> PathBuf {
    match std::env::var("XPL_TS_CORPUS") {
        Ok(dir) => PathBuf::from(dir),
        Err(_) => Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/typescript-corpus"),
    }
}

#[test]
fn whole_repositories_give_what_typescript_gives() {
    let dir = corpus_dir();
    let mut names: Vec<String> = fs::read_dir(&dir)
        .into_iter()
        .flatten()
        .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
        .filter_map(|name| name.strip_suffix(".facts.json").map(str::to_string))
        .collect();
    names.sort();
    if names.is_empty() {
        eprintln!(
            "skipped: no corpus in {}. Write one with \
             rust/crates/xpl-indexer/tests/golden/typescript-corpus.sh",
            dir.display()
        );
        return;
    }
    let mut failed = Vec::new();
    for name in names {
        let outcome = compare(
            &dir.join(&name),
            &read_json(&dir.join(format!("{name}.facts.json"))),
            &read_json(&dir.join(format!("{name}.answers.json"))),
        );
        eprintln!(
            "{name}: {} files compared, {} equal; {} positions classified, {} modules resolved, {} parents checked",
            outcome.files, outcome.equal, outcome.positions, outcome.modules, outcome.nodes
        );
        failed.extend(
            outcome
                .differences
                .into_iter()
                .map(|d| format!("{name}/{d}")),
        );
    }
    assert!(
        failed.is_empty(),
        "{} files differ from TypeScript:\n{}",
        failed.len(),
        failed.join("\n")
    );
}
