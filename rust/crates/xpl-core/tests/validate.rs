//! Port of `packages/core/test/validate.test.ts`, one test per `it`.
//!
//! The explainers are the JSON a file stores, changed in place as the TypeScript tests change them
//! (`ex.views[1].steps[0].id = ...` is `ex["views"][1]["steps"][0]["id"] = json!(...)`), and the issues are
//! compared as JSON. TypeScript's `validateExplainer(null)` is `validate_json`.

mod common;

use common::*;
use serde_json::{json, Value};
use xpl_core::{
    validate_explainer, validate_json, Explainer, TextCache, ValidateMode, ValidateOptions,
};

const DISPATCH: &str = "sym:src/runner.ts#Runner.dispatch";

mod f {
    pub const RUNNER: &str = "file:src/runner.ts";
    pub const QUEUE: &str = "file:src/queue.ts";
    pub const WORKER: &str = "file:src/worker.ts";
    pub const METRICS: &str = "file:src/metrics.ts";
}

/// TypeScript's `A`: stored anchors made against the job runner world.
struct Anchors {
    dispatch_def: Value,
    pop_call: Value,
    pop_def: Value,
    run_call: Value,
    run_def: Value,
    requeue_call: Value,
    requeue_def: Value,
    retry_block: Value,
    emit: Value,
    handler: Value,
    config: Value,
    test: Value,
}

fn a(w: &World, input: Value) -> Value {
    stored(&anchor(w, input))
}

fn anchors(w: &World) -> Anchors {
    let span = |from: i64, to: i64| json!({ "from": from, "to": to });
    Anchors {
        dispatch_def: a(
            w,
            json!({ "file": "src/runner.ts", "symbol": "Runner.dispatch", "role": "definition" }),
        ),
        pop_call: a(
            w,
            json!({ "file": "src/runner.ts", "symbol": "Runner.dispatch", "span": span(4, 4), "role": "call-site" }),
        ),
        pop_def: a(
            w,
            json!({ "file": "src/queue.ts", "symbol": "Queue.pop", "role": "definition" }),
        ),
        run_call: a(
            w,
            json!({ "file": "src/runner.ts", "symbol": "Runner.dispatch", "span": span(18, 19), "role": "call-site" }),
        ),
        run_def: a(
            w,
            json!({ "file": "src/worker.ts", "symbol": "Worker.run", "role": "definition" }),
        ),
        requeue_call: a(
            w,
            json!({ "file": "src/runner.ts", "symbol": "Runner.dispatch", "span": span(34, 36), "role": "call-site" }),
        ),
        requeue_def: a(
            w,
            json!({ "file": "src/queue.ts", "symbol": "Queue.requeue", "role": "definition" }),
        ),
        retry_block: a(
            w,
            json!({ "file": "src/runner.ts", "symbol": "Runner.dispatch", "span": span(30, 41), "role": "definition" }),
        ),
        emit: a(
            w,
            json!({ "file": "src/worker.ts", "symbol": "Worker.run", "span": span(21, 21), "role": "call-site" }),
        ),
        handler: a(
            w,
            json!({ "file": "src/metrics.ts", "symbol": "onJobCompleted", "role": "definition" }),
        ),
        config: a(
            w,
            json!({ "file": "config/default.yaml", "symbol": "retry", "role": "config" }),
        ),
        test: a(w, json!({ "file": "test/retry.test.ts", "role": "test" })),
    }
}

fn llm_json() -> Value {
    json!({ "origin": "llm", "commit": "c1" })
}

fn user_json() -> Value {
    json!({ "origin": "user" })
}

fn graph_json(id: &str, include: &[&str]) -> Value {
    json!({
        "id": id, "type": "graph", "title": id, "scope": { "root": "repo", "depth": 1 },
        "include": include, "provenance": llm_json(),
    })
}

fn edge_of(id: &str, from: &str, to: &str, anchors: Vec<Value>, over: Value) -> Value {
    let label = id.strip_prefix("edge:").unwrap_or(id);
    with_over(
        json!({
            "id": id, "from": from, "to": to, "kind": "emits", "label": label, "anchors": anchors,
            "provenance": llm_json(),
        }),
        over,
    )
}

fn group_of(id: &str, members: &[&str]) -> Value {
    json!({
        "id": id, "kind": "group", "parent": "repo", "label": id.strip_prefix("grp:").unwrap_or(id),
        "members": members, "anchors": [], "provenance": llm_json(),
    })
}

fn concept_of(id: &str) -> Value {
    json!({ "id": id, "label": id.strip_prefix("concept:").unwrap_or(id), "anchors": [], "provenance": llm_json() })
}

/// A valid explainer shaped like the handoff example.
fn baseline(w: &World) -> Value {
    let a = anchors(w);
    json!({
        "schema": "code-explainer@0",
        "title": "Test",
        "repo": { "name": "acme/jobrunner", "commit": "c1" },
        "index": { "path": ".explainer/index-c1.json", "commit": "c1" },
        "nodes": [
            with_over(group_of("grp:scheduling", &[f::RUNNER, f::QUEUE]), json!({ "summary": "Decides what runs next." })),
            {
                "id": DISPATCH,
                "kind": "symbol",
                "parent": "sym:src/runner.ts#Runner",
                "label": "Runner.dispatch",
                "summary": "The hot loop.",
                "anchors": [a.dispatch_def],
                "provenance": { "origin": "llm", "userFields": ["summary"], "commit": "c1" },
            },
        ],
        "edges": [edge_of(
            "edge:job-completed",
            f::WORKER,
            f::METRICS,
            vec![a.emit.clone(), a.handler.clone()],
            json!({ "label": "job.completed", "kind": "emits" }),
        )],
        "concepts": [{
            "id": "concept:retry-policy",
            "label": "retry-policy",
            "anchors": [a.retry_block, a.config, a.test],
            "provenance": user_json(),
            "related": [DISPATCH, f::QUEUE],
        }],
        "views": [
            graph_json("view:overview", &["grp:scheduling", f::WORKER, f::METRICS]),
            {
                "id": "view:dispatch",
                "type": "sequence",
                "title": "view:dispatch",
                "scope": {
                    "root": "repo",
                    "depth": 3,
                    "question": "How is a job dispatched?",
                    "entryPoints": ["src/runner.ts#Runner.dispatch"],
                },
                "participants": [DISPATCH, f::QUEUE, f::WORKER],
                "steps": [
                    { "id": "dispatch:1", "from": DISPATCH, "to": f::QUEUE, "label": "pop()", "kind": "call", "anchors": [a.pop_call, a.pop_def] },
                    { "id": "dispatch:2", "from": DISPATCH, "to": f::WORKER, "label": "run(job)", "kind": "call", "anchors": [a.run_call, a.run_def] },
                    { "id": "dispatch:3", "from": DISPATCH, "to": f::QUEUE, "label": "requeue(job, backoff)", "kind": "call", "anchors": [a.requeue_call.clone(), a.requeue_def] },
                ],
                "provenance": llm_json(),
                "frames": [{ "id": "frame:retry", "kind": "loop", "label": "until success", "fromStep": "dispatch:2", "toStep": "dispatch:3" }],
            },
        ],
        "tours": [{
            "id": "tour:intro",
            "title": "Intro",
            "steps": [
                { "id": "t1", "view": "view:overview", "focus": ["grp:scheduling"], "note": "Big picture." },
                {
                    "id": "t2",
                    "view": "view:dispatch",
                    "focus": ["dispatch:3", "concept:retry-policy"],
                    "editor": { "primary": "src/runner.ts" },
                    "code": [a.requeue_call],
                },
            ],
        }],
    })
}

fn run(ex: &Value, mode: Option<ValidateMode>, world: &World) -> Vec<Value> {
    let texts = world_texts(world);
    let opts = ValidateOptions {
        mode,
        ..Default::default()
    };
    let issues =
        validate_json(ex, &world.model, &texts, &opts).expect("validate does not throw here");
    issues
        .iter()
        .map(|issue| serde_json::to_value(issue).unwrap())
        .collect()
}

fn check(ex: &Value) -> Vec<Value> {
    run(ex, Some(ValidateMode::Strict), &jobrunner())
}

fn check_in(ex: &Value, mode: ValidateMode, world: &World) -> Vec<Value> {
    run(ex, Some(mode), world)
}

