//! Port of `packages/cli/test/server.test.ts`: `xpl view` and the routes of its server.
//!
//! `xpl view` runs in-process and stops when its signal aborts, as in TypeScript.

mod common;
mod service_common;

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, LazyLock, Mutex};

use common::{
    bundle_of, clone_dir, edit_file, full_index, invoke, read_file, read_json, write_viewer_stub,
    xpl, xpl_json, InvokeOptions,
};
use serde_json::{json, Value};
use service_common::{
    assert_matches, body, demo_with_patch, encode, get, get_with, request, serve, text,
    with_viewer, Deferred, Running,
};
use xpl_cli::context::{process_env, Io};
use xpl_cli::server::FetchResponse;
use xpl_core::anchors::{collect_anchors, TextCache};
use xpl_core::index_model::IndexModel;
use xpl_core::review::review_fingerprint;
use xpl_core::user_edits::{make_user_edit, EditCollection};
use xpl_core::util::JsonMap;
use xpl_core::{artifact_identity, Explainer, SymbolIndex};

static DEMO: LazyLock<String> = LazyLock::new(demo_with_patch);
static VIEWER: LazyLock<String> = LazyLock::new(write_viewer_stub);

const JSON_HEADERS: &[(&str, &str)] = &[("Content-Type", "application/json")];

/// `xpl view demo --port 0 --no-open --root <dir> ...extra`, in `dir`.
fn serve_view(dir: &str, extra: &[&str]) -> Running {
    let mut argv = vec!["view", "demo", "--port", "0", "--no-open", "--root", dir];
    argv.extend_from_slice(extra);
    serve(&argv, with_viewer(Some(dir), &VIEWER))
}

/// `fetch(url, { method, headers: JSON_HEADERS, body: JSON.stringify(body) })`.
fn send(url: &str, method: &str, body: &Value) -> FetchResponse {
    request(url, method, JSON_HEADERS, Some(&body.to_string()))
}

fn send_text(url: &str, method: &str, body: &str) -> FetchResponse {
    request(url, method, JSON_HEADERS, Some(body))
}

/// `parseBundle(await (await fetch(url)).text())`.
fn parsed(url: &str) -> JsonMap {
    xpl_core::bundle::parse_bundle(&text(&get(url))).expect("a bundle")
}

fn explainer_of(bundle: &JsonMap) -> Explainer {
    match bundle.get("explainer") {
        Some(Value::Object(map)) => Explainer(map.clone()),
        _ => panic!("a bundle has an explainer"),
    }
}

fn index_of(bundle: &JsonMap) -> SymbolIndex {
    serde_json::from_value(bundle["index"].clone()).expect("an index")
}

fn identity_of(bundle: &JsonMap) -> Value {
    serde_json::to_value(artifact_identity(&explainer_of(bundle), &index_of(bundle))).expect("JSON")
}

fn find<'a>(list: &'a Value, id: &str) -> &'a Value {
    list.as_array()
        .and_then(|items| items.iter().find(|item| item["id"] == id))
        .unwrap_or_else(|| panic!("no {id}"))
}

fn ids(list: &Value) -> Vec<Value> {
    list.as_array()
        .map(|items| items.iter().map(|item| item["id"].clone()).collect())
        .unwrap_or_default()
}

fn keys(files: &Value) -> Vec<String> {
    let mut names: Vec<String> = files
        .as_object()
        .map(|files| files.keys().cloned().collect())
        .unwrap_or_default();
    names.sort();
    names
}

fn apply_stdin(dir: &str, patch: &Value, more: &[&str]) -> common::Invocation {
    let mut argv = vec!["apply", "demo", "-"];
    argv.extend_from_slice(more);
    invoke(
        &argv,
        InvokeOptions {
            cwd: Some(dir.to_string()),
            stdin: Some(patch.to_string()),
            ..InvokeOptions::default()
        },
    )
}

fn real(dir: &str) -> String {
    std::fs::canonicalize(dir)
        .expect("a path")
        .to_string_lossy()
        .into_owned()
}

/// A raw HTTP/1.1 exchange, for what `fetch` will not send: the status code of the answer.
fn raw_status(port: u16, head: &str, body: Option<Vec<u8>>) -> u16 {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("a connection");
    stream.write_all(head.as_bytes()).expect("the head");
    let writer = body.map(|body| {
        let mut stream = stream.try_clone().expect("a stream");
        // The server answers while the body is still being sent, then closes: a failed write is expected.
        std::thread::spawn(move || {
            let _ = stream.write_all(&body);
        })
    });
    let mut seen = Vec::new();
    let mut buffer = [0u8; 1024];
    while !seen.windows(2).any(|w| w == b"\r\n") {
        match stream.read(&mut buffer) {
            Ok(0) | Err(_) => break,
            Ok(n) => seen.extend_from_slice(&buffer[..n]),
        }
    }
    let _ = stream.shutdown(std::net::Shutdown::Both);
    if let Some(writer) = writer {
        let _ = writer.join();
    }
    let line = String::from_utf8_lossy(&seen);
    line.split(' ')
        .nth(1)
        .and_then(|code| code.parse().ok())
        .unwrap_or(0)
}

#[test]
fn serves_the_shared_catalog_and_exact_path_read_only_previews_without_changing_the_attachment() {
    let dir = clone_dir(&DEMO);
    assert_eq!(
        xpl(&dir, &["new", "retry.json", "--title", "Retry guide"]).code,
        0
    );
    std::fs::copy(
        format!("{dir}/.explainer/demo.explainer.json"),
        format!("{dir}/retry.json"),
    )
    .expect("copied");
    let mut view = serve_view(&dir, &[]);
    let url = view.base();
    let current = parsed(&format!("{url}/api/bundle"));
    let attachment = encode(&current["server"]["attachment"]);
    let headers = [("X-Xpl-Attachment", attachment.as_str())];
    let response = get_with(&format!("{url}/api/guides"), &headers);
    assert_eq!(response.status, 200);
    let cli = xpl_json(&dir, &["guides"]);
    assert_eq!(
        body(&response),
        json!({ "guides": cli.json["guides"], "errors": cli.json["errors"] })
    );
    let preview_response = get_with(&format!("{url}/api/guides?id=retry.json"), &headers);
    assert_eq!(preview_response.status, 200);
    let preview = xpl_core::bundle::parse_bundle(&text(&preview_response)).expect("a bundle");
    assert_eq!(preview["explainer"]["title"], "Retry guide");
    assert!(!preview.contains_key("server"));
    assert_eq!(
        preview["readOnlyGuide"]["stopCommand"],
        format!("xpl service stop --root '{dir}'").as_str()
    );
    assert!(preview["readOnlyGuide"]["command"]
        .as_str()
        .is_some_and(|command| command.contains(".explainer/retry.json.explainer.json")));
    let page = bundle_of(&text(&get(&format!("{url}/?guide=retry.json"))));
    assert_eq!(page["explainer"]["title"], "Retry guide");
    assert!(!page.contains_key("server"));
    let after = parsed(&format!("{url}/api/bundle"));
    assert_eq!(after["server"], current["server"]);
    assert_eq!(after["explainer"]["title"], current["explainer"]["title"]);
    assert_eq!(
        get(&format!("{url}/api/guides?id=../retry.json")).status,
        404
    );
    let mut different = current["server"]["attachment"].clone();
    different["guide"] = json!("different");
    assert_eq!(
        get_with(
            &format!("{url}/api/guides"),
            &[("X-Xpl-Attachment", &encode(&different))]
        )
        .status,
        409
    );
    assert_eq!(
        send_text(&format!("{url}/api/guides"), "POST", "{}").status,
        405
    );
    view.stop();
}

