//! Port of `packages/cli/src/watch.ts`.
//!
//! Poll discovery and content, wait for quiet, build from captured inputs, and fence publication.
//!
//! Rust: the hooks of `settleBuilds` are a trait, [`SettleHooks`], with one method per hook; the loop calls them
//! one at a time, as TypeScript awaits each. `watchRepository` keeps its record in the value that implements
//! the hooks and writes it in the `finally` part. Signals are the CLI's [`AbortSignal`]: the loop sleeps in
//! [`AbortSignal::wait_timeout`] between polls.

use std::time::{Duration, Instant};

use serde_json::{json, Value};
use xpl_core::{IndexModel, TextCache};
use xpl_indexer::{
    build_index, capture_index_inputs, index_inputs_changed, write_index, BuildIndexOptions,
    BuildIndexResult, CaptureOptions, IndexInputs,
};

use crate::context::{AbortSignal, Ctx};
use crate::errors::{CliError, CliResult};
use crate::fsutil::{atomic_write, display_path, json_file, with_repository_lock};
use crate::git::git_show_reader;
use crate::index_options::{scip_input_paths, scip_providers};
use crate::inventory::guide_inventory;
use crate::node_path::join;
use crate::repo::{open_workspace, OpenOptions};
use crate::watch_state::{
    index_digest, read_watch_state, PreciseMode, WatchIndex, WatchPhase, WatchState,
};

/// The options of `watchRepository`.
#[derive(Clone)]
pub struct WatchOptions {
    pub instance_id: String,
    pub precise: PreciseMode,
    pub scip: Option<String>,
    pub signal: AbortSignal,
    /// `terminalState`: what the record says once the watch ends (default `stopped`).
    #[allow(clippy::type_complexity)]
    pub terminal_state: Option<std::sync::Arc<dyn Fn() -> WatchPhase + Send + Sync>>,
}

/// `errorMessage(error)`.
fn error_message(error: &CliError) -> String {
    error.message.clone()
}

pub fn watch_repository(ctx: &Ctx, options: WatchOptions) -> CliResult<()> {
    let path = join(&[&ctx.root, ".explainer/service/watch.json"]);
    let previous = read_watch_state(&ctx.root)?;
    let initial = open_workspace(
        ctx,
        OpenOptions {
            skip_explainer_index: true,
            skip_freshness_check: true,
            ..OpenOptions::default()
        },
    )?;
    let state = WatchState {
        schema: "xpl-watch@1".to_string(),
        root: ctx.root.clone(),
        instance_id: options.instance_id.clone(),
        state: WatchPhase::Pending,
        stale: true,
        generation: previous.map_or(0, |previous| previous.generation),
        index: Some(WatchIndex {
            path: initial.index_rel.clone(),
            commit: initial.index().commit.clone(),
        }),
        index_digest: index_digest(initial.index()),
        fingerprint: None,
        scip: options.scip.clone(),
        precise: Some(options.precise),
        error: None,
    };
    drop(initial);
    let mut hooks = Watcher {
        ctx,
        path,
        options: &options,
        state,
    };
    hooks.save()?;
    let settled = settle_builds(
        ctx,
        &SettleOptions {
            precise: options.precise,
            scip: options.scip.as_deref(),
            signal: &options.signal,
            quiet_ms: None,
            poll_ms: None,
        },
        &mut hooks,
    );
    // `finally`
    let mut state = hooks.state.clone();
    if !state.stale {
        match capture_inputs(&ctx.root, options.precise, options.scip.as_deref()) {
            Ok(inputs) => state.stale = Some(&inputs.fingerprint) != state.fingerprint.as_ref(),
            Err(error) => {
                state.stale = true;
                state.error = Some(error_message(&error));
            }
        }
    }
    state.state = options
        .terminal_state
        .as_ref()
        .map_or(WatchPhase::Stopped, |terminal| terminal());
    if state.state == WatchPhase::Paused {
        state.stale = true;
    }
    // Stopping during a pending/failed build retains its stale mark and last pointer.
    hooks.state = state;
    hooks.save()?;
    settled
}

/// The hooks of [`watch_repository`]: its record and how it changes.
struct Watcher<'a> {
    ctx: &'a Ctx,
    path: String,
    options: &'a WatchOptions,
    state: WatchState,
}

fn state_json(state: &WatchState) -> Value {
    serde_json::to_value(state).unwrap_or(Value::Null)
}

impl Watcher<'_> {
    fn save(&self) -> CliResult<()> {
        let text = json_file(&state_json(&self.state));
        with_repository_lock(&self.ctx.root, &self.path, || {
            atomic_write(&self.path, &text)?;
            Ok(())
        })
    }
}

