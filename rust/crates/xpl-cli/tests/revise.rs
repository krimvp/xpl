//! Port of `packages/cli/test/revise.test.ts`.
//!
//! `xpl index` and `xpl change` are not ported yet: they run in the TypeScript CLI. The three tests that make
//! `fs.promises.rename` fail with a spy are ignored: Rust has no such spy.

mod common;

use std::fs;
use std::path::Path;
use std::sync::LazyLock;

use common::{
    apply_stdin, build_index, clone_dir, edit_file, git, indexed_copy, invoke, is_match,
    make_temp_dir, read_json, repo_root, write_file, xpl, xpl_json, xpl_ts, InvokeOptions,
    JsonInvocation,
};
use serde_json::{json, Value};
use xpl_cli::requests::{append_request, import_requests, read_requests, Appended};
use xpl_core::{artifact_identity, parse_feedback_request, Explainer, FeedbackStatus};

const EXPLAINER: &str = ".explainer/demo.explainer.json";

fn proposal() -> String {
    format!(
        "{}/packages/cli/test/fixtures/revision-proposal.json",
        repo_root()
    )
}

static DEMO: LazyLock<String> = LazyLock::new(|| {
    let demo = indexed_copy("ts-jobrunner");
    assert_eq!(
        xpl(&demo, &["new", "demo", "--title", "Dispatch guide"]).code,
        0
    );
    let initial = apply_stdin(
        &demo,
        &json!({
            "nodes": [
                {
                    "id": "sym:src/runner.ts#Runner.dispatch",
                    "summary": "Dispatch runs a queued job.",
                    "anchors": [{ "file": "src/runner.ts", "symbol": "Runner.dispatch", "role": "definition" }],
                },
                { "id": "file:src/queue.ts", "summary": "Queue holds pending jobs." },
            ],
            "views": [{
                "id": "view:dispatch",
                "type": "graph",
                "title": "Dispatch",
                "scope": { "root": "repo", "depth": 1 },
                "edgeKinds": [],
                "stubs": { "mode": "none" },
                "include": ["sym:src/runner.ts#Runner.dispatch", "file:src/queue.ts"],
            }],
        }),
        &[],
    );
    assert_eq!(initial.code, 0, "{}{}", initial.out, initial.err);
    assert_eq!(
        apply_stdin(
            &demo,
            &json!({ "nodes": [{ "id": "sym:src/runner.ts#Runner.dispatch", "label": "My dispatch label" }] }),
            &["--actor", "user"],
        )
        .code,
        0
    );
    assert_eq!(xpl(&demo, &["ready", "demo"]).code, 0);
    demo
});

fn reindex(dir: &str) {
    let result = build_index(dir, &[]);
    assert_eq!(result.code, 0, "{}", result.err);
}

fn guide(root: &str) -> Value {
    read_json(root, EXPLAINER)
}

fn identity(root: &str) -> Value {
    let explainer = Explainer(guide(root).as_object().unwrap().clone());
    serde_json::to_value(artifact_identity(&explainer, &common::full_index(root))).unwrap()
}

fn requests(root: &str) -> Vec<Value> {
    read_requests(root)
        .requests
        .iter()
        .map(|r| serde_json::to_value(r).unwrap())
        .collect()
}

fn statuses(root: &str) -> Vec<FeedbackStatus> {
    read_requests(root)
        .requests
        .iter()
        .map(|r| r.outcome.status)
        .collect()
}

fn find<'a>(list: &'a Value, id: &str) -> &'a Value {
    list.as_array()
        .unwrap()
        .iter()
        .find(|item| item["id"] == id)
        .unwrap_or_else(|| panic!("no {id} in {list}"))
}

fn ids(list: &Value) -> Vec<String> {
    list.as_array()
        .unwrap()
        .iter()
        .map(|item| item["id"].as_str().unwrap().to_string())
        .collect()
}

fn scratch(name: &str, value: &Value) -> String {
    write_file(&make_temp_dir(), name, &value.to_string())
}

fn revise(root: &str, args: &[&str]) -> JsonInvocation {
    let mut argv = vec!["revise", "demo"];
    argv.extend_from_slice(args);
    xpl_json(root, &argv)
}

/// `feedback(root, id, elementId)`: a pending `correct` request with the guide's current context.
fn feedback(root: &str, id: &str, element_id: &str) -> Appended {
    let request = json!({
        "id": id,
        "elementId": element_id,
        "kind": "correct",
        "explainer": "demo",
        "note": "Explain this code.",
        "context": identity(root),
        "range": { "file": "src/runner.ts", "fromLine": 20, "toLine": 25, "side": "head" },
    });
    append_request(root, request.as_object().unwrap(), None).unwrap()
}

fn run_id(selection: &JsonInvocation) -> String {
    selection.json["runId"].as_str().unwrap().to_string()
}

/// `reviewed(root)`: a run of `correct-runner` with the first recorded proposal and its decision.
fn reviewed(root: &str) -> String {
    feedback(root, "correct-runner", "sym:src/runner.ts#Runner.dispatch");
    let selection = revise(root, &["--select", "correct-runner"]);
    assert_eq!(selection.code, 0, "{}", selection.out);
    let run = run_id(&selection);
    let recorded: Value = serde_json::from_str(&fs::read_to_string(proposal()).unwrap()).unwrap();
    let file = scratch("proposal.json", &json!([recorded[0]]));
    assert_eq!(
        xpl(
            root,
            &["revise", "demo", "--run", &run, "--proposal", &file]
        )
        .code,
        0
    );
    let choices = scratch(
        "decisions.json",
        &json!([{ "id": "correct-runner", "status": "addressed", "reason": "Checked source." }]),
    );
    assert_eq!(
        xpl(
            root,
            &["revise", "demo", "--run", &run, "--decisions", &choices]
        )
        .code,
        0
    );
    run
}