#[test]
fn version_checks_bounded_edits_and_persists_undo_without_replacing_concurrent_fields() {
    let dir = clone_dir(&DEMO);
    let mut view = serve_view(&dir, &[]);
    let url = view.base();
    let snapshot = || parsed(&format!("{url}/api/bundle"));
    let initial = snapshot();
    let after = match json!({ "summary": "Corrected runner summary." }) {
        Value::Object(map) => map,
        _ => unreachable!(),
    };
    let edit = make_user_edit(
        &explainer_of(&initial),
        &IndexModel::new(index_of(&initial)),
        EditCollection::Nodes,
        "file:src/runner.ts",
        &after,
    )
    .expect("an edit");
    let edit_id = edit.id.clone();
    let edit = edit.to_value();
    let attachment = json!({ "root": real(&dir), "guide": ".explainer/demo.explainer.json" });
    let put = |version: &Value, edits: &Value, expected: Option<&Value>| {
        let encoded = expected.map(encode);
        let mut headers = vec![("Content-Type", "application/json")];
        if let Some(encoded) = &encoded {
            headers.push(("X-Xpl-Attachment", encoded));
        }
        request(
            &format!("{url}/api/edits"),
            "PUT",
            &headers,
            Some(&json!({ "version": version, "edits": edits }).to_string()),
        )
    };
    let summary = || {
        find(
            &read_json(&dir, ".explainer/demo.explainer.json")["nodes"],
            &edit_id,
        )
        .clone()
    };
    let version = identity_of(&initial);
    let saved = put(&version, &json!([edit]), Some(&attachment));
    assert_eq!(saved.status, 200);
    let inverse = body(&saved)["inverse"].clone();
    assert_eq!(summary()["summary"], "Corrected runner summary.");
    let saved_version = identity_of(&snapshot());
    let mut copy = attachment.clone();
    copy["root"] = json!(format!("{}-copy", real(&dir)));
    let mut other = attachment.clone();
    other["guide"] = json!("other");
    for wrong in [copy, other] {
        let refused = put(&saved_version, &inverse, Some(&wrong));
        assert_eq!(refused.status, 409);
        assert_matches(
            &body(&refused),
            &json!({ "error": "This address serves a different repository or guide. Open that service's own URL." }),
        );
    }
    assert_eq!(put(&saved_version, &inverse, None).status, 400);
    assert_eq!(summary()["summary"], "Corrected runner summary.");
    assert_eq!(put(&version, &json!([edit]), Some(&attachment)).status, 409);
    assert_eq!(
        apply_stdin(
            &dir,
            &json!({ "nodes": [{ "id": edit_id, "detail": "Concurrent detail." }] }),
            &["--actor", "user"],
        )
        .code,
        0
    );
    let current = snapshot();
    let undo = put(&identity_of(&current), &inverse, Some(&attachment));
    assert_eq!(undo.status, 200);
    let disk = summary();
    assert_eq!(disk["detail"], "Concurrent detail.");
    // `initial.explainer.nodes.find(...)?.summary`: a structural node may not be stored at all
    let stored = initial["explainer"]["nodes"]
        .as_array()
        .and_then(|nodes| nodes.iter().find(|node| node["id"] == edit_id.as_str()))
        .and_then(|node| node.get("summary"));
    assert_eq!(disk.get("summary"), stored);
    let restored = snapshot();
    let mut llm = edit.clone();
    llm["after"] = json!({ "provenance": { "origin": "llm" } });
    assert_eq!(
        put(&identity_of(&restored), &json!([llm]), Some(&attachment)).status,
        400
    );
    view.stop();
}

#[test]
fn records_and_removes_author_reviews_on_disk_rejects_stale_inspected_content_and_embeds_broad_evidence(
) {
    let dir = clone_dir(&DEMO);
    let mut view = serve_view(&dir, &[]);
    let url = view.base();
    let initial = parsed(&format!("{url}/api/export"));
    let scope = json!({ "content": "all", "source": "repository" });
    // Repository review reads every indexed file, including source not referenced by a diagram.
    let texts = TextCache::new(|path: &str| std::fs::read_to_string(format!("{dir}/{path}")).ok());
    let fingerprint = review_fingerprint(
        &explainer_of(&initial),
        &IndexModel::new(index_of(&initial)),
        &texts,
        &scope,
    )
    .expect("a fingerprint");
    let review = json!({
        "reviewer": "Ada",
        "reviewedAt": "2026-10-04T12:00:00Z",
        "scope": scope,
        "omissions": ["No runtime tests were run."],
        "fingerprint": fingerprint,
    });
    let put = |body: &Value| send(&format!("{url}/api/review"), "PUT", body);
    let mut stored = review.clone();
    stored["sourceCommit"] = initial["index"]["commit"].clone();
    let saved = put(&json!({ "review": review }));
    assert_eq!(saved.status, 200);
    assert_eq!(
        read_json(&dir, ".explainer/demo.explainer.json")["review"],
        stored
    );
    let exported = parsed(&format!("{url}/api/export"));
    assert_eq!(
        exported["exportInfo"]["report"]["review"],
        json!({ "status": "reviewed", "required": false })
    );
    assert_eq!(
        exported["files"]["README.md"],
        read_file(&dir, "README.md").as_str()
    );
    let edited = send(
        &format!("{url}/api/views/view:overview"),
        "PUT",
        &json!({ "title": "Edited after inspection" }),
    );
    assert_eq!(edited.status, 200);
    let stale = put(&json!({ "review": review }));
    assert_eq!(stale.status, 400);
    assert_matches(
        &body(&stale),
        &json!({ "issues": [{ "code": "review", "path": "review.fingerprint" }] }),
    );
    assert_eq!(
        read_json(&dir, ".explainer/demo.explainer.json")["review"],
        stored
    );
    assert_eq!(
        put(&json!({ "review": null, "title": "Bypass user patch" })).status,
        400
    );
    assert_eq!(put(&json!({ "review": null })).status, 200);
    assert!(read_json(&dir, ".explainer/demo.explainer.json")
        .get("review")
        .is_none());
    view.stop();
}

#[test]
fn refuses_review_writes_when_a_live_guide_is_replaced_by_an_external_symlink() {
    let dir = clone_dir(&DEMO);
    let outside = clone_dir(&DEMO);
    let mut view = serve_view(&dir, &[]);
    let guide = ".explainer/demo.explainer.json";
    let before = read_file(&outside, guide);
    // A valid clear would normally write this guide; the repository fence must run first.
    std::fs::remove_file(format!("{dir}/{guide}")).expect("removed");
    std::os::unix::fs::symlink(format!("{outside}/{guide}"), format!("{dir}/{guide}"))
        .expect("a link");
    let response = send(
        &format!("{}/api/review", view.base()),
        "PUT",
        &json!({ "review": null }),
    );
    assert_eq!(response.status, 403);
    assert_matches(
        &body(&response),
        &json!({ "error": "service artifact path leaves its repository" }),
    );
    assert_eq!(read_file(&outside, guide), before);
    assert_eq!(read_file(&dir, guide), before);
    view.stop();
}

