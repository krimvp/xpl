//! The config packs (`json`, `yaml`, `toml`) against TypeScript, file by file.
//!
//! `tests/golden/config-facts.mts` wrote what each TypeScript pack extracts, or the error it throws, and the
//! lines of the syntax errors that count; the Rust packs must give the same for the same bytes.
//! `tests/golden/config-tags.sh` rebuilds the golden files.

mod common;

use std::path::Path;

use common::{compare_config_facts, expected, golden, golden_dir, repo_root, unpack_tree};

/// `whole`: the files were written together with the golden file, so every one of them must be compared.
fn assert_equal(name: &str, dir: &Path, golden: &serde_json::Value, whole: bool) {
    let compared = compare_config_facts(dir, golden);
    eprintln!(
        "{name}: {} files compared, {} equal, {} left out (changed since the golden file)",
        compared.files, compared.equal, compared.changed
    );
    assert!(
        compared.differences.is_empty(),
        "{name}: {} of {} files differ from TypeScript\n{}",
        compared.files - compared.equal,
        compared.files,
        compared.differences.join("\n")
    );
    assert!(compared.files > 0, "{name}: nothing compared");
    assert!(
        !whole || compared.changed == 0,
        "{name}: {} files are not the ones the golden file was made from",
        compared.changed
    );
}

/// Edge cases: non-ASCII and astral keys, CRLF, a BOM, invalid UTF-8, duplicate keys, keys with `.`, `#` and
/// `~`, empty and multi-document files, anchors, flow and block styles, inline tables, arrays of tables,
/// dotted keys, comments and trailing commas in JSON, 20,000 levels of nesting, syntax errors.
#[test]
fn the_config_sample_gives_what_typescript_gives() {
    let tree = unpack_tree("config-sample");
    assert_equal(
        "config-sample",
        &tree.root,
        &expected("config-sample.json"),
        true,
    );
}

#[test]
fn the_fixtures_give_what_typescript_gives() {
    assert_equal(
        "config-fixtures",
        &repo_root().join("fixtures"),
        &expected("config-fixtures.json"),
        false,
    );
}

/// Real JSON, YAML and TOML of this machine. `config-tags.sh --corpus` stages the files and writes the golden
/// file; git ignores both.
#[test]
fn the_corpus_gives_what_typescript_gives() {
    let Some(golden) = golden("config-tags-corpus/config.json") else {
        eprintln!(
            "skipped: tests/golden/config-tags-corpus/config.json is not there; \
             run tests/golden/config-tags.sh --corpus"
        );
        return;
    };
    assert_equal(
        "config-corpus",
        &golden_dir().join("config-tags-corpus/config"),
        &golden,
        true,
    );
}
