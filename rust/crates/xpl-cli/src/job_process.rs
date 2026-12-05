//! Linux group identity: boot plus kernel start ticks, never PID alone.
//!
//! `JobProcess` and `JobCleanup` are the types of core's `jobs.rs` (the TypeScript declares the same shapes
//! twice). The `ChildProcess` TypeScript may pass is a `std::process::Child` here. What TypeScript awaits with
//! a two-second deadline is a loop that checks the deadline between steps: reading `/proc` does not block.

use std::process::Child;
use std::sync::LazyLock;
use std::time::{Duration, Instant};

use regex::Regex;

pub use xpl_core::{JobCleanup, JobProcess};

use crate::errors::{CliError, CliResult};
use crate::fsutil::{fs_error, FsError};

static BOOT_ID_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[a-f0-9-]{36}$").expect("a valid pattern"));
static DIGITS_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\d+$").expect("a valid pattern"));

/// `/proc/<pid>/stat` cut into its fields from the state on, or `None` when the process is gone.
fn process_fields(pid: i64) -> Result<Option<Vec<String>>, FsError> {
    let path = format!("/proc/{pid}/stat");
    let stat = match std::fs::read(&path) {
        Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
        Err(error) => {
            let error = fs_error(&error, "open", &path);
            if error.code == "ENOENT" || error.code == "ESRCH" {
                return Ok(None);
            }
            return Err(error);
        }
    };
    // comm can contain spaces and parentheses. Fields after it begin with state (field 3).
    let after = match stat.rfind(')') {
        Some(at) => stat.get(at + 2..).unwrap_or(""),
        // `lastIndexOf` is -1: the slice starts at 1
        None => stat.get(1..).unwrap_or(""),
    };
    // `.trim().split(/\s+/)`
    let trimmed = xpl_core::util::js_trim(after);
    if trimmed.is_empty() {
        return Ok(Some(vec![String::new()]));
    }
    Ok(Some(
        trimmed
            .split(xpl_core::util::is_js_whitespace)
            .filter(|field| !field.is_empty())
            .map(str::to_string)
            .collect(),
    ))
}

/// `Number(text) === n` for a field of `/proc/<pid>/stat`.
fn field_is(field: Option<&String>, n: i64) -> bool {
    field.is_some_and(|field| field.parse::<i64>() == Ok(n))
}

pub const OWNERSHIP_NEEDS_LINUX: &str =
    "Verified Claude process ownership requires Linux /proc. Use manual xpl revise on this platform.";

pub fn read_job_process(group_id: i64) -> CliResult<Option<JobProcess>> {
    if !cfg!(target_os = "linux") {
        return Err(CliError::new(OWNERSHIP_NEEDS_LINUX));
    }
    let Some(fields) = process_fields(group_id)? else {
        return Ok(None);
    };
    if matches!(fields.first().map(String::as_str), Some("Z" | "X"))
        || !field_is(fields.get(2), group_id)
    {
        return Ok(None);
    }
    let path = "/proc/sys/kernel/random/boot_id";
    let boot = std::fs::read(path)
        .map_err(|error| fs_error(&error, "open", path))
        .map(|bytes| xpl_core::util::js_trim(&String::from_utf8_lossy(&bytes)).to_string())?;
    let ticks = fields.get(19).map_or("", String::as_str);
    if !BOOT_ID_RE.is_match(&boot) || !DIGITS_RE.is_match(ticks) {
        return Err(CliError::new(
            "Cannot verify Claude process start time; inspect Linux /proc before retrying.",
        ));
    }
    Ok(Some(JobProcess {
        group_id,
        start_time: format!("{boot}:{ticks}"),
    }))
}

const ESRCH: i32 = 3;

