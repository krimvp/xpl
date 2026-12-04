//! Compares the draft engine (`control_blocks.rs`, `outside.rs`, `draft.rs`) with what TypeScript answered on the
//! same code: `tests/golden/draft/<fixture>.json` for the seven fixtures (committed), and
//! `tests/golden/draft/outside/<name>.json` for bigger repositories (git ignores them; `tests/golden/draft.sh`
//! writes them, and a test skips a corpus whose files are gone).
//!
//! Each file holds the arguments of every call and the answer, so a test calls the Rust function with the same
//! arguments and compares. A patch is compared as text, key order included: `xpl draft` prints it.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{json, Value};
use xpl_cli::control_blocks::{control_blocks_of, LineRange};
use xpl_cli::outside::{
    declared_entry, declared_library, find_outside_systems, imports_of, is_library, own_modules,
    readme_usage, workspace_parents, DeclaredKey, Family,
};
use xpl_core::{FileLanguage, IndexModel, SymbolIndex, TextCache};
use xpl_indexer::parse::ParserPool;

fn golden_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden/draft")
}

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..")
}

/// One golden file and the code it was made from.
pub struct Corpus {
    pub name: String,
    pub golden: Value,
    pub root: PathBuf,
    pub model: IndexModel,
}

impl Corpus {
    pub fn texts(&self) -> TextCache<'_> {
        let root = self.root.clone();
        TextCache::new(move |file| {
            fs::read(root.join(file))
                .ok()
                .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
        })
    }
}

/// Every golden file whose code is here: the fixtures from the repository, the others from where `draft.sh` put
/// them.
pub fn corpora() -> Vec<Corpus> {
    let mut out = Vec::new();
    let mut paths: Vec<PathBuf> = Vec::new();
    for dir in [golden_dir(), golden_dir().join("outside")] {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        let mut found: Vec<PathBuf> = entries
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.extension().is_some_and(|x| x == "json"))
            .collect();
        found.sort();
        paths.extend(found);
    }
    for path in paths {
        let golden: Value =
            serde_json::from_str(&fs::read_to_string(&path).expect("golden file")).expect("JSON");
        let name = golden["name"].as_str().expect("name").to_string();
        let fixture = repo_root().join("fixtures").join(&name);
        let (root, index) = if name.ends_with("-jobrunner") && fixture.is_dir() {
            (
                fixture,
                repo_root().join(format!(
                    "rust/crates/xpl-core/tests/golden/{name}.index.json"
                )),
            )
        } else {
            (
                PathBuf::from(golden["root"].as_str().expect("root")),
                PathBuf::from(golden["index"].as_str().expect("index")),
            )
        };
        let Ok(text) = fs::read_to_string(&index) else {
            eprintln!("skipped {name}: no index at {}", index.display());
            continue;
        };
        let index: SymbolIndex = serde_json::from_str(&text).expect("an index");
        out.push(Corpus {
            name,
            golden,
            root,
            model: IndexModel::new(index),
        });
    }
    out
}

/// Counts calls and keeps the first differences.
#[derive(Default)]
pub struct Tally {
    pub calls: usize,
    pub equal: usize,
    pub diffs: Vec<String>,
}

impl Tally {
    pub fn check(&mut self, what: impl FnOnce() -> String, actual: &Value, expected: &Value) {
        self.calls += 1;
        if actual == expected {
            self.equal += 1;
        } else if self.diffs.len() < 12 {
            self.diffs.push(format!(
                "{}\n  rust:       {}\n  typescript: {}",
                what(),
                cut(&actual.to_string()),
                cut(&expected.to_string())
            ));
        }
    }

    /// Compares the JSON text: key order counts.
    pub fn check_text(&mut self, what: impl FnOnce() -> String, actual: &Value, expected: &Value) {
        self.calls += 1;
        let (a, e) = (actual.to_string(), expected.to_string());
        if a == e {
            self.equal += 1;
        } else if self.diffs.len() < 12 {
            let at = a
                .char_indices()
                .zip(e.chars())
                .find(|((_, x), y)| x != y)
                .map_or(a.len().min(e.len()), |((i, _), _)| i);
            let from = floor(&a, at.saturating_sub(200));
            self.diffs.push(format!(
                "{}\n  rust:       …{}\n  typescript: …{}",
                what(),
                cut(&a[from..]),
                cut(e.get(from..).unwrap_or(&e))
            ));
        }
    }

    pub fn report(&self, section: &str) {
        eprintln!(
            "{section}: {} calls compared, {} equal",
            self.calls, self.equal
        );
        assert!(
            self.diffs.is_empty(),
            "{section}: {} of {} calls differ from TypeScript:\n{}",
            self.calls - self.equal,
            self.calls,
            self.diffs.join("\n")
        );
    }
}

fn floor(text: &str, at: usize) -> usize {
    (0..=at.min(text.len()))
        .rev()
        .find(|i| text.is_char_boundary(*i))
        .unwrap_or(0)
}

fn cut(text: &str) -> &str {
    &text[..floor(text, 1200)]
}

