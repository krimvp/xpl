//! One installed Claude Code process writes owned output; the scheduler validates a proposal or answer.
//!
//! Rust: TypeScript starts its launcher as `node -e <launcher> -- <claude arguments>`. There is no Node here, so the
//! launcher is this binary, started as `xpl --xpl-claude-launcher -- <claude arguments>` ([`launcher_main`], called
//! by main.rs). It does what the Node launcher does: it waits for "start" on fd 3, runs `claude` with the same
//! arguments and the same environment, reports Claude's exit code on fd 3 as `{"code":N}`, and kills its process
//! group when fd 3 ends. Claude sees exactly the argv and environment the TypeScript gives it.

// Windows starts no Claude (see the Windows `run_claude`): most of this module is unused there.
#![cfg_attr(windows, allow(dead_code, unused_imports))]

use std::io::{Read, Write};
#[cfg(unix)]
use std::os::unix::net::UnixStream;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

use regex::Regex;
use serde_json::{json, Value};
use xpl_core::util::{js_number_to_string, js_slice, js_string, js_trim, json_quote, JsonMap};

use crate::commands::update::{mkdtemp, tmpdir};
use crate::context::{AbortSignal, Ctx};
use crate::errors::{CliError, CliResult};
#[cfg(windows)]
use crate::job_process::OWNERSHIP_NEEDS_LINUX;
use crate::job_process::{read_job_process, terminate_job_process, JobCleanup, JobProcess};
use crate::jobs::{JobRunner, Progress, Started};
use crate::live::{LiveAgent, LiveRun};
use crate::node_path::{dirname, join, resolve};
// claude-runner.ts calls `realpath` of node:fs/promises: its error names the whole path as given.
use crate::pr_checkout::native_realpath as realpath;
use crate::setup::{default_skill_dir, verify_skill};

/// The first argument that makes this binary the launcher.
pub const LAUNCHER_FLAG: &str = "--xpl-claude-launcher";

static LAUNCHER_PROGRAM: std::sync::OnceLock<String> = std::sync::OnceLock::new();

/// Names the program started as the launcher, once per process: `xpl` itself by default. A program that links
/// this crate as a library (the tests) has no [`LAUNCHER_FLAG`] of its own, so it names the `xpl` binary here.
pub fn set_launcher_program(path: &str) {
    let _ = LAUNCHER_PROGRAM.set(path.to_string());
}

const NOT_INSTALLED: &str =
    "Claude Code is not installed on PATH. Install/restore the chosen CLI outside xpl, then retry.";

// Claude uses gitignore patterns for Edit permissions, including the Write tool.
fn literal(path: &str) -> String {
    let mut out = String::new();
    for c in path.chars() {
        if matches!(c, '\\' | '*' | '?' | '[' | ']') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

fn failure(text: &str) -> String {
    static AUTH: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)not logged in|authentication|invalid.*(?:api.?key|token)|oauth.*expired|401|login required")
            .expect("a valid pattern")
    });
    static RATE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)rate.?limit|usage limit|quota|429").expect("a valid pattern")
    });
    static ACCESS: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)EACCES|EPERM|permission denied|read-only file system")
            .expect("a valid pattern")
    });
    if text.contains("Claude Code is not installed on PATH") {
        return NOT_INSTALLED.to_string();
    }
    if AUTH.is_match(text) {
        return "Claude authentication failed. Log in with the installed Claude Code CLI outside xpl, then retry this job.".to_string();
    }
    if RATE.is_match(text) {
        return "Claude is rate limited. Wait for the provider limit to reset, then retry this job."
            .to_string();
    }
    if ACCESS.is_match(text) {
        return "Claude cannot access its runtime state or proposal output. Inspect the local sandbox/permissions and retry outside that restriction; xpl does not change credentials or user configuration.".to_string();
    }
    let tail = js_slice(js_trim(text), -2000, None);
    format!(
        "Claude failed: {}. Check the installed CLI and provider settings, then retry.",
        if tail.is_empty() {
            "no diagnostic output"
        } else {
            tail
        }
    )
}

/// `signal.throwIfAborted()`: the `AbortError` of an aborted signal.
fn throw_if_aborted(signal: &AbortSignal) -> CliResult<()> {
    if signal.aborted() {
        return Err(CliError::other("This operation was aborted"));
    }
    Ok(())
}

