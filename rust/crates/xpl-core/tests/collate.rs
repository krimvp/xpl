//! `locale_compare` against what Node printed for `list.sort((a, b) => a.localeCompare(b))` with `LANG` unset.

use xpl_core::collate::locale_compare;

#[test]
fn orders_like_localecompare_in_node_under_an_english_locale() {
    let mut list = vec![
        "b", "A", "a", "B", "_x", "1", "a.b", "a-b", "a_b", "ab", "é", "z", "Z", "a/b", "aB", "Ab",
        "ø", "10", "9", "$x",
    ];
    list.sort_by(|a, b| locale_compare(a, b));
    assert_eq!(
        list,
        [
            "_x", "$x", "1", "10", "9", "a", "A", "a_b", "a-b", "a.b", "a/b", "ab", "aB", "Ab",
            "b", "B", "é", "ø", "z", "Z"
        ]
    );
}

#[test]
fn orders_paths_like_node() {
    // node -e 'console.log(JSON.stringify(["src/b.ts","src/a/x.ts","src/A.ts","src/a.ts","src/a-b.ts","src/a_b.ts","src/ab.ts","README.md","src/10.ts","src/2.ts"].sort((a,b)=>a.localeCompare(b))))'
    let mut list = vec![
        "src/b.ts",
        "src/a/x.ts",
        "src/A.ts",
        "src/a.ts",
        "src/a-b.ts",
        "src/a_b.ts",
        "src/ab.ts",
        "README.md",
        "src/10.ts",
        "src/2.ts",
    ];
    list.sort_by(|a, b| locale_compare(a, b));
    assert_eq!(list, NODE_PATHS);
}

const NODE_PATHS: [&str; 10] = [
    "README.md",
    "src/10.ts",
    "src/2.ts",
    "src/a_b.ts",
    "src/a-b.ts",
    "src/a.ts",
    "src/A.ts",
    "src/a/x.ts",
    "src/ab.ts",
    "src/b.ts",
];
