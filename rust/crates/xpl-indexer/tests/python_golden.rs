//! The Python pack against what the TypeScript pack answered for the same files.
//!
//! `tests/golden/python/regenerate.sh` wrote two files per corpus: `<name>.json` (`../facts.mts`: the facts of
//! each file and `classifySite` at the start of each site) and `<name>-extra.json` (`extra.mts`:
//! `classifySite` at every position, `resolveModule` and `submoduleSpec`). A file is equal when all of it is.

mod common;

use std::fs;
use std::path::{Path, PathBuf};

use common::{
    classified_at_sites, classified_everywhere, golden_dir, on_big_stack, repo_root, short_sha,
    ts_facts, unpack_tree, with_tree,
};
use indexmap::IndexSet;
use serde_json::{json, Value};
use xpl_core::util::json_stringify;
use xpl_core::FileLanguage;
use xpl_indexer::files::{language_for_path, read_utf8};
use xpl_indexer::languages::types::LanguagePack;
use xpl_indexer::languages::PYTHON_PACK;
use xpl_indexer::repo::SourceRepoView;

fn golden(name: &str) -> Option<Value> {
    let text = fs::read_to_string(golden_dir().join("python").join(name)).ok()?;
    Some(serde_json::from_str(&text).unwrap_or_else(|error| panic!("{name}: {error}")))
}

fn strings(value: &Value) -> Vec<String> {
    value
        .as_array()
        .unwrap_or_else(|| panic!("a list, not {value}"))
        .iter()
        .map(|item| item.as_str().expect("a string").to_string())
        .collect()
}

/// What a comparison found: how many files there were, how many had changed since the golden was written
/// (a corpus outside the repository), and what differs in the rest.
struct Outcome {
    files: usize,
    changed: usize,
    different: Vec<String>,
    sites: usize,
    rows: usize,
    modules: usize,
}

/// The module specifiers `extra.mts` resolves for the file at position `i` of `python`.
fn specs_of(facts: &Value, python: &[String], i: usize) -> IndexSet<String> {
    let mut specs: IndexSet<String> = IndexSet::new();
    let list = |key: &str| facts[key].as_array().cloned().unwrap_or_default();
    for binding in list("imports") {
        specs.insert(binding["module"].as_str().unwrap().to_string());
    }
    for fact in list("exports") {
        if let Some(module) = fact["module"].as_str() {
            specs.insert(module.to_string());
        }
    }
    for site in list("sites") {
        if site["kind"] == "import" {
            specs.insert(site["name"].as_str().unwrap().to_string());
        }
    }
    let other = &python[(i * 7 + 3) % python.len()];
    let other = other
        .strip_suffix(".py")
        .or_else(|| other.strip_suffix(".pyi"))
        .unwrap_or(other);
    let other = other.strip_suffix("/__init__").unwrap_or(other);
    let parts: Vec<&str> = other.split('/').collect();
    for k in 0..parts.len() {
        specs.insert(parts[k..].join("."));
    }
    let last = parts[parts.len() - 1];
    for spec in [
        ".".to_string(),
        "..".to_string(),
        "...".to_string(),
        format!(".{last}"),
        format!("..{last}"),
        format!(" {last} "),
        format!("{last}."),
        format!("{last}-x"),
        String::new(),
    ] {
        specs.insert(spec);
    }
    specs
}

