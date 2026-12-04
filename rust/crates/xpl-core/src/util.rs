//! Port of `packages/core/src/util.ts`, followed by the JavaScript behaviour every other module needs
//! (PORTING.md, "JavaScript behaviour the port must reproduce"): UTF-16 string indices, `trim`, number
//! and JSON text as `JSON.stringify` writes them, and field access on JSON objects by name.
//!
//! TypeScript does not re-export `util.ts`; here it is public, because the indexer and the CLI need the
//! same helpers. Add to this file. Do not write a second copy.

use std::cmp::Ordering;
use std::hash::Hash;

use indexmap::IndexSet;
use serde_json::{Map, Number, Value};

/// A JSON object as `JSON.parse` gives it: keys keep their insertion order (`preserve_order`).
pub type JsonMap = Map<String, Value>;

/// Locale-independent string comparison, so every ordering is deterministic across machines.
///
/// JavaScript's `<` on strings: by UTF-16 code unit. That is not the byte order of UTF-8 (Rust's `str::cmp`)
/// for a character above U+FFFF against one in U+E000..U+FFFF. Use it as `list.sort_by(|a, b| cmp(a, b))`.
pub fn cmp(a: &str, b: &str) -> Ordering {
    a.encode_utf16().cmp(b.encode_utf16())
}

/// Deep copy of JSON-shaped data (explainers, patches). `undefined` properties are dropped.
///
/// A `serde_json::Value` has no `undefined`, so this is `clone`. It exists so a port reads like its source.
pub fn clone_json<T: Clone>(value: &T) -> T {
    value.clone()
}

/// `typeof value === "object" && value !== null && !Array.isArray(value)`.
pub fn is_record(value: &Value) -> bool {
    value.is_object()
}

/// Structural equality of JSON-shaped data. Missing and `undefined` properties are equal.
///
/// Key order does not count. Numbers are equal when their values are (`1` and `1.0`), as in JavaScript.
/// A key that is missing on one side and `null` on the other is a difference, as in JavaScript.
pub fn deep_equal(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Null, Value::Null) => true,
        (Value::Bool(x), Value::Bool(y)) => x == y,
        (Value::Number(x), Value::Number(y)) => x == y || x.as_f64() == y.as_f64(),
        (Value::String(x), Value::String(y)) => x == y,
        (Value::Array(x), Value::Array(y)) => {
            x.len() == y.len() && x.iter().zip(y).all(|(p, q)| deep_equal(p, q))
        }
        (Value::Object(x), Value::Object(y)) => {
            x.len() == y.len()
                && x.iter()
                    .all(|(key, p)| y.get(key).is_some_and(|q| deep_equal(p, q)))
        }
        _ => false,
    }
}

/// Distinct values in first-seen order.
pub fn unique<T: Hash + Eq>(values: impl IntoIterator<Item = T>) -> Vec<T> {
    values
        .into_iter()
        .collect::<IndexSet<T>>()
        .into_iter()
        .collect()
}

/// Sorted distinct strings.
pub fn sorted_unique<S: Into<String>>(values: impl IntoIterator<Item = S>) -> Vec<String> {
    let mut out = unique(values.into_iter().map(Into::into));
    out.sort_by(|a, b| cmp(a, b));
    out
}

// ─── UTF-16 indices (Rust only) ─────────────────────────────────────────────────────────────────
//
// A JavaScript string index counts UTF-16 code units. A Rust `&str` index counts UTF-8 bytes. Every number
// that TypeScript computes from a string and that reaches a file or the output (a column, a `span`, a cut-off
// length, a padded table) must be counted in UTF-16 units: use these helpers.
//
// A Rust string cannot hold half a surrogate pair. Where JavaScript would cut a character above U+FFFF in two,
// these helpers cut before it: the character goes to the piece that starts there, so pieces cut at any
// indices still add up to the whole string.

