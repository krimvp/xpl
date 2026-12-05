//! Port of `packages/core/test/ids.test.ts`, then the same functions against TypeScript's answers
//! (`tests/golden/`): ids of every shape, and loose input checked against real indexes.

mod common;

use common::{file, jobrunner, make_world, World, WorldDecl};
use serde_json::{json, Value};
use xpl_core::util::deep_equal;
use xpl_core::{
    base_name, derived_edge_id, describe_symbol_candidate, dir_id, dir_of, edge_to_ref_kind,
    element_id_for_symbol_id, file_id, ghost_id, is_module_scope_id, is_slug, list_ids,
    module_scope_id, name_similarity, node_kind_of_id, normalize_element_id, parse_id,
    ref_to_edge_kind, split_symbol_id, step_id, stub_id, suggest_ids, sym_id, symbol_id,
    symbol_id_for_element_id, tour_id, view_id, view_slug, DescribeCandidateOptions, EdgeKind,
    IdType, IndexModel, NodeKind, NormalizeIdOptions, NormalizeIdResult, ParsedId, ReferenceKind,
    StubDirection, SymbolHint, SymbolIdParts, EDGE_KINDS,
};

// ─── id builders ────────────────────────────────────────────────────────────────────────────────

#[test]
fn builds_the_id_forms_of_section_4_3() {
    assert_eq!(dir_id("src/core"), "dir:src/core");
    assert_eq!(file_id("src/a.ts"), "file:src/a.ts");
    assert_eq!(sym_id("src/a.ts", "A.b"), "sym:src/a.ts#A.b");
    assert_eq!(view_id("dispatch"), "view:dispatch");
    assert_eq!(tour_id("intro"), "tour:intro");
    assert_eq!(step_id("view:dispatch", 3), "dispatch:3");
    assert_eq!(step_id("dispatch", 3), "dispatch:3");
    assert_eq!(view_slug("view:dispatch"), "dispatch");
    assert_eq!(ghost_id("dir:src"), "ghost:dir:src");
}

#[test]
fn builds_derived_edge_ids_and_stub_ids() {
    assert_eq!(
        derived_edge_id(EdgeKind::Calls, "sym:a.ts#A.b", "file:b.ts"),
        "edge:calls:sym:a.ts#A.b->file:b.ts"
    );
    assert_eq!(
        stub_id(StubDirection::Out, "file:a.ts", "dir:lib"),
        "stub:out:file:a.ts->ghost:dir:lib"
    );
}

#[test]
fn builds_symbol_ids() {
    assert_eq!(symbol_id("src/a.ts", "A.b"), "src/a.ts#A.b");
}

#[test]
fn maps_symbol_ids_to_element_ids_a_module_scope_lifts_to_its_file() {
    assert_eq!(element_id_for_symbol_id("f.ts#"), "file:f.ts");
    assert_eq!(element_id_for_symbol_id("f.ts#P"), "sym:f.ts#P");
    assert_eq!(
        symbol_id_for_element_id("sym:f.ts#P.q").as_deref(),
        Some("f.ts#P.q")
    );
    assert_eq!(
        symbol_id_for_element_id("file:f.ts").as_deref(),
        Some("f.ts#")
    );
    assert_eq!(symbol_id_for_element_id("grp:x"), None);
    assert_eq!(module_scope_id("f.ts"), "f.ts#");
    assert!(is_module_scope_id("f.ts#"));
    assert!(!is_module_scope_id("f.ts#P"));
}

#[test]
fn splits_symbol_ids_at_the_first_hash_unless_the_index_says_otherwise() {
    let parts = |file, path| SymbolIdParts { file, path };
    assert_eq!(
        split_symbol_id("src/a.ts#A.b", None),
        parts("src/a.ts", "A.b")
    );
    assert_eq!(split_symbol_id("a#b.ts#X", None), parts("a", "b.ts#X"));
    assert_eq!(
        split_symbol_id("a#b.ts#X", Some(&|p| p == "a#b.ts")),
        parts("a#b.ts", "X")
    );
    assert_eq!(split_symbol_id("nohash", None), parts("nohash", ""));
}

