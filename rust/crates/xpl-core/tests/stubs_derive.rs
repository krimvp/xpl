//! Port of the 34 tests of `packages/core/test/stubs.test.ts` that derive a graph (`deriveGraph`,
//! `expandStub`, `drillIn`). The first two tests of that file, which need no graph, are in `stubs.rs`.

mod common;

use std::borrow::Cow;

use common::{
    assert_match, by_id, edge_json, explainer_with, file, graph_of, group_json, ids_of as ids,
    make_world, reference, sym, view_json, RefDecl, World, WorldDecl,
};
use serde_json::{json, Value};
use xpl_core::{drill_in, expand_stub, ExplainerModel, ReferenceKind, SymbolKind};

const FILES: i64 = 12;
const RUN: &str = "sym:hub.ts#Hub.run";
const MAIN: &str = "sym:app.ts#main";

/// A crowded neighbourhood. `hub.ts` (a class with `run` and ten other methods) is shown in part: only
/// `Hub.run`. It calls its ten siblings once each. `app.ts#main` calls a function in each of twelve files
/// `f00.ts` .. `f11.ts`, `fNN` NN+1 times, and `fn00` calls `Hub.run` back.
fn crowded(extra: Vec<RefDecl>) -> World {
    let mut files = vec![file("hub.ts").lines(300), file("app.ts").lines(40)];
    files.extend((0..FILES).map(|i| file(&format!("f{i:02}.ts")).lines(10)));
    let mut symbols = vec![
        sym("hub.ts#Hub", 1, 290).kind(SymbolKind::Class),
        sym("hub.ts#Hub.run", 5, 20),
    ];
    symbols.extend((0..10).map(|i| sym(&format!("hub.ts#Hub.m{i}"), 21 + i * 20, 40 + i * 20)));
    symbols.push(sym("app.ts#main", 1, 30).kind(SymbolKind::Function));
    symbols.extend(
        (0..FILES).map(|i| sym(&format!("f{i:02}.ts#fn{i:02}"), 1, 9).kind(SymbolKind::Function)),
    );
    let mut refs: Vec<RefDecl> = (0..10)
        .map(|i| reference("hub.ts#Hub.run", &format!("hub.ts#Hub.m{i}"), 6 + i))
        .collect();
    for i in 0..FILES {
        for k in 0..=i {
            refs.push(reference(
                "app.ts#main",
                &format!("f{i:02}.ts#fn{i:02}"),
                2 + k,
            ));
        }
    }
    refs.push(reference("f00.ts#fn00", "hub.ts#Hub.run", 3));
    refs.extend(extra);
    make_world(WorldDecl {
        files,
        symbols,
        refs,
        ..Default::default()
    })
}

fn none() -> Value {
    json!({})
}

/// TypeScript's `derive(over, ex, include, w)`: the graph of `view:v`.
fn derive_in(w: &World, over: Value, ex: Value, include: &[&str]) -> Value {
    let view = view_json("view:v", include, over);
    let explainer = explainer_with(common::with_over(json!({ "views": [view.clone()] }), ex));
    graph_of(
        &view,
        &ExplainerModel::new(&explainer, &w.model),
        &Default::default(),
    )
}

/// `derive(over, ex)`: `Hub.run` and `main` in the crowded world.
fn derive(over: Value, ex: Value) -> Value {
    derive_in(&crowded(vec![]), over, ex, &[RUN, MAIN])
}

fn plain() -> Value {
    derive(none(), none())
}

/// The first entry of a list for which `key` is `value`.
fn find<'v>(list: &'v Value, key: &str, value: &str) -> Option<&'v Value> {
    list.as_array()
        .expect("a list")
        .iter()
        .find(|entry| entry[key] == value)
}

fn filter(list: &Value, keep: impl Fn(&Value) -> bool) -> Vec<&Value> {
    list.as_array()
        .expect("a list")
        .iter()
        .filter(|entry| keep(entry))
        .collect()
}

fn some(list: &Value, keep: impl Fn(&Value) -> bool) -> bool {
    !filter(list, keep).is_empty()
}

/// The values of one key of every entry of a list.
fn field(list: &Value, key: &str) -> Vec<Value> {
    list.as_array()
        .expect("a list")
        .iter()
        .map(|entry| entry[key].clone())
        .collect()
}

fn len(list: &Value) -> usize {
    list.as_array().expect("a list").len()
}

fn starts(value: &Value, prefix: &str) -> bool {
    value.as_str().is_some_and(|text| text.starts_with(prefix))
}

// ─── stub policy: rest of a partly shown file ───────────────────────────────────────────────────

