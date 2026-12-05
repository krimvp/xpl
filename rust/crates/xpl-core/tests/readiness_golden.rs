//! `readiness.rs` and `bundle.rs` against TypeScript: every call the unit tests of core and cli made
//! (`tests/golden/readiness.cases.json`, recorded by running them), the live guides, pages a hand can make,
//! and the committed explainers (`<name>.readiness.json`). See the block of the TypeScript recorder for what each holds.

mod common;

use std::time::Instant;

use common::*;
use serde_json::{json, Value};
use xpl_core::{
    artifact_identity, check_readiness, inject_bundle, parse_bundle, reresolve_explainer,
    serialize_bundle, view_content_statuses, Explainer, ExplainerModel, IndexModel,
    ReadinessOptions, ReadinessScope, ResolveOptions, SerializeOptions, SymbolIndex, TextCache,
    ViewerBundle,
};

/// The answer as the TypeScript recorder writes it: the value, or `{ throws }`.
fn answer<T: serde::Serialize>(result: Result<T, xpl_core::Error>) -> Value {
    match result {
        Ok(value) => serde_json::to_value(value).expect("JSON"),
        Err(error) => json!({ "throws": error.message }),
    }
}

fn explainer_of(value: &Value) -> Explainer {
    Explainer::from_value(value.clone()).expect("an explainer object")
}

fn index_of(value: &Value) -> SymbolIndex {
    serde_json::from_value(value.clone()).unwrap_or_else(|e| panic!("an index: {e}"))
}

fn bundle_of(value: &Value) -> ViewerBundle {
    value.as_object().expect("a bundle object").clone()
}

fn serialize_options(value: &Value) -> SerializeOptions {
    SerializeOptions {
        pack_index: value.get("packIndex") == Some(&Value::Bool(true)),
    }
}

/// `/<script id="xpl-data"[^>]*>([\s\S]*?)<\/script>/` of a page.
fn script_text(html: &str) -> Option<&str> {
    let start = html.find("<script id=\"xpl-data\"")?;
    let body = start + html[start..].find('>')? + 1;
    let end = body + html[body..].find("</script>")?;
    Some(&html[body..end])
}

/// A text cache over what a recorded call read: `texts` by file, `at` by `commit\0file`; `null` is no text.
fn recorded_texts<'a>(texts: &'a Value, at: &'a Value) -> TextCache<'a> {
    let head = move |file: &str| texts.get(file).and_then(Value::as_str).map(str::to_string);
    if at.is_null() {
        TextCache::new(head)
    } else {
        TextCache::with_text_at(head, move |commit: &str, file: &str| {
            at.get(format!("{commit}\0{file}"))
                .and_then(Value::as_str)
                .map(str::to_string)
        })
    }
}

/// `parse_bundle`'s answer; a text that is no JSON is compared by whether both throw (the message is
/// V8's in TypeScript, see the header of bundle.rs).
fn parse_answer(text: &str) -> Value {
    answer(parse_bundle(text))
}

fn same_parse(diff: &mut Differences, what: impl Fn() -> String, text: &str, expected: &Value) {
    let actual = parse_answer(text);
    if serde_json::from_str::<Value>(text).is_err() {
        diff.same(
            what,
            &json!(actual.get("throws").is_some()),
            &json!(expected.get("throws").is_some()),
        );
    } else {
        diff.carried(what, &actual, expected);
    }
}