// ─── parseId ────────────────────────────────────────────────────────────────────────────────────

#[test]
fn parses_structural_ids() {
    assert_eq!(parse_id("repo"), ParsedId::Repo);
    assert_eq!(parse_id("dir:src/core"), ParsedId::Dir { path: "src/core" });
    assert_eq!(
        parse_id("file:src/a.ts"),
        ParsedId::File { path: "src/a.ts" }
    );
    assert_eq!(
        parse_id("sym:src/a.ts#A.b"),
        ParsedId::Symbol {
            file: "src/a.ts",
            path: "A.b",
            symbol_id: "src/a.ts#A.b",
        }
    );
}

#[test]
fn parses_stored_ids() {
    assert_eq!(parse_id("grp:sched"), ParsedId::Group { slug: "sched" });
    assert_eq!(
        parse_id("concept:retry"),
        ParsedId::Concept { slug: "retry" }
    );
    assert_eq!(
        parse_id("edge:job-completed"),
        ParsedId::Edge {
            slug: "job-completed"
        }
    );
    assert_eq!(
        parse_id("view:dispatch"),
        ParsedId::View { slug: "dispatch" }
    );
    assert_eq!(parse_id("tour:intro"), ParsedId::Tour { slug: "intro" });
    assert_eq!(parse_id("frame:retry"), ParsedId::Frame { slug: "retry" });
    assert_eq!(
        parse_id("dispatch:3"),
        ParsedId::Step {
            view: "dispatch",
            n: 3.0
        }
    );
}

#[test]
fn parses_derived_edges_and_tells_them_from_stored_slugs() {
    assert_eq!(
        parse_id("edge:calls:sym:a.ts#A.b->sym:b.ts#B.c"),
        ParsedId::DerivedEdge {
            kind: EdgeKind::Calls,
            from: "sym:a.ts#A.b",
            to: "sym:b.ts#B.c",
        }
    );
    assert!(matches!(
        parse_id("edge:imports:file:a.ts->file:b.ts"),
        ParsedId::DerivedEdge {
            kind: EdgeKind::Imports,
            ..
        }
    ));
    assert!(matches!(
        parse_id("edge:calls:grp:x->dir:y"),
        ParsedId::DerivedEdge { from: "grp:x", .. }
    ));
    // a stored slug that merely looks like a kind prefix
    assert_eq!(
        parse_id("edge:calls:retry"),
        ParsedId::Edge {
            slug: "calls:retry"
        }
    );
    // "->" but the ends are not element ids
    assert_eq!(
        parse_id("edge:calls:a->b"),
        ParsedId::Edge { slug: "calls:a->b" }
    );
    // emits/custom are never derived
    assert!(matches!(
        parse_id("edge:emits:file:a->file:b"),
        ParsedId::Edge { .. }
    ));
}

#[test]
fn parses_render_only_ids() {
    assert_eq!(
        parse_id("ghost:dir:src/core"),
        ParsedId::Ghost {
            target: "dir:src/core"
        }
    );
    assert_eq!(
        parse_id("stub:in:file:a.ts->ghost:dir:lib"),
        ParsedId::Stub {
            direction: StubDirection::In,
            inside: "file:a.ts",
            ghost: "dir:lib",
        }
    );
    assert_eq!(
        parse_id("stub:sideways:file:a.ts->ghost:dir:lib"),
        ParsedId::Unknown
    );
}

#[test]
fn returns_unknown_for_anything_else() {
    for bad in [
        "",
        "foo",
        "file:",
        "sym:src/a.ts",
        "sym:src/a.ts#",
        "grp:",
        "x:y",
    ] {
        assert_eq!(parse_id(bad).id_type(), IdType::Unknown, "{bad}");
    }
}