#[test]
fn rest_folds_the_outside_symbols_of_a_file_that_is_shown_in_part_into_one_ghost_with_the_pick_list(
) {
    let g = plain();
    let rest = by_id(&g["ghosts"], "ghost:rest:file:hub.ts").unwrap();
    assert_match(
        rest,
        &json!({
            "key": "rest:file:hub.ts",
            "kind": "rest",
            "label": "rest of hub.ts",
            "kinds": ["calls"],
            "count": 10,
            "direction": "out",
        }),
    );
    assert_eq!(rest.get("target"), None);
    // every folded symbol, one reference each (ties by label)
    assert_eq!(len(&rest["targets"]), 10);
    assert_eq!(
        rest["targets"][0],
        json!({
            "target": "sym:hub.ts#Hub.m0",
            "label": "Hub.m0",
            "kind": "symbol",
            "symbolKind": "method",
            "count": 1,
            "kinds": ["calls"],
        })
    );
    let expected: Vec<String> = (0..10).map(|i| format!("sym:hub.ts#Hub.m{i}")).collect();
    assert_eq!(field(&rest["targets"], "target"), expected);
    let stub = find(&g["stubs"], "ghost", "rest:file:hub.ts").unwrap();
    assert_match(
        stub,
        &json!({
            "id": format!("stub:out:{RUN}->ghost:rest:file:hub.ts"),
            "direction": "out",
            "inside": RUN,
            "ghostLabel": "rest of hub.ts",
            "kinds": ["calls"],
            "count": 10,
        }),
    );
    assert_eq!(stub["targets"], rest["targets"]);
    // ten outside symbols, one ghost
    assert_eq!(filter(&g["ghosts"], |x| x["kind"] == "rest").len(), 1);
}

#[test]
fn rest_mode_all_keeps_one_ghost_per_outside_element_as_before() {
    let g = derive(json!({ "stubs": { "mode": "all" } }), none());
    assert_eq!(
        filter(&g["ghosts"], |x| x["kind"] == "target"
            && starts(&x["key"], "sym:hub.ts#"))
        .len(),
        10
    );
    assert!(!some(&g["ghosts"], |x| x["kind"] != "target"));
    assert_eq!(len(&g["ghosts"]), 10 + FILES as usize);
    let one = by_id(&g["ghosts"], "ghost:sym:hub.ts#Hub.m3").unwrap();
    assert_match(
        one,
        &json!({ "target": "sym:hub.ts#Hub.m3", "label": "Hub.m3", "count": 1 }),
    );
    assert_eq!(len(&one["targets"]), 1);
    assert_match(
        find(&g["stubs"], "ghost", "sym:hub.ts#Hub.m3").unwrap(),
        &json!({
            "id": format!("stub:out:{RUN}->ghost:sym:hub.ts#Hub.m3"),
            "targets": [{ "target": "sym:hub.ts#Hub.m3" }],
        }),
    );
}

#[test]
fn rest_a_partly_shown_file_with_several_shown_symbols_still_has_one_rest_ghost_fed_by_every_inside_node(
) {
    let w = crowded(vec![reference("hub.ts#Hub.m1", "hub.ts#Hub.m2", 30)]);
    let g = derive_in(&w, none(), none(), &[RUN, "sym:hub.ts#Hub.m1", MAIN]);
    let rest = filter(&g["ghosts"], |x| x["kind"] == "rest");
    assert_eq!(rest.len(), 1);
    assert_eq!(rest[0]["id"], "ghost:rest:file:hub.ts");
    // run -> m0, m2..m9 (m1 is shown), and m1 -> m2 which is also outside
    let fed: Vec<Value> = filter(&g["stubs"], |s| s["ghost"] == "rest:file:hub.ts")
        .iter()
        .map(|s| json!([s["inside"], s["count"]]))
        .collect();
    assert_eq!(fed, [json!(["sym:hub.ts#Hub.m1", 1]), json!([RUN, 9])]);
    // the edge between the two shown methods is an ordinary edge
    assert!(ids(&g["edges"]).contains(&format!("edge:calls:{RUN}->sym:hub.ts#Hub.m1").as_str()));
}

#[test]
fn rest_does_not_fold_a_file_that_is_not_shown_at_all_its_ghost_is_the_file_or_a_directory_above_it(
) {
    let g = plain();
    assert_match(
        by_id(&g["ghosts"], "ghost:file:f05.ts").unwrap(),
        &json!({ "kind": "target", "target": "file:f05.ts", "label": "f05.ts" }),
    );
    assert!(!some(&g["ghosts"], |x| x["key"] == "rest:file:f05.ts"));
}

#[test]
fn rest_folds_a_whole_file_outside_end_a_module_import_of_a_partly_shown_file_into_its_rest_ghost_with_the_file_as_a_target(
) {
    let w = crowded(vec![
        reference("f03.ts#fn03", "hub.ts#", 2).kind(ReferenceKind::Import)
    ]);
    let kinds = || json!({ "edgeKinds": ["calls", "imports"] });
    let g = derive_in(&w, kinds(), none(), &[RUN, "sym:f03.ts#fn03"]);
    let rest = find(&g["ghosts"], "key", "rest:file:hub.ts").unwrap();
    let whole = find(&rest["targets"], "target", "file:hub.ts").unwrap();
    assert_match(
        whole,
        &json!({ "kind": "file", "label": "hub.ts", "count": 1, "kinds": ["imports"] }),
    );
    // the file is the way to add "all of hub.ts as one box": it wraps what is shown and stands for the rest
    let view = view_json("view:v", &[RUN, "sym:f03.ts#fn03"], none());
    let next = expand_stub(&view, "file:hub.ts");
    let explainer = explainer_with(json!({ "views": [next.as_ref()] }));
    let after = graph_of(
        &common::with_over(next.into_owned(), kinds()),
        &ExplainerModel::new(&explainer, &w.model),
        &Default::default(),
    );
    assert!(!some(&after["ghosts"], |x| x["key"] == "rest:file:hub.ts"));
    assert_eq!(
        by_id(&after["nodes"], RUN).unwrap()["parent"],
        "file:hub.ts"
    );
}

