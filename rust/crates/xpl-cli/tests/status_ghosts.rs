//! Port of `packages/cli/test/status-ghosts.test.ts`. `xpl status`: where a graph view stops (ghosts and stubs,
//! what a folded ghost stands for, a warning for a crowded view) and the tours of the explainer (steps that
//! point at something that is gone).

mod common;

use std::sync::LazyLock;

use common::{
    clone_dir, index_dir, indexed_copy, invoke, is_match, make_temp_dir_named, patch_path,
    read_json, write_file, xpl, xpl_json, Invocation, InvokeOptions,
};
use serde_json::{json, Value};

const EXPLAINER: &str = ".explainer/crowd.explainer.json";
const LEAVES: usize = 14;

fn pad(n: usize) -> String {
    format!("{n:02}")
}

/// A tiny repo: `src/main.ts#run` calls a function in each of 14 leaf files, `leaf07.ts` seven times (so the
/// ranking has something to rank), and `src/hub.ts` has two methods, `a` calling `b`.
fn crowded_repo() -> String {
    let dir = make_temp_dir_named("xpl-cli-crowd-");
    for i in 0..LEAVES {
        write_file(
            &dir,
            &format!("src/leaf{}.ts", pad(i)),
            &format!(
                "export function leaf{}(): number {{\n  return {i};\n}}\n",
                pad(i)
            ),
        );
    }
    write_file(
        &dir,
        "src/hub.ts",
        "export class Hub {\n  a(): number {\n    return this.b();\n  }\n  b(): number {\n    return 1;\n  }\n}\n",
    );
    let imports: Vec<String> = (0..LEAVES)
        .map(|i| format!("import {{ leaf{0} }} from \"./leaf{0}\";", pad(i)))
        .collect();
    let mut calls: Vec<String> = (0..LEAVES)
        .map(|i| format!("  leaf{}();", pad(i)))
        .collect();
    calls.extend((0..6).map(|_| "  leaf07();".to_string()));
    write_file(
        &dir,
        "src/main.ts",
        &format!(
            "{}\nimport {{ Hub }} from \"./hub\";\n\nexport function run(): void {{\n{}\n  new Hub().a();\n}}\n",
            imports.join("\n"),
            calls.join("\n")
        ),
    );
    write_file(
        &dir,
        "package.json",
        "{ \"name\": \"crowd\", \"version\": \"0.0.0\" }\n",
    );
    dir
}

fn ok(dir: &str, argv: &[&str]) -> Invocation {
    let result = xpl(dir, argv);
    assert_eq!(result.code, 0, "{}{}", result.out, result.err);
    result
}

fn apply(dir: &str, guide: &str, patch: &Value) -> Invocation {
    invoke(
        &["apply", guide, "-"],
        InvokeOptions {
            cwd: Some(dir.to_string()),
            stdin: Some(patch.to_string()),
            ..InvokeOptions::default()
        },
    )
}

fn find<'a>(list: &'a Value, id: &str) -> &'a Value {
    list.as_array()
        .unwrap()
        .iter()
        .find(|item| item["id"] == id)
        .unwrap_or_else(|| panic!("no {id} in {list}"))
}

fn write_json(dir: &str, path: &str, value: &Value) {
    write_file(dir, path, &serde_json::to_string_pretty(value).unwrap());
}

/// Puts `fields` on the graph view of the crowded explainer (a hand edit: `apply` does not know them). A `null`
/// field is TypeScript's `undefined`: it goes away.
fn edit_view(dir: &str, fields: Value) {
    let mut explainer = read_json(dir, EXPLAINER);
    let view = explainer["views"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|v| v["id"] == "view:crowd")
        .unwrap()
        .as_object_mut()
        .unwrap();
    for (key, value) in fields.as_object().unwrap() {
        if value.is_null() {
            view.shift_remove(key);
        } else {
            view.insert(key.clone(), value.clone());
        }
    }
    write_json(dir, EXPLAINER, &explainer);
}

static CROWD: LazyLock<String> = LazyLock::new(|| {
    let crowd = crowded_repo();
    index_dir(&crowd);
    ok(&crowd, &["new", "crowd", "--title", "Crowd"]);
    let applied = apply(
        &crowd,
        "crowd",
        &json!({
            "views": [{
                "id": "view:crowd",
                "type": "graph",
                "title": "Around run",
                "include": ["sym:src/main.ts#run", "sym:src/hub.ts#Hub.a"],
            }],
        }),
    );
    assert_eq!(applied.code, 0, "{}", applied.out);
    crowd
});