#[test]
fn does_not_read_a_reserved_prefix_as_a_step() {
    assert_eq!(parse_id("file:3"), ParsedId::File { path: "3" });
    assert_eq!(parse_id("edge:1"), ParsedId::Edge { slug: "1" });
}

#[test]
fn classifies_node_ids() {
    assert_eq!(node_kind_of_id("sym:a#b"), Some(NodeKind::Symbol));
    assert_eq!(node_kind_of_id("grp:x"), Some(NodeKind::Group));
    assert_eq!(node_kind_of_id("edge:x"), None);
    assert!(is_slug("retry-policy"));
    assert!(!is_slug("a b"));
    assert!(!is_slug("-x"));
}

// ─── normalizeElementId ─────────────────────────────────────────────────────────────────────────

fn norm(w: &World, input: &str) -> NormalizeIdResult {
    normalize_element_id(input, &w.model, NormalizeIdOptions::default())
}

fn ok(id: &str) -> NormalizeIdResult {
    Ok(id.to_string())
}

#[test]
fn accepts_prefixed_structural_ids() {
    let w = jobrunner();
    assert_eq!(norm(&w, "repo"), ok("repo"));
    assert_eq!(norm(&w, "file:src/queue.ts"), ok("file:src/queue.ts"));
    assert_eq!(norm(&w, "dir:src"), ok("dir:src"));
    assert_eq!(
        norm(&w, "sym:src/queue.ts#Queue.pop"),
        ok("sym:src/queue.ts#Queue.pop")
    );
}

/// Rust has no "index or model" argument: a raw index gets its model first (`IndexModel::new`).
#[test]
fn accepts_loose_forms_and_takes_a_raw_symbol_index_too() {
    let w = jobrunner();
    assert_eq!(
        normalize_element_id(
            "src/queue.ts#Queue.pop",
            &IndexModel::new(w.index.clone()),
            NormalizeIdOptions::default()
        ),
        ok("sym:src/queue.ts#Queue.pop")
    );
    assert_eq!(norm(&w, "src/queue.ts"), ok("file:src/queue.ts"));
    assert_eq!(norm(&w, "src"), ok("dir:src"));
    assert_eq!(norm(&w, "src/"), ok("dir:src"));
    assert_eq!(norm(&w, "./src/queue.ts"), ok("file:src/queue.ts"));
    assert_eq!(norm(&w, "src\\queue.ts"), ok("file:src/queue.ts"));
    assert_eq!(norm(&w, "src/queue.ts#"), ok("file:src/queue.ts"));
    assert_eq!(norm(&w, "sym:src/queue.ts#"), ok("file:src/queue.ts"));
    assert_eq!(norm(&w, "."), ok("repo"));
    assert_eq!(norm(&w, "  src/queue.ts  "), ok("file:src/queue.ts"));
}

#[test]
fn passes_stored_and_derived_ids_through_unchecked() {
    let w = jobrunner();
    for id in [
        "grp:x",
        "concept:y",
        "edge:z",
        "dispatch:3",
        "view:v",
        "edge:calls:file:a->file:b",
    ] {
        assert_eq!(norm(&w, id), ok(id));
    }
}

#[test]
fn suggests_candidates_for_an_unknown_symbol() {
    let w = jobrunner();
    let r = norm(&w, "src/runner.ts#Runner.dispach").expect_err("an unknown symbol");
    assert!(r
        .error
        .contains("symbol \"Runner.dispach\" not found in src/runner.ts"));
    // a typo; the id form
    assert!(r
        .error
        .contains("Did you mean: sym:src/runner.ts#Runner.dispatch?"));
    assert_eq!(
        r.candidates,
        Some(vec!["sym:src/runner.ts#Runner.dispatch".to_string()])
    );
    let near = norm(&w, "src/runner.ts#Foo.dispatch").expect_err("an unknown symbol");
    assert!(near.error.contains("src/runner.ts#Runner.dispatch"));
    assert!(near
        .candidates
        .unwrap_or_default()
        .contains(&"sym:src/runner.ts#Runner.dispatch".to_string()));
    let other = norm(&w, "src/worker.ts#Queue.pop").expect_err("an unknown symbol");
    assert!(other
        .candidates
        .unwrap_or_default()
        .contains(&"sym:src/queue.ts#Queue.pop".to_string()));
}