#[test]
fn rest_tells_two_rest_ghosts_of_files_with_the_same_name_apart() {
    let twin = make_world(WorldDecl {
        files: vec![
            file("a/index.ts").lines(30),
            file("b/index.ts").lines(30),
            file("c/main.ts").lines(30),
        ],
        symbols: vec![
            sym("a/index.ts#shown", 1, 5).kind(SymbolKind::Function),
            sym("a/index.ts#hidden", 6, 9).kind(SymbolKind::Function),
            sym("b/index.ts#shown", 1, 5).kind(SymbolKind::Function),
            sym("b/index.ts#hidden", 6, 9).kind(SymbolKind::Function),
            sym("c/main.ts#main", 1, 9).kind(SymbolKind::Function),
        ],
        refs: vec![
            reference("a/index.ts#shown", "a/index.ts#hidden", 2),
            reference("b/index.ts#shown", "b/index.ts#hidden", 2),
            reference("c/main.ts#main", "c/main.ts#main", 2),
        ],
        ..Default::default()
    });
    let g = derive_in(
        &twin,
        none(),
        none(),
        &["sym:a/index.ts#shown", "sym:b/index.ts#shown"],
    );
    assert_eq!(
        field(&g["ghosts"], "label"),
        ["rest of a/index.ts", "rest of b/index.ts"]
    );
}

// ─── stub policy: the top ghosts, and one more ghost per direction for the rest ─────────────────

#[test]
fn top_keeps_the_8_ghosts_with_the_most_references_and_folds_the_others_into_ghost_more_out_ghost_more_in(
) {
    let g = plain();
    // counts: f11 12, f10 11, f09 10, rest of hub.ts 10, f08 9, f07 8, f06 7, f05 6 | f04 5, f03 4, f02 3, f01 2, f00 1+1
    assert_eq!(
        ids(&g["ghosts"]),
        [
            "ghost:file:f05.ts",
            "ghost:file:f06.ts",
            "ghost:file:f07.ts",
            "ghost:file:f08.ts",
            "ghost:file:f09.ts",
            "ghost:file:f10.ts",
            "ghost:file:f11.ts",
            "ghost:more:in",
            "ghost:more:out",
            "ghost:rest:file:hub.ts",
        ]
    );
    assert_eq!(filter(&g["ghosts"], |x| x["kind"] == "target").len(), 7);
}

#[test]
fn top_the_overflow_ghost_lists_every_folded_target_with_its_count_most_referenced_first() {
    let g = plain();
    let out = by_id(&g["ghosts"], "ghost:more:out").unwrap();
    assert_match(
        out,
        &json!({
            "key": "more:out",
            "kind": "more",
            "label": "+5 more",
            "count": 5 + 4 + 3 + 2 + 1,
            "kinds": ["calls"],
            "direction": "out",
        }),
    );
    assert_eq!(out.get("target"), None);
    let listed: Vec<Value> = out["targets"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| json!([t["target"], t["count"]]))
        .collect();
    assert_eq!(
        listed,
        [
            json!(["file:f04.ts", 5]),
            json!(["file:f03.ts", 4]),
            json!(["file:f02.ts", 3]),
            json!(["file:f01.ts", 2]),
            json!(["file:f00.ts", 1]),
        ]
    );
    // fn00 -> Hub.run is the one reference that enters the view, and f00.ts is folded on that side too
    let inn = by_id(&g["ghosts"], "ghost:more:in").unwrap();
    assert_match(
        inn,
        &json!({ "label": "+1 more", "count": 1, "direction": "in" }),
    );
    assert_eq!(field(&inn["targets"], "target"), ["file:f00.ts"]);
}

#[test]
fn top_stubs_to_the_overflow_ghost_are_aggregated_per_inside_node_and_direction() {
    let g = plain();
    let folded: Vec<Value> = filter(&g["stubs"], |s| starts(&s["ghost"], "more:"))
        .iter()
        .map(|s| s["id"].clone())
        .collect();
    assert_eq!(
        folded,
        [
            format!("stub:in:{RUN}->ghost:more:in"),
            format!("stub:out:{MAIN}->ghost:more:out"),
        ]
    );
    let out = find(&g["stubs"], "ghost", "more:out").unwrap();
    assert_match(
        out,
        &json!({ "direction": "out", "inside": MAIN, "ghostLabel": "+5 more", "count": 15 }),
    );
    assert_eq!(len(&out["targets"]), 5);
    // every stub leads to a ghost that is drawn
    let drawn = field(&g["ghosts"], "key");
    assert!(field(&g["stubs"], "ghost")
        .iter()
        .all(|ghost| drawn.contains(ghost)));
}