#[test]
fn every_recorded_call_answers_as_typescript_does() {
    let cases = readiness_cases();
    let calls = cases["calls"].as_array().expect("calls");
    let mut diff = Differences::default();
    let mut pages: Vec<Option<String>> = vec![None; calls.len()];
    let mut counts: std::collections::BTreeMap<&str, usize> = Default::default();
    for (n, call) in calls.iter().enumerate() {
        let function = call["fn"].as_str().expect("a function");
        *counts.entry(function).or_default() += 1;
        let what = || {
            format!(
                "call {n}: {function} of {} > {}",
                call["file"], call["test"]
            )
        };
        let expected = &call["answer"];
        match function {
            "checkReadiness" => {
                let model = IndexModel::new(index_of(&call["index"]));
                let texts = recorded_texts(&call["texts"], &call["at"]);
                let actual = answer(check_readiness(
                    &explainer_of(&call["explainer"]),
                    &model,
                    &texts,
                    &readiness_options(&call["options"]),
                ));
                diff.carried(what, &actual, expected);
            }
            "artifactIdentity" => {
                let actual = json!(artifact_identity(
                    &explainer_of(&call["explainer"]),
                    &index_of(&call["index"])
                ));
                diff.carried(what, &actual, expected);
            }
            "viewContentStatuses" => {
                let explainer = explainer_of(&call["explainer"]);
                let index = IndexModel::new(index_of(&call["index"]));
                let model = ExplainerModel::new(&explainer, &index);
                diff.carried(what, &answer(view_content_statuses(&model)), expected);
            }
            "serializeBundle" => {
                let actual = answer(serialize_bundle(
                    &bundle_of(&call["bundle"]),
                    &serialize_options(&call["options"]),
                ));
                diff.carried(what, &actual, expected);
            }
            "injectBundle" => {
                let page = inject_bundle(
                    call["html"].as_str().expect("html"),
                    &bundle_of(&call["bundle"]),
                    &serialize_options(&call["options"]),
                );
                if let Ok(page) = &page {
                    pages[n] = Some(page.clone());
                }
                diff.carried(what, &answer(page), expected);
            }
            "parseBundle" => {
                let text = match &call["text"] {
                    Value::String(text) => text.clone(),
                    from => {
                        let k = from["fromInject"].as_u64().expect("a call") as usize;
                        let page = pages[k].as_deref().expect("the page of an earlier call");
                        script_text(page).expect("a bundle script").to_string()
                    }
                };
                same_parse(&mut diff, what, &text, expected);
            }
            other => panic!("no function {other}"),
        }
    }
    eprintln!("{counts:?}");
    assert!(diff.seen() > 200, "{} calls", diff.seen());
    diff.finish();
}

#[test]
fn the_live_guides_answer_as_typescript_does() {
    let cases = readiness_cases();
    let mut diff = Differences::default();
    let mut files: std::collections::HashMap<String, Value> = Default::default();
    for case in cases["live"].as_array().expect("live") {
        let name = case["live"].as_str().expect("a file");
        let kept = files.entry(name.to_string()).or_insert_with(|| {
            let path = golden_dir().join("live").join(name);
            serde_json::from_str(&std::fs::read_to_string(&path).expect("a live guide"))
                .expect("JSON")
        });
        let guide = &kept["guides"][case["guide"].as_u64().expect("a guide") as usize];
        let explainer = explainer_of(&guide["explainer"]);
        let index = IndexModel::new(index_of(&kept["index"][0]));
        let texts = &kept["texts"][0];
        let base = guide["explainer"]["change"]["base"].as_str();
        let head_base = case["base"] == "head";
        let reader = TextCache::with_text_at(
            |file| texts.get(file).and_then(Value::as_str).map(str::to_string),
            |commit, file| {
                (head_base && Some(commit) == base)
                    .then(|| texts.get(file).and_then(Value::as_str).map(str::to_string))
                    .flatten()
            },
        );
        let what = || format!("{name} guide {} base {}", case["guide"], case["base"]);
        let options = ReadinessOptions {
            require_review: true,
            ..ReadinessOptions::new(ReadinessScope::Workspace)
        };
        diff.carried(
            what,
            &answer(check_readiness(&explainer, &index, &reader, &options)),
            &case["answer"],
        );
        let model = ExplainerModel::new(&explainer, &index);
        diff.carried(
            || format!("{name} guide {} statuses", case["guide"]),
            &answer(view_content_statuses(&model)),
            &case["statuses"],
        );
    }
    assert!(diff.seen() >= 60);
    diff.finish();
}

#[test]
fn pages_a_hand_can_make_are_read_as_typescript_reads_them() {
    let cases = readiness_cases();
    let mut diff = Differences::default();
    for case in cases["parse"].as_array().expect("parse") {
        let text = case[0].as_str().expect("a text");
        same_parse(&mut diff, || format!("parseBundle({text})"), text, &case[1]);
    }
    assert!(diff.seen() > 70);
    diff.finish();
}

/// Texts V8 reads with its legacy date parser, which the port does not have (see the header of bundle.rs).
const LEGACY_DATES: [&str; 1] = ["2026-10-4"];

#[test]
fn created_at_is_a_time_where_date_parse_reads_one() {
    let cases = readiness_cases();
    let mut diff = Differences::default();
    for case in cases["dates"].as_array().expect("dates") {
        let text = case[0].as_str().expect("a text");
        let page = json!({
            "schema": xpl_core::BUNDLE_SCHEMA,
            "explainer": {},
            "index": {},
            "files": {},
            "publication": {
                "current": {
                    "version": "version-a",
                    "createdAt": text,
                    "commits": { "index": "commit" },
                    "identity": { "explainerHash": "hash", "sourceHash": "source" },
                    "includedSource": { "head": [], "base": [] },
                },
                "previous": [],
            },
        });
        let finite = parse_bundle(&page.to_string()).is_ok();
        if LEGACY_DATES.contains(&text) {
            assert!(
                !finite && case[1] == true,
                "{text} is no longer a known difference"
            );
            continue;
        }
        diff.same(|| format!("Date.parse({text:?})"), &json!(finite), &case[1]);
    }
    diff.finish();
}