#[test]
fn without_candidates_it_points_at_the_outline_of_the_file() {
    let w = jobrunner();
    let r = norm(&w, "src/runner.ts#Zzz").expect_err("an unknown symbol");
    assert_eq!(r.candidates, Some(vec![]));
    assert_eq!(
        r.error,
        "symbol \"Zzz\" not found in src/runner.ts. List the symbols of the file with `xpl outline --under file:src/runner.ts`."
    );
}

#[test]
fn suggests_files_and_reports_files_vs_directories() {
    let w = jobrunner();
    let r = norm(&w, "queue.ts").expect_err("an unknown file");
    assert!(r
        .candidates
        .unwrap_or_default()
        .contains(&"file:src/queue.ts".to_string()));
    let as_file = norm(&w, "file:src").expect_err("a directory");
    assert!(as_file.error.contains("is a directory"));
    let as_dir = norm(&w, "dir:src/queue.ts").expect_err("a file");
    assert!(as_dir.error.contains("is a file"));
    assert!(norm(&w, "").is_err());
    assert!(norm(&w, "nowhere/at/all").is_err());
}

#[test]
fn suggests_the_directory_of_that_name_first_then_near_names_then_those_that_contain_the_text() {
    let tree = make_world(WorldDecl {
        files: vec![
            file("examples/tutorial/flaskr/auth.py"),
            file("examples/tutorial/flaskr/blog.py"),
            file("src/flask/app.py"),
            file("src/flask/sansio/app.py"),
            file("test/a.py"),
            file("docs/index.rst"),
        ],
        ..WorldDecl::default()
    });
    let candidates = |input: &str| -> Vec<String> {
        match norm(&tree, input) {
            Ok(_) => Vec::new(),
            Err(r) => r.candidates.unwrap_or_default(),
        }
    };
    // `flask` names src/flask (and not only the longer names that contain it)
    assert_eq!(candidates("dir:flask")[0], "dir:src/flask");
    assert_eq!(
        candidates("flask")
            .iter()
            .find(|c| c.starts_with("dir:"))
            .map(String::as_str),
        Some("dir:src/flask")
    );
    assert_eq!(
        candidates("dir:flask"),
        [
            "dir:src/flask",
            "dir:src/flask/sansio",
            "dir:examples/tutorial/flaskr"
        ]
    );
    // a near name: a plural, a typo
    assert_eq!(candidates("dir:tests"), ["dir:test"]);
    assert_eq!(candidates("dir:doc"), ["dir:docs"]);
    // a path suffix
    assert_eq!(candidates("dir:flask/sansio"), ["dir:src/flask/sansio"]);
    assert_eq!(candidates("dir:zzz"), Vec::<String>::new());
}

// ─── Compared with TypeScript ───────────────────────────────────────────────────────────────────

