//! Recorded answers of xpl's Node implementation and of Node itself (rust/PORTING.md, "Tests"), asked again:
//!
//! - damaged and odd protobuf: the decoder gives the same index or the same error, and never panics;
//! - the functions of Node that `src/scip/node.rs` has its own code for;
//! - the files each SCIP provider reads in `readConfiguration`, in order;
//! - every index a real tool wrote (`real.json`), decoded.

mod common;

use std::cell::RefCell;
use std::fs;

use common::scip::base64;
use common::{golden_dir, sorted_keys};
use indexmap::IndexMap;
use serde_json::Value;
use sha2::{Digest, Sha256};
use xpl_core::util::{js_number_to_string, json_stringify};
use xpl_indexer::languages::types::RepoView;
use xpl_indexer::repo::SourceRepoView;
#[cfg(unix)]
use xpl_indexer::scip::node::path;
use xpl_indexer::scip::node::{file_url_to_path, js_number, json_parse_string};
use xpl_indexer::scip::proto::decode_index;
use xpl_indexer::scip::resolvers::{
    scip_go_provider, scip_python_provider, scip_typescript_provider, ScipConfigurationError,
    ScipOptions,
};

fn golden(file: &str) -> Value {
    let path = golden_dir().join("scip").join(file);
    let text = fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    serde_json::from_str(&text).expect("golden JSON")
}

fn sha(text: &str) -> String {
    Sha256::digest(text.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// JSON with the keys of every object sorted, as the recorder's `canonical` wrote it.
fn canonical(value: &Value) -> String {
    json_stringify(&sorted_keys(value))
}

fn rows<'a>(value: &'a Value, key: &str) -> &'a [Value] {
    value[key].as_array().map_or(&[], Vec::as_slice)
}

#[test]
fn damaged_and_odd_protobuf_decodes_or_fails_as_recorded() {
    let extra = golden("extra.json");
    let cases = rows(&extra, "hostile");
    assert!(cases.len() > 40);
    for case in cases {
        let name = case["name"].as_str().unwrap_or("");
        let mut bytes: Vec<u8> = Vec::new();
        for part in rows(case, "parts") {
            let piece = base64(part[0].as_str().unwrap_or(""));
            for _ in 0..part[1].as_u64().unwrap_or(0) {
                bytes.extend_from_slice(&piece);
            }
        }
        match decode_index(&bytes) {
            Err(error) => assert_eq!(
                Some(error.message.as_str()),
                case["error"].as_str(),
                "{name}"
            ),
            Ok(index) => {
                assert_eq!(case.get("error"), None, "{name}: the recording fails");
                let json = canonical(&serde_json::to_value(&index).expect("an index as JSON"));
                match case["sha"].as_str() {
                    Some(expected) => assert_eq!(sha(&json), expected, "{name}"),
                    None => assert_eq!(json, canonical(&case["index"]), "{name}"),
                }
            }
        }
    }
}

#[test]
fn the_indexes_of_the_real_tools_decode_as_recorded() {
    let extra = golden("extra.json");
    let real = golden("real.json");
    let cases = rows(&extra, "decode");
    assert_eq!(cases.len(), 3);
    for case in cases {
        let record = real
            .as_array()
            .and_then(|records| records.iter().find(|r| r["test"] == case["test"]))
            .expect("the record of the tool run");
        let run = &record["runs"][case["run"].as_u64().unwrap_or(0) as usize];
        let bytes = base64(run["output"].as_str().expect("the bytes the tool wrote"));
        let index = decode_index(&bytes).expect("a real index decodes");
        let count = |f: &dyn Fn(&xpl_indexer::scip::proto::ScipDocument) -> usize| -> u64 {
            index.documents.iter().map(f).sum::<usize>() as u64
        };
        let summary = serde_json::json!({
            "test": case["test"],
            "run": case["run"],
            "bytes": bytes.len(),
            "documents": index.documents.len(),
            "occurrences": count(&|d| d.occurrences.len()),
            "symbols": count(&|d| d.symbols.len()),
            "externalSymbols": index.external_symbols.len(),
            "tool": format!("{}@{}", index.metadata.tool_name, index.metadata.tool_version),
            "sha": sha(&canonical(&serde_json::to_value(&index).expect("an index as JSON"))),
        });
        assert_eq!(&summary, case);
    }
}

/// `{ value }` or `{ error }` of a recorded Node call against a `Result`.
fn same_outcome(actual: Result<String, xpl_core::Error>, expected: &Value, what: &str) {
    match actual {
        Ok(value) => assert_eq!(Some(value.as_str()), expected["value"].as_str(), "{what}"),
        Err(error) => assert_eq!(
            Some(error.message.as_str()),
            expected["error"].as_str(),
            "{what}"
        ),
    }
}

#[test]
fn file_urls_become_the_paths_node_makes_of_them() {
    let extra = golden("extra.json");
    let cases = rows(&extra["node"], "fileURLToPath");
    assert!(cases.len() > 45);
    // Node checks a host name with the URL standard's IDNA rules; node.rs only knows ASCII names and IPv6.
    // Both reject these, with another message.
    let other_message = ["file://1.2.3.999/a"];
    for case in cases {
        let url = case[0].as_str().unwrap_or("");
        let actual = file_url_to_path(url);
        if other_message.contains(&url) {
            assert!(actual.is_err() && case[1].get("error").is_some(), "{url}");
            continue;
        }
        same_outcome(actual, &case[1], &format!("fileURLToPath({url:?})"));
    }
}

