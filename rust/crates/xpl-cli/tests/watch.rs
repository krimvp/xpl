//! Tests of `watch.rs` and `watch_control.rs`.
//!
//! `packages/cli/test/watch.test.ts` reaches the watcher only through `xpl service start --watch` and
//! `xpl service pause|resume|stop`, which are not ported: its tests are here, ignored, at the end. The tests
//! before them drive `settle_builds`, `watch_repository` and `watch_control` in the process, and check what
//! does not depend on timing: which hooks run in which order, what the record says once a build is published,
//! paused or stopped, and what is printed.

mod common;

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

#[test]
#[ignore = "needs xpl service"]
fn pauses_without_releasing_its_checked_pointer_resumes_edits_and_keeps_drift_or_missing_evidence_unready(
) {
}

#[test]
#[ignore = "needs xpl service"]
fn drains_a_publication_blocked_on_locks_before_pausing_and_cannot_publish_its_cancelled_result() {}

#[test]
#[ignore = "needs xpl service"]
fn polls_an_unchanged_repository_without_reading_source_contents() {}

#[test]
#[ignore = "needs xpl service"]
fn superseded_and_cancelled() {}

#[test]
#[ignore = "needs xpl service"]
fn coalesces_edits_and_inventories_every_guide_without_changing_prose_or_feedback_stops_output_loops(
) {
}

#[test]
#[ignore = "needs xpl service"]
fn publishes_the_clean_run_snapshot_and_status_after_source_discovery_edits_including_a_rename_and_deletion(
) {
}

#[test]
#[ignore = "needs xpl service"]
fn discards_a_changed_during_build_result_retains_a_marked_stale_snapshot_on_failure_and_recovers()
{
}
