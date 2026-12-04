//! Helpers of the tests of `xpl draft` (`draft_command.rs`, `draft_class.rs`, `draft_data.rs`, `draft_map.rs`,
//! `draft_states.rs`): JSON lookups as the TypeScript tests write them, and the TypeScript CLI for the commands that
//! are not ported yet. Use it with `mod common; mod draft_common;`.

// each test file uses a part of this
#![allow(dead_code)]

use serde_json::Value;

use crate::common::{index_dir, make_temp_dir_named, write_file, xpl_ts, JsonInvocation};

/// `xplJson` run by the TypeScript CLI.
pub fn xpl_ts_json(dir: &str, argv: &[&str]) -> JsonInvocation {
    let mut all = argv.to_vec();
    all.push("--json");
    let result = xpl_ts(dir, &all);
    let json = serde_json::from_str(&result.out).unwrap_or_else(|error| {
        panic!(
            "stdout is not JSON ({error}): {}\n{}",
            result.out, result.err
        )
    });
    JsonInvocation {
        code: result.code,
        out: result.out,
        err: result.err,
        json,
    }
}

/// `xpl <argv>` in the TypeScript CLI, which must succeed.
pub fn ts_ok(dir: &str, argv: &[&str]) {
    let result = xpl_ts(dir, argv);
    assert_eq!(
        result.code, 0,
        "xpl {argv:?}: {}\n{}",
        result.err, result.out
    );
}

/// `makeTempDir(prefix)` with `files` written and indexed, and a new guide `guide`.
pub fn repo_with(prefix: &str, files: &[(&str, &str)], guide: &str) -> String {
    let dir = make_temp_dir_named(prefix);
    for (path, text) in files {
        write_file(&dir, path, text);
    }
    index_dir(&dir);
    ts_ok(&dir, &["new", guide]);
    dir
}

/// A fresh file path in a new temp directory.
pub fn out_file(prefix: &str) -> String {
    format!("{}/draft.json", make_temp_dir_named(prefix))
}

pub fn list(value: &Value) -> &Vec<Value> {
    static EMPTY: Vec<Value> = Vec::new();
    value.as_array().unwrap_or(&EMPTY)
}

pub fn text(value: &Value) -> &str {
    value.as_str().unwrap_or_default()
}

pub fn texts(value: &Value) -> Vec<String> {
    list(value).iter().map(|v| text(v).to_string()).collect()
}

/// The first item of a list whose `key` is `id`.
pub fn by<'a>(items: &'a Value, key: &str, id: &str) -> &'a Value {
    list(items)
        .iter()
        .find(|item| item[key] == id)
        .unwrap_or_else(|| panic!("no item with {key} {id}"))
}

pub fn view<'a>(patch: &'a Value, id: &str) -> &'a Value {
    by(&patch["views"], "id", id)
}

pub fn node<'a>(patch: &'a Value, id: &str) -> &'a Value {
    by(&patch["nodes"], "id", id)
}

pub fn node_ids(patch: &Value) -> Vec<String> {
    list(&patch["nodes"])
        .iter()
        .map(|n| text(&n["id"]).to_string())
        .collect()
}

pub fn tour_steps(patch: &Value) -> &Vec<Value> {
    list(&patch["tours"][0]["steps"])
}

pub fn notes_of(json: &Value) -> Vec<String> {
    texts(&json["notes"])
}

/// `toMatchObject`: every field of `expected` is in `actual`, recursively; lists match item by item.
pub fn assert_match_object(actual: &Value, expected: &Value) {
    fn matches(actual: &Value, expected: &Value) -> bool {
        match (actual, expected) {
            (Value::Object(a), Value::Object(e)) => e
                .iter()
                .all(|(key, value)| a.get(key).is_some_and(|got| matches(got, value))),
            (Value::Array(a), Value::Array(e)) => {
                a.len() == e.len() && a.iter().zip(e).all(|(got, value)| matches(got, value))
            }
            _ => actual == expected,
        }
    }
    assert!(
        matches(actual, expected),
        "{actual:#} does not match {expected:#}"
    );
}

/// `expect.arrayContaining`.
pub fn assert_contains_all(actual: &Value, expected: &[&str]) {
    let have = texts(actual);
    for item in expected {
        assert!(have.iter().any(|h| h == item), "{item} not in {have:?}");
    }
}

/// The patch a draft wrote with `-o`.
pub fn read_patch(path: &str) -> Value {
    serde_json::from_str(&std::fs::read_to_string(path).expect("the patch")).expect("JSON")
}

/// The type boxes of a data map: the included ids whose parent is not included
/// (`id.slice(0, id.lastIndexOf("."))`).
pub fn types(view: &Value) -> Vec<String> {
    let include = texts(&view["include"]);
    include
        .iter()
        .filter(|id| {
            let parent = match id.rfind('.') {
                Some(at) => &id[..at],
                // `slice(0, -1)`
                None => &id[..id.len().saturating_sub(1)],
            };
            !include.iter().any(|other| other == parent)
        })
        .cloned()
        .collect()
}