/// `{ skillDir?, timeoutMs? }`.
#[derive(Clone, Debug, Default)]
pub struct RunnerOptions {
    pub skill_dir: Option<String>,
    pub timeout_ms: Option<u64>,
}

/// `realpath(options.skillDir ?? defaultSkillDir(ctx.env))`, checked.
fn skill_dir(ctx: &Ctx, options: &RunnerOptions) -> Result<String, String> {
    let dir = options
        .skill_dir
        .clone()
        .unwrap_or_else(|| default_skill_dir(&ctx.env, "claude", &ctx.cwd));
    let dir = realpath(&dir).map_err(|error| error.message)?;
    verify_skill(&dir).map_err(|error| error.message().to_string())?;
    Ok(dir)
}

fn runner(ctx: &Ctx, options: RunnerOptions) -> JobRunner {
    let ctx = ctx.clone();
    let timeout_ms = options.timeout_ms.unwrap_or(300_000);
    Arc::new(
        move |job: &JsonMap, signal: &AbortSignal, progress: Progress<'_>, started: Started<'_>| {
            throw_if_aborted(signal)?;
            read_job_process(i64::from(std::process::id()))?;
            let skill_dir = skill_dir(&ctx, &options).map_err(|error| {
                CliError::new(format!(
                    "the installed code-explainer skill is missing: {error}. Run `xpl skill install --dir <folder>`, then `xpl service start --skill-dir <folder>`."
                ))
            })?;
            let root = realpath(&ctx.root)?;
            let directory = mkdtemp(&join(&[&tmpdir(&ctx.env), "xpl-claude-"]))?;
            let input = job.get("input").cloned().unwrap_or(Value::Null);
            let answering = input.get("request").is_some();
            let output = join(&[
                &directory,
                if answering {
                    "answer.json"
                } else {
                    "proposal.json"
                },
            ]);
            let result = (|| -> CliResult<Value> {
                // Snapshot context is owned by xpl, not writable by the agent.
                let snapshot = if answering {
                    xpl_core::util::json_stringify(&input).into_bytes()
                } else {
                    let run = resolve(
                        &root,
                        &format!(
                            ".explainer/revisions/{}/run.json",
                            js_string(input.get("revisionRunId"))
                        ),
                    );
                    std::fs::read(&run)
                        .map_err(|error| crate::fsutil::fs_error(&error, "open", &run))?
                };
                let input_path = join(&[&directory, "input.json"]);
                std::fs::write(&input_path, snapshot)
                    .map_err(|error| crate::fsutil::fs_error(&error, "open", &input_path))?;
                let mut prompt = vec![format!("Output: {}", json_quote(&output))];
                if answering {
                    prompt.extend([
                        format!("Use the installed code-explainer skill at {skill_dir}/SKILL.md and reference/writing.md."),
                        "Read input.json: it contains the immutable question request, guide, ArtifactIdentity, and recorded head/base sources. Answer the request.note about its element and/or exact range.".to_string(),
                        "Write one JSON object {\"text\":\"answer\", \"references\":[{\"file\":\"recorded file\", \"side\":\"head or base\", \"fromLine\":1, \"toLine\":2, \"quote\":\"exact complete source lines\"}]} to Output.".to_string(),
                        "Use only the recorded sources in input.json for evidence, never live repository source. Every reference must contain exact full lines with inclusive 1-based line numbers. Quote at least one relevant source range; preserve base/head side.".to_string(),
                        "Write plain words. No patches, guide changes or author outcome decisions. An answer stays in question history and does not accept a revision.".to_string(),
                    ]);
                } else {
                    prompt.extend([
                        format!("Use the installed code-explainer skill at {skill_dir}/SKILL.md, reference/patch-format.md and reference/revise.md."),
                        format!("Read input.json: it contains the frozen revision selection, original requests, previous/resolved guide, include IDs and source. Repository: {root}."),
                        "Write exactly one JSON array [{\"id\":\"selected request ID\",\"patch\":{ordinary xpl patch}}] to Output, one entry per selected request.".to_string(),
                        "Produce the requested creation or revision proposal. An initialized empty/draft guide can be filled only within its explicit include IDs. Preserve user fields and unrelated content; do not change title or scope.".to_string(),
                        "Read the actual source to check every claim. Use existing IDs and symbol/span anchors, never invent hashes. Follow the skill's writing and accuracy rules. No TODOs in required text.".to_string(),
                    ]);
                }
                prompt.push("Only the output file is writable. Do not run commands, apply patches, modify source/guide/index/requests, write decisions or accept anything. xpl validates the candidate after you exit; the author reviews and accepts later.".to_string());
                prompt.push("If tooling or authentication prevents completion, report that failure instead of inventing output. Keep this task small and do not delegate.".to_string());
                progress(if answering {
                    "Starting configured Claude Code with frozen question source."
                } else {
                    "Starting configured Claude Code; source is read-only and output awaits review."
                })?;
                let (proposals, result) = run_claude(
                    &ctx,
                    &ClaudeRun {
                        root: &root,
                        skill_dir: &skill_dir,
                        directory: &directory,
                        output: &output,
                        prompt: &prompt.join("\n"),
                        signal,
                        timeout_ms,
                        started,
                        timeout_advice: "start the service with a longer `xpl service start --job-timeout <seconds>`, then retry",
                    },
                )?;
                if !answering {
                    let ids: Vec<&Value> = xpl_core::util::arr(job.get("selectedRequestIds"))
                        .iter()
                        .collect();
                    let valid = match &proposals {
                        Value::Array(list) => {
                            let proposal_ids: Vec<Option<&Value>> =
                                list.iter().map(|p| p.get("id")).collect();
                            list.len() == ids.len()
                                && list.iter().all(|p| {
                                    matches!(p, Value::Object(_) | Value::Array(_))
                                        && p.get("id").is_some_and(|id| ids.contains(&id))
                                })
                                && xpl_core::util::unique(
                                    proposal_ids
                                        .iter()
                                        .map(|id| id.map(xpl_core::util::json_stringify)),
                                )
                                .len()
                                    == list.len()
                        }
                        _ => false,
                    };
                    if !valid {
                        return Err(CliError::new(
                            "Claude must produce one proposal per selected request; output discarded.",
                        ));
                    }
                }
                throw_if_aborted(signal)?;
                let said = result.unwrap_or_else(|| "proposal written".to_string());
                progress(&format!(
                    "Claude finished: {}. Validating for review.",
                    js_slice(&said, 0, Some(1500))
                ))?;
                Ok(if answering {
                    proposals
                } else {
                    json!({
                        "revisionRunId": input.get("revisionRunId").cloned().unwrap_or(Value::Null),
                        "proposals": proposals,
                    })
                })
            })();
            let _ = std::fs::remove_dir_all(&directory);
            result
        },
    )
}

