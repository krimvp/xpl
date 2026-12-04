//! Port of `packages/cli/test/live.test.ts`.
//!
//! `xpl live`: one cycle (`--once`) on a small git repository, the base it measures from, the loop behind the
//! server (`/api/live`, `/api/bundle`), and the background agent through a fake (`open_live` with `agent`).

mod common;

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use common::{
    copy_fixture, edit_file, git, invoke, read_file, read_json, write_file, write_viewer_stub, xpl,
    xpl_json, Invocation, InvokeOptions,
};
use serde_json::{json, Value};
use xpl_cli::context::{create_ctx, process_env, AbortController, CtxOptions, Io};
use xpl_cli::live::{open_live, Live, LiveOptions, LiveRun};
use xpl_cli::node_path::join;
use xpl_cli::server::{fetch, ViewServer};
use xpl_cli::watch_state::PreciseMode;
use xpl_core::LiveBackend;

/// The TS fixture with a folder of two files (`src/store/`), committed on `main`.
fn repo() -> String {
    let dir = copy_fixture("ts-jobrunner");
    write_file(
        &dir,
        "src/store/disk.ts",
        "import { load } from \"./memory.ts\";\n\nexport function save(x: string): string {\n  return load(x);\n}\n",
    );
    write_file(
        &dir,
        "src/store/memory.ts",
        "export function load(x: string): string {\n  return x;\n}\n",
    );
    git(&dir, &["init", "-q", "-b", "main"]);
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "-m", "base"]);
    dir
}

fn guide(dir: &str) -> Value {
    read_json(dir, ".explainer/live.explainer.json")
}

fn once(dir: &str, more: &[&str]) -> Invocation {
    let mut argv = vec!["live", "--once", "--precise", "off"];
    argv.extend_from_slice(more);
    xpl(dir, &argv)
}

/// Edits, adds and deletes a file of the repo: the change the tests record.
fn work(dir: &str) {
    edit_file(dir, "src/store/memory.ts", |text| {
        text.replacen("return x;", "return x.trim();", 1)
    });
    write_file(
        dir,
        "src/extra.ts",
        "export function extra(): number {\n  return 1;\n}\n",
    );
    std::fs::remove_file(join(&[dir, "src/worker.ts"])).expect("a removed file");
}

fn ids(list: &Value) -> Vec<String> {
    list.as_array()
        .map(|items| {
            items
                .iter()
                .map(|item| item["id"].as_str().unwrap_or_default().to_string())
                .collect()
        })
        .unwrap_or_default()
}

fn find<'a>(list: &'a Value, id: &str) -> Option<&'a Value> {
    list.as_array()?.iter().find(|item| item["id"] == id)
}

fn has(list: &Value, item: &str) -> bool {
    list.as_array()
        .is_some_and(|items| items.iter().any(|x| x == item))
}

