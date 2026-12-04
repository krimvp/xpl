//! Port of `packages/cli/test/service.test.ts`: the repository service lifecycle.
//!
//! The service runs in-process ([`serve`]) and stops when its signal aborts, as in TypeScript.

mod common;
mod service_common;

use std::path::Path;
use std::sync::LazyLock;
use std::time::Duration;

use common::{
    clone_dir, invoke, make_temp_dir, patch_path, read_file, read_json, write_file,
    write_viewer_stub, xpl, xpl_json, InvokeOptions,
};
use serde_json::{json, Value};
use service_common::{
    append, assert_matches, body, demo_with_patch, encode, eventually, get, get_with, map, poll,
    post, quiet_ctx, request, serve, uuid, with_viewer, Running,
};
use std::sync::Arc;
use xpl_cli::errors::CliError;
use xpl_cli::jobs::open_jobs;
use xpl_cli::node_path::join;

static DEMO: LazyLock<String> = LazyLock::new(demo_with_patch);
static VIEWER: LazyLock<String> = LazyLock::new(write_viewer_stub);

fn start(root: &str, extra: &[&str]) -> Running {
    let mut argv = vec!["service", "start", "--port", "0", "--root", root];
    argv.extend_from_slice(extra);
    serve(&argv, with_viewer(None, &VIEWER))
}

fn url(running: &Running, path: &str) -> String {
    format!("{}{}", running.url, path.trim_start_matches('/'))
}

fn is_match(text: &str, pattern: &str) -> bool {
    common::is_match(text, pattern)
}

fn error_text(value: &Value) -> String {
    value["error"].as_str().unwrap_or_default().to_string()
}

fn watch_state(root: &str) -> String {
    std::fs::read_to_string(join(&[root, ".explainer/service/watch.json"]))
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .and_then(|watch| watch["state"].as_str().map(str::to_string))
        .unwrap_or_else(|| "absent".to_string())
}

fn offers_the_discovered_guide_path_when_its_name_collides_with_repository_json(unreadable: bool) {
    let root = clone_dir(&DEMO);
    assert_eq!(
        xpl_json(&root, &["new", "retry.json", "--title", "Retry guide"]).code,
        0
    );
    assert_eq!(
        xpl_json(&root, &["apply", "retry.json", &patch_path()]).code,
        0
    );
    write_file(
        &root,
        "retry.json",
        &read_file(&root, ".explainer/demo.explainer.json"),
    );
    if unreadable {
        write_file(&root, ".explainer/retry.json.explainer.json", "{");
    }
    let mut running = start(&root, &["demo"]);
    let response = get(&url(&running, "/api/watch"));
    assert_eq!(response.status, 200);
    let report = body(&response);
    let guide = report["guides"]
        .as_array()
        .and_then(|guides| guides.iter().find(|g| g["name"] == "retry.json"))
        .expect("the guide");
    assert_matches(
        guide,
        &json!({
            "title": if unreadable { "retry.json" } else { "Job runner" },
            "path": if unreadable { Value::Null } else { json!(".explainer/retry.json.explainer.json") },
            "resolveCommand": format!("xpl resolve --root '{root}' '{root}/.explainer/retry.json.explainer.json' --write"),
            "revisionCommand": format!("xpl revise --root '{root}' '{root}/.explainer/retry.json.explainer.json' --select '<request-id>'"),
        }),
    );
    running.stop();
}

#[test]
fn offers_the_discovered_guide_path_when_its_name_collides_with_repository_json_unreadable_false() {
    offers_the_discovered_guide_path_when_its_name_collides_with_repository_json(false);
}

#[test]
fn offers_the_discovered_guide_path_when_its_name_collides_with_repository_json_unreadable_true() {
    offers_the_discovered_guide_path_when_its_name_collides_with_repository_json(true);
}

