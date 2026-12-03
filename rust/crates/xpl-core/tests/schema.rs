//! The types of `schema.rs` and `patch.rs` against real files. TypeScript has no test file for `schema.ts`
//! (its test checks TypeScript types only); these tests hold the decisions of PORTING.md in place:
//!
//! - an explainer and an index, read and written back, are the same bytes;
//! - the typed structs fit every entry of the committed explainers and lose nothing of them;
//! - what the real CLI does with unknown keys and key order (kept, appended at the end) is what the
//!   `Explainer` document does.

mod common;

use std::fs;
use std::path::PathBuf;

use serde_json::json;
use xpl_core::util::{deep_equal, delete_field, json_stringify, json_stringify_pretty, set_field};
use xpl_core::{
    decode, AnalysisResult, AnalysisStatus, AnchorRole, EdgeKind, Explainer, ExplainerData,
    ExplainerPatch, GraphView, Node, NodeKind, Ordered, Origin, PatchField, PatchNode, Provenance,
    Range, Resolution, SequenceStep, SequenceView, StepKind, StepShape, SymbolIndex, True, View,
    EXPLAINER_SCHEMA, INDEX_SCHEMA,
};

/// Every committed explainer: the repository's own and those of the fixtures.
fn committed_explainers() -> Vec<PathBuf> {
    let root = common::repo_root();
    let mut homes = vec![root.join(".explainer")];
    let fixtures = fs::read_dir(root.join("fixtures")).expect("fixtures/");
    homes.extend(
        fixtures
            .filter_map(|entry| Some(entry.ok()?.path().join(".explainer")))
            .filter(|home| home.is_dir()),
    );
    let mut found: Vec<PathBuf> = homes
        .iter()
        .flat_map(|home| fs::read_dir(home).expect(".explainer/"))
        .filter_map(|entry| Some(entry.ok()?.path()))
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.ends_with(".explainer.json"))
        })
        .collect();
    found.sort();
    assert!(
        found.len() >= 4,
        "xpl's own explainer and those of three fixtures"
    );
    found
}

