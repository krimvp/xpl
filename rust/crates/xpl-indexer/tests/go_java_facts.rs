//! The Go and Java packs against the TypeScript packs, on files instead of snippets.
//!
//! A corpus is a directory of source files and two golden files TypeScript wrote for it:
//!
//! - `<name>.facts.json` (`tests/golden/facts.mts`): per file what `extract` returned and what
//!   `classifySite` answered at the start of every site;
//! - `<name>.extras.json` (`tests/golden/go-java/extras.mts`): `offByDefault`, `packageName` and
//!   `resolveModule` per file, the symbols `buildIndex` assembled from the drafts, and what the Go pack's
//!   `inferRefs` was given and returned.
//!
//! Every file must come out equal, as JSON. The committed corpora are `tests/golden/go-java/edge.tree.json`
//! (written for this test: non-ASCII and astral text before code, CRLF, BOM, duplicate names, syntax errors,
//! every shape the packs name) and the `go-jobrunner` and `java-jobrunner` fixtures.
//! `tests/golden/go-java/corpus.sh` builds the big ones (part of the Go standard library, three Java
//! libraries, damaged copies of the committed files and of a few real ones, any checkout it is given) below
//! `rust/target/go-java-corpus/`; the last test compares them and says so when they are not there.

mod common;

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{json, Value};
use xpl_core::util::js_slice;
use xpl_core::{split_lines, FileLanguage, FilePath, Reference};
use xpl_indexer::files::read_utf8;
use xpl_indexer::languages::types::{FileFacts, InferRefsInput, LanguagePack, SymbolDraft};
use xpl_indexer::languages::GO_PACK;
use xpl_indexer::parse::{parse_file, ParserPool};
use xpl_indexer::repo::SourceRepoView;
use xpl_indexer::resolve::heuristic::ResolverFile;
use xpl_indexer::symbols::{assemble_symbols, SymbolEntry, SymbolLookup};

/// A directory of sources and the two files TypeScript wrote for it.
struct Corpus {
    name: String,
    root: PathBuf,
    facts: PathBuf,
    extras: PathBuf,
}

#[derive(Default)]
struct Tally {
    /// Files in the golden.
    rows: usize,
    /// Files whose bytes are the ones TypeScript read.
    compared: usize,
    equal: usize,
    /// `path: what differs first`, for the files that are not equal.
    different: Vec<String>,
    inferred: usize,
}

fn to_json<T: serde::Serialize>(value: &T) -> Value {
    serde_json::to_value(value).expect("serializes")
}

fn read_json(path: &Path) -> Value {
    let text =
        fs::read_to_string(path).unwrap_or_else(|error| panic!("{}: {error}", path.display()));
    serde_json::from_str(&text).unwrap_or_else(|error| panic!("{}: {error}", path.display()))
}

/// Where two values first differ, as a path into them; `None` when they are equal.
fn first_difference(ours: &Value, theirs: &Value, at: &str) -> Option<String> {
    if ours == theirs {
        return None;
    }
    match (ours, theirs) {
        (Value::Array(a), Value::Array(b)) => {
            for (i, (x, y)) in a.iter().zip(b).enumerate() {
                if let Some(found) = first_difference(x, y, &format!("{at}[{i}]")) {
                    return Some(found);
                }
            }
            Some(format!(
                "{at}: {} items, TypeScript has {}; first extra: {}",
                a.len(),
                b.len(),
                a.get(b.len()).or(b.get(a.len())).unwrap_or(&Value::Null)
            ))
        }
        (Value::Object(a), Value::Object(b)) => {
            for (key, x) in a {
                match b.get(key) {
                    Some(y) => {
                        if let Some(found) = first_difference(x, y, &format!("{at}.{key}")) {
                            return Some(found);
                        }
                    }
                    None => return Some(format!("{at}.{key}: only here: {x}")),
                }
            }
            let missing = b.keys().find(|key| !a.contains_key(*key));
            Some(format!("{at}: lacks {missing:?}"))
        }
        _ => Some(format!("{at}: {ours} but TypeScript has {theirs}")),
    }
}

/// The drafts the build assembles. It checks a draft's `identifier` against the source first and leaves out a
/// declaration whose identifier does not spell its name (`normalizeProvider`: "identifier does not name the
/// declaration"). The Java pack gives such a draft where the parser made up a missing name: `Outer.` with
/// the identifier on whatever stands there.
fn kept_by_the_build(facts: &FileFacts, lines: &[&str]) -> Vec<SymbolDraft> {
    facts
        .symbols
        .iter()
        .filter(|draft| {
            let Some(identifier) = &draft.identifier else {
                return true;
            };
            let name = draft.path.rsplit('.').next().unwrap_or("");
            identifier.start_line == identifier.end_line
                && js_slice(
                    lines[identifier.start_line as usize - 1],
                    identifier.start_col - 1,
                    Some(identifier.end_col),
                ) == name
        })
        .cloned()
        .collect()
}