fn guards_managed_watch_controls_and_stops_safely(enabled: bool) {
    let root = clone_dir(&DEMO);
    let mut extra = vec!["demo"];
    if enabled {
        extra.push("--watch");
    }
    let mut running = start(&root, &extra);
    let instance = read_json(&root, ".explainer/service/instance.json");
    let attachment = encode(&json!({ "root": root, "guide": ".explainer/demo.explainer.json" }));
    let watch_url = url(&running, "/api/watch");
    let send = |body: &Value, headers: &[(&str, &str)]| {
        let mut all = vec![("Content-Type", "application/json")];
        for (name, value) in headers {
            all.retain(|(n, _)| !n.eq_ignore_ascii_case(name));
            all.push((name, value));
        }
        request(&watch_url, "POST", &all, Some(&body.to_string()))
    };
    let report = get(&watch_url);
    assert_eq!(report.status, 200);
    let initial = body(&report);
    assert_eq!(initial["enabled"], enabled);
    assert_eq!(initial["instanceId"], instance["instanceId"]);
    let pause = json!({ "action": "pause", "instanceId": instance["instanceId"] });
    let with = |action: &str| {
        let mut body = pause.clone();
        body["action"] = json!(action);
        body
    };
    let headers = [("X-Xpl-Attachment", attachment.as_str())];
    assert_eq!(send(&pause, &[]).status, 403);
    assert_eq!(
        send(&pause, &[headers[0], ("Origin", "https://foreign.example")]).status,
        403
    );
    assert_eq!(
        send(&pause, &[headers[0], ("Content-Type", "text/plain")]).status,
        415
    );
    let other = encode(&json!({ "root": root, "guide": ".explainer/other.explainer.json" }));
    assert_eq!(
        send(&pause, &[("X-Xpl-Attachment", other.as_str())]).status,
        409
    );
    let mut old = pause.clone();
    old["instanceId"] = json!("old-instance");
    assert_eq!(send(&old, &headers).status, 409);
    let mut patched = pause.clone();
    patched["patch"] = json!({});
    assert_eq!(send(&patched, &headers).status, 400);
    let paused = send(&pause, &headers);
    assert_eq!(paused.status, if enabled { 200 } else { 409 });
    if enabled {
        assert_matches(
            &body(&paused)["watch"],
            &json!({ "state": "paused", "stale": true }),
        );
        assert_eq!(
            read_json(&root, ".explainer/service/instance.json")["state"],
            "running"
        );
        assert_eq!(send(&with("resume"), &headers).status, 200);
    }
    // Stopping must still work if the attached guide disappeared.
    std::fs::rename(
        join(&[&root, ".explainer/demo.explainer.json"]),
        join(&[&root, ".explainer/moved.explainer.json"]),
    )
    .expect("moved");
    let missing_report = get_with(&watch_url, &headers);
    assert_eq!(missing_report.status, 200);
    let missing = body(&missing_report);
    let guides = missing["guides"].as_array().expect("guides");
    let demo = guides.iter().find(|g| g["name"] == "demo").expect("demo");
    assert_eq!(demo["errors"].as_array().map(Vec::len), Some(1));
    assert!(demo["errors"][0]
        .as_str()
        .is_some_and(|error| error.contains("missing")));
    assert!(guides.iter().any(|g| g["name"] == "moved"));
    if enabled {
        assert_eq!(send(&pause, &headers).status, 200);
        assert_eq!(send(&with("resume"), &headers).status, 200);
    }
    let stopped = send(&with("stop"), &headers);
    assert_eq!(stopped.status, 200);
    assert_eq!(running.done().code, 0);
    assert_eq!(
        xpl_json(&root, &["service", "status"]).json["state"],
        "stopped"
    );
    assert_eq!(
        read_json(&root, ".explainer/service/jobs.json")["jobs"],
        json!([])
    );
    running.stop();
}

#[test]
fn guards_managed_watch_controls_and_stops_safely_watch_enabled_false() {
    guards_managed_watch_controls_and_stops_safely(false);
}

#[test]
fn guards_managed_watch_controls_and_stops_safely_watch_enabled_true() {
    guards_managed_watch_controls_and_stops_safely(true);
}

#[test]
fn retires_an_interrupted_watch_before_recovering_without_watching_and_returns_to_manual_indexes() {
    let root = clone_dir(&DEMO);
    let mut initial = start(&root, &["demo", "--watch"]);
    poll(
        Duration::from_secs(15),
        || watch_state(&root),
        "current".to_string(),
    );
    initial.stop();
    let mut instance = read_json(&root, ".explainer/service/instance.json");
    instance["state"] = json!("running");
    instance["pid"] = json!(2147483647);
    write_file(
        &root,
        ".explainer/service/instance.json",
        &instance.to_string(),
    );
    let mut watch = read_json(&root, ".explainer/service/watch.json");
    watch["state"] = json!("current");
    write_file(&root, ".explainer/service/watch.json", &watch.to_string());
    let mut recovering = start(&root, &["demo", "--recover"]);
    write_file(&root, "README.md", "manual indexing after recovery\n");
    let manual = xpl_json(&root, &["index", "--precise", "off"]).json;
    assert_eq!(
        xpl_json(&root, &["status", "--all"]).json["index"]["commit"],
        manual["commit"]
    );
    let bundle = body(&get(&url(&recovering, "/api/bundle")));
    assert_eq!(bundle["index"]["commit"], manual["commit"]);
    assert_eq!(watch_state(&root), "stopped");
    recovering.stop();
    assert_eq!(
        xpl_json(&root, &["status", "--all"]).json["watch"]["state"],
        "stopped"
    );
}