/// `s.length`: the number of UTF-16 code units.
pub fn utf16_len(s: &str) -> usize {
    if s.is_ascii() {
        s.len()
    } else {
        s.chars().map(char::len_utf16).sum()
    }
}

/// The byte offset of the UTF-16 index `index` in `s`. An index past the end gives `s.len()`; an index
/// inside a surrogate pair gives the start of that character.
pub fn utf16_to_byte(s: &str, index: usize) -> usize {
    let mut units = 0;
    for (byte, ch) in s.char_indices() {
        let next = units + ch.len_utf16();
        if next > index {
            return byte;
        }
        units = next;
    }
    s.len()
}

/// The UTF-16 index of the byte offset `byte` in `s`. An offset past the end gives `utf16_len(s)`; an
/// offset inside a character gives the index of that character.
pub fn byte_to_utf16(s: &str, byte: usize) -> usize {
    let mut units = 0;
    for (at, ch) in s.char_indices() {
        if at + ch.len_utf8() > byte {
            return units;
        }
        units += ch.len_utf16();
    }
    units
}

/// `s.slice(start, end)` for indices that are not negative: the text from UTF-16 index `start` up to, not
/// including, `end`. Indices past the end are clamped; `start >= end` gives `""`.
pub fn utf16_slice(s: &str, start: usize, end: usize) -> &str {
    if start >= end {
        return "";
    }
    let from = utf16_to_byte(s, start);
    let to = utf16_to_byte(s, end).max(from);
    &s[from..to]
}

/// `s.slice(start, end)` with JavaScript's rules: a negative index counts from the end, `end: None` is the
/// end of the string.
pub fn js_slice(s: &str, start: i64, end: Option<i64>) -> &str {
    let len = utf16_len(s) as i64;
    let clamp = |index: i64| -> usize {
        if index < 0 {
            (len + index).max(0) as usize
        } else {
            index.min(len) as usize
        }
    };
    utf16_slice(s, clamp(start), clamp(end.unwrap_or(len)))
}

/// `haystack.indexOf(needle, from)`: the UTF-16 index of the first occurrence at or after UTF-16 index
/// `from`, or `None` where JavaScript gives `-1`.
pub fn utf16_index_of(haystack: &str, needle: &str, from: usize) -> Option<usize> {
    if needle.is_empty() {
        return Some(from.min(utf16_len(haystack)));
    }
    let mut start = utf16_to_byte(haystack, from);
    if byte_to_utf16(haystack, start) < from {
        // `from` is inside a surrogate pair: a match starts at the next character at the earliest
        start += haystack[start..].chars().next().map_or(0, char::len_utf8);
    }
    let found = haystack[start..].find(needle)?;
    Some(byte_to_utf16(haystack, start + found))
}

/// `haystack.lastIndexOf(needle)`: the UTF-16 index of the last occurrence, or `None` for `-1`.
pub fn utf16_last_index_of(haystack: &str, needle: &str) -> Option<usize> {
    haystack
        .rfind(needle)
        .map(|byte| byte_to_utf16(haystack, byte))
}

/// `s.charCodeAt(index)`: the UTF-16 code unit at `index`, or `None` past the end (JavaScript: `NaN`).
pub fn utf16_at(s: &str, index: usize) -> Option<u16> {
    s.encode_utf16().nth(index)
}

// ─── Trimming (Rust only) ───────────────────────────────────────────────────────────────────────

/// What `String.prototype.trim` removes: Unicode white space and line terminators. The same set as
/// `char::is_whitespace`, except that JavaScript also trims U+FEFF and does not trim U+0085.
pub fn is_js_whitespace(ch: char) -> bool {
    ch == '\u{feff}' || (ch != '\u{85}' && ch.is_whitespace())
}

/// `s.trim()`.
pub fn js_trim(s: &str) -> &str {
    s.trim_matches(is_js_whitespace)
}

