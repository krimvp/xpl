//! Port of `packages/core/test/short-text.test.ts`, then every export of lint.rs compared with TypeScript
//! (`tests/golden/lint.cases.json`, and `xpl.lint.json` where `regenerate.sh` wrote it). The lint tests of
//! `live.test.ts` are at the end of `tests/live.rs`.
//!
//! A test of TypeScript's `it.each` is one test here, with its rows in a loop.

mod common;

use std::collections::BTreeMap;
use std::fs;
use std::time::Instant;

use common::{golden_dir, read_index, repo_root, small_index, Differences};
use serde_json::{json, Value};
use xpl_core::util::json_stringify;
use xpl_core::{
    code_like, code_like_title, hash_text, is_literal, lint_explainer, quiet_text, short_text,
    Error, Explainer, ExplainerModel, IndexModel, LintResult, SymbolIndex, ABSOLUTE_IDIOMS,
    ABSOLUTE_WORDS, FILLER_WORDS, LINT_LIMITS, LINT_RULES, TOOL_WORDS,
};

// ─── short-text.test.ts ─────────────────────────────────────────────────────────────────────────

#[test]
fn short_text_what_a_box_an_arrow_a_list_or_a_title_shows_of_a_text() {
    for (text, shown) in [
        // a draft's placeholder that names the code: the name, marked as not written
        (
            "TODO: 1-3 plain words for this part (now: worker)",
            "worker (TODO)",
        ),
        (
            "TODO: 2-5 plain words for this file (now: anchors.ts)",
            "anchors.ts (TODO)",
        ),
        (
            "TODO: the condition, in a few words (now: `if (job.attempts < max)`)",
            "if (job.attempts < max) (TODO)",
        ),
        (
            "TODO: what this map shows, in plain words (now: the files of src/node)",
            "the files of src/node (TODO)",
        ),
        // one that does not: the mark alone, never the instruction or its example
        (
            "TODO: 1-4 words: what they do with it (for example: sends requests)",
            "TODO",
        ),
        ("TODO: what this part is for, as a plain statement", "TODO"),
        // written words before the placeholder stay
        (
            "Where to go next: TODO: where a newcomer starts reading, as a plain statement",
            "Where to go next: TODO",
        ),
    ] {
        assert_eq!(short_text(text), shown, "{text}");
    }
}

#[test]
fn short_text_a_written_text_shows_as_it_is() {
    for text in [
        "Job queue",
        "Reads the settings",
        // not a placeholder: a word that holds TODO, and TODO as code
        "TODO_LIST handling",
        "Collects `TODO` comments (now: grep)",
    ] {
        assert_eq!(short_text(text), text);
    }
}

#[test]
fn quiet_text_the_same_on_a_live_page_where_nobody_writes_no_mark() {
    for (text, shown) in [
        (
            "TODO: 1-3 plain words for this part (now: bus.ts)",
            "bus.ts",
        ),
        (
            "Where to go next: TODO: where a newcomer starts",
            "Where to go next:",
        ),
        // nothing known: nothing shown, for the caller's own words
        (
            "TODO: one line: what this part does (3 code files), in plain words.",
            "",
        ),
        ("Job queue", "Job queue"),
    ] {
        assert_eq!(quiet_text(text), shown, "{text}");
    }
}

// ─── lint.rs against TypeScript ─────────────────────────────────────────────────────────────────

fn golden(name: &str) -> Value {
    let path = golden_dir().join(name);
    let text = fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

fn list<'v>(value: &'v Value, key: &str) -> &'v Vec<Value> {
    value[key]
        .as_array()
        .unwrap_or_else(|| panic!("a list {key}"))
}

fn explainer_of(value: Value) -> Explainer {
    Explainer::from_value(value).expect("an explainer is an object")
}

fn index_of(value: &Value) -> IndexModel {
    IndexModel::new(serde_json::from_value::<SymbolIndex>(value.clone()).expect("an index"))
}

/// `lintAnswer` of golden.mts: `{ result }` or `{ throws }`.
fn answer(result: &Result<LintResult, Error>) -> Value {
    match result {
        Ok(result) => json!({ "result": serde_json::to_value(result).expect("JSON") }),
        Err(error) => json!({ "throws": error.message }),
    }
}

fn lint(explainer: &Explainer, index: Option<&IndexModel>) -> Result<LintResult, Error> {
    match index {
        Some(index) => lint_explainer(explainer, Some(&ExplainerModel::new(explainer, index))),
        None => lint_explainer(explainer, None),
    }
}

