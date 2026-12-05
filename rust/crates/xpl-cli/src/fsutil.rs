//! File-system helpers: atomic writes, tolerant JSON reading, the working-tree reader.
//!
//! Two things are here that users see in Node's words: [`FsError`], a file error with Node's code and
//! message (`ENOENT: no such file or directory, open '/x'`), and the message of `JSON.parse` for text that is
//! not JSON ([`json_parse_message`]). Both are printed, so both keep Node's text.

use std::fmt;
use std::fs;
use std::hash::{BuildHasher, Hasher};
use std::io::{self, Write};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use serde_json::Value;
use xpl_core::util::json_stringify_pretty;

use crate::errors::{CliError, CliResult};
use crate::node_path::{basename, dirname, is_absolute, join, relative, SEP};

// ─── File errors as Node reports them ───────────────────────────────────────────────────────────

/// A file-system error with the fields of Node's: `code` (`ENOENT`), `syscall` (`open`), `path`, and the
/// `message` Node builds from them. Make one with [`fs_error`] from the `io::Error` of the call that failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FsError {
    pub code: String,
    pub syscall: String,
    pub path: String,
    pub message: String,
}

impl fmt::Display for FsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for FsError {}

/// A file error nobody caught prints as `error: ENOENT: no such file or directory, ...`.
impl From<FsError> for CliError {
    fn from(error: FsError) -> CliError {
        CliError::other(error.message)
    }
}

/// The code and the text libuv has for an error of the operating system.
fn uv_error(error: &io::Error) -> Option<(&'static str, &'static str)> {
    // the numbers that are the same on Linux, macOS and the BSDs
    #[cfg(unix)]
    let known = match error.raw_os_error() {
        Some(1) => Some(("EPERM", "operation not permitted")),
        Some(2) => Some(("ENOENT", "no such file or directory")),
        Some(4) => Some(("EINTR", "interrupted system call")),
        Some(5) => Some(("EIO", "i/o error")),
        Some(6) => Some(("ENXIO", "no such device or address")),
        Some(7) => Some(("E2BIG", "argument list too long")),
        Some(9) => Some(("EBADF", "bad file descriptor")),
        Some(12) => Some(("ENOMEM", "not enough memory")),
        Some(13) => Some(("EACCES", "permission denied")),
        Some(16) => Some(("EBUSY", "resource busy or locked")),
        Some(17) => Some(("EEXIST", "file already exists")),
        Some(18) => Some(("EXDEV", "cross-device link not permitted")),
        Some(19) => Some(("ENODEV", "no such device")),
        Some(20) => Some(("ENOTDIR", "not a directory")),
        Some(21) => Some(("EISDIR", "illegal operation on a directory")),
        Some(22) => Some(("EINVAL", "invalid argument")),
        Some(23) => Some(("ENFILE", "file table overflow")),
        Some(24) => Some(("EMFILE", "too many open files")),
        Some(26) => Some(("ETXTBSY", "text file is busy")),
        Some(27) => Some(("EFBIG", "file too large")),
        Some(28) => Some(("ENOSPC", "no space left on device")),
        Some(29) => Some(("ESPIPE", "invalid seek")),
        Some(30) => Some(("EROFS", "read-only file system")),
        Some(31) => Some(("EMLINK", "too many links")),
        Some(32) => Some(("EPIPE", "broken pipe")),
        _ => None,
    };
    #[cfg(not(unix))]
    let known: Option<(&'static str, &'static str)> = None;
    known.or(match error.kind() {
        io::ErrorKind::NotFound => Some(("ENOENT", "no such file or directory")),
        io::ErrorKind::PermissionDenied => Some(("EPERM", "operation not permitted")),
        io::ErrorKind::AlreadyExists => Some(("EEXIST", "file already exists")),
        io::ErrorKind::NotADirectory => Some(("ENOTDIR", "not a directory")),
        io::ErrorKind::IsADirectory => Some(("EISDIR", "illegal operation on a directory")),
        io::ErrorKind::DirectoryNotEmpty => Some(("ENOTEMPTY", "directory not empty")),
        io::ErrorKind::WouldBlock => Some(("EAGAIN", "resource temporarily unavailable")),
        io::ErrorKind::TimedOut => Some(("ETIMEDOUT", "connection timed out")),
        _ => None,
    })
}

