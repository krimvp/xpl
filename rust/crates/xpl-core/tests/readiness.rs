//! Port of `packages/core/test/readiness.test.ts`. The comparison with TypeScript on recorded calls and on the
//! committed explainers is `readiness_golden.rs`.

mod common;

use common::*;
use serde_json::{json, Value};
use xpl_core::util::{delete_field, set_field};
use xpl_core::{
    artifact_identity, check_readiness, review_fingerprint, Explainer, IndexModel,
    ReadinessOptions, ReadinessReport, ReadinessScope, SymbolKind, TextCache,
};

fn example() -> (World, Explainer) {
    let world = make_world(WorldDecl {
        files: vec![
            file("a.ts").text("export const a = 1;"),
            file("b.ts").text("export const b = 2;"),
        ],
        ..Default::default()
    });
    let a = anchor(
        &world,
        json!({ "file": "a.ts", "role": "definition", "span": { "from": 0, "to": 0 } }),
    );
    let explainer = explainer_with(json!({
        "nodes": [{
            "id": "file:a.ts",
            "kind": "file",
            "parent": "repo",
            "label": "Starting value",
            "summary": "Stores the starting value.",
            "anchors": [a],
            "provenance": stored(&llm()),
        }],
        "views": [view_json("view:values", &["file:a.ts", "file:b.ts"], json!({
            "title": "Values",
            "hidden": ["file:b.ts"],
            "stubs": { "mode": "none" },
        }))],
    }));
    (world, explainer)
}

fn options(scope: ReadinessScope) -> ReadinessOptions {
    ReadinessOptions::new(scope)
}

fn check(explainer: &Explainer, world: &World, options: &ReadinessOptions) -> ReadinessReport {
    check_readiness(explainer, &world.model, &world_texts(world), options).expect("no throw")
}

fn json_of(report: &ReadinessReport) -> Value {
    serde_json::to_value(report).expect("JSON")
}

fn push(explainer: &mut Explainer, list: &str, item: Value) {
    explainer.0[list].as_array_mut().expect("a list").push(item);
}

#[test]
fn needs_the_code_before_the_change_only_of_the_changed_files_a_page_can_show() {
    let (world, mut explainer) = example();
    let base = "c".repeat(40);
    set_field(
        &mut explainer.0,
        "change",
        json!({
            "base": base,
            "head": "d".repeat(40),
            "files": [
                { "path": "a.ts", "status": "modified", "hunks": [] },
                { "path": "site/page.html", "status": "modified", "hunks": [], "excluded": "oversized" },
                { "path": "gone.ts", "status": "deleted", "hunks": [] },
                { "path": "gone.lock", "status": "deleted", "hunks": [], "excluded": "lockfile" },
            ],
        }),
    );
    // a snapshot's reader: the base text of nothing
    let texts = TextCache::with_text_at(|file| world.texts.get(file).cloned(), |_, _| None);
    let report = check_readiness(
        &explainer,
        &world.model,
        &texts,
        &options(ReadinessScope::EmbeddedSnapshot),
    )
    .expect("no throw");
    let messages: Vec<&str> = report
        .findings
        .iter()
        .filter(|f| f.field == "baseFiles")
        .map(|f| f.message.as_str())
        .collect();
    assert_eq!(
        messages,
        [
            "a.ts@base: before-source needed by the change is unavailable.",
            "gone.ts@base: before-source needed by the change is unavailable.",
        ]
    );
}

#[test]
fn a_step_id_without_its_view_slug_is_kept_the_hint_says_so_instead_of_asking_for_a_fix() {
    let (world, mut explainer) = example();
    let view = with_over(
        stored(&sequence_view(
            "view:retry-flow",
            &["file:a.ts", "file:b.ts"],
            vec![],
        )),
        json!({
            "steps": [{
                "id": "retry:1",
                "kind": "call",
                "from": "file:a.ts",
                "to": "file:b.ts",
                "label": "Read b",
                "anchors": [],
            }],
            "title": "The value a reads",
        }),
    );
    push(&mut explainer, "views", view);
    let report = json_of(&check(
        &explainer,
        &world,
        &options(ReadinessScope::Workspace),
    ));
    let found = by_id_field(&report["findings"], "elementId", "retry:1");
    assert_match(
        found,
        &json!({
            "severity": "warning",
            "code": "step",
            "hint": "keep this id, because a tour may point at it (SKILL.md hard rule 8); give new steps ids that start with the view slug",
        }),
    );
}

