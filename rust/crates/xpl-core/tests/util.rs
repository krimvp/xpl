//! `util.rs` against Node: every expected value in `tests/golden/cases.json` ("util") was computed by
//! JavaScript (the TypeScript recorder), on ASCII, accented, CJK and astral strings. TypeScript has no test file for
//! `util.ts`.

mod common;

use std::cmp::Ordering;

use serde_json::{json, Value};
use xpl_core::util::{
    arr, byte_to_utf16, clone_json, cmp, deep_equal, delete_field, is_record, js_entries,
    js_number_to_string, js_slice, js_trim, js_trim_end, js_trim_start, json_quote, json_stringify,
    json_stringify_pretty, json_stringify_pretty_map, set_field, sorted_unique, str_field, unique,
    utf16_at, utf16_index_of, utf16_last_index_of, utf16_len, utf16_slice, utf16_to_byte, JsonMap,
};

fn text(value: &Value) -> &str {
    value.as_str().expect("a string")
}

#[test]
fn string_length_units_trim_lower_case_and_quoting_match_javascript() {
    let cases = common::cases("util");
    let strings = cases["strings"].as_array().expect("strings");
    assert!(strings.len() > 30);
    for case in strings {
        let s = text(&case["s"]);
        assert_eq!(utf16_len(s) as u64, case["length"], "length of {s:?}");
        let units: Vec<u64> = (0..utf16_len(s))
            .map(|i| u64::from(utf16_at(s, i).expect("a unit inside the string")))
            .collect();
        assert_eq!(json!(units), case["units"], "units of {s:?}");
        assert_eq!(utf16_at(s, utf16_len(s)), None);
        assert_eq!(js_trim(s), text(&case["trim"]), "trim of {s:?}");
        assert_eq!(js_trim_start(s), text(&case["trimStart"]), "{s:?}");
        assert_eq!(js_trim_end(s), text(&case["trimEnd"]), "{s:?}");
        // `toLowerCase` is `str::to_lowercase`: the ports rely on it (name_similarity, suggest_files)
        assert_eq!(s.to_lowercase(), text(&case["lower"]), "lower of {s:?}");
        assert_eq!(json_quote(s), text(&case["quote"]), "quote of {s:?}");
    }
}

#[test]
fn slice_matches_javascript_wherever_the_cut_is_not_inside_a_surrogate_pair() {
    let cases = common::cases("util");
    let slices = cases["slices"].as_array().expect("slices");
    assert!(slices.len() > 2000);
    for case in slices {
        let s = text(&case[0]);
        let start = case[1].as_i64().expect("start");
        let end = case[2].as_i64();
        assert_eq!(
            js_slice(s, start, end),
            text(&case[3]),
            "{s:?}.slice({start}, {end:?})"
        );
        if let (Ok(start), Some(Ok(end))) = (usize::try_from(start), end.map(usize::try_from)) {
            assert_eq!(utf16_slice(s, start, end), text(&case[3]));
        }
    }
}

/// JavaScript would cut the character in two; a Rust string cannot hold a half, so the cut moves to the
/// start of the character: the piece before the cut loses it, the piece after the cut has all of it.
#[test]
fn a_cut_inside_a_surrogate_pair_moves_to_the_start_of_the_character() {
    assert_eq!(js_slice("a😀b", 0, Some(2)), "a");
    assert_eq!(js_slice("a😀b", 2, None), "😀b");
    assert_eq!(utf16_slice("😀", 0, 1), "");
    assert_eq!(utf16_slice("😀", 1, 2), "😀");
    // a search that starts inside the pair cannot find the character it starts in
    assert_eq!(utf16_index_of("a😀b😀", "😀", 2), Some(4));
    assert_eq!(utf16_index_of("a😀b", "😀", 2), None);
    assert_eq!(utf16_to_byte("a😀b", 2), 1);
    assert_eq!(utf16_to_byte("a😀b", 3), 5);
    assert_eq!(utf16_to_byte("a😀b", 99), 6);
    assert_eq!(byte_to_utf16("a😀b", 5), 3);
    assert_eq!(byte_to_utf16("a😀b", 3), 1);
    assert_eq!(byte_to_utf16("a😀b", 99), 4);
    assert_eq!(byte_to_utf16("héllo", 3), 2);
}

