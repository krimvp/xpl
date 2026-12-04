//! Tests of `watch.rs` and `watch_control.rs`.
//!
//! The first tests drive `settle_builds`, `watch_repository` and `watch_control` in the process, and check what
//! does not depend on timing: which hooks run in which order, what the record says once a build is published,
//! paused or stopped, and what is printed. The tests after them port `packages/cli/test/watch.test.ts`, which
//! reaches the watcher through `xpl service start --watch` and `xpl service pause|resume|stop`. `xpl bundle`
//! is not ported yet: the TypeScript CLI runs it on the same files.

mod common;
mod service_common;

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use common::{copy_fixture, indexed_copy, indexed_copy_with_guides, write_file};
use xpl_cli::context::{create_ctx, process_env, AbortController, Ctx, CtxOptions, Io};
use xpl_cli::errors::{CliError, CliResult};
use xpl_cli::watch::{settle_builds, watch_repository, SettleHooks, SettleOptions, WatchOptions};
use xpl_cli::watch_control::{watch_control, WatchAction, WatchControlOptions};
use xpl_cli::watch_state::{read_watch_state, PreciseMode, WatchPhase, WatchState};
use xpl_indexer::{BuildIndexResult, IndexInputs};

type Lines = Arc<Mutex<Vec<String>>>;

fn ctx(dir: &str, json: bool) -> (Ctx, Lines, Lines) {
    let (out, err): (Lines, Lines) = (Arc::default(), Arc::default());
    let sink = |lines: &Lines| {
        let lines = lines.clone();
        move |text: &str| lines.lock().expect("the lines").push(text.to_string())
    };
    let io = Io::new(sink(&out), sink(&err));
    let ctx = create_ctx(
        &io,
        CtxOptions {
            root: dir.to_string(),
            cwd: dir.to_string(),
            env: process_env(),
            json,
            index_option: None,
        },
    );
    (ctx, out, err)
}