fn by_id_field<'v>(list: &'v Value, key: &str, id: &str) -> &'v Value {
    list.as_array()
        .expect("a list")
        .iter()
        .find(|entry| entry[key] == id)
        .unwrap_or_else(|| panic!("no {key} {id} in {list}"))
}

#[test]
fn keeps_the_system_map_relationship_check_advisory() {
    let (world, mut explainer) = example();
    push(
        &mut explainer,
        "nodes",
        group_json(
            "grp:app",
            &[],
            json!({ "role": "system", "summary": "The application handles incoming jobs." }),
        ),
    );
    push(
        &mut explainer,
        "nodes",
        group_json(
            "grp:store",
            &[],
            json!({ "role": "database", "summary": "The database stores jobs." }),
        ),
    );
    push(
        &mut explainer,
        "views",
        view_json(
            "view:system",
            &["grp:app", "grp:store"],
            json!({ "title": "System map" }),
        ),
    );
    let report = check(&explainer, &world, &options(ReadinessScope::Workspace));
    assert!(
        report.findings.iter().any(|f| {
            f.severity == xpl_core::IssueSeverity::Warning
                && f.code == "system-map-no-edges"
                && f.element_id == "view:system"
                && f.field == "include"
                && f.message.contains("System map")
                && f.hint.contains("arrows the code shows")
        }),
        "{:?}",
        report.findings
    );
    assert_match(&json_of(&report), &json!({ "ready": true, "errors": 0 }));
}

#[test]
fn reports_review_state_without_changing_ordinary_readiness_explicit_policy_requires_all_current_content(
) {
    let (world, mut explainer) = example();
    let check = |explainer: &Explainer, require_review: bool| {
        json_of(&check(
            explainer,
            &world,
            &ReadinessOptions {
                require_review,
                ..options(ReadinessScope::Workspace)
            },
        ))
    };
    assert_match(
        &check(&explainer, false),
        &json!({ "ready": true, "errors": 0, "review": { "status": "unchecked", "required": false } }),
    );
    assert_match(
        &check(&explainer, true),
        &json!({
            "ready": false,
            "errors": 1,
            "review": { "status": "unchecked", "required": true },
            "findings": [{ "code": "review-required" }],
        }),
    );
    let record = |explainer: &mut Explainer, content: Value| {
        let scope = json!({ "content": content, "source": "anchored" });
        let fingerprint = review_fingerprint(explainer, &world.model, &world_texts(&world), &scope)
            .expect("a fingerprint");
        set_field(
            &mut explainer.0,
            "review",
            json!({
                "reviewer": "Ada",
                "reviewedAt": "2026-10-04T12:00:00Z",
                "scope": scope,
                "omissions": ["Runtime behavior was not exercised."],
                "sourceCommit": world.index.commit,
                "fingerprint": fingerprint,
            }),
        );
    };
    record(&mut explainer, json!(["file:a.ts"]));
    assert_match(
        &check(&explainer, false),
        &json!({ "ready": true, "review": { "status": "reviewed", "required": false } }),
    );
    assert_match(
        &check(&explainer, true),
        &json!({ "ready": false, "errors": 1, "findings": [{ "code": "review-required" }] }),
    );
    record(&mut explainer, json!("all"));
    assert_match(
        &check(&explainer, true),
        &json!({ "ready": true, "errors": 0, "review": { "status": "reviewed", "required": true } }),
    );
    explainer.0["nodes"][0]["summary"] = json!("Stores another starting value.");
    assert_match(
        &check(&explainer, false),
        &json!({ "ready": true, "errors": 0, "review": { "status": "out-of-date", "required": false } }),
    );
    assert_match(
        &check(&explainer, true),
        &json!({ "ready": false, "errors": 1, "review": { "status": "out-of-date", "required": true } }),
    );
}

