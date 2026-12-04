//! The extraction cache at its own seam (`ExtractionCache::extract`): the tests of
//! `packages/indexer/test/extraction-cache.test.ts` that do not need `buildIndex`, the directory scenarios
//! TypeScript answered (`cacheScenarios` in `tests/golden/cases.json`), and the rule that the two
//! implementations never read each other's entries (PORTING.md, Decisions 13).
//!
//! Not ported: the tests that mock `fs.stat` to imitate a bind mount (there is no mount to make without
//! root rights and no mock of the file system; the symlink scenarios take the same path through the code),
//! the tests of changed `.wasm` bytes (a linked grammar has no bytes on disk; the crate versions in the key
//! stand for them), and the tests that compare whole indexes of `buildIndex` with and without the cache
//! (left for the port of `build.rs`).

mod common;

use std::cell::Cell;
use std::fs;
use std::os::unix::fs::symlink;
use std::path::Path;

use common::{empty_dir, expected, make_dir, make_repo, TempDir};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use xpl_core::{Error, FileLanguage};
use xpl_indexer::extraction_cache::{
    repository_directory_identities, ExtractionCache, ExtractionProfile, EXTRACTION_SCOPE,
};
use xpl_indexer::providers::ProviderSource;
use xpl_indexer::wasm::GrammarId;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Facts {
    value: i64,
}

fn source() -> ProviderSource {
    ProviderSource {
        path: "a.ts".to_string(),
        language: FileLanguage::Typescript,
        text: "const a = 1;".to_string(),
    }
}

fn profile() -> ExtractionProfile {
    ExtractionProfile {
        provider: "test".to_string(),
        version: "1".to_string(),
        grammar: GrammarId::Typescript,
        configuration: "default".to_string(),
    }
}

/// One lookup with a new cache, as one build makes it: the value, and `(hits, misses, write failures)`.
fn lookup(
    root: &str,
    source: &ProviderSource,
    profile: &ExtractionProfile,
    value: i64,
) -> (i64, (i64, i64, i64)) {
    let cache = ExtractionCache::new(root, true);
    let got = cache
        .extract(source, profile, || Ok(Facts { value }), |_| true, None)
        .expect("a value");
    let report = cache.report();
    (
        got.value,
        (report.hits, report.misses, report.write_failures),
    )
}

const HIT: (i64, i64, i64) = (1, 0, 0);
const MISS: (i64, i64, i64) = (0, 1, 0);

fn cache_dir(root: &TempDir) -> String {
    root.join(".explainer/cache/extraction-v1")
}

fn entries(dir: &str) -> Vec<(String, String)> {
    let mut entries: Vec<(String, String)> = fs::read_dir(dir)
        .map(|dir| {
            dir.map(|entry| {
                let entry = entry.unwrap();
                (
                    entry.file_name().to_string_lossy().into_owned(),
                    fs::read_to_string(entry.path()).unwrap(),
                )
            })
            .collect()
        })
        .unwrap_or_default();
    entries.sort();
    entries
}