fn compare(corpus: &Corpus) -> Tally {
    let facts_golden = read_json(&corpus.facts);
    let extras = read_json(&corpus.extras);
    let root = corpus.root.to_str().expect("a UTF-8 path");
    let repo_files: Vec<FilePath> = serde_json::from_value(extras["repo"].clone()).unwrap();
    let repo = SourceRepoView::new(root, &repo_files, None);
    let built: Vec<&str> = extras["built"]
        .as_array()
        .unwrap()
        .iter()
        .map(|path| path.as_str().unwrap())
        .collect();
    let all_entries: Vec<SymbolEntry> = serde_json::from_value(extras["entries"].clone()).unwrap();
    let mut entries_of: HashMap<&str, Vec<Value>> = HashMap::new();
    for (entry, raw) in all_entries
        .iter()
        .zip(extras["entries"].as_array().unwrap())
    {
        // The build adds the provider's name and the checked identifier after it assembled the symbols.
        let mut raw = common::ts_facts(raw.clone());
        raw["symbol"]
            .as_object_mut()
            .unwrap()
            .shift_remove("provider");
        raw.as_object_mut().unwrap().shift_remove("identifier");
        entries_of
            .entry(entry.symbol.file.as_str())
            .or_default()
            .push(raw);
    }

    let pool = ParserPool::new();
    let mut tally = Tally::default();
    let mut extracted: HashMap<String, FileFacts> = HashMap::new();
    for (path, row) in facts_golden.as_object().unwrap() {
        tally.rows += 1;
        let Ok(bytes) = fs::read(corpus.root.join(path)) else {
            continue;
        };
        if common::short_sha(&bytes) != row["sha"].as_str().unwrap() {
            continue;
        }
        tally.compared += 1;
        let text = read_utf8(&bytes);
        let language: FileLanguage = serde_json::from_value(row["language"].clone()).unwrap();
        let parsed = parse_file(&pool, path, language, &text)
            .unwrap_or_else(|error| panic!("{path}: {error:?}"))
            .unwrap_or_else(|| panic!("{path}: no pack"));
        let ctx = parsed.ctx();
        let pack = parsed.pack;
        assert_eq!(pack.id(), row["pack"].as_str().unwrap(), "{path}");
        let facts = pack
            .extract(&ctx)
            .unwrap_or_else(|error| panic!("{path}: {error:?}"));

        let mut difference = first_difference(
            &to_json(&facts),
            &common::ts_facts(row["facts"].clone()),
            "facts",
        );
        // Values compare without the order of keys; the pack's own data is also written in TypeScript's order.
        if difference.is_none() && facts.data.is_some() {
            let ours = serde_json::to_string(&facts.data).unwrap();
            let theirs = serde_json::to_string(&row["facts"]["data"]).unwrap();
            if ours != theirs {
                difference = Some("facts.data: the keys are in another order".to_string());
            }
        }
        if difference.is_none() {
            for site in row["classified"].as_array().unwrap() {
                let (line, col) = (site[0].as_i64().unwrap(), site[1].as_i64().unwrap());
                let ours = pack
                    .classify_site(&ctx, line, col)
                    .map_or(Value::Null, |classified| to_json(&classified));
                difference = first_difference(
                    &ours,
                    &common::ts_facts(site[2].clone()),
                    &format!("classified {line}:{col}"),
                );
                if difference.is_some() {
                    break;
                }
            }
        }
        if difference.is_none() && built.contains(&path.as_str()) {
            let lines = split_lines(&text);
            let ours: Vec<Value> =
                assemble_symbols(path, &lines, &kept_by_the_build(&facts, &lines))
                    .entries
                    .iter()
                    .map(to_json)
                    .collect();
            let theirs = entries_of.get(path.as_str()).cloned().unwrap_or_default();
            difference = first_difference(&Value::Array(ours), &Value::Array(theirs), "entries");
        }
        if difference.is_none() {
            let extra = &extras["files"][path];
            let ours = match pack.id() {
                "go" => json!({ "offByDefault": pack.off_by_default(path, &repo) }),
                _ => json!({ "packageName": pack.package_name(path, &repo) }),
            };
            let mut theirs = extra.clone();
            theirs.as_object_mut().unwrap().shift_remove("modules");
            difference = first_difference(&ours, &theirs, "extras");
            for module in extra["modules"].as_array().unwrap() {
                if difference.is_some() {
                    break;
                }
                let spec = module[0].as_str().unwrap();
                difference = first_difference(
                    &to_json(&pack.resolve_module(spec, path, &repo)),
                    &module[1],
                    &format!("resolveModule({spec})"),
                );
            }
        }
        match difference {
            None => tally.equal += 1,
            Some(what) => tally.different.push(format!("{path}: {what}")),
        }
        extracted.insert(path.clone(), facts);
    }

    // The implicit `implements` pass of Go, with TypeScript's entries and refs and this port's facts.
    let infer = &extras["infer"];
    if !infer.is_null() {
        let paths: Vec<String> = serde_json::from_value(infer["files"].clone()).unwrap();
        if paths.iter().all(|path| extracted.contains_key(path)) {
            let files: Vec<ResolverFile> = paths
                .iter()
                .map(|path| {
                    let facts = extracted.remove(path).unwrap();
                    ResolverFile {
                        path: path.clone(),
                        language: FileLanguage::Go,
                        pack: &GO_PACK,
                        sites: facts.sites,
                        imports: facts.imports,
                        type_facts: facts.type_facts,
                        exports: facts.exports,
                        data: facts.data,
                    }
                })
                .collect();
            let refs: Vec<Reference> = serde_json::from_value(infer["refs"].clone()).unwrap();
            let lookup = SymbolLookup::new(&all_entries);
            let ours = GO_PACK.infer_refs(&InferRefsInput {
                files: &files,
                entries: &all_entries,
                lookup: &lookup,
                repo: &repo,
                refs: &refs,
            });
            tally.inferred = ours.len();
            if let Some(what) = first_difference(&to_json(&ours), &infer["output"], "inferRefs") {
                tally.different.push(format!("(the whole corpus): {what}"));
            }
        } else {
            eprintln!(
                "{}: some Go files changed since the golden was written, inferRefs is not compared",
                corpus.name
            );
        }
    }
    eprintln!(
        "{}: {} files compared, {} equal, {} inferred refs ({} files of the golden changed or are gone)",
        corpus.name,
        tally.compared,
        tally.equal,
        tally.inferred,
        tally.rows - tally.compared
    );
    tally
}