fn edit_in(mutate: impl FnOnce(&mut Value), mode: ValidateMode, world: &World) -> Vec<Value> {
    let mut ex = baseline(&jobrunner());
    mutate(&mut ex);
    check_in(&ex, mode, world)
}

fn edit(mutate: impl FnOnce(&mut Value)) -> Vec<Value> {
    edit_in(mutate, ValidateMode::Strict, &jobrunner())
}

#[track_caller]
fn only(issues: Vec<Value>) -> Value {
    assert_eq!(issues.len(), 1, "{issues:#?}");
    issues.into_iter().next().unwrap()
}

/// TypeScript's `has(issues, match)`: one issue has every key of `matching`, and `text` in its message.
fn has(issues: &[Value], matching: Value, text: Option<&str>) -> bool {
    issues.iter().any(|issue| {
        matching
            .as_object()
            .unwrap()
            .iter()
            .all(|(key, value)| &issue[key] == value)
            && text.is_none_or(|text| message(issue).contains(text))
    })
}

fn message(issue: &Value) -> &str {
    issue["message"].as_str().unwrap()
}

fn errs(issues: &[Value]) -> Vec<&Value> {
    issues.iter().filter(|i| i["severity"] == "error").collect()
}

fn warns(issues: &[Value]) -> Vec<&Value> {
    issues
        .iter()
        .filter(|i| i["severity"] == "warning")
        .collect()
}

fn list(value: &mut Value) -> &mut Vec<Value> {
    value.as_array_mut().expect("a list")
}

fn remove(value: &mut Value, key: &str) {
    value.as_object_mut().expect("an object").shift_remove(key);
}

/// A world where Runner.dispatch's retry block changed and Queue.pop is gone.
fn drifted() -> World {
    let runner: Vec<String> = runner_text()
        .split('\n')
        .enumerate()
        .map(|(i, line)| {
            if i + 1 == 77 {
                "          job, extra,".to_string()
            } else {
                line.to_string()
            }
        })
        .collect();
    let mut decl = jobrunner_decl();
    for file in &mut decl.files {
        if file.path == "src/runner.ts" {
            file.text = Some(runner.join("\n"));
        }
    }
    decl.symbols.retain(|s| s.id != "src/queue.ts#Queue.pop");
    make_world(decl)
}

mod a_valid_explainer {
    use super::*;

    #[test]
    fn has_no_issues_in_either_mode() {
        let w = jobrunner();
        assert_eq!(check(&baseline(&w)), Vec::<Value>::new());
        assert_eq!(
            check_in(&baseline(&w), ValidateMode::Lenient, &w),
            Vec::<Value>::new()
        );
    }

    #[test]
    fn defaults_to_strict_mode() {
        let w = jobrunner();
        let mut ex = baseline(&w);
        list(&mut ex["nodes"]).push(group_of("grp:x", &["file:src/gone.ts"]));
        let ex = Explainer::from_value(ex).unwrap();
        let texts = world_texts(&w);
        let issues =
            validate_explainer(&ex, &w.model, &texts, &ValidateOptions::default()).unwrap();
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].severity.as_str(), "error");
    }

    #[test]
    fn accepts_a_shared_text_cache_free_call_with_a_raw_symbol_index() {
        // Rust takes the model and a cache: a reader of the world's texts
        let w = jobrunner();
        let ex = Explainer::from_value(baseline(&w)).unwrap();
        let texts = TextCache::new(|file| w.get_text(file).map(str::to_string));
        let opts = ValidateOptions {
            mode: Some(ValidateMode::Strict),
            ..Default::default()
        };
        assert_eq!(
            validate_explainer(&ex, &w.model, &texts, &opts).unwrap(),
            Vec::new()
        );
    }
}

mod top_level {
    use super::*;

    #[test]
    fn checks_schema_title_repo_index_and_the_arrays() {
        assert_match(
            &only(edit(|ex| ex["schema"] = json!("nope"))),
            &json!({ "path": "schema" }),
        );
        assert_match(
            &only(edit(|ex| ex["title"] = json!(""))),
            &json!({ "severity": "warning", "path": "title" }),
        );
        assert_match(
            &only(edit(|ex| ex["repo"] = json!({ "name": 1 }))),
            &json!({ "path": "repo" }),
        );
        assert_match(
            &only(edit(|ex| ex["index"] = json!({}))),
            &json!({ "path": "index" }),
        );
        let no_arrays = edit(|ex| {
            ex["edges"] = json!({});
            remove(ex, "tours");
        });
        let paths: Vec<&Value> = no_arrays.iter().map(|i| &i["path"]).collect();
        assert_eq!(paths, [&json!("edges"), &json!("tours")]);
        let w = jobrunner();
        let null = run(&Value::Null, Some(ValidateMode::Strict), &w);
        assert_eq!(null.len(), 1);
        assert_match(&null[0], &json!({ "severity": "error", "path": "" }));
    }

    #[test]
    fn warns_when_the_explainer_was_resolved_against_another_index() {
        let issue = only(edit(|ex| ex["index"]["commit"] = json!("old")));
        assert_match(
            &issue,
            &json!({ "severity": "warning", "path": "index.commit", "code": "commit" }),
        );
        assert!(message(&issue).contains("xpl resolve"));
    }
}

mod ids {
    use super::*;

    #[test]
    fn rejects_duplicate_ids_across_nodes_edges_concepts_and_steps() {
        let dup = edit(|ex| list(&mut ex["nodes"]).push(group_of("grp:scheduling", &[f::QUEUE])));
        assert!(message(&dup[0]).contains("nodes[0]"));
        assert_match(
            &only(dup),
            &json!({ "severity": "error", "path": "nodes[2].id", "elementId": "grp:scheduling", "code": "duplicate-id" }),
        );
        let cross_kind =
            edit(|ex| list(&mut ex["concepts"]).push(concept_of("edge:job-completed")));
        assert!(cross_kind
            .iter()
            .any(|i| i["code"] == "duplicate-id" && i["path"] == "concepts[1].id"));
        let step_clash = edit(|ex| ex["views"][1]["steps"][0]["id"] = json!("dispatch:2"));
        let dups: Vec<&Value> = step_clash
            .iter()
            .filter(|i| i["code"] == "duplicate-id")
            .collect();
        assert_eq!(dups.len(), 1);
        assert_eq!(dups[0]["path"], "views[1].steps[1].id");
        // a step id clashing with a stored edge id
        let w = jobrunner();
        let a = anchors(&w);
        let with_step_edge = edit(|ex| {
            list(&mut ex["edges"]).push(edge_of(
                "dispatch:3",
                f::WORKER,
                f::METRICS,
                vec![a.emit, a.handler],
                json!({}),
            ));
        });
        assert!(with_step_edge
            .iter()
            .any(|i| i["code"] == "duplicate-id" && i["path"] == "views[1].steps[2].id"));
    }

    #[test]
    fn rejects_duplicate_view_ids_tour_ids_frame_ids_and_tour_step_ids() {
        assert_match(
            &only(edit(|ex| {
                let copy = ex["views"][0].clone();
                list(&mut ex["views"]).push(copy);
            })),
            &json!({ "path": "views[2].id", "code": "duplicate-id" }),
        );
        assert_match(
            &only(edit(|ex| {
                let copy = ex["tours"][0].clone();
                list(&mut ex["tours"]).push(copy);
            })),
            &json!({ "path": "tours[1].id", "code": "duplicate-id" }),
        );
        let frames = edit(|ex| {
            let copy = ex["views"][1]["frames"][0].clone();
            list(&mut ex["views"][1]["frames"]).push(copy);
        });
        let dups: Vec<&Value> = frames
            .iter()
            .filter(|i| i["code"] == "duplicate-id")
            .collect();
        assert_eq!(dups.len(), 1);
        assert_match(dups[0], &json!({ "path": "views[1].frames[1].id" }));
        assert_match(
            &only(edit(|ex| ex["tours"][0]["steps"][1]["id"] = json!("t1"))),
            &json!({ "path": "tours[0].steps[1].id", "code": "duplicate-id" }),
        );
    }

