//! `build_index` against TypeScript's `buildIndex` on whole directories (`tests/golden/build-index.mts`): the
//! index must be the same bytes `writeIndex` writes, and the warnings, exclusions and extraction reports the
//! same values, without the extraction cache and with it, cold and warm.
//!
//! - The fixtures: `tests/golden/build/` (`regenerate.sh --build`), built from `git archive HEAD fixtures`.
//! - Bigger repositories: `tests/golden/build-corpus/` (`regenerate.sh --build-corpus <name>=<checkout>`, git
//!   ignores it). The test builds the directory the golden names, and skips with a note when there is none.

mod common;

use std::fs;
use std::path::Path;
use std::process::Command;

use common::{empty_dir, first_difference, golden_dir, repo_root};
use serde_json::Value;
use xpl_indexer::build::{build_index, BuildIndexOptions};

/// The extraction report as JSON, without the time it took.
fn report(extraction: &xpl_indexer::extraction_cache::ExtractionReport) -> Value {
    let mut value = serde_json::to_value(extraction).expect("a report");
    value
        .as_object_mut()
        .expect("an object")
        .shift_remove("wallMs");
    value
}

/// `text` with the root TypeScript built in replaced by `root`.
fn rooted(text: &str, theirs: &str, root: &str) -> String {
    text.replace(theirs, root)
}

/// Build `root` as the golden `<dir>/<name>` was built and compare. `Err` names the first difference.
fn compare(dir: &Path, name: &str, root: &str) -> Result<(), String> {
    let read = |suffix: &str| {
        fs::read_to_string(dir.join(format!("{name}.{suffix}.json")))
            .unwrap_or_else(|error| panic!("{name}.{suffix}.json: {error}"))
    };
    let meta: Value = serde_json::from_str(&read("meta")).expect("the meta file");
    let theirs = meta["root"].as_str().expect("the root of the golden");
    let expected_text = rooted(&read("index"), theirs, root);
    let index_text =
        |index: &xpl_core::SymbolIndex| serde_json::to_string(index).expect("an index") + "\n";
    let same_index = |what: &str, text: &str| -> Result<(), String> {
        if text == expected_text {
            return Ok(());
        }
        let ours: Value = serde_json::from_str(text).expect("our index");
        let theirs: Value = serde_json::from_str(&expected_text).expect("their index");
        Err(format!(
            "{name} ({what}): the index differs: {}",
            first_difference(&theirs, &ours)
                .unwrap_or_else(|| "in key order or number format".into())
        ))
    };
    let same = |what: &str, ours: Value, expected: &Value| -> Result<(), String> {
        let theirs: Value =
            serde_json::from_str(&rooted(&expected.to_string(), theirs, root)).expect("a value");
        match first_difference(&theirs, &ours) {
            None => Ok(()),
            Some(difference) => Err(format!("{name}: {what} differ: {difference}")),
        }
    };

    let built = build_index(BuildIndexOptions {
        precise: Some("off"),
        cache: false,
        ..BuildIndexOptions::new(root)
    })
    .map_err(|error| format!("{name}: {}", error.message))?;
    same_index("without the cache", &index_text(&built.index))?;
    same(
        "the warnings",
        serde_json::to_value(&built.warnings).unwrap(),
        &meta["warnings"],
    )?;
    same(
        "the exclusions",
        serde_json::to_value(&built.exclusions).unwrap(),
        &meta["exclusions"],
    )?;
    same(
        "the extraction reports",
        report(&built.extraction),
        &meta["extraction"],
    )?;

    let _ = fs::remove_dir_all(Path::new(root).join(".explainer/cache"));
    for (run, expected) in ["cold", "warm"]
        .iter()
        .zip(meta["cache"].as_array().expect("two runs"))
    {
        let built = build_index(BuildIndexOptions {
            precise: Some("off"),
            ..BuildIndexOptions::new(root)
        })
        .map_err(|error| format!("{name} ({run}): {}", error.message))?;
        same_index(&format!("{run} cache"), &index_text(&built.index))?;
        same(
            &format!("the {run} extraction reports"),
            report(&built.extraction),
            expected,
        )?;
    }
    let _ = fs::remove_dir_all(Path::new(root).join(".explainer/cache"));
    Ok(())
}