/// `expect.poll(read).toBe(want)` with a timeout.
fn poll<T: PartialEq + std::fmt::Debug>(timeout: Duration, read: impl Fn() -> T, want: T) {
    let start = Instant::now();
    loop {
        let seen = read();
        if seen == want {
            return;
        }
        assert!(start.elapsed() < timeout, "still {seen:?}, not {want:?}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

// ─── xpl live --once ────────────────────────────────────────────────────────────────────────────

#[test]
fn drafts_a_git_ignored_guide_top_down_the_system_its_parts_a_map_per_folder_no_change_at_the_base()
{
    let dir = repo();
    let r = once(&dir, &[]);
    assert_eq!(r.err, "");
    assert_eq!(r.code, 0);
    let head = git(&dir, &["rev-parse", "HEAD"]);
    assert_eq!(
        r.out,
        format!(
            "live: .explainer/live.explainer.json on index {}; no change since {} (HEAD)",
            &head[..7],
            &head[..7]
        )
    );
    let ignore = read_file(&dir, ".explainer/.gitignore");
    let lines: Vec<&str> = ignore.split('\n').collect();
    for line in ["live/", "live.explainer.json", "index-*.json"] {
        assert!(lines.contains(&line), "{ignore}");
    }
    // only the managed ignore file is new; commit it like the one `xpl index` writes
    assert_eq!(
        git(&dir, &["status", "--porcelain", "-uall"]),
        "?? .explainer/.gitignore"
    );
    let ex = guide(&dir);
    assert!(ex.get("change").is_none());
    assert_eq!(ex["tours"], json!([]));
    assert_eq!(
        ids(&ex["views"]),
        [
            "view:system",
            "view:overview",
            "view:map",
            "view:map-src-store"
        ]
    );
    let node = |id: &str| find(&ex["nodes"], id).cloned().unwrap_or(Value::Null);
    assert_eq!(node("grp:ts-jobrunner")["opens"], "view:overview");
    // a part of the project that is a folder opens the map of its files
    assert_eq!(node("dir:src/store")["opens"], "view:map-src-store");
    assert_eq!(
        node("dir:src/store")["label"],
        "TODO: 1-3 plain words for this part (now: store)"
    );
    assert_eq!(
        node("file:src/store/disk.ts")["label"],
        "TODO: 2-5 plain words for this file (now: disk.ts)"
    );
    assert_eq!(xpl(&dir, &["validate", "live"]).code, 0);
}

#[test]
fn after_work_records_the_change_to_the_working_tree_adds_and_removes_boxes_keeps_written_text() {
    let dir = repo();
    assert_eq!(once(&dir, &[]).code, 0);
    let text = json!({ "summary": "Keeps jobs until a worker takes them." });
    let applied = invoke(
        &["apply", "live", "-", "--actor", "user"],
        InvokeOptions {
            cwd: Some(dir.clone()),
            stdin: Some(
                json!({ "nodes": [{ "id": "file:src/queue.ts", "summary": text["summary"] }] })
                    .to_string(),
            ),
            ..InvokeOptions::default()
        },
    );
    assert_eq!(applied.code, 0, "{}", applied.err);
    work(&dir);
    let r = once(&dir, &[]);
    assert_eq!(r.err, "");
    let ex = guide(&dir);
    let base = git(&dir, &["rev-parse", "HEAD"]);
    let commit = ex["index"]["commit"]
        .as_str()
        .expect("a commit")
        .to_string();
    assert_eq!(ex["change"]["base"], base.as_str());
    assert_eq!(ex["change"]["head"], commit.as_str());
    assert_eq!(ex["change"]["worktree"], true);
    assert!(commit.starts_with("wt-"));
    let files: Vec<(String, String)> = ex["change"]["files"]
        .as_array()
        .expect("files")
        .iter()
        .map(|f| {
            (
                f["path"].as_str().unwrap_or_default().to_string(),
                f["status"].as_str().unwrap_or_default().to_string(),
            )
        })
        .collect();
    assert_eq!(
        files,
        [
            ("src/extra.ts".to_string(), "added".to_string()),
            ("src/store/memory.ts".to_string(), "modified".to_string()),
            ("src/worker.ts".to_string(), "deleted".to_string()),
        ]
    );
    assert_eq!(
        r.out.split('\n').collect::<Vec<_>>(),
        [
            format!(
                "live: .explainer/live.explainer.json on index {commit}; changed since {} (HEAD): 3 files, +4 -88",
                &base[..7]
            )
            .as_str(),
            "  new boxes: file:src/extra.ts",
            "  removed boxes: file:src/worker.ts",
        ]
    );
    let node_ids = ids(&ex["nodes"]);
    assert!(node_ids.contains(&"file:src/extra.ts".to_string()));
    assert!(!node_ids.contains(&"file:src/worker.ts".to_string()));
    for view in ex["views"].as_array().expect("views") {
        if view["type"] == "graph" {
            assert!(!has(&view["include"], "file:src/worker.ts"));
        }
    }
    let overview = find(&ex["views"], "view:overview").expect("the overview");
    assert!(has(&overview["include"], "file:src/extra.ts"));
    assert!(!has(
        &find(&ex["nodes"], "grp:ts-jobrunner").expect("the system")["members"],
        "file:src/worker.ts"
    ));
    assert_eq!(
        find(&ex["nodes"], "file:src/queue.ts").expect("the queue")["summary"],
        text["summary"]
    );
    assert!(xpl(&dir, &["validate", "live"]).out.contains("no errors"));

    // nothing moved: the guide is not written again
    let before = read_file(&dir, ".explainer/live.explainer.json");
    assert_eq!(once(&dir, &[]).code, 0);
    assert_eq!(read_file(&dir, ".explainer/live.explainer.json"), before);
}

#[test]
fn measures_from_the_merge_base_with_main_on_a_branch_from_since_when_given_and_remembers_the_first_head(
) {
    let dir = repo();
    let main = git(&dir, &["rev-parse", "HEAD"]);
    git(&dir, &["checkout", "-q", "-b", "feat"]);
    write_file(
        &dir,
        "src/extra.ts",
        "export function extra(): number {\n  return 1;\n}\n",
    );
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "-m", "extra"]);
    let feat = git(&dir, &["rev-parse", "HEAD"]);
    let r = xpl_json(&dir, &["live", "--once", "--precise", "off"]);
    assert_eq!(
        r.json["live"]["base"],
        json!({ "rev": "main", "sha": main, "how": "merge-base" })
    );
    // a clean tree at a later commit: the change of two commits
    assert_eq!(guide(&dir)["change"]["base"], main.as_str());
    assert_eq!(guide(&dir)["change"]["head"], feat.as_str());
    assert!(guide(&dir)["change"].get("worktree").is_none());

    let since = xpl_json(
        &dir,
        &["live", "--once", "--precise", "off", "--since", "HEAD"],
    );
    assert_eq!(
        since.json["live"]["base"],
        json!({ "rev": "HEAD", "sha": feat, "how": "since" })
    );
    assert_eq!(since.json["live"]["change"], Value::Null);
    assert!(guide(&dir).get("change").is_none());

    // on main itself: HEAD at the first start, remembered, so a commit made since stays in the change
    git(&dir, &["checkout", "-q", "main"]);
    std::fs::remove_dir_all(join(&[&dir, ".explainer/live"])).expect("a removed directory");
    assert_eq!(once(&dir, &[]).code, 0);
    write_file(&dir, "src/later.ts", "export const later = 1;\n");
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "-m", "later"]);
    let later = xpl_json(&dir, &["live", "--once", "--precise", "off"]);
    assert_eq!(
        later.json["live"]["base"],
        json!({ "rev": "HEAD", "sha": main, "how": "start" })
    );
    // xpl's own folder is not part of the code that changed, even when it is committed
    let ex = guide(&dir);
    let paths: Vec<&str> = ex["change"]["files"]
        .as_array()
        .expect("files")
        .iter()
        .filter_map(|f| f["path"].as_str())
        .collect();
    assert_eq!(paths, ["src/later.ts"]);
    assert_eq!(
        later.json["live"]["change"],
        json!({ "files": 1, "added": 1, "removed": 0 })
    );
}