/// `s.trimStart()`.
pub fn js_trim_start(s: &str) -> &str {
    s.trim_start_matches(is_js_whitespace)
}

/// `s.trimEnd()`.
pub fn js_trim_end(s: &str) -> &str {
    s.trim_end_matches(is_js_whitespace)
}

// ─── Numbers and JSON text (Rust only) ──────────────────────────────────────────────────────────

/// `String(value)` for a number: `1` for `1.0`, `0.1`, `1e+21`, `1.5e-7`, `0` for `-0`... (ECMAScript
/// `Number::toString`). Rust's `{}` prints `1e21` as `1000000000000000000000` and serde prints `1.0`.
pub fn js_number_to_string(value: f64) -> String {
    if value.is_nan() {
        return "NaN".to_string();
    }
    if value == 0.0 {
        return "0".to_string();
    }
    if value.is_infinite() {
        return if value > 0.0 { "Infinity" } else { "-Infinity" }.to_string();
    }
    // `{:e}` gives the shortest digits that read back as the same number, which is what JavaScript prints.
    let formatted = format!("{:e}", value.abs());
    let (mantissa, exponent) = formatted
        .split_once('e')
        .unwrap_or((formatted.as_str(), "0"));
    let digits: String = mantissa.chars().filter(|c| *c != '.').collect();
    let k = digits.len() as i32;
    let n = exponent.parse::<i32>().unwrap_or(0) + 1;
    let mut out = String::new();
    if value < 0.0 {
        out.push('-');
    }
    if k <= n && n <= 21 {
        out.push_str(&digits);
        out.push_str(&"0".repeat((n - k) as usize));
    } else if 0 < n && n <= 21 {
        out.push_str(&digits[..n as usize]);
        out.push('.');
        out.push_str(&digits[n as usize..]);
    } else if -6 < n && n <= 0 {
        out.push_str("0.");
        out.push_str(&"0".repeat((-n) as usize));
        out.push_str(&digits);
    } else {
        out.push_str(&digits[..1]);
        if k > 1 {
            out.push('.');
            out.push_str(&digits[1..]);
        }
        out.push('e');
        out.push(if n - 1 < 0 { '-' } else { '+' });
        out.push_str(&(n - 1).abs().to_string());
    }
    out
}

/// `JSON.stringify(text)` for a string: the text in double quotes, escaped as JavaScript escapes it.
pub fn json_quote(text: &str) -> String {
    // serde_json escapes the same characters the same way: `"`, `\`, and the control characters below
    // U+0020 as `\b \f \n \r \t` or `\u00xx` in lower case.
    Value::String(text.to_string()).to_string()
}

/// `JSON.stringify(value)`: one line, no spaces.
///
/// Differs from `serde_json::to_string` where JavaScript does: a whole float is written without `.0`
/// (`12.0` in a file comes back as `12`), exponents are JavaScript's (`1e+21`), a whole number above 2^53
/// is rounded to a double, and keys that are array indices (`"0"`, `"17"`) come first, in numeric order.
/// Typed values go through `serde_json::to_value` first.
pub fn json_stringify(value: &Value) -> String {
    let mut out = String::new();
    write_json(value, None, 0, &mut out);
    out
}

/// `JSON.stringify(value, null, 2)`: two-space indent, no trailing newline. See [`json_stringify`].
/// An explainer file is this plus `"\n"` (`jsonFile` in the CLI).
pub fn json_stringify_pretty(value: &Value) -> String {
    let mut out = String::new();
    write_json(value, Some(2), 0, &mut out);
    out
}

/// [`json_stringify`] for an object held as a map, without copying it.
pub fn json_stringify_map(map: &JsonMap) -> String {
    let mut out = String::new();
    write_json_object(map, None, 0, &mut out);
    out
}

/// [`json_stringify_pretty`] for an object held as a map (the inside of an `Explainer`), without copying it.
pub fn json_stringify_pretty_map(map: &JsonMap) -> String {
    let mut out = String::new();
    write_json_object(map, Some(2), 0, &mut out);
    out
}