#[test]
fn top_has_no_overflow_ghost_when_everything_fits() {
    let g = derive(
        json!({ "stubs": { "mode": "top", "max": FILES + 1 } }),
        none(),
    );
    assert!(!some(&g["ghosts"], |x| x["kind"] == "more"));
    // f00 is one ghost with both a stub that leaves the view and one that enters it
    let f00 = find(&g["ghosts"], "key", "file:f00.ts").unwrap();
    assert_match(f00, &json!({ "direction": "both", "count": 2 }));
    assert_eq!(len(&g["ghosts"]), FILES as usize + 1);
}

#[test]
fn top_max_is_configurable_0_folds_everything_and_a_bad_value_means_the_default() {
    let three = derive(json!({ "stubs": { "max": 3 } }), none());
    assert_eq!(
        ids(&three["ghosts"]),
        [
            "ghost:file:f09.ts",
            "ghost:file:f10.ts",
            "ghost:file:f11.ts",
            "ghost:more:in",
            "ghost:more:out",
        ]
    );
    // the rest of hub.ts (10 references) was folded, with the ten symbols it stands for
    let out = find(&three["ghosts"], "key", "more:out").unwrap();
    assert_eq!(out["label"], format!("+{} more", 10 + 9));
    assert_eq!(
        filter(&out["targets"], |t| starts(&t["target"], "sym:hub.ts#")).len(),
        10
    );
    let zero = derive(json!({ "stubs": { "max": 0 } }), none());
    assert_eq!(ids(&zero["ghosts"]), ["ghost:more:in", "ghost:more:out"]);
    assert_eq!(
        len(&find(&zero["ghosts"], "key", "more:out").unwrap()["targets"]),
        FILES as usize + 10
    );
    let default = plain();
    assert_eq!(
        ids(&derive(json!({ "stubs": { "max": -2 } }), none())["ghosts"]),
        ids(&default["ghosts"])
    );
    assert_eq!(
        ids(&derive(json!({ "stubs": { "max": "many" } }), none())["ghosts"]),
        ids(&default["ghosts"])
    );
}

#[test]
fn top_breaks_ties_by_key_and_does_not_depend_on_the_order_of_the_references() {
    // f09 and the rest of hub.ts both count 10: the key decides (file:f09.ts before rest:file:hub.ts)
    let keys = |max: i64| -> Vec<Value> {
        let g = derive(json!({ "stubs": { "max": max } }), none());
        filter(&g["ghosts"], |x| x["kind"] != "more")
            .iter()
            .map(|x| x["key"].clone())
            .collect()
    };
    assert_eq!(keys(3), ["file:f09.ts", "file:f10.ts", "file:f11.ts"]);
    assert_eq!(
        keys(4),
        [
            "file:f09.ts",
            "file:f10.ts",
            "file:f11.ts",
            "rest:file:hub.ts"
        ]
    );
    assert_eq!(keys(2), ["file:f10.ts", "file:f11.ts"]);
    let world = crowded(vec![]);
    let reversed = make_world(WorldDecl {
        commit: None,
        files: world
            .index
            .files
            .iter()
            .map(|f| file(&f.path).text(&world.texts[&f.path]))
            .collect(),
        symbols: world
            .index
            .symbols
            .iter()
            .map(|s| sym(&s.id, s.range.start_line, s.range.end_line).kind(s.kind))
            .collect(),
        refs: world
            .index
            .refs
            .iter()
            .rev()
            .map(|r| reference(&r.from, &r.to, r.site.start_line).kind(r.kind))
            .collect(),
    });
    assert_eq!(derive_in(&reversed, none(), none(), &[MAIN, RUN]), plain());
}

#[test]
fn top_mode_all_draws_every_ghost_mode_none_no_stubs_and_no_ghosts_edges_are_still_drawn() {
    let all = derive(json!({ "stubs": { "mode": "all" } }), none());
    assert!(!some(&all["ghosts"], |x| x["kind"] == "more"));
    assert_eq!(len(&all["ghosts"]), 10 + FILES as usize);
    let no_stubs = derive(json!({ "stubs": { "mode": "none" } }), none());
    assert_eq!(no_stubs["stubs"], json!([]));
    assert_eq!(no_stubs["ghosts"], json!([]));
    assert_eq!(len(&no_stubs["nodes"]), 2);
    let both = derive_in(
        &crowded(vec![]),
        json!({ "stubs": { "mode": "none" } }),
        none(),
        &[RUN, MAIN, "file:f11.ts"],
    );
    assert!(ids(&both["edges"]).contains(&format!("edge:calls:{MAIN}->file:f11.ts").as_str()));
}

#[test]
fn top_an_unknown_mode_or_a_malformed_field_falls_back_to_the_default() {
    let default = plain();
    assert_eq!(
        ids(&derive(json!({ "stubs": { "mode": "loud" } }), none())["ghosts"]),
        ids(&default["ghosts"])
    );
    assert_eq!(
        ids(&derive(json!({ "stubs": 7 }), none())["ghosts"]),
        ids(&default["ghosts"])
    );
}