/// Compare the Python pack with the two goldens of one corpus. `read` gives the bytes of a file of the corpus.
/// `hashed`: the corpus stores a hash of its `classified` rows, not the rows.
fn compare(name: &str, read: impl Fn(&str) -> Option<Vec<u8>>, hashed: bool) -> Outcome {
    let facts = golden(&format!("{name}.json")).expect("the facts golden");
    let extra = golden(&format!("{name}-extra.json")).expect("the extra golden");
    let files = strings(&extra["files"]);
    let python: Vec<String> = files
        .iter()
        .filter(|path| language_for_path(path) == FileLanguage::Python)
        .cloned()
        .collect();
    let view = SourceRepoView::new("/corpus", &files, None);
    let rows = facts.as_object().expect("an object");
    assert_eq!(
        rows.keys().collect::<Vec<_>>(),
        python.iter().collect::<Vec<_>>(),
        "{name}: both goldens list the same Python files"
    );
    let mut outcome = Outcome {
        files: rows.len(),
        changed: 0,
        different: Vec::new(),
        sites: 0,
        rows: 0,
        modules: 0,
    };
    for (i, (path, row)) in rows.iter().enumerate() {
        let more = &extra["python"][path];
        let Some(bytes) = read(path).filter(|bytes| short_sha(bytes) == row["sha"]) else {
            outcome.changed += 1;
            continue;
        };
        assert_eq!(row["sha"], more["sha"], "{path}: one file, two goldens");
        let source = read_utf8(&bytes);
        let mut differs: Vec<String> = Vec::new();
        with_tree(path, &source, Some(FileLanguage::Python), |ctx, pack| {
            assert_eq!(pack.id(), "python");
            let got = pack.extract(ctx).expect("extract");
            let want = ts_facts(row["facts"].clone());
            let got_json = serde_json::to_value(&got).unwrap();
            if got_json != want {
                for key in [
                    "symbols",
                    "sites",
                    "imports",
                    "typeFacts",
                    "exports",
                    "warnings",
                    "data",
                ] {
                    if got_json.get(key) != want.get(key) {
                        differs.push(format!("facts.{key}"));
                    }
                }
            }
            let at_sites: Vec<Value> = classified_at_sites(ctx, pack, &got);
            let want_at_sites: Vec<Value> = row["classified"]
                .as_array()
                .unwrap()
                .iter()
                .map(|site| json!([site[0], site[1], ts_facts(site[2].clone())]))
                .collect();
            if at_sites != want_at_sites {
                differs.push("classified at the sites".to_string());
            }
            outcome.sites += got.sites.len();

            let everywhere = classified_everywhere(ctx, pack);
            outcome.rows += everywhere.len();
            let same = if hashed {
                let text = json_stringify(&Value::Array(everywhere.clone()));
                more["classified"]
                    == json!({ "rows": everywhere.len(), "sha": short_sha(text.as_bytes()) })
            } else {
                more["classified"] == Value::Array(everywhere)
            };
            if !same {
                differs.push("classified at every position".to_string());
            }

            let modules: Vec<Value> = specs_of(&want, &python, i)
                .into_iter()
                .map(|spec| {
                    let found = PYTHON_PACK.resolve_module(&spec, path, &view);
                    json!([spec, found])
                })
                .collect();
            outcome.modules += modules.len();
            if more["modules"] != Value::Array(modules) {
                differs.push("modules".to_string());
            }
            let submodules: Vec<Value> = want["imports"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|binding| binding.get("importedName").is_some())
                .map(|binding| {
                    let module = binding["module"].as_str().unwrap();
                    let imported = binding["importedName"].as_str().unwrap();
                    let spec = PYTHON_PACK.submodule_spec(module, imported);
                    let found = match &spec {
                        Some(spec) => PYTHON_PACK.resolve_module(spec, path, &view),
                        None => Vec::new(),
                    };
                    json!([module, imported, spec, found])
                })
                .collect();
            if more["submodules"] != Value::Array(submodules) {
                differs.push("submodules".to_string());
            }
        });
        if !differs.is_empty() {
            outcome
                .different
                .push(format!("{path}: {}", differs.join(", ")));
        }
    }
    outcome
}

fn report(name: &str, outcome: &Outcome) {
    let compared = outcome.files - outcome.changed;
    eprintln!(
        "{name}: {compared} files compared, {} equal ({} sites, {} classified runs, {} module \
         specifiers; {} files changed since the golden was written)",
        compared - outcome.different.len(),
        outcome.sites,
        outcome.rows,
        outcome.modules,
        outcome.changed,
    );
    assert!(
        outcome.different.is_empty(),
        "{name}: {} of {compared} files differ from TypeScript:\n{}",
        outcome.different.len(),
        outcome.different.join("\n")
    );
}

fn read_below(root: PathBuf) -> impl Fn(&str) -> Option<Vec<u8>> {
    move |path| fs::read(root.join(path)).ok()
}

/// How many `.py` and `.pyi` files there are below `dir`.
fn python_files_below(dir: &Path) -> usize {
    let mut count = 0;
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            count += python_files_below(&path);
        } else if language_for_path(&path.to_string_lossy()) == FileLanguage::Python {
            count += 1;
        }
    }
    count
}

#[test]
fn the_fixture_gives_what_typescript_gives() {
    let outcome = compare(
        "fixture",
        read_below(repo_root().join("fixtures/py-jobrunner")),
        false,
    );
    assert_eq!((outcome.files, outcome.changed), (9, 0));
    report("fixtures/py-jobrunner", &outcome);
}

#[test]
fn the_edge_files_give_what_typescript_gives() {
    let tree = unpack_tree("python/edge");
    let outcome = compare("edge", read_below(tree.root.clone()), false);
    // the edge tree and its goldens are committed together: every file has a golden, and no golden is stale
    assert_eq!(
        (outcome.files, outcome.changed),
        (python_files_below(&tree.root), 0),
        "run tests/golden/python/regenerate.sh"
    );
    report("tests/golden/python/edge.tree.json", &outcome);
}

/// Real code: part of the standard library and of the installed packages of the machine that ran
/// `tests/golden/python/regenerate.sh --corpus`. The goldens are too big to commit, and the sources belong
/// to that machine's Python, so the test has nothing to compare elsewhere.
#[test]
fn a_corpus_of_real_code_gives_what_typescript_gives() {
    let Some(roots) = golden("corpus-roots.json") else {
        eprintln!(
            "skipped: tests/golden/python/corpus.json is not there. \
             Run tests/golden/python/regenerate.sh --corpus to compare with real code"
        );
        return;
    };
    let read = move |path: &str| {
        let (root, rest) = path.split_once('/')?;
        fs::read(PathBuf::from(roots[root].as_str()?).join(rest)).ok()
    };
    let outcome = on_big_stack(move || compare("corpus", read, true));
    assert!(
        outcome.files - outcome.changed >= 100,
        "{} files, {} changed since: run regenerate.sh --corpus again",
        outcome.files,
        outcome.changed
    );
    report("the corpus", &outcome);
}