/// `fixtures/<name>` of HEAD in a fresh directory, as `regenerate.sh --build` gave it to TypeScript.
fn fixture(name: &str) -> (common::TempDir, String) {
    let dir = empty_dir();
    let mut archive = Command::new("git")
        .arg("-C")
        .arg(repo_root())
        .args(["archive", "HEAD", &format!("fixtures/{name}")])
        .stdout(std::process::Stdio::piped())
        .spawn()
        .expect("run git archive");
    let untar = Command::new("tar")
        .args(["-x", "-C", dir.path()])
        .stdin(archive.stdout.take().expect("the archive"))
        .status()
        .expect("run tar");
    assert!(archive.wait().expect("git archive").success() && untar.success());
    let root = dir.join(&format!("fixtures/{name}"));
    (dir, root)
}

fn check_fixture(name: &str) {
    let (_dir, root) = fixture(name);
    if let Err(difference) = compare(&golden_dir().join("build"), name, &root) {
        panic!("{difference}");
    }
}

#[test]
fn go_jobrunner_builds_the_index_typescript_builds() {
    check_fixture("go-jobrunner");
}

#[test]
fn java_jobrunner_builds_the_index_typescript_builds() {
    check_fixture("java-jobrunner");
}

#[test]
fn php_jobrunner_builds_the_index_typescript_builds() {
    check_fixture("php-jobrunner");
}

#[test]
fn py_jobrunner_builds_the_index_typescript_builds() {
    check_fixture("py-jobrunner");
}

#[test]
fn rb_jobrunner_builds_the_index_typescript_builds() {
    check_fixture("rb-jobrunner");
}

#[test]
fn rs_jobrunner_builds_the_index_typescript_builds() {
    check_fixture("rs-jobrunner");
}

#[test]
fn ts_jobrunner_builds_the_index_typescript_builds() {
    check_fixture("ts-jobrunner");
}

#[test]
fn every_fixture_has_a_golden() {
    let mut fixtures: Vec<String> = fs::read_dir(repo_root().join("fixtures"))
        .expect("fixtures/")
        .map(|entry| {
            entry
                .expect("an entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    fixtures.sort();
    for name in fixtures {
        assert!(
            golden_dir()
                .join(format!("build/{name}.meta.json"))
                .exists(),
            "no golden for fixtures/{name}: run tests/golden/regenerate.sh --build"
        );
    }
}

/// Every corpus `regenerate.sh --build-corpus` wrote. Run with `--release`: they are large.
#[test]
fn corpora_build_the_index_typescript_builds() {
    let dir = golden_dir().join("build-corpus");
    let mut names: Vec<String> = fs::read_dir(&dir)
        .into_iter()
        .flatten()
        .filter_map(|entry| {
            let name = entry.ok()?.file_name().to_string_lossy().into_owned();
            name.strip_suffix(".meta.json").map(str::to_string)
        })
        .collect();
    names.sort();
    if names.is_empty() {
        eprintln!(
            "skipped: no tests/golden/build-corpus/*.meta.json (regenerate.sh --build-corpus <name>=<checkout>)"
        );
        return;
    }
    let mut failures = Vec::new();
    for name in &names {
        let meta: Value = serde_json::from_str(
            &fs::read_to_string(dir.join(format!("{name}.meta.json"))).expect("the meta file"),
        )
        .expect("the meta file");
        let root = meta["root"].as_str().expect("a root").to_string();
        if !Path::new(&root).is_dir() {
            eprintln!("skipped {name}: {root} is not there (regenerate.sh --build-corpus)");
            continue;
        }
        match compare(&dir, name, &root) {
            Ok(()) => eprintln!("{name}: equal"),
            Err(difference) => failures.push(difference),
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