/// The options of `runClaude`.
struct ClaudeRun<'a> {
    root: &'a str,
    skill_dir: &'a str,
    directory: &'a str,
    output: &'a str,
    prompt: &'a str,
    signal: &'a AbortSignal,
    timeout_ms: u64,
    /// Called once the process is running and its identity is known (the job ledger records it).
    started: Started<'a>,
    /// What to do after a timeout, after "Check that Claude Code and its tools can run, or".
    timeout_advice: &'a str,
}

#[cfg(unix)]
extern "C" {
    // `int dup2(int oldfd, int newfd)` and `int fcntl(int fd, int cmd, ...)`; std has no API for fd 3 of a child.
    fn dup2(oldfd: i32, newfd: i32) -> i32;
    fn fcntl(fd: i32, cmd: i32, ...) -> i32;
    fn kill(pid: i32, sig: i32) -> i32;
    fn setsid() -> i32;
}

#[cfg(unix)]
const F_SETFD: i32 = 2;
#[cfg(unix)]
const FD_CLOEXEC: i32 = 1;

/// What ends the wait for Claude.
enum Ended {
    Code(Option<i32>),
    Failed(CliError),
}

/// Runs the installed `claude` CLI once in print mode, in `directory`, on `prompt`: it may read `root` and
/// `skillDir` and write `output` only (no shell, no MCP, no hooks). Returns the JSON in `output` and Claude's last
/// message. Throws a `CliError` with a plain cause (not installed, not logged in, rate limited, timed out, no or
/// bad output). Shared by the service's jobs and `xpl live`'s agent.
#[cfg(unix)]
fn run_claude(ctx: &Ctx, run: &ClaudeRun<'_>) -> CliResult<(Value, Option<String>)> {
    use std::os::fd::AsRawFd;
    use std::os::unix::process::CommandExt;

    let settings = json!({
        "disableAllHooks": true,
        "permissions": {
            "allow": [format!("Edit(/{})", literal(run.output))],
            "deny": [format!("Edit(/{}/**)", literal(run.root)), format!("Edit(/{}/**)", literal(run.skill_dir))],
        },
    });
    throw_if_aborted(run.signal)?;
    let (life, child_life) =
        UnixStream::pair().map_err(|error| CliError::new(failure(&error.to_string())))?;
    let child_fd = child_life.as_raw_fd();
    let exe = match LAUNCHER_PROGRAM.get() {
        Some(program) => program.into(),
        None => {
            std::env::current_exe().map_err(|error| CliError::new(failure(&error.to_string())))?
        }
    };
    let mut command = Command::new(exe);
    command
        .arg(LAUNCHER_FLAG)
        .arg("--")
        .args([
            "--print",
            "--output-format",
            "json",
            "--no-session-persistence",
            "--restricted",
            "--permission-mode",
            "dontAsk",
            "--permission-prompts",
            "none",
            "--tools",
            "Read,Glob,Grep,Write",
            "--settings",
            &xpl_core::util::json_stringify(&settings),
            "--strict-mcp-config",
            "--mcp-config",
            "{\"mcpServers\":{}}",
            "--disallowedTools",
            "mcp__*",
            "--add-dir",
            run.root,
            run.skill_dir,
        ])
        .current_dir(run.directory)
        .env_clear()
        .envs(&ctx.env)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    // SAFETY: between fork and exec only async-signal-safe calls (setsid, dup2, fcntl) run.
    unsafe {
        command.pre_exec(move || {
            // Node's `detached: true` is `setsid()`, not only a process group. The new session matters: a group
            // that is orphaned from its start gets no SIGHUP when the service dies, so a stopped launcher
            // survives the service's death and recovery can still verify and kill its group.
            if setsid() == -1 {
                return Err(std::io::Error::last_os_error());
            }
            if child_fd == 3 {
                if fcntl(3, F_SETFD, 0) == -1 {
                    return Err(std::io::Error::last_os_error());
                }
            } else if dup2(child_fd, 3) == -1 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let mut child = command
        .spawn()
        .map_err(|error| CliError::new(failure(&format!("spawn {}", error))))?;
    drop(child_life);

    let stdout: Arc<Mutex<Vec<u8>>> = Arc::default();
    let stderr: Arc<Mutex<String>> = Arc::default();
    let (sender, events) = std::sync::mpsc::channel::<Ended>();
    let readers = {
        let mut out_pipe = child.stdout.take();
        let mut err_pipe = child.stderr.take();
        let (stdout, stderr, sender) = (stdout.clone(), stderr.clone(), sender.clone());
        let out = std::thread::spawn(move || {
            let mut buffer = [0u8; 8192];
            while let Some(Ok(n)) = out_pipe.as_mut().map(|pipe| pipe.read(&mut buffer)) {
                if n == 0 {
                    break;
                }
                let mut all = stdout.lock().unwrap_or_else(|e| e.into_inner());
                all.extend_from_slice(&buffer[..n]);
                if String::from_utf8_lossy(&all).encode_utf16().count() > 1_000_000 {
                    let _ = sender.send(Ended::Failed(CliError::new(
                        "Claude diagnostic output exceeded 1 MB; output discarded.",
                    )));
                }
            }
        });
        let err = std::thread::spawn(move || {
            let mut buffer = [0u8; 8192];
            while let Some(Ok(n)) = err_pipe.as_mut().map(|pipe| pipe.read(&mut buffer)) {
                if n == 0 {
                    break;
                }
                let mut all = stderr.lock().unwrap_or_else(|e| e.into_inner());
                let joined = format!("{all}{}", String::from_utf8_lossy(&buffer[..n]));
                *all = js_slice(&joined, -8000, None).to_string();
            }
        });
        (out, err)
    };
    {
        let mut reader = life
            .try_clone()
            .map_err(|error| CliError::new(error.to_string()))?;
        let sender = sender.clone();
        std::thread::spawn(move || {
            let mut status = String::new();
            let mut buffer = [0u8; 256];
            while let Ok(n) = reader.read(&mut buffer) {
                if n == 0 {
                    break;
                }
                status.push_str(&String::from_utf8_lossy(&buffer[..n]));
                if status.contains('\n') {
                    let code = serde_json::from_str::<Value>(&status)
                        .ok()
                        .and_then(|value| value.get("code").cloned());
                    let _ = sender.send(match code {
                        Some(code) => Ended::Code(code.as_i64().map(|code| code as i32)),
                        None => Ended::Failed(CliError::new(
                            "Claude launcher returned invalid exit status.",
                        )),
                    });
                    break;
                }
            }
        });
    }

    let mut identity: Option<JobProcess> = None;
    let outcome = (|| -> CliResult<()> {
        // Race setup too: a stopped service never waits on a stalled identity read or lock.
        let found = read_job_process(i64::from(child.id()))?;
        let Some(found) = found else {
            return Err(CliError::new(
                "Claude launcher exited before ownership was recorded.",
            ));
        };
        identity = Some(found.clone());
        (run.started)(&found)?;
        throw_if_aborted(run.signal)?;
        let _ = (&life).write_all(b"start");
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(run.prompt.as_bytes());
        }
        let deadline = Instant::now() + Duration::from_millis(run.timeout_ms);
        let code = loop {
            if run.signal.aborted() {
                return Err(CliError::new(
                    "the Claude run was canceled: xpl kept none of its output",
                ));
            }
            match events.try_recv() {
                Ok(Ended::Code(code)) => break code,
                Ok(Ended::Failed(error)) => return Err(error),
                Err(_) => {}
            }
            if let Ok(Some(status)) = child.try_wait() {
                // the launcher's own exit: its report on fd 3 may still be on its way
                match events.recv_timeout(Duration::from_millis(50)) {
                    Ok(Ended::Code(code)) => break code,
                    Ok(Ended::Failed(error)) => return Err(error),
                    Err(_) => break status.code(),
                }
            }
            if Instant::now() >= deadline {
                return Err(CliError::new(format!(
                    "Claude timed out after {} s. Check that Claude Code and its tools can run, or {}.",
                    js_number_to_string(run.timeout_ms as f64 / 1000.0),
                    run.timeout_advice
                )));
            }
            std::thread::sleep(Duration::from_millis(10));
        };
        if code != Some(0) {
            let text = format!(
                "{}\n{}",
                stderr.lock().unwrap_or_else(|e| e.into_inner()),
                String::from_utf8_lossy(&stdout.lock().unwrap_or_else(|e| e.into_inner()))
            );
            return Err(CliError::new(format!(
                "{} (Claude exit code {}.)",
                failure(&text),
                code.map_or("unavailable".to_string(), |code| code.to_string())
            )));
        }
        Ok(())
    })();
    let cleanup = JobCleanup {
        group_id: identity.as_ref().map(|identity| identity.group_id),
        start_time: identity
            .as_ref()
            .map(|identity| identity.start_time.clone()),
    };
    let terminated = terminate_job_process(&cleanup, Some(&mut child));
    drop(life);
    // what Claude wrote is complete once every process that held its pipes is gone
    let (out, err) = readers;
    let until = Instant::now() + Duration::from_secs(2);
    while !(out.is_finished() && err.is_finished()) && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(5));
    }
    let _ = child.try_wait();
    terminated?;
    outcome?;
    let text =
        String::from_utf8_lossy(&stdout.lock().unwrap_or_else(|e| e.into_inner())).into_owned();
    throw_if_aborted(run.signal)?;
    let Ok(data) = serde_json::from_str::<Value>(&text) else {
        return Err(CliError::new(failure(&text)));
    };
    let invalid = || {
        CliError::new(
            "Claude returned invalid JSON diagnostics. Check the installed CLI, then retry.",
        )
    };
    let Value::Object(result) = &data else {
        return Err(invalid());
    };
    let errors_ok = match result.get("errors") {
        None => true,
        Some(Value::Array(errors)) => errors.iter().all(Value::is_string),
        Some(_) => false,
    };
    if result.get("result").is_some_and(|r| !r.is_string()) || !errors_ok {
        return Err(invalid());
    }
    let said = result
        .get("result")
        .and_then(Value::as_str)
        .map(str::to_string);
    if xpl_core::util::js_truthy(result.get("is_error")) {
        let message = said.clone().or_else(|| {
            result.get("errors").map(|errors| {
                xpl_core::util::arr(Some(errors))
                    .iter()
                    .map(|error| js_string(Some(error)))
                    .collect::<Vec<String>>()
                    .join("\n")
            })
        });
        return Err(CliError::new(failure(&message.unwrap_or(text))));
    }
    let info = std::fs::symlink_metadata(run.output).map_err(|_| {
        CliError::new("Claude produced no proposal file. Inspect tool permission failures and retry; stdout is not a proposal.")
    })?;
    {
        use std::os::unix::fs::MetadataExt;
        let real = realpath(run.output).ok();
        if !info.is_file()
            || info.nlink() != 1
            || info.size() > 5_000_000
            || real.as_deref() != Some(run.output)
        {
            return Err(CliError::new(
                "Claude proposal must be a regular owned file of at most 5 MB; output discarded.",
            ));
        }
    }
    let proposals = std::fs::read(run.output)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        .ok_or_else(|| {
            CliError::new(
                "Claude proposal contains invalid JSON. Retry the job; no proposal was published.",
            )
        })?;
    Ok((proposals, said))
}

