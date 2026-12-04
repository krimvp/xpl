//! `index_pack.rs`: the packed index of real indexes against the one TypeScript's `packIndex` writes
//! (`tests/golden/<name>.expected.json`), and back. TypeScript tests packing through the bundle
//! (`bundle.test.ts`), which is not ported yet.

mod common;

use serde_json::{json, Value};
use xpl_core::util::utf16_len;
use xpl_core::{
    hash_normalized, is_packed_index, pack_index, unpack_index, PackedIndex, PackedRefEntry,
    PackedSymbolEntry, Range, SymbolIndex, INDEX_PACKING,
};

fn packed_json(index: &SymbolIndex) -> String {
    serde_json::to_string(&pack_index(index)).expect("JSON")
}

/// The text is compared whole for the small indexes and by length and hash for the others.
#[test]
fn a_packed_real_index_is_the_json_typescript_writes() {
    for (name, text) in common::golden_indexes() {
        let index = common::read_index(&text);
        let expected = common::expected(&name);
        let wanted = &expected["pack"][0];
        let packed = pack_index(&index);
        let count = |packed_entries: usize| json!(packed_entries);
        assert_eq!(json!(packed.ids.len()), wanted["ids"], "{name}");
        assert_eq!(
            count(
                packed
                    .symbols
                    .iter()
                    .filter(|s| matches!(s, PackedSymbolEntry::Packed(_)))
                    .count()
            ),
            wanted["packedSymbols"],
            "{name}"
        );
        assert_eq!(
            count(
                packed
                    .refs
                    .iter()
                    .filter(|r| matches!(r, PackedRefEntry::Packed(_)))
                    .count()
            ),
            wanted["packedRefs"],
            "{name}"
        );
        let ours = packed_json(&index);
        if let Some(theirs) = wanted["json"].as_str() {
            assert!(ours == theirs, "{name}: the packed JSON differs");
        }
        assert_eq!(json!(utf16_len(&ours)), wanted["length"], "{name}");
        assert_eq!(hash_normalized(&ours), wanted["hash"], "{name}");
    }
}

#[test]
fn a_packed_index_unpacks_to_the_index_it_was_packed_from() {
    for (name, text) in common::golden_indexes() {
        let index = common::read_index(&text);
        let json = packed_json(&index);
        // as a bundle page is read: JSON first, then the question, then the typed form
        let value: Value = serde_json::from_str(&json).expect("JSON");
        assert!(is_packed_index(&value), "{name}");
        let packed: PackedIndex = serde_json::from_value(value).expect("a packed index");
        assert_eq!(packed, pack_index(&index), "{name}");
        let unpacked = unpack_index(packed).expect("unpacks");
        assert_eq!(unpacked, index, "{name}");
        assert!(
            serde_json::to_string(&unpacked).expect("JSON") + "\n" == text,
            "{name}"
        );
    }
}

#[test]
fn only_an_object_with_the_packing_mark_is_a_packed_index() {
    assert!(is_packed_index(&json!({ "packing": INDEX_PACKING })));
    assert!(!is_packed_index(&json!({ "packing": "xpl-index-pack@2" })));
    assert!(!is_packed_index(
        &json!({ "schema": "code-explainer/index@0" })
    ));
    assert!(!is_packed_index(&json!(null)));
    assert!(!is_packed_index(&json!([INDEX_PACKING])));
    let (_, text) = &common::golden_indexes()[0];
    assert!(!is_packed_index(&serde_json::from_str(text).expect("JSON")));
}

/// `packIndex` keeps an entry as an object when the array form cannot say all of it.
#[test]
fn an_entry_that_does_not_fit_the_packing_stays_an_object() {
    let mut index = common::jobrunner().index;
    // a symbol whose id is not `<file>#<path>`, one whose range has columns
    index.symbols[1].path = "Other".to_string();
    index.symbols[2].range = Range {
        start_line: 30,
        start_col: Some(1),
        end_line: 40,
        end_col: Some(2),
    };
    // a reference with one column only, one with a column 0 (the array form's "no column")
    index.refs[0].site.end_col = None;
    index.refs[1].site.start_col = Some(0);
    // a whole-line reference and one with a provider do fit
    index.refs[2].site = Range::lines(76, 78);
    index.refs[3].provider = Some(1);
    index.symbols[3].provider = Some(0);

    let packed = pack_index(&index);
    let plain_symbols: Vec<usize> = (0..packed.symbols.len())
        .filter(|n| matches!(packed.symbols[*n], PackedSymbolEntry::Plain(_)))
        .collect();
    let plain_refs: Vec<usize> = (0..packed.refs.len())
        .filter(|n| matches!(packed.refs[*n], PackedRefEntry::Plain(_)))
        .collect();
    assert_eq!(plain_symbols, [1, 2]);
    assert_eq!(plain_refs, [0, 1]);

    let json = serde_json::to_value(&packed).expect("JSON");
    assert_eq!(json["symbols"][1]["path"], "Other");
    // [id, kind, startLine, endLine, hash, parent, provider?]
    assert_eq!(json["symbols"][0].as_array().map(Vec::len), Some(6));
    assert_eq!(json["symbols"][3].as_array().map(Vec::len), Some(7));
    assert_eq!(json["symbols"][0][5], -1, "a symbol without a parent");
    // [from, to, kind, startLine, lines, startCol, endCol, precise, provider?]
    assert_eq!(
        json["refs"][2],
        json!([json["refs"][2][0], json["refs"][2][1], 0, 76, 2, 0, 0, 1])
    );
    assert_eq!(json["refs"][3].as_array().map(Vec::len), Some(9));
    assert_eq!(json["refs"][5][7], 0, "a heuristic reference");

    let back: PackedIndex = serde_json::from_value(json).expect("a packed index");
    assert_eq!(unpack_index(back).expect("unpacks"), index);
}

/// TypeScript throws a `TypeError` or builds an entry with `undefined` in it; here a damaged pack is an error.
#[test]
fn a_packed_entry_that_names_an_id_or_a_kind_that_is_not_there_is_an_error() {
    let index = common::jobrunner().index;
    let damaged = |change: fn(&mut Value)| -> Result<SymbolIndex, String> {
        let mut json = serde_json::to_value(pack_index(&index)).expect("JSON");
        change(&mut json);
        let packed: PackedIndex = serde_json::from_value(json).map_err(|e| e.to_string())?;
        unpack_index(packed).map_err(|e| e.message)
    };
    assert!(damaged(|_| {}).is_ok());
    assert_eq!(
        damaged(|json| json["symbols"][0][0] = json!(9999)),
        Err("The packed index names id 9999, but it lists 19 ids.".to_string())
    );
    assert!(damaged(|json| json["symbols"][0][5] = json!(-2)).is_err());
    assert!(damaged(|json| json["symbols"][0][1] = json!(9)).is_err());
    assert!(damaged(|json| json["refs"][0][1] = json!(9999)).is_err());
    assert!(damaged(|json| json["refs"][0][2] = json!(8)).is_err());
    // not the shape of an entry at all: the reader says so
    assert!(damaged(|json| json["refs"][0] = json!([1, 2, 3])).is_err());
    assert!(damaged(|json| json["symbols"][0] = json!("x")).is_err());
}