fn assert_equal(tally: &Tally, name: &str) {
    assert!(
        tally.different.is_empty(),
        "{name}: {} of {} files differ from TypeScript:\n{}",
        tally.compared - tally.equal,
        tally.compared,
        tally
            .different
            .iter()
            .take(30)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
    assert_eq!(tally.equal, tally.compared, "{name}");
}

fn committed(name: &str, root: PathBuf) -> Corpus {
    let dir = common::golden_dir().join("go-java");
    Corpus {
        name: name.to_string(),
        root,
        facts: dir.join(format!("{name}.facts.json")),
        extras: dir.join(format!("{name}.extras.json")),
    }
}

#[test]
fn the_edge_files_come_out_as_in_typescript() {
    let tree = common::unpack_tree("go-java/edge");
    let corpus = committed("edge", tree.root.clone());
    let tally = common::on_big_stack(move || compare(&corpus));
    assert_equal(&tally, "edge");
    // These files are this test's own: a changed one needs a new golden (corpus.sh --committed).
    assert_eq!(
        tally.compared, tally.rows,
        "an edge file changed since its golden was written"
    );
    assert!(
        tally.rows >= 60 && tally.inferred >= 14,
        "{} files, {} refs",
        tally.rows,
        tally.inferred
    );
}

/// A fixture file that changed since the golden was written is left out, and said so on stderr.
#[test]
fn the_go_fixture_comes_out_as_in_typescript() {
    let corpus = committed(
        "go-jobrunner",
        common::repo_root().join("fixtures/go-jobrunner"),
    );
    let tally = common::on_big_stack(move || compare(&corpus));
    assert_equal(&tally, "go-jobrunner");
    assert!(
        tally.compared > 0,
        "every file of the fixture changed: run corpus.sh --committed"
    );
}

#[test]
fn the_java_fixture_comes_out_as_in_typescript() {
    let corpus = committed(
        "java-jobrunner",
        common::repo_root().join("fixtures/java-jobrunner"),
    );
    let tally = common::on_big_stack(move || compare(&corpus));
    assert_equal(&tally, "java-jobrunner");
    assert!(
        tally.compared > 0,
        "every file of the fixture changed: run corpus.sh --committed"
    );
}

/// The corpora `tests/golden/go-java/corpus.sh` builds (XPL_GO_JAVA_CORPUS, or `rust/target/go-java-corpus`):
/// one directory each, with `src/`, `facts.json` and `extras.json`. They are too big to commit.
#[test]
fn real_go_and_java_code_comes_out_as_in_typescript() {
    let dir = std::env::var("XPL_GO_JAVA_CORPUS").map_or_else(
        |_| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/go-java-corpus"),
        PathBuf::from,
    );
    let mut corpora: Vec<Corpus> = fs::read_dir(&dir)
        .into_iter()
        .flatten()
        .filter_map(|entry| {
            let path = entry.ok()?.path();
            let corpus = Corpus {
                name: path.file_name()?.to_str()?.to_string(),
                root: path.join("src"),
                facts: path.join("facts.json"),
                extras: path.join("extras.json"),
            };
            (corpus.facts.is_file() && corpus.extras.is_file()).then_some(corpus)
        })
        .collect();
    if corpora.is_empty() {
        eprintln!(
            "skipped: no corpus in {}. Build them with rust/crates/xpl-indexer/tests/golden/go-java/corpus.sh",
            dir.display()
        );
        return;
    }
    corpora.sort_by(|a, b| a.name.cmp(&b.name));
    let tallies = common::on_big_stack(move || {
        corpora
            .iter()
            .map(|corpus| (corpus.name.clone(), compare(corpus)))
            .collect::<Vec<_>>()
    });
    for (name, tally) in &tallies {
        assert_equal(tally, name);
        assert!(tally.compared > 0, "{name}: nothing compared");
    }
}
