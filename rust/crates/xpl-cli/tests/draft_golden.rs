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

use serde_json::{json, Map, Value};
use xpl_cli::control_blocks::{control_blocks_of, ControlBlock, LineRange};
use xpl_cli::draft::{
    about_anchor, anchor_value, continue_step_ids, draft_change, draft_path, draft_problems,
    draft_repo, follow_forwards, is_main_symbol, method_order, not_product, signature,
    symbol_lines, Draft, DraftInput, PathEntry,
};
use xpl_cli::outside::{
    declared_entry, declared_library, find_outside_systems, imports_of, is_library, own_modules,
    readme_usage, workspace_parents, DeclaredKey, Family,
};
use xpl_core::{
    AnchorRole, ChangeRecord, Error, Explainer, FileLanguage, IndexModel, IndexedSymbol,
    SymbolIndex, TextCache,
};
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

    /// Adds the counts and differences of another tally.
    pub fn merge(&mut self, other: Tally) {
        self.calls += other.calls;
        self.equal += other.equal;
        for diff in other.diffs {
            if self.diffs.len() < 12 {
                self.diffs.push(diff);
            }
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

/// The base of the changes `draft.mts` made up: their base text is the head text (`gone/<file>` is `<file>`). A real
/// change reads its base with `git show` in the repository the golden file names.
const SYNTHETIC_BASE: &str = "0000000000000000000000000000000000000000";

fn explainer_of(corpus: &Corpus, key: &str) -> Explainer {
    match corpus.golden["draft"]["explainers"][key].as_str() {
        Some(path) => {
            let text = fs::read_to_string(corpus.root.join(path)).expect("the explainer");
            Explainer::from_value(serde_json::from_str(&text).expect("JSON")).expect("an object")
        }
        None => Explainer(Map::new()),
    }
}

fn draft_answer(result: Result<Draft, Error>, explainer: &Explainer, model: &IndexModel) -> Value {
    match result {
        Ok(draft) => {
            let problems = draft_problems(&draft, explainer, model);
            let mut continued = draft.patch.clone();
            let continued = match continue_step_ids(&mut continued, explainer) {
                Ok(()) => continued,
                Err(error) => json!({ "error": error.to_string() }),
            };
            json!({
                "value": serde_json::to_value(&draft).expect("JSON"),
                "problems": problems,
                "continued": continued,
            })
        }
        Err(error) => json!({ "error": error.to_string() }),
    }
}

fn recorded_draft(case: &Value) -> Value {
    match case.get("error") {
        Some(error) => json!({ "error": error }),
        None => json!({
            "value": case["value"],
            "problems": case["problems"],
            "continued": case["continued"],
        }),
    }
}

fn symbol<'m>(model: &'m IndexModel, id: &Value) -> &'m IndexedSymbol {
    model.symbol(id.as_str().expect("an id")).expect("indexed")
}

fn anchor_json(anchor: Option<xpl_core::AnchorInput>) -> Value {
    anchor.map_or(Value::Null, |a| anchor_value(&a))
}

