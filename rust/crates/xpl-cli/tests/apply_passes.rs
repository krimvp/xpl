//! Port of `packages/cli/test/apply-passes.test.ts`: `xpl apply` as the skill uses it after real-repo trials:
//! fixing one step without resending them all, seeing every error of a patch in one run, ids that say what they
//! were probably meant to be, spans on blank lines, and which stream says what.

mod common;

use std::sync::LazyLock;

use common::{
    apply_stdin, clone_dir, indexed_copy, invoke, is_match, patch_path, read_json, write_file, xpl,
    InvokeOptions,
};
use serde_json::{json, Value};

const EXPLAINER: &str = ".explainer/demo.explainer.json";

static DEMO: LazyLock<String> = LazyLock::new(|| {
    let demo = clone_dir(&indexed_copy("ts-jobrunner"));
    assert_eq!(
        xpl(&demo, &["new", "demo", "--title", "Job runner"]).code,
        0
    );
    assert_eq!(xpl(&demo, &["apply", "demo", &patch_path()]).code, 0);
    demo
});

fn find<'a>(list: &'a Value, id: &str) -> &'a Value {
    list.as_array()
        .unwrap()
        .iter()
        .find(|item| item["id"] == id)
        .unwrap()
}

fn ids(list: &Value) -> Vec<String> {
    list.as_array()
        .unwrap()
        .iter()
        .map(|item| item["id"].as_str().unwrap().to_string())
        .collect()
}

fn in_dir(dir: &str) -> InvokeOptions {
    InvokeOptions {
        cwd: Some(dir.to_string()),
        ..InvokeOptions::default()
    }
}

// ─── xpl apply: stepsUpdate ─────────────────────────────────────────────────────────────────────

fn step_update(id: &str, summary: &str) -> Value {
    json!({ "views": [{ "id": "view:dispatch", "type": "sequence", "stepsUpdate": [{ "id": id, "summary": summary }] }] })
}

#[test]
fn fixes_one_steps_summary_and_names_the_step_in_changed() {
    let dir = clone_dir(&DEMO);
    let before = find(&read_json(&dir, EXPLAINER)["views"], "view:dispatch").clone();
    let patch = step_update("dispatch:2", "Leases a worker and runs one attempt.");
    let r = apply_stdin(&dir, &patch, &[]);
    assert_eq!(r.code, 0, "{}", r.out);
    assert_eq!(
        r.out,
        [
            "applied to .explainer/demo.explainer.json (actor llm): 2 ids changed",
            "changed:",
            "  view:dispatch",
            "  dispatch:2",
        ]
        .join("\n")
    );
    let after = find(&read_json(&dir, EXPLAINER)["views"], "view:dispatch").clone();
    assert_eq!(
        after["steps"][1]["summary"],
        "Leases a worker and runs one attempt."
    );
    assert_eq!(after["steps"][0], before["steps"][0]);
    assert_eq!(after["steps"][2], before["steps"][2]);
    assert_eq!(after["frames"], before["frames"]);
    // the same update again changes nothing
    let again = apply_stdin(&dir, &patch, &[]);
    assert!(again.out.contains("no changes"));
}

#[test]
fn an_unknown_step_id_is_a_rejection_that_names_the_steps_on_stdout_exit_1() {
    let dir = clone_dir(&DEMO);
    let r = apply_stdin(&dir, &step_update("dispatch:9", "x"), &[]);
    assert_eq!(r.code, 1);
    assert_eq!(r.err, "");
    assert!(r.out.contains("rejected: 1 error, nothing was applied"));
    assert!(r.out.contains(
        "error   views[0].stepsUpdate[0].id [view:dispatch]: step dispatch:9 is not a step of view:dispatch (its steps: dispatch:1, dispatch:2, dispatch:3)"
    ), "{}", r.out);
}

#[test]
fn is_skipped_like_steps_when_the_user_edited_them_protected_and_exit_1_when_that_is_all() {
    let dir = clone_dir(&DEMO);
    // the user rewrites a step's summary (through the viewer, or --actor user)
    assert_eq!(
        apply_stdin(
            &dir,
            &step_update("dispatch:1", "Mine."),
            &["--actor", "user"]
        )
        .code,
        0
    );
    let view = find(&read_json(&dir, EXPLAINER)["views"], "view:dispatch").clone();
    assert_eq!(view["provenance"]["userFields"], json!(["steps"]));
    let r = apply_stdin(&dir, &step_update("dispatch:1", "Claude's."), &[]);
    assert_eq!(r.code, 1);
    assert!(r.out.contains("nothing was applied"));
    assert!(r.out.contains("view:dispatch"));
    assert_eq!(
        find(&read_json(&dir, EXPLAINER)["views"], "view:dispatch")["steps"][0]["summary"],
        "Mine."
    );
}