fn flow_guide() -> String {
    let root = clone_dir(&DEMO);
    let steps: Vec<Value> = ["flow:1", "flow:2"]
        .iter()
        .map(|id| {
            json!({
                "id": id,
                "from": "sym:src/runner.ts#Runner.dispatch",
                "to": "file:src/queue.ts",
                "kind": "call",
                "label": "Take the next job",
                "summary": "The runner takes a queued job.",
                "anchors": [{ "file": "src/runner.ts", "symbol": "Runner.dispatch", "role": "definition" }],
            })
        })
        .collect();
    let tour_steps: Vec<Value> = ["flow:1", "sym:src/runner.ts#Runner.dispatch"]
        .iter()
        .map(|id| json!({ "id": id, "view": "view:flow", "focus": ["flow:1"], "note": "The runner takes a queued job." }))
        .collect();
    let initial = apply_stdin(
        &root,
        &json!({
            "views": [{
                "id": "view:flow",
                "type": "flow",
                "title": "Dispatch flow",
                "participants": ["sym:src/runner.ts#Runner.dispatch", "file:src/queue.ts"],
                "steps": steps,
            }],
            "tours": [
                {
                    "id": "tour:reader",
                    "title": "Reading dispatch",
                    "summary": "Follow dispatch from a queued job to execution.",
                    "steps": tour_steps,
                },
                {
                    "id": "tour:other",
                    "title": "Another reading",
                    "summary": "Compare a separate reading of dispatch.",
                    "steps": [{ "id": "tour:reader/flow:1", "view": "view:flow", "focus": ["flow:1"], "note": "Keep this other reading." }],
                },
            ],
        }),
        &[],
    );
    assert_eq!(initial.code, 0, "{}{}", initial.out, initial.err);
    root
}

// ─── bounds viewer feedback on $selected when changing $container/$target ($include) ────────────

fn bounds_viewer_feedback(
    selected: &str,
    target: &str,
    container: &str,
    include: Option<&str>,
    allowed: bool,
) {
    let root = flow_guide();
    let before = guide(&root);
    let at = "2026-10-04T12:00:00.000Z";
    // The viewer records its open view even when the reader selects just one step.
    let label = if selected == "view:flow" {
        "Dispatch flow"
    } else if selected.starts_with("sym:") {
        "My dispatch label"
    } else {
        "Take the next job"
    };
    let request = parse_feedback_request(&json!({
        "id": "viewer-request",
        "kind": "correct",
        "elementId": selected,
        "at": at,
        "context": identity(&root),
        "note": "Clarify which job the runner takes.",
        "view": "view:flow",
        "label": label,
        "range": { "file": "src/runner.ts", "fromLine": 20, "toLine": 25, "side": "head" },
        "outcome": { "revision": 0, "status": "pending", "reason": "Awaiting an explicit revision pass.", "at": at },
    }))
    .unwrap();
    import_requests(&root, &[request], false).unwrap();
    let mut argv = vec!["--select", "viewer-request"];
    if let Some(include) = include {
        argv.extend_from_slice(&["--include", include]);
    }
    let selection = revise(&root, &argv);
    assert_eq!(selection.code, 0, "{}", selection.out);
    let run = run_id(&selection);
    let patch = if container.starts_with("tour:") {
        json!({ "tours": [{ "id": container, "stepsUpdate": [{ "id": target, "note": "Read only the selected tour step." }] }] })
    } else {
        let mut view = json!({ "id": "view:flow", "type": "flow" });
        if selected == "view:flow" {
            view["title"] = json!("Taking the oldest job");
        }
        view["stepsUpdate"] =
            json!([{ "id": target, "summary": "The runner takes the oldest queued job." }]);
        json!({ "views": [view] })
    };
    let proposed = scratch(
        "proposal.json",
        &json!([{ "id": "viewer-request", "patch": patch }]),
    );
    let review = revise(&root, &["--run", &run, "--proposal", &proposed]);
    assert_eq!(review.code, if allowed { 0 } else { 1 }, "{}", review.out);
    if !allowed {
        assert!(review.json["error"]
            .as_str()
            .unwrap()
            .contains(&format!("changes {container} outside its selected scope")));
        assert_eq!(guide(&root), before);
        assert_eq!(statuses(&root)[0], FeedbackStatus::Pending);
        return;
    }
    let decisions = scratch(
        "decisions.json",
        &json!([{ "id": "viewer-request", "status": "addressed", "reason": "Checked the selected explanation." }]),
    );
    assert_eq!(
        xpl(
            &root,
            &["revise", "demo", "--run", &run, "--decisions", &decisions]
        )
        .code,
        0
    );
    let accepted = revise(&root, &["--run", &run, "--accept"]);
    assert_eq!(accepted.code, 0, "{}", accepted.out);
    let next = guide(&root);
    let flow = find(&next["views"], "view:flow");
    assert_eq!(flow["type"], "flow");
    let summary = |id: &str| {
        if container == "view:flow" && target == id {
            "The runner takes the oldest queued job."
        } else {
            "The runner takes a queued job."
        }
    };
    let steps: Vec<(Value, Value)> = flow["steps"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| (s["id"].clone(), s["summary"].clone()))
        .collect();
    assert_eq!(
        steps,
        [
            (json!("flow:1"), json!(summary("flow:1"))),
            (json!("flow:2"), json!(summary("flow:2"))),
        ]
    );
    assert_eq!(
        flow["title"],
        if selected == "view:flow" {
            "Taking the oldest job"
        } else {
            "Dispatch flow"
        }
    );
    let tours: Vec<Value> = next["tours"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tour| {
            let steps: Vec<Value> = tour["steps"]
                .as_array()
                .unwrap()
                .iter()
                .map(|s| json!([s["id"], s["note"]]))
                .collect();
            json!([tour["id"], steps])
        })
        .collect();
    let reader_note = if container == "tour:reader" {
        "Read only the selected tour step."
    } else {
        "The runner takes a queued job."
    };
    assert_eq!(
        tours,
        [
            json!([
                "tour:reader",
                [
                    ["flow:1", reader_note],
                    [
                        "sym:src/runner.ts#Runner.dispatch",
                        "The runner takes a queued job."
                    ]
                ]
            ]),
            json!([
                "tour:other",
                [["tour:reader/flow:1", "Keep this other reading."]]
            ]),
        ]
    );
}