fn write_json_newline(indent: Option<usize>, depth: usize, out: &mut String) {
    if let Some(width) = indent {
        out.push('\n');
        out.extend(std::iter::repeat_n(' ', width * depth));
    }
}

fn write_json_object(map: &JsonMap, indent: Option<usize>, depth: usize, out: &mut String) {
    if map.is_empty() {
        out.push_str("{}");
        return;
    }
    out.push('{');
    for (i, (key, item)) in js_entries(map).into_iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        write_json_newline(indent, depth + 1, out);
        out.push_str(&json_quote(key));
        out.push(':');
        if indent.is_some() {
            out.push(' ');
        }
        write_json(item, indent, depth + 1, out);
    }
    write_json_newline(indent, depth, out);
    out.push('}');
}

fn write_json(value: &Value, indent: Option<usize>, depth: usize, out: &mut String) {
    let newline = |out: &mut String, depth: usize| write_json_newline(indent, depth, out);
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(flag) => out.push_str(if *flag { "true" } else { "false" }),
        Value::Number(number) => out.push_str(&json_number(number)),
        Value::String(text) => out.push_str(&json_quote(text)),
        Value::Array(items) => {
            if items.is_empty() {
                out.push_str("[]");
                return;
            }
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                newline(out, depth + 1);
                write_json(item, indent, depth + 1, out);
            }
            newline(out, depth);
            out.push(']');
        }
        Value::Object(map) => write_json_object(map, indent, depth, out),
    }
}

/// 2^53: above it a JavaScript number no longer holds every whole number.
const MAX_SAFE_INTEGER: u64 = 9_007_199_254_740_992;

fn json_number(number: &Number) -> String {
    if let Some(n) = number.as_u64() {
        if n <= MAX_SAFE_INTEGER {
            return n.to_string();
        }
    } else if let Some(n) = number.as_i64() {
        if n.unsigned_abs() <= MAX_SAFE_INTEGER {
            return n.to_string();
        }
    }
    number
        .as_f64()
        .map_or_else(|| "null".to_string(), js_number_to_string)
}

/// The array index a key is, when it is one: `"0"`, `"17"`, up to 2^32 - 2, with no leading zero.
fn array_index(key: &str) -> Option<u32> {
    let canonical = key == "0" || (!key.starts_with('0') && !key.is_empty());
    if !canonical || key.len() > 10 || !key.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    key.parse::<u32>().ok().filter(|n| *n < u32::MAX)
}

/// The entries of an object in the order JavaScript iterates them (`Object.keys`, `Object.entries`,
/// `for...in`, `JSON.stringify`): keys that are array indices first, in numeric order, then the others in
/// insertion order. Iterating the map itself gives the same order whenever no key is an array index.
pub fn js_entries(map: &JsonMap) -> Vec<(&String, &Value)> {
    let mut entries: Vec<(&String, &Value)> = map.iter().collect();
    if map.keys().any(|key| array_index(key).is_some()) {
        // a stable sort: the keys that are no index keep their order, after the ones that are
        entries.sort_by_key(|(key, _)| array_index(key).map_or(u64::MAX, u64::from));
    }
    entries
}

// ─── Fields of a JSON object by name (Rust only) ────────────────────────────────────────────────
//
// TypeScript reads and writes explainer and patch data by a name held in a variable (`element[field]`, the
// names in `provenance.userFields`). In Rust that data is a `serde_json::Value` (PORTING.md, Decisions 1):
//
//   read      `value.get(field)`             `None` is `undefined`, `Some(Value::Null)` is `null`
//   write     `set_field(map, field, v)`     `obj[field] = v`: an existing key keeps its place, a new one goes last
//   delete    `delete_field(map, field)`     `delete obj[field]`: the other keys keep their order
//
// Never call `Map::remove` or `Map::swap_remove`: they move the last key into the hole.