#[test]
fn pauses_without_interrupting_jobs_then_recovers_the_watched_attachment_and_interrupts_the_old_attempt(
) {
    let root = clone_dir(&DEMO);
    let skill = format!("{root}/chosen-skill");
    let mut initial = start(
        &root,
        &[
            "demo",
            "--watch",
            "--backend",
            "claude",
            "--skill-dir",
            &skill,
            "--job-timeout",
            "17",
        ],
    );
    let current_watch = || read_json(&root, ".explainer/service/watch.json");
    poll(
        Duration::from_secs(15),
        || watch_state(&root),
        "current".to_string(),
    );
    let watch = current_watch();
    let guide = read_file(&root, ".explainer/demo.explainer.json");
    let instance = read_json(&root, ".explainer/service/instance.json");
    let bundle = body(&get(&url(&initial, "/api/bundle")));
    let explainer = xpl_core::Explainer(map(bundle["explainer"].clone()));
    let index: xpl_core::SymbolIndex =
        serde_json::from_value(bundle["index"].clone()).expect("an index");
    let ctx = quiet_ctx(&root, Default::default());
    let request = append(
        &root,
        json!({
            "id": "request-interrupted",
            "elementId": "file:src/queue.ts",
            "kind": "correct",
            "note": "Explain the queued job.",
            "explainer": "demo",
            "context": xpl_core::artifact_identity(&explainer, &index),
        }),
    );
    let instance_id = instance["instanceId"].as_str().expect("an id");
    // Save a genuine running ledger, then restore it with the dead owner as a crash fixture.
    let jobs = open_jobs(
        &ctx,
        instance_id,
        Some(Arc::new(|_, signal, _, _| {
            signal.wait();
            Err(CliError::other("stopped"))
        })),
        None,
    )
    .expect("jobs");
    let job = jobs
        .submit(
            "demo",
            &map(json!({ "id": uuid(), "selectedRequestIds": [request.id] })),
        )
        .expect("a job");
    let id = job["id"].as_str().expect("an id");
    eventually(
        || jobs.get("demo", id).expect("the job")["state"].clone(),
        json!("running"),
    );
    let paused = xpl_json(&root, &["service", "pause"]);
    assert_eq!(paused.code, 0, "{}", paused.err);
    assert_eq!(paused.json["state"], "running");
    assert_eq!(paused.json["watch"]["state"], "paused");
    let saved = jobs.get("demo", id).expect("the job");
    assert_eq!(saved["state"], "running");
    assert_eq!(saved["owner"]["instanceId"], instance["instanceId"]);
    let ledger = read_json(&root, ".explainer/service/jobs.json");
    jobs.close().expect("closed");
    initial.stop();
    let mut dead = instance.clone();
    dead["pid"] = json!(2147483647);
    write_file(&root, ".explainer/service/instance.json", &dead.to_string());
    write_file(&root, ".explainer/service/watch.json", &watch.to_string());
    write_file(&root, ".explainer/service/jobs.json", &ledger.to_string());
    write_file(&root, "README.md", "changed after watched owner exited\n");
    let mut recovered = start(&root, &["--recover", "--watch"]);
    let owner = read_json(&root, ".explainer/service/instance.json");
    assert_ne!(owner["instanceId"], instance["instanceId"]);
    poll(
        Duration::from_secs(15),
        || {
            let watch = current_watch();
            (watch["state"].clone(), watch["instanceId"].clone())
        },
        (json!("current"), owner["instanceId"].clone()),
    );
    let publication = current_watch();
    assert_eq!(
        publication["generation"],
        json!(watch["generation"].as_i64().expect("a generation") + 1)
    );
    assert_ne!(publication["index"]["commit"], watch["index"]["commit"]);
    let attached = body(&get(&url(&recovered, "/api/bundle")));
    assert_eq!(
        attached["server"]["attachment"],
        json!({
            "root": root,
            "guide": ".explainer/demo.explainer.json",
            "instanceId": owner["instanceId"],
            "backend": "claude",
            "backendAvailable": true,
        })
    );
    assert_eq!(attached["index"]["commit"], publication["index"]["commit"]);
    assert_matches(
        &read_json(&root, ".explainer/service/context.json"),
        &json!({ "backend": "claude", "skillDir": skill, "jobTimeout": 17 }),
    );
    let history = body(&get(&url(&recovered, "/api/jobs")));
    let jobs_now = history["jobs"].as_array().expect("jobs");
    assert_eq!(jobs_now.len(), 1);
    let mut expected = ledger["jobs"][0].clone();
    expected["state"] = json!("interrupted");
    expected["error"] = json!("Service interrupted this attempt. Check its progress, then retry.");
    expected["updatedAt"] = jobs_now[0]["updatedAt"].clone();
    assert!(jobs_now[0]["updatedAt"].is_string());
    assert_eq!(jobs_now[0], expected);
    assert_eq!(read_file(&root, ".explainer/demo.explainer.json"), guide);
    assert_eq!(
        read_json(&root, ".explainer/requests.json")[0]["outcome"]["status"],
        "pending"
    );
    recovered.stop();
}