    #[test]
    fn requires_the_id_prefixes_of_section_4_3() {
        assert!(has(
            &edit(|ex| ex["concepts"][0]["id"] = json!("retry-policy")),
            json!({ "path": "concepts[0].id", "code": "bad-id" }),
            None
        ));
        assert_match(
            &only(edit(|ex| ex["edges"][0]["id"] = json!("job-completed"))),
            &json!({ "path": "edges[0].id", "code": "bad-id" }),
        );
        assert!(has(
            &edit(|ex| ex["views"][0]["id"] = json!("overview")),
            json!({ "path": "views[0].id", "code": "bad-id" }),
            None
        ));
        assert_match(
            &only(edit(|ex| ex["tours"][0]["id"] = json!("intro"))),
            &json!({ "path": "tours[0].id", "code": "bad-id" }),
        );
        assert_match(
            &only(edit(|ex| {
                ex["views"][1]["frames"][0]["id"] = json!("retry")
            })),
            &json!({ "path": "views[1].frames[0].id", "code": "bad-id" }),
        );
        assert!(has(
            &edit(|ex| ex["nodes"][0]["id"] = json!("scheduling")),
            json!({ "path": "nodes[0].id", "code": "bad-id" }),
            None
        ));
        let step = only(edit(|ex| ex["views"][1]["steps"][0]["id"] = json!("first")));
        assert_match(
            &step,
            &json!({ "path": "views[1].steps[0].id", "code": "step" }),
        );
        assert!(message(&step).contains("\"dispatch:1\""));
    }

    #[test]
    fn checks_slugs_and_reserved_view_slugs() {
        assert!(has(
            &edit(|ex| ex["concepts"][0]["id"] = json!("concept:retry policy")),
            json!({ "path": "concepts[0].id", "code": "bad-id" }),
            None
        ));
        assert!(has(
            &edit(|ex| ex["nodes"][0]["id"] = json!("grp:")),
            json!({ "path": "nodes[0].id", "code": "bad-id" }),
            None
        ));
        assert!(has(
            &edit(|ex| ex["views"][0]["id"] = json!("view:file")),
            json!({}),
            Some("reserved")
        ));
        assert!(has(
            &edit(|ex| ex["views"][0]["id"] = json!("view:a b")),
            json!({ "path": "views[0].id", "code": "bad-id" }),
            None
        ));
    }

    #[test]
    fn warns_when_a_step_id_does_not_carry_its_views_slug() {
        let issue = only(edit(|ex| {
            ex["views"][1]["steps"][0]["id"] = json!("other:1")
        }));
        assert_match(
            &issue,
            &json!({ "severity": "warning", "path": "views[1].steps[0].id", "code": "step" }),
        );
    }

    fn overlay(id: &str, kind: &str, parent: &str, label: &str) -> Value {
        json!({ "id": id, "kind": kind, "parent": parent, "label": label, "anchors": [], "provenance": llm_json() })
    }

    #[test]
    fn requires_stored_structural_ids_to_match_their_kind_and_exist_in_the_index() {
        assert_match(
            &only(edit(|ex| {
                list(&mut ex["nodes"]).push(overlay("file:src/queue.ts", "dir", "dir:src", "Q"))
            })),
            &json!({ "path": "nodes[2].kind", "code": "bad-id" }),
        );
        let gone = edit(|ex| {
            list(&mut ex["nodes"]).push(overlay("file:src/gone.ts", "file", "dir:src", "G"))
        });
        assert_match(
            &only(gone),
            &json!({ "severity": "error", "path": "nodes[2].id", "code": "unknown-id" }),
        );
        let lenient = edit_in(
            |ex| list(&mut ex["nodes"]).push(overlay("file:src/gone.ts", "file", "dir:src", "G")),
            ValidateMode::Lenient,
            &jobrunner(),
        );
        assert_eq!(only(lenient)["severity"], "warning");
        assert_match(
            &only(edit(|ex| {
                list(&mut ex["nodes"]).push(overlay(
                    "sym:src/runner.ts#Nope",
                    "symbol",
                    "file:src/runner.ts",
                    "N",
                ))
            })),
            &json!({ "code": "unknown-id" }),
        );
        assert_match(
            &only(edit(|ex| {
                list(&mut ex["nodes"]).push(overlay("wat:x", "file", "repo", "W"))
            })),
            &json!({ "code": "bad-id" }),
        );
    }

    #[test]
    fn warns_when_a_structural_overlay_names_a_different_parent_than_the_index() {
        let issue = only(edit(|ex| {
            ex["nodes"][1]["parent"] = json!("file:src/runner.ts")
        }));
        assert_match(
            &issue,
            &json!({ "severity": "warning", "path": "nodes[1].parent" }),
        );
        assert!(message(&issue).contains("sym:src/runner.ts#Runner"));
    }
}

mod references {
    use super::*;

