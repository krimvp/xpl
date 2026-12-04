//! The tags providers against TypeScript, on whole projects.
//!
//! `tests/golden/provider-facts.mts` wrote what `rust-tags`, `ruby-tags` and `php-tags` return for each
//! project; the Rust providers get the same sources and must return the same. `tests/golden/config-tags.sh`
//! rebuilds the golden files.

mod common;

use std::path::Path;

use common::{
    compare_provider_facts, expected, golden, golden_dir, on_big_stack, repo_root, unpack_tree,
};

/// `whole`: the files were written together with the golden file, so every one of them must be compared.
fn assert_equal(name: &str, dir: &Path, golden: serde_json::Value, whole: bool) {
    let dir = dir.to_path_buf();
    let compared = on_big_stack(move || compare_provider_facts(&dir, &golden));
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

#[test]
fn the_tags_sample_gives_what_typescript_gives() {
    let tree = unpack_tree("tags-sample");
    assert_equal(
        "tags-sample",
        &tree.root,
        expected("tags-sample.json"),
        true,
    );
}

#[test]
fn the_fixtures_give_what_typescript_gives() {
    assert_equal(
        "tags-fixtures",
        &repo_root().join("fixtures"),
        expected("tags-fixtures.json"),
        false,
    );
}

/// Real Rust, Ruby and PHP of this machine. `config-tags.sh --corpus` stages the files and writes the golden
/// file; git ignores both.
#[test]
fn the_corpus_gives_what_typescript_gives() {
    let Some(golden) = golden("config-tags-corpus/tags.json") else {
        eprintln!(
            "skipped: tests/golden/config-tags-corpus/tags.json is not there; \
             run tests/golden/config-tags.sh --corpus"
        );
        return;
    };
    assert_equal(
        "tags-corpus",
        &golden_dir().join("config-tags-corpus/tags"),
        golden,
        true,
    );
}
