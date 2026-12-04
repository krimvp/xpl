//! Port of `packages/cli/test/scip-import.test.ts`: `xpl index --scip` with an artifact made by hand.
//!
//! `encode_index` is a port of the part of `packages/indexer/test/scip-encode.ts` these tests use. `xpl new`,
//! `apply`, `validate` and `bundle` are not ported: they run in the TypeScript CLI.

mod common;

use std::process::Command;

use common::{
    make_temp_dir, read_file, read_json, typescript_cli, write_file, write_viewer_stub, xpl,
    xpl_json, xpl_ts,
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

// ─── A SCIP writer (scip-encode.ts) ─────────────────────────────────────────────────────────────

#[derive(Default)]
struct Writer(Vec<u8>);

impl Writer {
    fn varint(&mut self, mut value: u64) -> &mut Self {
        while value >= 0x80 {
            self.0.push((value & 0x7f) as u8 | 0x80);
            value >>= 7;
        }
        self.0.push(value as u8);
        self
    }

    fn tag(&mut self, field: u64, wire: u64) -> &mut Self {
        self.varint(field * 8 + wire)
    }

    fn field(&mut self, field: u64, value: u64) -> &mut Self {
        self.tag(field, 0).varint(value)
    }

    fn bytes(&mut self, field: u64, payload: &[u8]) -> &mut Self {
        self.tag(field, 2).varint(payload.len() as u64);
        self.0.extend_from_slice(payload);
        self
    }

    fn string(&mut self, field: u64, value: &str) -> &mut Self {
        self.bytes(field, value.as_bytes())
    }

    fn message(&mut self, field: u64, build: impl FnOnce(&mut Writer)) -> &mut Self {
        let mut inner = Writer::default();
        build(&mut inner);
        self.bytes(field, &inner.0)
    }

    fn packed(&mut self, field: u64, values: &[u64]) -> &mut Self {
        let mut inner = Writer::default();
        for value in values {
            inner.varint(*value);
        }
        self.bytes(field, &inner.0)
    }
}

/// `encodeIndex` of one document that declares class `A` of `a.demo` (`class A {\n}\n`), with the text in the
/// document or not.
fn encode_index(with_text: bool) -> Vec<u8> {
    let mut w = Writer::default();
    w.message(1, |m| {
        m.message(2, |t| {
            t.string(1, "synthetic").string(2, "1");
        });
    });
    w.message(2, |d| {
        d.string(1, "a.demo");
        d.message(2, |o| {
            o.packed(1, &[0, 6, 7])
                .string(2, "scip test demo 1 A#")
                .field(3, 1)
                .packed(7, &[0, 0, 1, 1]);
        });
        d.message(3, |s| {
            s.string(1, "scip test demo 1 A#").field(5, 7);
        });
        if with_text {
            d.string(5, "class A {\n}\n");
        }
        d.field(6, 2);
    });
    w.0
}

fn sha256(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// `hashText` of `@xpl/core`.
fn hash_text(text: &str) -> String {
    xpl_core::hash_text(text)
}

#[test]
fn imports_a_manifest_queries_symbols_checks_an_anchor_and_exports_its_source_and_coverage() {
    let root = make_temp_dir();
    let scratch = make_temp_dir();
    let text = "class A {\n}\n";
    write_file(&root, "a.demo", text);
    let artifact = encode_index(false);
    std::fs::write(format!("{scratch}/index.scip"), &artifact).expect("the artifact");
    let manifest = write_file(
        &scratch,
        "manifest.json",
        &json!({
            "artifact": "index.scip",
            "artifactSha256": sha256(&artifact),
            "sourceHashes": { "a.demo": hash_text(text) },
        })
        .to_string(),
    );
    let imported = xpl_json(
        &root,
        &["index", "--scip", &manifest, "--precise", "require"],
    );
    assert_eq!(imported.code, 0, "{}", imported.err);
    let index = read_json(&root, imported.json["path"].as_str().expect("a path"));
    assert!(xpl(&root, &["outline"]).out.contains('A'));
    assert!(xpl(&root, &["show", "a.demo#A"]).out.contains("class A {"));
    assert_eq!(xpl_ts(&root, &["new", "demo"]).code, 0);
    let patch = write_file(
        &scratch,
        "patch.json",
        &json!({
            "nodes": [{
                "id": "sym:a.demo#A",
                "label": "A",
                "summary": "A declaration.",
                "anchors": [{ "file": "a.demo", "symbol": "A", "role": "definition" }],
            }],
        })
        .to_string(),
    );
    assert_eq!(xpl_ts(&root, &["apply", "demo", &patch]).code, 0);
    assert_eq!(xpl_ts(&root, &["validate", "demo"]).code, 0);
    // `xpl bundle` with a stub viewer page, which `xpl_ts` cannot pass
    let script = typescript_cli().expect("the TypeScript CLI");
    let exported = Command::new("node")
        .arg(script)
        .args([
            "bundle",
            "--draft",
            "demo",
            "-o",
            "demo.html",
            "--files",
            "all",
        ])
        .current_dir(&root)
        .env("XPL_VIEWER_HTML", write_viewer_stub())
        .output()
        .expect("node runs");
    assert!(
        exported.status.success(),
        "{}",
        String::from_utf8_lossy(&exported.stderr)
    );
    let page = read_file(&root, "demo.html");
    let bundle = bundle_of(&page);
    assert_eq!(bundle["files"]["a.demo"], text);
    let ids: Vec<&str> = bundle["index"]["symbols"]
        .as_array()
        .expect("symbols")
        .iter()
        .map(|symbol| symbol["id"].as_str().expect("an id"))
        .collect();
    assert_eq!(ids, ["a.demo#A"]);
    assert_eq!(bundle["index"]["analysis"], index["analysis"]);
}

/// `bundleOf`: the bundle a page carries, its packed index unpacked (`parseBundle`).
fn bundle_of(page: &str) -> Value {
    let start = page
        .find("<script id=\"xpl-data\" type=\"application/json\">")
        .expect("a bundle");
    let rest = &page[start..];
    let open = rest.find('>').expect("the tag ends") + 1;
    let close = rest.find("</script>").expect("the script ends");
    let mut bundle: Value = serde_json::from_str(&rest[open..close]).expect("JSON");
    if xpl_core::is_packed_index(&bundle["index"]) {
        let packed = serde_json::from_value(bundle["index"].take()).expect("a packed index");
        let index = xpl_core::unpack_index(packed).expect("an index");
        bundle["index"] = serde_json::to_value(index).expect("JSON");
    }
    bundle
}

/// `retains syntax declarations in auto and rejects missing Rust precision in require`, for one `--precise`.
fn mixed_rust_and_artifact_sources(precise: &str) {
    let root = make_temp_dir();
    let scratch = make_temp_dir();
    write_file(&root, "a.rs", "pub fn rust_entry() {}\n");
    write_file(&root, "a.demo", "class A {\n}\n");
    let path = format!("{scratch}/index.scip");
    std::fs::write(&path, encode_index(true)).expect("the artifact");
    let result = xpl_json(&root, &["index", "--scip", &path, "--precise", precise]);
    if precise == "require" {
        assert_eq!(result.code, 1, "{}{}", result.out, result.err);
        assert_eq!(
            result.json["error"],
            "precise references are required but no usable precise relationship analysis was produced for: rust"
        );
        return;
    }
    assert_eq!(result.code, 0, "{}{}", result.out, result.err);
    let index = read_json(&root, result.json["path"].as_str().expect("a path"));
    let ids: Vec<&str> = index["symbols"]
        .as_array()
        .expect("symbols")
        .iter()
        .map(|symbol| symbol["id"].as_str().expect("an id"))
        .collect();
    assert_eq!(ids, ["a.demo#A", "a.rs#rust_entry"]);
    assert_eq!(
        index["languages"]["rust"],
        json!({ "files": 1, "symbols": 1, "refs": "heuristic", "tool": "tree-sitter-rust@0.24.0/query-v6" })
    );
    let tags = index["analysis"]
        .as_array()
        .expect("analysis")
        .iter()
        .find(|run| run["provider"] == "rust-tags")
        .expect("the rust-tags run");
    assert_eq!(tags["files"], json!(["a.rs"]));
    let results: Vec<(Value, Value)> = tags["results"]
        .as_array()
        .expect("results")
        .iter()
        .map(|result| (result["status"].clone(), result["analyzedFiles"].clone()))
        .collect();
    assert_eq!(
        results,
        [
            (json!("partial"), json!(["a.rs"])),
            (json!("partial"), json!(["a.rs"])),
            (json!("unsupported"), json!([])),
        ]
    );
}

#[test]
fn with_precise_auto_retains_syntax_declarations_in_auto_and_rejects_missing_rust_precision_in_require(
) {
    mixed_rust_and_artifact_sources("auto");
}

#[test]
fn with_precise_require_retains_syntax_declarations_in_auto_and_rejects_missing_rust_precision_in_require(
) {
    mixed_rust_and_artifact_sources("require");
}
