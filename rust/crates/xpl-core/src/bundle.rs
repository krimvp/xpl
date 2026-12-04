//! Port of `packages/core/src/bundle.ts`.
//!
//! The data the viewer reads (ARCHITECTURE.md §5). `xpl bundle` inlines it into the viewer HTML for a
//! self-contained file; `xpl view` injects it too, with `server` set and `files` possibly partial (the
//! viewer then fetches missing files from `${server.api}/file?path=`).
//!
//! A bundle is a JSON object (`ViewerBundle`, a `JsonMap`), as an explainer is (PORTING.md, Decision 1): its
//! callers put its keys in different orders (`xpl view` writes `guideId` first, `xpl bundle` last), a parsed
//! bundle keeps keys the port does not know, and the viewer reads the JSON. Build one with the CLI's
//! `make_bundle` and set the other keys with `util::set_field`, in the order TypeScript assigns them.
//!
//! Where the port differs from TypeScript, on input that only a hand-edited page holds:
//!
//! - `parse_bundle` reads the text with `serde_json`, so the message for text that is no JSON is not V8's
//!   (`SyntaxError: ...`). The CLI reads the text with `fsutil::parse_json` first and calls
//!   `parse_bundle_value`, which gives TypeScript's messages for everything after `JSON.parse`.
//! - A packed index is read into the typed `PackedIndex`: one whose parts are not of their type is an error
//!   (`invalid packed index: ...`), where TypeScript unpacks what it can or fails with a `TypeError`.
//! - `createdAt` of a published version is accepted when V8's `Date.parse` reads it as an ISO date (the form
//!   `xpl stage` writes, `2026-10-04T12:00:00.000Z`, and the shorter ones of the standard). V8 also reads
//!   texts like `Tue Mar 01 2022` or `1` with its legacy parser; the port rejects them.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::feedback::parse_feedback_file;
use crate::index_pack::{is_packed_index, pack_index, unpack_index, PackedIndex};
use crate::readiness::{ArtifactIdentity, ReadinessReview};
use crate::schema::SymbolIndex;
use crate::util::{js_string, js_truthy, json_stringify_map, set_field, JsonMap};
use crate::Error;

pub const BUNDLE_SCHEMA: &str = "code-explainer/bundle@0";

/// `<script id="xpl-data" type="application/json">` holds the serialized bundle.
pub const BUNDLE_SCRIPT_ID: &str = "xpl-data";

/// `PublishedVersion.commits`: `{ index, base?, head? }`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PublishedCommits {
    pub index: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head: Option<String>,
}

/// `PublishedVersion.includedSource`: the paths of the source a staged page carries.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct IncludedSource {
    pub head: Vec<String>,
    pub base: Vec<String>,
}

/// A staged directory locator and its checked snapshot, using the existing artifact identity.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PublishedVersion {
    pub version: String,
    pub created_at: String,
    pub commits: PublishedCommits,
    pub identity: ArtifactIdentity,
    pub included_source: IncludedSource,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review: Option<ReadinessReview>,
}

/// One contained guide, with its own source boundary; no live API or nested library: the keys `guideId`,
/// `explainer`, `index`, `files`, and where there are, `baseFiles`, `feedback`, `exportInfo`, `sourceWarning`.
pub type GuideSnapshot = JsonMap;

/// The bundle: `schema`, `explainer`, `index` (plain, or packed in a page), `files` (source text by
/// repo-relative path; may be partial in server mode), and the optional keys of TypeScript's `ViewerBundle`:
/// `guideId`, `guides`, `readOnlyGuide`, `baseFiles`, `mode`, `tour`, `server`, `sourceWarning`, `feedback`,
/// `exportInfo`, `publication`, `launch` (bundle.ts documents each).
pub type ViewerBundle = JsonMap;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SerializeOptions {
    /// Write the index packed (`pack_index`): about a fifth of the size, for a page that is a file of its own
    /// (`xpl bundle`, Save as HTML). `parse_bundle` unpacks it.
    pub pack_index: bool,
}

/// The index of a bundle, packed: as it is when it already is, else read as a `SymbolIndex` and packed.
fn packed(index: &Value) -> Result<Value, Error> {
    if is_packed_index(index) {
        return Ok(index.clone());
    }
    let index = SymbolIndex::deserialize(index)
        .map_err(|error| Error::new(format!("invalid index: {error}")))?;
    serde_json::to_value(pack_index(&index))
        .map_err(|error| Error::new(format!("invalid index: {error}")))
}

