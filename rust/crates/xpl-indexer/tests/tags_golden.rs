//! The tags providers against the recorded answers, on whole projects.
//!
//! The golden files hold what `rust-tags`, `ruby-tags` and `php-tags` returned for each project
//! (rust/PORTING.md, "Tests"); the providers get the same sources and must return the same.

mod common;

use std::path::Path;

use common::{compare_provider_facts, expected, on_big_stack, repo_root, unpack_tree};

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
        "{name}: {} of {} files differ from the recorded answers\n{}",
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