/// Windows: xpl cannot verify which processes are Claude's there (`read_job_process`), so it starts none.
#[cfg(windows)]
fn run_claude(_ctx: &Ctx, run: &ClaudeRun<'_>) -> CliResult<(Value, Option<String>)> {
    throw_if_aborted(run.signal)?;
    Err(CliError::new(OWNERSHIP_NEEDS_LINUX))
}

pub fn claude_runner(ctx: &Ctx, options: RunnerOptions) -> JobRunner {
    runner(ctx, options)
}

pub fn claude_answer_runner(ctx: &Ctx, options: RunnerOptions) -> JobRunner {
    runner(ctx, options)
}

/// Where a background live run reads and writes.
pub struct LiveWhere<'a> {
    pub output: &'a str,
    pub skill_dir: &'a str,
    pub root: &'a str,
    pub before: &'a str,
}

/// What a background live run is asked to do: where things are, and what the last try or the guide left open.
pub fn live_agent_prompt(run: &LiveRun, place: &LiveWhere<'_>) -> String {
    let mut lines = vec![
        format!("Output: {}", json_quote(place.output)),
        format!(
            "Use the installed code-explainer skill at {}/SKILL.md and follow reference/live.md, \"A background run\".",
            place.skill_dir
        ),
        format!(
            "The guide: {}. Repository: {}.",
            json_quote(&run.guide_path),
            place.root
        ),
    ];
    let change = run
        .change
        .as_ref()
        .filter(|change| xpl_core::util::js_truthy(Some(change)));
    lines.push(match change {
        Some(change) => format!(
            "Its `change` is the change from commit {} to the working tree. The code before the change of each changed file is in {}, by its path.",
            js_string(change.get("base")),
            place.before
        ),
        None => "It records no change: write the TODO texts only, and no tour.".to_string(),
    });
    if change.is_some() {
        lines.push("When the change spans two or more parts, write or refresh the design level (reference/live.md, \"The design level\"): grp:design-<slug> boxes with members, view:design, and the steps design and design-<slug>.".to_string());
    }
    if !run.unassigned.is_empty() {
        lines.push(format!(
            "These added files are in no design box: {}.",
            run.unassigned.join(", ")
        ));
    }
    lines.push("Write exactly one xpl patch (a JSON object) to Output. xpl lints it and applies it as actor llm after you exit.".to_string());
    if !run.findings.is_empty() {
        lines.push(
            "Your previous patch was not applied. Fix these findings in a new, complete patch:"
                .to_string(),
        );
        lines.extend(run.findings.iter().map(|finding| format!("- {finding}")));
    }
    lines.push("Only the output file is writable. Do not run commands or change source, the guide or the index.".to_string());
    lines.push("If tooling or authentication prevents completion, report that failure instead of inventing output. Keep this task small and do not delegate.".to_string());
    lines.join("\n")
}