/// The error Node throws when `syscall` (`open`, `stat`, `mkdir`, `rename`, `unlink`, `rmdir`, `lstat`,
/// `scandir`) fails on `path`.
pub fn fs_error(error: &io::Error, syscall: &str, path: &str) -> FsError {
    let (code, text) = match uv_error(error) {
        Some((code, text)) => (code.to_string(), text.to_string()),
        // an error libuv has no name for here: the system's own words
        None => ("UNKNOWN".to_string(), error.to_string()),
    };
    FsError {
        message: format!("{code}: {text}, {syscall} '{path}'"),
        code,
        syscall: syscall.to_string(),
        path: path.to_string(),
    }
}

/// `rm(path, { recursive: true })`: a file, a link or a whole directory.
pub fn remove_tree(path: &str) -> io::Result<()> {
    let remove = || match fs::symlink_metadata(path) {
        Ok(stat) if stat.is_dir() => fs::remove_dir_all(path),
        Ok(_) => fs::remove_file(path),
        Err(error) => Err(error),
    };
    match remove() {
        // Windows refuses to delete a read-only file (a staged version, a git object), as Node's `rm` does
        // not: it clears the attribute and tries again
        #[cfg(windows)]
        Err(error) if error.kind() == io::ErrorKind::PermissionDenied => {
            clear_read_only(std::path::Path::new(path));
            remove()
        }
        removed => removed,
    }
}

// clears one attribute: on Windows `set_readonly(false)` gives no write access to anyone new
#[cfg(windows)]
#[allow(clippy::permissions_set_readonly_false)]
fn clear_read_only(path: &std::path::Path) {
    let Ok(stat) = fs::symlink_metadata(path) else {
        return;
    };
    if stat.is_dir() {
        for entry in fs::read_dir(path).into_iter().flatten().flatten() {
            clear_read_only(&entry.path());
        }
    }
    let mut permissions = stat.permissions();
    if permissions.readonly() {
        permissions.set_readonly(false);
        let _ = fs::set_permissions(path, permissions);
    }
}

/// `realpathSync(path)`. Node walks the path with `lstat`, so that is what its error names: the first part
/// of the path that is not there.
pub fn realpath(path: &str) -> Result<String, FsError> {
    match fs::canonicalize(path) {
        Ok(real) => Ok(xpl_indexer::files::path_text(&real)),
        Err(error) => {
            let absolute = crate::node_path::resolve("", path);
            // `C:` on Windows
            let root = xpl_indexer::scip::node::path::root(&absolute);
            let mut walked = root.trim_end_matches('/').to_string();
            for part in absolute[root.len()..]
                .split('/')
                .filter(|part| !part.is_empty())
            {
                walked.push('/');
                walked.push_str(part);
                if let Err(inner) = fs::symlink_metadata(&walked) {
                    return Err(fs_error(&inner, "lstat", &walked));
                }
            }
            Err(fs_error(&error, "lstat", &absolute))
        }
    }
}

fn mkdir_recursive(dir: &str) -> Result<(), FsError> {
    fs::create_dir_all(dir).map_err(|error| fs_error(&error, "mkdir", dir))
}

/// Eight hex digits that differ between calls: `randomBytes(4).toString("hex")` for a temporary name.
fn random_hex() -> String {
    let random = std::collections::hash_map::RandomState::new()
        .build_hasher()
        .finish();
    format!("{:08x}", random as u32)
}

// ─── fsutil.ts ──────────────────────────────────────────────────────────────────────────────────