#[test]
fn bounds_viewer_feedback_on_flow_1_when_changing_view_flow_flow_2() {
    bounds_viewer_feedback("flow:1", "flow:2", "view:flow", None, false);
}

#[test]
fn bounds_viewer_feedback_on_flow_1_when_changing_view_flow_flow_1() {
    bounds_viewer_feedback("flow:1", "flow:1", "view:flow", None, true);
}

#[test]
fn bounds_viewer_feedback_on_view_flow_when_changing_view_flow_flow_2() {
    bounds_viewer_feedback("view:flow", "flow:2", "view:flow", None, true);
}

#[test]
fn bounds_viewer_feedback_on_runner_dispatch_when_changing_view_flow_flow_2_with_include() {
    bounds_viewer_feedback(
        "sym:src/runner.ts#Runner.dispatch",
        "flow:2",
        "view:flow",
        Some("view:flow/flow:2"),
        true,
    );
}

#[test]
fn bounds_viewer_feedback_on_flow_1_when_changing_tour_reader_flow_1() {
    bounds_viewer_feedback("flow:1", "flow:1", "tour:reader", None, false);
}

#[test]
fn bounds_viewer_feedback_on_runner_dispatch_when_changing_tour_reader_runner_dispatch() {
    bounds_viewer_feedback(
        "sym:src/runner.ts#Runner.dispatch",
        "sym:src/runner.ts#Runner.dispatch",
        "tour:reader",
        None,
        false,
    );
}

#[test]
fn bounds_viewer_feedback_on_flow_1_when_changing_tour_reader_flow_1_with_include() {
    bounds_viewer_feedback(
        "flow:1",
        "flow:1",
        "tour:reader",
        Some("tour:reader/flow:1"),
        true,
    );
}

#[test]
fn bounds_viewer_feedback_on_flow_1_when_changing_tour_other_tour_reader_flow_1_with_include() {
    bounds_viewer_feedback(
        "flow:1",
        "tour:reader/flow:1",
        "tour:other",
        Some("tour:reader/flow:1"),
        false,
    );
}

// ─── the other tests ────────────────────────────────────────────────────────────────────────────

#[test]
fn refuses_a_raw_step_removal_when_an_earlier_proposal_moved_that_id_to_another_view() {
    let root = flow_guide();
    let initial = apply_stdin(
        &root,
        &json!({
            "remove": ["tour:reader", "tour:other"],
            "views": [{
                "id": "view:other",
                "type": "flow",
                "title": "Another dispatch flow",
                "participants": ["sym:src/runner.ts#Runner.dispatch", "file:src/queue.ts"],
                "steps": [],
            }],
        }),
        &[],
    );
    assert_eq!(initial.code, 0, "{}{}", initial.out, initial.err);
    let before = guide(&root);
    let flow = find(&before["views"], "view:flow").clone();
    assert_eq!(flow["type"], "flow");
    feedback(&root, "move-step", "view:other");
    let step_request = feedback(&root, "remove-step", "flow:1").request;
    // Normal viewer context qualifies flow:1 in its original owner at selection.
    let mut viewer = serde_json::to_value(&step_request).unwrap();
    viewer["id"] = json!("viewer-remove-step");
    viewer["view"] = json!("view:flow");
    import_requests(&root, &[parse_feedback_request(&viewer).unwrap()], false).unwrap();
    let selection = revise(
        &root,
        &[
            "--select",
            "move-step,viewer-remove-step",
            "--include",
            "view:flow,flow:2",
        ],
    );
    assert_eq!(selection.code, 0, "{}", selection.out);
    let run = run_id(&selection);
    let own_removal = scratch(
        "own-removal.json",
        &json!([{ "id": "viewer-remove-step", "patch": { "remove": ["flow:2"] } }]),
    );
    let permitted = revise(&root, &["--run", &run, "--proposal", &own_removal]);
    assert_eq!(permitted.code, 0, "{}", permitted.out);
    assert_eq!(
        ids(&find(&permitted.json["changes"], "view:flow")["after"]["steps"]),
        ["flow:1"]
    );
    let proposals = json!([
        {
            "id": "move-step",
            "patch": {
                "views": [
                    { "id": "view:flow", "type": "flow", "steps": [flow["steps"][1]] },
                    { "id": "view:other", "type": "flow", "steps": [flow["steps"][0]] },
                ],
            },
        },
        { "id": "viewer-remove-step", "patch": { "remove": ["flow:1"] } },
    ]);
    let file = scratch("proposal.json", &proposals);
    // Establish that the preceding move is independently valid before asserting the refusal.
    let move_only = scratch("move.json", &json!([proposals[0]]));
    let moved = revise(&root, &["--run", &run, "--proposal", &move_only]);
    assert_eq!(moved.code, 0, "{}", moved.out);
    let refused = revise(&root, &["--run", &run, "--proposal", &file]);
    assert_eq!(refused.code, 1, "{}", refused.out);
    assert!(is_match(
        refused.json["error"].as_str().unwrap(),
        "changes flow:1 outside its selected scope"
    ));
    assert_eq!(guide(&root), before);
    assert_eq!(
        statuses(&root),
        [
            FeedbackStatus::Pending,
            FeedbackStatus::Pending,
            FeedbackStatus::Pending
        ]
    );
}