#[test]
fn uses_a_guide_the_user_names_as_it_is_never_git_ignores_it() {
    let dir = repo();
    assert_eq!(xpl(&dir, &["index", "--precise", "off"]).code, 0);
    assert_eq!(xpl(&dir, &["new", "mine"]).code, 0);
    assert_eq!(once(&dir, &["mine"]).code, 0);
    assert!(!read_file(&dir, ".explainer/.gitignore").contains("mine.explainer.json"));
    assert_eq!(
        read_json(&dir, ".explainer/mine.explainer.json")["views"][0]["id"],
        "view:system"
    );
}

// ─── xpl live keeps the design level ────────────────────────────────────────────────────────────

/// A design level as the agent writes it (reference/live.md, "The design level"), on the change of `work`.
fn design() -> Value {
    json!({
        "nodes": [
            {
                "id": "grp:design-store",
                "label": "Job storage",
                "summary": "Keeps the jobs and hands them out.",
                "members": ["dir:src/store", "file:src/extra.ts", "file:src/queue.ts"],
            },
            {
                "id": "grp:design-work",
                "label": "Work loop",
                "summary": "Takes jobs and runs them.",
                "members": ["file:src/runner.ts"],
                "anchors": [{ "file": "src/worker.ts", "at": "base", "role": "definition" }],
            },
        ],
        "views": [
            {
                "id": "view:design",
                "type": "graph",
                "title": "The design",
                "include": ["grp:design-store", "grp:design-work"],
            },
        ],
        "tours": [
            {
                "id": "tour:live",
                "title": "The runner works alone",
                "summary": "The runner takes over the work loop. Risk: jobs in flight.",
                "steps": [
                    {
                        "id": "design",
                        "view": "view:design",
                        "focus": ["grp:design-work"],
                        "note": "### The runner runs jobs itself\n\nBefore: a worker. Now: the runner.\n\nRisk: jobs in flight.",
                        "code": [{ "file": "src/worker.ts", "at": "base", "role": "definition" }],
                    },
                ],
            },
        ],
    })
}