#[test]
fn leaves_repository_identities_ids_and_code_references_out_of_authored_text_checks() {
    let world = make_world(WorldDecl {
        files: vec![file("TODO.ts").text("export const TODO = 1;")],
        ..Default::default()
    });
    let a = anchor(
        &world,
        json!({ "file": "TODO.ts", "role": "definition", "span": { "from": 0, "to": 0 } }),
    );
    let explainer = explainer_with(json!({
        "repo": { "name": "TODO", "commit": "c1" },
        "nodes": [{
            "id": "file:TODO.ts",
            "kind": "file",
            "parent": "repo",
            "label": "Tasks",
            "summary": "Stores the `TODO` marker.",
            "anchors": [a],
            "provenance": stored(&llm()),
        }],
        "views": [view_json("view:tasks", &["file:TODO.ts"], json!({ "title": "Tasks", "stubs": { "mode": "none" } }))],
    }));
    assert_match(
        &json_of(&check(
            &explainer,
            &world,
            &options(ReadinessScope::EmbeddedSnapshot),
        )),
        &json!({ "ready": true, "errors": 0, "findings": [] }),
    );
}

/// `it.each(["frame", "transition", "audience", "technology"])`.
fn rejects_a_todo_in_text_on_an_otherwise_ready_explanation(field: &str) {
    let (world, mut explainer) = example();
    let mut step = json!({
        "id": "retry:1",
        "from": "file:a.ts",
        "to": "file:a.ts",
        "label": "Try again",
        "kind": "call",
        "summary": "Reads the starting value.",
        "anchors": [],
        "next": [{ "step": "retry:1", "label": "Try again", "kind": "recurse" }],
    });
    if field == "frame" {
        delete_field(step.as_object_mut().expect("a step"), "next");
    }
    let view = with_over(
        stored(&sequence_view("view:retry", &["file:a.ts"], vec![])),
        json!({
            "steps": [step],
            "type": if field == "frame" { "sequence" } else { "flow" },
            "title": "Retry",
            "frames": [{
                "id": "frame:retry",
                "kind": "loop",
                "label": "Retry loop",
                "fromStep": "retry:1",
                "toStep": "retry:1",
            }],
        }),
    );
    push(&mut explainer, "views", view);
    set_field(
        &mut explainer.0,
        "scope",
        json!({ "audience": "For maintainers" }),
    );
    explainer.0["nodes"][0]["tech"] = json!("TypeScript");
    let check = |explainer: &Explainer| {
        check(
            explainer,
            &world,
            &options(ReadinessScope::EmbeddedSnapshot),
        )
    };
    let errors = |report: &ReadinessReport| -> Value {
        json!(report
            .findings
            .iter()
            .filter(|f| f.severity == xpl_core::IssueSeverity::Error)
            .collect::<Vec<_>>())
    };
    assert_eq!(errors(&check(&explainer)), json!([]), "{field}");
    assert!(check(&explainer).ready, "{field}");
    let (element_id, expected_field) = match field {
        "frame" => {
            explainer.0["views"][1]["frames"][0]["label"] = json!("TODO: explain retry loop");
            ("frame:retry", "label")
        }
        "transition" => {
            explainer.0["views"][1]["steps"][0]["next"][0]["label"] =
                json!("TODO: explain condition");
            ("retry:1", "next[0].label")
        }
        "audience" => {
            explainer.0["scope"]["audience"] = json!("TODO: name the audience");
            ("(explainer)", "scope.audience")
        }
        _ => {
            explainer.0["nodes"][0]["tech"] = json!("TODO: name the technology");
            ("file:a.ts", "tech")
        }
    };
    let report = check(&explainer);
    assert_match(&json_of(&report), &json!({ "ready": false, "errors": 1 }));
    assert_eq!(
        errors(&report),
        json!([{
            "severity": "error",
            "code": "todo-left",
            "elementId": element_id,
            "field": expected_field,
            "message": "1 TODO placeholder left: text nobody has written yet",
            "hint": "write what the TODO asks for, check it against the code, and remove the TODO",
        }]),
        "{field}"
    );
}