#[test]
fn top_stored_edges_leave_the_view_through_the_same_ghosts_and_count_towards_the_ranking() {
    let stored = || json!({ "edges": [edge_json("edge:wires", MAIN, "file:f00.ts", vec![], json!({ "kind": "emits" }))] });
    let g = derive(json!({ "stubs": { "max": 100 } }), stored());
    let f00 = find(&g["ghosts"], "key", "file:f00.ts").unwrap();
    // fn00 -> Hub.run enters the view; main -> fn00 and the stored edge leave it
    assert_match(
        f00,
        &json!({ "count": 1 + 1 + 1, "kinds": ["calls", "emits"], "direction": "both" }),
    );
    // folded into the overflow ghosts, its references split by direction
    let folded = derive(json!({ "stubs": { "max": 2 } }), stored());
    let target = |key: &str| {
        find(
            &find(&folded["ghosts"], "key", key).unwrap()["targets"],
            "target",
            "file:f00.ts",
        )
        .unwrap()
        .clone()
    };
    assert_match(
        &target("more:out"),
        &json!({ "count": 2, "kinds": ["calls", "emits"] }),
    );
    assert_match(
        &target("more:in"),
        &json!({ "count": 1, "kinds": ["calls"] }),
    );
}

// ─── stub policy: hidden ghosts and stubs ───────────────────────────────────────────────────────

#[test]
fn hidden_accepts_the_ids_of_folded_ghosts_and_of_their_stubs() {
    let without_rest = derive(json!({ "hidden": ["ghost:rest:file:hub.ts"] }), none());
    assert!(!some(&without_rest["ghosts"], |x| x["key"] == "rest:file:hub.ts"));
    assert!(!some(&without_rest["stubs"], |s| s["ghost"] == "rest:file:hub.ts"));
    // a hidden ghost frees its place: f04 now makes the top 8
    assert!(some(&without_rest["ghosts"], |x| x["id"] == "ghost:file:f04.ts"));
    assert_eq!(
        field(
            &find(&without_rest["ghosts"], "key", "more:out").unwrap()["targets"],
            "target"
        ),
        ["file:f03.ts", "file:f02.ts", "file:f01.ts", "file:f00.ts"]
    );

    let no_overflow = derive(
        json!({ "hidden": ["ghost:more:out", "ghost:more:in"] }),
        none(),
    );
    assert!(!some(&no_overflow["ghosts"], |x| x["kind"] == "more"));
    assert!(!some(&no_overflow["stubs"], |s| starts(
        &s["ghost"],
        "more:"
    )));
    assert_eq!(len(&no_overflow["ghosts"]), 8);

    let one_stub = derive(
        json!({ "hidden": [format!("stub:out:{MAIN}->ghost:more:out")] }),
        none(),
    );
    assert!(!some(&one_stub["stubs"], |s| s["ghost"] == "more:out"));
    assert!(!some(&one_stub["ghosts"], |x| x["key"] == "more:out"));
    assert!(some(&one_stub["ghosts"], |x| x["key"] == "more:in"));
}

#[test]
fn hidden_hiding_the_stub_of_a_ghost_hides_its_ghost_when_it_was_the_only_stub() {
    let g = derive(
        json!({ "hidden": [format!("stub:out:{MAIN}->ghost:file:f11.ts")] }),
        none(),
    );
    assert!(!some(&g["ghosts"], |x| x["key"] == "file:f11.ts"));
    assert!(!some(&g["stubs"], |s| s["ghost"] == "file:f11.ts"));
    let hidden_rest = derive(
        json!({ "hidden": [format!("stub:out:{RUN}->ghost:rest:file:hub.ts")] }),
        none(),
    );
    assert!(!some(&hidden_rest["ghosts"], |x| x["key"] == "rest:file:hub.ts"));
}

#[test]
fn hidden_symbol_targets_leave_the_rest_ghost_whichever_way_they_are_named() {
    for hidden in [
        "sym:hub.ts#Hub.m3".to_string(),
        "ghost:sym:hub.ts#Hub.m3".to_string(), // what earlier views hid, when every symbol had its own ghost
        format!("stub:out:{RUN}->ghost:sym:hub.ts#Hub.m3"),
    ] {
        let g = derive(json!({ "hidden": [hidden] }), none());
        let rest = find(&g["ghosts"], "key", "rest:file:hub.ts").unwrap();
        assert_eq!(rest["count"], 9, "{hidden}");
        assert!(!field(&rest["targets"], "target").contains(&json!("sym:hub.ts#Hub.m3")));
    }
}

#[test]
fn hidden_hiding_the_file_hides_its_rest_ghost_hiding_an_inside_node_its_stubs() {
    let g = derive(json!({ "hidden": ["file:hub.ts"] }), none());
    assert!(!some(&g["ghosts"], |x| x["key"] == "rest:file:hub.ts"));
    let g = derive(json!({ "hidden": [RUN] }), none());
    assert!(!some(&g["stubs"], |s| s["inside"] == RUN));
    assert!(!some(&g["ghosts"], |x| x["key"] == "rest:file:hub.ts"));
}