    fn find<'v>(issues: &'v [Value], path: &str) -> &'v Value {
        issues
            .iter()
            .find(|i| i["path"] == path)
            .unwrap_or_else(|| panic!("no issue at {path}: {issues:#?}"))
    }

    #[test]
    fn checks_group_parents_members_and_cycles() {
        assert_match(
            &only(edit(|ex| ex["nodes"][0]["parent"] = json!("grp:nope"))),
            &json!({ "path": "nodes[0].parent", "code": "unknown-id" }),
        );
        assert_match(
            &only(edit(|ex| ex["nodes"][0]["parent"] = Value::Null)),
            &json!({ "path": "nodes[0].parent" }),
        );
        assert_match(
            &only(edit(|ex| {
                list(&mut ex["nodes"][0]["members"]).push(json!("grp:nope"))
            })),
            &json!({ "path": "nodes[0].members[2]", "code": "unknown-id" }),
        );
        assert_match(
            &only(edit(|ex| {
                list(&mut ex["nodes"][0]["members"]).push(json!("concept:retry-policy"))
            })),
            &json!({ "path": "nodes[0].members[2]" }),
        );
        assert_match(
            &only(edit(|ex| {
                list(&mut ex["nodes"][0]["members"]).push(json!("grp:scheduling"))
            })),
            &json!({ "code": "cycle" }),
        );
        assert_match(
            &only(edit(|ex| ex["nodes"][0]["members"] = json!([]))),
            &json!({ "severity": "warning" }),
        );
        assert_match(
            &only(edit(|ex| remove(&mut ex["nodes"][0], "members"))),
            &json!({ "path": "nodes[0].members" }),
        );
        let cycle = edit(|ex| {
            list(&mut ex["nodes"][0]["members"]).push(json!("grp:b"));
            list(&mut ex["nodes"]).push(group_of("grp:b", &["grp:scheduling"]));
        });
        let cycles: Vec<&Value> = cycle.iter().filter(|i| i["code"] == "cycle").collect();
        assert_eq!(cycles.len(), 1);
        assert!(message(cycles[0]).contains("grp:scheduling -> grp:b -> grp:scheduling"));
        assert_match(
            &only(edit(|ex| ex["nodes"][1]["members"] = json!([f::QUEUE]))),
            &json!({ "severity": "warning", "path": "nodes[1].members" }),
        );
    }

    #[test]
    fn checks_the_repo_nodes_parent() {
        let repo = |parent: Value| json!({ "id": "repo", "kind": "repo", "parent": parent, "label": "R", "anchors": [], "provenance": llm_json() });
        assert_eq!(
            edit(|ex| list(&mut ex["nodes"]).push(repo(Value::Null))),
            Vec::<Value>::new()
        );
        assert_match(
            &only(edit(|ex| {
                list(&mut ex["nodes"]).push(repo(json!("dir:src")))
            })),
            &json!({ "path": "nodes[2].parent" }),
        );
    }

    #[test]
    fn checks_edge_ends_they_must_exist_and_be_nodes_with_suggestions() {
        let unknown = edit(|ex| ex["edges"][0]["from"] = json!("sym:src/queue.ts#Que.pop"));
        let issue = find(&unknown, "edges[0].from");
        assert_match(
            issue,
            &json!({ "severity": "error", "code": "unknown-id", "elementId": "edge:job-completed" }),
        );
        assert!(message(issue).contains("Did you mean: sym:src/queue.ts#Queue.pop"));
        assert!(message(find(
            &edit(|ex| ex["edges"][0]["to"] = json!("concept:retry-policy")),
            "edges[0].to"
        ))
        .contains("not a node"));
        assert!(message(find(
            &edit(|ex| ex["edges"][0]["to"] = json!("nonsense")),
            "edges[0].to"
        ))
        .contains("not an element id"));
        assert!(message(find(
            &edit(|ex| ex["edges"][0]["from"] = json!("grp:nope")),
            "edges[0].from"
        ))
        .contains("no group"));
        assert!(edit(|ex| ex["edges"][0]["from"] = json!(5))
            .iter()
            .any(|i| i["path"] == "edges[0].from"));
    }

    #[test]
    fn suggests_the_id_when_a_loose_form_was_written() {
        let loose = edit(|ex| ex["edges"][0]["from"] = json!("src/queue.ts#Queue.pop"));
        assert!(message(find(&loose, "edges[0].from"))
            .contains("Did you mean: sym:src/queue.ts#Queue.pop?"));
        let file = edit(|ex| list(&mut ex["views"][0]["include"]).push(json!("src/queue.ts")));
        assert!(message(find(&file, "views[0].include[3]"))
            .contains("Did you mean: file:src/queue.ts?"));
        let hopeless = edit(|ex| ex["edges"][0]["to"] = json!("zzz"));
        assert!(message(find(&hopeless, "edges[0].to")).contains("expected repo"));
    }

    #[test]
    fn checks_concept_related_ids_any_element() {
        let derived = format!("edge:calls:{}->{}", f::RUNNER, f::QUEUE);
        assert_eq!(
            edit(|ex| list(&mut ex["concepts"][0]["related"]).extend([
                json!("edge:job-completed"),
                json!("dispatch:1"),
                json!("concept:retry-policy"),
                json!("grp:scheduling"),
                json!(derived),
            ])),
            Vec::<Value>::new()
        );
        assert_match(
            &only(edit(|ex| {
                list(&mut ex["concepts"][0]["related"]).push(json!("edge:nope"))
            })),
            &json!({ "path": "concepts[0].related[2]", "elementId": "concept:retry-policy" }),
        );
        assert_match(
            &only(edit(|ex| {
                list(&mut ex["concepts"][0]["related"]).push(json!("dispatch:9"))
            })),
            &json!({ "code": "unknown-id" }),
        );
        assert_match(
            &only(edit(|ex| ex["concepts"][0]["related"] = json!("x"))),
            &json!({ "path": "concepts[0].related" }),
        );
    }

    #[test]
    fn checks_graph_view_include_hidden_layout_edge_kinds_and_scope() {
        assert_match(
            &only(edit(|ex| {
                list(&mut ex["views"][0]["include"]).push(json!("file:src/nope.ts"))
            })),
            &json!({ "path": "views[0].include[3]", "elementId": "view:overview", "code": "unknown-id" }),
        );
        assert_match(
            &only(edit(|ex| {
                list(&mut ex["views"][0]["include"]).push(json!("concept:retry-policy"))
            })),
            &json!({ "path": "views[0].include[3]" }),
        );
        assert_match(
            &only(edit(|ex| {
                list(&mut ex["views"][0]["include"]).push(json!(f::WORKER))
            })),
            &json!({ "severity": "warning", "path": "views[0].include[3]" }),
        );
        assert_match(
            &only(edit(|ex| {
                ex["views"][0]["hidden"] = json!(["file:src/nope.ts"])
            })),
            &json!({ "path": "views[0].hidden[0]" }),
        );
        assert_eq!(
            edit(|ex| ex["views"][0]["hidden"] = json!([
                f::WORKER,
                "edge:job-completed",
                format!("edge:calls:{}->{}", f::RUNNER, f::QUEUE),
                format!("ghost:{}", f::QUEUE),
                format!("stub:out:{}->ghost:{}", f::WORKER, f::QUEUE),
            ])),
            Vec::<Value>::new()
        );
        assert_match(
            &only(edit(|ex| {
                ex["views"][0]["hidden"] = json!(["ghost:file:nope"])
            })),
            &json!({ "path": "views[0].hidden[0]" }),
        );
        assert_eq!(
            edit(|ex| {
                let mut layout = serde_json::Map::new();
                layout.insert(f::WORKER.to_string(), json!({ "x": 1, "y": 2 }));
                layout.insert(format!("ghost:{}", f::QUEUE), json!({ "x": 0, "y": 0 }));
                ex["views"][0]["layout"] = Value::Object(layout);
            }),
            Vec::<Value>::new()
        );
        assert_match(
            &only(edit(|ex| {
                ex["views"][0]["layout"] = json!({ "file:src/nope.ts": { "x": 1, "y": 2 } })
            })),
            &json!({ "path": "views[0].layout.file:src/nope.ts" }),
        );
        assert_match(
            &only(edit(|ex| {
                ex["views"][0]["layout"] = json!({ f::WORKER: { "x": "1", "y": 2 } })
            })),
            &json!({ "path": format!("views[0].layout.{}", f::WORKER) }),
        );
        assert_match(
            &only(edit(|ex| {
                ex["views"][0]["edgeKinds"] = json!(["calls", "flies"])
            })),
            &json!({ "path": "views[0].edgeKinds" }),
        );
        assert_eq!(
            edit(|ex| ex["views"][0]["edgeKinds"] = json!(["calls", "imports"])),
            Vec::<Value>::new()
        );
        assert_match(
            &only(edit(|ex| ex["views"][0]["include"] = json!("x"))),
            &json!({ "path": "views[0].include" }),
        );
    }

    #[test]
    fn checks_exclude_files_an_array_of_glob_strings_with_warnings_for_patterns_that_cannot_match()
    {
        assert_eq!(
            edit(|ex| ex["views"][0]["excludeFiles"] = json!(["**/*_test.go", "test/**"])),
            Vec::<Value>::new()
        );
        assert_match(
            &only(edit(|ex| {
                ex["views"][0]["excludeFiles"] = json!("**/test/**")
            })),
            &json!({ "severity": "error", "path": "views[0].excludeFiles", "elementId": "view:overview" }),
        );
        assert_match(
            &only(edit(|ex| ex["views"][0]["excludeFiles"] = json!(["a", 3]))),
            &json!({ "path": "views[0].excludeFiles" }),
        );
        let smelly = edit(|ex| {
            ex["views"][0]["excludeFiles"] = json!(["/src/**", "./test/**", " ", "a\\b", "ok/**"])
        });
        let found: Vec<Value> = smelly
            .iter()
            .map(|i| json!([i["severity"], i["path"]]))
            .collect();
        assert_eq!(
            found,
            [
                json!(["warning", "views[0].excludeFiles[0]"]),
                json!(["warning", "views[0].excludeFiles[1]"]),
                json!(["warning", "views[0].excludeFiles[2]"]),
                json!(["warning", "views[0].excludeFiles[3]"]),
            ]
        );
        assert!(message(&smelly[0])
            .contains("glob pattern \"/src/**\" is matched against repo-relative"));
        assert_eq!(message(&smelly[2]), "empty glob pattern matches nothing");
    }

    #[test]
    fn checks_scope() {
        assert_match(
            &only(edit(|ex| {
                ex["views"][0]["scope"]["root"] = json!("dir:nope")
            })),
            &json!({ "path": "views[0].scope.root" }),
        );
        assert_match(
            &only(edit(|ex| ex["views"][0]["scope"]["depth"] = json!(-1))),
            &json!({ "path": "views[0].scope.depth" }),
        );
        assert_match(
            &only(edit(|ex| {
                ex["views"][0]["scope"]["entryPoints"] = json!(["src/runner.ts#Nope"])
            })),
            &json!({ "path": "views[0].scope.entryPoints[0]" }),
        );
        // an entry point that is nearly a symbol of an existing file says which one (in the form entry points use)
        let near = only(edit(|ex| {
            ex["views"][0]["scope"]["entryPoints"] = json!(["src/runner.ts#Runner.dispatchh"])
        }));
        assert_eq!(near["path"], "views[0].scope.entryPoints[0]");
        assert!(message(&near).contains(". Did you mean: src/runner.ts#Runner.dispatch?"));
        // no suggestion for a file that does not exist, and none when nothing is close
        assert!(!message(&only(edit(|ex| {
            ex["views"][0]["scope"]["entryPoints"] = json!(["src/nowhere.ts#Runner.dispatch"])
        })))
        .contains("Did you mean"));
        assert!(!message(&only(edit(
            |ex| ex["views"][0]["scope"]["entryPoints"] = json!(["src/runner.ts#Zzzzzz"])
        )))
        .contains("Did you mean"));
        assert_match(
            &only(edit(|ex| ex["views"][0]["scope"] = Value::Null)),
            &json!({ "path": "views[0].scope" }),
        );
        assert_match(
            &only(edit(|ex| ex["views"][0]["type"] = json!("chart"))),
            &json!({ "path": "views[0].type" }),
        );
    }

    #[test]
    fn checks_sequence_participants_and_steps() {
        assert_match(
            &only(edit(|ex| {
                list(&mut ex["views"][1]["participants"]).push(json!("file:src/nope.ts"))
            })),
            &json!({ "path": "views[1].participants[3]" }),
        );
        assert_match(
            &only(edit(|ex| {
                list(&mut ex["views"][1]["participants"]).push(json!(f::QUEUE))
            })),
            &json!({ "severity": "warning" }),
        );
        let from = edit(|ex| ex["views"][1]["steps"][0]["from"] = json!("file:src/nope.ts"));
        assert_match(
            find(&from, "views[1].steps[0].from"),
            &json!({ "elementId": "dispatch:1" }),
        );
        let not_participant = edit(|ex| ex["views"][1]["steps"][0]["to"] = json!(f::METRICS));
        assert!(message(&not_participant[0]).contains("not a participant"));
        assert_match(
            &only(not_participant),
            &json!({ "path": "views[1].steps[0].to", "code": "step" }),
        );
        assert_match(
            &only(edit(|ex| {
                ex["views"][1]["steps"][0]["kind"] = json!("jump")
            })),
            &json!({ "path": "views[1].steps[0].kind" }),
        );
    }

    #[test]
    fn checks_a_steps_edge_stored_or_derivable_edges_only() {
        assert_eq!(
            edit(|ex| ex["views"][1]["steps"][0]["edge"] =
                json!(format!("edge:calls:{DISPATCH}->sym:src/queue.ts#Queue.pop"))),
            Vec::<Value>::new()
        );
        assert_eq!(
            edit(|ex| ex["views"][1]["steps"][0]["edge"] = json!("edge:job-completed")),
            Vec::<Value>::new()
        );
        assert_match(
            &only(edit(|ex| {
                ex["views"][1]["steps"][0]["edge"] = json!("edge:nope")
            })),
            &json!({ "path": "views[1].steps[0].edge", "elementId": "dispatch:1" }),
        );
        assert_match(
            &only(edit(|ex| {
                ex["views"][1]["steps"][0]["edge"] = json!("concept:retry-policy")
            })),
            &json!({ "path": "views[1].steps[0].edge" }),
        );
        assert_match(
            &only(edit(|ex| {
                ex["views"][1]["steps"][0]["edge"] =
                    json!(format!("edge:calls:{DISPATCH}->sym:src/queue.ts#Nope"))
            })),
            &json!({ "code": "unknown-id" }),
        );
    }

    fn frame(id: &str, kind: &str, from: &str, to: &str) -> Value {
        json!({ "id": id, "kind": kind, "label": "x", "fromStep": from, "toStep": to })
    }

    #[test]
    fn checks_frames_steps_must_exist_in_the_view_and_be_ordered() {
        assert_match(
            &only(edit(|ex| {
                ex["views"][1]["frames"][0]["toStep"] = json!("dispatch:9")
            })),
            &json!({ "path": "views[1].frames[0].toStep", "code": "frame" }),
        );
        assert_match(
            &only(edit(|ex| {
                ex["views"][1]["frames"][0]["fromStep"] = json!("nope:1")
            })),
            &json!({ "path": "views[1].frames[0].fromStep" }),
        );
        let reversed = edit(|ex| {
            ex["views"][1]["frames"][0]["fromStep"] = json!("dispatch:3");
            ex["views"][1]["frames"][0]["toStep"] = json!("dispatch:2");
        });
        assert!(message(&reversed[0]).contains("comes after"));
        assert_match(
            &only(reversed),
            &json!({ "path": "views[1].frames[0]", "code": "frame", "elementId": "view:dispatch" }),
        );
        assert_eq!(
            edit(|ex| list(&mut ex["views"][1]["frames"]).push(frame(
                "frame:inner",
                "opt",
                "dispatch:3",
                "dispatch:3"
            ))),
            Vec::<Value>::new()
        );
        let crossing = edit(|ex| {
            list(&mut ex["views"][1]["frames"]).push(frame(
                "frame:cross",
                "alt",
                "dispatch:1",
                "dispatch:2",
            ))
        });
        assert_match(
            &only(crossing),
            &json!({ "severity": "warning", "code": "frame" }),
        );
        assert_match(
            &only(edit(|ex| {
                ex["views"][1]["frames"][0]["kind"] = json!("while")
            })),
            &json!({ "path": "views[1].frames[0].kind" }),
        );
        // a frame that only touches another at a step is a crossing too; equal ranges nest
        assert_eq!(
            edit(|ex| list(&mut ex["views"][1]["frames"]).push(frame(
                "frame:same",
                "opt",
                "dispatch:2",
                "dispatch:3"
            ))),
            Vec::<Value>::new()
        );
    }

    #[test]
    fn checks_the_arms_of_an_alt_frame_they_split_its_steps_top_to_bottom() {
        let alt = |arms: Value, kind: &str| {
            let kind = kind.to_string();
            edit(move |ex| {
                ex["views"][1]["frames"] = json!([{
                    "id": "frame:outcome", "kind": kind, "label": "how the attempt ends",
                    "fromStep": "dispatch:1", "toStep": "dispatch:3", "arms": arms,
                }]);
            })
        };
        let arm = |label: &str, from: &str, to: &str| json!({ "label": label, "fromStep": from, "toStep": to });
        assert_eq!(
            alt(
                json!([
                    arm("ok", "dispatch:1", "dispatch:1"),
                    arm("else", "dispatch:2", "dispatch:3")
                ]),
                "alt"
            ),
            Vec::<Value>::new()
        );
        let problem = |arms: Value, kind: &str| -> String {
            let issue = only(alt(arms, kind));
            assert_match(
                &issue,
                &json!({ "path": "views[1].frames[0].arms", "code": "frame" }),
            );
            message(&issue).to_string()
        };
        // a gap, an overlap, an arm past the frame, too few arms, arms on another kind, an unknown step
        assert!(problem(
            json!([
                arm("ok", "dispatch:1", "dispatch:1"),
                arm("else", "dispatch:3", "dispatch:3")
            ]),
            "alt"
        )
        .contains("must start at dispatch:2"));
        assert!(problem(
            json!([
                arm("ok", "dispatch:1", "dispatch:2"),
                arm("else", "dispatch:2", "dispatch:3")
            ]),
            "alt"
        )
        .contains("must start at dispatch:3"));
        assert!(problem(
            json!([
                arm("ok", "dispatch:1", "dispatch:1"),
                arm("else", "dispatch:2", "dispatch:2")
            ]),
            "alt"
        )
        .contains("end at dispatch:3"));
        assert!(
            problem(json!([arm("ok", "dispatch:1", "dispatch:3")]), "alt")
                .contains("two or more arms")
        );
        assert!(problem(
            json!([
                arm("ok", "dispatch:1", "dispatch:1"),
                arm("else", "dispatch:2", "dispatch:3")
            ]),
            "loop"
        )
        .contains("only an alt frame has arms"));
        assert!(problem(
            json!([
                arm("ok", "dispatch:1", "dispatch:1"),
                arm("else", "dispatch:2", "dispatch:9")
            ]),
            "alt"
        )
        .contains("toStep \"dispatch:9\" is not a step of view:dispatch"));
        // a frame inside an alt lies inside one arm, or it is drawn across the line between two
        let nested = |from: &str| {
            let from = from.to_string();
            edit(move |ex| {
                ex["views"][1]["frames"] = json!([
                    {
                        "id": "frame:outcome", "kind": "alt", "label": "how the attempt ends",
                        "fromStep": "dispatch:1", "toStep": "dispatch:3",
                        "arms": [arm("ok", "dispatch:1", "dispatch:1"), arm("else", "dispatch:2", "dispatch:3")],
                    },
                    { "id": "frame:retry", "kind": "loop", "label": "x", "fromStep": from, "toStep": "dispatch:3" },
                ]);
            })
        };
        assert_eq!(nested("dispatch:2"), Vec::<Value>::new());
        assert_match(
            &only(nested("dispatch:1")),
            &json!({ "severity": "warning", "code": "frame" }),
        );
    }

    #[test]
    fn checks_tours_view_focus_primary_file() {
        assert_match(
            &only(edit(|ex| {
                ex["tours"][0]["steps"][0]["view"] = json!("view:nope")
            })),
            &json!({ "path": "tours[0].steps[0].view", "code": "unknown-id" }),
        );
        assert_match(
            &only(edit(|ex| {
                list(&mut ex["tours"][0]["steps"][0]["focus"]).push(json!("grp:nope"))
            })),
            &json!({ "path": "tours[0].steps[0].focus[1]" }),
        );
        assert_match(
            &only(edit(|ex| {
                list(&mut ex["tours"][0]["steps"][0]["focus"]).push(json!("dispatch:1"))
            })),
            &json!({ "severity": "warning", "path": "tours[0].steps[0].focus[1]" }),
        );
        assert_eq!(
            edit(|ex| list(&mut ex["tours"][0]["steps"][0]["focus"])
                .extend([json!("edge:job-completed"), json!("concept:retry-policy")])),
            Vec::<Value>::new()
        );
        assert_match(
            &only(edit(|ex| {
                ex["tours"][0]["steps"][1]["editor"]["primary"] = json!("src/nope.ts")
            })),
            &json!({ "path": "tours[0].steps[1].editor.primary" }),
        );
        assert_match(
            &only(edit(|ex| ex["tours"][0]["steps"][1]["editor"] = json!("x"))),
            &json!({ "path": "tours[0].steps[1].editor" }),
        );
        assert_match(
            &only(edit(|ex| ex["tours"][0]["steps"][0]["focus"] = json!("x"))),
            &json!({ "path": "tours[0].steps[0].focus" }),
        );
    }
}