/// Writes `data` next to `path` and renames it into place, so readers never see a half-written file.
/// A symlink is followed (the link stays). A device or FIFO (`-o /dev/null`) is written in place: a rename
/// would replace it with a regular file.
pub fn atomic_write(path: &str, data: &str) -> Result<(), FsError> {
    let write_file = |target: &str| -> Result<(), FsError> {
        fs::File::create(target)
            .and_then(|mut file| file.write_all(data.as_bytes()))
            .map_err(|error| fs_error(&error, "open", target))
    };
    let existing = match fs::metadata(path) {
        Ok(stat) => Some(stat),
        // `throwIfNoEntry: false`
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
            ) =>
        {
            None
        }
        Err(error) => return Err(fs_error(&error, "stat", path)),
    };
    let mut path = path.to_string();
    if let Some(stat) = existing {
        if !stat.is_file() {
            return write_file(&path);
        }
        path = realpath(&path)?;
    }
    let dir = dirname(&path);
    mkdir_recursive(&dir)?;
    let tmp = join(&[
        &dir,
        &format!(
            ".{}.{}.{}.tmp",
            basename(&path),
            std::process::id(),
            random_hex()
        ),
    ]);
    let written = write_file(&tmp).and_then(|()| {
        fs::rename(&tmp, &path).map_err(|error| {
            let mut renamed = fs_error(&error, "rename", &tmp);
            renamed.message = format!("{} -> '{path}'", renamed.message);
            renamed
        })
    });
    if written.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    written
}

/// Removes the lock directory when the transaction ends, also when the job panics.
struct LockGuard {
    lock: String,
    released: bool,
}

impl LockGuard {
    fn release(&mut self) -> Result<(), FsError> {
        self.released = true;
        fs::remove_dir(&self.lock).map_err(|error| fs_error(&error, "rmdir", &self.lock))
    }
}

impl Drop for LockGuard {
    fn drop(&mut self) {
        if !self.released {
            let _ = fs::remove_dir(&self.lock);
        }
    }
}

/// Serialize a complete read/merge/write transaction across CLI processes and viewer servers.
/// Readers do not need a lock: atomic_write publishes only complete snapshots. Never steal a lock
/// on a timer; a slow writer may still own it. A crashed writer's lock needs explicit removal.
pub fn with_file_lock<T>(path: &str, job: impl FnOnce() -> CliResult<T>) -> CliResult<T> {
    mkdir_recursive(&dirname(path))?;
    let lock = join(&[
        &realpath(&dirname(path))?,
        &format!("{}.lock", basename(path)),
    ]);
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        match fs::create_dir(&lock) {
            Ok(()) => break,
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                if Instant::now() >= deadline {
                    return Err(CliError::new(format!(
                        "timed out waiting for {lock}: another writer holds the lock. If that writer has terminated, remove the lock directory and retry."
                    )));
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(error) => return Err(fs_error(&error, "mkdir", &lock).into()),
        }
    }
    let mut guard = LockGuard {
        lock,
        released: false,
    };
    let result = job();
    // `finally`: an error of the release replaces the result of the job
    guard.release()?;
    result
}

/// Repository records share this fence: validate after waiting, even when the record is absent.
pub fn with_repository_lock<T>(
    root: &str,
    path: &str,
    job: impl FnOnce() -> CliResult<T>,
) -> CliResult<T> {
    let canonical_root = realpath(root)?;
    with_file_lock(path, || {
        let dir = dirname(path);
        let mut targets = vec![dir.as_str()];
        if fs::metadata(path).is_ok() {
            targets.push(path);
        }
        for target in targets {
            if !realpath(target)?.starts_with(&format!("{canonical_root}{SEP}")) {
                return Err(CliError::new("service artifact path leaves its repository")
                    .extra("code", "REPOSITORY_ESCAPE"));
            }
        }
        job()
    })
}

/// Pretty JSON with a trailing newline: the format of explainers and requests on disk.
pub fn json_file(value: &Value) -> String {
    format!("{}\n", json_stringify_pretty(value))
}

/// Words for the common file errors (`no such file`), else the system message.
pub fn file_error_text(error: &FsError) -> String {
    match error.code.as_str() {
        "ENOENT" => "no such file".to_string(),
        "EACCES" | "EPERM" => "permission denied".to_string(),
        "EISDIR" => "it is a directory".to_string(),
        _ => error.message.clone(),
    }
}