fn sha256(text: &str) -> String {
    Sha256::digest(text.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

#[test]
fn file_facts_are_reused_until_the_provider_its_options_the_language_the_path_or_the_source_change()
{
    let root = empty_dir();
    let runs = Cell::new(0);
    let read = |source: &ProviderSource, profile: &ExtractionProfile| -> i64 {
        ExtractionCache::new(root.path(), true)
            .extract(
                source,
                profile,
                || {
                    runs.set(runs.get() + 1);
                    Ok(Facts { value: runs.get() })
                },
                |_| true,
                None,
            )
            .unwrap()
            .value
    };
    let (source, profile) = (source(), profile());
    assert_eq!(read(&source, &profile), 1);
    assert_eq!(read(&source, &profile), 1);
    let version = ExtractionProfile {
        version: "2".to_string(),
        ..profile.clone()
    };
    assert_eq!(read(&source, &version), 2);
    let options = ExtractionProfile {
        configuration: "different-options".to_string(),
        ..profile.clone()
    };
    assert_eq!(read(&source, &options), 3);
    let tsx = ProviderSource {
        language: FileLanguage::Tsx,
        ..source.clone()
    };
    assert_eq!(read(&tsx, &profile), 4);
    let renamed = ProviderSource {
        path: "renamed.ts".to_string(),
        ..source.clone()
    };
    assert_eq!(read(&renamed, &profile), 5);
    let edited = ProviderSource {
        text: "const a = 2;".to_string(),
        ..source.clone()
    };
    assert_eq!(read(&edited, &profile), 6);
    // Rust only: the grammar and the provider are part of the key too
    let grammar = ExtractionProfile {
        grammar: GrammarId::Tsx,
        ..profile.clone()
    };
    assert_eq!(read(&source, &grammar), 7);
    let provider = ExtractionProfile {
        provider: "other".to_string(),
        ..profile.clone()
    };
    assert_eq!(read(&source, &provider), 8);
    // every one of them is still there
    for (source, profile, value) in [
        (&source, &profile, 1),
        (&source, &version, 2),
        (&source, &options, 3),
        (&tsx, &profile, 4),
        (&renamed, &profile, 5),
        (&edited, &profile, 6),
        (&source, &grammar, 7),
        (&source, &provider, 8),
    ] {
        assert_eq!(read(source, profile), value);
    }
    assert_eq!(entries(&cache_dir(&root)).len(), 8);
}

#[test]
fn the_exact_source_is_the_key_even_when_anchor_hashes_normalize_the_edit() {
    let root = empty_dir();
    let unix = ProviderSource {
        text: "export function run() {}\n".to_string(),
        ..source()
    };
    let windows = ProviderSource {
        text: "export function run() {}\r\n".to_string(),
        ..source()
    };
    assert_eq!(
        xpl_core::hash_text(&unix.text),
        xpl_core::hash_text(&windows.text)
    );
    assert_eq!(lookup(root.path(), &unix, &profile(), 1), (1, MISS));
    assert_eq!(lookup(root.path(), &windows, &profile(), 2), (2, MISS));
    assert_eq!(lookup(root.path(), &unix, &profile(), 3), (1, HIT));
}

/// A value that cannot be written as JSON: what a live object is to TypeScript's cache.
struct Unwritable;

impl Serialize for Unwritable {
    fn serialize<S: serde::Serializer>(&self, _serializer: S) -> Result<S::Ok, S::Error> {
        Err(serde::ser::Error::custom("not data"))
    }
}

impl<'de> Deserialize<'de> for Unwritable {
    fn deserialize<D: serde::Deserializer<'de>>(_deserializer: D) -> Result<Self, D::Error> {
        Err(serde::de::Error::custom("not data"))
    }
}

#[test]
fn it_never_persists_what_is_not_data_or_a_failed_extraction() {
    let root = make_dir(&[("a.ts", "export function a() {}")]);
    let cache = ExtractionCache::new(root.path(), true);
    let (source, profile) = (source(), profile());
    cache
        .extract(&source, &profile, || Ok(Unwritable), |_| true, None)
        .expect("the value is returned all the same");
    assert_eq!(cache.report().write_failures, 1);
    let failed = cache.extract(
        &source,
        &profile,
        || Err::<Facts, Error>(Error::new("transient failure")),
        |_| true,
        None,
    );
    assert_eq!(failed.unwrap_err().to_string(), "transient failure");
    assert!(entries(&cache_dir(&root)).is_empty());
    let recovered = cache
        .extract(&source, &profile, || Ok(Facts { value: 7 }), |_| true, None)
        .unwrap();
    assert_eq!(recovered, Facts { value: 7 });
    let again = cache
        .extract(&source, &profile, || Ok(Facts { value: 8 }), |_| true, None)
        .unwrap();
    assert_eq!(again, Facts { value: 7 });
    let report = cache.report();
    assert_eq!(
        (report.hits, report.misses, report.write_failures),
        (1, 3, 1)
    );
}

#[test]
fn a_value_the_caller_calls_not_reusable_is_neither_stored_nor_taken() {
    let root = empty_dir();
    let cache = ExtractionCache::new(root.path(), true);
    let (source, profile) = (source(), profile());
    let get = |value: i64, reusable: fn(&Facts) -> bool| {
        cache
            .extract(&source, &profile, || Ok(Facts { value }), reusable, None)
            .unwrap()
            .value
    };
    assert_eq!(get(1, |_| false), 1);
    assert!(entries(&cache_dir(&root)).is_empty());
    assert_eq!(get(2, |_| true), 2);
    assert_eq!(get(3, |_| true), 2);
    // the stored value is refused: the facts are extracted again and take its place
    assert_eq!(get(4, |facts| facts.value != 2), 4);
    assert_eq!(get(5, |_| true), 4);
}

#[test]
fn the_caller_is_told_the_exact_input_when_reuse_is_safe_and_only_then() {
    let root = empty_dir();
    let (source, profile) = (source(), profile());
    let identity = |cache: &ExtractionCache| -> Option<String> {
        let mut seen = None;
        let mut note = |input: &str| seen = Some(input.to_string());
        cache
            .extract(
                &source,
                &profile,
                || Ok(Facts { value: 1 }),
                |_| true,
                Some(&mut note),
            )
            .unwrap();
        seen
    };
    let input = identity(&ExtractionCache::new(root.path(), true)).expect("an input");
    let input: Value = serde_json::from_str(&input).expect("the input is JSON");
    let keys: Vec<&str> = input
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(
        keys,
        [
            "format",
            "revision",
            "indexer",
            "provider",
            "version",
            "grammar",
            "configuration",
            "fingerprint",
            "path",
            "language",
            "source"
        ]
    );
    assert_eq!(input["format"], "xpl-extraction-rust@1");
    assert_eq!(input["source"], "const a = 1;");
    assert_eq!(
        input["fingerprint"],
        r#"[{"crate":"tree-sitter","version":"0.27.0"},{"crate":"tree-sitter-typescript","version":"0.23.2"}]"#
    );
    assert_eq!(identity(&ExtractionCache::new(root.path(), false)), None);
}

#[test]
fn it_falls_back_from_missing_damaged_wrong_key_and_interrupted_entries() {
    let root = make_repo(&[("a.ts", "export function run() {}")], true);
    let (source, profile) = (source(), profile());
    assert_eq!(lookup(root.path(), &source, &profile, 1), (1, MISS));
    let dir = cache_dir(&root);
    let stored = entries(&dir);
    assert_eq!(stored.len(), 1);
    let (name, original) = &stored[0];
    let target = format!("{dir}/{name}");
    fs::write(format!("{dir}/interrupted.json.tmp"), "{").unwrap();
    assert_eq!(lookup(root.path(), &source, &profile, 2), (1, HIT));

    let mut damaged: Value = serde_json::from_str(original).unwrap();
    damaged["payload"] = json!(r#"{"value":9}"#);
    let mut wrong_key: Value = serde_json::from_str(original).unwrap();
    let mut wrong_input: Value =
        serde_json::from_str(wrong_key["input"].as_str().unwrap()).unwrap();
    wrong_input["revision"] = json!(wrong_input["revision"].as_i64().unwrap() + 1);
    wrong_key["input"] = json!(wrong_input.to_string());
    wrong_key["checksum"] = json!(sha256(&format!(
        "{}\0{}",
        wrong_key["input"].as_str().unwrap(),
        wrong_key["payload"].as_str().unwrap()
    )));
    let mut not_facts: Value = serde_json::from_str(original).unwrap();
    not_facts["payload"] = json!(r#"{"other":true}"#);
    not_facts["checksum"] = json!(sha256(&format!(
        "{}\0{}",
        not_facts["input"].as_str().unwrap(),
        not_facts["payload"].as_str().unwrap()
    )));
    let bad: [Option<String>; 6] = [
        Some("{".to_string()),
        Some("{}".to_string()),
        Some(damaged.to_string()),
        Some(wrong_key.to_string()),
        // Rust only: a whole entry whose payload is not the facts asked for
        Some(not_facts.to_string()),
        None,
    ];
    for (i, bad) in bad.iter().enumerate() {
        match bad {
            Some(content) => fs::write(&target, content).unwrap(),
            None => fs::remove_file(&target).unwrap(),
        }
        let value = 10 + i as i64;
        assert_eq!(
            lookup(root.path(), &source, &profile, value),
            (value, MISS),
            "bad entry {i}"
        );
        // and the entry is whole again
        assert_eq!(
            lookup(root.path(), &source, &profile, 0),
            (value, HIT),
            "after bad entry {i}"
        );
    }
    let before = entries(&dir);
    let disabled = ExtractionCache::new(root.path(), false);
    let value = disabled
        .extract(
            &source,
            &profile,
            || Ok(Facts { value: 99 }),
            |_| true,
            None,
        )
        .unwrap();
    assert_eq!(value, Facts { value: 99 });
    let report = disabled.report();
    assert_eq!((report.enabled, report.hits, report.misses), (false, 0, 1));
    assert_eq!(entries(&dir), before);
}

#[test]
fn the_report_is_written_as_typescript_writes_it() {
    let root = empty_dir();
    let cache = ExtractionCache::new(root.path(), true);
    let mut report = serde_json::to_value(cache.report()).unwrap();
    report["wallMs"] = json!(0);
    assert_eq!(
        report,
        json!({ "enabled": true, "scope": EXTRACTION_SCOPE, "hits": 0, "misses": 0, "writeFailures": 0, "wallMs": 0 })
    );
    assert_eq!(expected("cases.json")["cache"]["scope"], EXTRACTION_SCOPE);
}

// ─── the two implementations in one directory ───────────────────────────────────────────────────

#[test]
fn an_entry_typescript_wrote_is_ignored_not_misread_and_not_destroyed() {
    let golden = expected("cases.json");
    let recorded = &golden["cache"];
    let source = ProviderSource::deserialize(&recorded["source"]).unwrap();
    let profile = ExtractionProfile {
        provider: recorded["profile"]["provider"]
            .as_str()
            .unwrap()
            .to_string(),
        version: recorded["profile"]["version"].as_str().unwrap().to_string(),
        grammar: GrammarId::parse(recorded["profile"]["grammar"].as_str().unwrap()).unwrap(),
        configuration: recorded["profile"]["configuration"]
            .as_str()
            .unwrap()
            .to_string(),
    };
    let name = recorded["name"].as_str().unwrap();
    let content = recorded["content"].as_str().unwrap();
    // TypeScript stored `{"value":1}` for exactly this source and profile
    assert!(
        content.contains(r#"\"payload\":\"{\\\"value\\\":1}\""#)
            || content.contains(r#""payload":"{\"value\":1}""#)
    );

    let root = make_dir(&[("a.ts", source.text.as_str())]);
    let dir = cache_dir(&root);
    fs::create_dir_all(&dir).unwrap();
    fs::write(format!("{dir}/{name}"), content).unwrap();

    // ignored and not misread: Rust extracts, although the entry holds a value of the right shape
    assert_eq!(lookup(root.path(), &source, &profile, 2), (2, MISS));
    // not destroyed: the entry is as TypeScript wrote it, next to the one Rust added
    let now = entries(&dir);
    assert_eq!(now.len(), 2);
    assert!(now.contains(&(name.to_string(), content.to_string())));
    assert_eq!(lookup(root.path(), &source, &profile, 3), (2, HIT));
    assert_eq!(entries(&dir), now);

    // even at the place Rust looks for its own entry, TypeScript's content is not taken; the name is Rust's
    // to write, as it is TypeScript's when two inputs share a hash
    let rust_name = &now.iter().find(|(file, _)| file != name).unwrap().0;
    fs::write(format!("{dir}/{rust_name}"), content).unwrap();
    assert_eq!(lookup(root.path(), &source, &profile, 4), (4, MISS));

    // the other way: what Rust writes says in its input that Rust wrote it, which TypeScript compares
    let rust_entry: Value =
        serde_json::from_str(&fs::read_to_string(format!("{dir}/{rust_name}")).unwrap()).unwrap();
    let rust_input = rust_entry["input"].as_str().unwrap();
    let ts_entry: Value = serde_json::from_str(content).unwrap();
    let ts_input = ts_entry["input"].as_str().unwrap();
    assert!(
        rust_input.starts_with(r#"{"format":"xpl-extraction-rust@1","#),
        "{rust_input}"
    );
    assert!(
        ts_input.starts_with(r#"{"format":"xpl-extraction@1","#),
        "{ts_input}"
    );
    assert_eq!(format!("{}.json", sha256(ts_input)), name);
    assert_eq!(format!("{}.json", sha256(rust_input)), *rust_name);
}

// ─── directories that are not plain ─────────────────────────────────────────────────────────────

fn listing(dir: &str, shown: &str, outside: &str, out: &mut Vec<String>) {
    for entry in fs::read_dir(dir).unwrap() {
        let entry = entry.unwrap();
        let file_name = entry.file_name().to_string_lossy().into_owned();
        let in_cache = shown.ends_with("extraction-v1/");
        let name = if in_cache && file_name.ends_with(".json") {
            format!("{shown}<entry>")
        } else {
            format!("{shown}{file_name}")
        };
        let kind = entry.file_type().unwrap();
        if kind.is_symlink() {
            let target = fs::read_link(entry.path()).unwrap();
            out.push(format!(
                "{name} -> {}",
                target.to_string_lossy().replace(outside, "OUTSIDE")
            ));
        } else if kind.is_dir() {
            out.push(format!("{name}/"));
            listing(
                entry.path().to_str().unwrap(),
                &format!("{name}/"),
                outside,
                out,
            );
        } else {
            out.push(name);
        }
    }
}

/// `path.relative(from, to)` for two paths below one root.
fn relative(from: &str, to: &str) -> String {
    let from: Vec<&str> = from.split('/').filter(|part| !part.is_empty()).collect();
    let to: Vec<&str> = to.split('/').filter(|part| !part.is_empty()).collect();
    let shared = from.iter().zip(&to).take_while(|(a, b)| a == b).count();
    let mut parts: Vec<&str> = vec![".."; from.len() - shared];
    parts.extend(&to[shared..]);
    parts.join("/")
}

#[test]
fn a_cache_directory_that_is_a_link_or_is_linked_to_is_treated_as_typescript_treats_it() {
    let golden = expected("cases.json");
    let recorded = &golden["cacheScenarios"];
    let source = ProviderSource::deserialize(&recorded["source"]).unwrap();
    let profile = ExtractionProfile {
        grammar: GrammarId::Typescript,
        ..profile()
    };
    let scenarios = recorded["scenarios"].as_array().unwrap();
    assert_eq!(scenarios.len(), 10);
    for scenario in scenarios {
        let name = scenario["name"].as_str().unwrap();
        let base = empty_dir();
        let root = base.join("root");
        let outside = base.join("outside");
        fs::create_dir_all(&root).unwrap();
        fs::create_dir_all(&outside).unwrap();
        for op in scenario["ops"].as_array().unwrap() {
            let (kind, path) = (op[0].as_str().unwrap(), op[1].as_str().unwrap());
            let arg = op.get(2).and_then(Value::as_str);
            let abs = format!("{root}/{path}");
            fs::create_dir_all(Path::new(&abs).parent().unwrap()).unwrap();
            match kind {
                "file" => fs::write(&abs, arg.unwrap()).unwrap(),
                "dir" => fs::create_dir_all(&abs).unwrap(),
                "rename" => {
                    let to = format!("{root}/{}", arg.unwrap());
                    fs::create_dir_all(Path::new(&to).parent().unwrap()).unwrap();
                    fs::rename(&abs, to).unwrap();
                }
                "symlink" => {
                    let target = match arg.unwrap() {
                        "OUTSIDE" => outside.clone(),
                        target => {
                            let link_dir = Path::new(path).parent().unwrap().to_str().unwrap();
                            let relative = relative(link_dir, target);
                            if relative.is_empty() {
                                ".".to_string()
                            } else {
                                relative
                            }
                        }
                    };
                    symlink(target, &abs).unwrap();
                }
                other => panic!("unknown step {other}"),
            }
        }
        let enabled = scenario["enabled"].as_bool().unwrap();
        let mut values = Vec::new();
        let mut reports = Vec::new();
        for value in [1, 2] {
            let cache = ExtractionCache::new(&root, enabled);
            let got = cache
                .extract(&source, &profile, || Ok(Facts { value }), |_| true, None)
                .unwrap();
            values.push(got.value);
            let mut report = serde_json::to_value(cache.report()).unwrap();
            report.as_object_mut().unwrap().shift_remove("wallMs");
            reports.push(report);
        }
        assert_eq!(json!(values), scenario["values"], "{name}: values");
        assert_eq!(json!(reports), scenario["reports"], "{name}: reports");
        let mut files = Vec::new();
        listing(&root, "", &outside, &mut files);
        listing(&outside, "OUTSIDE/", &outside, &mut files);
        files.sort();
        assert_eq!(
            json!(files),
            scenario["listing"],
            "{name}: files afterwards"
        );
        let mut directories: Vec<String> = repository_directory_identities(&root)
            .unwrap()
            .into_values()
            .collect();
        directories.sort();
        assert_eq!(
            json!(directories),
            scenario["directories"],
            "{name}: directories"
        );
    }
}

#[test]
fn the_census_of_directories_fails_for_a_root_that_is_not_there() {
    let root = empty_dir();
    let missing = root.join("missing");
    let error = repository_directory_identities(&missing).unwrap_err();
    assert_eq!(
        error.to_string(),
        format!("ENOENT: no such file or directory, stat '{missing}'")
    );
    // the cache then works without storing, and says why
    let cache = ExtractionCache::new(&missing, true);
    let value = cache
        .extract(
            &source(),
            &profile(),
            || Ok(Facts { value: 1 }),
            |_| true,
            None,
        )
        .unwrap();
    assert_eq!(value, Facts { value: 1 });
    let report = cache.report();
    assert!(!report.enabled);
    assert_eq!(
        report.bypass_reason.as_deref(),
        Some("cannot inspect repository directory identities")
    );
}