fn apply_live(dir: &str, patch: &Value) -> Invocation {
    invoke(
        &["apply", "live", "-"],
        InvokeOptions {
            cwd: Some(dir.to_string()),
            stdin: Some(patch.to_string()),
            ..InvokeOptions::default()
        },
    )
}

fn node(dir: &str, id: &str) -> Value {
    find(&guide(dir)["nodes"], id)
        .cloned()
        .unwrap_or(Value::Null)
}

fn base_files(dir: &str, id: &str) -> Vec<String> {
    node(dir, id)["anchors"]
        .as_array()
        .map(|anchors| {
            anchors
                .iter()
                .filter(|a| a["at"] == "base")
                .map(|a| a["file"].as_str().unwrap_or_default().to_string())
                .collect()
        })
        .unwrap_or_default()
}

#[test]
fn makes_a_boxs_deleted_file_a_member_again_when_the_change_no_longer_deletes_it() {
    let dir = repo();
    assert_eq!(once(&dir, &[]).code, 0);
    work(&dir);
    assert_eq!(once(&dir, &[]).code, 0);
    assert_eq!(apply_live(&dir, &design()).code, 0);
    assert_eq!(xpl(&dir, &["validate", "live"]).code, 0);

    // the deleted file comes back: it is no longer code before the change only
    git(&dir, &["checkout", "--", "src/worker.ts"]);
    assert_eq!(once(&dir, &[]).code, 0);
    let validate = xpl(&dir, &["validate", "live"]);
    assert!(format!("{}{}", validate.out, validate.err).contains("no errors"));
    assert_eq!(
        node(&dir, "grp:design-work")["members"],
        json!(["file:src/runner.ts", "file:src/worker.ts"])
    );
    assert!(base_files(&dir, "grp:design-work").is_empty());
    let ex = guide(&dir);
    let step = &find(&ex["tours"], "tour:live").expect("the tour")["steps"][0];
    assert!(step["code"].as_array().is_none_or(Vec::is_empty));
    // the design map draws its own boxes, not dashed boxes of the folders around them
    let view = find(&ex["views"], "view:design").expect("the design view");
    assert_eq!(view["type"], "graph");
    assert_eq!(view["stubs"], json!({ "mode": "none" }));
}

