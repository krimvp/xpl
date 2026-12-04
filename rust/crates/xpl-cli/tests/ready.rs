//! Port of the `xpl ready` tests of `packages/cli/test/bundle.test.ts` (its `describe("xpl ready")`). The other
//! tests of that file are the bundle command's.
//!
//! `xpl new`, `apply`, `draft` and `validate` are not ported yet: they run in the TypeScript CLI (`xpl_ts`).

mod common;

use std::sync::LazyLock;

use common::{
    bundle_of, clone_dir, indexed_copy, invoke, make_temp_dir_named, patch_path, read_file,
    read_json, write_viewer_stub, xpl_json, xpl_ts, xpl_ts_with, Invocation, InvokeOptions,
};
use serde_json::{json, Value};
use xpl_core::{review_fingerprint, Explainer, IndexModel, SymbolIndex, TextCache};

/// The `demo` explainer of the fixture, completed so that it is ready (bundle.test.ts's `beforeAll`).
static DEMO: LazyLock<String> = LazyLock::new(|| {
    let demo = indexed_copy("ts-jobrunner");
    xpl_ts(&demo, &["new", "demo"]);
    assert_eq!(xpl_ts(&demo, &["apply", "demo", &patch_path()]).code, 0);
    // Complete the old structural example through apply: ready export requires the text status counts.
    let completed = xpl_ts_with(
        &demo,
        &["apply", "demo", "-"],
        Some(
            &json!({
                "nodes": [
                    { "id": "file:src/metrics.ts", "summary": "Counts the jobs completed by workers." },
                    { "id": "file:src/worker.ts", "summary": "Runs the assigned job with a timeout." },
                    { "id": "file:src/queue.ts", "summary": "Stores waiting jobs and schedules retries." },
                ],
                "concepts": [{
                    "id": "concept:retry-policy",
                    "summary": "Each failed attempt doubles the wait before the next one, up to maxRetries; then the job goes to the dead-letter list.",
                }],
                "views": [{
                    "id": "view:dispatch",
                    "type": "sequence",
                    "stepsUpdate": [
                        { "id": "dispatch:1", "summary": "The runner removes the next waiting job." },
                        { "id": "dispatch:2", "summary": "The worker runs the selected job." },
                        { "id": "dispatch:3", "summary": "The queue schedules a failed job for retry." },
                    ],
                }],
                "tours": [{
                    "id": "tour:intro",
                    "summary": "The scheduler sends queued jobs to workers. Failed jobs return to the queue with a delay.",
                    "stepsUpdate": [
                        {
                            "id": "t1",
                            "note": "### Scheduling\n\nScheduling is two files. Metrics counts completed work; the worker runs each job.",
                        },
                        { "id": "t2", "note": "### Failure handling\n\nThe queue retries failed jobs with backoff." },
                    ],
                }],
            })
            .to_string(),
        ),
    );
    assert_eq!(completed.code, 0, "{}", completed.err);
    demo
});

/// `bundle(dir, ...argv)`: `xpl bundle demo <argv> --root <dir>`, in `dir`.
fn bundle(dir: &str, argv: &[&str]) -> Invocation {
    let mut all = vec!["bundle", "demo"];
    all.extend_from_slice(argv);
    all.extend_from_slice(&["--root", dir]);
    in_dir(dir, &all)
}

static VIEWER: LazyLock<String> = LazyLock::new(write_viewer_stub);

/// `invoke(argv, { cwd: dir, env: viewerEnv })`.
fn in_dir(dir: &str, argv: &[&str]) -> Invocation {
    invoke(
        argv,
        InvokeOptions {
            cwd: Some(dir.to_string()),
            env: vec![("XPL_VIEWER_HTML".to_string(), Some(VIEWER.clone()))],
            ..InvokeOptions::default()
        },
    )
}

/// `{ ok: _ok, ...rest }`: the object without the keys named.
fn without(value: &Value, keys: &[&str]) -> Value {
    let mut object = value.as_object().expect("an object").clone();
    for key in keys {
        object.shift_remove(*key);
    }
    Value::Object(object)
}