#[test]
fn exposes_local_job_history_but_rejects_submission_without_a_runner_before_selecting_feedback() {
    let root = clone_dir(&DEMO);
    let mut running = start(&root, &["demo"]);
    let history = get(&url(&running, "/api/jobs"));
    assert_eq!(history.status, 200);
    assert_eq!(
        body(&history),
        json!({
            "available": false,
            "reason": "Job runner unavailable. Start the service with --backend claude to use the installed, authenticated Claude Code CLI, or use manual xpl revise.",
            "jobs": [],
        })
    );
    let submission = json!({
        "id": "39a00000-0000-4000-8000-000000000001",
        "selectedRequestIds": ["request-does-not-exist"],
    });
    let jobs_url = url(&running, "/api/jobs");
    let submit = |body: &Value, headers: &[(&str, &str)]| {
        let mut all = vec![("Content-Type", "application/json")];
        for (name, value) in headers {
            all.retain(|(n, _)| !n.eq_ignore_ascii_case(name));
            all.push((name, value));
        }
        request(&jobs_url, "POST", &all, Some(&body.to_string()))
    };
    assert_eq!(
        submit(&submission, &[("Origin", "https://foreign.example")]).status,
        403
    );
    assert_eq!(
        submit(&submission, &[("Content-Type", "text/plain")]).status,
        415
    );
    let mut patched = submission.clone();
    patched["patch"] = json!({});
    assert_eq!(submit(&patched, &[]).status, 400);
    let unavailable = submit(&submission, &[]);
    assert_eq!(unavailable.status, 503);
    assert!(error_text(&body(&unavailable)).contains("manual xpl revise"));
    assert!(!Path::new(&join(&[&root, ".explainer/revisions"])).exists());
    assert_eq!(
        read_json(&root, ".explainer/service/jobs.json")["jobs"],
        json!([])
    );
    let id = submission["id"].as_str().expect("an id");
    assert_eq!(get(&url(&running, &format!("/api/jobs/{id}"))).status, 404);
    assert_eq!(
        post(
            &url(&running, &format!("/api/jobs/{id}/accept")),
            &json!({ "attemptId": "00000000-0000-4000-8000-000000000001", "reviewToken": "unknown" }),
        )
        .status,
        404
    );
    let no_token = post(
        &url(&running, &format!("/api/jobs/{id}/accept")),
        &json!({ "attemptId": "00000000-0000-4000-8000-000000000001" }),
    );
    assert_eq!(no_token.status, 400);
    assert_eq!(
        error_text(&body(&no_token)),
        "Acceptance requires the reviewToken from the inspected review."
    );
    running.stop();
    let mut restarted = start(&root, &[]);
    assert_eq!(body(&get(&url(&restarted, "/api/jobs")))["jobs"], json!([]));
    restarted.stop();
}

#[test]
fn publishes_a_stable_guide_attachment_and_refreshes_its_instance_after_restart() {
    let root = clone_dir(&DEMO);
    let skill = format!("{root}/chosen-skill");
    let mut first = start(
        &root,
        &[
            "demo",
            "--backend",
            "claude",
            "--skill-dir",
            &skill,
            "--job-timeout",
            "17",
        ],
    );
    assert_matches(
        &read_json(&root, ".explainer/service/context.json"),
        &json!({ "skillDir": skill, "jobTimeout": 17 }),
    );
    let reported = xpl(&root, &["service", "status"]);
    assert_eq!(reported.code, 0);
    assert!(reported.out.contains("backend: claude (runner configured)"));
    let bundle = body(&get(&url(&first, "/api/bundle")));
    let instance_id = read_json(&root, ".explainer/service/instance.json")["instanceId"].clone();
    assert_eq!(
        bundle["server"]["attachment"],
        json!({
            "root": root,
            "guide": ".explainer/demo.explainer.json",
            "instanceId": instance_id,
            "backend": "claude",
            "backendAvailable": true,
        })
    );
    let etag = get(&url(&first, "/api/explainer"))
        .headers
        .get("etag")
        .cloned();
    first.stop();
    let mut restarted = start(&root, &[]);
    assert_matches(
        &read_json(&root, ".explainer/service/context.json"),
        &json!({ "skillDir": skill, "jobTimeout": 17 }),
    );
    let bundle = body(&get(&url(&restarted, "/api/bundle")));
    assert_eq!(bundle["server"]["attachment"]["root"], root.as_str());
    assert_eq!(
        bundle["server"]["attachment"]["guide"],
        ".explainer/demo.explainer.json"
    );
    assert_ne!(bundle["server"]["attachment"]["instanceId"], instance_id);
    assert_ne!(
        get(&url(&restarted, "/api/explainer"))
            .headers
            .get("etag")
            .cloned(),
        etag
    );
    restarted.stop();
}

fn reattaches_its_saved_guide_to_the_new_watched_publication(action: &str) {
    let root = clone_dir(&DEMO);
    let published = |instance_id: &Value| {
        poll(
            Duration::from_secs(15),
            || {
                std::fs::read_to_string(join(&[&root, ".explainer/service/watch.json"]))
                    .ok()
                    .and_then(|text| serde_json::from_str::<Value>(&text).ok())
                    .map(|watch| (watch["state"].clone(), watch["instanceId"].clone()))
            },
            Some((json!("current"), instance_id.clone())),
        );
        read_json(&root, ".explainer/service/watch.json")
    };
    let mut first = start(&root, &["demo", "--watch", "--backend", "claude"]);
    let first_id = read_json(&root, ".explainer/service/instance.json")["instanceId"].clone();
    let previous = published(&first_id);
    first.stop();
    assert_eq!(watch_state(&root), "stopped");
    if action == "recover" {
        let mut instance = read_json(&root, ".explainer/service/instance.json");
        instance["state"] = json!("running");
        instance["pid"] = json!(2147483647);
        write_file(
            &root,
            ".explainer/service/instance.json",
            &instance.to_string(),
        );
        write_file(
            &root,
            ".explainer/service/watch.json",
            &previous.to_string(),
        );
    }
    write_file(
        &root,
        "README.md",
        "source changed while watch was stopped\n",
    );
    let mut extra = vec!["--watch"];
    if action == "recover" {
        extra.push("--recover");
    }
    let mut restarted = start(&root, &extra);
    let instance_id = read_json(&root, ".explainer/service/instance.json")["instanceId"].clone();
    assert_ne!(instance_id, first_id);
    let current = published(&instance_id);
    assert_ne!(current["index"]["commit"], previous["index"]["commit"]);
    let attachment = json!({ "root": root, "guide": ".explainer/demo.explainer.json" });
    let response = get_with(
        &url(&restarted, "/api/bundle"),
        &[("X-Xpl-Attachment", &encode(&attachment))],
    );
    assert_eq!(response.status, 200);
    let bundle = body(&response);
    assert_eq!(
        bundle["server"]["attachment"],
        json!({
            "root": root,
            "guide": ".explainer/demo.explainer.json",
            "instanceId": instance_id,
            "backend": "claude",
            "backendAvailable": true,
        })
    );
    assert_eq!(bundle["index"]["commit"], current["index"]["commit"]);
    assert_eq!(
        xpl_json(&root, &["status", "--all"]).json["index"]["commit"],
        current["index"]["commit"]
    );
    restarted.stop();
}