/// A parsed id as the object TypeScript's `parseId` returns.
fn parsed_json(parsed: ParsedId<'_>) -> Value {
    let id_type = parsed.id_type().as_str();
    match parsed {
        ParsedId::Repo | ParsedId::Unknown => json!({ "type": id_type }),
        ParsedId::Dir { path } | ParsedId::File { path } => {
            json!({ "type": id_type, "path": path })
        }
        ParsedId::Symbol {
            file,
            path,
            symbol_id,
        } => json!({ "type": id_type, "file": file, "path": path, "symbolId": symbol_id }),
        ParsedId::Group { slug }
        | ParsedId::Concept { slug }
        | ParsedId::Edge { slug }
        | ParsedId::View { slug }
        | ParsedId::Tour { slug }
        | ParsedId::Frame { slug } => json!({ "type": id_type, "slug": slug }),
        ParsedId::DerivedEdge { kind, from, to } => {
            json!({ "type": id_type, "kind": kind, "from": from, "to": to })
        }
        ParsedId::Step { view, n } => json!({ "type": id_type, "view": view, "n": n }),
        ParsedId::Ghost { target } => json!({ "type": id_type, "target": target }),
        ParsedId::Stub {
            direction,
            inside,
            ghost,
        } => json!({ "type": id_type, "direction": direction, "inside": inside, "ghost": ghost }),
    }
}

#[test]
fn every_shape_of_id_parses_as_typescript_parses_it() {
    let cases = common::cases("ids");
    let parse = cases["parse"].as_array().expect("parse");
    assert!(parse.len() > 75);
    for case in parse {
        let id = case[0].as_str().expect("an id");
        let parsed = parsed_json(parse_id(id));
        // `n` of a step is a number: 3 and 3.0 are the same
        assert!(
            deep_equal(&parsed, &case[1]),
            "parseId({id:?}) is {parsed}, TypeScript says {}",
            case[1]
        );
        assert_eq!(
            node_kind_of_id(id).map(NodeKind::as_str),
            case[2].as_str(),
            "nodeKindOfId({id:?})"
        );
        assert_eq!(is_slug(id), case[3] == true, "isSlug({id:?})");
    }
}

#[test]
fn symbol_ids_split_and_map_to_element_ids_as_in_typescript() {
    let cases = common::cases("ids");
    let parts = |parts: SymbolIdParts<'_>| json!({ "file": parts.file, "path": parts.path });
    // the `hasFile` of the TypeScript recorder: it knows two files
    let has_file = |path: &str| path == "a#b.ts" || path == "src/a.ts";
    for case in cases["symbolIds"].as_array().expect("symbolIds") {
        let id = case[0].as_str().expect("an id");
        assert_eq!(parts(split_symbol_id(id, None)), case[1], "{id:?}");
        assert_eq!(
            parts(split_symbol_id(id, Some(&has_file))),
            case[2],
            "{id:?}"
        );
        assert_eq!(element_id_for_symbol_id(id), case[3], "{id:?}");
        assert_eq!(
            symbol_id_for_element_id(id).as_deref(),
            case[4].as_str(),
            "{id:?}"
        );
        assert_eq!(is_module_scope_id(id), case[5] == true, "{id:?}");
        assert_eq!(view_slug(id), case[6], "{id:?}");
    }
    for case in cases["refToEdge"].as_array().expect("refToEdge") {
        let kind = ReferenceKind::parse(case[0].as_str().expect("a kind")).expect("a kind");
        assert_eq!(ref_to_edge_kind(kind).as_str(), case[1]);
    }
    let edge_to_ref = cases["edgeToRef"].as_array().expect("edgeToRef");
    assert_eq!(edge_to_ref.len(), EDGE_KINDS.len());
    for (case, kind) in edge_to_ref.iter().zip(EDGE_KINDS) {
        assert_eq!(kind.as_str(), case[0]);
        assert_eq!(
            edge_to_ref_kind(kind).map(ReferenceKind::as_str),
            case[1].as_str()
        );
    }
}