/// `{ ...guide, index: packed }` of a guide that has an index.
fn with_packed_index(guide: &JsonMap) -> Result<JsonMap, Error> {
    guide
        .iter()
        .map(|(key, value)| {
            let value = if key == "index" {
                packed(value)?
            } else {
                value.clone()
            };
            Ok((key.clone(), value))
        })
        .collect()
}

/// JSON that is safe inside a `<script>` element (`<` escaped, plus the JS line separators).
///
/// `Err` when `pack_index` is asked for and an index that is not packed yet is no index.
pub fn serialize_bundle(
    bundle: &ViewerBundle,
    options: &SerializeOptions,
) -> Result<String, Error> {
    if !options.pack_index {
        return Ok(escape_for_script(&json_stringify_map(bundle)));
    }
    // an index that is packed already stays as it is
    let mut index = match bundle.get("index") {
        Some(index) if !is_packed_index(index) => Some(packed(index)?),
        _ => None,
    };
    let mut guides = match bundle.get("guides").filter(|g| js_truthy(Some(g))) {
        Some(Value::Array(guides)) => Some(Value::Array(
            guides
                .iter()
                .map(|guide| match guide {
                    Value::Object(map) => Ok(Value::Object(with_packed_index(map)?)),
                    other => Ok(other.clone()),
                })
                .collect::<Result<Vec<Value>, Error>>()?,
        )),
        Some(_) => return Err(Error::new("bundle.guides.map is not a function")),
        None => None,
    };
    if index.is_none() && guides.is_none() {
        return Ok(escape_for_script(&json_stringify_map(bundle)));
    }
    // `{ ...bundle, index, guides }`: only the replaced keys are new; a clone of the whole bundle would hold
    // its largest parts twice
    let data: JsonMap = bundle
        .iter()
        .map(|(key, value)| {
            let replaced = match key.as_str() {
                "index" => index.take(),
                "guides" => guides.take(),
                _ => None,
            };
            (key.clone(), replaced.unwrap_or_else(|| value.clone()))
        })
        .collect();
    Ok(escape_for_script(&json_stringify_map(&data)))
}

/// `.replace(/</g, "\\u003c")` and the two line separators as escapes.
fn escape_for_script(json: &str) -> String {
    let mut out = String::with_capacity(json.len() + json.len() / 64);
    for ch in json.chars() {
        match ch {
            '<' => out.push_str("\\u003c"),
            '\u{2028}' => out.push_str("\\u2028"),
            '\u{2029}' => out.push_str("\\u2029"),
            other => out.push(other),
        }
    }
    out
}

/// Inserts the bundle script right before `</head>` (or `</body>`, or at the end). Replaces an existing one.
pub fn inject_bundle(
    html: &str,
    bundle: &ViewerBundle,
    options: &SerializeOptions,
) -> Result<String, Error> {
    let script = format!(
        "<script id=\"{BUNDLE_SCRIPT_ID}\" type=\"application/json\">{}</script>",
        serialize_bundle(bundle, options)?
    );
    // new RegExp(`<script id="xpl-data"[^>]*>[\s\S]*?</script>`): the first such tag, to the first end tag
    let open = format!("<script id=\"{BUNDLE_SCRIPT_ID}\"");
    if let Some(start) = html.find(&open) {
        let after = start + open.len();
        if let Some(gt) = html[after..].find('>') {
            let body = after + gt + 1;
            if let Some(end) = html[body..].find("</script>") {
                let end = body + end + "</script>".len();
                return Ok(format!("{}{script}{}", &html[..start], &html[end..]));
            }
        }
    }
    for tag in ["</head>", "</body>"] {
        if let Some(at) = html.rfind(tag) {
            return Ok(format!("{}{script}{}", &html[..at], &html[at..]));
        }
    }
    Ok(format!("{html}{script}"))
}

/// `/^version-[A-Za-z0-9_-]+$/`
fn is_version_name(text: &str) -> bool {
    text.strip_prefix("version-").is_some_and(|rest| {
        !rest.is_empty()
            && rest
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    })
}