impl SettleHooks for Watcher<'_> {
    fn observe(&mut self, inputs: &IndexInputs) -> CliResult<()> {
        // A touch alone does not rebuild an already checked snapshot.
        if self.state.fingerprint.as_ref() != Some(&inputs.fingerprint) || self.state.stale {
            self.state.state = WatchPhase::Pending;
            self.state.stale = true;
            self.state.error = None;
            self.save()?;
        }
        Ok(())
    }

    fn wanted(&self) -> bool {
        self.state.stale
    }

    fn building(&mut self, _inputs: &IndexInputs) -> CliResult<()> {
        self.state.state = WatchPhase::Building;
        self.state.error = None;
        self.save()
    }

    fn superseded(&mut self) -> CliResult<()> {
        self.state.state = WatchPhase::Pending;
        self.state.stale = true;
        self.save()
    }

    fn publish(&mut self, result: BuildIndexResult, inputs: &IndexInputs) -> CliResult<bool> {
        let ctx = self.ctx;
        let root = &ctx.root;
        // Readers get one complete index. The pointer becomes current only after it exists.
        let index_path = join(&[
            root,
            ".explainer",
            &format!("index-{}.json", result.index.commit),
        ]);
        let gitignore = join(&[root, ".explainer/.gitignore"]);
        let options = self.options;
        let path = self.path.clone();
        let state = &mut self.state;
        let published = with_repository_lock(root, &index_path, || {
            with_repository_lock(root, &gitignore, || {
                with_repository_lock(root, &path, || {
                    if options.signal.aborted() {
                        return Ok(false);
                    }
                    let last = capture_inputs(root, options.precise, options.scip.as_deref())?;
                    if last.revision != inputs.revision || options.signal.aborted() {
                        return Ok(false);
                    }
                    let published = write_index(root, &result.index, None)?;
                    state.index = Some(WatchIndex {
                        path: display_path(root, &published),
                        commit: result.index.commit.clone(),
                    });
                    state.index_digest = index_digest(&result.index);
                    state.fingerprint = Some(inputs.fingerprint.clone());
                    state.generation += 1;
                    state.state = WatchPhase::Current;
                    state.stale = false;
                    state.error = None;
                    atomic_write(&path, &json_file(&state_json(state)))?;
                    Ok(true)
                })
            })
        })?;
        if !published {
            return Ok(false);
        }
        for warning in &result.warnings {
            ctx.warn(warning);
        }
        let model = IndexModel::new(result.index);
        let texts = TextCache::with_text_at(
            |p: &str| inputs.texts.get(p).cloned(),
            git_show_reader(root, xpl_indexer::GitOptions::default()),
        );
        let guides = guide_inventory(ctx, &model, &texts)?;
        let state = &self.state;
        if ctx.json {
            let guides = serde_json::to_value(&guides).unwrap_or(Value::Null);
            ctx.emit(json!({ "watch": state_json(state), "guides": guides }));
        } else {
            let attention = guides.iter().filter(|guide| guide.attention).count();
            let mut lines = vec![format!(
                "watch {}: index {}; {attention} guides need attention (xpl status --all)",
                state.state,
                state
                    .index
                    .as_ref()
                    .map_or("none", |index| index.commit.as_str())
            )];
            for guide in &guides {
                lines.push(match &guide.result {
                    Err(error) => format!("{}: {error}", guide.name),
                    Ok(report) => format!(
                        "{}: {} moved, {} drifted, {} missing",
                        guide.name,
                        report.anchors.counts.moved,
                        report.anchors.counts.drifted,
                        report.anchors.counts.missing
                    ),
                });
            }
            ctx.out(&lines.join("\n"));
        }
        Ok(true)
    }

    fn failed(&mut self, error: CliError) -> CliResult<()> {
        let message = error_message(&error);
        let changed = self.state.state != WatchPhase::Failed
            || self.state.error.as_deref() != Some(message.as_str());
        self.state.state = WatchPhase::Failed;
        self.state.stale = true;
        self.state.error = Some(message.clone());
        if changed {
            self.save()?;
            self.ctx.warn(&format!(
                "watch failed; last snapshot is out of date: {message}"
            ));
        }
        Ok(())
    }
}