#[test]
fn follows_moved_members_keeps_deleted_ones_as_code_before_the_change_and_goes_with_the_change() {
    let dir = repo();
    assert_eq!(once(&dir, &[]).code, 0);
    work(&dir);
    assert_eq!(once(&dir, &[]).code, 0);
    assert_eq!(apply_live(&dir, &design()).code, 0);

    // moved without git mv; a member that existed at the base deleted; a member new in the change deleted
    git(&dir, &["mv", "src/runner.ts", "src/loop.ts"]);
    std::fs::rename(join(&[&dir, "src/queue.ts"]), join(&[&dir, "src/jobs.ts"])).expect("a move");
    for gone in ["src/store/disk.ts", "src/extra.ts", "src/store/memory.ts"] {
        std::fs::remove_file(join(&[&dir, gone])).expect("a removed file");
    }
    assert_eq!(once(&dir, &[]).code, 0);
    assert_eq!(
        node(&dir, "grp:design-store")["members"],
        json!(["file:src/jobs.ts"])
    );
    assert_eq!(
        base_files(&dir, "grp:design-store"),
        ["src/store/disk.ts", "src/store/memory.ts"]
    );
    assert_eq!(
        node(&dir, "grp:design-work")["members"],
        json!(["file:src/loop.ts"])
    );
    assert_eq!(node(&dir, "grp:design-store")["label"], "Job storage");
    assert_eq!(xpl(&dir, &["validate", "live"]).code, 0);

    // back to the code of the base: no change, so no explanation of one
    git(&dir, &["reset", "-q", "--hard"]);
    git(&dir, &["clean", "-qfd", "src"]);
    let last = once(&dir, &[]);
    assert_eq!(last.err, "");
    assert_eq!(last.code, 0);
    let ex = guide(&dir);
    assert!(ex.get("change").is_none());
    assert!(ids(&ex["nodes"])
        .iter()
        .all(|id| !id.starts_with("grp:design-")));
    assert!(!ids(&ex["views"]).contains(&"view:design".to_string()));
    assert_eq!(ex["tours"], json!([]));
    assert_eq!(xpl(&dir, &["validate", "live"]).code, 0);
}

// ─── xpl live, serving ──────────────────────────────────────────────────────────────────────────

struct Serving {
    url: String,
    abort: AbortController,
    done: std::thread::JoinHandle<Invocation>,
}

impl Serving {
    fn get(&self, path: &str) -> Value {
        let url = format!("{}{}", self.url, path.trim_start_matches('/'));
        fetch(&url, "GET", &[], None, Duration::from_secs(30))
            .expect("an answer")
            .json()
            .expect("JSON")
    }

    fn stop(self) -> Invocation {
        self.abort.abort();
        self.done.join().expect("xpl live ends")
    }
}

fn serve(dir: &str) -> Serving {
    let abort = AbortController::new();
    let (sender, receiver) = std::sync::mpsc::channel::<String>();
    let sender = Mutex::new(sender);
    let options = InvokeOptions {
        cwd: Some(dir.to_string()),
        env: vec![("XPL_VIEWER_HTML".to_string(), Some(write_viewer_stub()))],
        signal: Some(abort.signal.clone()),
        on_server: Some(Arc::new(move |server: &ViewServer| {
            let _ = sender.lock().expect("the sender").send(server.url.clone());
        })),
        ..InvokeOptions::default()
    };
    let done = std::thread::spawn(move || {
        invoke(
            &["live", "--port", "0", "--no-open", "--precise", "off"],
            options,
        )
    });
    let url = loop {
        if let Ok(url) = receiver.recv_timeout(Duration::from_millis(50)) {
            break url;
        }
        if done.is_finished() {
            let r = done.join().expect("xpl live ends");
            panic!("{}", if r.err.is_empty() { r.out } else { r.err });
        }
    };
    Serving { url, abort, done }
}