#[test]
fn export_snapshots_include_source_behind_stubs_and_check_current_workspace_hashes() {
    let dir = clone_dir(&DEMO);
    let mut view = serve_view(&dir, &[]);
    let url = view.base();
    let stale_of = |report: &Value| -> Vec<Value> {
        report["findings"]
            .as_array()
            .map(|findings| {
                findings
                    .iter()
                    .filter(|f| f["code"] == "stale-index")
                    .cloned()
                    .collect()
            })
            .unwrap_or_default()
    };
    let before = parsed(&format!("{url}/api/export"));
    assert_eq!(before["exportInfo"]["report"]["scope"], "workspace");
    assert_eq!(
        stale_of(&before["exportInfo"]["report"]),
        Vec::<Value>::new()
    );
    assert_eq!(
        before["files"]["src/main.ts"],
        read_file(&dir, "src/main.ts").as_str()
    );
    assert_eq!(
        keys(&before["files"]),
        [
            "config/default.yaml",
            "src/bus.ts",
            "src/main.ts",
            "src/metrics.ts",
            "src/queue.ts",
            "src/runner.ts",
            "src/worker.ts",
            "test/retry.test.ts",
        ]
    );
    edit_file(&dir, "src/queue.ts", |text| {
        text.replacen("Date.now() + delayMs", "Date.now() + delayMs + 7", 1)
    });
    let after = parsed(&format!("{url}/api/export"));
    assert_matches(
        &after["exportInfo"]["report"],
        &json!({ "ready": false, "scope": "workspace" }),
    );
    let stale = stale_of(&after["exportInfo"]["report"]);
    assert_matches(
        &json!(stale),
        &json!([{ "severity": "error", "field": "index" }]),
    );
    assert!(stale[0]["hint"]
        .as_str()
        .is_some_and(|hint| hint.contains("xpl index")));
    assert!(after["files"]["src/queue.ts"]
        .as_str()
        .is_some_and(|text| text.contains("Date.now() + delayMs + 7")));
    view.stop();
}

#[test]
fn keeps_a_viewer_edit_and_its_ownership_while_cli_apply_waits_for_stdin() {
    let dir = clone_dir(&DEMO);
    let mut view = serve_view(&dir, &[]);
    let reading = Deferred::<()>::new();
    let input = Deferred::<String>::new();
    let mut io = Io::new(|_: &str| {}, |_: &str| {});
    io.cwd = Some(dir.clone());
    io.env = Some(process_env());
    {
        let reading = Arc::clone(&reading);
        let input = Arc::clone(&input);
        io.read_stdin = Some(Arc::new(move || {
            reading.resolve(());
            Ok(input.wait())
        }));
    }
    let apply = std::thread::spawn(move || {
        xpl_cli::cli::run_on_big_stack(
            vec!["apply".to_string(), "demo".to_string(), "-".to_string()],
            io,
        )
        .unwrap_or(-1)
    });
    reading.wait();
    let saved = send(
        &format!("{}/api/views/view:overview", view.base()),
        "PUT",
        &json!({ "title": "User's title" }),
    );
    assert_eq!(saved.status, 200);
    input.resolve(
        json!({ "title": "CLI title", "views": [{ "id": "view:overview", "title": "LLM title" }] })
            .to_string(),
    );
    assert_eq!(apply.join().expect("apply ends"), 0);
    let explainer = read_json(&dir, ".explainer/demo.explainer.json");
    assert_eq!(explainer["title"], "CLI title");
    let overview = find(&explainer["views"], "view:overview");
    assert_eq!(overview["title"], "User's title");
    assert!(overview["provenance"]["userFields"]
        .as_array()
        .is_some_and(|fields| fields.contains(&json!("title"))));
    view.stop();
}

