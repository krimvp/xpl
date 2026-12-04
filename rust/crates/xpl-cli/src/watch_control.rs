//! Port of `packages/cli/src/watch-control.ts`.
//!
//! Serialize watch cancellation and restart without changing service or job ownership.
//!
//! Rust: `serial` is a mutex held for the whole of `change` and `close`, so they run one at a time as the
//! TypeScript promise queue makes them. The watch runs on its own thread; `drain` aborts it and joins it.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;

use serde_json::Value;
use xpl_core::util::set_field;

use crate::context::{AbortController, AbortSignal, Ctx};
use crate::errors::{CliError, CliResult};
use crate::fsutil::{atomic_write, json_file, with_repository_lock};
use crate::node_path::join;
use crate::watch::{watch_repository, WatchOptions};
use crate::watch_state::{read_watch_record, PreciseMode, WatchPhase};

/// The options of `watchRepository` without `signal` and `terminalState`.
#[derive(Clone)]
pub struct WatchControlOptions {
    pub instance_id: String,
    pub precise: PreciseMode,
    pub scip: Option<String>,
}

/// `"pause" | "resume"`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WatchAction {
    Pause,
    Resume,
}

struct Active {
    abort: AbortController,
    done: JoinHandle<()>,
}

/// What `watchControl` returns.
pub struct WatchControl {
    ctx: Ctx,
    options: WatchControlOptions,
    signal: AbortSignal,
    on_failure: Arc<dyn Fn() + Send + Sync>,
    paused: Arc<AtomicBool>,
    closed: Arc<AtomicBool>,
    /// `serial` and `active` in one: holding it is running in the queue.
    active: Mutex<Option<Active>>,
}

pub fn watch_control(
    ctx: &Ctx,
    options: WatchControlOptions,
    signal: AbortSignal,
    on_failure: impl Fn() + Send + Sync + 'static,
) -> WatchControl {
    WatchControl {
        ctx: ctx.clone(),
        options,
        signal,
        on_failure: Arc::new(on_failure),
        paused: Arc::new(AtomicBool::new(false)),
        closed: Arc::new(AtomicBool::new(false)),
        active: Mutex::new(None),
    }
}

/// `drain`: abort the running watch and wait for it to end.
fn drain(active: &mut Option<Active>) {
    if let Some(active) = active.take() {
        active.abort.abort();
        // the thread catches nothing that could panic it on purpose; a panic there is a bug either way
        let _ = active.done.join();
    }
}

impl WatchControl {
    pub fn change(&self, action: WatchAction) -> CliResult<()> {
        let mut active = self.active.lock().unwrap_or_else(PoisonError::into_inner);
        if self.closed.load(Ordering::SeqCst) || self.signal.aborted() {
            return Err(CliError::new("service is stopping"));
        }
        match action {
            WatchAction::Pause => {
                self.paused.store(true, Ordering::SeqCst);
                if let Some(active) = active.as_ref() {
                    active.abort.abort();
                }
                let root = &self.ctx.root;
                let path = join(&[root, ".explainer/service/watch.json"]);
                with_repository_lock(root, &path, || {
                    if let Some((previous, mut record)) = read_watch_record(root)? {
                        if previous.instance_id == self.options.instance_id {
                            // `{ ...previous, state: "paused", stale: true }`: every key stays where it is
                            set_field(
                                &mut record,
                                "state",
                                Value::from(WatchPhase::Paused.as_str()),
                            );
                            set_field(&mut record, "stale", Value::Bool(true));
                            atomic_write(&path, &json_file(&Value::Object(record)))?;
                        }
                    }
                    Ok(())
                })?;
                drain(&mut active);
            }
            WatchAction::Resume => {
                if active.is_some() {
                    return Ok(());
                }
                self.paused.store(false, Ordering::SeqCst);
                let abort = AbortController::new();
                let (paused, closed, signal) = (
                    self.paused.clone(),
                    self.closed.clone(),
                    self.signal.clone(),
                );
                let options = WatchOptions {
                    instance_id: self.options.instance_id.clone(),
                    precise: self.options.precise,
                    scip: self.options.scip.clone(),
                    signal: AbortSignal::any([self.signal.clone(), abort.signal.clone()]),
                    terminal_state: Some(Arc::new(move || {
                        if paused.load(Ordering::SeqCst)
                            && !closed.load(Ordering::SeqCst)
                            && !signal.aborted()
                        {
                            WatchPhase::Paused
                        } else {
                            WatchPhase::Stopped
                        }
                    })),
                };
                let ctx = self.ctx.clone();
                let on_failure = self.on_failure.clone();
                let done = std::thread::spawn(move || {
                    // A failed record write stops the service; shutdown still drains both subsystems.
                    if watch_repository(&ctx, options).is_err() {
                        on_failure();
                    }
                });
                *active = Some(Active { abort, done });
            }
        }
        Ok(())
    }

    pub fn close(&self) {
        self.closed.store(true, Ordering::SeqCst);
        self.paused.store(false, Ordering::SeqCst);
        // `active?.abort.abort()` happens before `close` waits its turn in the queue
        if let Ok(active) = self.active.try_lock() {
            if let Some(active) = active.as_ref() {
                active.abort.abort();
            }
        }
        let mut active = self.active.lock().unwrap_or_else(PoisonError::into_inner);
        drain(&mut active);
    }
}