mod anchors_of_elements {
    use super::*;

    #[test]
    fn accepts_ok_and_moved_anchors_in_strict_mode() {
        let w = jobrunner();
        let mut decl = jobrunner_decl();
        for file in &mut decl.files {
            if file.path == "src/queue.ts" {
                file.text = Some(format!("// pad\n{}", w.texts["src/queue.ts"]));
            }
        }
        for symbol in &mut decl.symbols {
            if symbol.id.starts_with("src/queue.ts#") {
                symbol.start += 1;
                symbol.end += 1;
            }
        }
        let shifted = make_world(decl);
        assert_eq!(
            check_in(&baseline(&w), ValidateMode::Strict, &shifted),
            Vec::<Value>::new()
        );
    }

    #[test]
    fn reports_drifted_anchors_as_errors_in_strict_mode_with_element_path_and_message() {
        let issues = check_in(&baseline(&jobrunner()), ValidateMode::Strict, &drifted());
        let drift: Vec<&Value> = issues
            .iter()
            .filter(|i| i["code"] == "anchor-drifted")
            .collect();
        assert_eq!(drift.len(), 4);
        let by_path = |path: &str| *drift.iter().find(|i| i["path"] == path).unwrap();
        assert_match(
            by_path("concepts[0].anchors[0]"),
            &json!({ "severity": "error", "elementId": "concept:retry-policy" }),
        );
        assert!(message(by_path("concepts[0].anchors[0]"))
            .contains("src/runner.ts#Runner.dispatch +30..41"));
        assert_match(
            by_path("nodes[1].anchors[0]"),
            &json!({ "elementId": DISPATCH }),
        );
        assert_match(
            by_path("views[1].steps[2].anchors[0]"),
            &json!({ "elementId": "dispatch:3", "severity": "error" }),
        );
        assert_match(
            by_path("tours[0].steps[1].code[0]"),
            &json!({ "elementId": "tour:intro" }),
        );
    }