/// The job runner of the other status tests: two views (one graph, one sequence) and one tour.
static DEMO: LazyLock<String> = LazyLock::new(|| {
    let demo = clone_dir(&indexed_copy("ts-jobrunner"));
    ok(&demo, &["new", "demo", "--title", "Job runner"]);
    ok(&demo, &["apply", "demo", &patch_path()]);
    demo
});

fn outside_line(out: &str) -> String {
    out.split('\n')
        .find(|l| l.starts_with("  outside this map:"))
        .unwrap()
        .to_string()
}

// ─── xpl status: ghosts and stubs ───────────────────────────────────────────────────────────────

#[test]
fn says_how_many_ghosts_and_stubs_each_graph_view_draws_and_names_the_most_referenced() {
    let out = ok(&CROWD, &["status", "crowd"]).out;
    // 14 leaf files and the rest of hub.ts; the default policy keeps 8 and folds the others into one ghost
    assert!(out.contains("view:crowd (graph): Around run"));
    let line = outside_line(&out);
    assert!(is_match(
        &line,
        r"^  outside this map: 9 dashed boxes for \d+ arrows? \(stubs: top 8\), most referenced: "
    ));
    // by references, the most referenced first: leaf07 is called 7 times
    assert!(line.contains("most referenced: ghost:file:src/leaf07.ts ×7, "));
    assert!(line.contains("... +4 more (--json lists all, and the stub ids)"));
    assert!(!out.contains("warning: 9 ghosts"));
}

#[test]
fn json_lists_every_ghost_id_with_its_count_and_every_stub_id() {
    let json = xpl_json(&CROWD, &["status", "crowd"]).json;
    let view = find(&json["views"], "view:crowd");
    let ghosts = &view["ghosts"];
    assert_eq!(ghosts["mode"], "top");
    assert_eq!(ghosts["max"], 8);
    assert_eq!(ghosts["total"], 9);
    assert_eq!(ghosts["crowded"], false);
    let list = ghosts["list"].as_array().unwrap();
    assert_eq!(list.len(), 9);
    assert_eq!(
        list[0],
        json!({
            "id": "ghost:file:src/leaf07.ts",
            "kind": "target",
            "label": "leaf07.ts",
            "count": 7,
            "direction": "out",
            "targets": [{ "id": "file:src/leaf07.ts", "count": 7 }],
        })
    );
    // sorted by count, then id; the overflow ghost is in the list too
    let counts: Vec<i64> = list.iter().map(|g| g["count"].as_i64().unwrap()).collect();
    let mut sorted = counts.clone();
    sorted.sort_by(|a, b| b.cmp(a));
    assert_eq!(sorted, counts);
    assert!(list.iter().any(|g| g["id"] == "ghost:more:out"));
    let stub_ids = ghosts["stubIds"].as_array().unwrap();
    assert_eq!(ghosts["stubs"], stub_ids.len());
    assert!(stub_ids
        .iter()
        .all(|id| id.as_str().unwrap().starts_with("stub:")));
    assert!(stub_ids.contains(&json!(
        "stub:out:sym:src/main.ts#run->ghost:file:src/leaf07.ts"
    )));
    // a stub id goes into `hidden` as it is: the same numbers as `deriveGraph` gives
    assert_eq!(find(&ghosts["list"], "ghost:more:out")["label"], "+7 more");
}