#[test]
fn follows_the_edits_api_live_and_api_bundle_show_the_change_and_the_new_boxes_a_failed_cycle_waits_for_the_next_edit(
) {
    let dir = repo();
    let live = serve(&dir);
    let first = live.get("/api/live");
    assert_eq!(first["schema"], "xpl-live@1");
    assert_eq!(first["guide"], "live");
    assert_eq!(first["state"], "watching");
    assert_eq!(first["change"], Value::Null);
    assert_eq!(first["error"], Value::Null);
    assert_eq!(first["explanation"]["backend"], "none");
    assert_eq!(first["explanation"]["state"], "off");
    assert_eq!(first["explanation"]["stale"], false);
    assert_eq!(live.get("/api/bundle")["mode"], "live");

    work(&dir);
    let timeout = Duration::from_secs(20);
    poll(
        timeout,
        || live.get("/api/live")["change"]["files"].clone(),
        json!(3),
    );
    let bundle = live.get("/api/bundle");
    assert_eq!(bundle["explainer"]["change"]["worktree"], true);
    let node_ids = ids(&bundle["explainer"]["nodes"]);
    assert!(node_ids.contains(&"file:src/extra.ts".to_string()));
    assert!(!node_ids.contains(&"file:src/worker.ts".to_string()));

    // a guide that cannot be read fails the cycle; the status says so, and the next edit tries again
    write_file(&dir, ".explainer/live.explainer.json", "{ not json");
    write_file(
        &dir,
        "src/extra.ts",
        "export function extra(): number {\n  return 2;\n}\n",
    );
    poll(
        timeout,
        || live.get("/api/live")["state"].clone(),
        json!("failed"),
    );
    assert!(live.get("/api/live")["error"]
        .as_str()
        .is_some_and(|error| error.contains("live.explainer.json")));
    std::fs::remove_file(join(&[&dir, ".explainer/live.explainer.json"])).expect("a removed guide");
    write_file(
        &dir,
        "src/extra.ts",
        "export function extra(): number {\n  return 3;\n}\n",
    );
    poll(
        timeout,
        || live.get("/api/live")["state"].clone(),
        json!("watching"),
    );
    assert_eq!(
        guide(&dir)["change"]["files"].as_array().map(Vec::len),
        Some(3)
    );
    let r = live.stop();
    assert_eq!(r.code, 0);
}

// ─── the live agent ─────────────────────────────────────────────────────────────────────────────

type Answer = Box<dyn Fn(&LiveRun, usize) -> Value + Send + Sync>;

struct Session {
    live: Live,
    runs: Arc<Mutex<Vec<LiveRun>>>,
    out: Arc<Mutex<Vec<String>>>,
    abort: AbortController,
}

/// A live session on `dir` whose agent answers with `answer(run)`, recording each run.
fn session(dir: &str, answer: Answer) -> Session {
    let runs: Arc<Mutex<Vec<LiveRun>>> = Arc::default();
    let out: Arc<Mutex<Vec<String>>> = Arc::default();
    let sink = || {
        let out = out.clone();
        move |text: &str| out.lock().expect("the output").push(text.to_string())
    };
    let io = Io::new(sink(), sink());
    let ctx = create_ctx(
        &io,
        CtxOptions {
            root: dir.to_string(),
            cwd: dir.to_string(),
            env: process_env(),
            json: false,
            index_option: None,
        },
    );
    let abort = AbortController::new();
    let recorded = runs.clone();
    let live = open_live(
        &ctx,
        LiveOptions {
            name: "live".to_string(),
            since: None,
            precise: PreciseMode::Off,
            backend: LiveBackend::Claude,
            agent: Some(Arc::new(move |run: &LiveRun, _signal| {
                let n = {
                    let mut runs = recorded.lock().expect("the runs");
                    runs.push(run.clone());
                    runs.len()
                };
                Ok(answer(run, n))
            })),
            agent_quiet_ms: 0,
            quiet_ms: Some(50),
            poll_ms: Some(50),
            signal: abort.signal.clone(),
        },
    )
    .expect("a live session");
    Session {
        live,
        runs,
        out,
        abort,
    }
}

impl Session {
    fn runs(&self) -> Vec<LiveRun> {
        self.runs.lock().expect("the runs").clone()
    }

    fn explanation(&self) -> Value {
        serde_json::to_value(self.live.status().explanation).expect("JSON")
    }
}

