//! Port of `packages/core/test/bundle.test.ts`. The comparison with TypeScript on recorded calls and on the
//! committed explainers is `readiness_golden.rs`.

mod common;

use serde_json::{json, Value};
use xpl_core::util::JsonMap;
use xpl_core::{
    inject_bundle, is_packed_index, pack_index, parse_bundle, serialize_bundle, unpack_index,
    AnalysisProvenance, PackedIndex, PackedRefEntry, PackedSymbolEntry, Range, SerializeOptions,
    SymbolIndex, ViewerBundle, BUNDLE_SCHEMA, INDEX_PACKING,
};

fn bundle() -> ViewerBundle {
    object(json!({
        "schema": BUNDLE_SCHEMA,
        "explainer": { "title": "</script><script>alert(1)</script>" },
        "index": {},
        "files": { "a.ts": "if (a < b) {}\u{2028}" },
    }))
}

fn object(value: Value) -> JsonMap {
    match value {
        Value::Object(map) => map,
        other => panic!("{other} is no object"),
    }
}

fn plain() -> SerializeOptions {
    SerializeOptions::default()
}

fn packed() -> SerializeOptions {
    SerializeOptions { pack_index: true }
}

/// `html.match(/<script id="xpl-data"[^>]*>([\s\S]*?)<\/script>/)![1]`
fn script_text(html: &str) -> &str {
    let start = html
        .find("<script id=\"xpl-data\"")
        .expect("a bundle script");
    let body = start + html[start..].find('>').expect("an open tag") + 1;
    let end = body + html[body..].find("</script>").expect("an end tag");
    &html[body..end]
}

#[test]
fn injects_before_head_escapes_and_round_trips() {
    let bundle = bundle();
    let html = inject_bundle(
        "<html><head><title>x</title></head><body></body></html>",
        &bundle,
        &plain(),
    )
    .expect("injects");
    // /<script id="xpl-data" type="application\/json">.*<\/script><\/head>/
    let open = html
        .find("<script id=\"xpl-data\" type=\"application/json\">")
        .expect("the script");
    let rest = &html[open..];
    assert!(
        !rest[..rest.find("</script></head>").expect("before </head>")].contains('\n'),
        "{html}"
    );
    assert_eq!(html.matches("</script>").count(), 1);
    assert_eq!(parse_bundle(script_text(&html)).expect("parses"), bundle);
}