/// The text of a JSON value without U+FFFD and characters past U+FFFF. Where TypeScript cut a quote inside a
/// surrogate pair, golden.mts made the half a U+FFFD and marked the answer `lossy`; Rust cuts before the pair
/// (PORTING.md, Decision 4), and so trims a space before the pair that TypeScript keeps before the half. The
/// space goes with the U+FFFD.
fn without_pairs(value: &Value) -> String {
    let mut out = String::new();
    for c in json_stringify(value).chars() {
        if c == '\u{FFFD}' {
            out.truncate(out.trim_end().len());
        } else if (c as u32) <= 0xFFFF {
            out.push(c);
        }
    }
    out
}

/// Findings per rule, over every answer compared.
#[derive(Default)]
struct Counts {
    rules: BTreeMap<String, usize>,
    throws: usize,
    lossy: usize,
}

impl Counts {
    fn add(&mut self, result: &Result<LintResult, Error>) {
        match result {
            Ok(result) => {
                for finding in &result.findings {
                    let rule = serde_json::to_value(finding.rule).expect("a rule");
                    *self
                        .rules
                        .entry(rule.as_str().expect("a name").to_string())
                        .or_default() += 1;
                }
            }
            Err(_) => self.throws += 1,
        }
    }
}

/// Compares what Rust answers with what TypeScript answered: the whole answer, its digest (`lintDigest`: the hash
/// of the result's JSON and its findings per rule), or "same" as `plain`.
fn compare(
    differ: &mut Differences,
    counts: &mut Counts,
    what: &dyn Fn() -> String,
    actual: &Result<LintResult, Error>,
    expected: &Value,
) {
    counts.add(actual);
    let rust = answer(actual);
    if let Some(hash) = expected.get("hash") {
        let actual_hash = match actual {
            Ok(_) => Value::String(
                hash_text(&json_stringify(&rust["result"]))
                    .as_str()
                    .to_string(),
            ),
            Err(_) => rust.clone(),
        };
        differ.same_text(
            || format!("{} (digest; rules {})", what(), expected["rules"]),
            &actual_hash,
            hash,
        );
        if actual_hash != *hash {
            eprintln!("{}: rust answered {rust}", what());
        }
    } else if expected.get("lossy") == Some(&Value::Bool(true)) {
        counts.lossy += 1;
        let (rust, ts) = (
            without_pairs(&rust["result"]),
            without_pairs(&expected["result"]),
        );
        // where the two part, to read in a long answer
        let at = rust
            .chars()
            .zip(ts.chars())
            .take_while(|(a, b)| a == b)
            .count()
            .saturating_sub(60);
        let from = |text: &str| text.chars().skip(at).take(160).collect::<String>();
        differ.same_text(
            || format!("{} (lossy, from character {at})", what()),
            &Value::String(from(&rust)),
            &Value::String(from(&ts)),
        );
    } else {
        differ.same_text(what, &rust, expected);
    }
}

/// `applyEdits` of golden.mts: `["set", path, value]` and `["delete", path]` on a copy, as JavaScript does them
/// on parsed JSON, then read back through JSON (a set past the end of a list leaves `null`s before it).
fn apply_edits(base: &Value, edits: &[Value]) -> Value {
    let mut out = base.clone();
    for edit in edits {
        let edit = edit.as_array().expect("an edit");
        let path = edit[1].as_array().expect("a path");
        let (last, parents) = path.split_last().expect("a path is not empty");
        let mut at = Some(&mut out);
        for key in parents {
            at = at.and_then(|value| match (value, key) {
                (Value::Array(items), Value::Number(n)) => items.get_mut(n.as_u64()? as usize),
                (Value::Object(map), Value::String(k)) => map.get_mut(k),
                (Value::Object(map), Value::Number(n)) => map.get_mut(&n.to_string()),
                _ => None,
            });
        }
        let Some(at) = at else { continue };
        match (edit[0].as_str(), at, last) {
            (Some("set"), Value::Array(items), Value::Number(n)) => {
                let i = n.as_u64().expect("an index") as usize;
                if i >= items.len() {
                    items.resize(i + 1, Value::Null);
                }
                items[i] = edit[2].clone();
            }
            (Some("set"), Value::Object(map), key) => {
                let key = match key {
                    Value::String(k) => k.clone(),
                    other => other.to_string(),
                };
                map.insert(key, edit[2].clone());
            }
            (Some("delete"), Value::Array(items), Value::Number(n)) => {
                let i = n.as_u64().expect("an index") as usize;
                if i < items.len() {
                    items.remove(i);
                }
            }
            (Some("delete"), Value::Object(map), key) => {
                let key = match key {
                    Value::String(k) => k.clone(),
                    other => other.to_string(),
                };
                map.shift_remove(&key);
            }
            // a named property of a list: JSON drops it
            _ => {}
        }
    }
    out
}