#[test]
fn json_says_what_each_ghost_stands_for_its_targets_most_referenced_first_with_their_counts() {
    let json = xpl_json(&CROWD, &["status", "crowd"]).json;
    let list = find(&json["views"], "view:crowd")["ghosts"]["list"].clone();
    // "rest of hub.ts": the outside elements of a file the view shows in part (run constructs Hub, Hub.a calls b)
    let rest = find(&list, "ghost:rest:file:src/hub.ts");
    assert_eq!(rest["kind"], "rest");
    assert_eq!(rest["count"], 2);
    assert_eq!(
        rest["targets"],
        json!([
            { "id": "sym:src/hub.ts#Hub", "count": 1 },
            { "id": "sym:src/hub.ts#Hub.b", "count": 1 },
        ])
    );
    // "+7 more": every element it folds, not only the first few
    let more = find(&list, "ghost:more:out").clone();
    let targets: Vec<&str> = more["targets"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["id"].as_str().unwrap())
        .collect();
    let expected: Vec<String> = ["06", "08", "09", "10", "11", "12", "13"]
        .iter()
        .map(|n| format!("file:src/leaf{n}.ts"))
        .collect();
    assert_eq!(targets, expected);
    // a ghost that is an element itself stands for just that
    assert_eq!(
        find(&list, "ghost:file:src/leaf07.ts")["targets"],
        json!([{ "id": "file:src/leaf07.ts", "count": 7 }])
    );
    for g in list.as_array().unwrap() {
        let sum: i64 = g["targets"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["count"].as_i64().unwrap())
            .sum();
        assert_eq!(sum, g["count"].as_i64().unwrap(), "{}", g["id"]);
    }
    // a target is what `includeAdd` takes: adding one expands the view, and the ghost no longer stands for it
    let dir = clone_dir(&CROWD);
    let first = targets[0];
    let applied = apply(
        &dir,
        "crowd",
        &json!({ "views": [{ "id": "view:crowd", "type": "graph", "includeAdd": [first] }] }),
    );
    assert_eq!(applied.code, 0, "{}", applied.out);
    let after = xpl_json(&dir, &["status", "crowd"]).json["views"][0]["ghosts"]["list"].clone();
    let rest: Vec<Value> = find(&after, "ghost:more:out")["targets"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["id"].clone())
        .collect();
    assert_eq!(rest.len(), 6);
    assert!(!rest.contains(&json!(first)));
}

#[test]
fn names_up_to_3_targets_of_each_folded_ghost_in_the_text_and_none_for_a_ghost_that_is_an_element()
{
    let out = ok(&CROWD, &["status", "crowd"]).out;
    let lines: Vec<&str> = out.split('\n').collect();
    assert!(lines.contains(
        &"    ghost:more:out ×7 → file:src/leaf06.ts ×1, file:src/leaf08.ts ×1, file:src/leaf09.ts ×1, ... +4 more"
    ), "{out}");
    // three or fewer: all of them
    assert!(lines.contains(
        &"    ghost:rest:file:src/hub.ts ×2 → sym:src/hub.ts#Hub ×1, sym:src/hub.ts#Hub.b ×1"
    ));
    assert!(!out.contains("ghost:file:src/leaf07.ts ×7 →"));
    assert_eq!(out.matches(" → ").count(), 2);
    // stubs: all folds nothing
    let dir = clone_dir(&CROWD);
    edit_view(&dir, json!({ "stubs": { "mode": "all" } }));
    assert!(!ok(&dir, &["status", "crowd"]).out.contains(" → "));
}