#[test]
fn replaces_an_existing_payload_and_rejects_foreign_json() {
    let bundle = bundle();
    let once = inject_bundle("<head></head>", &bundle, &plain()).expect("injects");
    assert_eq!(
        inject_bundle(&once, &bundle, &plain()).expect("injects"),
        once
    );
    let error = parse_bundle(r#"{"schema":"nope"}"#).expect_err("throws");
    assert!(error.message.contains("bundle@0"), "{}", error.message);
}

// ─── bundle: the packed index ───────────────────────────────────────────────────────────────────

fn index() -> SymbolIndex {
    common::jobrunner().index
}

#[test]
fn round_trips_independently_pruned_guide_snapshots_in_a_packed_offline_library() {
    let index = index();
    let mut other = index.clone();
    other.commit = "other-snapshot".to_string();
    other.symbols.truncate(1);
    other.refs.clear();
    let mut library = bundle();
    library["index"] = serde_json::to_value(&index).expect("JSON");
    library.insert("guideId".to_string(), json!("repository"));
    library.insert(
        "guides".to_string(),
        json!([{
            "guideId": "retry.json",
            "explainer": bundle()["explainer"],
            "index": other,
            "files": { "retry.ts": "retry()" },
        }]),
    );
    let html = inject_bundle("<head></head>", &library, &packed()).expect("injects");
    let text = script_text(&html);
    let encoded: Value = serde_json::from_str(text).expect("JSON");
    assert!(is_packed_index(&encoded["guides"][0]["index"]));
    assert_eq!(parse_bundle(text).expect("parses"), library);
}

/// `it.each(["legacy", "provider facts"])`.
fn packs_to_a_fraction_of_the_plain_json_and_unpacks_without_losing_provenance(shape: &str) {
    let index = index();
    let tagged = if shape == "legacy" {
        index
    } else {
        let mut tagged = index;
        tagged.providers = Some(vec![
            serde_json::from_value::<AnalysisProvenance>(json!({ "id": "syntax", "version": "1" }))
                .expect("a provider"),
            serde_json::from_value::<AnalysisProvenance>(
                json!({ "id": "semantic", "version": "2" }),
            )
            .expect("a provider"),
        ]);
        for symbol in &mut tagged.symbols {
            symbol.provider = Some(0);
        }
        for (i, reference) in tagged.refs.iter_mut().enumerate() {
            reference.provider = Some(if i == 0 { 0 } else { 1 });
        }
        tagged
    };
    let packed = pack_index(&tagged);
    let packed_json = serde_json::to_string(&packed).expect("JSON");
    assert!(is_packed_index(
        &serde_json::from_str(&packed_json).expect("JSON")
    ));
    let plain_json = serde_json::to_string(&tagged).expect("JSON");
    assert!(
        packed_json.len() < plain_json.len() / 2,
        "{shape}: {} of {}",
        packed_json.len(),
        plain_json.len()
    );
    let back: PackedIndex = serde_json::from_str(&packed_json).expect("a packed index");
    assert_eq!(unpack_index(back).expect("unpacks"), tagged, "{shape}");
}

#[test]
fn legacy_packs_to_a_fraction_of_the_plain_json_and_unpacks_without_losing_provenance() {
    packs_to_a_fraction_of_the_plain_json_and_unpacks_without_losing_provenance("legacy");
}

#[test]
fn provider_facts_packs_to_a_fraction_of_the_plain_json_and_unpacks_without_losing_provenance() {
    packs_to_a_fraction_of_the_plain_json_and_unpacks_without_losing_provenance("provider facts");
}

#[test]
fn keeps_an_entry_of_a_shape_it_does_not_know_as_it_is() {
    let index = index();
    let mut odd = index.clone();
    let mut first = index.symbols[0].clone();
    first.id = "other.ts#x".to_string();
    odd.symbols = vec![first, index.symbols[1].clone()];
    let mut columns = index.refs[0].clone();
    columns.site = Range {
        start_line: 3,
        start_col: Some(0),
        end_line: 3,
        end_col: Some(4),
    };
    let mut lines = index.refs[0].clone();
    lines.site = Range::lines(3, 5);
    // `{ ...index.refs[0], extra: true }`: a key the typed reference does not have is dropped on read, so
    // the Rust entry is the reference itself, which packs to an object only through its columns
    odd.refs = vec![columns, index.refs[0].clone(), lines];
    let packed = pack_index(&odd);
    let symbol_arrays: Vec<bool> = packed
        .symbols
        .iter()
        .map(|entry| matches!(entry, PackedSymbolEntry::Packed(_)))
        .collect();
    assert_eq!(symbol_arrays, [false, true]);
    let ref_arrays: Vec<bool> = packed
        .refs
        .iter()
        .map(|entry| matches!(entry, PackedRefEntry::Packed(_)))
        .collect();
    assert!(!ref_arrays[0]);
    assert!(ref_arrays[2]);
    assert_eq!(unpack_index(packed).expect("unpacks"), odd);
}

#[test]
fn is_written_packed_on_request_and_parse_bundle_unpacks_it() {
    let mut full = bundle();
    full["index"] = serde_json::to_value(index()).expect("JSON");
    let plain_page = inject_bundle("<head></head>", &full, &plain()).expect("injects");
    let packed_page = inject_bundle("<head></head>", &full, &packed()).expect("injects");
    assert!(packed_page.len() < plain_page.len() / 2);
    assert!(packed_page.contains(INDEX_PACKING));
    assert_eq!(
        parse_bundle(script_text(&packed_page)).expect("parses"),
        full
    );
}

#[test]
fn refuses_nested_or_live_attached_guide_snapshots_at_the_bundle_boundary() {
    let index = serde_json::to_value(index()).expect("JSON");
    let snapshot = json!({ "guideId": "other", "explainer": bundle()["explainer"], "index": index, "files": {} });
    // `{ explainer: undefined }` leaves the key out of the JSON
    for extra in [
        json!({ "server": { "api": "/api" } }),
        json!({ "guides": [] }),
        json!({ "explainer": null }),
    ] {
        let mut guide = object(snapshot.clone());
        for (key, value) in object(extra) {
            if value.is_null() {
                xpl_core::util::delete_field(&mut guide, &key);
            } else {
                guide.insert(key, value);
            }
        }
        let mut page = bundle();
        page["index"] = index.clone();
        page.insert("guides".to_string(), json!([guide]));
        let text = serde_json::to_string(&page).expect("JSON");
        assert_eq!(
            parse_bundle(&text).expect_err("throws").message,
            "invalid embedded guide snapshot"
        );
    }
}

fn published(version: &str) -> ViewerBundle {
    let mut page = bundle();
    // `review: undefined` is left out of the JSON
    page.insert(
        "publication".to_string(),
        json!({
            "current": {
                "version": version,
                "createdAt": "2026-10-05T00:00:00.000Z",
                "commits": { "index": "commit" },
                "identity": { "explainerHash": "hash", "sourceHash": "source" },
                "includedSource": { "head": ["a.ts"], "base": [] },
            },
            "previous": [],
        }),
    );
    page
}

fn reopened(page: &ViewerBundle) -> Result<ViewerBundle, xpl_core::Error> {
    parse_bundle(&serialize_bundle(page, &plain()).expect("serializes"))
}

/// `it.each(["../escape", "version-a/b", "https://other/version-a", "version-", "api"])`.
#[test]
fn refuses_unsafe_published_locator() {
    for version in [
        "../escape",
        "version-a/b",
        "https://other/version-a",
        "version-",
        "api",
    ] {
        let page = reopened(&published("version-a")).expect("parses");
        assert_eq!(page["publication"]["current"]["version"], "version-a");
        assert_eq!(
            reopened(&published(version)).expect_err("throws").message,
            "invalid or duplicate published version",
            "{version}"
        );
    }
}

#[test]
fn refuses_live_apis_in_a_published_snapshot() {
    let page = published("version-a");
    assert_eq!(
        reopened(&page).expect("parses")["publication"]["current"]["version"],
        "version-a"
    );
    let mut live = page;
    live.insert("server".to_string(), json!({ "api": "/api" }));
    assert_eq!(
        reopened(&live).expect_err("throws").message,
        "invalid published snapshot"
    );
}
