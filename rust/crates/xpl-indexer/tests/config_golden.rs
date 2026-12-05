//! The config packs (`json`, `yaml`, `toml`) against the recorded answers, file by file.
//!
//! The golden files hold what each pack extracted, or the error it threw, and the lines of the syntax errors
//! that count (rust/PORTING.md, "Tests"); the packs must give the same for the same bytes.

mod common;

use std::path::Path;

use common::{compare_config_facts, expected, repo_root, unpack_tree};

/// `whole`: the files were written together with the golden file, so every one of them must be compared.
fn assert_equal(name: &str, dir: &Path, golden: &serde_json::Value, whole: bool) {
    let compared = compare_config_facts(dir, golden);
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