    #[test]
    fn reports_missing_anchors_per_anchor() {
        let all = check_in(&baseline(&jobrunner()), ValidateMode::Strict, &drifted());
        let issues: Vec<&Value> = all
            .iter()
            .filter(|i| i["code"] == "anchor-missing")
            .collect();
        let paths: Vec<&Value> = issues.iter().map(|i| &i["path"]).collect();
        assert_eq!(paths, [&json!("views[1].steps[0].anchors[1]")]);
        assert_match(
            issues[0],
            &json!({ "severity": "error", "elementId": "dispatch:1" }),
        );
        assert!(message(issues[0]).contains("Queue.pop"));
    }

    #[test]
    fn downgrades_drifted_and_missing_anchors_to_warnings_in_lenient_mode_and_only_those() {
        let (w, dw) = (jobrunner(), drifted());
        let strict = check_in(&baseline(&w), ValidateMode::Strict, &dw);
        let lenient = check_in(&baseline(&w), ValidateMode::Lenient, &dw);
        assert_eq!(lenient.len(), strict.len());
        assert!(errs(&lenient).is_empty());
        let codes = |issues: Vec<&Value>| {
            let mut codes: Vec<String> = issues
                .iter()
                .map(|i| i["code"].as_str().unwrap().to_string())
                .collect();
            codes.sort();
            codes
        };
        assert_eq!(codes(warns(&lenient)), codes(strict.iter().collect()));
    }

    #[test]
    fn checks_the_shape_of_anchors() {
        assert_match(
            &only(edit(|ex| ex["concepts"][0]["anchors"] = json!("x"))),
            &json!({ "path": "concepts[0].anchors" }),
        );
        assert_match(
            &only(edit(|ex| ex["concepts"][0]["anchors"][0] = Value::Null)),
            &json!({ "path": "concepts[0].anchors[0]", "code": "anchor-invalid" }),
        );
        assert!(
            edit(|ex| ex["concepts"][0]["anchors"][0]["role"] = json!("nope"))
                .iter()
                .any(|i| i["path"] == "concepts[0].anchors[0].role")
        );
        assert!(
            edit(|ex| ex["concepts"][0]["anchors"][0]["file"] = json!(""))
                .iter()
                .any(|i| i["code"] == "anchor-invalid")
        );
        assert!(
            edit(|ex| ex["concepts"][0]["anchors"][0]["hash"] = json!(5))
                .iter()
                .any(|i| i["path"] == "concepts[0].anchors[0].hash")
        );
    }

    #[test]
    fn resolves_anchors_against_the_current_text_not_only_the_cached_status() {
        let mut stale = baseline(&jobrunner());
        stale["concepts"][0]["anchors"][0]["hash"] = json!("sha256:000000000000"); // cache says ok, hash disagrees
        assert!(check(&stale).iter().any(|i| i["code"] == "anchor-drifted"));
    }
}

mod llm_edge_evidence {
    use super::*;

    fn llm_edge(from: &str, to: &str, anchors: Vec<Value>, provenance: Value) -> Value {
        edge_of(
            "edge:x",
            from,
            to,
            anchors,
            json!({ "provenance": provenance }),
        )
    }

    fn with_edge(edge: Value) -> Vec<Value> {
        edit(|ex| ex["edges"] = json!([edge]))
    }

    #[test]
    fn needs_an_anchor_inside_from_and_one_inside_to() {
        let a = anchors(&jobrunner());
        assert_eq!(
            with_edge(llm_edge(
                f::WORKER,
                f::METRICS,
                vec![a.emit.clone(), a.handler.clone()],
                llm_json()
            )),
            Vec::<Value>::new()
        );
        let none = with_edge(llm_edge(f::WORKER, f::METRICS, vec![], llm_json()));
        let found: Vec<Value> = none
            .iter()
            .map(|i| json!([i["code"], i["path"], i["elementId"]]))
            .collect();
        assert_eq!(
            found,
            [
                json!(["evidence", "edges[0].anchors", "edge:x"]),
                json!(["evidence", "edges[0].anchors", "edge:x"])
            ]
        );
        assert!(message(&none[0]).contains("at its start (from: file:src/worker.ts)"));
        assert!(message(&none[1]).contains("at its end (to: file:src/metrics.ts)"));
        let only_from = with_edge(llm_edge(f::WORKER, f::METRICS, vec![a.emit], llm_json()));
        assert!(message(&only(only_from)).contains("at its end (to:"));
        let only_to = with_edge(llm_edge(f::WORKER, f::METRICS, vec![a.handler], llm_json()));
        assert!(message(&only(only_to)).contains("at its start (from:"));
    }