fn read(path: &PathBuf) -> String {
    fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

// ─── Round trips ────────────────────────────────────────────────────────────────────────────────

/// `jsonFile` of the CLI: `JSON.stringify(value, null, 2) + "\n"`.
#[test]
fn a_committed_explainer_read_and_written_back_is_the_same_file_byte_for_byte() {
    for path in committed_explainers() {
        let text = read(&path);
        let explainer: Explainer = serde_json::from_str(&text).expect("an explainer");
        assert_eq!(explainer.get("schema"), Some(&json!(EXPLAINER_SCHEMA)));
        let written = format!("{}\n", json_stringify_pretty(&explainer.to_value()));
        assert!(written == text, "{} changed", path.display());
        assert!(format!("{explainer}\n") == text, "{}", path.display());
    }
}

/// `writeIndex`: `JSON.stringify(index) + "\n"`, which for the typed index is `serde_json::to_string`.
#[test]
fn a_fixture_index_read_and_written_back_is_the_same_file_byte_for_byte() {
    let indexes = common::golden_indexes();
    for (name, text) in indexes.iter().filter(|(name, _)| name != "xpl") {
        let index: SymbolIndex = serde_json::from_str(text).expect("an index");
        assert_eq!(index.schema, INDEX_SCHEMA);
        let written = serde_json::to_string(&index).expect("JSON") + "\n";
        assert!(written == *text, "{name}.index.json changed");
    }
}

/// The repository's own index (22 MB, every language pack, 43 analysis reports). Git ignores the file:
/// `tests/golden/regenerate.sh` writes it. Without it this test checks nothing.
#[test]
fn the_index_of_the_repository_read_and_written_back_is_the_same_file_byte_for_byte() {
    let indexes = common::golden_indexes();
    let Some((_, text)) = indexes.iter().find(|(name, _)| name == "xpl") else {
        eprintln!(
            "skipped: tests/golden/xpl.index.json is not there (run tests/golden/regenerate.sh)"
        );
        return;
    };
    let index: SymbolIndex = serde_json::from_str(text).expect("an index");
    let written = serde_json::to_string(&index).expect("JSON") + "\n";
    assert!(written == *text, "xpl.index.json changed");
}

// ─── The typed structs fit real explainers ──────────────────────────────────────────────────────

#[test]
fn every_entry_of_a_committed_explainer_fits_its_typed_struct_and_loses_nothing() {
    for path in committed_explainers() {
        let explainer: Explainer = serde_json::from_str(&read(&path)).expect("an explainer");
        let data: ExplainerData = explainer
            .data()
            .unwrap_or_else(|| panic!("{} does not fit ExplainerData", path.display()));
        assert_eq!(data.nodes.len(), explainer.nodes().len());
        assert_eq!(data.views.len(), explainer.views().len());
        assert_eq!(explainer.title(), Some(data.title.as_str()));
        assert_eq!(explainer.repo_commit(), Some(data.repo.commit.as_str()));
        assert_eq!(explainer.index_commit(), Some(data.index.commit.as_str()));
        assert_eq!(explainer.change(), data.change);
        // the same values under the same keys (the typed form writes its keys in its own order)
        let back = serde_json::to_value(&data).expect("JSON");
        assert!(
            deep_equal(&back, &explainer.to_value()),
            "{}: the typed form differs",
            path.display()
        );
        for node in explainer.nodes() {
            let typed: Node = decode(node).expect("a node");
            assert!(deep_equal(
                &serde_json::to_value(&typed).expect("JSON"),
                node
            ));
        }
        for view in explainer.views() {
            let typed: View = decode(view).expect("a view");
            assert_eq!(Some(typed.id()), view["id"].as_str());
            let is_graph = view["type"] == "graph";
            assert_eq!(matches!(typed, View::Graph(_)), is_graph);
            assert_eq!(decode::<GraphView>(view).is_some(), is_graph);
            assert_eq!(decode::<SequenceView>(view).is_some(), !is_graph);
        }
    }
}

// ─── What the real CLI does with a stored explainer (measured, PORTING.md Decisions 1) ──────────

#[test]
fn unknown_keys_at_any_depth_and_the_order_of_keys_survive_reading_and_writing() {
    let text = concat!(
        r#"{"schema":"code-explainer@0","title":"T","x-top":{"b":1,"a":[1.5,2,1e+21]},"#,
        r#""repo":{"name":"r","commit":"c1","x-repo":null},"index":{"path":"p","commit":"c1"},"#,
        r#""nodes":[{"id":"grp:a","kind":"group","label":"A","summary":"s","parent":"repo","members":[],"#,
        r#""anchors":[],"provenance":{"origin":"llm","commit":"c1","x-prov":null},"role":"service","x-node":true}],"#,
        r#""edges":[],"concepts":[],"views":[],"tours":[],"scope":{"audience":"x"}}"#
    );
    let mut explainer: Explainer = serde_json::from_str(text).expect("an explainer");
    assert_eq!(json_stringify(&explainer.to_value()), text);

    // what `applyPatch` does to an existing node: an existing key keeps its place, a new key goes last
    let node = explainer.0["nodes"][0].as_object_mut().expect("a node");
    set_field(node, "summary", json!("new"));
    set_field(node, "detail", json!("d"));
    delete_field(node, "role");
    let keys: Vec<&str> = node.keys().map(String::as_str).collect();
    assert_eq!(
        keys,
        [
            "id",
            "kind",
            "label",
            "summary",
            "parent",
            "members",
            "anchors",
            "provenance",
            "x-node",
            "detail"
        ]
    );
    // the typed view of the node still reads, and ignores what it does not know
    let typed: Node = decode(&explainer.nodes()[0]).expect("a node");
    assert_eq!(typed.kind, NodeKind::Group);
    assert_eq!(typed.detail.as_deref(), Some("d"));
    assert_eq!(typed.role, None);
}

#[test]
fn an_explainer_is_any_json_object_and_decode_says_when_an_entry_is_not_valid() {
    // a file with wrong types in it still loads: validation reports it, not the reader
    let broken: Explainer = serde_json::from_str(r#"{"nodes": [{"id": 3}, "x"], "views": "none"}"#)
        .expect("an explainer");
    assert_eq!(broken.nodes().len(), 2);
    assert!(broken.views().is_empty());
    assert!(broken.edges().is_empty());
    assert_eq!(broken.title(), None);
    assert!(broken.data().is_none());
    assert!(decode::<Node>(&broken.nodes()[0]).is_none());
    assert!(decode::<Node>(&json!({ "id": "grp:a", "kind": "galaxy" })).is_none());

    assert!(serde_json::from_str::<Explainer>("[1, 2]").is_err());
    assert_eq!(Explainer::from_value(json!([1, 2])), Err(json!([1, 2])));
    assert!(Explainer::from_value(json!({})).is_ok());
}

// ─── New entries are written with the keys in the order `applyPatch` creates them ───────────────

#[test]
fn a_typed_entry_is_written_with_the_keys_in_the_order_apply_patch_creates_them() {
    let node = Node {
        summary: Some("s".to_string()),
        sketch: Some(True),
        ..common::group("grp:a", &["file:a.ts"])
    };
    assert_eq!(
        serde_json::to_string(&node).expect("JSON"),
        r#"{"id":"grp:a","kind":"group","label":"a","summary":"s","parent":"repo","members":["file:a.ts"],"sketch":true,"anchors":[],"provenance":{"origin":"llm","commit":"c1"}}"#
    );
    // the repo node has `parent: null`: written, not left out
    let repo = Node {
        id: "repo".to_string(),
        kind: NodeKind::Repo,
        parent: None,
        members: None,
        ..common::group("repo", &[])
    };
    assert_eq!(
        serde_json::to_string(&repo).expect("JSON"),
        r#"{"id":"repo","kind":"repo","label":"repo","parent":null,"anchors":[],"provenance":{"origin":"llm","commit":"c1"}}"#
    );
    assert_eq!(
        serde_json::to_string(&common::edge("edge:x", "file:a.ts", "file:b.ts", vec![]))
            .expect("JSON"),
        r#"{"id":"edge:x","from":"file:a.ts","to":"file:b.ts","kind":"emits","label":"x","anchors":[],"provenance":{"origin":"llm","commit":"c1"}}"#
    );
    assert_eq!(
        serde_json::to_string(&View::from(common::graph_view("view:v", &["file:a.ts"])))
            .expect("JSON"),
        r#"{"id":"view:v","type":"graph","title":"view:v","scope":{"root":"repo","depth":1},"include":["file:a.ts"],"provenance":{"origin":"llm","commit":"c1"}}"#
    );
    assert_eq!(
        serde_json::to_string(&common::sequence_view("view:s", &["file:a.ts"], vec![]))
            .expect("JSON"),
        r#"{"id":"view:s","type":"sequence","title":"view:s","scope":{"root":"repo","depth":1},"participants":["file:a.ts"],"steps":[],"provenance":{"origin":"llm","commit":"c1"}}"#
    );
    // a step: `edge` before `anchors`, then `summary`, `shape`, `next` (not the order of the interface)
    let step = SequenceStep {
        id: "step:s:1".to_string(),
        from: "file:a.ts".to_string(),
        to: "file:b.ts".to_string(),
        label: "calls".to_string(),
        kind: StepKind::Call,
        edge: Some("edge:x".to_string()),
        anchors: vec![],
        summary: Some("s".to_string()),
        shape: Some(StepShape::Decision),
        next: Some(vec![]),
    };
    assert_eq!(
        serde_json::to_string(&step).expect("JSON"),
        r#"{"id":"step:s:1","from":"file:a.ts","to":"file:b.ts","label":"calls","kind":"call","edge":"edge:x","anchors":[],"summary":"s","shape":"decision","next":[]}"#
    );
    let provenance = Provenance {
        origin: Origin::Llm,
        commit: Some("c1".to_string()),
        user_fields: Some(vec!["label".to_string()]),
    };
    assert_eq!(
        serde_json::to_string(&provenance).expect("JSON"),
        r#"{"origin":"llm","commit":"c1","userFields":["label"]}"#
    );
    assert_eq!(
        Explainer::from_data(&common::empty_explainer()).to_string(),
        "{\n  \"schema\": \"code-explainer@0\",\n  \"title\": \"Test\",\n  \"repo\": {\n    \"name\": \"acme/jobrunner\",\n    \"commit\": \"c1\"\n  },\n  \"index\": {\n    \"path\": \".explainer/index-c1.json\",\n    \"commit\": \"c1\"\n  },\n  \"nodes\": [],\n  \"edges\": [],\n  \"concepts\": [],\n  \"views\": [],\n  \"tours\": []\n}"
    );
}

// ─── Small types ────────────────────────────────────────────────────────────────────────────────

#[test]
fn a_string_union_is_an_enum_that_reads_and_writes_its_string() {
    assert_eq!(EdgeKind::Calls.as_str(), "calls");
    assert_eq!(EdgeKind::parse("requests"), Some(EdgeKind::Requests));
    assert_eq!(EdgeKind::parse("Calls"), None);
    assert_eq!(EdgeKind::ALL.len(), 14);
    assert_eq!(AnchorRole::CallSite.to_string(), "call-site");
    assert_eq!(json!(AnchorRole::CallSite), json!("call-site"));
    assert_eq!(
        serde_json::from_value::<AnchorRole>(json!("call-site")).ok(),
        Some(AnchorRole::CallSite)
    );
    assert!(serde_json::from_value::<AnchorRole>(json!("nope")).is_err());
    assert!(serde_json::from_value::<AnchorRole>(json!(3)).is_err());
    assert_eq!(json!(True), json!(true));
    assert!(serde_json::from_value::<True>(json!(true)).is_ok());
    assert!(serde_json::from_value::<True>(json!(false)).is_err());
}

#[test]
fn a_range_is_whole_lines_or_has_both_columns() {
    let lines = Range::lines(3, 9);
    assert_eq!(
        serde_json::to_string(&lines).expect("JSON"),
        r#"{"startLine":3,"endLine":9}"#
    );
    let site: Range =
        serde_json::from_str(r#"{"startLine":3,"startCol":5,"endLine":3,"endCol":30}"#)
            .expect("a range");
    assert_eq!((site.start_col, site.end_col), (Some(5), Some(30)));
    assert_eq!(
        serde_json::to_string(&site).expect("JSON"),
        r#"{"startLine":3,"startCol":5,"endLine":3,"endCol":30}"#
    );
}

/// The indexer writes `resolution` of an analysis result in three places; a file read and written back
/// must not move it.
#[test]
fn ordered_writes_the_keys_in_the_order_it_read_them() {
    let struct_order = r#"{"capabilities":["call"],"status":"partial","analyzedFiles":["a.ts"],"limitations":[],"resolution":"heuristic"}"#;
    let tags_order = r#"{"capabilities":["call"],"status":"partial","resolution":"heuristic","analyzedFiles":["a.ts"],"limitations":[]}"#;
    for text in [struct_order, tags_order] {
        let result: Ordered<AnalysisResult> = serde_json::from_str(text).expect("a result");
        assert_eq!(result.status, AnalysisStatus::Partial);
        assert_eq!(result.resolution, Some(Resolution::Heuristic));
        assert_eq!(serde_json::to_string(&result).expect("JSON"), text);
    }
    let read: Ordered<AnalysisResult> = serde_json::from_str(struct_order).expect("a result");
    assert_eq!(read.keys, None, "the struct's own order needs no list");
    let moved: Ordered<AnalysisResult> = serde_json::from_str(tags_order).expect("a result");
    assert_eq!(moved, read, "equality is about the value");

    let built = Ordered::with_keys(
        read.value.clone(),
        &["capabilities", "status", "resolution"],
    );
    assert_eq!(serde_json::to_string(&built).expect("JSON"), tags_order);
    assert_eq!(
        serde_json::to_string(&Ordered::new(read.value.clone())).expect("JSON"),
        struct_order
    );
}

// ─── Patches ────────────────────────────────────────────────────────────────────────────────────

#[test]
fn a_patch_field_is_absent_null_or_a_value() {
    let node: PatchNode = serde_json::from_value(json!({
        "id": "grp:a",
        "summary": "s",
        "detail": null,
    }))
    .expect("a patch node");
    assert_eq!(node.summary, PatchField::Set("s".to_string()));
    assert_eq!(node.summary.value().map(String::as_str), Some("s"));
    assert_eq!(node.detail, PatchField::Clear);
    assert_eq!(node.tech, PatchField::Keep);
    assert!(node.tech.is_keep());
    assert_eq!(
        serde_json::to_string(&node).expect("JSON"),
        r#"{"id":"grp:a","summary":"s","detail":null}"#
    );

    let patch = ExplainerPatch {
        title: Some("T".to_string()),
        nodes: Some(vec![PatchNode {
            id: "grp:a".to_string(),
            label: Some("A".to_string()),
            members: vec!["file:a.ts".to_string()].into(),
            ..PatchNode::default()
        }]),
        review: PatchField::Clear,
        remove: Some(vec!["grp:b".to_string()]),
        ..ExplainerPatch::default()
    };
    let text = r#"{"review":null,"title":"T","nodes":[{"id":"grp:a","label":"A","members":["file:a.ts"]}],"remove":["grp:b"]}"#;
    assert_eq!(
        json_stringify(&serde_json::to_value(&patch).expect("JSON")),
        text
    );
    assert_eq!(
        serde_json::from_str::<ExplainerPatch>(text).ok(),
        Some(patch)
    );
}