// ─── xpl apply: one wave of errors ──────────────────────────────────────────────────────────────

fn bad_patch() -> Value {
    json!({
        "tours": [{
            "id": "tour:talk",
            "title": "Talk",
            "steps": [
                {
                    "id": "t1",
                    "view": "view:dispatch",
                    "focus": ["dispatch:1"],
                    "code": [{ "file": "src/runner.ts", "symbol": "Runner.dispatch", "span": { "from": 0, "to": 999 }, "role": "usage" }],
                },
                { "id": "t2", "view": "view:dispatch", "focus": ["dispatch:9"] },
            ],
        }],
        "concepts": [{ "id": "concept:x", "label": "X", "related": ["concept:retry"] }],
    })
}

#[test]
fn shows_a_bad_span_a_bad_focus_and_a_bad_related_id_in_one_rejection() {
    let dir = clone_dir(&DEMO);
    let r = apply_stdin(&dir, &bad_patch(), &[]);
    assert_eq!(r.code, 1);
    assert!(r.out.contains("rejected: 3 errors, nothing was applied"));
    let errors: Vec<&str> = r
        .out
        .split('\n')
        .filter(|l| l.starts_with("error"))
        .collect();
    assert_eq!(errors.len(), 3);
    // what could not be built first (the span), then what the merged result gets wrong, in explainer order
    assert!(errors[0].contains("tours[0].steps[0].code[0]"));
    assert!(errors[0].contains("outside"));
    assert!(errors[1].contains("concepts[0].related[0]"));
    assert!(errors[1].contains("Did you mean: concept:retry-policy?"));
    assert!(errors[2].contains("tours[0].steps[1].focus[0]"));
    assert!(errors[2].contains("no step dispatch:9 in view:dispatch (its steps: dispatch:1"));
    // nothing was written
    assert_eq!(ids(&read_json(&dir, EXPLAINER)["tours"]), ["tour:intro"]);
    assert!(!ids(&read_json(&dir, EXPLAINER)["concepts"]).contains(&"concept:x".to_string()));
    // the same in JSON: every issue, each with its code
    let json = apply_stdin(&dir, &bad_patch(), &["--json"]);
    let parsed: Value = serde_json::from_str(&json.out).unwrap();
    assert_eq!(parsed["ok"], false);
    assert_eq!(parsed["applied"], false);
    assert!(parsed["error"].as_str().unwrap().contains("3 errors"));
    let codes: Vec<&Value> = parsed["issues"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| &i["code"])
        .collect();
    assert_eq!(
        codes,
        [
            &json!("anchor-invalid"),
            &json!("unknown-id"),
            &json!("unknown-id")
        ]
    );
}

// ─── xpl apply: spans on blank lines ────────────────────────────────────────────────────────────

#[test]
fn applies_and_warns_that_a_span_ending_or_starting_on_a_blank_line_is_probably_off_by_one() {
    let dir = clone_dir(&DEMO);
    // Runner.dispatch: offsets 38..40 are `deadLetter(...)`, a closing brace and a blank line (file line 85)
    let shown = xpl(
        &dir,
        &["show", "src/runner.ts#Runner.dispatch", "--lines", "80-86"],
    );
    assert!(is_match(&shown.out, r"\n85 43│\s*\n"), "{}", shown.out);
    let r = apply_stdin(
        &dir,
        &json!({
            "concepts": [{
                "id": "concept:tail",
                "label": "Tail",
                "anchors": [{ "file": "src/runner.ts", "symbol": "Runner.dispatch", "span": { "from": 40, "to": 43 }, "role": "definition" }],
            }],
        }),
        &[],
    );
    assert_eq!(r.code, 0, "{}", r.out);
    assert!(r.out.contains("applied to"));
    assert!(r.out.contains("issues (0 errors, 1 warning):"));
    assert!(
        is_match(
            &r.out,
            r"warning concepts\[0\]\.anchors\[0\] \[concept:tail\]: span src/runner\.ts#Runner\.dispatch \+40\.\.43 ends on a blank line \(line 85\): probably off by one, the code in it ends at line 84 \(offset 42\)"
        ),
        "{}",
        r.out
    );
    // the anchor is stored as written: the warning is advice, not a change
    let stored = find(&read_json(&dir, EXPLAINER)["concepts"], "concept:tail").clone();
    assert_eq!(
        stored["anchors"][0]["span"],
        json!({ "from": 40, "to": 43 })
    );
}