#[test]
fn rejects_a_todo_in_frame_text_on_an_otherwise_ready_explanation() {
    rejects_a_todo_in_text_on_an_otherwise_ready_explanation("frame");
}

#[test]
fn rejects_a_todo_in_transition_text_on_an_otherwise_ready_explanation() {
    rejects_a_todo_in_text_on_an_otherwise_ready_explanation("transition");
}

#[test]
fn rejects_a_todo_in_audience_text_on_an_otherwise_ready_explanation() {
    rejects_a_todo_in_text_on_an_otherwise_ready_explanation("audience");
}

#[test]
fn rejects_a_todo_in_technology_text_on_an_otherwise_ready_explanation() {
    rejects_a_todo_in_text_on_an_otherwise_ready_explanation("technology");
}

#[test]
fn requires_visible_content_leaving_hidden_nodes_optional() {
    let (world, mut explainer) = example();
    let ready = check(
        &explainer,
        &world,
        &options(ReadinessScope::EmbeddedSnapshot),
    );
    assert_match(
        &json_of(&ready),
        &json!({ "ready": true, "errors": 0, "findings": [] }),
    );
    explainer.0["nodes"][0]["summary"] = json!("");
    let missing = check(
        &explainer,
        &world,
        &ReadinessOptions {
            decision_note: Some("The empty box is intentional.".to_string()),
            ..options(ReadinessScope::EmbeddedSnapshot)
        },
    );
    assert_match(
        &json_of(&missing),
        &json!({
            "ready": false,
            "errors": 1,
            "findings": [{ "code": "required-content", "elementId": "file:a.ts", "field": "summary" }],
            "decisionNote": "The empty box is intentional.",
        }),
    );
}

// a row of a data map shows its field's name and type; the draft writes no text for it
#[test]
fn needs_no_summary_on_a_field_row_of_a_data_map_and_needs_one_on_the_same_field_drawn_as_a_box() {
    let world = make_world(WorldDecl {
        files: vec![file("q.ts").text("export interface Job {\n  id: string;\n}")],
        symbols: vec![
            sym("q.ts#Job", 1, 3).kind(SymbolKind::Interface),
            sym("q.ts#Job.id", 2, 2).kind(SymbolKind::Variable),
        ],
        ..Default::default()
    });
    let symbol_node = |id: &str, summary: &str| {
        let name = id.split('#').nth(1).expect("a symbol id");
        json!({
            "id": id,
            "kind": "symbol",
            "parent": "file:q.ts",
            "label": name,
            "summary": summary,
            "anchors": [anchor(&world, json!({ "file": "q.ts", "symbol": name, "role": "definition" }))],
            "provenance": stored(&llm()),
        })
    };
    let explainer = |box_text: Option<&str>| {
        let mut over = json!({ "title": "What a job holds", "stubs": { "mode": "none" } });
        if let Some(box_text) = box_text {
            over["boxText"] = json!(box_text);
        }
        explainer_with(json!({
            "nodes": [symbol_node("sym:q.ts#Job", "A job waiting to run.")],
            "views": [view_json("view:data", &["sym:q.ts#Job", "sym:q.ts#Job.id"], over)],
        }))
    };
    let missing = |e: &Explainer| -> Vec<String> {
        check(e, &world, &options(ReadinessScope::EmbeddedSnapshot))
            .findings
            .into_iter()
            .filter(|f| f.code == "required-content")
            .map(|f| f.element_id)
            .collect()
    };
    assert_eq!(missing(&explainer(Some("members"))), Vec::<String>::new());
    assert_eq!(missing(&explainer(None)), ["sym:q.ts#Job.id"]);
}