#[test]
fn drafts_match_typescript() {
    let mut all = Tally::default();
    for corpus in corpora() {
        let Some(cases) = corpus.golden.get("draft") else {
            continue;
        };
        let mut tally = Tally::default();
        let name = &corpus.name;
        let model = &corpus.model;
        let root = corpus.root.clone();
        let read = move |file: &str| {
            fs::read(root.join(file))
                .ok()
                .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
        };
        let change_repo = cases["changeRepo"].as_str().map(PathBuf::from);
        let read_head = read.clone();
        let texts = TextCache::with_text_at(read.clone(), move |commit: &str, path: &str| {
            if commit == SYNTHETIC_BASE {
                return read_head(path.strip_prefix("gone/").unwrap_or(path));
            }
            // `gitShowReader`
            let output = std::process::Command::new("git")
                .args(["show", &format!("{commit}:./{path}")])
                .current_dir(change_repo.as_ref()?)
                .stderr(std::process::Stdio::null())
                .output()
                .ok()?;
            output
                .status
                .success()
                .then(|| String::from_utf8_lossy(&output.stdout).into_owned())
        });

        // the small functions
        let files: Vec<&str> = model.files().iter().map(|f| f.path.as_str()).collect();
        let not: Vec<&str> = files.iter().copied().filter(|f| not_product(f)).collect();
        tally.check(
            || format!("{name}: not_product"),
            &json!(not),
            &cases["notProduct"],
        );
        let mains: Vec<&str> = model
            .symbols()
            .iter()
            .filter(|s| is_main_symbol(model, s))
            .map(|s| s.id.as_str())
            .collect();
        tally.check(
            || format!("{name}: is_main_symbol"),
            &json!(mains),
            &cases["isMainSymbol"],
        );
        for case in cases["signature"].as_array().into_iter().flatten() {
            let sym = symbol(model, &case["id"]);
            tally.check_text(
                || format!("{name}: signature {}", sym.id),
                &anchor_json(signature(&texts, sym)),
                &case["value"],
            );
        }
        for case in cases["symbolLines"].as_array().into_iter().flatten() {
            let sym = symbol(model, &case["id"]);
            let (start, end) = (
                case["start"].as_i64().expect("start"),
                case["end"].as_i64().expect("end"),
            );
            tally.check_text(
                || format!("{name}: symbol_lines {} {start}-{end}", sym.id),
                &anchor_json(symbol_lines(&texts, sym, start, end, AnchorRole::Usage)),
                &case["value"],
            );
        }
        tally.check_text(
            || format!("{name}: about_anchor"),
            &anchor_json(about_anchor(model, &texts)),
            &cases["aboutAnchor"],
        );
        for case in cases["methodOrder"].as_array().into_iter().flatten() {
            let sym = symbol(model, &case["id"]);
            let order: Vec<&str> = method_order(model, sym)
                .iter()
                .map(|c| c.id.as_str())
                .collect();
            tally.check(
                || format!("{name}: method_order {}", sym.id),
                &json!(order),
                &case["order"],
            );
        }

        // the drafts
        for case in cases["repo"].as_array().into_iter().flatten() {
            let key = case["explainer"].as_str().expect("explainer");
            let explainer = explainer_of(&corpus, key);
            let input = DraftInput {
                explainer: &explainer,
                model,
                texts: &texts,
                commits: None,
            };
            tally.check_text(
                || format!("{name}: draft_repo on the {key} explainer"),
                &draft_answer(draft_repo(&input), &explainer, model),
                &recorded_draft(case),
            );
        }
        for (n, case) in cases["change"].as_array().into_iter().flatten().enumerate() {
            let key = case["explainer"].as_str().expect("explainer");
            let explainer = explainer_of(&corpus, key);
            let change: ChangeRecord =
                serde_json::from_value(case["change"].clone()).expect("a change");
            let input = DraftInput {
                explainer: &explainer,
                model,
                texts: &texts,
                commits: None,
            };
            tally.check_text(
                || {
                    format!(
                        "{name}: draft_change #{n} ({}..{}) on the {key} explainer",
                        change.base, change.head
                    )
                },
                &draft_answer(draft_change(&input, &change), &explainer, model),
                &recorded_draft(case),
            );
        }
        let pool = ParserPool::new();
        let blocks_of = |sym: &IndexedSymbol| -> Option<Vec<ControlBlock>> {
            let language = model.file(&sym.file)?.language;
            let lines = texts.lines(&sym.file)?;
            let source = lines.lines().collect::<Vec<_>>().join("\n");
            control_blocks_of(
                &pool,
                &sym.file,
                language,
                &source,
                LineRange {
                    start: sym.range.start_line,
                    end: sym.range.end_line,
                },
            )
            .ok()
        };
        let empty = Explainer(Map::new());
        for case in cases["path"].as_array().into_iter().flatten() {
            let key = case["explainer"].as_str().expect("explainer");
            let explainer = explainer_of(&corpus, key);
            let follow = DraftInput {
                explainer: &empty,
                model,
                texts: &texts,
                commits: None,
            };
            let mut entries: Vec<PathEntry> = Vec::new();
            for spec in case["entries"].as_array().into_iter().flatten() {
                let sym = symbol(model, &spec["symbol"]);
                let entry = PathEntry {
                    via: spec.get("via").map(|via| symbol(model, via)),
                    blocks: blocks_of(sym),
                    ..PathEntry::new(sym)
                };
                entries.push(follow_forwards(&follow, entry, &blocks_of).expect("an entry"));
            }
            let input = DraftInput {
                explainer: &explainer,
                model,
                texts: &texts,
                commits: None,
            };
            tally.check_text(
                || {
                    format!(
                        "{name}: draft_path {} on the {key} explainer",
                        case["entries"]
                    )
                },
                &draft_answer(draft_path(&input, &entries), &explainer, model),
                &recorded_draft(case),
            );
        }
        eprintln!(
            "draft, {name}: {} calls compared, {} equal",
            tally.calls, tally.equal
        );
        all.merge(tally);
    }
    all.report("draft");
}