/// `obj[key] = value`.
pub fn set_field(map: &mut JsonMap, key: &str, value: Value) {
    map.insert(key.to_string(), value);
}

/// `delete obj[key]`: the other keys keep their order. Returns what was there.
pub fn delete_field(map: &mut JsonMap, key: &str) -> Option<Value> {
    map.shift_remove(key)
}

/// `typeof value[key] === "string" ? value[key] : undefined`.
pub fn str_field<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key).and_then(Value::as_str)
}

/// `Array.isArray(value) ? value : []`: the items of a field that should be a list.
pub fn arr(value: Option<&Value>) -> &[Value] {
    value.and_then(Value::as_array).map_or(&[], Vec::as_slice)
}

// ─── JavaScript conversions of loose JSON (Rust only; added with model.rs) ──────────────────────
//
// The model and the sequence helpers read explainer entries that validation has not seen yet. Where the
// TypeScript puts such a value into a template literal or tests it with `if (value)`, these give what
// JavaScript gives, so a message about a malformed entry reads the same.

/// `String(value)`, or the value in a template literal: `None` (JavaScript's `undefined`) is
/// `"undefined"`, an object is `"[object Object]"`, a list is its items joined with commas (`null` items
/// are empty), a number is written as JavaScript writes it.
pub fn js_string(value: Option<&Value>) -> String {
    match value {
        None => "undefined".to_string(),
        Some(Value::Null) => "null".to_string(),
        Some(Value::Bool(flag)) => flag.to_string(),
        Some(Value::Number(number)) => json_number(number),
        Some(Value::String(text)) => text.clone(),
        Some(Value::Array(items)) => items
            .iter()
            .map(|item| match item {
                Value::Null => String::new(),
                other => js_string(Some(other)),
            })
            .collect::<Vec<String>>()
            .join(","),
        Some(Value::Object(_)) => "[object Object]".to_string(),
    }
}

/// `Boolean(value)`: what `if (value)` and `value && ...` test. `None` (`undefined`), `null`, `false`, `0`
/// and `""` are false; every object and list is true, an empty one too.
pub fn js_truthy(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => false,
        Some(Value::Bool(flag)) => *flag,
        Some(Value::Number(number)) => number.as_f64().is_some_and(|n| n != 0.0),
        Some(Value::String(text)) => !text.is_empty(),
        Some(Value::Array(_) | Value::Object(_)) => true,
    }
}

/// `a === b` for two JSON values read from different places: equal primitives are equal (`1` and `1.0`
/// too), `None` (`undefined`) equals `None`, and an object or a list never equals another one.
pub fn js_strict_equal(a: Option<&Value>, b: Option<&Value>) -> bool {
    match (a, b) {
        (None, None) | (Some(Value::Null), Some(Value::Null)) => true,
        (Some(Value::Bool(x)), Some(Value::Bool(y))) => x == y,
        (Some(Value::Number(x)), Some(Value::Number(y))) => x == y || x.as_f64() == y.as_f64(),
        (Some(Value::String(x)), Some(Value::String(y))) => x == y,
        _ => false,
    }
}

// ─── Whole numbers of loose JSON (Rust only; added with anchors.rs) ─────────────────────────────

/// The whole number a value is, when `Number.isInteger(value)`: `2` and `2.0`, not `2.5` or `"2"`.
/// A number outside `i64` (`1e300`) gives the nearest end of it.
pub fn js_integer(value: &Value) -> Option<i64> {
    let number = value.as_number()?;
    if let Some(n) = number.as_i64() {
        return Some(n);
    }
    if number.is_u64() {
        return Some(i64::MAX);
    }
    // `as` saturates
    number
        .as_f64()
        .filter(|n| n.is_finite() && n.fract() == 0.0)
        .map(|n| n as i64)
}