/// Waits (at most a minute) until the record of `dir` satisfies `done`.
fn wait_for(dir: &str, done: impl Fn(&WatchState) -> bool) -> WatchState {
    let start = Instant::now();
    loop {
        if let Ok(Some(state)) = read_watch_state(dir) {
            if done(&state) {
                return state;
            }
        }
        assert!(
            start.elapsed() < Duration::from_secs(60),
            "the watch record of {dir} never got there"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Hooks that write down what ran and publish nothing themselves.
struct Recorder {
    events: Vec<String>,
    wanted: bool,
    /// Called on each publish with its number (1, 2, ...).
    #[allow(clippy::type_complexity)]
    on_publish: Box<dyn FnMut(usize)>,
    /// Called on each failure with its number.
    #[allow(clippy::type_complexity)]
    on_failure: Box<dyn FnMut(usize)>,
}

impl Recorder {
    fn count(&self, event: &str) -> usize {
        self.events
            .iter()
            .filter(|seen| seen.starts_with(event))
            .count()
    }
}

impl SettleHooks for Recorder {
    fn observe(&mut self, _inputs: &IndexInputs) -> CliResult<()> {
        self.events.push("observe".to_string());
        self.wanted = true;
        Ok(())
    }
    fn wanted(&self) -> bool {
        self.wanted
    }
    fn building(&mut self, _inputs: &IndexInputs) -> CliResult<()> {
        self.events.push("building".to_string());
        Ok(())
    }
    fn publish(&mut self, result: BuildIndexResult, _inputs: &IndexInputs) -> CliResult<bool> {
        self.events
            .push(format!("publish {} files", result.index.files.len()));
        self.wanted = false;
        let count = self.count("publish");
        (self.on_publish)(count);
        Ok(true)
    }
    fn superseded(&mut self) -> CliResult<()> {
        self.events.push("superseded".to_string());
        Ok(())
    }
    fn failed(&mut self, error: CliError) -> CliResult<()> {
        self.events.push(format!("failed: {}", error.message));
        let count = self.count("failed");
        (self.on_failure)(count);
        Ok(())
    }
}

fn settle(dir: &str, precise: PreciseMode, stop: &AbortController, hooks: &mut Recorder) {
    let (ctx, _, _) = ctx(dir, false);
    let options = SettleOptions {
        precise,
        scip: None,
        signal: &stop.signal,
        quiet_ms: Some(0),
        poll_ms: Some(20),
    };
    settle_builds(&ctx, &options, hooks).expect("the loop ends without an error");
}

#[test]
fn builds_each_settled_revision_once_and_observes_the_edit_after_a_publish() {
    let dir = copy_fixture("py-jobrunner");
    let stop = AbortController::new();
    let (edit_dir, abort) = (dir.clone(), stop.clone());
    let mut hooks = Recorder {
        events: Vec::new(),
        wanted: false,
        on_publish: Box::new(move |count| {
            if count == 1 {
                write_file(
                    &edit_dir,
                    "jobrunner/added.py",
                    "def added():\n    return 1\n",
                );
            } else {
                abort.abort();
            }
        }),
        on_failure: Box::new(|_| {}),
    };
    settle(&dir, PreciseMode::Off, &stop, &mut hooks);
    assert_eq!(
        hooks.events,
        [
            "observe",
            "building",
            "publish 12 files",
            "observe",
            "building",
            "publish 13 files"
        ]
    );
}

#[test]
fn a_failed_build_is_not_retried_until_the_inputs_change() {
    // Rust has no precise tool here: `--precise require` fails every build
    let dir = copy_fixture("rs-jobrunner");
    let stop = AbortController::new();
    let (edit_dir, abort) = (dir.clone(), stop.clone());
    let mut hooks = Recorder {
        events: Vec::new(),
        wanted: false,
        on_publish: Box::new(|_| {}),
        on_failure: Box::new(move |count| {
            if count == 1 {
                // many polls with nothing new, then an edit
                std::thread::sleep(Duration::from_millis(300));
                write_file(
                    &edit_dir,
                    "src/added.rs",
                    "pub fn added() -> i32 {\n    1\n}\n",
                );
            } else {
                abort.abort();
            }
        }),
    };
    settle(&dir, PreciseMode::Require, &stop, &mut hooks);
    assert_eq!(hooks.count("building"), 2, "{:?}", hooks.events);
    assert_eq!(hooks.events.len(), 6, "{:?}", hooks.events);
    assert!(hooks.events[2].contains("rust"), "{:?}", hooks.events);
}

fn watch_options(stop: &AbortController) -> WatchOptions {
    WatchOptions {
        instance_id: "instance-1".to_string(),
        precise: PreciseMode::Off,
        scip: None,
        signal: stop.signal.clone(),
        terminal_state: None,
    }
}

#[test]
fn publishes_the_index_and_the_guide_inventory_then_records_the_stop() {
    let dir = indexed_copy_with_guides("py-jobrunner");
    let (ctx, out, err) = ctx(&dir, false);
    let stop = AbortController::new();
    let options = watch_options(&stop);
    let watcher = std::thread::spawn(move || watch_repository(&ctx, options));
    let current = wait_for(&dir, |state| state.state == WatchPhase::Current);
    assert_eq!(current.generation, 1);
    assert!(!current.stale);
    assert_eq!(current.instance_id, "instance-1");
    assert_eq!(current.precise, Some(PreciseMode::Off));
    let index = current.index.clone().expect("an index");
    assert_eq!(
        index.path,
        format!(".explainer/index-{}.json", index.commit)
    );
    assert!(std::path::Path::new(&format!("{dir}/{}", index.path)).is_file());
    stop.abort();
    watcher
        .join()
        .expect("the watcher ends")
        .expect("the watcher succeeds");
    let stopped = read_watch_state(&dir).expect("a record").expect("a record");
    assert_eq!(stopped.state, WatchPhase::Stopped);
    assert!(!stopped.stale, "nothing changed since the publish");
    assert_eq!(stopped.fingerprint, current.fingerprint);
    let out = out.lock().expect("the output").join("\n");
    let mut lines = out.lines();
    let first = lines.next().unwrap_or_default();
    assert!(
        first.starts_with(&format!("watch current: index {}; ", index.commit))
            && first.ends_with(" guides need attention (xpl status --all)"),
        "{out}"
    );
    assert!(
        lines
            .next()
            .is_some_and(|line| line.starts_with("jobrunner: ") && line.ends_with(" missing")),
        "{out}"
    );
    assert!(err.lock().expect("the errors").is_empty());
}

#[test]
fn with_json_emits_the_record_and_the_guides() {
    let dir = indexed_copy_with_guides("py-jobrunner");
    let (ctx, out, _) = ctx(&dir, true);
    let stop = AbortController::new();
    let options = watch_options(&stop);
    let watcher = std::thread::spawn(move || watch_repository(&ctx, options));
    wait_for(&dir, |state| state.state == WatchPhase::Current);
    stop.abort();
    watcher
        .join()
        .expect("the watcher ends")
        .expect("the watcher succeeds");
    let out = out.lock().expect("the output").join("\n");
    let emitted: serde_json::Value = serde_json::from_str(&out).expect("one JSON object");
    assert_eq!(emitted["ok"], true);
    assert_eq!(emitted["watch"]["state"], "current");
    assert_eq!(emitted["watch"]["generation"], 1);
    assert_eq!(emitted["guides"][0]["name"], "jobrunner");
}

#[test]
fn a_failed_build_is_recorded_and_warned_once() {
    let dir = indexed_copy("rs-jobrunner");
    let (ctx, _, err) = ctx(&dir, false);
    let stop = AbortController::new();
    let options = WatchOptions {
        precise: PreciseMode::Require,
        ..watch_options(&stop)
    };
    let watcher = std::thread::spawn(move || watch_repository(&ctx, options));
    let failed = wait_for(&dir, |state| state.state == WatchPhase::Failed);
    assert!(failed.stale);
    std::thread::sleep(Duration::from_millis(1200));
    stop.abort();
    watcher
        .join()
        .expect("the watcher ends")
        .expect("the watcher succeeds");
    let err = err.lock().expect("the errors").clone();
    assert_eq!(err.len(), 1, "{err:?}");
    assert_eq!(
        err[0],
        format!(
            "warning: watch failed; last snapshot is out of date: {}",
            failed.error.expect("an error")
        )
    );
    let stopped = read_watch_state(&dir).expect("a record").expect("a record");
    assert_eq!((stopped.state, stopped.stale), (WatchPhase::Stopped, true));
}

#[test]
fn pause_marks_the_record_paused_and_stale_resume_rebuilds_and_close_stops() {
    let dir = indexed_copy_with_guides("py-jobrunner");
    let (ctx, _, _) = ctx(&dir, false);
    let service = AbortController::new();
    let failures = Arc::new(Mutex::new(0));
    let counted = failures.clone();
    let control = watch_control(
        &ctx,
        WatchControlOptions {
            instance_id: "instance-1".to_string(),
            precise: PreciseMode::Off,
            scip: None,
        },
        service.signal.clone(),
        move || *counted.lock().expect("the count") += 1,
    );
    control.change(WatchAction::Resume).expect("a resume");
    wait_for(&dir, |state| state.state == WatchPhase::Current);
    control.change(WatchAction::Pause).expect("a pause");
    let paused = read_watch_state(&dir).expect("a record").expect("a record");
    assert_eq!((paused.state, paused.stale), (WatchPhase::Paused, true));
    assert_eq!(paused.generation, 1);
    // a second pause changes nothing
    control.change(WatchAction::Pause).expect("a pause");
    control.change(WatchAction::Resume).expect("a resume");
    control
        .change(WatchAction::Resume)
        .expect("a resume of a running watch does nothing");
    let current = wait_for(&dir, |state| state.state == WatchPhase::Current);
    assert_eq!(current.generation, 2);
    control.close();
    let stopped = read_watch_state(&dir).expect("a record").expect("a record");
    assert_eq!((stopped.state, stopped.stale), (WatchPhase::Stopped, false));
    let refused = control
        .change(WatchAction::Resume)
        .expect_err("a closed control refuses");
    assert_eq!(refused.message, "service is stopping");
    assert_eq!(*failures.lock().expect("the count"), 0);
}

// ─── watch.test.ts ──────────────────────────────────────────────────────────────────────────────

/// The registry of index providers is one per process and one test replaces it: the tests that start a
/// watching service run one at a time, as vitest runs the tests of a file.
static SERVICE: Mutex<()> = Mutex::new(());

static VIEWER: std::sync::LazyLock<String> = std::sync::LazyLock::new(common::write_viewer_stub);

const WATCH_PATH: &str = ".explainer/service/watch.json";

fn serial() -> std::sync::MutexGuard<'static, ()> {
    SERVICE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// `xpl service start demo --port 0 <options>` in `root`, until it serves.
fn start(root: &str, options: &[&str]) -> service_common::Running {
    let mut argv = vec!["service", "start", "demo", "--port", "0"];
    argv.extend_from_slice(options);
    service_common::serve(&argv, service_common::with_viewer(Some(root), &VIEWER))
}

/// `indexedFixture()`, `xpl new demo`, `xpl apply demo <PATCH_PATH>`.
fn setup() -> String {
    service_common::demo_with_patch()
}

fn watch_record(root: &str) -> Option<serde_json::Value> {
    std::fs::read_to_string(xpl_cli::node_path::join(&[root, WATCH_PATH]))
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
}

/// Waits (15 s) for a current record newer than generation `after`.
fn current(root: &str, after: i64) -> serde_json::Value {
    let start = Instant::now();
    loop {
        if let Some(record) = watch_record(root) {
            if record["state"] == "current" && record["generation"].as_i64().unwrap_or(0) > after {
                return record;
            }
        }
        assert!(
            start.elapsed() < Duration::from_secs(15),
            "{}",
            watch_record(root).unwrap_or_default()
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn generation(record: &serde_json::Value) -> i64 {
    record["generation"].as_i64().expect("a generation")
}

fn delay(ms: u64) {
    std::thread::sleep(Duration::from_millis(ms));
}

/// `(await buildIndex({ root, precise })).index`, as JSON.
fn built(root: &str, precise: &str) -> serde_json::Value {
    let result = xpl_indexer::build::build_index(xpl_indexer::build::BuildIndexOptions {
        precise: Some(precise),
        ..xpl_indexer::build::BuildIndexOptions::new(root)
    })
    .expect("an index");
    serde_json::to_value(result.index).expect("JSON")
}

fn findings_with<'a>(report: &'a serde_json::Value, code: &str) -> Vec<&'a serde_json::Value> {
    report["findings"]
        .as_array()
        .map(|findings| findings.iter().filter(|f| f["code"] == code).collect())
        .unwrap_or_default()
}

fn ready_patch(summary: &str) -> serde_json::Value {
    serde_json::json!({
        "nodes": [{
            "id": "sym:src/runner.ts#Runner.dispatch",
            "summary": summary,
            "anchors": [{ "file": "src/runner.ts", "symbol": "Runner.dispatch", "role": "definition" }],
        }],
        "views": [{
            "id": "view:dispatch",
            "type": "graph",
            "title": "Dispatching a job",
            "include": ["sym:src/runner.ts#Runner.dispatch"],
            "stubs": { "mode": "none" },
        }],
    })
}

/// `xpl apply ready - --actor user` with `patch` on stdin.
fn apply_user(root: &str, patch: &serde_json::Value) -> common::Invocation {
    common::invoke(
        &["apply", "ready", "-", "--actor", "user"],
        common::InvokeOptions {
            cwd: Some(root.to_string()),
            stdin: Some(patch.to_string()),
            ..common::InvokeOptions::default()
        },
    )
}

/// `withRepositoryLock(root, .explainer/.gitignore, ...)` held on a thread until it is released.
struct HeldLock {
    release: Arc<service_common::Deferred<()>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl HeldLock {
    fn take(root: &str) -> HeldLock {
        let acquired = service_common::Deferred::<()>::new();
        let release = service_common::Deferred::<()>::new();
        let thread = {
            let (root, acquired, release) = (root.to_string(), acquired.clone(), release.clone());
            std::thread::spawn(move || {
                let path = xpl_cli::node_path::join(&[&root, ".explainer/.gitignore"]);
                xpl_cli::fsutil::with_repository_lock(&root, &path, || {
                    acquired.resolve(());
                    release.wait();
                    Ok(())
                })
                .expect("the lock");
            })
        };
        acquired.wait();
        HeldLock {
            release,
            thread: Some(thread),
        }
    }

    fn release(&mut self) {
        self.release.resolve(());
        if let Some(thread) = self.thread.take() {
            thread.join().expect("the lock is released");
        }
    }
}

impl Drop for HeldLock {
    fn drop(&mut self) {
        self.release();
    }
}

/// The path of the index a build of the working tree publishes, once its lock file shows.
fn obsolete_target(root: &str) -> String {
    let obsolete = built(root, "off");
    let commit = obsolete["commit"].as_str().expect("a commit");
    let target = xpl_cli::node_path::join(&[root, ".explainer", &format!("index-{commit}.json")]);
    service_common::poll(
        Duration::from_secs(15),
        || std::path::Path::new(&format!("{target}.lock")).exists(),
        true,
    );
    target
}

#[test]
fn pauses_without_releasing_its_checked_pointer_resumes_edits_and_keeps_drift_or_missing_evidence_unready(
) {
    let _serial = serial();
    let root = setup();
    assert_eq!(common::xpl(&root, &["new", "ready"]).code, 0);
    let patch = apply_user(
        &root,
        &ready_patch("Dispatch runs a queued job on a leased worker."),
    );
    assert_eq!(patch.code, 0, "{}", patch.err);
    let guide = common::read_file(&root, ".explainer/ready.explainer.json");
    let mut running = start(&root, &["--watch"]);
    let base = running.base();
    let first = current(&root, 0);
    assert_eq!(
        common::xpl_json(&root, &["ready", "ready"]).json["ready"],
        true
    );
    let paused = common::xpl_json(&root, &["service", "pause"]);
    assert_eq!(paused.code, 0, "{}", paused.err);
    service_common::assert_matches(
        &paused.json["watch"],
        &serde_json::json!({
            "state": "paused",
            "stale": true,
            "generation": first["generation"],
            "index": first["index"],
        }),
    );
    assert_eq!(paused.json["state"], "running");
    let paused_ready = common::xpl_json(&root, &["ready", "ready"]).json;
    assert_eq!(paused_ready["ready"], false);
    let stale = findings_with(&paused_ready, "stale-index");
    assert_eq!(stale.len(), 1);
    assert_eq!(stale[0]["severity"], "error");
    assert!(stale[0]["message"]
        .as_str()
        .is_some_and(|message| message.contains("watch paused")));
    let paused_export = service_common::body(&service_common::get(&format!("{base}/api/export")));
    assert_eq!(paused_export["exportInfo"]["report"]["ready"], false);
    write_file(
        &root,
        "tsconfig.json",
        r#"{"compilerOptions":{"target":"ES2022"}}"#,
    );
    common::edit_file(&root, "src/runner.ts", |text| {
        text.replacen("this.queue.pop()", "this.queue.pop(123)", 1)
    });
    std::fs::remove_file(xpl_cli::node_path::join(&[&root, "src/queue.ts"])).expect("removed");
    delay(1600);
    assert_eq!(
        watch_record(&root).expect("a record")["generation"],
        first["generation"]
    );
    assert_eq!(
        common::xpl_json(&root, &["ready", "ready"]).json["ready"],
        false
    );
    let resumed = common::xpl_json(&root, &["service", "resume"]);
    assert_eq!(resumed.code, 0, "{}", resumed.err);
    let next = current(&root, generation(&first));
    assert_eq!(
        common::read_json(&root, next["index"]["path"].as_str().expect("a path")),
        built(&root, "off")
    );
    let response = service_common::get(&format!("{base}/api/watch"));
    assert_eq!(response.status, 200);
    let attention = service_common::body(&response);
    let demo = attention["guides"]
        .as_array()
        .and_then(|guides| guides.iter().find(|g| g["name"] == "demo"))
        .expect("demo");
    service_common::assert_matches(
        &demo["counts"],
        &serde_json::json!({ "drifted": 2, "missing": 2 }),
    );
    assert_eq!(
        common::xpl_json(&root, &["ready", "ready"]).json["ready"],
        false
    );
    let exported = service_common::body(&service_common::get(&format!("{base}/api/export")));
    assert_eq!(exported["exportInfo"]["report"]["ready"], false);
    let codes: Vec<&str> = exported["exportInfo"]["report"]["findings"]
        .as_array()
        .expect("findings")
        .iter()
        .filter_map(|f| f["code"].as_str())
        .collect();
    assert!(codes.contains(&"anchor-drifted") && codes.contains(&"anchor-missing"));
    write_file(&root, ".explainer/held.patch.json", r#"{"nodes":[]}"#);
    write_file(&root, ".explainer/requests.json", "[]");
    write_file(
        &root,
        "export.html",
        r#"<script id="xpl-data" type="application/json">{"schema":"code-explainer/bundle@0"}</script>"#,
    );
    // Allow enough polls for an output-triggered generation to violate the contract.
    delay(1800);
    assert_eq!(
        watch_record(&root).expect("a record")["generation"],
        next["generation"]
    );
    assert_eq!(
        common::read_file(&root, ".explainer/ready.explainer.json"),
        guide
    );
    // Isolate missing evidence: readiness must fail even with no surviving drifted anchor.
    std::fs::remove_file(xpl_cli::node_path::join(&[&root, "src/runner.ts"])).expect("removed");
    current(&root, generation(&next));
    let missing_ready = common::xpl_json(&root, &["ready", "ready"]).json;
    assert_eq!(missing_ready["ready"], false);
    service_common::assert_matches(
        &serde_json::json!(findings_with(&missing_ready, "anchor-missing")),
        &serde_json::json!([{ "elementId": "sym:src/runner.ts#Runner.dispatch", "severity": "error" }]),
    );
    assert!(findings_with(&missing_ready, "anchor-drifted").is_empty());
    running.stop();
}

#[test]
fn drains_a_publication_blocked_on_locks_before_pausing_and_cannot_publish_its_cancelled_result() {
    let _serial = serial();
    let root = setup();
    let mut running = start(&root, &["--watch"]);
    let first = current(&root, 0);
    let mut lock = HeldLock::take(&root);
    write_file(&root, "README.md", "held publication\n");
    let target = obsolete_target(&root);
    let pausing = {
        let root = root.clone();
        std::thread::spawn(move || common::xpl_json(&root, &["service", "pause"]))
    };
    service_common::poll(
        Duration::from_secs(5),
        || watch_record(&root).map(|record| record["state"].clone()),
        Some(serde_json::json!("paused")),
    );
    lock.release();
    let paused = pausing.join().expect("pause ends");
    assert_eq!(paused.code, 0, "{}", paused.err);
    service_common::assert_matches(
        &watch_record(&root).expect("a record"),
        &serde_json::json!({
            "state": "paused",
            "stale": true,
            "generation": first["generation"],
            "index": first["index"],
        }),
    );
    assert!(!std::path::Path::new(&target).exists());
    assert_eq!(common::xpl(&root, &["service", "pause"]).code, 0);
    let resumes: Vec<i32> = (0..2)
        .map(|_| {
            let root = root.clone();
            std::thread::spawn(move || common::xpl(&root, &["service", "resume"]).code)
        })
        .collect::<Vec<_>>()
        .into_iter()
        .map(|handle| handle.join().expect("resume ends"))
        .collect();
    assert_eq!(resumes, [0, 0]);
    assert_eq!(
        generation(&current(&root, generation(&first))),
        generation(&first) + 1
    );
    running.stop();
}

#[test]
#[ignore = "needs a seam to observe file reads: TypeScript spies on fs.promises.readFile and open"]
fn polls_an_unchanged_repository_without_reading_source_contents() {}

fn fences_a_build_after_waiting_for_all_publication_locks(change: &str) {
    let _serial = serial();
    let root = setup();
    let mut running = start(&root, &["--watch", "--precise", "off"]);
    let first = current(&root, 0);
    let mut lock = HeldLock::take(&root);
    write_file(&root, "README.md", "obsolete publication\n");
    let target = obsolete_target(&root);
    if change == "cancelled" {
        running.abort();
        lock.release();
        running.done();
        service_common::assert_matches(
            &watch_record(&root).expect("a record"),
            &serde_json::json!({
                "state": "stopped",
                "stale": true,
                "generation": first["generation"],
                "index": first["index"],
            }),
        );
    } else {
        write_file(&root, "README.md", "latest publication\n");
        lock.release();
        let latest = current(&root, generation(&first));
        assert_eq!(generation(&latest), generation(&first) + 1);
        assert_eq!(
            common::read_json(&root, latest["index"]["path"].as_str().expect("a path")),
            built(&root, "off")
        );
    }
    assert!(!std::path::Path::new(&target).exists());
    running.stop();
}

#[test]
fn fences_a_superseded_build_after_waiting_for_all_publication_locks() {
    fences_a_build_after_waiting_for_all_publication_locks("superseded");
}

#[test]
fn fences_a_cancelled_build_after_waiting_for_all_publication_locks() {
    fences_a_build_after_waiting_for_all_publication_locks("cancelled");
}

#[test]
fn coalesces_edits_and_inventories_every_guide_without_changing_prose_or_feedback_stops_output_loops(
) {
    let _serial = serial();
    let root = setup();
    assert_eq!(common::xpl(&root, &["new", "empty"]).code, 0);
    assert_eq!(common::xpl(&root, &["new", "ready"]).code, 0);
    let patched = apply_user(
        &root,
        &ready_patch("Dispatch takes a waiting job and runs it on a leased worker."),
    );
    assert_eq!(patched.code, 0, "{}", patched.err);
    write_file(
        &root,
        ".explainer/requests.json",
        &serde_json::json!([{ "elementId": "file:src/queue.ts", "note": "keep" }]).to_string(),
    );
    let guide = common::read_file(&root, ".explainer/demo.explainer.json");
    let feedback = common::read_file(&root, ".explainer/requests.json");
    common::git(&root, &["init", "-q"]);
    common::git(&root, &["add", "-A"]);
    common::git(&root, &["commit", "-qm", "clean baseline"]);
    let head = common::git(&root, &["rev-parse", "HEAD"])[..7].to_string();
    let mut running = start(&root, &["--watch", "--precise", "off"]);
    let first = current(&root, 0);
    assert_eq!(
        common::xpl_json(&root, &["ready", "ready"]).json["ready"],
        true
    );
    assert_eq!(first["index"]["commit"], head.as_str());
    let generated = common::xpl_ts(&root, &["bundle", "ready", "--draft", "-o", "export.html"]);
    assert_eq!(generated.code, 0, "{}", generated.err);
    write_file(&root, "maintenance.patch.json", r#"{"nodes":[]}"#);
    write_file(&root, "package-lock.json", "{}");
    // Give clean-to-dirty output pollution several watch polls to trigger a build.
    delay(1800);
    service_common::assert_matches(
        &watch_record(&root).expect("a record"),
        &serde_json::json!({ "generation": first["generation"], "index": { "commit": head } }),
    );
    let source = common::read_file(&root, "src/queue.ts");
    write_file(&root, "src/queue.ts", &format!("// moved\n{source}"));
    write_file(
        &root,
        "src/queue.ts",
        &format!("// moved twice\n// moved\n{source}"),
    );
    let moved = current(&root, generation(&first));
    assert_eq!(generation(&moved), generation(&first) + 1);
    let inventory = common::xpl_json(&root, &["status", "--all"]).json;
    let names: Vec<&serde_json::Value> = inventory["guides"]
        .as_array()
        .expect("guides")
        .iter()
        .map(|g| &g["name"])
        .collect();
    assert_eq!(names, ["demo", "empty", "ready"]);
    service_common::assert_matches(
        &inventory["guides"][0]["anchors"]["counts"],
        &serde_json::json!({ "drifted": 0, "missing": 0 }),
    );
    assert_eq!(inventory["guides"][0]["anchors"]["counts"]["moved"], 2);
    assert_eq!(inventory["guides"][0]["attention"], false);
    let bundle = service_common::body(&service_common::get(&format!(
        "{}/api/bundle",
        running.base()
    )));
    assert_eq!(bundle["index"]["commit"], moved["index"]["commit"]);
    assert_eq!(
        common::read_file(&root, ".explainer/demo.explainer.json"),
        guide
    );
    assert_eq!(
        common::read_file(&root, ".explainer/requests.json"),
        feedback
    );
    let checked_index = common::read_json(&root, moved["index"]["path"].as_str().expect("a path"));
    let write = |index: &serde_json::Value| {
        let index: xpl_core::SymbolIndex = serde_json::from_value(index.clone()).expect("an index");
        xpl_indexer::build::write_index(&root, &index, None).expect("written");
    };
    let mut without_refs = checked_index.clone();
    without_refs["refs"] = serde_json::json!([]);
    write(&without_refs);
    let replaced = common::xpl_json(&root, &["ready", "ready"]);
    assert_eq!(replaced.json["ready"], false);
    let messages: Vec<&serde_json::Value> = findings_with(&replaced.json, "stale-index")
        .into_iter()
        .map(|f| &f["message"])
        .collect();
    assert_eq!(messages.len(), 1);
    assert!(messages[0]
        .as_str()
        .is_some_and(|message| message.contains("watched index was replaced")));
    write(&checked_index);
    common::edit_file(&root, "src/runner.ts", |text| {
        text.replacen("this.queue.pop()", "this.queue.pop(123)", 1)
    });
    let drifted = current(&root, generation(&moved));
    let affected = common::xpl_json(&root, &["status", "--all"]).json["guides"][0].clone();
    assert_eq!(affected["attention"], true);
    assert_eq!(affected["anchors"]["counts"]["drifted"], 2);
    let user_owned = common::xpl_json(&root, &["status", "--all"]).json["guides"][2].clone();
    service_common::assert_matches(
        &user_owned["driftedOther"],
        &serde_json::json!([{ "elementId": "sym:src/runner.ts#Runner.dispatch", "origin": "user" }]),
    );
    assert_eq!(
        common::xpl_json(&root, &["ready", "ready"]).json["ready"],
        false
    );
    let exported = common::xpl_ts(
        &root,
        &["bundle", "ready", "--out", "export.html", "--json"],
    );
    assert_eq!(exported.code, 1);
    let exported: serde_json::Value = serde_json::from_str(&exported.out).expect("JSON");
    let elements: Vec<&serde_json::Value> = findings_with(&exported["readiness"], "anchor-drifted")
        .into_iter()
        .map(|f| &f["elementId"])
        .collect();
    assert_eq!(elements, ["sym:src/runner.ts#Runner.dispatch"]);
    write_file(&root, ".explainer/held.patch.json", r#"{"nodes":[]}"#);
    write_file(
        &root,
        "export.html",
        r#"<script id="xpl-data" type="application/json">{"schema":"code-explainer/bundle@0"}</script>"#,
    );
    // A fixed delay gives an unintended rebuild time to fail this negative contract.
    delay(1800);
    assert_eq!(
        watch_record(&root).expect("a record")["generation"],
        drifted["generation"]
    );
    assert_eq!(
        common::read_file(&root, ".explainer/demo.explainer.json"),
        guide
    );
    assert_eq!(
        common::read_file(&root, ".explainer/requests.json"),
        feedback
    );
    running.stop();
}

#[test]
fn publishes_the_clean_run_snapshot_and_status_after_source_discovery_edits_including_a_rename_and_deletion(
) {
    let _serial = serial();
    let root = setup();
    common::git(&root, &["init", "-q"]);
    write_file(
        &root,
        ".gitignore",
        "hidden.ts\ntsconfig.json\n.explainer/\n",
    );
    write_file(&root, "hidden.ts", "export const hidden = 1;\n");
    common::git(&root, &["add", "-A"]);
    common::git(&root, &["commit", "-qm", "initial"]);
    let mut running = start(&root, &["--watch", "--precise", "off"]);
    let mut state = current(&root, 0);
    let path = |p: &str| xpl_cli::node_path::join(&[&root, p]);
    let edits: Vec<Box<dyn Fn()>> = vec![
        Box::new(|| {
            write_file(&root, "src/added.ts", "export const added = 1;\n");
        }),
        Box::new(|| std::fs::rename(path("src/added.ts"), path("src/renamed.ts")).expect("moved")),
        Box::new(|| std::fs::remove_file(path("src/queue.ts")).expect("removed")),
        Box::new(|| {
            write_file(
                &root,
                "tsconfig.json",
                r#"{"compilerOptions":{"target":"ES2022"}}"#,
            );
        }),
        Box::new(|| {
            write_file(&root, ".gitignore", "tsconfig.json\n.explainer/\n");
        }),
    ];
    for edit in edits {
        edit();
        state = current(&root, generation(&state));
        let published = common::read_json(&root, state["index"]["path"].as_str().expect("a path"));
        assert_eq!(published, built(&root, "off"));
        let live = common::xpl_json(&root, &["status", "--all"]).json["guides"].clone();
        let clean_root = common::clone_dir(&root);
        std::fs::remove_file(xpl_cli::node_path::join(&[&clean_root, WATCH_PATH]))
            .expect("removed");
        assert_eq!(
            common::xpl(&clean_root, &["index", "--precise", "off"]).code,
            0
        );
        let clean = common::xpl_json(&clean_root, &["status", "--all"]).json["guides"].clone();
        assert_eq!(live, clean);
    }
    assert_eq!(
        common::xpl_json(&root, &["status", "--all"]).json["guides"][0]["anchors"]["counts"]
            ["missing"],
        2
    );
    let files: Vec<serde_json::Value> =
        common::read_json(&root, state["index"]["path"].as_str().expect("a path"))["files"]
            .as_array()
            .expect("files")
            .iter()
            .map(|f| f["path"].clone())
            .collect();
    assert!(files.contains(&serde_json::json!("hidden.ts")));
    running.stop();
}

/// The `IndexProvider` of the test: it holds, fails or answers as `mode` says.
struct ControlledProvider {
    mode: Arc<Mutex<&'static str>>,
    entered: Arc<Mutex<Arc<service_common::Deferred<()>>>>,
    hold: Arc<Mutex<Arc<service_common::Deferred<()>>>>,
}

impl xpl_indexer::languages::types::ConfigurationReader for ControlledProvider {}

impl xpl_indexer::providers::IndexProvider for ControlledProvider {
    fn id(&self) -> &str {
        "watch-test"
    }
    fn languages(&self) -> &[xpl_core::schema::FileLanguage] {
        &[xpl_core::schema::FileLanguage::Typescript]
    }
    fn capabilities(&self) -> xpl_core::schema::AnalysisCapabilities {
        serde_json::from_value(serde_json::json!({ "call": "supported" })).expect("capabilities")
    }
    fn analyze(
        &self,
        input: &xpl_indexer::providers::ProviderInput<'_>,
    ) -> Result<xpl_indexer::providers::ProviderOutput, xpl_core::Error> {
        let mode = *self.mode.lock().expect("the mode");
        if mode == "held" {
            self.entered.lock().expect("entered").resolve(());
            let hold = self.hold.lock().expect("hold").clone();
            hold.wait();
        }
        if *self.mode.lock().expect("the mode") == "fail" {
            return Err(xpl_core::Error::new("controlled provider failure"));
        }
        let hashes: serde_json::Map<String, serde_json::Value> = input
            .files
            .iter()
            .map(|f| (f.path.to_string(), serde_json::json!(f.hash)))
            .collect();
        let analyzed: Vec<String> = input
            .files
            .iter()
            .filter(|f| input.languages.contains(&f.language))
            .map(|f| f.path.to_string())
            .collect();
        let output = serde_json::json!({
            "provider": self.id(),
            "version": "1",
            "configuration": "controlled-test",
            "tool": self.id(),
            "sourceHashes": hashes,
            "declarations": [],
            "relationships": [],
            "analysis": [{
                "provider": self.id(),
                "capabilities": self.capabilities(),
                "files": analyzed,
                "results": [{
                    "capabilities": ["call"],
                    "status": "supported",
                    "resolution": "precise",
                    "limitations": [],
                    "analyzedFiles": analyzed,
                }],
            }],
        });
        Ok(serde_json::from_value(output).expect("a provider output"))
    }
}

#[test]
fn discards_a_changed_during_build_result_retains_a_marked_stale_snapshot_on_failure_and_recovers()
{
    use xpl_indexer::providers::{
        index_providers, register_provider, unregister_provider, ProviderMode,
    };
    let _serial = serial();
    let root = setup();
    let mode = Arc::new(Mutex::new("normal"));
    let entered = Arc::new(Mutex::new(service_common::Deferred::<()>::new()));
    let hold = Arc::new(Mutex::new(service_common::Deferred::<()>::new()));
    let provider = Arc::new(ControlledProvider {
        mode: mode.clone(),
        entered: entered.clone(),
        hold: hold.clone(),
    });
    let semantic: Vec<_> = index_providers()
        .into_iter()
        .filter(|p| p.mode() != ProviderMode::Syntax)
        .collect();
    for p in &semantic {
        unregister_provider(p.id());
    }
    register_provider(provider);
    // Put the registry back even when an assertion fails.
    struct Restore(Vec<Arc<dyn xpl_indexer::providers::IndexProvider>>);
    impl Drop for Restore {
        fn drop(&mut self) {
            unregister_provider("watch-test");
            for p in self.0.drain(..) {
                register_provider(p);
            }
        }
    }
    let _restore = Restore(semantic);
    let release = || hold.lock().expect("hold").resolve(());
    let set = |value: &'static str| *mode.lock().expect("the mode") = value;
    let mut running = start(&root, &["--watch", "--precise", "require"]);
    let first = current(&root, 0);
    let first_path = first["index"]["path"].as_str().expect("a path").to_string();
    let original = common::read_file(&root, &first_path);
    set("held");
    write_file(&root, "README.md", "first edit\n");
    let waiting = entered.lock().expect("entered").clone();
    waiting.wait();
    service_common::assert_matches(
        &watch_record(&root).expect("a record"),
        &serde_json::json!({ "state": "building", "stale": true, "index": first["index"] }),
    );
    write_file(&root, "README.md", "latest edit\n");
    set("normal");
    release();
    let next = current(&root, generation(&first));
    assert_eq!(generation(&next), generation(&first) + 1);
    assert_eq!(common::read_file(&root, &first_path), original);
    let readme_hash = |index: &serde_json::Value| {
        index["files"]
            .as_array()
            .and_then(|files| files.iter().find(|f| f["path"] == "README.md"))
            .expect("README.md")["hash"]
            .clone()
    };
    assert_eq!(
        readme_hash(&common::read_json(
            &root,
            next["index"]["path"].as_str().expect("a path")
        )),
        readme_hash(&built(&root, "require"))
    );
    set("fail");
    write_file(&root, "README.md", "failed edit\n");
    service_common::poll(
        Duration::from_secs(15),
        || watch_record(&root).map(|record| record["state"].clone()),
        Some(serde_json::json!("failed")),
    );
    service_common::assert_matches(
        &watch_record(&root).expect("a record"),
        &serde_json::json!({ "stale": true, "generation": next["generation"], "index": next["index"] }),
    );
    let failed_ready = common::xpl_json(&root, &["ready", "demo"]).json;
    assert_eq!(failed_ready["ready"], false);
    let messages: Vec<&serde_json::Value> = findings_with(&failed_ready, "stale-index")
        .into_iter()
        .map(|f| &f["message"])
        .collect();
    assert_eq!(messages.len(), 1);
    assert!(messages[0]
        .as_str()
        .is_some_and(|message| message.contains("watch failed")));
    set("normal");
    write_file(&root, "README.md", "recovered edit\n");
    let recovered = current(&root, generation(&next));
    *entered.lock().expect("entered") = service_common::Deferred::new();
    *hold.lock().expect("hold") = service_common::Deferred::new();
    set("held");
    write_file(&root, "README.md", "cancelled edit\n");
    let waiting = entered.lock().expect("entered").clone();
    waiting.wait();
    running.abort();
    release();
    running.done();
    service_common::assert_matches(
        &watch_record(&root).expect("a record"),
        &serde_json::json!({
            "state": "stopped",
            "stale": true,
            "generation": recovered["generation"],
            "index": recovered["index"],
        }),
    );
    assert_eq!(
        common::xpl_json(&root, &["service", "status"]).json["state"],
        "stopped"
    );
    assert_eq!(common::xpl(&root, &["index", "--precise", "off"]).code, 0);
    running.stop();
}