#[test]
fn hidden_ids_that_match_nothing_change_nothing() {
    assert_eq!(
        derive(
            json!({ "hidden": ["ghost:rest:file:nope.ts", "ghost:more:sideways", "stub:in:x->ghost:y"] }),
            none()
        ),
        plain()
    );
}

// ─── stub policy: expanding ─────────────────────────────────────────────────────────────────────

#[test]
fn expanding_expand_stub_adds_a_plain_ghosts_element_and_does_nothing_for_a_folded_ghost() {
    let view = view_json("view:v", &[RUN, MAIN], none());
    let g = plain();
    let plain_stub = find(&g["stubs"], "ghost", "file:f11.ts").unwrap();
    assert_eq!(
        expand_stub(&view, plain_stub["ghost"].as_str().unwrap())["include"],
        json!([RUN, MAIN, "file:f11.ts"])
    );
    for key in ["rest:file:hub.ts", "more:out", "more:in"] {
        let folded = find(&g["stubs"], "ghost", key).unwrap();
        let ghost = folded["ghost"].as_str().unwrap();
        assert!(
            matches!(expand_stub(&view, ghost), Cow::Borrowed(_)),
            "{key}"
        );
        assert!(matches!(expand_stub(&view, key), Cow::Borrowed(_)), "{key}");
    }
}

#[test]
fn expanding_adding_one_target_of_a_folded_ghost_expands_the_view_by_that_element_and_the_ghost_re_folds(
) {
    let world = crowded(vec![]);
    let view = view_json("view:v", &[RUN, MAIN], none());
    let g = plain();
    let rest = find(&g["ghosts"], "key", "rest:file:hub.ts").unwrap();
    let pick = rest["targets"][3]["target"].as_str().unwrap();
    let next = expand_stub(&view, pick);
    assert_eq!(next["include"], json!([RUN, MAIN, pick]));
    let explainer = explainer_with(json!({ "views": [next.as_ref()] }));
    let after = graph_of(
        &next,
        &ExplainerModel::new(&explainer, &world.model),
        &Default::default(),
    );
    let rest_after = find(&after["ghosts"], "key", "rest:file:hub.ts").unwrap();
    assert_eq!(rest_after["count"], 9);
    assert!(!field(&rest_after["targets"], "target").contains(&json!(pick)));
    // the picked symbol is a box now, and Hub.run's calls to it an ordinary edge
    assert!(ids(&after["edges"]).contains(&format!("edge:calls:{RUN}->{pick}").as_str()));
    // an overflow target works the same way
    let out = find(&g["ghosts"], "key", "more:out").unwrap();
    let more = expand_stub(&view, out["targets"][0]["target"].as_str().unwrap());
    assert!(more["include"]
        .as_array()
        .unwrap()
        .contains(&json!("file:f04.ts")));
}

#[test]
fn expanding_drilling_into_the_file_that_a_rest_ghost_stands_for_makes_it_a_container_of_what_is_shown(
) {
    let world = crowded(vec![]);
    let empty = explainer_with(none());
    let start = view_json("view:v", &[RUN, MAIN], none());
    let view = drill_in(
        &start,
        "file:hub.ts",
        &ExplainerModel::new(&empty, &world.model),
    );
    let explainer = explainer_with(json!({ "views": [view.as_ref()] }));
    let g = graph_of(
        &view,
        &ExplainerModel::new(&explainer, &world.model),
        &Default::default(),
    );
    assert!(!some(&g["ghosts"], |x| x["key"] == "rest:file:hub.ts"));
    assert_match(
        by_id(&g["nodes"], "file:hub.ts").unwrap(),
        &json!({ "container": true }),
    );
}

// ─── stub policy: an end that is one's own container ────────────────────────────────────────────

#[test]
fn own_container_drops_a_stub_whose_outside_end_holds_the_inside_node() {
    // a stored edge from a shown symbol to its own file, and one to its own directory
    let own = make_world(WorldDecl {
        files: vec![file("pkg/a.ts").lines(20), file("pkg/b.ts").lines(20)],
        symbols: vec![
            sym("pkg/a.ts#f", 1, 5).kind(SymbolKind::Function),
            sym("pkg/b.ts#g", 1, 5).kind(SymbolKind::Function),
        ],
        ..Default::default()
    });
    let stored = || {
        json!({ "edges": [
            edge_json("edge:own-file", "sym:pkg/a.ts#f", "file:pkg/a.ts", vec![], none()),
            edge_json("edge:own-dir", "sym:pkg/a.ts#f", "dir:pkg", vec![], none()),
            edge_json("edge:sibling", "sym:pkg/a.ts#f", "file:pkg/b.ts", vec![], none()),
        ] })
    };
    let g = derive_in(
        &own,
        json!({ "stubs": { "mode": "all" } }),
        stored(),
        &["sym:pkg/a.ts#f"],
    );
    assert_eq!(field(&g["stubs"], "ghost"), ["file:pkg/b.ts"]);
    let g = derive_in(&own, none(), stored(), &["sym:pkg/a.ts#f"]);
    assert_eq!(field(&g["stubs"], "ghost"), ["file:pkg/b.ts"]);
}