#[test]
fn previews_dependent_proposals_in_order_and_accepts_only_a_valid_chosen_batch() {
    let root = flow_guide();
    let before = guide(&root);
    let flow = find(&before["views"], "view:flow").clone();
    feedback(&root, "add-step", "view:flow");
    feedback(&root, "explain-step", "view:flow");
    let selection = revise(&root, &["--select", "add-step,explain-step"]);
    assert_eq!(selection.code, 0, "{}", selection.out);
    let run = run_id(&selection);
    let rev = |args: &[&str]| {
        let mut argv = vec!["--run", run.as_str()];
        argv.extend_from_slice(args);
        revise(&root, &argv)
    };
    let mut added = flow["steps"][0].clone();
    added["id"] = json!("flow:3");
    added["summary"] = json!("Take a queued job.");
    let mut steps = flow["steps"].as_array().unwrap().clone();
    steps.push(added);
    let batch = scratch(
        "proposal.json",
        &json!([
            { "id": "add-step", "patch": { "views": [{ "id": "view:flow", "type": "flow", "steps": steps }] } },
            {
                "id": "explain-step",
                "patch": { "views": [{ "id": "view:flow", "type": "flow", "stepsUpdate": [{ "id": "flow:3", "summary": "The queue supplies the next pending job." }] }] },
            },
        ]),
    );
    let proposed = rev(&["--proposal", &batch]);
    assert_eq!(proposed.code, 0, "{}", proposed.out);
    assert_eq!(proposed.json["readiness"]["ready"], true);
    let shape: Vec<Value> = proposed.json["proposals"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| json!([p["id"], ids(&p["changes"])]))
        .collect();
    assert_eq!(
        shape,
        [
            json!(["add-step", ["view:flow"]]),
            json!(["explain-step", ["view:flow"]])
        ]
    );
    let change = |i: usize| proposed.json["proposals"][i]["changes"][0].clone();
    assert_eq!(ids(&change(0)["before"]["steps"]), ["flow:1", "flow:2"]);
    assert_eq!(
        ids(&change(0)["after"]["steps"]),
        ["flow:1", "flow:2", "flow:3"]
    );
    assert_eq!(
        change(1)["before"]["steps"][2]["summary"],
        "Take a queued job."
    );
    assert_eq!(
        change(1)["after"]["steps"][2]["summary"],
        "The queue supplies the next pending job."
    );
    let choices = scratch(
        "decisions.json",
        &json!([
            { "id": "add-step", "status": "rejected", "reason": "Do not add this step." },
            { "id": "explain-step", "status": "addressed", "reason": "Explain it." },
        ]),
    );
    let invalid = rev(&["--decisions", &choices]);
    assert_eq!(invalid.code, 1);
    let issues: Vec<Value> = invalid.json["issues"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| json!([i["code"], i["message"]]))
        .collect();
    assert_eq!(
        issues,
        [json!([
            "unknown-id",
            "step flow:3 is not a step of view:flow (its steps: flow:1, flow:2)"
        ])]
    );
    write_file(
        &root,
        ".explainer/choices.json",
        &json!([
            { "id": "add-step", "status": "addressed", "reason": "Add the step." },
            { "id": "explain-step", "status": "addressed", "reason": "Explain it." },
        ])
        .to_string(),
    );
    let reviewed = rev(&["--decisions", ".explainer/choices.json"]);
    assert_eq!(reviewed.code, 0, "{}", reviewed.out);
    assert_eq!(rev(&["--accept"]).code, 0);
    let after = guide(&root);
    let steps: Vec<Value> = find(&after["views"], "view:flow")["steps"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| json!([s["id"], s["summary"]]))
        .collect();
    assert_eq!(
        steps,
        [
            json!(["flow:1", "The runner takes a queued job."]),
            json!(["flow:2", "The runner takes a queued job."]),
            json!(["flow:3", "The queue supplies the next pending job."]),
        ]
    );
}

#[test]
fn retains_the_exact_reviewed_source_and_diff_after_acceptance_and_later_source_edits() {
    let root = clone_dir(&DEMO);
    let run = reviewed(&root);
    let review = revise(&root, &["--run", &run]);
    assert_eq!(
        xpl(&root, &["revise", "demo", "--run", &run, "--accept"]).code,
        0
    );
    edit_file(&root, "src/runner.ts", |text| {
        format!("{text}\n// Later source, outside the accepted snapshot.\n")
    });
    let history = revise(&root, &["--run", &run]);
    assert_eq!(history.code, 0, "{}", history.out);
    assert_eq!(history.json["state"], "done");
    assert_eq!(history.json["changes"], review.json["changes"]);
    assert_eq!(history.json["source"], review.json["source"]);
}