/// `readFileSync(path, "utf8")`: bytes that are not UTF-8 read as U+FFFD, and a leading BOM stays.
pub fn read_utf8(path: &str) -> Result<String, FsError> {
    match fs::read(path) {
        Ok(bytes) => Ok(String::from_utf8(bytes)
            .unwrap_or_else(|error| String::from_utf8_lossy(error.as_bytes()).into_owned())),
        Err(error) => {
            // Windows refuses to open a directory ("access denied"); Node says EISDIR there too
            #[cfg(windows)]
            let error = if error.kind() == io::ErrorKind::PermissionDenied
                && fs::metadata(path).is_ok_and(|stat| stat.is_dir())
            {
                io::Error::from(io::ErrorKind::IsADirectory)
            } else {
                error
            };
            // Node opens, then reads: a directory opens and fails at the read
            let syscall = if error.kind() == io::ErrorKind::IsADirectory {
                "read"
            } else {
                "open"
            };
            let mut failed = fs_error(&error, syscall, path);
            if syscall == "read" {
                failed.message = "EISDIR: illegal operation on a directory, read".to_string();
            }
            Err(failed)
        }
    }
}

pub fn read_text_file(path: &str, what: &str) -> CliResult<String> {
    read_utf8(path).map_err(|error| {
        CliError::new(format!(
            "cannot read {what} {path}: {}",
            file_error_text(&error)
        ))
    })
}

/// `JSON.parse` whose error says where the syntax error is.
///
/// The value is read by `serde_json`; the message for text that is not JSON is the one Node 22 gives
/// ([`json_parse_message`]). Three kinds of text are JSON to Node and not to `serde_json`: a string with
/// half a surrogate pair (`"\ud800"`), a number too large for a double (`1e999`), and nesting deeper than
/// 128 levels. For those the message is `serde_json`'s.
pub fn parse_json(text: &str, what: &str) -> CliResult<Value> {
    serde_json::from_str::<Value>(text).map_err(|error| {
        let message = json_parse_message(text).unwrap_or_else(|| error.to_string());
        // Node 22's message holds the line and the column already, so no position is added.
        CliError::new(format!("{what} is not valid JSON: {message}"))
    })
}

/// Reader of working-tree files by repo-relative POSIX path. Returns `None` for anything that is not
/// a readable file inside the root: absolute paths, `..` segments, and symlinks that leave the root.
pub fn working_tree_reader(root: &str) -> impl Fn(&str) -> Option<String> + Send + Sync {
    let root = root.to_string();
    let real_root: OnceLock<String> = OnceLock::new();
    move |file: &str| {
        if file.is_empty()
            || file.contains('\0')
            || file.contains('\\')
            || file.starts_with('/')
            || file.split('/').any(|part| part == "..")
        {
            return None;
        }
        let real_root = match real_root.get() {
            Some(known) => known,
            None => {
                let found = realpath(&root).ok()?;
                real_root.get_or_init(|| found)
            }
        };
        let mut parts = vec![root.as_str()];
        parts.extend(file.split('/'));
        let real = realpath(&join(&parts)).ok()?;
        if real != *real_root && !real.starts_with(&format!("{real_root}{SEP}")) {
            return None;
        }
        // A leading BOM is kept, like the indexer does: columns must match the file on disk.
        read_utf8(&real).ok()
    }
}

pub fn to_posix(path: &str) -> String {
    path.split(SEP).collect::<Vec<_>>().join("/")
}

/// `path` relative to `root` (POSIX) when it lies inside it, else the absolute path.
pub fn display_path(root: &str, path: &str) -> String {
    let rel = relative(root, path);
    if rel.is_empty() {
        return ".".to_string();
    }
    if rel.starts_with("..") || is_absolute(&rel) {
        path.to_string()
    } else {
        to_posix(&rel)
    }
}