#[test]
fn own_container_an_included_group_whose_member_is_the_outside_ends_file_is_not_a_stub_either() {
    let own = make_world(WorldDecl {
        files: vec![file("pkg/a.ts").lines(20)],
        symbols: vec![sym("pkg/a.ts#f", 1, 5).kind(SymbolKind::Function)],
        ..Default::default()
    });
    let g = derive_in(
        &own,
        none(),
        json!({
            "nodes": [group_json("grp:g", &["file:pkg/a.ts"], none())],
            "edges": [edge_json("edge:x", "file:pkg/a.ts", "grp:g", vec![], none())],
        }),
        &["file:pkg/a.ts"],
    );
    assert_eq!(g["stubs"], json!([]));
    assert_eq!(g["edges"], json!([]));
}

// ─── stored edges that end on a group ───────────────────────────────────────────────────────────

/// The group holds two files; the others are outside it.
const MEMBERS: [&str; 2] = ["file:src/runner.ts", "file:src/queue.ts"];

fn crowded_jobrunner() -> World {
    make_world(WorldDecl {
        files: vec![
            file("src/runner.ts").lines(50),
            file("src/queue.ts").lines(50),
            file("src/worker.ts").lines(50),
            file("src/other.ts").lines(50),
        ],
        symbols: vec![
            sym("src/runner.ts#Runner", 1, 40).kind(SymbolKind::Class),
            sym("src/runner.ts#Runner.go", 5, 20),
            sym("src/queue.ts#Queue", 1, 40).kind(SymbolKind::Class),
            sym("src/worker.ts#Worker", 1, 40).kind(SymbolKind::Class),
            sym("src/worker.ts#Worker.run", 5, 20),
            sym("src/other.ts#Other", 1, 40).kind(SymbolKind::Class),
        ],
        ..Default::default()
    })
}

fn core_group() -> Value {
    group_json("grp:app-core", &MEMBERS, none())
}

/// The explainer parts of these tests: the group, and one stored edge.
fn on_group(edge: Value) -> Value {
    json!({ "nodes": [core_group()], "edges": [edge] })
}

fn to_group() -> Value {
    edge_json(
        "edge:x",
        "sym:src/worker.ts#Worker.run",
        "grp:app-core",
        vec![],
        none(),
    )
}

#[test]
fn on_a_group_is_drawn_from_the_box_that_shows_its_start_to_the_group_box_when_only_the_group_is_shown(
) {
    let w = crowded_jobrunner();
    let g = derive_in(
        &w,
        none(),
        on_group(to_group()),
        &["grp:app-core", "file:src/worker.ts"],
    );
    assert_match(
        &g["edges"],
        &json!([{
            "id": "edge:x",
            "from": "file:src/worker.ts", // Worker.run lifts to the file that is shown
            "to": "grp:app-core",
            "stored": true,
            "resolution": "llm",
        }]),
    );
    assert_eq!(g["stubs"], json!([]));
    // the same when the start is a symbol that is shown itself
    let by_symbol = derive_in(
        &w,
        none(),
        on_group(to_group()),
        &["grp:app-core", "sym:src/worker.ts#Worker.run"],
    );
    assert_match(
        &by_symbol["edges"],
        &json!([{ "id": "edge:x", "from": "sym:src/worker.ts#Worker.run", "to": "grp:app-core" }]),
    );
}

#[test]
fn on_a_group_lands_on_the_group_box_not_on_a_member_when_the_group_is_open_around_its_members() {
    let w = crowded_jobrunner();
    let g = derive_in(
        &w,
        none(),
        on_group(to_group()),
        &["grp:app-core", MEMBERS[0], MEMBERS[1], "file:src/worker.ts"],
    );
    assert_match(
        by_id(&g["nodes"], "file:src/runner.ts").unwrap(),
        &json!({ "parent": "grp:app-core" }),
    );
    let drawn = by_id(&g["edges"], "edge:x").unwrap();
    assert_match(
        drawn,
        &json!({ "from": "file:src/worker.ts", "to": "grp:app-core" }),
    );
}

#[test]
fn on_a_group_starts_at_a_member_and_ends_on_the_group_no_arrow_when_the_group_is_a_box_none_to_its_own_container_when_open(
) {
    let w = crowded_jobrunner();
    let from_member = || {
        edge_json(
            "edge:y",
            "file:src/runner.ts",
            "grp:app-core",
            vec![],
            none(),
        )
    };
    let closed = derive_in(&w, none(), on_group(from_member()), &["grp:app-core"]);
    assert_eq!(closed["edges"], json!([]));
    let open = derive_in(
        &w,
        none(),
        on_group(from_member()),
        &["grp:app-core", MEMBERS[0], MEMBERS[1]],
    );
    assert_eq!(open["edges"], json!([]));
    assert_eq!(open["stubs"], json!([]));
}