/// The background agent of `xpl live --backend claude`: one Claude run that reads the guide, the code and the code
/// before the change (written to `before/` in its own folder, since it cannot run git), and writes one patch, which
/// `xpl live` lints and applies. It follows `reference/live.md` of the installed skill.
pub fn claude_live_agent(ctx: &Ctx, options: RunnerOptions) -> LiveAgent {
    let ctx = ctx.clone();
    Arc::new(move |run: &LiveRun, signal: &AbortSignal| {
        let skill_dir = skill_dir(&ctx, &options).map_err(|error| {
            CliError::new(format!(
                "the installed code-explainer skill is missing: {error}. Run `xpl skill install`, or pass `xpl live --skill-dir <folder>`."
            ))
        })?;
        let root = realpath(&run.root)?;
        let directory = mkdtemp(&join(&[&tmpdir(&ctx.env), "xpl-live-"]))?;
        let output = join(&[&directory, "patch.json"]);
        let result = (|| -> CliResult<Value> {
            for (path, text) in &run.before {
                if path.split('/').any(|part| part == ".." || part.is_empty()) {
                    continue;
                }
                let mut parts = vec![directory.as_str(), "before"];
                parts.extend(path.split('/'));
                let abs = join(&parts);
                std::fs::create_dir_all(dirname(&abs))
                    .map_err(|error| crate::fsutil::fs_error(&error, "mkdir", &dirname(&abs)))?;
                std::fs::write(&abs, text)
                    .map_err(|error| crate::fsutil::fs_error(&error, "open", &abs))?;
            }
            let before = join(&[&directory, "before"]);
            let prompt = live_agent_prompt(
                run,
                &LiveWhere {
                    output: &output,
                    skill_dir: &skill_dir,
                    root: &root,
                    before: &before,
                },
            );
            let (data, _) = run_claude(
                &ctx,
                &ClaudeRun {
                    root: &root,
                    skill_dir: &skill_dir,
                    directory: &directory,
                    output: &output,
                    prompt: &prompt,
                    signal,
                    timeout_ms: options.timeout_ms.unwrap_or(300_000),
                    started: &|_| Ok(()),
                    timeout_advice: "make the next edit, and `xpl live` tries again",
                },
            )?;
            Ok(data)
        })();
        let _ = std::fs::remove_dir_all(&directory);
        result
    })
}