/// `typeof value === "string"`, of a property of a value that may be anything.
fn is_text(value: Option<&Value>) -> bool {
    matches!(value, Some(Value::String(_)))
}

/// Parses the text content of the bundle script, a packed index unpacked. Throws on a wrong schema.
/// See the file header for the message on text that is no JSON.
pub fn parse_bundle(text: &str) -> Result<ViewerBundle, Error> {
    let value: Value = serde_json::from_str(text).map_err(|error| Error::new(error.to_string()))?;
    parse_bundle_value(value)
}

/// [`parse_bundle`] after `JSON.parse`: the checks, the feedback read and the packed indexes unpacked.
pub fn parse_bundle_value(value: Value) -> Result<ViewerBundle, Error> {
    let schema = value.get("schema");
    let mut bundle = match value {
        Value::Object(map) if schema.and_then(Value::as_str) == Some(BUNDLE_SCHEMA) => map,
        _ => {
            return Err(Error::new(format!(
                "not a {BUNDLE_SCHEMA} payload (schema: {})",
                js_string(value.get("schema"))
            )))
        }
    };
    if let Some(feedback) = bundle.get("feedback") {
        let feedback = parse_feedback_file(feedback)?;
        set_field(&mut bundle, "feedback", to_value(&feedback)?);
    }
    if bundle
        .get("launch")
        .is_some_and(|launch| !launch.is_string())
    {
        return Err(Error::new("invalid saved navigation"));
    }
    if let Some(publication) = bundle.get("publication") {
        let previous = publication.get("previous").and_then(Value::as_array);
        let (true, Some(previous), false) = (
            js_truthy(Some(publication)),
            previous,
            js_truthy(bundle.get("server")),
        ) else {
            return Err(Error::new("invalid published snapshot"));
        };
        let mut ids: HashSet<&str> = HashSet::new();
        let entries = std::iter::once(publication.get("current")).chain(previous.iter().map(Some));
        for entry in entries {
            check_published_version(entry, &ids)?;
            if let Some(version) = entry
                .and_then(|entry| entry.get("version"))
                .and_then(Value::as_str)
            {
                ids.insert(version);
            }
        }
    }
    if let Some(index) = bundle.get("index").filter(|index| is_packed_index(index)) {
        let index = unpacked(index)?;
        set_field(&mut bundle, "index", index);
    }
    if let Some(guides) = bundle.get("guides") {
        let Value::Array(list) = guides else {
            return Err(Error::new("invalid embedded guide library"));
        };
        // `new Set([bundle.guideId ?? "current"])`: a key that is no text is equal to no guide's key
        let mut ids: HashSet<String> = HashSet::new();
        match bundle.get("guideId") {
            None | Some(Value::Null) => {
                ids.insert("current".to_string());
            }
            Some(Value::String(id)) => {
                ids.insert(id.clone());
            }
            Some(_) => {}
        }
        let mut guides: Vec<Value> = Vec::with_capacity(list.len());
        for guide in list {
            let key = guide.get("guideId").and_then(Value::as_str);
            let Some(key) = key.filter(|key| !key.is_empty() && !ids.contains(*key)) else {
                return Err(Error::new("invalid or duplicate embedded guide key"));
            };
            let Value::Object(snapshot) = guide else {
                return Err(Error::new("invalid embedded guide snapshot"));
            };
            if snapshot.contains_key("server")
                || snapshot.contains_key("guides")
                || !js_truthy(snapshot.get("explainer"))
                || !js_truthy(snapshot.get("index"))
                || !matches!(snapshot.get("files"), Some(Value::Object(_)))
            {
                return Err(Error::new("invalid embedded guide snapshot"));
            }
            ids.insert(key.to_string());
            let mut snapshot = snapshot.clone();
            if let Some(index) = snapshot.get("index").filter(|index| is_packed_index(index)) {
                let index = unpacked(index)?;
                set_field(&mut snapshot, "index", index);
            }
            if let Some(feedback) = snapshot.get("feedback") {
                let feedback = parse_feedback_file(feedback)?;
                set_field(&mut snapshot, "feedback", to_value(&feedback)?);
            }
            guides.push(Value::Object(snapshot));
        }
        set_field(&mut bundle, "guides", Value::Array(guides));
    }
    Ok(bundle)
}