#[test]
fn stays_quiet_for_spans_on_code() {
    let dir = clone_dir(&DEMO);
    let r = apply_stdin(
        &dir,
        &json!({
            "concepts": [{
                "id": "concept:ok",
                "label": "Ok",
                "anchors": [{ "file": "src/runner.ts", "symbol": "Runner.dispatch", "span": { "from": 34, "to": 36 }, "role": "call-site" }],
            }],
        }),
        &[],
    );
    assert!(!r.out.contains("warning"));
}

// ─── xpl apply: which stream says what ──────────────────────────────────────────────────────────

#[test]
fn a_rejection_is_on_stdout_exit_1_nothing_on_stderr_the_result_of_a_valid_patch_too() {
    let dir = clone_dir(&DEMO);
    let rejected = apply_stdin(&dir, &json!({ "concepts": [{ "id": "concept:x" }] }), &[]);
    assert_eq!(rejected.code, 1);
    assert_eq!(rejected.err, "");
    assert!(is_match(
        &rejected.out,
        "^rejected: 1 error, nothing was applied"
    ));
    let applied = apply_stdin(
        &dir,
        &json!({ "concepts": [{ "id": "concept:x", "label": "X" }] }),
        &[],
    );
    assert_eq!(applied.code, 0);
    assert_eq!(applied.err, "");
    assert!(is_match(&applied.out, "^applied to "));
}

#[test]
fn fatal_errors_are_on_stderr_as_error_with_an_empty_stdout() {
    let dir = clone_dir(&DEMO);
    write_file(&dir, "broken.json", r#"{"concepts": ["#);
    let invalid = invoke(&["apply", "demo", "broken.json"], in_dir(&dir));
    assert_eq!(invalid.code, 1);
    assert_eq!(invalid.out, "");
    assert!(is_match(
        &invalid.err,
        r"^error: patch broken\.json is not valid JSON"
    ));
    let missing = invoke(&["apply", "demo", "nope.json"], in_dir(&dir));
    assert_eq!(missing.code, 1);
    assert_eq!(missing.out, "");
    assert!(is_match(
        &missing.err,
        r"(?m)^error: cannot read patch file .*nope\.json: no such file$"
    ));
    let no_explainer = invoke(&["apply", "nope", "broken.json"], in_dir(&dir));
    assert_eq!(no_explainer.code, 1);
    assert_eq!(no_explainer.out, "");
    assert!(is_match(&no_explainer.err, r#"^error: no guide "nope""#));
    let usage = invoke(&["apply", "demo"], in_dir(&dir));
    assert_eq!(usage.code, 2);
    assert_eq!(usage.out, "");
    assert!(usage.err.contains("error: missing <patch.json|->"));
}

#[test]
fn with_json_everything_fatal_errors_included_is_one_object_on_stdout() {
    let dir = clone_dir(&DEMO);
    write_file(&dir, "broken.json", "{");
    let fatal = invoke(&["apply", "demo", "broken.json", "--json"], in_dir(&dir));
    assert_eq!(fatal.code, 1);
    assert_eq!(fatal.err, "");
    let parsed: Value = serde_json::from_str(&fatal.out).unwrap();
    assert_eq!(parsed["ok"], false);
    assert!(parsed["error"].as_str().unwrap().contains("not valid JSON"));
    let rejected = apply_stdin(
        &dir,
        &json!({ "concepts": [{ "id": "concept:x" }] }),
        &["--json"],
    );
    assert_eq!(rejected.code, 1);
    assert_eq!(rejected.err, "");
    let parsed: Value = serde_json::from_str(&rejected.out).unwrap();
    assert_eq!(parsed["ok"], false);
    assert_eq!(parsed["applied"], false);
}