#[test]
fn says_what_to_write_in_the_words_of_what_is_empty_a_tour_summary_is_not_an_element() {
    let (world, mut explainer) = example();
    set_field(
        &mut explainer.0,
        "tours",
        json!([{
            "id": "tour:intro",
            "title": "Intro",
            "steps": [
                { "id": "t1", "view": "view:values", "focus": ["file:a.ts"], "note": "### Values\n\nThe start." },
            ],
            "provenance": stored(&llm()),
        }]),
    );
    let hints: Vec<[String; 2]> = check(
        &explainer,
        &world,
        &options(ReadinessScope::EmbeddedSnapshot),
    )
    .findings
    .into_iter()
    .filter(|f| f.code == "required-content")
    .map(|f| [f.element_id, f.hint])
    .collect();
    assert_eq!(
        hints,
        [[
            "tour:intro".to_string(),
            "write the tour summary with `xpl apply`".to_string()
        ]]
    );
}

#[test]
fn does_not_accept_cached_evidence_when_embedded_source_is_missing() {
    let (world, explainer) = example();
    assert!(
        check(
            &explainer,
            &world,
            &options(ReadinessScope::EmbeddedSnapshot)
        )
        .ready
    );
    let result = check_readiness(
        &explainer,
        &world.model,
        &TextCache::new(|_| None),
        &options(ReadinessScope::EmbeddedSnapshot),
    )
    .expect("no throw");
    assert!(!result.ready);
    assert_match(
        &json_of(&result)["findings"],
        &json!([{ "code": "source-unavailable", "elementId": "file:a.ts" }]),
    );
}

#[test]
fn reports_source_mismatch_even_when_an_unchanged_anchor_still_resolves() {
    let (mut world, explainer) = example();
    world
        .texts
        .insert("b.ts".to_string(), "export const b = 3;".to_string());
    let report = check(
        &explainer,
        &world,
        &options(ReadinessScope::EmbeddedSnapshot),
    );
    assert_match(
        &json_of(&report),
        &json!({
            "ready": false,
            "errors": 1,
            "findings": [{ "code": "source-mismatch", "elementId": "file:b.ts", "field": "source" }],
        }),
    );
}

#[test]
fn separates_reader_warnings_from_blockers_and_records_author_decisions() {
    let (world, mut explainer) = example();
    set_field(&mut explainer.0, "title", json!("run()"));
    let report = check(
        &explainer,
        &world,
        &ReadinessOptions {
            decision_note: Some("The title quotes the operation.".to_string()),
            ..options(ReadinessScope::Workspace)
        },
    );
    assert_match(
        &json_of(&report),
        &json!({
            "ready": true,
            "errors": 0,
            "warnings": 1,
            "findings": [{ "severity": "warning", "code": "code-title" }],
            "decisionNote": "The title quotes the operation.",
        }),
    );
}

#[test]
fn binds_explanation_edits_and_source_manifests_independently_regardless_of_object_key_order_or_index_pruning(
) {
    let (mut world, mut explainer) = example();
    let initial = artifact_identity(&explainer, &world.index);
    let reordered = Explainer(
        explainer
            .0
            .iter()
            .rev()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect(),
    );
    let mut pruned = world.index.clone();
    pruned.files.reverse();
    pruned.symbols.clear();
    pruned.refs.clear();
    pruned.pruned = Some(xpl_core::PrunedCounts {
        files: 2,
        symbols: 0,
        refs: 0,
    });
    assert_eq!(artifact_identity(&reordered, &pruned), initial);
    explainer.0["nodes"][0]["summary"] = json!("Stores the initial value.");
    let edited = artifact_identity(&explainer, &world.index);
    assert_ne!(edited.explainer_hash, initial.explainer_hash);
    assert_eq!(edited.source_hash, initial.source_hash);
    world.index.files[0].hash = "sha256-v2:different".to_string();
    world.model = IndexModel::new(world.index.clone());
    let changed = artifact_identity(&explainer, &world.index);
    assert_eq!(changed.explainer_hash, edited.explainer_hash);
    assert_ne!(changed.source_hash, initial.source_hash);
}
