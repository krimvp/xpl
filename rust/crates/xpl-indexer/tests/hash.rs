//! Port of `packages/indexer/test/hash.test.ts`.
//!
//! Not ported: the `loneSurrogate` text (a Rust `&str` cannot hold a lone surrogate; text read from a file
//! never has one, in either implementation) and the timing test (a clock in a test fails on a busy machine,
//! and `FileHasher` has no slow path to fall into).

use xpl_core::{hash_text, slice_lines, split_lines, Range};
use xpl_indexer::hash::{fast_hashing_matches_core, FileHasher};

fn texts() -> Vec<(&'static str, String)> {
    let long: Vec<String> = (0..500).map(|i| format!("  line {i}  ")).collect();
    vec![
        ("plain", "one\ntwo\nthree\n".to_string()),
        ("crlf", "one\r\ntwo\r\n\r\nthree\r\n".to_string()),
        ("blank", "\n\n   \n\t\n".to_string()),
        ("empty", String::new()),
        (
            "indent",
            "class A {\n    m() {\n\t\treturn 1;\n    }\n}\n".to_string(),
        ),
        (
            "unicode",
            "café\n😀 smile\n\u{a0}nbsp\u{a0}\n\u{feff}bom line\n".to_string(),
        ),
        ("spaces", "  a  \n  b  \n".to_string()),
        ("long", long.join("\n")),
    ]
}

#[test]
fn the_line_by_line_digest_is_the_one_core_gives() {
    assert!(fast_hashing_matches_core());
}

#[test]
fn the_whole_file_and_every_range_hash_as_core_hashes_the_sliced_text() {
    for (name, text) in texts() {
        let lines = split_lines(&text);
        let hasher = FileHasher::new(&lines);
        assert_eq!(hasher.hash_file(), hash_text(&text), "{name}");
        // a spread of ranges, including empty, inverted and out-of-bounds ones
        let n = lines.len() as i64;
        for start_line in [0, 1, 2, 3, (n - 1).max(1), n, n + 3] {
            for end_line in [
                start_line - 1,
                start_line,
                start_line + 1,
                start_line + 7,
                n,
                n + 5,
            ] {
                let range = Range {
                    start_line,
                    end_line,
                    ..Range::default()
                };
                assert_eq!(
                    hasher.hash_range(start_line, end_line),
                    hash_text(&slice_lines(&text, &range)),
                    "{name} {start_line}-{end_line}"
                );
            }
        }
    }
}

#[test]
fn it_preserves_indentation_and_blank_lines_canonicalizing_crlf() {
    let hash = |text: &str| FileHasher::new(&split_lines(text)).hash_file();
    let a = hash("  x = 1\r\n\r\n\ty = 2\r\n");
    assert_ne!(a, hash("x = 1\ny = 2"));
    assert_eq!(a, hash("  x = 1\n\n\ty = 2\n"));
    let digits = a.strip_prefix("sha256-v2:").expect("the versioned prefix");
    assert_eq!(digits.len(), 12);
    assert!(digits.chars().all(|c| matches!(c, '0'..='9' | 'a'..='f')));
}