#[test]
fn suggestions_lists_and_candidates_read_as_typescript_writes_them() {
    let cases = common::cases("ids");
    let known = common::strings(&cases["known"][0]);
    let suggest = cases["suggest"].as_array().expect("suggest");
    assert!(suggest.len() > 60);
    for case in suggest {
        let wanted = case[0].as_str().expect("an id");
        let limit = case[1].as_u64().expect("a limit") as usize;
        assert_eq!(
            suggest_ids(wanted, &known, limit),
            common::strings(&case[2]),
            "suggestIds({wanted:?}, known, {limit})"
        );
    }
    for case in cases["list"].as_array().expect("list") {
        let ids = common::strings(&case[0]);
        let max = case[1].as_u64().expect("max") as usize;
        assert_eq!(list_ids(&ids, max), case[2]);
    }
    for case in cases["describe"].as_array().expect("describe") {
        let opts = DescribeCandidateOptions {
            anchor: case[2]["anchor"] == true,
            extra: case[2]["extra"].as_str(),
        };
        let (file, path) = (
            case[0].as_str().expect("file"),
            case[1].as_str().expect("path"),
        );
        assert_eq!(describe_symbol_candidate(file, path, opts), case[3]);
    }
    for case in cases["similarity"].as_array().expect("similarity") {
        let (a, b) = (case[0].as_str().expect("a"), case[1].as_str().expect("b"));
        assert_eq!(
            Some(name_similarity(a, b)),
            case[2].as_f64(),
            "nameSimilarity({a:?}, {b:?})"
        );
    }
    for case in cases["paths"].as_array().expect("paths") {
        let path = case[0].as_str().expect("a path");
        assert_eq!(dir_of(path), case[1], "dirOf({path:?})");
        assert_eq!(base_name(path), case[2], "baseName({path:?})");
    }
}

/// What a person types, against real indexes: exact ids, loose forms, typos, wrong case, files given as
/// directories. The answer, the error text and the candidates must be TypeScript's.
#[test]
fn loose_input_is_normalized_against_a_real_index_with_the_errors_and_candidates_of_typescript() {
    let mut asked = 0;
    for (name, text) in common::golden_indexes() {
        let expected = common::expected(&name);
        let Some(cases) = expected["normalize"].as_array() else {
            continue; // an index that only gets the short questions (the TypeScript recorder, FULL)
        };
        let model = IndexModel::new(common::read_index(&text));
        for case in cases {
            let input = case[0].as_str().expect("input");
            let ours = match normalize_element_id(input, &model, NormalizeIdOptions::default()) {
                Ok(id) => json!({ "ok": true, "id": id }),
                Err(e) => match e.candidates {
                    Some(candidates) => {
                        json!({ "ok": false, "error": e.error, "candidates": candidates })
                    }
                    None => json!({ "ok": false, "error": e.error }),
                },
            };
            assert_eq!(ours, case[1], "{name}: normalizeElementId({input:?})");
            asked += 1;
        }
    }
    assert!(
        asked > 1000,
        "three fixtures are asked in full, {asked} inputs were"
    );
}

/// `opts.symbolHint` steers the candidates: a symbol with the hash the missing one had is where it moved to.
#[test]
fn a_symbol_hint_steers_the_candidates_of_an_unknown_symbol() {
    let w = jobrunner();
    let moved = w
        .model
        .symbol("src/queue.ts#Queue.requeue")
        .expect("a symbol")
        .clone();
    let hint = |_: &str, _: &str| {
        Some(SymbolHint {
            hash: Some(moved.hash.clone()),
            ..SymbolHint::default()
        })
    };
    let asked = "src/runner.ts#Runner.vanished";
    let with_hint = normalize_element_id(
        asked,
        &w.model,
        NormalizeIdOptions {
            symbol_hint: Some(&hint),
        },
    )
    .expect_err("an unknown symbol");
    assert_eq!(
        with_hint
            .candidates
            .unwrap_or_default()
            .first()
            .map(String::as_str),
        Some("sym:src/queue.ts#Queue.requeue")
    );
    let without = norm(&w, asked).expect_err("an unknown symbol");
    assert!(!without
        .candidates
        .unwrap_or_default()
        .contains(&"sym:src/queue.ts#Queue.requeue".to_string()));
}
