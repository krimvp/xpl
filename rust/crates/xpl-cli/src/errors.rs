//! Port of `packages/cli/src/errors.ts`.
//!
//! Errors the commands return. `run()` (cli.rs) turns them into a message on stderr (or a JSON object
//! with `--json`) and an exit code: 1 for failures (validation or apply rejected, unknown id, no index,
//! unreadable file), 2 for usage errors (unknown command or option, missing argument, bad value).
//!
//! TypeScript has two classes and whatever else is thrown (`new Error` in core, a Node file error). Rust has
//! one type, `CliError`, with three kinds (PORTING.md, "The command interface"):
//!
//! | TypeScript                               | Rust                                  | exit | `--json` object            |
//! | ---------------------------------------- | ------------------------------------- | ---- | -------------------------- |
//! | `new CliError(message, code?, extra?)`   | `CliError::new(message)` + `.code()`, `.extra()` | 1 or `code` | `ok, error, ...extra` |
//! | `new UsageError(message, usage?)`        | `CliError::usage(message)` + `.with_usage()` | 2 | `ok, error, usage, ...extra` |
//! | any other thrown value (`new Error(..)`) | `CliError::other(message)`, `From<xpl_core::Error>`, `From<FsError>` | 1 | `ok, error` |
//!
//! `errorMessage(error)` has no port: `error.message`, or `error.to_string()`.

use std::backtrace::Backtrace;
use std::fmt;
use std::ops::{Deref, DerefMut};

use serde_json::Value;
use xpl_core::util::JsonMap;

/// What a command's `run` returns: the exit code (0 ok, 1 rejected or failed), or the error `run()` reports.
pub type CliResult<T = i32> = Result<T, CliError>;

#[derive(Debug)]
enum Kind {
    /// `CliError` in TypeScript.
    Cli,
    /// `UsageError`: wrong command line. `usage` is filled in by the dispatcher when the command did not set it.
    Usage { usage: Option<String> },
    /// Anything else TypeScript throws. `stack` is what `XPL_DEBUG` prints.
    Other { stack: Option<String> },
}

/// The fields of a [`CliError`]. Read and set them through the error: `error.message`, `error.exit_code`.
#[derive(Debug)]
pub struct CliErrorData {
    pub message: String,
    pub exit_code: i32,
    /// Extra fields for the `--json` error object (candidates, issues, ...).
    pub extra: JsonMap,
    kind: Kind,
}

/// The error of the CLI. It is one pointer wide, so a `CliResult` stays cheap to return; the fields are those
/// of [`CliErrorData`].
#[derive(Debug)]
pub struct CliError(Box<CliErrorData>);

impl Deref for CliError {
    type Target = CliErrorData;
    fn deref(&self) -> &CliErrorData {
        &self.0
    }
}

impl DerefMut for CliError {
    fn deref_mut(&mut self) -> &mut CliErrorData {
        &mut self.0
    }
}

impl CliError {
    /// `new CliError(message)`: a failure the user can act on. Exit code 1.
    pub fn new(message: impl Into<String>) -> CliError {
        CliError::of(message.into(), 1, Kind::Cli)
    }

    fn of(message: String, exit_code: i32, kind: Kind) -> CliError {
        CliError(Box::new(CliErrorData {
            message,
            exit_code,
            extra: JsonMap::new(),
            kind,
        }))
    }

    /// `new UsageError(message)`: wrong command line. Exit code 2; `run()` prints the command's usage line.
    pub fn usage(message: impl Into<String>) -> CliError {
        CliError::of(message.into(), 2, Kind::Usage { usage: None })
    }

    /// An error that is not a `CliError` in TypeScript: `throw new Error(message)`, an error of core or the
    /// indexer, a file error nobody caught. `run()` prints `error: <message>` and exits 1; with `--json` the
    /// object holds `ok` and `error` only.
    pub fn other(message: impl Into<String>) -> CliError {
        // TypeScript prints `error.stack` under XPL_DEBUG; here it is where the error was made.
        let stack = std::env::var_os("XPL_DEBUG")
            .filter(|value| !value.is_empty())
            .map(|_| Backtrace::force_capture().to_string());
        CliError::of(message.into(), 1, Kind::Other { stack })
    }

    /// The second argument of `new CliError(message, exitCode)`.
    pub fn code(mut self, exit_code: i32) -> CliError {
        self.exit_code = exit_code;
        self
    }

    /// One field of the third argument of `new CliError(message, exitCode, extra)`. Fields print in the
    /// order they are added.
    pub fn extra(mut self, key: &str, value: impl Into<Value>) -> CliError {
        self.0.extra.insert(key.to_string(), value.into());
        self
    }

    /// The whole third argument of `new CliError(message, exitCode, extra)`.
    pub fn extras(mut self, extra: JsonMap) -> CliError {
        self.0.extra = extra;
        self
    }

    /// `new UsageError(message, usage)`: a usage line other than the command's own.
    pub fn with_usage(mut self, usage: impl Into<String>) -> CliError {
        if let Kind::Usage { usage: slot } = &mut self.0.kind {
            *slot = Some(usage.into());
        }
        self
    }

    /// `error.usage ??= usage`: what the dispatcher does with a usage error of a command.
    pub fn or_usage(mut self, usage: &str) -> CliError {
        if let Kind::Usage { usage: slot } = &mut self.0.kind {
            slot.get_or_insert_with(|| usage.to_string());
        }
        self
    }

    /// `error instanceof UsageError`.
    pub fn is_usage(&self) -> bool {
        matches!(self.0.kind, Kind::Usage { .. })
    }

    /// `error instanceof CliError` (a `UsageError` is one too). False for [`CliError::other`].
    pub fn is_cli(&self) -> bool {
        !matches!(self.0.kind, Kind::Other { .. })
    }

    /// The usage line of a usage error, once set.
    pub fn usage_line(&self) -> Option<&str> {
        match &self.0.kind {
            Kind::Usage { usage } => usage.as_deref(),
            _ => None,
        }
    }

    /// `error.extra.code`, when it is a string: `"EADDRINUSE"`, `"REPOSITORY_ESCAPE"`.
    pub fn extra_code(&self) -> Option<&str> {
        self.0.extra.get("code").and_then(Value::as_str)
    }

    /// What `XPL_DEBUG` prints after the message of an error that is not a `CliError`.
    pub(crate) fn stack(&self) -> Option<&str> {
        match &self.0.kind {
            Kind::Other { stack } => stack.as_deref(),
            _ => None,
        }
    }
}

impl fmt::Display for CliError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for CliError {}

/// An error of core is a plain `Error` in TypeScript: the message, exit 1, no extra fields.
impl From<xpl_core::Error> for CliError {
    fn from(error: xpl_core::Error) -> CliError {
        CliError::other(error.message)
    }
}