/// The explanation of `work` with its design level (the change spans two parts), clean of lint findings.
fn explanation(summary: &str) -> Value {
    json!({
        "nodes": [
            { "id": "file:src/extra.ts", "label": "Extra number", "summary": "Returns the extra number." },
            {
                "id": "grp:design-extra",
                "label": "Extra number",
                "summary": "Gives the runner one more number to read.",
                "members": ["file:src/extra.ts"],
            },
            {
                "id": "grp:design-store",
                "label": "Job storage",
                "summary": "Keeps the jobs until a worker takes them.",
                "members": ["dir:src/store"],
                "anchors": [{ "file": "src/worker.ts", "at": "base", "role": "definition" }],
            },
        ],
        "views": [
            {
                "id": "view:design",
                "type": "graph",
                "title": "What the change does",
                "include": ["grp:design-extra", "grp:design-store"],
            },
        ],
        "tours": [
            {
                "id": "tour:live",
                "title": "Add an extra number",
                "summary": summary,
                "steps": [
                    {
                        "id": "t1",
                        "view": "view:overview",
                        "focus": ["file:src/extra.ts"],
                        "note": "### A new part\n\nThe new file returns the extra number for the runner.",
                    },
                    {
                        "id": "design",
                        "view": "view:design",
                        "focus": ["grp:design-extra", "grp:design-store"],
                        "note": "### Storage loses its worker\n\nBefore: a worker took the jobs. Now: nothing takes them.\n\nRisk: jobs wait for ever.",
                    },
                    {
                        "id": "design-extra",
                        "view": "view:design",
                        "focus": ["grp:design-extra"],
                        "note": "### One more number\n\nBefore: none. Now: a function returns one.",
                    },
                    {
                        "id": "design-store",
                        "view": "view:design",
                        "focus": ["grp:design-store"],
                        "note": "### The worker is gone\n\nBefore: a worker loop. Now: the store trims each job.",
                    },
                ],
            },
        ],
    })
}

fn tour_summary(dir: &str) -> Value {
    find(&guide(dir)["tours"], "tour:live")
        .map(|tour| tour["summary"].clone())
        .unwrap_or(Value::Null)
}

#[test]
fn applies_the_agents_patch_marks_it_stale_when_the_code_moves_and_runs_again_for_the_new_code() {
    let dir = repo();
    work(&dir);
    let s = session(
        &dir,
        Box::new(|_, n| {
            explanation(if n == 1 {
                "The change adds a file that returns a number. The runner does not call it yet."
            } else {
                "The change now returns 3. The runner does not call it yet."
            })
        }),
    );
    s.live.cycle().expect("a cycle");
    let status = s.explanation();
    assert_eq!(status["stale"], true);
    assert_eq!(status["state"], "idle");
    assert_eq!(status["explainedAt"], Value::Null);
    s.live.explain(false);
    let runs = s.runs();
    assert_eq!(runs.len(), 1);
    assert_eq!(
        runs[0]
            .change
            .as_ref()
            .map(|change| change["worktree"].clone()),
        Some(json!(true))
    );
    assert!(runs[0].before["src/store/memory.ts"].contains("return x;"));
    assert!(runs[0].findings.is_empty());
    let after = s.explanation();
    assert_eq!(after["stale"], false);
    assert_eq!(after["state"], "idle");
    assert_eq!(after["error"], Value::Null);
    assert_ne!(after["explainedAt"], Value::Null);
    assert_eq!(
        tour_summary(&dir),
        "The change adds a file that returns a number. The runner does not call it yet."
    );
    // the same code: no second run
    s.live.explain(false);
    assert_eq!(s.runs().len(), 1);

    let watching = {
        let live = s.live.clone();
        std::thread::spawn(move || live.watch())
    };
    write_file(
        &dir,
        "src/extra.ts",
        "export function extra(): number {\n  return 3;\n}\n",
    );
    let timeout = Duration::from_secs(20);
    poll(timeout, || s.runs().len(), 2);
    poll(
        timeout,
        || tour_summary(&dir),
        json!("The change now returns 3. The runner does not call it yet."),
    );
    assert_eq!(s.explanation()["stale"], false);
    s.abort.abort();
    watching
        .join()
        .expect("the watch ends")
        .expect("the watch succeeds");
}