    #[test]
    fn is_not_required_of_user_or_static_edges() {
        assert_eq!(
            with_edge(llm_edge(f::WORKER, f::METRICS, vec![], user_json())),
            Vec::<Value>::new()
        );
        // an llm patch can claim `origin: "static"` and skip the rule: TypeScript's behaviour, kept
        assert_eq!(
            with_edge(llm_edge(
                f::WORKER,
                f::METRICS,
                vec![],
                json!({ "origin": "static" })
            )),
            Vec::<Value>::new()
        );
    }

    #[test]
    fn file_ends_an_anchor_in_the_same_file_dir_ends_under_it() {
        let a = anchors(&jobrunner());
        assert_eq!(
            with_edge(llm_edge(
                f::WORKER,
                "dir:src",
                vec![a.emit.clone(), a.handler.clone()],
                llm_json()
            )),
            Vec::<Value>::new()
        );
        assert_eq!(
            with_edge(llm_edge(
                "dir:src",
                "dir:config",
                vec![a.emit.clone(), a.config],
                llm_json()
            )),
            Vec::<Value>::new()
        );
        assert_match(
            &only(with_edge(llm_edge(
                "dir:test",
                f::METRICS,
                vec![a.emit.clone(), a.handler],
                llm_json(),
            ))),
            &json!({ "code": "evidence" }),
        );
        assert_match(
            &only(with_edge(llm_edge(
                f::WORKER,
                f::METRICS,
                vec![a.emit.clone(), a.emit],
                llm_json(),
            ))),
            &json!({ "code": "evidence" }),
        );
    }

    #[test]
    fn symbol_ends_the_same_symbol_or_a_descendant_not_an_ancestor_or_a_sibling() {
        let w = jobrunner();
        let a = anchors(&w);
        let queue_class = super::a(
            &w,
            json!({ "file": "src/queue.ts", "symbol": "Queue", "role": "definition" }),
        );
        let sleep_def = super::a(
            &w,
            json!({ "file": "src/util/sleep.ts", "symbol": "sleep", "role": "definition" }),
        );
        let pair = |x: &Value, y: &Value| vec![x.clone(), y.clone()];
        assert_eq!(
            with_edge(llm_edge(
                DISPATCH,
                "sym:src/queue.ts#Queue.pop",
                pair(&a.pop_call, &a.pop_def),
                llm_json()
            )),
            Vec::<Value>::new()
        );
        // descendant of Queue
        assert_eq!(
            with_edge(llm_edge(
                DISPATCH,
                "sym:src/queue.ts#Queue",
                pair(&a.pop_call, &a.pop_def),
                llm_json()
            )),
            Vec::<Value>::new()
        );
        // ancestor
        assert_match(
            &only(with_edge(llm_edge(
                DISPATCH,
                "sym:src/queue.ts#Queue.pop",
                pair(&a.pop_call, &queue_class),
                llm_json(),
            ))),
            &json!({ "code": "evidence" }),
        );
        // sibling
        assert_match(
            &only(with_edge(llm_edge(
                DISPATCH,
                "sym:src/queue.ts#Queue.pop",
                pair(&a.pop_call, &a.requeue_def),
                llm_json(),
            ))),
            &json!({ "code": "evidence" }),
        );
        assert_match(
            &only(with_edge(llm_edge(
                DISPATCH,
                "sym:src/util/sleep.ts#sleep",
                pair(&a.pop_call, &a.pop_def),
                llm_json(),
            ))),
            &json!({ "code": "evidence" }),
        );
        assert_eq!(
            with_edge(llm_edge(
                DISPATCH,
                "sym:src/util/sleep.ts#sleep",
                pair(&a.pop_call, &sleep_def),
                llm_json()
            )),
            Vec::<Value>::new()
        );
    }

    #[test]
    fn symbol_ends_a_file_relative_anchor_inside_the_symbols_range_counts() {
        let w = jobrunner();
        let a = anchors(&w);
        // lines 76-78
        let lines = super::a(
            &w,
            json!({ "file": "src/runner.ts", "span": { "from": 75, "to": 77 }, "role": "call-site" }),
        );
        assert_eq!(
            with_edge(llm_edge(
                DISPATCH,
                f::QUEUE,
                vec![lines, a.pop_def.clone()],
                llm_json()
            )),
            Vec::<Value>::new()
        );
        // lines 1-3
        let outside = super::a(
            &w,
            json!({ "file": "src/runner.ts", "span": { "from": 0, "to": 2 }, "role": "call-site" }),
        );
        assert_match(
            &only(with_edge(llm_edge(
                DISPATCH,
                f::QUEUE,
                vec![outside, a.pop_def],
                llm_json(),
            ))),
            &json!({ "code": "evidence" }),
        );
    }

    #[test]
    fn group_ends_an_anchor_inside_any_member() {
        let a = anchors(&jobrunner());
        let edge_with_group = |anchors: Vec<Value>| {
            with_edge(llm_edge("grp:scheduling", f::WORKER, anchors, llm_json()))
        };
        // runner.ts is a member
        assert_eq!(
            edge_with_group(vec![a.requeue_call.clone(), a.run_def.clone()]),
            Vec::<Value>::new()
        );
        // queue.ts is a member
        assert_eq!(
            edge_with_group(vec![a.pop_def.clone(), a.run_def.clone()]),
            Vec::<Value>::new()
        );
        // worker.ts is not
        assert_match(
            &only(edge_with_group(vec![a.emit, a.run_def])),
            &json!({ "code": "evidence" }),
        );
    }

    #[test]
    fn still_counts_an_anchor_that_is_drifted_or_missing_the_anchor_itself_is_reported() {
        let a = anchors(&jobrunner());
        // Queue.pop is gone, Runner.dispatch's retry block changed
        let dw = drifted();
        let edge = llm_edge(
            DISPATCH,
            f::QUEUE,
            vec![a.requeue_call, a.pop_def],
            llm_json(),
        );
        let issues = edit_in(|ex| ex["edges"] = json!([edge]), ValidateMode::Strict, &dw);
        assert!(!issues.iter().any(|i| i["code"] == "evidence"));
        assert!(has(
            &issues,
            json!({ "code": "anchor-missing", "elementId": "edge:x" }),
            None
        ));
        assert!(has(
            &issues,
            json!({ "code": "anchor-drifted", "elementId": "edge:x" }),
            None
        ));
    }

    #[test]
    fn does_not_report_evidence_for_an_end_that_does_not_exist_the_reference_error_is_enough() {
        let a = anchors(&jobrunner());
        let issues = with_edge(llm_edge(
            f::WORKER,
            "file:src/nope.ts",
            vec![a.emit],
            llm_json(),
        ));
        let codes: Vec<&Value> = issues.iter().map(|i| &i["code"]).collect();
        assert_eq!(codes, [&json!("unknown-id")]);
    }
}

mod field_types {
    use super::*;

    #[test]
    fn checks_kinds_labels_provenance_and_derived_edge_ids() {
        let a = anchors(&jobrunner());
        assert_match(
            &only(edit(|ex| ex["edges"][0]["kind"] = json!("flies"))),
            &json!({ "path": "edges[0].kind" }),
        );
        assert_match(
            &only(edit(|ex| ex["concepts"][0]["label"] = json!(3))),
            &json!({ "path": "concepts[0].label" }),
        );
        assert_match(
            &only(edit(|ex| ex["concepts"][0]["label"] = json!(""))),
            &json!({ "severity": "warning", "path": "concepts[0].label" }),
        );
        assert_match(
            &only(edit(|ex| remove(&mut ex["concepts"][0], "provenance"))),
            &json!({ "path": "concepts[0].provenance" }),
        );
        assert_match(
            &only(edit(|ex| {
                ex["concepts"][0]["provenance"]["origin"] = json!("robot")
            })),
            &json!({ "path": "concepts[0].provenance.origin" }),
        );
        assert_match(
            &only(edit(|ex| {
                ex["nodes"][1]["provenance"]["userFields"] = json!("summary")
            })),
            &json!({ "path": "nodes[1].provenance.userFields" }),
        );
        assert_match(
            &only(edit(|ex| ex["nodes"][0]["summary"] = json!(3))),
            &json!({ "path": "nodes[0].summary" }),
        );
        let derived = format!("edge:calls:{}->{}", f::RUNNER, f::QUEUE);
        let overlay = edit(|ex| {
            ex["edges"] = json!([edge_of(
                &derived,
                f::RUNNER,
                f::WORKER,
                vec![a.requeue_call.clone(), a.run_def],
                json!({ "kind": "calls" })
            )])
        });
        assert!(message(&overlay[0]).contains("must match the id"));
        assert_match(
            &only(overlay),
            &json!({ "code": "bad-id", "path": "edges[0]" }),
        );
        let label = edit(|ex| {
            ex["edges"] = json!([edge_of(
                &derived,
                f::RUNNER,
                f::QUEUE,
                vec![a.requeue_call, a.pop_def],
                json!({ "kind": "calls", "label": "" })
            )])
        });
        assert_match(
            &only(label),
            &json!({ "severity": "warning", "path": "edges[0].label" }),
        );
    }