/// The launcher: `xpl --xpl-claude-launcher -- <claude arguments>` (main.rs calls this when the first argument
/// is [`LAUNCHER_FLAG`]). It retains group identity and reports Claude's exit on fd 3. Service teardown drains the
/// group; EOF is the service-death guard.
#[cfg(unix)]
pub fn launcher_main(args: &[String]) -> i32 {
    use std::os::fd::FromRawFd;

    let claude_args: Vec<&String> = args.iter().skip_while(|arg| *arg != "--").skip(1).collect();
    let stop = || -> ! {
        // SAFETY: `kill` only sends a signal.
        unsafe {
            kill(-(std::process::id() as i32), 9);
        }
        std::process::exit(1);
    };
    // SAFETY: fd 3 is the socket `run_claude` passes; nothing else in this process owns it. Claude must not inherit it.
    let life = unsafe {
        fcntl(3, F_SETFD, FD_CLOEXEC);
        UnixStream::from_raw_fd(3)
    };
    let (start, started) = std::sync::mpsc::channel::<()>();
    {
        let mut reader = match life.try_clone() {
            Ok(reader) => reader,
            Err(_) => stop(),
        };
        std::thread::spawn(move || {
            let mut buffer = [0u8; 64];
            let mut first = true;
            loop {
                match reader.read(&mut buffer) {
                    Ok(0) | Err(_) => stop(),
                    Ok(_) if first => {
                        first = false;
                        let _ = start.send(());
                    }
                    Ok(_) => {}
                }
            }
        });
    }
    if started.recv().is_err() {
        stop();
    }
    let ended = |code: i32| {
        let _ = (&life).write_all(format!("{}\n", json!({ "code": code })).as_bytes());
    };
    match Command::new("claude")
        .args(claude_args)
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .spawn()
    {
        Err(error) => {
            let code = crate::fsutil::fs_error(&error, "spawn", "claude").code;
            eprintln!(
                "{}",
                if code == "ENOENT" {
                    NOT_INSTALLED.to_string()
                } else {
                    format!("spawn claude {code}")
                }
            );
            ended(1);
        }
        Ok(mut child) => {
            let code = wait_code(&mut child);
            ended(code);
        }
    }
    // the reader ends this process when the service closes fd 3
    loop {
        std::thread::park();
    }
}

/// Windows starts no launcher (see the Windows `run_claude`).
#[cfg(windows)]
pub fn launcher_main(_args: &[String]) -> i32 {
    eprintln!("{OWNERSHIP_NEEDS_LINUX}");
    1
}

/// `code ?? 1` of the `exit` event.
#[cfg(unix)]
fn wait_code(child: &mut Child) -> i32 {
    child
        .wait()
        .ok()
        .and_then(|status| status.code())
        .unwrap_or(1)
}