#[test]
fn the_committed_explainers_answer_as_typescript_does() {
    let mut diff = Differences::default();
    for golden in golden_readiness() {
        let name = &golden.name;
        let answers = &golden.answers;
        diff.same_text(
            || format!("{name}: artifactIdentity"),
            &json!(artifact_identity(&golden.explainer, &golden.index)),
            &answers["identity"][0],
        );
        let model = ExplainerModel::new(&golden.explainer, &golden.model);
        diff.carried(
            || format!("{name}: viewContentStatuses"),
            &answer(view_content_statuses(&model)),
            &answers["statuses"][0],
        );
        let options: Vec<ReadinessOptions> = answers["options"]
            .as_array()
            .expect("options")
            .iter()
            .map(readiness_options)
            .collect();
        let mut ms = f64::INFINITY;
        for row in answers["readiness"].as_array().expect("rows") {
            let reader = row[0].as_str().expect("a reader");
            let fresh = row[1] == true;
            let o = row[2].as_u64().expect("options") as usize;
            let texts = TextCache::new(|file| golden.read(reader, file));
            let checked = if fresh {
                let opts = ResolveOptions {
                    index_path: golden.explainer.0["index"]["path"]
                        .as_str()
                        .filter(|path| !path.is_empty())
                        .map(str::to_string),
                };
                let (fresh, _) =
                    reresolve_explainer(&golden.explainer, &golden.model, &texts, &opts)
                        .expect("re-resolves");
                diff.carried(
                    || format!("{name}: {reader} re-resolved"),
                    &fresh.to_value(),
                    &row[3],
                );
                fresh
            } else {
                golden.explainer.clone()
            };
            let texts = TextCache::new(|file| golden.read(reader, file));
            let start = Instant::now();
            let report = check_readiness(&checked, &golden.model, &texts, &options[o]);
            if reader == "real" && !fresh && o == 0 {
                ms = ms.min(start.elapsed().as_secs_f64() * 1000.0);
            }
            diff.carried(
                || format!("{name}: checkReadiness {reader} fresh {fresh} options {o}"),
                &answer(report),
                &row[4],
            );
        }
        if name == "xpl" {
            for _ in 0..2 {
                let texts = TextCache::new(|file| golden.read("real", file));
                let start = Instant::now();
                let _ = check_readiness(&golden.explainer, &golden.model, &texts, &options[0]);
                ms = ms.min(start.elapsed().as_secs_f64() * 1000.0);
            }
        }
        eprintln!(
            "{name}: checkReadiness took {ms:.1} ms (TypeScript {:.1} ms)",
            answers["ms"][0].as_f64().unwrap_or(f64::NAN)
        );
        for mutation in answers["mutations"].as_array().expect("mutations") {
            let explainer = explainer_of(&changed(&golden.explainer.to_value(), &mutation[0]));
            let texts = TextCache::new(|file| golden.read("real", file));
            diff.carried(
                || format!("{name}: checkReadiness after {}", mutation[0]),
                &answer(check_readiness(
                    &explainer,
                    &golden.model,
                    &texts,
                    &options[0],
                )),
                &mutation[1],
            );
        }
        let bundle = &answers["bundle"];
        let mut page = serde_json::Map::new();
        page.insert("schema".to_string(), json!(xpl_core::BUNDLE_SCHEMA));
        page.insert("explainer".to_string(), golden.explainer.to_value());
        page.insert("index".to_string(), json!(golden.index));
        page.insert(
            "files".to_string(),
            Value::Object(
                strings(&bundle[0])
                    .into_iter()
                    .map(|path| (path.to_string(), json!(golden.texts[path])))
                    .collect(),
            ),
        );
        let plain = serialize_bundle(&page, &SerializeOptions::default());
        diff.carried(
            || format!("{name}: serializeBundle"),
            &answer(plain),
            &bundle[1],
        );
        let packed =
            serialize_bundle(&page, &SerializeOptions { pack_index: true }).expect("serializes");
        diff.carried(
            || format!("{name}: serializeBundle packed"),
            &json!(packed),
            &bundle[2],
        );
        diff.carried(
            || format!("{name}: parseBundle"),
            &parse_answer(&packed),
            &bundle[3],
        );
        let html = "<html><head><title>x</title></head><body></body></html>";
        diff.carried(
            || format!("{name}: injectBundle"),
            &answer(inject_bundle(
                html,
                &page,
                &SerializeOptions { pack_index: true },
            )),
            &bundle[4],
        );
    }
    eprintln!("{} answers compared", diff.seen());
    diff.finish();
}