/// `process.kill(-groupId, "SIGKILL")`.
#[cfg(unix)]
fn kill_group(group_id: i64) -> std::io::Result<()> {
    extern "C" {
        // `int kill(pid_t pid, int sig)`; std has no API to signal a process group.
        fn kill(pid: i32, sig: i32) -> i32;
    }
    const SIGKILL: i32 = 9;
    let pid = i32::try_from(group_id).map_err(|_| std::io::Error::from_raw_os_error(ESRCH))?;
    // SAFETY: `kill` only sends a signal; a wrong group id is an error, not undefined behaviour.
    if unsafe { kill(-pid, SIGKILL) } == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

/// Windows has no process group to signal. Nothing calls this there: `read_job_process` refuses first.
#[cfg(windows)]
fn kill_group(_group_id: i64) -> std::io::Result<()> {
    Err(std::io::ErrorKind::Unsupported.into())
}

/// Is the child still running (`child.exitCode === null && child.signalCode === null`)?
fn running(child: &mut Child) -> bool {
    matches!(child.try_wait(), Ok(None))
}

pub fn terminate_job_process(
    identity: &JobCleanup,
    mut child: Option<&mut Child>,
) -> CliResult<()> {
    let group_id = identity
        .group_id
        .or_else(|| child.as_ref().map(|child| i64::from(child.id())));
    let verified = identity
        .start_time
        .as_deref()
        .is_some_and(|start| !start.is_empty());
    let mut stage = "identity check";
    let mut members: Option<Vec<i64>> = None;
    let deadline = Instant::now() + Duration::from_secs(2);
    let expired = || Instant::now() >= deadline;
    const EXPIRED: &str = "two-second cleanup deadline expired";
    // the launcher's exit is awaited only when it was running here, as TypeScript's `exited` promise
    let was_running = child.as_deref_mut().is_some_and(running);
    let result = (|| -> Result<(), String> {
        let Some(group_id) = group_id.filter(|id| *id != 0) else {
            if child.is_none() {
                return Err("group identity unknown; inspect before recovery".to_string());
            }
            return Ok(()); // Failed spawn: no process exists.
        };
        let current = if verified {
            let current = read_job_process(group_id).map_err(|error| error.message.clone())?;
            if expired() {
                return Err(EXPIRED.to_string());
            }
            current
        } else {
            None
        };
        if let Some(current) = &current {
            if identity.start_time.as_deref() != Some(current.start_time.as_str()) {
                return Ok(());
            }
            if let Err(error) = kill_group(group_id) {
                if error.raw_os_error() != Some(ESRCH) {
                    // Node's message for a failed `process.kill`: `kill EPERM`
                    return Err(format!("kill {}", fs_error(&error, "kill", "").code));
                }
            }
        } else if let Some(child) = child.as_deref_mut().filter(|_| !verified) {
            // Claude cannot start before identity registration. This handle still owns the unstarted launcher.
            if running(child) {
                let _ = child.kill();
            }
        }
        // The leader can exit first. Zombies cannot execute; only the OS can reap them.
        stage = "group drain";
        loop {
            if expired() {
                return Err(EXPIRED.to_string());
            }
            let entries = std::fs::read_dir("/proc")
                .map_err(|error| fs_error(&error, "scandir", "/proc").message)?;
            // in the order the directory lists them, as `readdir` gives them
            let pids: Vec<i64> = entries
                .flatten()
                .filter_map(|entry| entry.file_name().to_str().map(str::to_string))
                .filter(|name| DIGITS_RE.is_match(name))
                .filter_map(|name| name.parse::<i64>().ok())
                .collect();
            let mut found = Vec::new();
            for pid in pids {
                let fields = process_fields(pid).map_err(|error| error.message)?;
                if let Some(fields) = fields {
                    if !matches!(fields.first().map(String::as_str), Some("Z" | "X"))
                        && field_is(fields.get(2), group_id)
                    {
                        found.push(pid);
                    }
                }
            }
            let empty = found.is_empty();
            members = Some(found);
            if empty {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        stage = "launcher exit";
        // Stream close is unrelated: a process outside the group can hold the pipes.
        if let Some(child) = child.as_deref_mut().filter(|_| was_running) {
            while running(child) {
                if expired() {
                    return Err(EXPIRED.to_string());
                }
                std::thread::sleep(Duration::from_millis(10));
            }
        }
        Ok(())
    })();
    // Destroy inherited pipes on success or deadline; they must never retain the service.
    if let Some(child) = child {
        drop(child.stdin.take());
        drop(child.stdout.take());
        drop(child.stderr.take());
    }
    result.map_err(|message| {
        let live = match &members {
            Some(list) if !list.is_empty() => list
                .iter()
                .map(i64::to_string)
                .collect::<Vec<String>>()
                .join(","),
            Some(_) => "none".to_string(),
            None => "unknown".to_string(),
        };
        let group = group_id.map_or("unknown".to_string(), |id| id.to_string());
        let mut error = CliError::new(format!(
            "JOB_PROCESS_CLEANUP: group {group} (verified: {verified}); {stage}; live members: {live}. {message}"
        ))
        .code(1)
        .extra("code", "JOB_PROCESS_CLEANUP");
        if let Some(id) = group_id {
            error = error.extra("groupId", id);
        }
        if let Some(start) = &identity.start_time {
            error = error.extra("startTime", start.clone());
        }
        error.extra("verified", verified)
    })
}