/// The inputs of an index build, as a watched build captures them (sources, configuration, git state).
pub fn capture_inputs(
    root: &str,
    precise: PreciseMode,
    scip: Option<&str>,
) -> CliResult<IndexInputs> {
    let input_paths = scip_input_paths(scip)?;
    let providers = match scip.filter(|scip| !scip.is_empty()) {
        Some(scip) => Some(scip_providers(scip)?),
        None => None,
    };
    Ok(capture_index_inputs(CaptureOptions {
        root,
        git_options: None,
        input_paths: &input_paths,
        precise: Some(precise.as_str()),
        providers,
    })?)
}

/// What [`settle_builds`] needs besides its hooks.
pub struct SettleOptions<'a> {
    pub precise: PreciseMode,
    pub scip: Option<&'a str>,
    pub signal: &'a AbortSignal,
    /// Default 300.
    pub quiet_ms: Option<u64>,
    /// Default 500.
    pub poll_ms: Option<u64>,
}

/// The hooks of [`settle_builds`]. Every hook runs in the loop, one at a time; an error of any of them but
/// `failed` goes to `failed`, and an error of `failed` ends the loop.
pub trait SettleHooks {
    /// The inputs moved to a new revision (or were first captured).
    fn observe(&mut self, inputs: &IndexInputs) -> CliResult<()>;
    /// Is a build wanted (the published snapshot is not these inputs)?
    fn wanted(&self) -> bool;
    fn building(&mut self, inputs: &IndexInputs) -> CliResult<()>;
    /// Publish the build of `inputs`; false when they moved before it could be (the build is superseded).
    fn publish(&mut self, result: BuildIndexResult, inputs: &IndexInputs) -> CliResult<bool>;
    fn superseded(&mut self) -> CliResult<()>;
    fn failed(&mut self, error: CliError) -> CliResult<()>;
}

/// The loop of a watched repository (`xpl service start --watch`, `xpl live`): poll the inputs' metadata every
/// `poll_ms`, and after `quiet_ms` without a change build an index from the captured snapshot (one attempt per
/// revision, so a failure waits for the next edit). A build whose inputs moved meanwhile is superseded, not
/// published; `publish` checks once more under its own locks. Every hook runs in the loop, one at a time; an
/// error of any of them goes to `failed`. Returns when `signal` aborts.
pub fn settle_builds(
    ctx: &Ctx,
    options: &SettleOptions<'_>,
    hooks: &mut dyn SettleHooks,
) -> CliResult<()> {
    let signal = options.signal;
    let quiet = Duration::from_millis(options.quiet_ms.unwrap_or(300));
    let capture = || capture_inputs(&ctx.root, options.precise, options.scip);
    let mut polled: Option<IndexInputs> = None;
    let mut observed: Option<String> = None;
    let mut attempted: Option<String> = None;
    let mut quiet_at = Instant::now();
    // What one pass of the loop ends in.
    enum Step {
        Delay,
        /// `continue`: a superseded build polls again at once.
        Again,
        Stop,
    }
    while !signal.aborted() {
        let step = (|| -> CliResult<Step> {
            let changed = match &polled {
                None => true,
                Some(polled) => index_inputs_changed(polled)?,
            };
            if changed {
                polled = Some(capture()?);
            }
            let Some(inputs) = polled.as_ref() else {
                return Ok(Step::Delay);
            };
            if observed.as_ref() != Some(&inputs.revision) {
                observed = Some(inputs.revision.clone());
                quiet_at = Instant::now();
                hooks.observe(inputs)?;
            }
            if hooks.wanted()
                && attempted.as_ref() != Some(&inputs.revision)
                && quiet_at.elapsed() >= quiet
            {
                attempted = Some(inputs.revision.clone());
                hooks.building(inputs)?;
                let providers = match options.scip.filter(|scip| !scip.is_empty()) {
                    Some(scip) => Some(scip_providers(scip)?),
                    None => None,
                };
                let result = build_index(BuildIndexOptions {
                    precise: Some(options.precise.as_str()),
                    snapshot: Some(inputs),
                    providers,
                    ..BuildIndexOptions::new(&ctx.root)
                })?;
                let after = capture()?;
                if signal.aborted() {
                    return Ok(Step::Stop);
                }
                if after.revision != inputs.revision || !hooks.publish(result, inputs)? {
                    hooks.superseded()?;
                    return Ok(Step::Again);
                }
            }
            Ok(Step::Delay)
        })();
        match step {
            Ok(Step::Stop) => break,
            Ok(Step::Again) => continue,
            Ok(Step::Delay) => {}
            Err(error) => hooks.failed(error)?,
        }
        signal.wait_timeout(Duration::from_millis(options.poll_ms.unwrap_or(500)));
    }
    Ok(())
}