#[test]
fn serializes_independent_viewer_servers_writing_the_same_explainer() {
    let dir = clone_dir(&DEMO);
    let mut first = serve_view(&dir, &[]);
    let mut second = serve_view(&dir, &[]);
    let one = format!("{}/api/views/view:overview", first.base());
    let two = format!("{}/api/views/view:overview", second.base());
    let a = std::thread::spawn(move || send(&one, "PUT", &json!({ "title": "From first" })).status);
    let b = std::thread::spawn(move || send(&two, "PUT", &json!({ "layout": {} })).status);
    assert_eq!([a.join().expect("a"), b.join().expect("b")], [200, 200]);
    let overview = find(
        &read_json(&dir, ".explainer/demo.explainer.json")["views"],
        "view:overview",
    )
    .clone();
    assert_matches(&overview, &json!({ "title": "From first", "layout": {} }));
    let fields = overview["provenance"]["userFields"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    assert!(fields.contains(&json!("title")) && fields.contains(&json!("layout")));
    first.stop();
    second.stop();
}

#[test]
fn prints_the_url_serves_on_127_0_0_1_and_stops_when_told_to() {
    let mut view = serve_view(&DEMO, &[]);
    assert!(common::is_match(&view.url, r"^http://127\.0\.0\.1:\d+/$"));
    assert_eq!(view.host, "127.0.0.1");
    assert!(view.port > 0);
    let result = view.stop();
    assert_eq!(result.code, 0);
    assert_eq!(
        result.out,
        format!(
            "serving .explainer/demo.explainer.json at {}  (Ctrl+C to stop)",
            view.url
        )
    );
    assert!(xpl_cli::server::fetch(
        &format!("{}/api/bundle", view.base()),
        "GET",
        &[],
        None,
        std::time::Duration::from_secs(10)
    )
    .is_err());
}

#[test]
fn json_prints_the_url_as_data() {
    let mut view = serve_view(&DEMO, &["--json"]);
    let result = view.stop();
    let data: Value = serde_json::from_str(&result.out).expect("JSON");
    assert_matches(
        &data,
        &json!({ "ok": true, "host": "127.0.0.1", "port": view.port, "url": view.url }),
    );
}

#[test]
fn get_slash_is_the_viewer_page_with_the_bundle_injected() {
    let mut view = serve_view(&DEMO, &[]);
    let res = get(&format!("{}/", view.base()));
    assert_eq!(res.status, 200);
    assert_eq!(
        res.headers.get("content-type").map(String::as_str),
        Some("text/html; charset=utf-8")
    );
    let html = text(&res);
    assert!(html.contains("<title>stub viewer</title>"));
    let data = bundle_of(&html);
    assert_eq!(data["schema"], xpl_core::bundle::BUNDLE_SCHEMA);
    assert_eq!(
        data["server"],
        json!({
            "api": "/api",
            "attachment": { "root": real(&DEMO), "guide": ".explainer/demo.explainer.json" },
        })
    );
    assert_eq!(data["mode"], "explore");
    assert_eq!(data["explainer"]["title"], "Job runner");
    // the files referenced by anchors and views; the viewer fetches the rest lazily (what lies behind a stub too)
    assert_eq!(
        keys(&data["files"]),
        [
            "config/default.yaml",
            "src/metrics.ts",
            "src/queue.ts",
            "src/runner.ts",
            "src/worker.ts",
            "test/retry.test.ts",
        ]
    );
    assert_eq!(
        data["files"]["src/runner.ts"],
        read_file(&DEMO, "src/runner.ts").as_str()
    );
    assert_eq!(data["index"]["files"].as_array().map(Vec::len), Some(12));
    view.stop();
}

#[test]
fn get_api_bundle_returns_the_same_bundle_as_json() {
    let mut view = serve_view(&DEMO, &[]);
    let res = get(&format!("{}/api/bundle", view.base()));
    assert_eq!(res.status, 200);
    assert!(res
        .headers
        .get("content-type")
        .is_some_and(|kind| kind.contains("application/json")));
    let bundle = body(&res);
    assert_eq!(bundle["schema"], xpl_core::bundle::BUNDLE_SCHEMA);
    assert_eq!(
        bundle["server"],
        json!({
            "api": "/api",
            "attachment": { "root": real(&DEMO), "guide": ".explainer/demo.explainer.json" },
        })
    );
    assert_eq!(
        bundle["explainer"]["views"].as_array().map(Vec::len),
        Some(2)
    );
    assert!(keys(&bundle["files"]).contains(&"src/runner.ts".to_string()));
    let html = text(&get(&format!("{}/", view.base())));
    assert_eq!(Value::Object(bundle_of(&html)), bundle);
    view.stop();
}

#[test]
fn get_api_file_serves_indexed_files_as_text_and_rejects_everything_else() {
    let mut view = serve_view(&DEMO, &[]);
    let url = view.base();
    let ok = get(&format!("{url}/api/file?path=src/queue.ts"));
    assert_eq!(ok.status, 200);
    assert_eq!(
        ok.headers.get("content-type").map(String::as_str),
        Some("text/plain; charset=utf-8")
    );
    assert_eq!(text(&ok), read_file(&DEMO, "src/queue.ts"));
    // files the bundle does not embed are available lazily
    assert_eq!(get(&format!("{url}/api/file?path=src/main.ts")).status, 200);
    assert_eq!(
        text(&get(&format!("{url}/api/file?path=README.md"))),
        read_file(&DEMO, "README.md")
    );
    for bad in [
        "../secret.txt",
        "src/../src/queue.ts",
        "%2e%2e/%2e%2e/etc/passwd",
        "..%2f..%2fetc%2fpasswd",
        "/etc/passwd",
        "src\\queue.ts",
        "src/queue.ts%00",
        "",
    ] {
        let res = get(&format!("{url}/api/file?path={bad}"));
        assert_eq!(res.status, 400, "path={bad}");
        assert!(body(&res)["error"]
            .as_str()
            .is_some_and(|error| error.contains("repo-relative path")));
    }
    // well-formed but not in the index: the index itself, git internals, unknown files
    for unknown in [
        ".explainer/demo.explainer.json",
        "package-lock.json",
        "src/nope.ts",
    ] {
        let res = get(&format!("{url}/api/file?path={unknown}"));
        assert_eq!(res.status, 404, "{unknown}");
        assert!(body(&res)["error"]
            .as_str()
            .is_some_and(|error| error.contains("is not in the index")));
    }
    assert_eq!(get(&format!("{url}/api/file")).status, 400);
    let suggestions = body(&get(&format!("{url}/api/file?path=runner.ts")));
    assert!(suggestions["suggestions"]
        .as_array()
        .is_some_and(|list| list.contains(&json!("src/runner.ts"))));
    view.stop();
}

#[test]
fn does_not_follow_a_symlink_out_of_the_repository() {
    let dir = clone_dir(&DEMO);
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("a time")
        .as_millis();
    let outside = format!("{dir}/../outside-{stamp}.txt");
    std::fs::write(&outside, "secret").expect("written");
    std::fs::remove_file(format!("{dir}/README.md")).expect("removed");
    std::os::unix::fs::symlink(&outside, format!("{dir}/README.md")).expect("a link");
    let mut view = serve_view(&dir, &[]);
    let res = get(&format!("{}/api/file?path=README.md", view.base()));
    let _ = std::fs::remove_file(&outside);
    assert_eq!(res.status, 404); // README.md is in the (old) index, but it now leaves the root
    view.stop();
}

#[test]
fn put_api_views_id_applies_a_view_patch_as_the_user_persists_it_and_returns_the_view() {
    let dir = clone_dir(&DEMO);
    let mut view = serve_view(&dir, &[]);
    let url = view.base();
    let layout = json!({ "file:src/worker.ts": { "x": 10, "y": 20 } });
    let res = send(
        &format!("{url}/api/views/view:overview"),
        "PUT",
        &json!({ "layout": layout }),
    );
    assert_eq!(res.status, 200);
    let updated = body(&res);
    assert_matches(
        &updated,
        &json!({ "id": "view:overview", "type": "graph", "layout": layout }),
    );
    assert_eq!(updated["provenance"]["userFields"], json!(["layout"]));
    assert_eq!(updated["provenance"]["origin"], "llm"); // still the llm's view; the layout is the user's

    let saved = find(
        &read_json(&dir, ".explainer/demo.explainer.json")["views"],
        "view:overview",
    )
    .clone();
    assert_eq!(saved, updated);

    // the encoded id works too, and further edits add to userFields
    let include = json!([
        "grp:scheduling",
        "file:src/worker.ts",
        "file:src/metrics.ts",
        "file:src/bus.ts",
    ]);
    let again = send(
        &format!("{url}/api/views/view%3Aoverview"),
        "PUT",
        &json!({ "id": "view:overview", "type": "graph", "include": include }),
    );
    assert_eq!(again.status, 200);
    let twice = body(&again);
    assert_eq!(twice["include"], include);
    assert_eq!(
        twice["provenance"]["userFields"],
        json!(["layout", "include"])
    );
    assert_eq!(twice["layout"], layout);

    // the bundle shows the edit
    let bundle = body(&get(&format!("{url}/api/bundle")));
    assert_eq!(find(&bundle["explainer"]["views"], "view:overview"), &twice);
    // an llm patch afterwards keeps the user's fields
    let patch = json!({
        "views": [{ "id": "view:overview", "type": "graph", "layout": {}, "title": "Overview (llm)" }],
    });
    assert_eq!(apply_stdin(&dir, &patch, &[]).code, 0);
    let final_view = find(
        &read_json(&dir, ".explainer/demo.explainer.json")["views"],
        "view:overview",
    )
    .clone();
    assert_eq!(final_view["title"], "Overview (llm)");
    assert_eq!(final_view["layout"], layout);
    assert_eq!(final_view["include"], include);
    view.stop();
}

#[test]
fn put_takes_the_stub_policy_and_folded_ghost_ids_the_viewer_sends_and_records_them_as_the_users() {
    let dir = clone_dir(&DEMO);
    let mut view = serve_view(&dir, &[]);
    let target = format!("{}/api/views/view:overview", view.base());
    let put = |body: &Value| send(&target, "PUT", body);
    let res = put(&json!({
        "type": "graph",
        "stubs": { "mode": "top", "max": 3 },
        "hidden": [
            "ghost:more:out",
            "ghost:rest:file:src/queue.ts",
            "stub:out:file:src/worker.ts->ghost:more:out",
        ],
    }));
    assert_eq!(res.status, 200, "{}", text(&res));
    let saved = body(&res);
    assert_eq!(saved["stubs"], json!({ "mode": "top", "max": 3 }));
    assert!(saved["hidden"]
        .as_array()
        .is_some_and(|hidden| hidden.contains(&json!("ghost:more:out"))));
    assert_eq!(
        saved["provenance"]["userFields"],
        json!(["stubs", "hidden"])
    );
    // an llm patch keeps the user's policy
    let applied = apply_stdin(
        &dir,
        &json!({ "views": [{ "id": "view:overview", "type": "graph", "stubs": { "mode": "all" } }] }),
        &[],
    );
    assert_eq!(applied.code, 1);
    assert!(applied.out.contains("nothing was applied"));
    assert_eq!(
        find(
            &read_json(&dir, ".explainer/demo.explainer.json")["views"],
            "view:overview"
        )["stubs"],
        json!({ "mode": "top", "max": 3 })
    );
    // a bad policy or a ghost of a file that is not there is refused
    assert_eq!(
        put(&json!({ "type": "graph", "stubs": { "mode": "loud" } })).status,
        400
    );
    assert_eq!(
        put(&json!({ "type": "graph", "hidden": ["ghost:rest:file:src/nope.ts"] })).status,
        400
    );
    view.stop();
}

#[test]
fn put_rejects_an_invalid_view_patch_with_400_and_the_issues_and_writes_nothing() {
    let dir = clone_dir(&DEMO);
    let before = read_file(&dir, ".explainer/demo.explainer.json");
    let mut view = serve_view(&dir, &[]);
    let url = view.base();
    let target = format!("{url}/api/views/view:overview");
    let res = send(&target, "PUT", &json!({ "include": ["file:src/nope.ts"] }));
    assert_eq!(res.status, 400);
    let answer = body(&res);
    assert!(answer["error"]
        .as_str()
        .is_some_and(|error| error.contains("view patch rejected")));
    assert_matches(
        &answer["issues"][0],
        &json!({ "severity": "error", "path": "views[0].include[0]" }),
    );
    assert!(answer["issues"][0]["message"]
        .as_str()
        .is_some_and(|message| message.contains("src/nope.ts")));
    assert_eq!(read_file(&dir, ".explainer/demo.explainer.json"), before);

    assert_eq!(
        send(&target, "PUT", &json!({ "id": "view:other" })).status,
        400
    );
    assert_eq!(send_text(&target, "PUT", "[1]").status, 400);
    let not_json = send_text(&target, "PUT", "{");
    assert_eq!(not_json.status, 400);
    assert!(body(&not_json)["error"]
        .as_str()
        .is_some_and(|error| error.contains("not valid JSON")));
    // a new view needs its required fields
    let create = send(
        &format!("{url}/api/views/view:mine"),
        "PUT",
        &json!({ "type": "graph", "title": "Mine", "include": ["file:src/queue.ts"] }),
    );
    assert_eq!(create.status, 200);
    assert!(
        ids(&read_json(&dir, ".explainer/demo.explainer.json")["views"])
            .contains(&json!("view:mine"))
    );
    view.stop();
}

#[test]
fn put_api_tours_id_applies_a_tour_as_the_user_persists_it_and_returns_the_tour() {
    let dir = clone_dir(&DEMO);
    let mut view = serve_view(&dir, &[]);
    let base = view.base();
    let url = format!("{base}/api/tours/tour:intro");
    let put = |target: &str, body: &Value| send(target, "PUT", body);
    let original = read_json(&dir, ".explainer/demo.explainer.json")["tours"][0].clone();
    assert_eq!(ids(&original["steps"]), [json!("t1"), json!("t2")]);

    // Reorder the steps, edit a note, add a step with a code override (anchors as Claude writes them).
    let mut first = original["steps"][0].clone();
    first["note"] = json!("Edited by the user.");
    let steps = json!([
        original["steps"][1],
        first,
        {
            "id": "t3",
            "view": "view:dispatch",
            "focus": ["dispatch:1"],
            "code": [{ "file": "src/runner.ts", "symbol": "Runner.dispatch", "role": "definition" }],
            "editor": { "dimOthers": false, "hideFileTree": false },
        },
    ]);
    let res = put(
        &url,
        &json!({ "title": "Intro talk (edited)", "steps": steps }),
    );
    assert_eq!(res.status, 200);
    let updated = body(&res);
    assert_matches(
        &updated,
        &json!({ "id": "tour:intro", "title": "Intro talk (edited)" }),
    );
    assert_eq!(
        ids(&updated["steps"]),
        [json!("t2"), json!("t1"), json!("t3")]
    );
    assert_eq!(updated["steps"][1]["note"], "Edited by the user.");
    assert_matches(
        &updated["steps"][2]["code"][0],
        &json!({
            "file": "src/runner.ts",
            "symbol": "Runner.dispatch",
            "role": "definition",
            "resolved": { "status": "ok" },
        }),
    );
    assert!(updated["steps"][2]["code"][0]["hash"]
        .as_str()
        .is_some_and(|hash| hash.starts_with("sha256-v2:")));
    // the tour is the llm's (Claude wrote it), and now records what the user edited
    assert_eq!(
        updated["provenance"],
        json!({
            "origin": "llm",
            "commit": original["provenance"]["commit"],
            "userFields": ["title", "steps"],
        })
    );

    let path = ".explainer/demo.explainer.json";
    let saved = find(&read_json(&dir, path)["tours"], "tour:intro").clone();
    assert_eq!(saved, updated);
    // the bundle shows the edit
    let bundle = body(&get(&format!("{base}/api/bundle")));
    assert_eq!(find(&bundle["explainer"]["tours"], "tour:intro"), &updated);

    // The viewer sends a tour back whole, stored anchors included: nothing changes on disk.
    let before = read_file(&dir, path);
    let again = put(
        &url,
        &json!({ "title": updated["title"], "steps": updated["steps"] }),
    );
    assert_eq!(again.status, 200);
    assert_eq!(body(&again), updated);
    assert_eq!(read_file(&dir, path), before);

    // Only the fields that are given change (a rename keeps the steps), and the encoded id works.
    let renamed = put(
        &format!("{base}/api/tours/tour%3Aintro"),
        &json!({ "title": "Renamed" }),
    );
    assert_eq!(renamed.status, 200);
    assert_matches(
        &body(&renamed),
        &json!({ "title": "Renamed", "steps": updated["steps"] }),
    );

    // A new tour needs a title and steps.
    let created = put(
        &format!("{base}/api/tours/tour:mine"),
        &json!({
            "title": "Mine",
            "steps": [{ "id": "t1", "view": "view:overview", "focus": [], "note": "Just the view." }],
        }),
    );
    assert_eq!(created.status, 200);
    assert_eq!(
        body(&created),
        json!({
            "id": "tour:mine",
            "title": "Mine",
            "steps": [{ "id": "t1", "view": "view:overview", "focus": [], "note": "Just the view." }],
            "provenance": { "origin": "user", "commit": original["provenance"]["commit"] },
        })
    );
    assert_eq!(
        ids(&read_json(&dir, path)["tours"]),
        [json!("tour:intro"), json!("tour:mine")]
    );
    // an llm patch that leaves the tours alone keeps the user's edits
    assert_eq!(
        apply_stdin(&dir, &json!({ "title": "Job runner" }), &[]).code,
        0
    );
    assert_eq!(
        ids(&read_json(&dir, path)["tours"]),
        [json!("tour:intro"), json!("tour:mine")]
    );
    // (an llm patch that touches them is refused like any user-owned element: apply-protection.test.ts)
    view.stop();
}

#[test]
fn put_api_tours_id_rejects_an_invalid_tour_with_400_and_the_issues_and_writes_nothing() {
    let dir = clone_dir(&DEMO);
    let before = read_file(&dir, ".explainer/demo.explainer.json");
    let mut view = serve_view(&dir, &[]);
    let base = view.base();
    let put = |id: &str, body: &Value| send(&format!("{base}/api/tours/{id}"), "PUT", body);

    let bad_view = put(
        "tour:intro",
        &json!({ "steps": [{ "id": "t1", "view": "view:nope", "focus": [] }] }),
    );
    assert_eq!(bad_view.status, 400);
    let answer = body(&bad_view);
    assert!(answer["error"]
        .as_str()
        .is_some_and(|error| error.contains("tour patch rejected")));
    assert_matches(
        &answer["issues"][0],
        &json!({ "severity": "error", "path": "tours[0].steps[0].view" }),
    );
    assert!(answer["issues"][0]["message"]
        .as_str()
        .is_some_and(|message| message.contains("view:nope")));

    let bad_focus = put(
        "tour:intro",
        &json!({ "steps": [{ "id": "t1", "view": "view:overview", "focus": ["grp:nope"] }] }),
    );
    assert_eq!(bad_focus.status, 400);
    assert_eq!(
        body(&bad_focus)["issues"][0]["path"],
        "tours[0].steps[0].focus[0]"
    );

    let duplicate = put(
        "tour:intro",
        &json!({
            "steps": [
                { "id": "t1", "view": "view:overview", "focus": [] },
                { "id": "t1", "view": "view:overview", "focus": [] },
            ],
        }),
    );
    assert_eq!(duplicate.status, 400);
    assert!(body(&duplicate)["error"]
        .as_str()
        .is_some_and(|error| error.contains("duplicate")));

    let bad_anchor = put(
        "tour:intro",
        &json!({
            "steps": [{
                "id": "t1",
                "view": "view:overview",
                "focus": [],
                "code": [{ "file": "src/nope.ts", "role": "definition" }],
            }],
        }),
    );
    assert_eq!(bad_anchor.status, 400);
    assert!(body(&bad_anchor)["issues"][0]["message"]
        .as_str()
        .is_some_and(|message| message.contains("src/nope.ts")));

    // a new tour needs its title and steps; its id needs the tour: prefix
    assert_eq!(
        put("tour:fresh", &json!({ "title": "No steps" })).status,
        400
    );
    assert_eq!(put("tour:fresh", &json!({ "steps": [] })).status, 400);
    assert_eq!(
        put("mine", &json!({ "title": "Bad id", "steps": [] })).status,
        400
    );
    assert_eq!(
        put("tour:intro", &json!({ "id": "tour:other" })).status,
        400
    );
    assert_eq!(put("tour:intro", &json!([1])).status, 400);
    assert_eq!(put("", &json!({ "title": "x" })).status, 400);
    assert_eq!(read_file(&dir, ".explainer/demo.explainer.json"), before);
    view.stop();
}

#[test]
fn refuses_writes_that_are_not_json_cross_origin_from_another_host_or_too_large() {
    let mut view = serve_view(&clone_dir(&DEMO), &[]);
    let base = view.base();
    let plain = request(
        &format!("{base}/api/views/view:overview"),
        "PUT",
        &[],
        Some("{}"),
    );
    assert_eq!(plain.status, 415);
    let plain_tour = request(
        &format!("{base}/api/tours/tour:intro"),
        "PUT",
        &[],
        Some("{}"),
    );
    assert_eq!(plain_tour.status, 415);
    let foreign_tour = request(
        &format!("{base}/api/tours/tour:intro"),
        "PUT",
        &[
            ("Content-Type", "application/json"),
            ("Origin", "http://evil.example"),
        ],
        Some(&json!({ "title": "pwned" }).to_string()),
    );
    assert_eq!(foreign_tour.status, 403);
    let feedback = json!({ "elementId": "file:src/queue.ts" }).to_string();
    let foreign = request(
        &format!("{base}/api/requests"),
        "POST",
        &[
            ("Content-Type", "application/json"),
            ("Origin", "http://evil.example"),
        ],
        Some(&feedback),
    );
    assert_eq!(foreign.status, 403);
    let same_origin = request(
        &format!("{base}/api/requests"),
        "POST",
        &[("Content-Type", "application/json"), ("Origin", &base)],
        Some(&feedback),
    );
    assert_eq!(same_origin.status, 201);
    // too large: the 413 comes back while the body is still being sent (then the server closes)
    let huge = json!({ "layout": { "pad": "x".repeat(9 * 1024 * 1024) } }).to_string();
    let head = format!(
        "PUT /api/views/view:overview HTTP/1.1\r\nContent-Type: application/json\r\nHost: 127.0.0.1:{}\r\nConnection: keep-alive\r\nContent-Length: {}\r\n\r\n",
        view.port,
        huge.len()
    );
    assert_eq!(raw_status(view.port, &head, Some(huge.into_bytes())), 413);

    // DNS rebinding: a request whose Host is not the server's is refused
    let head = "GET /api/bundle HTTP/1.1\r\nHost: evil.example\r\nConnection: keep-alive\r\n\r\n";
    assert_eq!(raw_status(view.port, head, None), 403);
    // localhost is fine
    assert_eq!(
        get(&format!("http://localhost:{}/api/bundle", view.port)).status,
        200
    );
    view.stop();
}

#[test]
fn post_api_requests_queues_an_explain_this_request_for_the_skill() {
    let dir = clone_dir(&DEMO);
    let mut view = serve_view(&dir, &[]);
    let target = format!("{}/api/requests", view.base());
    let res = send(
        &target,
        "POST",
        &json!({ "elementId": "sym:src/runner.ts#Runner.dispatch", "note": "why a loop?" }),
    );
    assert_eq!(res.status, 201);
    let answer = body(&res);
    assert_matches(
        &answer,
        &json!({
            "ok": true,
            "pending": 0,
            "request": {
                "elementId": "sym:src/runner.ts#Runner.dispatch",
                "note": "why a loop?",
                "explainer": "demo",
            },
        }),
    );
    // `new Date(at).toISOString() === at`
    assert!(common::is_match(
        answer["request"]["at"].as_str().unwrap_or_default(),
        r"^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}\.\d{3}Z$"
    ));
    send(&target, "POST", &json!({ "elementId": "file:src/bus.ts" }));

    let queue = read_json(&dir, ".explainer/requests.json");
    let elements: Vec<Value> = queue
        .as_array()
        .expect("a queue")
        .iter()
        .map(|r| r["elementId"].clone())
        .collect();
    assert_eq!(
        elements,
        [
            json!("sym:src/runner.ts#Runner.dispatch"),
            json!("file:src/bus.ts")
        ]
    );
    assert!(queue[1].get("note").is_none());
    assert_eq!(body(&get(&target))["pending"], 0);

    // the skill sees it in `xpl status`
    let status = xpl(&dir, &["status", "demo"]);
    assert!(status.out.contains("requests queued by the viewer (2"));
    assert!(status
        .out
        .contains("sym:src/runner.ts#Runner.dispatch  \"why a loop?\""));

    for bad in [
        json!({}),
        json!({ "elementId": "" }),
        json!({ "elementId": 5 }),
        json!({ "elementId": "x", "note": 3 }),
    ] {
        let res = send(&target, "POST", &bad);
        assert_eq!(res.status, 400, "{bad}");
    }
    assert_eq!(
        read_json(&dir, ".explainer/requests.json")
            .as_array()
            .map(Vec::len),
        Some(2)
    );
    view.stop();
}

#[test]
fn also_accepts_the_viewers_own_request_shape_kind_id_view_label() {
    let dir = clone_dir(&DEMO);
    let mut view = serve_view(&dir, &[]);
    let target = format!("{}/api/requests", view.base());
    let res = send(
        &target,
        "POST",
        &json!({
            "kind": "expand",
            "id": "sym:src/runner.ts#Runner.dispatch",
            "view": "view:dispatch",
            "label": "Runner.dispatch",
        }),
    );
    assert_eq!(res.status, 201);
    assert_matches(
        &body(&res)["request"],
        &json!({
            "elementId": "sym:src/runner.ts#Runner.dispatch",
            "kind": "expand",
            "view": "view:dispatch",
            "label": "Runner.dispatch",
            "explainer": "demo",
        }),
    );
    assert_eq!(
        read_json(&dir, ".explainer/requests.json")
            .as_array()
            .map(Vec::len),
        Some(1)
    );
    let status = xpl(&dir, &["status", "demo"]);
    assert!(common::is_match(
        &status.out,
        r"(?m) expand sym:src/runner\.ts#Runner\.dispatch {2}\(in view:dispatch\) {2}\[Runner\.dispatch\]$"
    ));
    let bad = send(&target, "POST", &json!({ "kind": 5, "id": "x" }));
    assert_eq!(bad.status, 400);
    view.stop();
}

#[test]
fn concurrent_requests_do_not_lose_each_other() {
    let dir = clone_dir(&DEMO);
    let mut view = serve_view(&dir, &[]);
    let target = format!("{}/api/requests", view.base());
    let statuses: Vec<u16> = (0..12)
        .map(|i| {
            let target = target.clone();
            std::thread::spawn(move || {
                send(
                    &target,
                    "POST",
                    &json!({ "elementId": "file:src/queue.ts", "note": format!("n{i}") }),
                )
                .status
            })
        })
        .collect::<Vec<_>>()
        .into_iter()
        .map(|handle| handle.join().expect("a status"))
        .collect();
    assert_eq!(statuses, vec![201; 12]);
    assert_eq!(
        read_json(&dir, ".explainer/requests.json")
            .as_array()
            .map(Vec::len),
        Some(12)
    );
    view.stop();
}

#[test]
fn stores_one_request_when_the_same_question_is_saved_twice_under_new_ids() {
    let dir = clone_dir(&DEMO);
    let mut view = serve_view(&dir, &[]);
    let target = format!("{}/api/requests", view.base());
    let stored = match read_json(&dir, ".explainer/demo.explainer.json") {
        Value::Object(map) => Explainer(map),
        _ => panic!("a guide"),
    };
    let context = artifact_identity(&stored, &full_index(&dir));
    let at = "2026-10-04T12:00:00.000Z";
    let save = |id: &str| {
        send(
            &target,
            "POST",
            &json!({
                "id": id,
                "elementId": "file:src/worker.ts",
                "kind": "explain",
                "note": "Does a timeout count as a failed attempt?",
                "at": at,
                "context": context,
                "outcome": { "revision": 0, "status": "pending", "reason": "Awaiting a revision pass.", "at": at },
            }),
        )
    };
    let first = save("r1");
    assert_eq!(first.status, 201);
    assert_eq!(body(&first)["request"]["id"], "r1");
    let second = save("r2");
    assert_eq!(second.status, 201);
    // the second save answers with the request already stored
    assert_eq!(body(&second)["request"]["id"], "r1");
    assert_eq!(
        ids(&read_json(&dir, ".explainer/requests.json")),
        [json!("r1")]
    );
    view.stop();
}

#[test]
fn re_reads_the_explainer_on_every_request_so_xpl_apply_shows_up_without_a_restart() {
    let dir = clone_dir(&DEMO);
    let mut view = serve_view(&dir, &[]);
    let base = view.base();
    let before = body(&get(&format!("{base}/api/bundle")));
    assert_eq!(
        ids(&before["explainer"]["concepts"]),
        [json!("concept:retry-policy")]
    );
    let patch = json!({
        "concepts": [{
            "id": "concept:queue",
            "label": "Queue",
            "summary": "Holds the jobs.",
            "anchors": [{ "file": "src/queue.ts", "symbol": "Queue", "role": "definition" }],
        }],
    });
    assert_eq!(apply_stdin(&dir, &patch, &[]).code, 0);
    let after = body(&get(&format!("{base}/api/bundle")));
    assert_eq!(
        ids(&after["explainer"]["concepts"]),
        [json!("concept:retry-policy"), json!("concept:queue")]
    );
    // and the viewer's own edits keep what apply wrote
    send(
        &format!("{base}/api/views/view:overview"),
        "PUT",
        &json!({ "layout": { "file:src/worker.ts": { "x": 1, "y": 2 } } }),
    );
    let saved = read_json(&dir, ".explainer/demo.explainer.json");
    assert!(ids(&saved["concepts"]).contains(&json!("concept:queue")));
    view.stop();
}

#[test]
fn get_api_explainer_answers_304_until_the_explainer_on_disk_changes() {
    let dir = clone_dir(&DEMO);
    let mut view = serve_view(&dir, &[]);
    let target = format!("{}/api/explainer", view.base());
    let first = get(&target);
    assert_eq!(first.status, 200);
    let etag = first.headers.get("etag").cloned().expect("an etag");
    assert!(common::is_match(&etag, r#"^"[0-9a-f]{40}"$"#));
    assert_eq!(
        ids(&body(&first)["concepts"]),
        [json!("concept:retry-policy")]
    );
    let same = get_with(&target, &[("If-None-Match", &etag)]);
    assert_eq!(same.status, 304);

    let patch =
        json!({ "concepts": [{ "id": "concept:retry-policy", "summary": "Shorter now." }] });
    assert_eq!(apply_stdin(&dir, &patch, &[]).code, 0);
    let changed = get_with(&target, &[("If-None-Match", &etag)]);
    assert_eq!(changed.status, 200);
    assert_ne!(changed.headers.get("etag"), Some(&etag));
    assert_eq!(body(&changed)["concepts"][0]["summary"], "Shorter now.");
    view.stop();
}

#[test]
fn invalidates_polling_for_source_changes_including_unanchored_files_and_follows_a_new_index() {
    let dir = clone_dir(&DEMO);
    let mut view = serve_view(&dir, &[]);
    let base = view.base();
    let target = format!("{base}/api/explainer");
    let first = get(&target);
    let etag = first.headers.get("etag").cloned().expect("an etag");
    edit_file(&dir, "src/queue.ts", |text| {
        text.replacen("Date.now() + delayMs", "Date.now() + delayMs + 7", 1)
    });
    let changed = get_with(&target, &[("If-None-Match", &etag)]);
    assert_eq!(changed.status, 200);
    let next_etag = changed.headers.get("etag").cloned().expect("an etag");
    assert_ne!(next_etag, etag);
    let stale = parsed(&format!("{base}/api/bundle"));
    assert!(stale["sourceWarning"]
        .as_str()
        .is_some_and(|warning| warning.contains("does not match the working tree")));
    assert!(stale["files"]["src/queue.ts"]
        .as_str()
        .is_some_and(|text| text.contains("delayMs + 7")));
    edit_file(&dir, "src/main.ts", |text| {
        format!("{text}\n// source without a stored anchor changed\n")
    });
    assert_eq!(
        get_with(&target, &[("If-None-Match", &next_etag)]).status,
        200
    );
    let indexed = xpl_json(&dir, &["index", "--precise", "off"]);
    let current = parsed(&format!("{base}/api/bundle"));
    assert_eq!(current["index"]["commit"], indexed.json["commit"]);
    assert!(!current.contains_key("sourceWarning"));
    view.stop();
}

#[test]
fn re_resolves_the_anchors_like_xpl_bundle_and_warns_about_drift_but_still_serves() {
    let dir = clone_dir(&DEMO);
    // onJobCompleted moves down 2 lines (same text); Queue.pop changes
    edit_file(&dir, "src/metrics.ts", |text| {
        format!("// one\n// two\n{text}")
    });
    edit_file(&dir, "src/queue.ts", |text| {
        text.replacen(
            "const job: Job | undefined = due[0];",
            "const job: Job | undefined = due.at(0);",
            1,
        )
    });
    let indexed = invoke(
        &["index", "--precise", "off", "--json"],
        InvokeOptions {
            cwd: Some(dir.clone()),
            ..InvokeOptions::default()
        },
    );
    let index: Value = serde_json::from_str(&indexed.out).expect("JSON");
    let index = index["path"].as_str().expect("a path").to_string();
    let mut view = serve_view(&dir, &["--index", &index]);
    let base = view.base();
    let status_of = |explainer: &Explainer, symbol: &str| -> Value {
        collect_anchors(explainer)
            .into_iter()
            .find(|site| site.anchor["symbol"] == symbol && site.anchor.get("span").is_none())
            .expect("an anchor")
            .anchor["resolved"]["status"]
            .clone()
    };
    let bundle = parsed(&format!("{base}/api/bundle"));
    let polled = body(&get(&format!("{base}/api/explainer")));
    let polled_explainer = match polled.clone() {
        Value::Object(map) => Explainer(map),
        _ => panic!("an explainer"),
    };
    for explainer in [explainer_of(&bundle), polled_explainer] {
        assert_eq!(status_of(&explainer, "onJobCompleted"), "moved");
        assert_eq!(status_of(&explainer, "Queue.pop"), "drifted");
    }
    // the same explainer both ways, so the page's poll does not bring the stale cache back
    assert_eq!(polled, bundle["explainer"]);
    let result = view.stop();
    assert!(result.err.contains(
        "1 anchor drifted (its code changed): the page says so; to fix it, run `xpl resolve demo --write`"
    ));
}

#[test]
fn serves_the_working_tree_edits_to_a_file_show_up_in_api_file() {
    let dir = clone_dir(&DEMO);
    let mut view = serve_view(&dir, &[]);
    edit_file(&dir, "src/queue.ts", |text| {
        format!("{text}// edited while serving\n")
    });
    let served = text(&get(&format!("{}/api/file?path=src/queue.ts", view.base())));
    assert!(served.ends_with("// edited while serving\n"));
    view.stop();
}

#[test]
fn unknown_routes_and_methods() {
    let mut view = serve_view(&DEMO, &[]);
    let base = view.base();
    assert_eq!(get(&format!("{base}/api/nope")).status, 404);
    let post = send_text(&format!("{base}/api/bundle"), "POST", "{}");
    assert_eq!(post.status, 405);
    assert_eq!(
        post.headers.get("allow").map(String::as_str),
        Some("GET, HEAD")
    );
    assert_eq!(get(&format!("{base}/api/views/view:overview")).status, 405);
    assert_eq!(get(&format!("{base}/api/tours/tour:intro")).status, 405);
    assert_eq!(get(&format!("{base}/favicon.ico")).status, 204);
    let head = request(&format!("{base}/"), "HEAD", &[], None);
    assert_eq!(head.status, 200);
    assert_eq!(text(&head), "");
    assert_eq!(
        head.headers.get("cache-control").map(String::as_str),
        Some("no-store")
    );
    view.stop();
}

#[test]
fn fails_early_with_clear_messages() {
    let demo: &str = &DEMO;
    let no_viewer = invoke(
        &["view", "demo", "--no-open", "--port", "0", "--root", demo],
        with_viewer(Some(demo), "/no/such/viewer.html"),
    );
    assert_eq!(no_viewer.code, 1);
    assert!(no_viewer
        .err
        .contains("XPL_VIEWER_HTML points to /no/such/viewer.html"));
    let no_explainer = invoke(
        &["view", "ghost", "--no-open", "--root", demo],
        with_viewer(Some(demo), &VIEWER),
    );
    assert_eq!(no_explainer.code, 1);
    assert!(no_explainer.err.contains("no guide \"ghost\""));
    let bad_port = invoke(
        &["view", "demo", "--port", "70000", "--root", demo],
        with_viewer(Some(demo), &VIEWER),
    );
    assert_eq!(bad_port.code, 2);
    assert!(bad_port
        .err
        .contains("--port must be an integer between 0 and 65535"));
}

#[test]
fn reports_a_port_that_is_already_taken() {
    let demo: &str = &DEMO;
    let mut first = serve_view(demo, &[]);
    let port = first.port.to_string();
    let clash = invoke(
        &["view", "demo", "--no-open", "--port", &port, "--root", demo],
        with_viewer(Some(demo), &VIEWER),
    );
    assert_eq!(clash.code, 1);
    assert!(clash
        .err
        .contains(&format!("port {port} on 127.0.0.1 is already in use")));
    first.stop();
}

#[test]
fn without_port_it_tries_the_default_port_and_falls_back_to_a_free_one_when_it_is_busy() {
    let demo: &str = &DEMO;
    let default_port = xpl_cli::commands::view::DEFAULT_PORT as u16;
    // occupy the default port ourselves (when someone else already has it, that is just as good)
    let blocker = TcpListener::bind(("127.0.0.1", default_port)).ok();
    let held = Mutex::new(blocker);
    let mut busy = serve(
        &["view", "demo", "--no-open", "--root", demo],
        with_viewer(Some(demo), &VIEWER),
    );
    assert!(busy.port > 0);
    assert_ne!(busy.port, default_port);
    assert_eq!(busy.stop().code, 0);
    drop(held);
}