#[test]
fn on_a_group_an_edge_to_a_group_that_is_not_shown_leaves_the_view_through_a_ghost_for_the_group() {
    let w = crowded_jobrunner();
    let g = derive_in(
        &w,
        none(),
        on_group(to_group()),
        &["file:src/worker.ts", "file:src/other.ts"],
    );
    assert_match(
        &g["stubs"],
        &json!([{
            "id": "stub:out:file:src/worker.ts->ghost:grp:app-core",
            "ghost": "grp:app-core",
            "ghostLabel": "app-core",
            "kinds": ["emits"],
        }]),
    );
    assert_match(
        &g["ghosts"],
        &json!([{ "id": "ghost:grp:app-core", "kind": "target", "target": "grp:app-core", "label": "app-core" }]),
    );
    // adding the group turns the stub into the edge
    let start = view_json("view:v", &["file:src/worker.ts"], none());
    let next = expand_stub(&start, "grp:app-core");
    let include: Vec<&str> = next["include"]
        .as_array()
        .unwrap()
        .iter()
        .map(|id| id.as_str().unwrap())
        .collect();
    let after = derive_in(&w, none(), on_group(to_group()), &include);
    let drawn: Vec<Value> = after["edges"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| json!([e["id"], e["from"], e["to"]]))
        .collect();
    assert_eq!(
        drawn,
        [json!(["edge:x", "file:src/worker.ts", "grp:app-core"])]
    );
}

#[test]
fn on_a_group_is_drawn_from_a_group_too_nested_groups_lift_to_the_box_that_is_shown() {
    let w = crowded_jobrunner();
    let outer = group_json("grp:outer", &["grp:app-core", "file:src/other.ts"], none());
    let from_group = edge_json(
        "edge:z",
        "grp:app-core",
        "file:src/worker.ts",
        vec![],
        none(),
    );
    let g = derive_in(
        &w,
        none(),
        json!({ "nodes": [core_group(), outer], "edges": [from_group] }),
        &["grp:outer", "file:src/worker.ts"],
    );
    let drawn: Vec<Value> = g["edges"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| json!([e["id"], e["from"], e["to"]]))
        .collect();
    assert_eq!(
        drawn,
        [json!(["edge:z", "grp:outer", "file:src/worker.ts"])]
    );
}

// ─── edges to a box's own container ─────────────────────────────────────────────────────────────

const INCLUDE: [&str; 4] = ["file:hub.ts", "sym:hub.ts#Hub", RUN, MAIN];

#[test]
fn to_its_container_draws_none_from_a_shown_child_to_the_box_it_is_drawn_in() {
    // Hub.run calls ten methods that are not shown: they lift to Hub, the box Hub.run is drawn in
    let g = derive_in(&crowded(vec![]), none(), none(), &INCLUDE);
    assert_match(
        by_id(&g["nodes"], RUN).unwrap(),
        &json!({ "parent": "sym:hub.ts#Hub" }),
    );
    assert!(!some(&g["edges"], |e| e["from"] == RUN || e["to"] == RUN));
    let parent =
        |id: &Value| -> Option<Value> { by_id(&g["nodes"], id.as_str()?)?.get("parent").cloned() };
    for edge in g["edges"].as_array().unwrap() {
        let mut cur = parent(&edge["from"]);
        while let Some(at) = cur {
            assert_ne!(at, edge["to"], "{}", edge["id"]);
            cur = parent(&at);
        }
    }
}

#[test]
fn to_its_container_keeps_the_arrows_between_siblings_and_between_boxes_in_different_containers() {
    let with_m1 = crowded(vec![reference("hub.ts#Hub.m1", "hub.ts#Hub.run", 25)]);
    let mut include = INCLUDE.to_vec();
    include.push("sym:hub.ts#Hub.m1");
    let g = derive_in(&with_m1, none(), none(), &include);
    assert!(ids(&g["edges"]).contains(&format!("edge:calls:sym:hub.ts#Hub.m1->{RUN}").as_str()));
    // app.ts#main is drawn at the top: its call into Hub-level code crosses containers
    let across = crowded(vec![reference("app.ts#main", "hub.ts#Hub.run", 9)]);
    let g = derive_in(&across, none(), none(), &INCLUDE);
    assert!(ids(&g["edges"]).contains(&format!("edge:calls:{MAIN}->{RUN}").as_str()));
}

#[test]
fn to_its_container_applies_to_stored_edges_as_well_none_from_a_container_to_its_child() {
    let stored = edge_json("edge:own", "file:hub.ts", RUN, vec![], none());
    let g = derive_in(
        &crowded(vec![]),
        none(),
        json!({ "edges": [stored] }),
        &INCLUDE,
    );
    assert!(!ids(&g["edges"]).contains(&"edge:own"));
    assert!(!some(&g["stubs"], |s| s["inside"] == "file:hub.ts"));
}

#[test]
fn to_its_container_has_no_stub_for_the_same_file_siblings_of_a_shown_container_either_they_are_represented_by_it(
) {
    let g = derive_in(&crowded(vec![]), none(), none(), &INCLUDE);
    assert!(!some(&g["stubs"], |s| starts(
        &s["ghost"],
        "rest:file:hub.ts"
    )));
}