#[test]
fn index_of_and_last_index_of_count_utf16_units() {
    let cases = common::cases("util");
    let searches = cases["indexOf"].as_array().expect("indexOf");
    assert!(searches.len() > 1000);
    for case in searches {
        let (s, needle) = (text(&case[0]), text(&case[1]));
        let wanted = usize::try_from(case[3].as_i64().expect("an index")).ok();
        match case[2].as_u64() {
            Some(from) => assert_eq!(
                utf16_index_of(s, needle, from as usize),
                wanted,
                "{s:?}.indexOf({needle:?}, {from})"
            ),
            None => assert_eq!(
                utf16_last_index_of(s, needle),
                wanted,
                "{s:?}.lastIndexOf({needle:?})"
            ),
        }
    }
}

#[test]
fn cmp_orders_by_utf16_code_unit_like_javascript() {
    let cases = common::cases("util");
    for case in cases["cmp"].as_array().expect("cmp") {
        let (a, b) = (text(&case[0]), text(&case[1]));
        let wanted = match case[2].as_i64() {
            Some(-1) => Ordering::Less,
            Some(0) => Ordering::Equal,
            _ => Ordering::Greater,
        };
        assert_eq!(cmp(a, b), wanted, "cmp({a:?}, {b:?})");
    }
    // where UTF-8 byte order and UTF-16 unit order disagree
    assert_eq!(cmp("\u{e000}", "😀"), Ordering::Greater);
    assert_eq!("\u{e000}".cmp("😀"), Ordering::Less);

    let sorted = common::strings(&cases["sorted"][0]);
    let mut ours = sorted.clone();
    ours.reverse();
    ours.sort_by(|a, b| cmp(a, b));
    assert_eq!(ours, sorted);

    let doubled: Vec<&str> = sorted.iter().chain(sorted.iter()).rev().copied().collect();
    assert_eq!(
        sorted_unique(doubled),
        common::strings(&cases["sortedUnique"][0])
    );
    assert_eq!(
        unique(["b", "a", "b", "c", "a", ""]),
        common::strings(&cases["unique"][0])
    );
}

#[test]
fn numbers_print_as_javascript_prints_them() {
    let cases = common::cases("util");
    let numbers = cases["numbers"].as_array().expect("numbers");
    assert!(numbers.len() > 25);
    for case in numbers {
        // the first item is the number as JSON text, the second is `String(n)`
        let n: f64 = text(&case[0]).parse().expect("a number");
        assert_eq!(js_number_to_string(n), text(&case[1]), "{}", case[0]);
        assert_eq!(js_number_to_string(-n), {
            let positive = text(&case[1]);
            if n == 0.0 {
                "0".to_string()
            } else if let Some(rest) = positive.strip_prefix('-') {
                rest.to_string()
            } else {
                format!("-{positive}")
            }
        });
    }
    assert_eq!(js_number_to_string(-0.0), "0");
    assert_eq!(js_number_to_string(f64::NAN), "NaN");
    assert_eq!(js_number_to_string(f64::INFINITY), "Infinity");
    assert_eq!(js_number_to_string(f64::NEG_INFINITY), "-Infinity");
}

#[test]
fn json_text_is_what_json_stringify_writes_after_json_parse() {
    let cases = common::cases("util");
    let documents = cases["json"].as_array().expect("json");
    assert!(documents.len() > 12);
    for case in documents {
        let source = text(&case["text"]);
        let value: Value = serde_json::from_str(source).expect("JSON");
        assert_eq!(json_stringify(&value), text(&case["compact"]), "{source}");
        assert_eq!(
            json_stringify_pretty(&value),
            text(&case["pretty"]),
            "{source}"
        );
        if let Value::Object(map) = &value {
            assert_eq!(json_stringify_pretty_map(map), text(&case["pretty"]));
        }
    }
}