fn to_value<T: Serialize>(value: &T) -> Result<Value, Error> {
    serde_json::to_value(value).map_err(|error| Error::new(error.to_string()))
}

/// `unpackIndex(index)`: `{ ...rest, symbols, refs }`, the keys of the packed index in its order but for the four
/// of the packing, then `symbols` and `refs`. A key the typed index does not know is kept as it is, and so is an
/// entry the packing kept as an object; an entry built from its array form has the keys in TypeScript's order.
fn unpacked(index: &Value) -> Result<Value, Error> {
    let packed = PackedIndex::deserialize(index)
        .map_err(|error| Error::new(format!("invalid packed index: {error}")))?;
    let plain = unpack_index(packed)?;
    let mut out = JsonMap::new();
    let known = to_value(&plain)?;
    for (key, value) in index.as_object().into_iter().flatten() {
        if !matches!(key.as_str(), "packing" | "ids" | "symbols" | "refs") {
            let value = known.get(key).unwrap_or(value);
            out.insert(key.clone(), value.clone());
        }
    }
    let entries = |key: &str| {
        index
            .get(key)
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
    };
    let mut symbols = Vec::with_capacity(plain.symbols.len());
    for (entry, symbol) in entries("symbols").into_iter().zip(&plain.symbols) {
        symbols.push(if entry.is_object() {
            entry
        } else {
            to_value(symbol)?
        });
    }
    let mut refs = Vec::with_capacity(plain.refs.len());
    for (entry, reference) in entries("refs").into_iter().zip(&plain.refs) {
        if entry.is_object() {
            refs.push(entry);
            continue;
        }
        let site = &reference.site;
        let mut range = JsonMap::new();
        range.insert("startLine".to_string(), Value::from(site.start_line));
        range.insert("endLine".to_string(), Value::from(site.end_line));
        if let (Some(start_col), Some(end_col)) = (site.start_col, site.end_col) {
            range.insert("startCol".to_string(), Value::from(start_col));
            range.insert("endCol".to_string(), Value::from(end_col));
        }
        let mut map = JsonMap::new();
        map.insert("from".to_string(), Value::from(reference.from.as_str()));
        map.insert("to".to_string(), Value::from(reference.to.as_str()));
        map.insert("kind".to_string(), to_value(&reference.kind)?);
        map.insert("site".to_string(), Value::Object(range));
        map.insert("resolution".to_string(), to_value(&reference.resolution)?);
        if let Some(provider) = reference.provider {
            map.insert("provider".to_string(), Value::from(provider));
        }
        refs.push(Value::Object(map));
    }
    out.insert("symbols".to_string(), Value::Array(symbols));
    out.insert("refs".to_string(), Value::Array(refs));
    Ok(Value::Object(out))
}

/// One entry of `publication`, checked as `parseBundle` checks it; `ids` holds the versions before it.
fn check_published_version(entry: Option<&Value>, ids: &HashSet<&str>) -> Result<(), Error> {
    let invalid = || Error::new("invalid or duplicate published version");
    let Some(entry) = entry.filter(|entry| js_truthy(Some(entry))) else {
        return Err(invalid());
    };
    let field = |key: &str| entry.get(key);
    let Some(version) = field("version").and_then(Value::as_str) else {
        return Err(invalid());
    };
    if !is_version_name(version) || ids.contains(version) {
        return Err(invalid());
    }
    let Some(created_at) = field("createdAt").and_then(Value::as_str) else {
        return Err(invalid());
    };
    let identity = field("identity");
    let included = field("includedSource");
    let paths_ok = |key: &str| matches!(included.and_then(|i| i.get(key)), Some(Value::Array(paths)) if paths.iter().all(Value::is_string));
    if !iso_date_is_finite(created_at)
        || !is_text(field("commits").and_then(|c| c.get("index")))
        || !is_text(identity.and_then(|i| i.get("explainerHash")))
        || !is_text(identity.and_then(|i| i.get("sourceHash")))
        || !paths_ok("head")
        || !paths_ok("base")
    {
        return Err(invalid());
    }
    match field("review") {
        None => Ok(()),
        Some(Value::Null) => Err(Error::new(
            "Cannot read properties of null (reading 'status')",
        )),
        // "reviewed", what `check_review` answers for a current review, is not in the list
        Some(review) => match review.get("status").and_then(Value::as_str) {
            Some("unchecked" | "current" | "out-of-date") => Ok(()),
            _ => Err(invalid()),
        },
    }
}

