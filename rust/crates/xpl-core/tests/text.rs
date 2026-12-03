//! Port of `packages/core/test/text.test.ts`, then the same functions against TypeScript's answers
//! (`tests/golden/cases.json`) and against the hashes in real indexes.

mod common;

use std::fs;

use xpl_core::{
    hash_normalized, hash_range, hash_text, normalize_lines, slice_line_array, slice_lines,
    split_lines, Range,
};

#[test]
fn hashes_preserve_indentation_and_blank_lines_canonicalizing_crlf_only() {
    let h = hash_text("if (x) {\n  y();\n}");
    // toMatch(/^sha256-v2:[0-9a-f]{12}$/)
    let digest = h.strip_prefix("sha256-v2:").expect("the hash prefix");
    assert_eq!(digest.len(), 12);
    assert!(digest
        .chars()
        .all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c)));
    assert_ne!(hash_text("if (x) {\n\n        y();\r\n}\n"), h);
    assert_eq!(hash_text("if (x) {\r\n  y();\r\n}"), h);
    assert_ne!(hash_text("if (x) {\n  z();\n}"), h);
}

#[test]
fn slices_1_based_inclusive_full_lines() {
    let text = "one\ntwo\nthree\nfour";
    assert_eq!(split_lines(text).len(), 4);
    assert_eq!(slice_lines(text, &Range::lines(2, 3)), "two\nthree");
    assert_eq!(slice_lines(text, &Range::lines(3, 9)), "three\nfour");
    assert_eq!(slice_lines(text, &Range::lines(3, 2)), "");
}

// ─── Compared with TypeScript ───────────────────────────────────────────────────────────────────

#[test]
fn lines_slices_and_hashes_match_typescript_on_every_line_ending_and_on_non_ascii_text() {
    let cases = common::cases("text");
    let texts = cases["texts"].as_array().expect("texts");
    assert!(texts.len() > 10);
    for case in texts {
        let text = case["text"].as_str().expect("text");
        let lines = split_lines(text);
        assert_eq!(lines, common::strings(&case["lines"]), "{text:?}");
        assert_eq!(normalize_lines(&lines), case["normalized"], "{text:?}");
        assert_eq!(hash_text(text), case["hash"], "{text:?}");
        assert_eq!(hash_normalized(text), case["hashNormalized"], "{text:?}");
        for range in case["ranges"].as_array().expect("ranges") {
            let lines_of = Range::lines(
                range[0].as_i64().expect("startLine"),
                range[1].as_i64().expect("endLine"),
            );
            assert_eq!(slice_lines(text, &lines_of), range[2], "{text:?} {range}");
            assert_eq!(slice_line_array(&lines, &lines_of), range[3], "{text:?}");
            assert_eq!(hash_range(text, &lines_of), range[4], "{text:?} {range}");
        }
    }
}

/// The TypeScript indexer hashed every file and every symbol of the fixtures; the same text hashed here
/// must give the hashes and line counts its indexes hold.
#[test]
fn the_hashes_in_the_fixture_indexes_are_the_hashes_of_the_fixture_files() {
    let mut symbols = 0;
    for (name, text) in common::golden_indexes() {
        let fixture = common::repo_root().join("fixtures").join(&name);
        if !fixture.is_dir() {
            continue; // the index of the repository itself: its files have changed since
        }
        let index = common::read_index(&text);
        for file in &index.files {
            let path = fixture.join(&file.path);
            let source =
                fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
            assert_eq!(hash_text(&source), file.hash, "{name}: {}", file.path);
            assert_eq!(
                split_lines(&source).len() as i64,
                file.lines,
                "{name}: {}",
                file.path
            );
            for symbol in index.symbols.iter().filter(|s| s.file == file.path) {
                assert_eq!(
                    hash_range(&source, &symbol.range),
                    symbol.hash,
                    "{name}: {}",
                    symbol.id
                );
                symbols += 1;
            }
        }
    }
    assert!(
        symbols > 500,
        "the fixtures hold several hundred symbols, {symbols} were checked"
    );
}