/// The explainers the golden file names as a base: a committed explainer (the file, checked by its hash, and
/// the golden index), or a guide of `tests/golden/live/<file>` with that file's index.
struct Bases {
    live: BTreeMap<String, Value>,
    indexes: BTreeMap<String, IndexModel>,
}

impl Bases {
    fn new() -> Bases {
        Bases {
            live: BTreeMap::new(),
            indexes: BTreeMap::new(),
        }
    }

    fn get(&mut self, base: &Value) -> (Value, &IndexModel) {
        if let Some(file) = base["live"].as_str() {
            let live = self
                .live
                .entry(file.to_string())
                .or_insert_with(|| golden(&format!("live/{file}")));
            let guide = base["guide"].as_u64().expect("a guide") as usize;
            let explainer = live["guides"][guide]["explainer"].clone();
            let index = self
                .indexes
                .entry(format!("live/{file}"))
                .or_insert_with(|| index_of(&live["index"][0]));
            return (explainer, index);
        }
        let path = base["file"].as_str().expect("a file");
        let text =
            fs::read_to_string(repo_root().join(path)).unwrap_or_else(|e| panic!("{path}: {e}"));
        assert_eq!(
            Some(hash_text(&text).as_str()),
            base["hash"].as_str(),
            "{path} changed after lint.cases.json was written: run tests/golden/regenerate.sh --cases"
        );
        let name = base["index"].as_str().expect("an index file");
        let index = self.indexes.entry(name.to_string()).or_insert_with(|| {
            let text = fs::read_to_string(golden_dir().join(name)).expect("a golden index");
            IndexModel::new(read_index(&text))
        });
        (serde_json::from_str(&text).expect("JSON"), index)
    }
}

fn print_counts(what: &str, counts: &Counts) {
    eprintln!(
        "{what}: {} answers threw, {} lossy; findings per rule: {:?}",
        counts.throws, counts.lossy, counts.rules
    );
}

#[test]
fn has_the_constants_of_typescript() {
    let expected = &golden("lint.cases.json")["constants"][0];
    let rules: serde_json::Map<String, Value> = LINT_RULES
        .iter()
        .map(|(rule, name)| {
            let rule = serde_json::to_value(rule).expect("a rule");
            (rule.as_str().expect("a name").to_string(), json!(name))
        })
        .collect();
    common::assert_same_json(&Value::Object(rules), &expected["rules"], "LINT_RULES");
    let l = LINT_LIMITS;
    let limits = json!({
        "sentenceWords": l.sentence_words, "averageWords": l.average_words,
        "summaryMinSentences": l.summary_min_sentences, "summarySentences": l.summary_sentences,
        "quoteChars": l.quote_chars, "repeatShare": l.repeat_share, "repeatMinWords": l.repeat_min_words,
        "noteWords": l.note_words, "elementSummarySentences": l.element_summary_sentences,
        "elementSummaryWords": l.element_summary_words, "detailParagraphWords": l.detail_paragraph_words,
        "passiveClauses": l.passive_clauses, "mapLabelWords": l.map_label_words,
        "mapSummaryChars": l.map_summary_chars, "titleWords": l.title_words, "tourEndsSteps": l.tour_ends_steps,
        "concepts": l.concepts, "duplicateMinWords": l.duplicate_min_words, "noteCodeNames": l.note_code_names,
        "architectureCodeNames": l.architecture_code_names, "summaryCodeNames": l.summary_code_names,
        "tourSteps": l.tour_steps, "mapBoxes": l.map_boxes, "titleSentenceChars": l.title_sentence_chars,
        "farRangeLines": l.far_range_lines, "placesPerFile": l.places_per_file, "stepRanges": l.step_ranges,
        "tourMaps": l.tour_maps, "tourPaths": l.tour_paths, "talkNoteChars": l.talk_note_chars,
        "tourMapBoxes": l.tour_map_boxes, "edgesPerBox": l.edges_per_box,
        "sequenceParticipants": l.sequence_participants, "flowSteps": l.flow_steps,
        "designMinBoxes": l.design_min_boxes, "designBoxes": l.design_boxes, "designParts": l.design_parts,
    });
    // the same keys in the same order, and the same numbers (40 and 40.0 alike)
    let expected_limits = expected["limits"].as_object().expect("the limits");
    let limits = limits.as_object().expect("an object");
    assert_eq!(
        limits.keys().collect::<Vec<_>>(),
        expected_limits.keys().collect::<Vec<_>>()
    );
    for (key, value) in limits {
        assert_eq!(value.as_f64(), expected_limits[key].as_f64(), "{key}");
    }
    let words = |pairs: &[(&str, &str)]| -> Value {
        Value::Object(
            pairs
                .iter()
                .map(|(word, hint)| (word.to_string(), json!(hint)))
                .collect(),
        )
    };
    common::assert_same_json(&words(FILLER_WORDS), &expected["filler"], "FILLER_WORDS");
    common::assert_same_json(&words(TOOL_WORDS), &expected["tool"], "TOOL_WORDS");
    common::assert_same_json(
        &json!(ABSOLUTE_WORDS),
        &expected["absolute"],
        "ABSOLUTE_WORDS",
    );
    let idioms: Vec<Value> = ABSOLUTE_IDIOMS
        .iter()
        .map(|idiom| match idiom.only {
            Some(only) => json!({ "phrase": idiom.phrase, "only": only }),
            None => json!({ "phrase": idiom.phrase }),
        })
        .collect();
    common::assert_same_json(&json!(idioms), &expected["idioms"], "ABSOLUTE_IDIOMS");
}