/// `Number.isFinite(Date.parse(text))` for a text in the date time string format of the standard, as V8 reads
/// it: `YYYY`, `YYYY-MM` or `YYYY-MM-DD` (a year may be `±YYYYYY`, not `-000000`), then optionally `T` and
/// `HH:mm`, `:ss`, `.` and digits, `Z` or `±HH:mm`; `T` and `Z` in either case, white space before. A day goes
/// up to 31 in every month, an hour is 24 only as `24:00:00.000`, the moment within 8.64e15 ms of 1970. Any
/// other text is `false` (see the file header).
fn iso_date_is_finite(text: &str) -> bool {
    let b = text
        .trim_start_matches(crate::util::is_js_whitespace)
        .as_bytes();
    let mut at = 0;
    let digits = |at: &mut usize, n: usize| -> Option<i64> {
        let part = b.get(*at..*at + n)?;
        if !part.iter().all(u8::is_ascii_digit) {
            return None;
        }
        *at += n;
        Some(part.iter().fold(0, |acc, d| acc * 10 + i64::from(d - b'0')))
    };
    let year = match b.first() {
        Some(sign @ (b'+' | b'-')) => {
            at = 1;
            let Some(year) = digits(&mut at, 6) else {
                return false;
            };
            if *sign == b'-' && year == 0 {
                return false;
            }
            if *sign == b'-' {
                -year
            } else {
                year
            }
        }
        _ => match digits(&mut at, 4) {
            Some(year) => year,
            None => return false,
        },
    };
    let (mut month, mut day) = (1, 1);
    if b.get(at) == Some(&b'-') {
        at += 1;
        let Some(m) = digits(&mut at, 2) else {
            return false;
        };
        month = m;
        if b.get(at) == Some(&b'-') {
            at += 1;
            let Some(d) = digits(&mut at, 2) else {
                return false;
            };
            day = d;
        }
    }
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return false;
    }
    let (mut hour, mut minute, mut second, mut millis) = (0, 0, 0, 0);
    let mut offset_minutes = 0;
    if matches!(b.get(at), Some(b'T' | b't')) {
        at += 1;
        let (Some(h), Some(b':')) = (digits(&mut at, 2), b.get(at)) else {
            return false;
        };
        at += 1;
        let Some(m) = digits(&mut at, 2) else {
            return false;
        };
        (hour, minute) = (h, m);
        if b.get(at) == Some(&b':') {
            at += 1;
            let Some(s) = digits(&mut at, 2) else {
                return false;
            };
            second = s;
            if b.get(at) == Some(&b'.') {
                at += 1;
                let start = at;
                while b.get(at).is_some_and(u8::is_ascii_digit) {
                    at += 1;
                }
                if at == start {
                    return false;
                }
                let mut ms = 0;
                for (i, d) in b[start..at].iter().take(3).enumerate() {
                    ms += i64::from(d - b'0') * [100, 10, 1][i];
                }
                millis = ms;
            }
        }
        if hour > 24
            || minute > 59
            || second > 59
            || (hour == 24 && (minute, second, millis) != (0, 0, 0))
        {
            return false;
        }
    }
    match b.get(at) {
        Some(b'Z' | b'z') => at += 1,
        Some(sign @ (b'+' | b'-')) => {
            let sign = if *sign == b'-' { -1 } else { 1 };
            at += 1;
            let (Some(h), Some(b':')) = (digits(&mut at, 2), b.get(at)) else {
                return false;
            };
            at += 1;
            let Some(m) = digits(&mut at, 2) else {
                return false;
            };
            if h > 23 || m > 59 {
                return false;
            }
            offset_minutes = sign * (h * 60 + m);
        }
        _ => {}
    }
    if at != b.len() {
        return false;
    }
    let days = days_from_civil(year, month, day);
    let ms = ((days * 24 + hour) * 60 + minute - offset_minutes) * 60_000 + second * 1000 + millis;
    ms.abs() <= 8_640_000_000_000_000
}

/// Days from 1970-01-01 to a day of the proleptic Gregorian calendar; a day past the end of its month runs
/// into the next one, as `Date` reads it.
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}