#[test]
fn reattaches_its_saved_guide_to_the_new_watched_publication_after_restart() {
    reattaches_its_saved_guide_to_the_new_watched_publication("restart");
}

#[test]
fn reattaches_its_saved_guide_to_the_new_watched_publication_after_recover() {
    reattaches_its_saved_guide_to_the_new_watched_publication("recover");
}

fn refuses_an_attached_pages_different_field_before_reads_or_writes(field: &str) {
    let root = clone_dir(&DEMO);
    let mut running = start(&root, &["demo"]);
    let mut attachment = json!({ "root": root, "guide": ".explainer/demo.explainer.json" });
    let requests_url = url(&running, "/api/requests");
    assert_eq!(
        get_with(&requests_url, &[("X-Xpl-Attachment", &encode(&attachment))]).status,
        200
    );
    attachment[field] = if field == "root" {
        json!(clone_dir(&DEMO))
    } else {
        json!(".explainer/another.explainer.json")
    };
    let encoded = encode(&attachment);
    for method in ["GET", "POST"] {
        let response = request(
            &requests_url,
            method,
            &[
                ("X-Xpl-Attachment", &encoded),
                ("Content-Type", "application/json"),
            ],
            (method == "POST").then_some(r#"{"elementId":"file:src/queue.ts"}"#),
        );
        assert_eq!(response.status, 409);
        assert_eq!(
            body(&response),
            json!({ "error": "This address serves a different repository or guide. Open that service's own URL." })
        );
    }
    // `URLSearchParams` writes a space as `+`, and `encodeURIComponent` the rest alike
    let bookmark = format!(
        "{}?attachment={}",
        running.url,
        encode(&attachment).replace("%20", "+")
    );
    assert_eq!(get(&bookmark).status, 409);
    assert!(!Path::new(&join(&[&root, ".explainer/requests.json"])).exists());
    running.stop();
}

#[test]
fn refuses_an_attached_pages_different_root_before_reads_or_writes() {
    refuses_an_attached_pages_different_field_before_reads_or_writes("root");
}

#[test]
fn refuses_an_attached_pages_different_guide_before_reads_or_writes() {
    refuses_an_attached_pages_different_field_before_reads_or_writes("guide");
}

#[test]
fn refuses_an_empty_foreign_service_directory_swapped_while_startup_waits_for_ownership() {
    use std::os::unix::fs::PermissionsExt;
    let root = clone_dir(&DEMO);
    let other = clone_dir(&DEMO);
    let dir = join(&[&root, ".explainer/service"]);
    let held = join(&[&root, ".explainer/service-held"]);
    let foreign = join(&[&other, ".explainer/service"]);
    std::fs::create_dir(&dir).expect("a directory");
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    std::fs::create_dir(&foreign).expect("a directory");
    std::fs::create_dir(join(&[&dir, "instance.json.lock"])).expect("a lock");
    let abort = xpl_cli::context::AbortController::new();
    let options = InvokeOptions {
        signal: Some(abort.signal.clone()),
        ..with_viewer(None, &VIEWER)
    };
    let argv: Vec<String> = ["service", "start", "demo", "--root", &root, "--port", "0"]
        .iter()
        .map(|a| (*a).to_string())
        .collect();
    let done = std::thread::spawn(move || {
        let argv: Vec<&str> = argv.iter().map(String::as_str).collect();
        invoke(&argv, options)
    });
    // Startup has checked and prepared this directory, but its ownership transaction is blocked.
    eventually(
        || {
            std::fs::metadata(&dir)
                .map(|m| m.permissions().mode() & 0o777)
                .unwrap_or(0)
        },
        0o700,
    );
    std::thread::sleep(Duration::from_millis(250));
    assert!(!done.is_finished());
    std::fs::rename(&dir, &held).expect("moved");
    std::os::unix::fs::symlink(&foreign, &dir).expect("a link");
    std::fs::remove_dir(join(&[&held, "instance.json.lock"])).expect("released");
    let result = done.join().expect("the command ends");
    assert_eq!(std::fs::read_dir(&foreign).expect("a directory").count(), 0);
    assert_eq!(result.code, 1);
    assert!(result
        .err
        .contains("service artifact path leaves its repository"));
    abort.abort();
}

fn feedback() -> Value {
    json!({
        "id": "held-request",
        "elementId": "file:src/queue.ts",
        "kind": "explain",
        "at": "2026-10-04T12:00:00.000Z",
        "context": null,
        "outcome": {
            "revision": 0,
            "status": "outdated",
            "reason": "Original snapshot unavailable.",
            "at": "2026-10-04T12:00:00.000Z",
        },
        "explainer": "demo",
    })
}

fn rejects_a_requests_symlink_swapped_while_feedback_waits_for_its_lock(sent: Value) {
    let root = clone_dir(&DEMO);
    let other = clone_dir(&DEMO);
    let mut foreign_request = feedback();
    foreign_request["id"] = json!("foreign-request");
    foreign_request["elementId"] = json!("file:src/runner.ts");
    let foreign = json!([foreign_request]).to_string();
    let foreign_path = write_file(&other, ".explainer/requests.json", &foreign);
    let mut running = start(&root, &["demo"]);
    let lock = join(&[&root, ".explainer/requests.json.lock"]);
    std::fs::create_dir(&lock).expect("a lock");
    let requests_url = url(&running, "/api/requests");
    assert_eq!(get(&requests_url).status, 200);
    let pending = {
        let requests_url = requests_url.clone();
        std::thread::spawn(move || post(&requests_url, &sent))
    };
    // Keep the transaction blocked while the POST reaches the existing filesystem lock.
    std::thread::sleep(Duration::from_millis(250));
    assert!(!pending.is_finished());
    std::os::unix::fs::symlink(&foreign_path, join(&[&root, ".explainer/requests.json"]))
        .expect("a link");
    std::fs::remove_dir(&lock).expect("released");
    let response = pending.join().expect("an answer");
    assert_eq!(response.status, 403);
    assert_eq!(
        body(&response),
        json!({ "error": "service artifact path leaves its repository" })
    );
    assert!(
        std::fs::symlink_metadata(join(&[&root, ".explainer/requests.json"]))
            .expect("a link")
            .file_type()
            .is_symlink()
    );
    assert_eq!(read_file(&other, ".explainer/requests.json"), foreign);
    running.stop();
}

#[test]
fn rejects_a_requests_symlink_swapped_while_legacy_feedback_waits_for_its_lock() {
    rejects_a_requests_symlink_swapped_while_feedback_waits_for_its_lock(
        json!({ "elementId": "file:src/queue.ts" }),
    );
}

#[test]
fn rejects_a_requests_symlink_swapped_while_snapshot_bound_feedback_waits_for_its_lock() {
    rejects_a_requests_symlink_swapped_while_feedback_waits_for_its_lock(feedback());
}

#[test]
fn keeps_foreground_root_job_history_attached_when_another_cwd_has_the_same_guide() {
    let root = clone_dir(&DEMO);
    let outside = clone_dir(&DEMO);
    let mut running = serve(
        &["service", "start", "demo", "--root", &root, "--port", "0"],
        with_viewer(Some(&outside), &VIEWER),
    );
    let bundle = get(&url(&running, "/api/bundle"));
    assert_eq!(bundle.status, 200);
    assert_eq!(body(&bundle)["server"]["attachment"]["root"], root.as_str());
    let history = get(&url(&running, "/api/jobs"));
    assert_eq!(history.status, 200);
    assert_matches(&body(&history), &json!({ "available": false, "jobs": [] }));
    running.stop();
}

#[test]
fn resolves_a_repo_relative_pinned_index_from_outside_the_repository_and_persists_its_resolved_path(
) {
    let root = clone_dir(&DEMO);
    let outside = make_temp_dir();
    let name = std::fs::read_dir(join(&[&root, ".explainer"]))
        .expect("a directory")
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .find(|name| is_match(name, r"^index-.+\.json$"))
        .expect("an index");
    let index = join(&[".explainer", &name]);
    let mut running = serve(
        &[
            "service", "start", "demo", "--root", &root, "--index", &index, "--port", "0",
        ],
        with_viewer(Some(&outside), &VIEWER),
    );
    assert_eq!(get(&url(&running, "/api/bundle")).status, 200);
    assert_eq!(
        read_json(&root, ".explainer/service/context.json")["index"],
        join(&[&root, &index]).as_str()
    );
    running.stop();
}

#[test]
fn persists_queued_feedback_before_ownership_becomes_stopped_while_its_request_lock_is_held() {
    let root = clone_dir(&DEMO);
    let mut running = start(&root, &["demo"]);
    let lock = join(&[&root, ".explainer/requests.json.lock"]);
    std::fs::create_dir(&lock).expect("a lock");
    let requests_url = url(&running, "/api/requests");
    assert_eq!(get(&requests_url).status, 200);
    let pending = {
        let requests_url = requests_url.clone();
        std::thread::spawn(move || {
            xpl_cli::server::fetch(
                &requests_url,
                "POST",
                &[("Content-Type", "application/json")],
                Some(&feedback().to_string()),
                Duration::from_secs(60),
            )
        })
    };
    std::thread::sleep(Duration::from_millis(250));
    assert!(!pending.is_finished());
    let record = read_json(&root, ".explainer/service/instance.json");
    let token = format!("Bearer {}", record["token"].as_str().expect("a token"));
    let stop = request(
        &url(&running, "/api/service/stop"),
        "POST",
        &[
            ("Authorization", &token),
            ("Content-Type", "application/json"),
        ],
        Some("{}"),
    );
    assert_eq!(stop.status, 200);
    assert_eq!(
        body(&stop),
        json!({ "instanceId": record["instanceId"], "root": root })
    );
    // Give a premature shutdown time to mark ownership stopped while the writer is still blocked.
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!(
        read_json(&root, ".explainer/service/instance.json")["state"],
        "running"
    );
    std::fs::remove_dir(&lock).expect("released");
    eventually(
        || {
            if read_json(&root, ".explainer/service/instance.json")["state"] != "stopped" {
                return Value::Null;
            }
            read_json(&root, ".explainer/requests.json")
        },
        json!([feedback()]),
    );
    assert_eq!(running.done().code, 0);
    let _ = pending.join();
    running.stop();
}

#[test]
fn identifies_an_exited_owner_and_requires_explicit_recovery_while_preserving_interrupted_records_and_artifacts(
) {
    let root = clone_dir(&DEMO);
    let mut first = start(&root, &["demo"]);
    first.stop();
    let mut old = read_json(&root, ".explainer/service/instance.json");
    let dead = std::process::Command::new("true")
        .spawn()
        .expect("a process");
    let dead_pid = dead.id();
    let _ = dead.wait_with_output();
    old["state"] = json!("running");
    old["pid"] = json!(dead_pid);
    write_file(&root, ".explainer/service/instance.json", &old.to_string());
    let artifact = read_file(&root, ".explainer/demo.explainer.json");
    assert_matches(
        &xpl_json(&root, &["service", "status"]).json,
        &json!({ "state": "interrupted", "instanceId": old["instanceId"] }),
    );
    let refused = invoke(
        &["service", "start", "--json"],
        with_viewer(Some(&root), &VIEWER),
    );
    assert_eq!(refused.code, 1);
    assert!(is_match(
        &error_text(&serde_json::from_str(&refused.out).expect("JSON")),
        "interrupted.*--recover"
    ));
    assert_eq!(read_file(&root, ".explainer/demo.explainer.json"), artifact);
    let mut recovered = start(&root, &["--recover"]);
    let instance_id = old["instanceId"].as_str().expect("an id");
    assert_eq!(
        read_json(
            &root,
            &format!(".explainer/service/interrupted-{instance_id}.json")
        ),
        old
    );
    assert_eq!(
        xpl_json(&root, &["service", "status"]).json["state"],
        "running"
    );
    assert_eq!(read_file(&root, ".explainer/demo.explainer.json"), artifact);
    recovered.stop();
}

#[test]
fn refuses_stop_recovery_for_unverified_live_ownership_and_reports_transaction_locks_without_stealing_them(
) {
    let root = clone_dir(&DEMO);
    let mut running = start(&root, &["demo"]);
    let record = read_json(&root, ".explainer/service/instance.json");
    let mut forged = record.clone();
    forged["token"] = json!("0".repeat(64));
    write_file(
        &root,
        ".explainer/service/instance.json",
        &forged.to_string(),
    );
    assert_eq!(
        xpl_json(&root, &["service", "status"]).json["state"],
        "unavailable"
    );
    assert!(is_match(
        &error_text(&xpl_json(&root, &["service", "stop"]).json),
        "cannot tell which process owns the service"
    ));
    let refused = invoke(
        &["service", "start", "--recover", "--json"],
        with_viewer(Some(&root), &VIEWER),
    );
    assert_eq!(refused.code, 1);
    assert!(is_match(
        &error_text(&serde_json::from_str(&refused.out).expect("JSON")),
        "PID is alive"
    ));
    assert_eq!(get(&url(&running, "/api/bundle")).status, 200);
    write_file(
        &root,
        ".explainer/service/instance.json",
        &record.to_string(),
    );
    running.stop();
    std::fs::create_dir(join(&[&root, ".explainer/service/instance.json.lock"])).expect("a lock");
    assert_matches(
        &xpl_json(&root, &["service", "status"]).json,
        &json!({ "state": "stopped", "ownershipLock": true }),
    );
}

#[test]
fn reattaches_saved_guide_backend_on_restart_and_keeps_canonical_repository_owners_separate() {
    let root = clone_dir(&DEMO);
    let other = clone_dir(&DEMO);
    let alias = join(&[&make_temp_dir(), "alias"]);
    std::os::unix::fs::symlink(&root, &alias).expect("a link");
    let mut first = start(&root, &["demo", "--backend", "claude"]);
    let mut second = start(&other, &["demo"]);
    assert_matches(
        &xpl_json(&alias, &["service", "status"]).json,
        &json!({ "root": root, "url": first.url }),
    );
    let duplicate = invoke(
        &["service", "start", "demo", "--json"],
        with_viewer(Some(&alias), &VIEWER),
    );
    assert_eq!(duplicate.code, 1);
    assert!(is_match(
        &error_text(&serde_json::from_str(&duplicate.out).expect("JSON")),
        "already running"
    ));
    let first_id = xpl_json(&root, &["service", "status"]).json["instanceId"].clone();
    first.stop();
    let mut restarted = start(&root, &[]);
    let status = xpl_json(&root, &["service", "status"]).json;
    assert_matches(
        &status,
        &json!({ "root": root, "guide": ".explainer/demo.explainer.json", "backend": "claude" }),
    );
    assert_ne!(status["instanceId"], first_id);
    assert_matches(
        &xpl_json(&other, &["service", "status"]).json,
        &json!({ "state": "running", "backend": "none", "url": second.url }),
    );
    assert_eq!(get(&url(&second, "/api/bundle")).status, 200);
    restarted.stop();
    second.stop();
}

#[test]
fn refuses_busy_ports_and_missing_or_cross_repository_guide_paths_without_changing_saved_artifacts()
{
    let root = clone_dir(&DEMO);
    let other = clone_dir(&DEMO);
    let mut first = start(&other, &["demo"]);
    let artifact = read_file(&root, ".explainer/demo.explainer.json");
    let port = first.port.to_string();
    let busy = invoke(
        &["service", "start", "demo", "--port", &port, "--root", &root],
        with_viewer(None, &VIEWER),
    );
    assert_eq!(busy.code, 1);
    assert!(is_match(
        &busy.err,
        "already in use; pick another with --port"
    ));
    assert_eq!(
        xpl_json(&root, &["service", "status"]).json["state"],
        "stopped"
    );
    assert!(is_match(
        &error_text(&xpl_json(&root, &["service", "start", "missing"]).json),
        "no guide"
    ));
    let foreign = join(&[&other, ".explainer/demo.explainer.json"]);
    assert!(is_match(
        &error_text(&xpl_json(&root, &["service", "start", &foreign]).json),
        "must stay inside repository"
    ));
    std::os::unix::fs::symlink(&foreign, join(&[&root, ".explainer/linked.explainer.json"]))
        .expect("a link");
    assert!(is_match(
        &error_text(&xpl_json(&root, &["service", "start", "linked"]).json),
        "must stay inside repository"
    ));
    let missing = join(&[&root, "missing"]);
    assert!(is_match(
        &invoke(
            &["service", "status", "--root", &missing],
            InvokeOptions::default()
        )
        .err,
        "is not a directory"
    ));
    assert_eq!(read_file(&root, ".explainer/demo.explainer.json"), artifact);
    first.stop();
}

#[test]
fn refuses_a_guide_replaced_with_another_repositorys_symlink_while_serving() {
    let root = clone_dir(&DEMO);
    let other = clone_dir(&DEMO);
    let mut running = start(&root, &["demo"]);
    std::fs::remove_file(join(&[&root, ".explainer/demo.explainer.json"])).expect("removed");
    std::os::unix::fs::symlink(
        join(&[&other, ".explainer/demo.explainer.json"]),
        join(&[&root, ".explainer/demo.explainer.json"]),
    )
    .expect("a link");
    let response = get(&url(&running, "/api/bundle"));
    assert_eq!(response.status, 403);
    assert_eq!(
        error_text(&body(&response)),
        "service artifact path leaves its repository"
    );
    running.stop();
}

#[test]
fn reports_the_actual_instance_and_context_rejects_duplicates_and_stops_only_its_own_server() {
    let root = clone_dir(&DEMO);
    let mut running = start(&root, &["demo", "--backend", "claude"]);
    let status = xpl_json(&root, &["service", "status"]);
    assert_matches(
        &status.json,
        &json!({
            "ok": true,
            "state": "running",
            "root": root,
            "guide": ".explainer/demo.explainer.json",
            "backend": "claude",
            "url": running.url,
            "pid": std::process::id(),
        }),
    );
    assert!(is_match(
        status.json["instanceId"].as_str().unwrap_or_default(),
        "^[0-9a-f-]{36}$"
    ));
    let record = read_json(&root, ".explainer/service/instance.json");
    let token = record["token"].as_str().expect("a token");
    assert!(!status.out.contains(token));
    let bearer = format!("Bearer {token}");
    assert_eq!(
        request(
            &url(&running, "/api/service/stop"),
            "POST",
            &[
                ("Authorization", &bearer),
                ("Content-Type", "application/json"),
                ("Origin", "http://unrelated.example"),
            ],
            Some("{}"),
        )
        .status,
        403
    );
    let duplicate = invoke(
        &["service", "start", "demo", "--json"],
        with_viewer(Some(&root), &VIEWER),
    );
    assert_eq!(duplicate.code, 1);
    assert!(is_match(
        &error_text(&serde_json::from_str(&duplicate.out).expect("JSON")),
        "already running"
    ));
    assert_eq!(
        request(&url(&running, "/api/service/stop"), "POST", &[], None).status,
        403
    );
    assert_eq!(
        xpl_json(&root, &["service", "stop"]).json["state"],
        "stopped"
    );
    assert_eq!(running.done().code, 0);
    assert_eq!(
        xpl_json(&root, &["service", "status"]).json["state"],
        "stopped"
    );
    running.stop();
}