#[test]
fn still_reads_stale_after_a_cycle_that_only_drops_a_gone_file_from_tour_live() {
    let dir = repo();
    work(&dir);
    write_file(&dir, "src/more.ts", "export const more = 1;\n");
    let s = session(
        &dir,
        Box::new(|_, _| {
            let mut tour =
                explanation("The change adds two small files. The runner does not call them yet.")
                    ["tours"][0]
                    .clone();
            tour["steps"] = json!([
                {
                    "id": "part-src",
                    "view": "view:overview",
                    "focus": ["file:src/extra.ts", "file:src/more.ts"],
                    "note": "### Two new parts\n\nBefore: none. Now: two files that return numbers.",
                },
            ]);
            json!({ "tours": [tour] })
        }),
    );
    s.live.cycle().expect("a cycle");
    s.live.explain(true);
    assert_eq!(s.explanation()["stale"], false);
    // the code moves on; the drafted structure drops the gone file from the tour, which is not an explanation
    std::fs::remove_file(join(&[&dir, "src/more.ts"])).expect("a removed file");
    s.live.cycle().expect("a cycle");
    let ex = guide(&dir);
    let tour = find(&ex["tours"], "tour:live").expect("the tour");
    assert_eq!(tour["steps"][0]["focus"], json!(["file:src/extra.ts"]));
    assert_eq!(s.explanation()["stale"], true);
}

#[test]
fn gives_a_patch_with_lint_findings_back_once_and_applies_the_second_try_when_no_todo_is_left() {
    let dir = repo();
    work(&dir);
    let long = "The change adds a small file to the storage part that returns a number which the runner and the queue can both read again later on. The runner does not call it yet.";
    let s = session(&dir, Box::new(move |_, _| explanation(long)));
    s.live.cycle().expect("a cycle");
    s.live.explain(false);
    let runs = s.runs();
    assert_eq!(runs.len(), 2);
    assert!(runs[1]
        .findings
        .join("\n")
        .contains("tour:live summary (long-sentence)"));
    let status = s.explanation();
    assert_eq!(status["state"], "idle");
    assert_eq!(status["stale"], false);
    assert_eq!(tour_summary(&dir), long);
    assert!(s
        .out
        .lock()
        .expect("the output")
        .join("\n")
        .contains("applied the agent's patch with 1 lint finding"));
}

#[test]
fn gives_the_first_try_back_when_a_change_across_parts_has_no_design_level() {
    let dir = repo();
    work(&dir);
    let plain = explanation("The change adds a file that returns a number. Risk: none yet.");
    let s = session(
        &dir,
        Box::new(move |_, n| {
            if n == 1 {
                let mut tour = plain["tours"][0].clone();
                tour["steps"] = json!([plain["tours"][0]["steps"][0]]);
                json!({ "nodes": [plain["nodes"][0]], "tours": [tour] })
            } else {
                plain.clone()
            }
        }),
    );
    s.live.cycle().expect("a cycle");
    s.live.explain(false);
    let runs = s.runs();
    assert_eq!(runs.len(), 2);
    assert!(runs[1].findings.join("\n").contains(
        "tour:live steps (design-level): the change touches 3 parts but the guide has no design level"
    ));
    assert!(ids(&guide(&dir)["views"]).contains(&"view:design".to_string()));
}

#[test]
fn gives_a_patch_with_lint_findings_back_once_then_reports_the_failure_and_applies_nothing() {
    let dir = repo();
    work(&dir);
    let s = session(&dir, Box::new(|_, _| explanation("TODO: write this.")));
    s.live.cycle().expect("a cycle");
    let before = read_file(&dir, ".explainer/live.explainer.json");
    s.live.explain(false);
    let runs = s.runs();
    assert_eq!(runs.len(), 2);
    assert!(runs[1]
        .findings
        .join("\n")
        .contains("tour:live summary (todo-left)"));
    let status = s.explanation();
    assert_eq!(status["state"], "failed");
    assert_eq!(status["stale"], true);
    assert!(status["error"]
        .as_str()
        .is_some_and(|error| error.contains("leaves a TODO, so nothing was applied")));
    assert_eq!(read_file(&dir, ".explainer/live.explainer.json"), before);
}