#[test]
fn prints_skipped_user_field_warnings_and_readiness_repair_findings_in_plain_reviews() {
    let root = clone_dir(&DEMO);
    feedback(&root, "correct-runner", "sym:src/runner.ts#Runner.dispatch");
    let selection = revise(&root, &["--select", "correct-runner"]);
    assert_eq!(selection.code, 0, "{}", selection.out);
    let mut recorded: Value =
        serde_json::from_str(&fs::read_to_string(proposal()).unwrap()).unwrap();
    recorded[0]["patch"]["nodes"][0]["summary"] = json!("TODO: explain how dispatch runs a job.");
    let file = scratch("proposal.json", &json!([recorded[0]]));
    let review = xpl(
        &root,
        &[
            "revise",
            "demo",
            "--run",
            &run_id(&selection),
            "--proposal",
            &file,
        ],
    );
    assert_eq!(review.code, 0, "{}{}", review.out, review.err);
    assert!(review.out.contains(
        "warning nodes[0].label [sym:src/runner.ts#Runner.dispatch]: label of sym:src/runner.ts#Runner.dispatch was edited by the user and is kept as it is"
    ), "{}", review.out);
    assert!(review.out.contains("not ready: 1 errors, 0 warnings."));
    assert!(review.out.contains(
        "error sym:src/runner.ts#Runner.dispatch, field summary (todo-left): 1 TODO placeholder left: text nobody has written yet; fix: write what the TODO asks for, check it against the code, and remove the TODO"
    ));
}

#[test]
fn refuses_a_journal_directory_alias_into_source_before_writing_generated_artifacts() {
    let root = clone_dir(&DEMO);
    feedback(&root, "correct-runner", "sym:src/runner.ts#Runner.dispatch");
    let generated = Path::new(&root).join("generated-review");
    fs::create_dir(&generated).unwrap();
    std::os::unix::fs::symlink(&generated, Path::new(&root).join(".explainer/revisions")).unwrap();
    let selection = revise(&root, &["--select", "correct-runner"]);
    assert_eq!(selection.code, 1, "{}", selection.out);
    assert!(is_match(
        selection.json["error"].as_str().unwrap(),
        "aliases repository directory generated-review"
    ));
    assert_eq!(fs::read_dir(&generated).unwrap().count(), 0);
    assert_eq!(statuses(&root)[0], FeedbackStatus::Pending);
}

fn refuses_a_changed_thing_after_review(changed: &str) {
    let root = clone_dir(&DEMO);
    let run = reviewed(&root);
    let saved = requests(&root);
    match changed {
        "artifact" => assert_eq!(
            apply_stdin(
                &root,
                &json!({ "nodes": [{ "id": "file:src/queue.ts", "summary": "Author's newer queue text." }] }),
                &["--actor", "user"],
            )
            .code,
            0
        ),
        "source" => edit_file(&root, "src/runner.ts", |text| format!("\n{text}")),
        _ => {
            write_file(&root, "src/added.ts", "export const added = 1;\n");
        }
    }
    let before_acceptance = guide(&root);
    let refused = invoke(
        &["revise", "demo", "--run", &run, "--accept", "--json"],
        InvokeOptions {
            cwd: Some(root.clone()),
            env: vec![("XPL_SKIP_STALE_CHECK".into(), Some("1".into()))],
            ..InvokeOptions::default()
        },
    );
    assert_eq!(refused.code, 1, "{}", refused.out);
    let error: Value = serde_json::from_str(&refused.out).unwrap();
    assert!(is_match(
        error["error"].as_str().unwrap(),
        "changed since review|does not match the working tree"
    ));
    assert_eq!(guide(&root), before_acceptance);
    assert_eq!(requests(&root), saved);
}

#[test]
fn refuses_a_changed_artifact_after_review_even_with_freshness_skipping_enabled() {
    refuses_a_changed_thing_after_review("artifact");
}

#[test]
fn refuses_a_changed_source_after_review_even_with_freshness_skipping_enabled() {
    refuses_a_changed_thing_after_review("source");
}

#[test]
fn refuses_a_changed_added_file_after_review_even_with_freshness_skipping_enabled() {
    refuses_a_changed_thing_after_review("added-file");
}