    #[test]
    fn checks_a_tours_optional_summary_a_string_when_present() {
        assert_eq!(check(&baseline(&jobrunner())), Vec::<Value>::new());
        assert_eq!(
            edit(|ex| ex["tours"][0]["summary"] = json!("What it is. Why it matters.")),
            Vec::<Value>::new()
        );
        assert_match(
            &only(edit(|ex| ex["tours"][0]["summary"] = json!(["no"]))),
            &json!({ "path": "tours[0].summary", "elementId": "tour:intro", "severity": "error" }),
        );
    }

    #[test]
    fn handles_sequence_views_without_a_steps_array_without_participants_and_empty_ones() {
        assert!(has(
            &edit(|ex| ex["views"][1]["steps"] = json!("x")),
            json!({ "path": "views[1].steps" }),
            None
        ));
        assert!(has(
            &edit(|ex| ex["views"][1]["steps"] = json!([])),
            json!({ "path": "views[1].steps", "severity": "warning" }),
            None
        ));
        assert!(has(
            &edit(|ex| remove(&mut ex["views"][1], "participants")),
            json!({ "path": "views[1].participants" }),
            None
        ));
    }
}

mod malformed_input_does_not_throw {
    use super::*;

    #[test]
    fn reports_shapes_it_cannot_read_instead_of_crashing() {
        let at = |issues: Vec<Value>, path: &str| has(&issues, json!({ "path": path }), None);
        assert!(at(
            edit(|ex| ex["views"][0]["hidden"] = json!([3])),
            "views[0].hidden[0]"
        ));
        assert!(at(
            edit(|ex| ex["views"][0]["layout"] = json!([])),
            "views[0].layout"
        ));
        assert!(at(
            edit(|ex| ex["views"][1]["frames"] = json!("x")),
            "views[1].frames"
        ));
        assert!(at(
            edit(|ex| ex["views"][1]["steps"][0] = Value::Null),
            "views[1].steps[0]"
        ));
        assert!(at(
            edit(|ex| ex["views"][1]["frames"][0] = json!(5)),
            "views[1].frames[0]"
        ));
        assert!(at(
            edit(|ex| ex["tours"][0]["steps"][0] = json!("x")),
            "tours[0].steps[0]"
        ));
        assert!(at(
            edit(|ex| ex["tours"][0]["steps"] = json!(5)),
            "tours[0].steps"
        ));
        assert!(at(edit(|ex| ex["nodes"][0] = Value::Null), "nodes[0]"));
        assert!(at(edit(|ex| ex["edges"][0] = json!(3)), "edges[0]"));
        assert!(at(edit(|ex| ex["concepts"][0] = json!([])), "concepts[0]"));
        assert!(at(edit(|ex| ex["views"][0] = json!("x")), "views[0]"));
        assert!(at(edit(|ex| ex["tours"][0] = Value::Null), "tours[0]"));
        assert!(at(
            edit(|ex| ex["edges"][0]["provenance"] = json!("llm")),
            "edges[0].provenance"
        ));
        // a missing anchors array reads as []: only the evidence rule notices
        assert!(edit(|ex| remove(&mut ex["edges"][0], "anchors"))
            .iter()
            .all(|i| i["code"] == "evidence"));
        assert!(at(
            edit(|ex| ex["views"][0]["id"] = json!(7)),
            "views[0].id"
        ));
        assert!(at(
            edit(|ex| ex["tours"][0]["id"] = json!(7)),
            "tours[0].id"
        ));
        assert!(at(
            edit(|ex| ex["nodes"][0]["id"] = json!("")),
            "nodes[0].id"
        ));
    }
}

mod lenient_mode_keeps_structural_rules {
    use super::*;

    #[test]
    fn vanished_index_ids_are_warnings_unknown_stored_ids_stay_errors() {
        let gone = |ex: &mut Value| {
            list(&mut ex["nodes"][0]["members"]).push(json!("file:src/gone.ts"));
            list(&mut ex["views"][0]["include"]).push(json!("sym:src/runner.ts#Vanished"));
            ex["views"][1]["steps"][0]["edge"] = json!("edge:nope");
        };
        let strict = edit_in(gone, ValidateMode::Strict, &jobrunner());
        let lenient = edit_in(gone, ValidateMode::Lenient, &jobrunner());
        assert_eq!(errs(&strict).len(), 3);
        let paths: Vec<&Value> = errs(&lenient).iter().map(|i| &i["path"]).collect();
        assert_eq!(paths, [&json!("views[1].steps[0].edge")]);
        assert_eq!(warns(&lenient).len(), 2);
    }
}

/// What TypeScript throws, Rust returns as the error (validate.rs, file header).
mod what_typescript_throws {
    use super::*;

    fn thrown(ex: &Value) -> String {
        let w = jobrunner();
        let texts = world_texts(&w);
        validate_json(ex, &w.model, &texts, &ValidateOptions::default())
            .unwrap_err()
            .message
    }

    #[test]
    fn a_group_whose_parents_loop_is_a_stack_overflow_once_a_check_looks_it_up() {
        let mut ex = baseline(&jobrunner());
        list(&mut ex["nodes"]).push(with_over(
            group_of("grp:a", &[]),
            json!({ "parent": "grp:b" }),
        ));
        list(&mut ex["nodes"]).push(with_over(
            group_of("grp:b", &[]),
            json!({ "parent": "grp:a" }),
        ));
        assert_eq!(thrown(&ex), "Maximum call stack size exceeded");
    }

    #[test]
    fn an_edge_with_via_and_an_id_that_is_no_text() {
        let mut ex = baseline(&jobrunner());
        ex["edges"][0]["via"] = json!([f::QUEUE]);
        ex["edges"][0]["id"] = json!(5);
        assert_eq!(thrown(&ex), "id.indexOf is not a function");
        // a list parses as nothing
        ex["edges"][0]["id"] = json!([]);
        assert!(check(&ex).iter().any(|i| i["path"] == "edges[0].id"));
    }

    #[test]
    fn a_sequence_view_with_an_id_that_is_no_text_and_a_frame_that_is_null() {
        let mut ex = baseline(&jobrunner());
        ex["views"][1]["id"] = Value::Null;
        assert_eq!(
            thrown(&ex),
            "Cannot read properties of null (reading 'startsWith')"
        );
        let mut ex = baseline(&jobrunner());
        list(&mut ex["views"][1]["frames"]).push(Value::Null);
        assert_eq!(
            thrown(&ex),
            "Cannot read properties of null (reading 'fromStep')"
        );
    }

    #[test]
    fn a_chain_of_groups_deeper_than_typescripts_stack_is_checked() {
        let mut ex = baseline(&jobrunner());
        let deep = 50_000;
        for n in 0..deep {
            let parent = if n == 0 {
                "repo".to_string()
            } else {
                format!("grp:d{}", n - 1)
            };
            let member = if n + 1 < deep {
                format!("grp:d{}", n + 1)
            } else {
                "grp:d0".to_string()
            };
            let group = with_over(
                group_of(&format!("grp:d{n}"), &[]),
                json!({ "parent": parent, "members": [member] }),
            );
            list(&mut ex["nodes"]).push(group);
        }
        let issues = check(&ex);
        let cycles: Vec<&Value> = issues.iter().filter(|i| i["code"] == "cycle").collect();
        assert_eq!(cycles.len(), 1);
        assert!(message(cycles[0]).starts_with("groups contain each other: grp:d0 -> grp:d1 -> "));
    }
}