// ─── The message of JSON.parse ──────────────────────────────────────────────────────────────────
//
// V8's JSON parser (src/json/json-parser.cc, the V8 of Node 22) reports the first thing it cannot read, in
// its own words and with a position in UTF-16 units. `serde_json` reports other things at other places, so
// its error cannot be mapped. This walks the text the way V8 does, only to find that first error.
// `tests/fsutil.rs` compares it with Node on a list of broken inputs.

#[derive(Clone, Copy, PartialEq, Eq)]
enum JsonToken {
    Number,
    String,
    LBrace,
    RBrace,
    LBrack,
    RBrack,
    True,
    False,
    Null,
    Whitespace,
    Colon,
    Comma,
    Illegal,
    Eos,
}

fn json_token(unit: u16) -> JsonToken {
    match u8::try_from(unit).map(char::from) {
        Ok('"') => JsonToken::String,
        Ok('0'..='9' | '-') => JsonToken::Number,
        Ok('{') => JsonToken::LBrace,
        Ok('}') => JsonToken::RBrace,
        Ok('[') => JsonToken::LBrack,
        Ok(']') => JsonToken::RBrack,
        Ok('t') => JsonToken::True,
        Ok('f') => JsonToken::False,
        Ok('n') => JsonToken::Null,
        Ok(' ' | '\t' | '\n' | '\r') => JsonToken::Whitespace,
        Ok(':') => JsonToken::Colon,
        Ok(',') => JsonToken::Comma,
        _ => JsonToken::Illegal,
    }
}

struct V8JsonScanner<'a> {
    source: &'a [u16],
    cursor: usize,
}

fn is(unit: Option<u16>, c: char) -> bool {
    unit == Some(c as u16)
}

fn is_digit(unit: Option<u16>) -> bool {
    unit.is_some_and(|unit| (b'0' as u16..=b'9' as u16).contains(&unit))
}

/// A character that can go on a number: a digit, `.`, `e`, `E`, `-`, `+`.
fn is_number_part(unit: Option<u16>) -> bool {
    is_digit(unit) || ['.', 'e', 'E', '-', '+'].iter().any(|c| is(unit, *c))
}

fn is_hex(unit: Option<u16>) -> bool {
    unit.and_then(|unit| u8::try_from(unit).ok())
        .is_some_and(|byte| byte.is_ascii_hexdigit())
}