#[test]
fn lints_the_committed_explainers_and_the_live_guides_as_typescript_does() {
    let cases = golden("lint.cases.json");
    let (mut differ, mut counts, mut bases) =
        (Differences::default(), Counts::default(), Bases::new());
    for case in list(&cases, "explainers") {
        let (value, index) = bases.get(&case["base"]);
        let explainer = explainer_of(value);
        let with_model = case["model"] == true;
        let actual = lint(&explainer, with_model.then_some(index));
        let mut expected = case.clone();
        let expected = expected.as_object_mut().expect("a case");
        expected.shift_remove("base");
        expected.shift_remove("model");
        compare(
            &mut differ,
            &mut counts,
            &|| format!("{} (model: {with_model})", case["base"]),
            &actual,
            &Value::Object(expected.clone()),
        );
    }
    print_counts("committed explainers and live guides", &counts);
    differ.finish();
}

#[test]
fn lints_seeded_variants_of_them_as_typescript_does() {
    let cases = golden("lint.cases.json");
    let (mut differ, mut counts, mut bases) =
        (Differences::default(), Counts::default(), Bases::new());
    for case in list(&cases, "variants") {
        let (value, index) = bases.get(&case["base"]);
        let explainer = explainer_of(apply_edits(&value, list(case, "edits")));
        let what = |model: bool| move || format!("seed {} (model: {model})", case["seed"]);
        let plain = lint(&explainer, None);
        compare(
            &mut differ,
            &mut counts,
            &what(false),
            &plain,
            &case["answer"],
        );
        let expected = match &case["model"] {
            Value::String(same) if same == "same" => &case["answer"],
            other => other,
        };
        let with_model = lint(&explainer, Some(index));
        compare(&mut differ, &mut counts, &what(true), &with_model, expected);
    }
    print_counts("variants", &counts);
    // every rule, a few times
    for (rule, _) in LINT_RULES {
        let name = serde_json::to_value(rule).expect("a rule");
        let name = name.as_str().expect("a name");
        assert!(
            counts.rules.get(name).copied().unwrap_or(0) >= 5,
            "the variants trigger {name} only {:?} times",
            counts.rules.get(name)
        );
    }
    differ.finish();
}

#[test]
fn lints_explainers_with_malformed_entries_as_typescript_does() {
    let cases = golden("lint.cases.json");
    let live_cases = golden("live.cases.json");
    let small = small_index();
    let (mut differ, mut counts) = (Differences::default(), Counts::default());
    for case in list(&cases, "odd") {
        let value = match case["liveCase"].as_u64() {
            Some(i) => live_cases["guides"][i as usize]["explainer"].clone(),
            None => case["explainer"].clone(),
        };
        let explainer = explainer_of(value);
        let name = case["name"].as_str().expect("a name");
        compare(
            &mut differ,
            &mut counts,
            &|| format!("{name} (no model)"),
            &lint(&explainer, None),
            &case["answer"],
        );
        let expected = match &case["model"] {
            Value::String(same) if same == "same" => &case["answer"],
            other => other,
        };
        compare(
            &mut differ,
            &mut counts,
            &|| format!("{name} (small index)"),
            &lint(&explainer, Some(&small)),
            expected,
        );
    }
    print_counts("malformed explainers", &counts);
    differ.finish();
}