#[test]
fn warns_when_a_view_draws_more_than_12_ghosts_and_says_how_to_fix_it() {
    let dir = clone_dir(&CROWD);
    edit_view(&dir, json!({ "stubs": { "mode": "all" } }));
    let out = ok(&dir, &["status", "crowd"]).out;
    assert!(is_match(
        &outside_line(&out),
        r"^  outside this map: 16 dashed boxes for \d+ arrows? \(stubs: all\), most referenced: "
    ));
    assert!(out.contains(
        "warning: 16 dashed boxes outside this map: this view stops in too many places to read (more than 12)"
    ));
    assert!(out.contains(r#"Set "stubs": {"mode": "top"}"#));
    assert!(out.contains(r#"put ghost ids in "hidden""#));
    let json = xpl_json(&dir, &["status", "crowd"]).json;
    let ghosts = &find(&json["views"], "view:crowd")["ghosts"];
    assert_eq!(ghosts["mode"], "all");
    assert_eq!(ghosts["total"], 16);
    assert_eq!(ghosts["crowded"], true);
    assert_eq!(ghosts["list"].as_array().unwrap().len(), 16);
    // too many even with a top that is not small
    edit_view(&dir, json!({ "stubs": { "mode": "top", "max": 14 } }));
    let big = ok(&dir, &["status", "crowd"]);
    assert!(big
        .out
        .contains(r#"Lower "stubs": {"max": 14} to 8 or fewer"#));
}

#[test]
fn hiding_what_the_status_names_makes_the_warning_go_away() {
    let dir = clone_dir(&CROWD);
    edit_view(&dir, json!({ "stubs": { "mode": "all" } }));
    let all = xpl_json(&dir, &["status", "crowd"]).json["views"][0]["ghosts"].clone();
    assert_eq!(all["total"], 16);
    assert_eq!(all["crowded"], true);
    // the ids in `list` are what `hidden` takes: four of them bring the view down to 12
    let hidden: Vec<Value> = all["list"].as_array().unwrap()[..4]
        .iter()
        .map(|g| g["id"].clone())
        .collect();
    edit_view(&dir, json!({ "hidden": hidden }));
    let after = xpl_json(&dir, &["status", "crowd"]).json["views"][0]["ghosts"].clone();
    assert_eq!(after["total"], 12);
    assert_eq!(after["crowded"], false);
    assert!(!ok(&dir, &["status", "crowd"])
        .out
        .contains("too many places to read"));
}

#[test]
fn stubs_none_draws_no_ghosts_and_a_view_that_stops_nowhere_says_so() {
    let dir = clone_dir(&CROWD);
    edit_view(&dir, json!({ "stubs": { "mode": "none" } }));
    let out = ok(&dir, &["status", "crowd"]).out;
    assert!(out.contains("  outside this map: none drawn (stubs: none)"));
    let json = xpl_json(&dir, &["status", "crowd"]).json;
    let ghosts = &find(&json["views"], "view:crowd")["ghosts"];
    assert_eq!(ghosts["mode"], "none");
    assert_eq!(ghosts["total"], 0);
    assert_eq!(ghosts["stubs"], 0);
    assert_eq!(ghosts["list"], json!([]));
    assert_eq!(ghosts["stubIds"], json!([]));
    // everything of the repo is in the view: nothing leaves it
    edit_view(&dir, json!({ "stubs": null, "include": ["dir:src"] }));
    let whole = ok(&dir, &["status", "crowd"]);
    assert!(whole
        .out
        .contains("  outside this map: none (nothing leaves the view)"));
}

#[test]
fn sequence_views_carry_no_ghosts() {
    let json = xpl_json(&DEMO, &["status", "demo"]).json;
    let views = json["views"].as_array().unwrap();
    let sequence = views.iter().find(|v| v["type"] == "sequence").unwrap();
    assert!(sequence.get("ghosts").is_none());
    let graph = find(&json["views"], "view:overview");
    assert_eq!(
        graph["ghosts"]["total"],
        graph["ghosts"]["list"].as_array().unwrap().len()
    );
    let out = ok(&DEMO, &["status", "demo"]).out;
    assert_eq!(
        out.split('\n')
            .filter(|l| l.starts_with("  outside this map: "))
            .count(),
        1
    );
}

// ─── xpl status --view: what one view draws ─────────────────────────────────────────────────────

#[test]
fn lists_a_graph_views_edges_kind_ends_references_stored_or_derived_and_what_its_hidden_takes_out()
{
    let dir = clone_dir(&CROWD);
    let before = xpl_json(&dir, &["status", "crowd", "--view", "view:crowd"]).json;
    assert_eq!(before["view"]["id"], "view:crowd");
    let drawn = before["view"]["edges"]["drawn"].as_array().unwrap().clone();
    assert_eq!(drawn.len(), 1);
    assert_eq!(drawn[0]["kind"], "calls");
    assert_eq!(drawn[0]["origin"], "derived");
    assert_eq!(drawn[0]["summary"], false);
    assert_eq!(drawn[0]["count"], 1);
    assert_eq!(before["view"]["edges"]["hidden"], json!([]));

    let first = drawn[0]["id"].as_str().unwrap().to_string();
    let mut explainer = read_json(&dir, EXPLAINER);
    explainer["views"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|v| v["id"] == "view:crowd")
        .unwrap()["hidden"] = json!([first, "edge:gone"]);
    write_json(&dir, EXPLAINER, &explainer);
    let after = xpl_json(&dir, &["status", "crowd", "--view", "view:crowd"]).json;
    assert!(!after["view"]["edges"]["drawn"]
        .as_array()
        .unwrap()
        .iter()
        .any(|e| e["id"] == first.as_str()));
    assert_eq!(
        after["view"]["edges"]["hidden"],
        json!([
            { "id": first, "edge": drawn[0] },
            { "id": "edge:gone", "is": "unknown" },
        ])
    );
    let out = ok(&dir, &["status", "crowd", "--view", "view:crowd"]).out;
    assert!(out.contains("view:crowd (graph): Around run"));
    assert!(is_match(
        &out,
        r"arrows drawn \(\d+: 0 stored, \d+ found in the code\), most references first:"
    ));
    assert!(
        out.contains(&format!("hidden (2):\n    {first}  calls  ")),
        "{out}"
    );
    assert!(out
        .contains("edge:gone  (matches nothing this view would draw now: remove it from hidden)"));
    // only that view
    assert!(!out.contains("tours ("));
}

#[test]
fn lists_a_sequence_views_messages_and_names_the_views_when_the_id_is_unknown() {
    let json = xpl_json(&DEMO, &["status", "demo"]).json;
    let sequence = json["views"]
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["type"] == "sequence")
        .unwrap()
        .clone();
    let out = ok(
        &DEMO,
        &["status", "demo", "--view", sequence["id"].as_str().unwrap()],
    )
    .out;
    assert!(out.contains(&format!("links ({}):", sequence["steps"]["total"])));
    let wrong = xpl(&DEMO, &["status", "demo", "--view", "view:nope"]);
    assert_eq!(wrong.code, 1);
    assert!(wrong.err.contains("no view view:nope"));
    assert!(wrong.err.contains("view:overview"));
}

// ─── xpl status: tours ──────────────────────────────────────────────────────────────────────────

const EDITED: &str = ".explainer/demo.explainer.json";

#[test]
fn lists_each_tour_with_its_step_count() {
    let out = ok(&DEMO, &["status", "demo"]).out;
    assert!(out.contains("tours (1):"));
    assert!(out.contains("  tour:intro (2 steps): every focus id resolves"));
    let json = xpl_json(&DEMO, &["status", "demo"]).json;
    assert_eq!(
        json["tours"],
        json!([{ "id": "tour:intro", "title": "Intro talk", "steps": 2, "unresolved": [] }])
    );
    // no tours, no section
    let bare = ok(&CROWD, &["status", "crowd"]);
    assert!(!bare.out.contains("tours ("));
    assert_eq!(
        xpl_json(&CROWD, &["status", "crowd"]).json["tours"],
        json!([])
    );
}

#[test]
fn names_the_steps_whose_focus_no_longer_resolves_and_the_ones_whose_view_is_gone() {
    let dir = clone_dir(&DEMO);
    let mut explainer = read_json(&dir, EDITED);
    {
        let tour = explainer["tours"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|t| t["id"] == "tour:intro")
            .unwrap();
        tour["steps"][0]["focus"] = json!([
            "grp:scheduling",
            "file:src/gone.ts",
            "sym:src/runner.ts#Runner.vanished"
        ]);
        tour["steps"][1]["view"] = json!("view:retired");
        tour["steps"].as_array_mut().unwrap().push(json!({
            "id": "t3",
            "view": "view:overview",
            "focus": ["concept:retry-policy"],
            "note": "fine",
        }));
    }
    write_json(&dir, EDITED, &explainer);
    let out = ok(&dir, &["status", "demo"]).out;
    assert!(out.contains(
        "  tour:intro (3 steps): 2 steps point at something that is gone: t1 (focus: file:src/gone.ts, sym:src/runner.ts#Runner.vanished), t2 (view view:retired is gone)"
    ), "{out}");
    let json = xpl_json(&dir, &["status", "demo"]).json;
    assert_eq!(
        json["tours"][0],
        json!({
            "id": "tour:intro",
            "title": "Intro talk",
            "steps": 3,
            "unresolved": [
                { "step": "t1", "focus": ["file:src/gone.ts", "sym:src/runner.ts#Runner.vanished"] },
                { "step": "t2", "focus": [], "missingView": "view:retired" },
            ],
        })
    );
    // one broken step reads in the singular
    explainer["tours"][0]["steps"][1]["view"] = json!("view:dispatch");
    write_json(&dir, EDITED, &explainer);
    let one = ok(&dir, &["status", "demo"]);
    assert!(one
        .out
        .contains("1 step points at something that is gone: t1 (focus: "));
}

#[test]
fn render_only_ids_in_a_step_do_not_resolve_either_stubs_and_ghosts_are_never_stored() {
    let dir = clone_dir(&DEMO);
    let mut explainer = read_json(&dir, EDITED);
    explainer["tours"][0]["steps"][0]["focus"] = json!(["ghost:file:src/bus.ts"]);
    write_json(&dir, EDITED, &explainer);
    let json = xpl_json(&dir, &["status", "demo"]).json;
    assert_eq!(
        json["tours"][0]["unresolved"],
        json!([{ "step": "t1", "focus": ["ghost:file:src/bus.ts"] }])
    );
}