impl V8JsonScanner<'_> {
    fn current(&self) -> Option<u16> {
        self.source.get(self.cursor).copied()
    }

    /// `NextCharacter()`: step, then look.
    fn next(&mut self) -> Option<u16> {
        self.cursor += 1;
        self.current()
    }

    fn skip_whitespace(&mut self) {
        while self
            .current()
            .is_some_and(|unit| json_token(unit) == JsonToken::Whitespace)
        {
            self.cursor += 1;
        }
    }

    /// The token at the cursor, after white space.
    fn peek(&mut self) -> JsonToken {
        self.skip_whitespace();
        self.current().map_or(JsonToken::Eos, json_token)
    }

    fn check(&mut self, token: JsonToken) -> bool {
        if self.peek() != token {
            return false;
        }
        self.cursor += 1;
        true
    }

    fn expect(&mut self, token: JsonToken, message: &str) -> Result<(), String> {
        if self.check(token) {
            Ok(())
        } else {
            Err(self.at(message))
        }
    }

    /// `<message> at position 7 (line 1 column 8)`. Only `\r`, `\n` and `\r\n` end a line.
    fn at(&self, message: &str) -> String {
        let mut line = 1;
        let mut last_break = 0;
        let mut i = 0;
        while i < self.cursor {
            if self.source[i] == b'\r' as u16 && self.source.get(i + 1) == Some(&(b'\n' as u16)) {
                i += 1;
            }
            if self.source[i] == b'\r' as u16 || self.source[i] == b'\n' as u16 {
                line += 1;
                last_break = i + 1;
            }
            i += 1;
        }
        let column = 1 + i.saturating_sub(last_break);
        format!(
            "{message} at position {} (line {line} column {column})",
            self.cursor
        )
    }

    /// The message for a token nothing asked for (`LookUpErrorMessageForJsonToken`).
    fn unexpected(&self, token: JsonToken) -> String {
        const CONTEXT: usize = 10;
        match token {
            JsonToken::Eos => "Unexpected end of JSON input".to_string(),
            JsonToken::Number => self.at("Unexpected number in JSON"),
            JsonToken::String => self.at("Unexpected string in JSON"),
            _ => {
                let all = String::from_utf16_lossy(self.source);
                // what `JSON.parse(undefined)`, `JSON.parse(NaN)` or `JSON.parse({})` gets as text
                if ["[object Object]", "NaN", "Infinity", "undefined"].contains(&all.as_str()) {
                    return format!("\"{all}\" is not valid JSON");
                }
                // one UTF-16 unit: half of an emoji prints as U+FFFD, here and in Node's output
                let unit = String::from_utf16_lossy(&self.source[self.cursor..=self.cursor]);
                let length = self.source.len();
                let position = self.cursor;
                let part =
                    |from: usize, to: usize| String::from_utf16_lossy(&self.source[from..to]);
                if length < CONTEXT * 2 + 1 {
                    format!("Unexpected token '{unit}', \"{all}\" is not valid JSON")
                } else if position < CONTEXT {
                    format!(
                        "Unexpected token '{unit}', \"{}\"... is not valid JSON",
                        part(0, position + CONTEXT)
                    )
                } else if position < length - CONTEXT {
                    format!(
                        "Unexpected token '{unit}', ...\"{}\"... is not valid JSON",
                        part(position - CONTEXT, position + CONTEXT)
                    )
                } else {
                    format!(
                        "Unexpected token '{unit}', ...\"{}\" is not valid JSON",
                        part(position - CONTEXT, length)
                    )
                }
            }
        }
    }

    /// `ReportUnexpectedCharacter`: the token of the character at the cursor, white space included.
    fn unexpected_here(&self) -> String {
        self.unexpected(self.current().map_or(JsonToken::Eos, json_token))
    }

    /// A string, the opening quote already consumed.
    fn scan_string(&mut self) -> Result<(), String> {
        loop {
            while self.current().is_some_and(|unit| {
                unit > 0xff || (unit >= 0x20 && unit != b'"' as u16 && unit != b'\\' as u16)
            }) {
                self.cursor += 1;
            }
            let Some(unit) = self.current() else {
                return Err(self.at("Unterminated string in JSON"));
            };
            if unit == b'"' as u16 {
                self.cursor += 1;
                return Ok(());
            }
            if unit != b'\\' as u16 {
                return Err(self.at("Bad control character in string literal in JSON"));
            }
            let escaped = self.next();
            match escaped.and_then(|unit| u8::try_from(unit).ok()) {
                // the end of the text, or a character outside Latin-1
                None => return Err(self.unexpected_here()),
                Some(b'"' | b'\\' | b'/' | b'b' | b'f' | b'n' | b'r' | b't') => {}
                Some(b'u') => {
                    for _ in 0..4 {
                        let digit = self.next();
                        if !is_hex(digit) {
                            return Err(self.at("Bad Unicode escape in JSON"));
                        }
                    }
                }
                Some(_) => return Err(self.at("Bad escaped character in JSON")),
            }
            self.cursor += 1;
        }
    }

    fn scan_literal(&mut self, literal: &str) -> Result<(), String> {
        let literal: Vec<u16> = literal.encode_utf16().collect();
        let remaining = self.source.len() - self.cursor;
        if self.source[self.cursor..].starts_with(&literal) {
            self.cursor += literal.len();
            return Ok(());
        }
        self.cursor += 1;
        for expected in literal.iter().skip(1).take(remaining - 1) {
            if self.current() != Some(*expected) {
                return Err(self.unexpected_here());
            }
            self.cursor += 1;
        }
        Err(self.unexpected(JsonToken::Eos))
    }

    fn scan_number(&mut self) -> Result<(), String> {
        let mut unit = self.current();
        let negative = is(unit, '-');
        if negative {
            unit = self.next();
        }
        if is(unit, '0') {
            // a leading zero is only allowed as the only digit before a point or an exponent
            unit = self.next();
            if is_number_part(unit) {
                if is_digit(unit) {
                    return Err(self.unexpected(JsonToken::Number));
                }
            } else if !negative {
                return Ok(());
            }
        } else {
            let start = self.cursor;
            let stop = (self.cursor + 9).min(self.source.len());
            while self.cursor < stop && is_digit(self.current()) {
                self.cursor += 1;
            }
            if start == self.cursor {
                return Err(self.at("No number after minus sign in JSON"));
            }
            if !is_number_part(self.current()) {
                return Ok(());
            }
            while is_digit(self.current()) {
                self.cursor += 1;
            }
        }
        if is(self.current(), '.') {
            if !is_digit(self.next()) {
                return Err(self.at("Unterminated fractional number in JSON"));
            }
            while is_digit(self.current()) {
                self.cursor += 1;
            }
        }
        if is(self.current(), 'e') || is(self.current(), 'E') {
            let mut unit = self.next();
            if is(unit, '-') || is(unit, '+') {
                unit = self.next();
            }
            if !is_digit(unit) {
                return Err(self.at("Exponent part is missing a number in JSON"));
            }
            while is_digit(self.current()) {
                self.cursor += 1;
            }
        }
        Ok(())
    }

    /// A property key and its colon.
    fn scan_key(&mut self, message: &str) -> Result<(), String> {
        self.expect(JsonToken::String, message)?;
        self.scan_string()?;
        self.expect(JsonToken::Colon, "Expected ':' after property name in JSON")
    }

    fn scan(&mut self) -> Result<(), String> {
        // the objects and arrays that are open: true for an object
        let mut open: Vec<bool> = Vec::new();
        loop {
            // Produce a value; an object or an array that does not end at once starts its first member.
            loop {
                match self.peek() {
                    JsonToken::String => {
                        self.cursor += 1;
                        self.scan_string()?;
                    }
                    JsonToken::Number => self.scan_number()?,
                    JsonToken::LBrace => {
                        self.cursor += 1;
                        if !self.check(JsonToken::RBrace) {
                            open.push(true);
                            self.scan_key("Expected property name or '}' in JSON")?;
                            continue;
                        }
                    }
                    JsonToken::LBrack => {
                        self.cursor += 1;
                        if !self.check(JsonToken::RBrack) {
                            open.push(false);
                            continue;
                        }
                    }
                    JsonToken::True => self.scan_literal("true")?,
                    JsonToken::False => self.scan_literal("false")?,
                    JsonToken::Null => self.scan_literal("null")?,
                    token => return Err(self.unexpected(token)),
                }
                break;
            }
            // Consume the value: close what ends here, or go on to the next member.
            loop {
                match open.last() {
                    None => {
                        return if self.peek() == JsonToken::Eos {
                            Ok(())
                        } else {
                            Err(self.at("Unexpected non-whitespace character after JSON"))
                        };
                    }
                    Some(true) => {
                        if self.check(JsonToken::Comma) {
                            self.scan_key("Expected double-quoted property name in JSON")?;
                            break;
                        }
                        self.expect(
                            JsonToken::RBrace,
                            "Expected ',' or '}' after property value in JSON",
                        )?;
                    }
                    Some(false) => {
                        if self.check(JsonToken::Comma) {
                            break;
                        }
                        self.expect(
                            JsonToken::RBrack,
                            "Expected ',' or ']' after array element in JSON",
                        )?;
                    }
                }
                open.pop();
            }
        }
    }
}

/// The message `JSON.parse(text)` throws in Node 22, or `None` when it throws nothing.
pub fn json_parse_message(text: &str) -> Option<String> {
    let source: Vec<u16> = text.encode_utf16().collect();
    let mut scanner = V8JsonScanner {
        source: &source,
        cursor: 0,
    };
    scanner.scan().err()
}