#[test]
fn accepts_a_source_location_only_move_with_an_empty_patch_and_byte_identical_prose() {
    let root = clone_dir(&DEMO);
    let before = guide(&root);
    feedback(&root, "move", "sym:src/runner.ts#Runner.dispatch");
    edit_file(&root, "src/runner.ts", |text| format!("\n\n{text}"));
    reindex(&root);
    let selection = revise(&root, &["--select", "move"]);
    assert_eq!(selection.code, 0, "{}", selection.out);
    let counts = &selection.json["resolve"]["counts"];
    assert_eq!(counts["moved"], 1);
    assert_eq!(counts["drifted"], 0);
    assert_eq!(counts["missing"], 0);
    let run = run_id(&selection);
    let patch = scratch("move.json", &json!([{ "id": "move", "patch": {} }]));
    assert_eq!(
        xpl(
            &root,
            &["revise", "demo", "--run", &run, "--proposal", &patch]
        )
        .code,
        0
    );
    let decisions = |reconciliation: Option<&str>| {
        let mut decision =
            json!({ "id": "move", "status": "addressed", "reason": "Same code moved two lines." });
        if let Some(text) = reconciliation {
            decision["reconciliation"] = json!(text);
        }
        scratch("decisions.json", &json!([decision]))
    };
    let unreconciled = revise(&root, &["--run", &run, "--decisions", &decisions(None)]);
    assert_eq!(unreconciled.code, 1);
    assert!(is_match(
        unreconciled.json["error"].as_str().unwrap(),
        "outdated context"
    ));
    let reconciled = decisions(Some(
        "Only blank lines were added; the anchor text is identical.",
    ));
    assert_eq!(
        xpl(
            &root,
            &["revise", "demo", "--run", &run, "--decisions", &reconciled]
        )
        .code,
        0
    );
    assert_eq!(
        xpl(&root, &["revise", "demo", "--run", &run, "--accept"]).code,
        0
    );
    let next = guide(&root);
    let prose = |explainer: &Value| -> Vec<Value> {
        explainer["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|n| json!([n["id"], n["summary"], n["label"], n["provenance"]]))
            .collect()
    };
    assert_eq!(prose(&next), prose(&before));
    assert_eq!(next["views"], before["views"]);
    let start = |explainer: &Value| {
        explainer["nodes"][0]["anchors"][0]["resolved"]["range"]["startLine"]
            .as_i64()
            .unwrap()
    };
    assert_eq!(start(&next), start(&before) + 2);
    assert_eq!(xpl(&root, &["ready", "demo"]).code, 0);
}

#[test]
#[ignore = "makes fs.promises.rename fail at the artifact with a spy; Rust has no such spy"]
fn recovers_interruption_at_artifact_publication_without_applying_or_recording_twice() {}

#[test]
#[ignore = "makes fs.promises.rename fail at the outcomes with a spy; Rust has no such spy"]
fn recovers_interruption_at_outcomes_publication_without_applying_or_recording_twice() {}

#[test]
#[ignore = "makes fs.promises.rename fail at the receipt with a spy; Rust has no such spy"]
fn recovers_interruption_at_receipt_publication_without_applying_or_recording_twice() {}

fn keeps_missing_anchors_pending_until_an_explicit_author_decision(action: &str) {
    let root = clone_dir(&DEMO);
    let initial = apply_stdin(
        &root,
        &json!({
            "concepts": [{
                "id": "concept:ack",
                "label": "Acknowledgement",
                "summary": "Acknowledgement removes the in-flight job.",
                "anchors": [{ "file": "src/queue.ts", "symbol": "Queue.ack", "role": "definition" }],
            }],
        }),
        &[],
    );
    assert_eq!(initial.code, 0, "{}", initial.out);
    feedback(&root, "missing-ack", "concept:ack");
    let before = guide(&root);
    edit_file(&root, "src/queue.ts", |text| {
        text.replacen("async ack(", "async complete(", 1)
    });
    reindex(&root);
    let selection = revise(&root, &["--select", "missing-ack"]);
    assert_eq!(selection.code, 0);
    let missing: Vec<&Value> = selection.json["resolve"]["missing"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| &m["elementId"])
        .collect();
    assert_eq!(missing, [&json!("concept:ack")]);
    let run = run_id(&selection);
    let dir = make_temp_dir();
    let noop = write_file(
        &dir,
        "noop.json",
        &json!([{ "id": "missing-ack", "patch": {} }]).to_string(),
    );
    let choose = |missing: Option<Value>| {
        let mut decision = json!({
            "id": "missing-ack",
            "status": "addressed",
            "reason": "Remove vanished evidence explicitly.",
            "reconciliation": "The method was renamed; this concept is no longer source-linked.",
        });
        if let Some(missing) = missing {
            decision["missing"] = missing;
        }
        write_file(&dir, "decisions.json", &json!([decision]).to_string())
    };
    assert_eq!(
        xpl(
            &root,
            &["revise", "demo", "--run", &run, "--proposal", &noop]
        )
        .code,
        0
    );
    let preview = revise(&root, &["--run", &run, "--decisions", &choose(None)]);
    assert_eq!(preview.json["readiness"]["ready"], false);
    let blocked = revise(&root, &["--run", &run, "--accept"]);
    assert_eq!(blocked.code, 1);
    assert!(is_match(
        blocked.json["error"].as_str().unwrap(),
        "not ready"
    ));
    assert_eq!(statuses(&root)[0], FeedbackStatus::Pending);
    let anchors = if action == "remove" {
        json!([])
    } else {
        json!([{ "file": "src/queue.ts", "symbol": "Queue.complete", "role": "definition" }])
    };
    let remove = write_file(
        &dir,
        "remove.json",
        &json!([{ "id": "missing-ack", "patch": { "concepts": [{ "id": "concept:ack", "anchors": anchors }] } }])
            .to_string(),
    );
    assert_eq!(
        xpl(
            &root,
            &["revise", "demo", "--run", &run, "--proposal", &remove]
        )
        .code,
        0
    );
    let implicit = revise(&root, &["--run", &run, "--decisions", &choose(None)]);
    assert_eq!(implicit.code, 1);
    assert!(is_match(
        implicit.json["error"].as_str().unwrap(),
        "missing anchor on .*: decide "
    ));
    assert_eq!(guide(&root), before);
    let explicit = revise(
        &root,
        &[
            "--run",
            &run,
            "--decisions",
            &choose(Some(json!([{ "id": "concept:ack", "action": action }]))),
        ],
    );
    assert_eq!(explicit.code, 0, "{}", explicit.out);
    assert_eq!(
        xpl(&root, &["revise", "demo", "--run", &run, "--accept"]).code,
        0
    );
    let next = guide(&root);
    assert_eq!(
        next["concepts"][0]["summary"],
        "Acknowledgement removes the in-flight job."
    );
    let repaired = &next["concepts"][0]["anchors"];
    if action == "remove" {
        assert_eq!(repaired, &json!([]));
    } else {
        let shape: Vec<Value> = repaired
            .as_array()
            .unwrap()
            .iter()
            .map(|a| json!([a["file"], a["symbol"], a["resolved"]["status"]]))
            .collect();
        assert_eq!(shape, [json!(["src/queue.ts", "Queue.complete", "ok"])]);
    }
    let outcome = &read_requests(&root).requests[0].outcome;
    assert_eq!(outcome.status, FeedbackStatus::Addressed);
    assert_eq!(outcome.revision, 1);
}

#[test]
fn keeps_missing_anchors_pending_until_an_explicit_author_remove_decision() {
    keeps_missing_anchors_pending_until_an_explicit_author_decision("remove");
}

#[test]
fn keeps_missing_anchors_pending_until_an_explicit_author_reanchor_decision() {
    keeps_missing_anchors_pending_until_an_explicit_author_decision("reanchor");
}

#[test]
fn shows_the_original_base_source_for_a_renamed_file_in_a_change_revision_review() {
    let root = clone_dir(&DEMO);
    let original_source = fs::read_to_string(Path::new(&root).join("src/queue.ts")).unwrap();
    git(&root, &["init", "-b", "main"]);
    git(&root, &["add", "."]);
    git(&root, &["commit", "-m", "base"]);
    let base = git(&root, &["rev-parse", "HEAD"]);
    git(&root, &["mv", "src/queue.ts", "src/jobs.ts"]);
    git(&root, &["commit", "-m", "rename queue"]);
    reindex(&root);
    assert_eq!(
        xpl(&root, &["new", "historical", "--title", "Queue move"]).code,
        0
    );
    // `xpl change` is not ported yet
    let changed = xpl_ts(
        &root,
        &["change", "historical", &format!("{}..HEAD", base.trim())],
    );
    assert_eq!(changed.code, 0, "{}", changed.err);
    let patch = scratch(
        "guide.json",
        &json!({
            "nodes": [{ "id": "file:src/jobs.ts", "summary": "Queue holds pending jobs." }],
            "concepts": [{
                "id": "concept:before-queue",
                "label": "Previous queue",
                "summary": "The queue interface stayed the same when its file moved.",
                "anchors": [{ "file": "src/jobs.ts", "at": "base", "find": "export interface Job {", "role": "definition" }],
            }],
            "views": [{
                "id": "view:queue",
                "type": "graph",
                "title": "Queue file move",
                "scope": { "root": "repo", "depth": 1 },
                "include": ["file:src/jobs.ts"],
                "edgeKinds": [],
                "stubs": { "mode": "none" },
            }],
        }),
    );
    let applied = xpl(&root, &["apply", "historical", &patch]);
    assert_eq!(applied.code, 0, "{}{}", applied.out, applied.err);
    let ready = xpl_json(&root, &["ready", "historical"]);
    assert_eq!(ready.code, 0, "{}", ready.out);
    let request = json!({
        "id": "base-request",
        "elementId": "concept:before-queue",
        "explainer": "historical",
        "kind": "explain",
        "context": ready.json["identity"],
        "range": { "file": "src/jobs.ts", "fromLine": 1, "toLine": 3, "side": "base" },
    });
    append_request(&root, request.as_object().unwrap(), None).unwrap();
    let selected = xpl_json(&root, &["revise", "historical", "--select", "base-request"]);
    assert_eq!(selected.code, 0, "{}", selected.out);
    let source = selected.json["source"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["file"] == "src/jobs.ts" && s["side"] == "base")
        .unwrap();
    assert_eq!(source["text"], original_source.as_str());
}

#[test]
fn refuses_unrelated_edits_and_incomplete_next_artifacts_without_losing_retryable_feedback() {
    let root = clone_dir(&DEMO);
    feedback(&root, "correct-runner", "sym:src/runner.ts#Runner.dispatch");
    let selection = revise(&root, &["--select", "correct-runner"]);
    let run = run_id(&selection);
    let before = guide(&root);
    let outside = scratch(
        "outside.json",
        &json!([{ "id": "correct-runner", "patch": { "nodes": [{ "id": "file:src/queue.ts", "summary": "Unrelated replacement." }] } }]),
    );
    let rejected = revise(&root, &["--run", &run, "--proposal", &outside]);
    assert_eq!(rejected.code, 1);
    assert!(is_match(
        rejected.json["error"].as_str().unwrap(),
        "outside its selected scope"
    ));
    let unfinished = scratch(
        "unfinished.json",
        &json!([{ "id": "correct-runner", "patch": { "nodes": [{ "id": "sym:src/runner.ts#Runner.dispatch", "summary": "TODO: explain dispatch" }] } }]),
    );
    assert_eq!(
        xpl(
            &root,
            &["revise", "demo", "--run", &run, "--proposal", &unfinished]
        )
        .code,
        0
    );
    let decisions = scratch(
        "decisions.json",
        &json!([{ "id": "correct-runner", "status": "addressed", "reason": "Inspect completion blocker." }]),
    );
    let preview = revise(&root, &["--run", &run, "--decisions", &decisions]);
    let codes: Vec<&Value> = preview.json["readiness"]["findings"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|f| f["severity"] == "error")
        .map(|f| &f["code"])
        .collect();
    assert_eq!(codes, [&json!("todo-left")]);
    let refused = revise(&root, &["--run", &run, "--accept"]);
    assert_eq!(refused.code, 1);
    assert!(is_match(
        refused.json["error"].as_str().unwrap(),
        "not ready"
    ));
    assert_eq!(guide(&root), before);
    assert_eq!(statuses(&root)[0], FeedbackStatus::Pending);
}

#[test]
fn reviews_recorded_proposals_and_commits_only_accepted_requests_while_retaining_user_edits_and_prior_artifacts(
) {
    let root = clone_dir(&DEMO);
    let before = guide(&root);
    feedback(&root, "correct-runner", "sym:src/runner.ts#Runner.dispatch");
    feedback(&root, "expand-queue", "file:src/queue.ts");
    let unselected = feedback(&root, "unselected", "file:src/queue.ts").request;
    let selected = revise(&root, &["--select", "correct-runner,expand-queue"]);
    assert_eq!(selected.code, 0, "{}", selected.out);
    let run = run_id(&selected);
    // the text output shows what each reader asked, under the request's id
    let text = xpl(&root, &["revise", "demo", "--run", &run]).out;
    assert_eq!(
        text.split('\n').skip(1).take(4).collect::<Vec<_>>(),
        [
            "correct-runner: current context",
            "  \"Explain this code.\"",
            "expand-queue: current context",
            "  \"Explain this code.\"",
        ]
    );
    let reviewed = revise(&root, &["--run", &run, "--proposal", &proposal()]);
    assert_eq!(reviewed.code, 0, "{}", reviewed.out);
    let change = find(
        &reviewed.json["changes"],
        "sym:src/runner.ts#Runner.dispatch",
    );
    assert_eq!(change["before"]["summary"], "Dispatch runs a queued job.");
    assert_eq!(change["before"]["label"], "My dispatch label");
    assert_eq!(
        change["after"]["summary"],
        "Dispatch leases a worker, runs the job and requeues failures."
    );
    assert_eq!(change["after"]["label"], "My dispatch label");
    let source = reviewed.json["source"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["file"] == "src/runner.ts")
        .unwrap();
    assert!(source["text"].as_str().unwrap().contains("async dispatch"));
    assert_eq!(guide(&root), before);
    let decisions = scratch(
        "decisions.json",
        &json!([
            { "id": "correct-runner", "status": "addressed", "reason": "Checked dispatch against source." },
            { "id": "expand-queue", "status": "rejected", "reason": "Keep the shorter queue explanation." },
        ]),
    );
    let decision_review = revise(&root, &["--run", &run, "--decisions", &decisions]);
    assert_eq!(decision_review.code, 0, "{}", decision_review.out);
    assert_eq!(decision_review.json["readiness"]["ready"], true);
    assert_eq!(
        statuses(&root),
        [
            FeedbackStatus::Pending,
            FeedbackStatus::Pending,
            FeedbackStatus::Pending
        ]
    );
    let added = feedback(&root, "added-during-review", "file:src/queue.ts").request;
    let accepted = revise(&root, &["--run", &run, "--accept"]);
    assert_eq!(accepted.code, 0, "{}", accepted.out);
    let next = guide(&root);
    let dispatch = find(&next["nodes"], "sym:src/runner.ts#Runner.dispatch");
    assert_eq!(
        dispatch["summary"],
        "Dispatch leases a worker, runs the job and requeues failures."
    );
    assert_eq!(dispatch["label"], "My dispatch label");
    assert_eq!(dispatch["provenance"]["userFields"], json!(["label"]));
    assert_eq!(
        find(&next["nodes"], "file:src/queue.ts"),
        find(&before["nodes"], "file:src/queue.ts")
    );
    assert_eq!(
        read_json(&root, accepted.json["previousArtifact"].as_str().unwrap()),
        before
    );
    let saved = read_requests(&root).requests;
    let shape: Vec<(String, FeedbackStatus, i64)> = saved
        .iter()
        .map(|r| (r.id.clone(), r.outcome.status, r.outcome.revision))
        .collect();
    assert_eq!(
        shape,
        [
            ("correct-runner".to_string(), FeedbackStatus::Addressed, 1),
            ("expand-queue".to_string(), FeedbackStatus::Rejected, 1),
            ("unselected".to_string(), FeedbackStatus::Pending, 0),
            (
                "added-during-review".to_string(),
                FeedbackStatus::Pending,
                0
            ),
        ]
    );
    assert_eq!(saved[2], unselected);
    assert_eq!(saved[3], added);
    assert_eq!(
        xpl(&root, &["revise", "demo", "--run", &run, "--accept"]).code,
        0
    );
    assert_eq!(read_requests(&root).requests, saved);
}

#[test]
fn a_later_accepted_revision_preserves_author_text_and_repaired_evidence_while_adding_unedited_detail(
) {
    let root = clone_dir(&DEMO);
    let id = "sym:src/runner.ts#Runner.dispatch";
    assert_eq!(
        apply_stdin(
            &root,
            &json!({
                "nodes": [{
                    "id": id,
                    "summary": "The author checked this queue dispatch.",
                    "anchors": [{ "file": "src/runner.ts", "symbol": "Runner.dispatch", "span": { "from": 0, "to": 1 }, "role": "definition" }],
                }],
            }),
            &["--actor", "user"],
        )
        .code,
        0
    );
    let saved = find(&guide(&root)["nodes"], id).clone();
    feedback(&root, "repair-followup", id);
    let selected = revise(&root, &["--select", "repair-followup"]);
    assert_eq!(selected.code, 0, "{}", selected.out);
    let run = run_id(&selected);
    let file = scratch(
        "proposal.json",
        &json!([{
            "id": "repair-followup",
            "patch": {
                "nodes": [{
                    "id": id,
                    "summary": "Generated replacement.",
                    "anchors": [{ "file": "not-present.ts", "role": "usage" }],
                    "detail": "Dispatch also leases a worker.",
                }],
            },
        }]),
    );
    let preview = revise(&root, &["--run", &run, "--proposal", &file]);
    assert_eq!(preview.code, 0, "{}", preview.out);
    let decisions = scratch(
        "decisions.json",
        &json!([{ "id": "repair-followup", "status": "addressed", "reason": "Added the lease detail and kept author evidence." }]),
    );
    let decided = xpl(
        &root,
        &["revise", "demo", "--run", &run, "--decisions", &decisions],
    );
    assert_eq!(decided.code, 0, "{}{}", decided.out, decided.err);
    let accepted = xpl(&root, &["revise", "demo", "--run", &run, "--accept"]);
    assert_eq!(accepted.code, 0, "{}{}", accepted.out, accepted.err);
    let node = find(&guide(&root)["nodes"], id).clone();
    assert_eq!(node["label"], "My dispatch label");
    assert_eq!(node["summary"], "The author checked this queue dispatch.");
    assert_eq!(node["anchors"], saved["anchors"]);
    assert_eq!(node["detail"], "Dispatch also leases a worker.");
    assert_eq!(
        node["provenance"]["userFields"],
        json!(["label", "summary", "anchors"])
    );
}