#[test]
fn a_quoted_string_parses_as_json_parse_parses_it() {
    let extra = golden("extra.json");
    let cases = rows(&extra["node"], "jsonParse");
    assert!(cases.len() > 30);
    for case in cases {
        let token = case[0].as_str().unwrap_or("");
        match json_parse_string(token) {
            Err(error) => assert_eq!(
                Some(error.message.as_str()),
                case[1]["error"].as_str(),
                "JSON.parse({token:?})"
            ),
            Ok(value) => {
                // Half of a surrogate pair cannot live in a Rust string: it becomes U+FFFD.
                let expected: Vec<u16> = rows(&case[1], "units")
                    .iter()
                    .map(|unit| unit.as_u64().unwrap_or(0) as u16)
                    .collect();
                let expected = String::from_utf16_lossy(&expected);
                assert!(
                    case[1].get("units").is_some(),
                    "JSON.parse({token:?}) fails in Node"
                );
                assert_eq!(value, expected, "JSON.parse({token:?})");
            }
        }
    }
}

#[test]
fn a_string_becomes_the_number_javascript_makes_of_it() {
    let extra = golden("extra.json");
    let cases = rows(&extra["node"], "number");
    assert!(cases.len() > 40);
    for case in cases {
        let text = case[0].as_str().unwrap_or("");
        assert_eq!(
            Some(js_number_to_string(js_number(text)).as_str()),
            case[1].as_str(),
            "Number({text:?})"
        );
    }
}

// Unix only: the golden answers are Node's POSIX ones, and on Windows the path functions also read `\`
#[cfg(unix)]
#[test]
fn paths_are_handled_as_node_path_handles_them() {
    let extra = golden("extra.json");
    let node = &extra["node"];
    let text = |value: &Value| value.as_str().unwrap_or("").to_string();
    for case in rows(node, "normalize") {
        assert_eq!(
            path::normalize(&text(&case[0])),
            text(&case[1]),
            "normalize {case}"
        );
    }
    for case in rows(node, "dirname") {
        assert_eq!(
            path::dirname(&text(&case[0])),
            text(&case[1]),
            "dirname {case}"
        );
    }
    for case in rows(node, "basename") {
        assert_eq!(
            path::basename(&text(&case[0])),
            text(&case[1]),
            "basename {case}"
        );
    }
    for case in rows(node, "isAbsolute") {
        assert_eq!(
            Some(path::is_absolute(&text(&case[0]))),
            case[1].as_bool(),
            "isAbsolute {case}"
        );
    }
    for case in rows(node, "relative") {
        assert_eq!(
            path::relative(&text(&case[0]), &text(&case[1])),
            text(&case[2]),
            "relative {case}"
        );
    }
    for (key, function) in [
        ("resolve", path::resolve as fn(&[&str]) -> String),
        ("join", path::join as fn(&[&str]) -> String),
    ] {
        let cases = rows(node, key);
        assert!(cases.len() > 10);
        for case in cases {
            let list: Vec<String> = case[0]
                .as_array()
                .map(|list| list.iter().map(text).collect())
                .unwrap_or_default();
            let list: Vec<&str> = list.iter().map(String::as_str).collect();
            assert_eq!(function(&list), text(&case[1]), "{key} {case}");
        }
    }
}

#[test]
fn read_configuration_reads_the_recorded_files_in_the_same_order() {
    let extra = golden("extra.json");
    let scenarios = rows(&extra, "configuration");
    assert!(scenarios.len() >= 20);
    for scenario in scenarios {
        let name = scenario["name"].as_str().unwrap_or("");
        let env: Option<IndexMap<String, String>> = scenario
            .get("env")
            .map(|env| serde_json::from_value(env.clone()).expect("env"));
        let options = ScipOptions {
            env,
            ..ScipOptions::default()
        };
        let provider = match scenario["provider"].as_str() {
            Some("scip-typescript") => scip_typescript_provider(options),
            Some("scip-python") => scip_python_provider(options),
            _ => scip_go_provider(options),
        };
        let paths: Vec<String> = serde_json::from_value(scenario["paths"].clone()).expect("paths");
        let texts: IndexMap<String, String> =
            serde_json::from_value(scenario["texts"].clone()).expect("texts");
        let reads: RefCell<Vec<Value>> = RefCell::new(Vec::new());
        let view = SourceRepoView::new(
            scenario["root"].as_str().unwrap_or(""),
            &paths,
            Some(Box::new(|file: &str| {
                let found = texts.get(file).cloned();
                reads
                    .borrow_mut()
                    .push(serde_json::json!([file, found.is_some()]));
                found
            })),
        );
        let mut failed = false;
        for call in rows(scenario, "calls") {
            let file = call["file"].as_str().unwrap_or("");
            let before = reads.borrow().len();
            provider.read_configuration(file, &view);
            let read = Value::Array(reads.borrow()[before..].to_vec());
            assert_eq!(read, call["reads"], "{name}: reads for {file}");
            // the recording throws; read_configuration leaves the message in the cache of the view
            let error = view.cache().get::<ScipConfigurationError>();
            let new_error = match (&error, failed) {
                (Some(error), false) => Some(error.0.as_str()),
                _ => None,
            };
            assert_eq!(
                new_error,
                call["error"].as_str(),
                "{name}: error for {file}"
            );
            failed = error.is_some();
        }
    }
}