/// `{ value }` or `{ error }`, as the golden script writes an answer.
pub fn answer<T: serde::Serialize, E: std::fmt::Display>(result: Result<T, E>) -> Value {
    match result {
        Ok(value) => {
            let value = serde_json::to_value(value).expect("serializable");
            json!({ "value": value })
        }
        Err(error) => json!({ "error": error.to_string() }),
    }
}

/// The recorded answer of a case: `value` or `error`.
pub fn recorded(case: &Value) -> Value {
    match case.get("error") {
        Some(error) => json!({ "error": error }),
        None => json!({ "value": case["value"] }),
    }
}

fn family(name: &str) -> Family {
    match name {
        "js" => Family::Js,
        "py" => Family::Py,
        "go" => Family::Go,
        _ => Family::Java,
    }
}

fn strings(value: &Value) -> Vec<String> {
    value
        .as_array()
        .map(|list| {
            list.iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

#[test]
fn control_blocks_match_typescript() {
    let mut tally = Tally::default();
    for corpus in corpora() {
        let texts = corpus.texts();
        let pool = ParserPool::new();
        for case in corpus.golden["control"].as_array().into_iter().flatten() {
            let file = case["file"].as_str().expect("file");
            let lines = LineRange {
                start: case["start"].as_i64().expect("start"),
                end: case["end"].as_i64().expect("end"),
            };
            let language: FileLanguage = corpus.model.file(file).expect("indexed").language;
            let source = texts.lines(file).expect("readable");
            let source: Vec<&str> = source.lines().collect();
            let actual = answer(control_blocks_of(
                &pool,
                file,
                language,
                &source.join("\n"),
                lines,
            ));
            tally.check(
                || {
                    format!(
                        "{}: control_blocks_of {file} {}-{}",
                        corpus.name, lines.start, lines.end
                    )
                },
                &actual,
                &recorded(case),
            );
        }
    }
    tally.report("control_blocks_of");
}

#[test]
fn outside_systems_match_typescript() {
    let mut tally = Tally::default();
    for corpus in corpora() {
        let texts = corpus.texts();
        let model = &corpus.model;
        let cases = &corpus.golden["outside"];
        let name = &corpus.name;
        let code_files = strings(&cases["codeFiles"]);
        let code: HashSet<&str> = code_files.iter().map(String::as_str).collect();
        let is_code = |path: &str| code.contains(path);

        for case in cases["imports"].as_array().into_iter().flatten() {
            let file = case["file"].as_str().expect("file");
            let lines = texts.lines(file).expect("readable");
            let lines: Vec<&str> = lines.lines().collect();
            let actual = serde_json::to_value(imports_of(
                &lines,
                family(case["family"].as_str().expect("family")),
            ))
            .expect("JSON");
            tally.check(
                || format!("{name}: imports_of {file}"),
                &actual,
                &case["imports"],
            );
        }
        let own = own_modules(model, &texts);
        tally.check(
            || format!("{name}: own_modules"),
            &json!(own),
            &cases["ownModules"],
        );
        tally.check(
            || format!("{name}: find_outside_systems"),
            &answer(find_outside_systems(model, &texts, &is_code, usize::MAX)),
            &recorded(&cases["findOutsideSystems"]),
        );
        tally.check(
            || format!("{name}: find_outside_systems, 6 sites"),
            &answer(find_outside_systems(model, &texts, &is_code, 6)),
            &recorded(&cases["findOutsideSystems6"]),
        );
        tally.check(
            || format!("{name}: is_library"),
            &json!(is_library(model, &texts, &code_files)),
            &cases["isLibrary"],
        );
        tally.check(
            || format!("{name}: declared_library"),
            &json!(declared_library(model, &texts)),
            &cases["declaredLibrary"],
        );
        tally.check(
            || format!("{name}: workspace_parents"),
            &json!(workspace_parents(&texts)),
            &cases["workspaceParents"],
        );
        for case in cases["readmeUsage"].as_array().into_iter().flatten() {
            let file = case["file"].as_str().expect("file");
            let lines: Vec<String> = texts
                .lines(file)
                .map(|t| t.lines().map(str::to_string).collect())
                .unwrap_or_default();
            tally.check(
                || format!("{name}: readme_usage {file}"),
                &json!(readme_usage(&lines, &own)),
                &case["usage"],
            );
        }
        for case in cases["declaredEntry"].as_array().into_iter().flatten() {
            let keys: Vec<DeclaredKey> = strings(&case["keys"])
                .iter()
                .map(|k| match k.as_str() {
                    "bin" => DeclaredKey::Bin,
                    "exports" => DeclaredKey::Exports,
                    "main" => DeclaredKey::Main,
                    _ => DeclaredKey::ProjectScripts,
                })
                .collect();
            let actual = answer(declared_entry(model, &texts, &is_code, &keys).map(|found| {
                found.map(|e| {
                    let mut entry = json!({ "file": e.file, "key": e.key, "how": e.how });
                    if let Some(name) = e.name {
                        entry["name"] = json!(name);
                    }
                    entry["symbol"] = json!(e.symbol.id);
                    entry
                })
            }));
            tally.check(
                || format!("{name}: declared_entry {:?}", case["keys"]),
                &actual,
                &recorded(case),
            );
        }
    }
    tally.report("outside");
}
