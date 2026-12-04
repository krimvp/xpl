//! Port of `packages/cli/test/draft-class.test.ts`. `xpl draft class <guide> <type>`: the type hierarchy around one
//! class or interface, from the index. The types it extends or implements (all the way up), the types that extend
//! or implement it (two levels down), on one map of `extends` and `implements` arrows, each box with a summary to
//! write, and a short tour.
//!
//! `index`, `new`, `apply` and `lint` are not ported yet: they run in the TypeScript CLI.

mod common;
mod draft_common;

use common::{index_dir, make_temp_dir_named, write_file, xpl, xpl_json, xpl_ts};
use draft_common::*;
use serde_json::{json, Value};

fn shapes() -> String {
    let dir = make_temp_dir_named("xpl-class-");
    write_file(&dir, "package.json", "{ \"name\": \"shapes\" }\n");
    write_file(
        &dir,
        "src/shape.ts",
        "export interface Shape {\n  area(): number;\n}\n",
    );
    write_file(
        &dir,
        "src/base.ts",
        "import { Shape } from \"./shape\";\n\nexport abstract class Base implements Shape {\n  area(): number {\n    return 0;\n  }\n}\n",
    );
    write_file(
        &dir,
        "src/circle.ts",
        "import { Base } from \"./base\";\n\nexport class Circle extends Base {}\n",
    );
    write_file(
        &dir,
        "src/square.ts",
        "import { Base } from \"./base\";\n\nexport class Square extends Base {}\n",
    );
    write_file(
        &dir,
        "src/fancy.ts",
        "import { Circle } from \"./circle\";\n\nexport class FancyCircle extends Circle {}\n",
    );
    dir
}

#[test]
fn maps_what_a_type_extends_and_implements_and_what_extends_it_and_applies_as_it_is() {
    let dir = shapes();
    index_dir(&dir);
    ts_ok(&dir, &["new", "shapes"]);
    let out = out_file("xpl-class-out-");
    let r = xpl(
        &dir,
        &[
            "draft",
            "class",
            "shapes",
            "sym:src/base.ts#Base",
            "-o",
            &out,
        ],
    );
    assert_eq!(r.code, 0, "{}{}", r.err, r.out);
    let patch = read_patch(&out);

    let view = &patch["views"][0];
    assert_eq!(
        json!([
            view["id"],
            view["include"],
            view["edgeKinds"],
            view["stubs"]
        ]),
        json!([
            "view:base-types",
            [
                "sym:src/shape.ts#Shape",
                "sym:src/base.ts#Base",
                "sym:src/circle.ts#Circle",
                "sym:src/square.ts#Square",
                "sym:src/fancy.ts#FancyCircle",
            ],
            ["extends", "implements"],
            { "mode": "none" },
        ])
    );
    assert_eq!(
        node(&patch, "sym:src/base.ts#Base")["summary"],
        "TODO: one plain sentence: what this type is for (abstract class; implements `Shape`; extended by `Circle` and `Square`; methods: `area`)."
    );
    let focus: Vec<&Value> = tour_steps(&patch).iter().map(|s| &s["focus"]).collect();
    assert_eq!(
        json!(focus),
        json!([
            ["sym:src/base.ts#Base"],
            ["sym:src/shape.ts#Shape"],
            ["sym:src/circle.ts#Circle"],
            ["sym:src/square.ts#Square"],
            [],
        ])
    );
    assert_eq!(
        tour_steps(&patch).last().expect("a step")["note"],
        "### Where to go next\n\nTODO: which type to use when, and what to read next, one short sentence each."
    );
    assert!(r.out.contains("a tour of 5 steps"));

    let applied = xpl_ts(&dir, &["apply", "shapes", &out]);
    assert_eq!(applied.code, 0, "{}", applied.out);
    let lint = xpl_ts_json(&dir, &["lint", "shapes"]);
    let rules: Vec<&String> = lint.json["counts"]
        .as_object()
        .expect("counts")
        .keys()
        .collect();
    assert_eq!(rules, ["todo-left"]);
}

#[test]
fn names_each_method_once_without_constructors() {
    let dir = repo_with(
        "xpl-class-java-",
        &[
            (
                "src/Handler.java",
                "interface Handler {\n  void handle(String job);\n}\n",
            ),
            (
                "src/Base.java",
                "abstract class Base implements Handler {\n  Base() {}\n  String name() { return \"a\"; }\n  String name(int n) { return \"b\"; }\n  public void handle(String job) {}\n}\n",
            ),
        ],
        "h",
    );
    let draft = xpl_json(&dir, &["draft", "class", "h", "sym:src/Base.java#Base"]);
    assert_eq!(
        node(&draft.json["patch"], "sym:src/Base.java#Base")["summary"],
        "TODO: one plain sentence: what this type is for (abstract class; implements `Handler`; methods: `name` and `handle`)."
    );
}

#[test]
fn on_go_says_embeds_for_an_embedded_type_and_leaves_test_types_off_the_map_with_a_note() {
    let dir = repo_with(
        "xpl-class-go-",
        &[
            ("go.mod", "module example.com/jobs\n\ngo 1.22\n"),
            (
                "queue/queue.go",
                "package queue\n\ntype Queue struct{}\n\nfunc (q *Queue) Pop() int { return 0 }\n",
            ),
            (
                "runner/runner.go",
                "package runner\n\nimport \"example.com/jobs/queue\"\n\ntype JobQueue interface {\n\tPop() int\n}\n\ntype Logged struct {\n\t*queue.Queue\n}\n",
            ),
            (
                "runner/runner_test.go",
                "package runner\n\nimport \"example.com/jobs/queue\"\n\ntype recording struct {\n\t*queue.Queue\n}\n",
            ),
        ],
        "jobs",
    );
    let draft = xpl_json(
        &dir,
        &["draft", "class", "jobs", "sym:queue/queue.go#Queue"],
    );
    let patch = &draft.json["patch"];
    assert_eq!(
        patch["views"][0]["include"],
        json!([
            "sym:runner/runner.go#JobQueue",
            "sym:queue/queue.go#Queue",
            "sym:runner/runner.go#Logged",
        ])
    );
    let summaries: Vec<&Value> = list(&patch["nodes"])
        .iter()
        .map(|n| &n["summary"])
        .collect();
    assert_eq!(
        json!(summaries),
        json!([
            "TODO: one plain sentence: what this type is for (interface; implemented by `Queue` and `Logged`; methods: `Pop`).",
            "TODO: one plain sentence: what this type is for (struct; implements `JobQueue`; embedded by `Logged`; methods: `Pop`).",
            "TODO: one plain sentence: what this type is for (struct; embeds `Queue`; implements `JobQueue`).",
        ])
    );
    assert!(notes_of(&draft.json)
        .contains(&"left off the map: `recording` (a type in a test file)".to_string()));
}

#[test]
fn refuses_an_entry_that_is_not_a_class_or_an_interface() {
    let dir = shapes();
    index_dir(&dir);
    ts_ok(&dir, &["new", "shapes"]);
    let r = xpl(
        &dir,
        &["draft", "class", "shapes", "sym:src/base.ts#Base.area"],
    );
    assert_eq!(r.code, 1);
    assert!(r.err.contains(
        "the entry must be a class or an interface, not sym:src/base.ts#Base.area (a method)"
    ));
}