#[test]
fn deep_equal_and_is_record_match_javascript() {
    let cases = common::cases("util");
    let pairs = cases["deepEqual"].as_array().expect("deepEqual");
    assert!(pairs.len() > 15);
    for case in pairs {
        assert_eq!(
            deep_equal(&case[0], &case[1]),
            case[2].as_bool().expect("a flag"),
            "deepEqual({}, {})",
            case[0],
            case[1]
        );
        assert_eq!(deep_equal(&case[1], &case[0]), case[2] == true);
    }
    for case in cases["isRecord"].as_array().expect("isRecord") {
        assert_eq!(
            is_record(&case[0]),
            case[1] == true,
            "isRecord({})",
            case[0]
        );
    }
    let nested = json!({ "a": [1, { "b": null }] });
    assert_eq!(clone_json(&nested), nested);
}

/// `obj[key] = value` and `delete obj[key]` keep the order of the other keys, which is the order of the keys in
/// a written explainer. `Map::remove` does not (it moves the last key into the hole): never use it.
#[test]
fn fields_are_set_and_deleted_as_javascript_does_it() {
    let mut map = JsonMap::new();
    for key in ["id", "kind", "label", "anchors", "provenance"] {
        set_field(&mut map, key, json!(key));
    }
    set_field(&mut map, "label", json!("new")); // an existing key keeps its place
    set_field(&mut map, "detail", json!("d")); // a new key goes last
    assert_eq!(delete_field(&mut map, "kind"), Some(json!("kind")));
    assert_eq!(delete_field(&mut map, "kind"), None);
    assert_eq!(
        json_stringify(&Value::Object(map.clone())),
        r#"{"id":"id","label":"new","anchors":"anchors","provenance":"provenance","detail":"d"}"#
    );

    // keys that are array indices come first, in numeric order, as in `Object.keys`
    let layout: JsonMap = serde_json::from_str(r#"{"b":1,"10":2,"9":3,"01":4}"#).expect("JSON");
    let keys: Vec<&str> = js_entries(&layout)
        .into_iter()
        .map(|(key, _)| key.as_str())
        .collect();
    assert_eq!(keys, ["9", "10", "b", "01"]);

    let value = json!({ "name": "x", "count": 3, "list": [1, 2], "none": null });
    assert_eq!(str_field(&value, "name"), Some("x"));
    assert_eq!(str_field(&value, "count"), None);
    assert_eq!(str_field(&value, "missing"), None);
    assert_eq!(arr(value.get("list")).len(), 2);
    assert!(arr(value.get("name")).is_empty());
    assert!(arr(value.get("missing")).is_empty());
}

#[test]
fn js_integer_is_number_is_integer_and_keeps_the_value() {
    use xpl_core::util::js_integer;
    // `[value, Number.isInteger(value)]`, written by the TypeScript recorder
    let cases = common::golden_list("source.cases.json", "integers").remove(0);
    let cases = cases.as_array().expect("a list");
    assert!(cases.len() >= 17);
    for case in cases {
        assert_eq!(
            js_integer(&case[0]).is_some(),
            case[1].as_bool().expect("a flag"),
            "{}",
            case[0]
        );
    }
    assert_eq!(js_integer(&json!(2)), Some(2));
    assert_eq!(js_integer(&json!(2.0)), Some(2));
    assert_eq!(js_integer(&json!(-3)), Some(-3));
    // a whole number outside `i64` is the nearest end of it
    assert_eq!(js_integer(&json!(1e300)), Some(i64::MAX));
    assert_eq!(js_integer(&json!(-1e300)), Some(i64::MIN));
}