#[test]
fn reads_texts_as_typescript_does() {
    let cases = golden("lint.cases.json");
    let mut differ = Differences::default();
    for case in list(&cases, "texts") {
        let text = case["text"].as_str().expect("a text");
        let actual = json!({
            "text": text,
            "codeLike": code_like(text),
            "codeLikeTitle": code_like_title(text),
            "isLiteral": is_literal(text),
            "shortText": short_text(text),
            "quietText": quiet_text(text),
        });
        differ.same_text(|| format!("{text:?}"), &actual, case);
    }
    differ.finish();
}

#[test]
fn answers_every_call_of_the_cli_lint_test_as_typescript_does() {
    let cases = golden("lint.cases.json");
    let captured = &list(&cases, "captured")[0];
    let indexes: Vec<IndexModel> = list(captured, "indexes").iter().map(index_of).collect();
    let (mut differ, mut counts) = (Differences::default(), Counts::default());
    for (i, call) in list(captured, "calls").iter().enumerate() {
        let what = || format!("call {i} of {:?}: {}", call["test"], call["fn"]);
        match call["fn"].as_str() {
            Some("lintExplainer") => {
                let explainer = explainer_of(call["explainer"].clone());
                let actual = match call["model"].as_object() {
                    None => lint_explainer(&explainer, None),
                    Some(model) => {
                        let index = &indexes[model["index"].as_u64().expect("an index") as usize];
                        let other = model["explainer"]
                            .is_object()
                            .then(|| explainer_of(model["explainer"].clone()));
                        let of = other.as_ref().unwrap_or(&explainer);
                        lint_explainer(&explainer, Some(&ExplainerModel::new(of, index)))
                    }
                };
                let mut expected = call.as_object().expect("a call").clone();
                for key in ["fn", "test", "explainer", "model"] {
                    expected.shift_remove(key);
                }
                compare(
                    &mut differ,
                    &mut counts,
                    &what,
                    &actual,
                    &Value::Object(expected),
                );
            }
            Some("codeLike") => {
                let text = call["text"].as_str().expect("a text");
                differ.same_text(what, &json!(code_like(text)), &call["result"]);
            }
            Some("isLiteral") => {
                let text = call["text"].as_str().expect("a text");
                differ.same_text(what, &json!(is_literal(text)), &call["result"]);
            }
            other => panic!("a call of {other:?}"),
        }
    }
    print_counts("calls of the CLI lint test", &counts);
    differ.finish();
}

/// xpl's own explainer over xpl's own index, with the time each implementation takes (the best of five runs; a
/// debug build is several times slower than `cargo test --release`). Skipped when `regenerate.sh` did not write
/// `xpl.lint.json` on this machine (git ignores it).
#[test]
fn lints_xpl_s_own_explainer_as_typescript_does() {
    if !golden_dir().join("xpl.lint.json").exists() {
        eprintln!("skipped: no tests/golden/xpl.lint.json");
        return;
    }
    let golden = golden("xpl.lint.json");
    let path = golden["explainer"][0].as_str().expect("a path");
    let text = fs::read_to_string(repo_root().join(path)).unwrap_or_else(|e| panic!("{path}: {e}"));
    assert_eq!(
        Some(hash_text(&text).as_str()),
        golden["explainer"][1].as_str(),
        "{path} changed after xpl.lint.json was written: run tests/golden/regenerate.sh --cases"
    );
    let explainer = explainer_of(serde_json::from_str(&text).expect("JSON"));
    let index_text =
        fs::read_to_string(golden_dir().join("xpl.index.json")).expect("xpl.index.json");
    let index = IndexModel::new(read_index(&index_text));
    let model = ExplainerModel::new(&explainer, &index);
    let (mut differ, mut counts) = (Differences::default(), Counts::default());
    for (i, model) in [None, Some(&model)].into_iter().enumerate() {
        let mut best = f64::MAX;
        let mut result = None;
        for _ in 0..5 {
            let start = Instant::now();
            result = Some(lint_explainer(&explainer, model));
            best = best.min(start.elapsed().as_secs_f64() * 1000.0);
        }
        let result = result.expect("a run");
        eprintln!(
            "xpl's explainer, model: {}: rust {best:.1} ms, typescript {:.1} ms",
            model.is_some(),
            golden["ms"][i].as_f64().expect("a time")
        );
        compare(
            &mut differ,
            &mut counts,
            &|| format!("xpl's explainer (model: {})", model.is_some()),
            &result,
            &golden["answers"][i],
        );
    }
    differ.finish();
}