#[test]
fn opts_into_review_policy_through_ready_and_bundle_without_changing_the_default_export() {
    let dir = clone_dir(&DEMO);
    assert_eq!(
        xpl_json(&dir, &["ready", "demo"]).json["review"],
        json!({ "status": "unchecked", "required": false })
    );
    let required = xpl_json(&dir, &["ready", "demo", "--require-review"]);
    assert_eq!(required.code, 1);
    let review_required = required.json["findings"]
        .as_array()
        .expect("findings")
        .iter()
        .filter(|f| f["code"] == "review-required")
        .count();
    assert_eq!(review_required, 1);
    let out = format!(
        "{}/reviewed.html",
        make_temp_dir_named("xpl-review-policy-")
    );
    let blocked = bundle(&dir, &["-o", &out, "--require-review"]);
    assert_eq!(blocked.code, 1);
    assert!(!std::path::Path::new(&out).exists());
    assert_eq!(bundle(&dir, &["-o", &out]).code, 0);
    let snapshot = bundle_of(&std::fs::read_to_string(&out).expect("the page"));
    let scope = json!({ "content": "all", "source": "repository" });
    let index: SymbolIndex =
        serde_json::from_value(snapshot["index"].clone()).expect("a symbol index");
    let explainer = Explainer(snapshot["explainer"].as_object().expect("a guide").clone());
    let texts = TextCache::new(|path| std::fs::read_to_string(format!("{dir}/{path}")).ok());
    let fingerprint = review_fingerprint(&explainer, &IndexModel::new(index), &texts, &scope)
        .expect("a fingerprint");
    let review = json!({
        "reviewer": "Ada",
        "reviewedAt": "2026-10-04T12:00:00Z",
        "scope": scope,
        "omissions": [],
        "fingerprint": fingerprint,
    });
    let applied = xpl_ts_with(
        &dir,
        &["apply", "demo", "-", "--actor", "user"],
        Some(&json!({ "review": review }).to_string()),
    );
    assert_eq!(applied.code, 0, "{}", applied.err);
    assert_eq!(
        xpl_json(&dir, &["ready", "demo", "--require-review"]).code,
        0
    );
    let exported = bundle(&dir, &["-o", &out, "--require-review"]);
    assert_eq!(exported.code, 0, "{}", exported.err);
    let saved = bundle_of(&std::fs::read_to_string(&out).expect("the page"));
    assert_eq!(
        saved["exportInfo"]["report"]["review"],
        json!({ "status": "reviewed", "required": true })
    );
    assert_eq!(
        saved["files"]["README.md"],
        json!(read_file(&dir, "README.md"))
    );
}

#[test]
fn checks_a_real_untouched_path_draft_without_lint_refuses_html_and_records_machine_findings_before_output(
) {
    let dir = clone_dir(&indexed_copy("ts-jobrunner"));
    let scratch = make_temp_dir_named("xpl-ready-path-");
    let patch = format!("{scratch}/path.json");
    assert_eq!(xpl_ts(&dir, &["new", "path"]).code, 0);
    let drafted = xpl_ts(
        &dir,
        &[
            "draft",
            "path",
            "path",
            "src/runner.ts#Runner.dispatch",
            "-o",
            &patch,
        ],
    );
    assert_eq!(drafted.code, 0, "{}", drafted.err);
    assert_eq!(xpl_ts(&dir, &["apply", "path", &patch]).code, 0);
    assert_eq!(xpl_ts(&dir, &["validate", "path"]).code, 0);
    let checked = xpl_json(
        &dir,
        &["ready", "path", "--note", "This is an unfinished draft."],
    );
    assert_eq!(checked.code, 1);
    assert_eq!(checked.json["ok"], false);
    assert_eq!(checked.json["ready"], false);
    assert_eq!(checked.json["scope"], "workspace");
    assert_eq!(checked.json["decisionNote"], "This is an unfinished draft.");
    // one per TODO the draft writes (the opt after `if (!job) { …; continue }` and the three file boxes included)
    let todo = checked.json["findings"]
        .as_array()
        .expect("findings")
        .iter()
        .filter(|f| f["code"] == "todo-left")
        .count();
    assert_eq!(todo, 39);
    let out = format!("{scratch}/ready.html");
    let exported = in_dir(&dir, &["bundle", "path", "-o", &out, "--json"]);
    assert_eq!(exported.code, 1);
    let report = without(&checked.json, &["ok", "decisionNote"]);
    let readiness = &serde_json::from_str::<Value>(&exported.out).expect("JSON")["readiness"];
    assert_eq!(readiness, &report);
    assert!(!std::path::Path::new(&out).exists());
}

#[test]
fn exports_a_completed_fixture_with_the_same_ready_report_embedded_source_and_provenance() {
    let dir = clone_dir(&DEMO);
    let checked = xpl_json(
        &dir,
        &[
            "ready",
            "demo",
            "--note",
            "The tour leaves helper calls for the code reader.",
        ],
    );
    assert_eq!(checked.code, 0);
    assert_eq!(checked.json["ok"], true);
    assert_eq!(checked.json["ready"], true);
    assert_eq!(checked.json["errors"], 0);
    assert_eq!(checked.json["scope"], "workspace");
    let out = format!(
        "{}/complete.html",
        make_temp_dir_named("xpl-ready-complete-")
    );
    let exported = bundle(
        &dir,
        &[
            "-o",
            &out,
            "--note",
            "The tour leaves helper calls for the code reader.",
        ],
    );
    assert_eq!(exported.code, 0, "{}", exported.err);
    let saved = bundle_of(&std::fs::read_to_string(&out).expect("the page"));
    let report = without(&checked.json, &["ok"]);
    assert_eq!(
        saved["exportInfo"],
        json!({ "status": "ready", "report": report })
    );
    assert_eq!(
        saved["files"]["src/runner.ts"],
        json!(read_file(&dir, "src/runner.ts"))
    );
    assert_eq!(
        saved["explainer"]["nodes"][0]["provenance"],
        read_json(&dir, ".explainer/demo.explainer.json")["nodes"][0]["provenance"]
    );
}
