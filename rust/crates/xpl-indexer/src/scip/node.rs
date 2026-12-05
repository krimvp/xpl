//! Rust only: the parts of Node that `run.ts`, `resolvers.ts` and `artifact.ts` call, with Node's results.
//!
//!   `node:path`         `path::{is_absolute, normalize, join, resolve, dirname, basename, relative}` (POSIX)
//!   `node:url`          `file_url_to_path`
//!   `node:os`           `tmpdir`
//!   `node:fs/promises`  `mkdtemp`, `cp` (recursive, dereferencing, with a filter), `rm_recursive`
//!   the language        `json_parse_string` (`JSON.parse` of a quoted string), `js_number` (`Number(text)`),
//!                       `timer_delay` (what `setTimeout` makes of a delay)
//!
//! Each was written from Node's own source (v22: `lib/path.js`, `lib/internal/url.js`,
//! `lib/internal/fs/cp/cp.js`) and is compared with Node in `tests/scip_node.rs` on recorded inputs
//! (`tests/golden/scip-node.json`). `xpl-cli/src/node_path.rs` uses the path functions too.
//!
//! Known gaps, all in inputs that fail on both sides: `file_url_to_path` does not run IDNA on a host, so a
//! host that Node rejects as `Invalid URL` for its punycode is rejected here for being a host at all; and
//! `json_parse_string` gives U+FFFD where JavaScript keeps a lone surrogate escape (`"\ud800"`).

use std::fs;
use std::hash::{BuildHasher, Hasher};
use std::io;
use std::time::Duration;

use xpl_core::util::js_trim;
use xpl_core::Error;

use crate::files::node_fs_error;

// ─── node:path (POSIX) ────────────────────────────────────────────────────────────────────────────

///
/// On Windows these take `\` as a separator too, and a drive (`C:/`) as a root, and they write `/`: the paths
/// of xpl are `C:/repo/src/a.ts` there. Windows reads them as they are.
pub mod path {
    /// `path.sep`.
    pub const SEP: &str = "/";
    /// What ends a segment of a path.
    #[cfg(unix)]
    pub const SEPARATORS: &[char] = &['/'];
    #[cfg(windows)]
    pub const SEPARATORS: &[char] = &['/', '\\'];
    /// `path.delimiter`.
    pub const DELIMITER: &str = ":";

    /// The segments of `path` without `.` and empty ones, with `..` resolved. `..` above the start is kept when
    /// `allow_above_root`, else dropped (`normalizeString` in Node).
    fn normalize_string(path: &str, allow_above_root: bool) -> String {
        let mut out: Vec<&str> = Vec::new();
        for segment in path.split(SEPARATORS) {
            match segment {
                "" | "." => {}
                ".." => match out.last() {
                    Some(last) if *last != ".." => {
                        out.pop();
                    }
                    _ => {
                        if allow_above_root {
                            out.push("..");
                        }
                    }
                },
                other => out.push(other),
            }
        }
        out.join("/")
    }

    /// The root of an absolute path (`/`, or on Windows a drive such as `C:/`), or `""`.
    pub fn root(path: &str) -> &str {
        #[cfg(windows)]
        if let [letter, b':', b'/' | b'\\', ..] = path.as_bytes() {
            if letter.is_ascii_alphabetic() {
                return &path[..3];
            }
        }
        if path.starts_with(SEPARATORS) {
            &path[..1]
        } else {
            ""
        }
    }

    /// A root as xpl writes it: with `/`.
    fn root_text(root: &str) -> String {
        root.replace('\\', "/")
    }

    /// `path.isAbsolute(path)`.
    pub fn is_absolute(path: &str) -> bool {
        !root(path).is_empty()
    }

    /// `path.normalize(path)`.
    pub fn normalize(path: &str) -> String {
        if path.is_empty() {
            return ".".to_string();
        }
        let root = root(path);
        let trailing = path.ends_with(SEPARATORS);
        let mut out = normalize_string(&path[root.len()..], root.is_empty());
        if out.is_empty() {
            if !root.is_empty() {
                return root_text(root);
            }
            return if trailing { "./" } else { "." }.to_string();
        }
        if trailing {
            out.push('/');
        }
        format!("{}{out}", root_text(root))
    }

    /// `path.join(...parts)`.
    pub fn join(parts: &[&str]) -> String {
        let joined = parts
            .iter()
            .filter(|part| !part.is_empty())
            .copied()
            .collect::<Vec<_>>()
            .join("/");
        if joined.is_empty() {
            ".".to_string()
        } else {
            normalize(&joined)
        }
    }

    /// `path.resolve(...parts)`: from the right, the parts up to the first absolute one, under the working
    /// directory of the process when none is absolute; `.` and `..` are resolved as text.
    pub fn resolve(parts: &[&str]) -> String {
        let mut resolved = String::new();
        let mut absolute = false;
        for part in parts.iter().rev() {
            if part.is_empty() {
                continue;
            }
            resolved = format!("{part}/{resolved}");
            if is_absolute(part) {
                absolute = true;
                break;
            }
        }
        if !absolute {
            let cwd = std::env::current_dir()
                .map(|dir| crate::files::path_text(&dir))
                .unwrap_or_default();
            resolved = format!("{cwd}/{resolved}");
            absolute = is_absolute(&cwd);
        }
        let root = root(&resolved);
        let out = normalize_string(&resolved[root.len()..], !absolute);
        if absolute {
            format!("{}{out}", root_text(root))
        } else if out.is_empty() {
            ".".to_string()
        } else {
            out
        }
    }

    /// `path.dirname(path)`.
    pub fn dirname(path: &str) -> String {
        if path.is_empty() {
            return ".".to_string();
        }
        let bytes = path.as_bytes();
        let root = root(path);
        let mut end = None;
        let mut matched_slash = true;
        for i in (root.len().max(1)..bytes.len()).rev() {
            if SEPARATORS.contains(&char::from(bytes[i])) {
                if !matched_slash {
                    end = Some(i);
                    break;
                }
            } else {
                // the first character that is no trailing slash
                matched_slash = false;
            }
        }
        match end {
            None if root.is_empty() => ".".to_string(),
            None => root_text(root),
            Some(1) if root.len() == 1 => "//".to_string(),
            Some(end) => path[..end].to_string(),
        }
    }

    /// `path.basename(path)`.
    pub fn basename(path: &str) -> &str {
        let trimmed = path.trim_end_matches(SEPARATORS);
        match trimmed.rfind(SEPARATORS) {
            Some(slash) => &trimmed[slash + 1..],
            None => trimmed,
        }
    }

    /// `path.relative(from, to)`.
    pub fn relative(from: &str, to: &str) -> String {
        if from == to {
            return String::new();
        }
        let from = resolve(&[from]);
        let to = resolve(&[to]);
        if !root(&from).eq_ignore_ascii_case(root(&to)) {
            return to; // another drive
        }
        let from_parts: Vec<&str> = from.split('/').filter(|part| !part.is_empty()).collect();
        let to_parts: Vec<&str> = to.split('/').filter(|part| !part.is_empty()).collect();
        let common = from_parts
            .iter()
            .zip(&to_parts)
            .take_while(|(a, b)| a == b)
            .count();
        let mut out: Vec<&str> = vec![".."; from_parts.len() - common];
        out.extend(&to_parts[common..]);
        out.join("/")
    }
}

// ─── node:url ─────────────────────────────────────────────────────────────────────────────────────

fn is_windows_drive_letter(text: &str) -> bool {
    matches!(text.as_bytes(), [letter, b':' | b'|'] if letter.is_ascii_alphabetic())
}

fn is_double_dot(segment: &str) -> bool {
    matches!(
        segment.to_ascii_lowercase().as_str(),
        ".." | ".%2e" | "%2e." | "%2e%2e"
    )
}

fn is_single_dot(segment: &str) -> bool {
    matches!(segment.to_ascii_lowercase().as_str(), "." | "%2e")
}

/// The number of an IPv4 part (`0x7f`, `017`, `12`), as the URL standard reads it. `None`: not a number.
fn ipv4_number(part: &str) -> Option<u64> {
    if part.is_empty() {
        return None;
    }
    let (digits, radix) =
        if let Some(hex) = part.strip_prefix("0x").or_else(|| part.strip_prefix("0X")) {
            (hex, 16)
        } else if part.len() > 1 && part.starts_with('0') {
            (&part[1..], 8)
        } else {
            (part, 10)
        };
    if digits.is_empty() {
        return Some(0);
    }
    if !digits.chars().all(|c| c.is_digit(radix)) {
        return None;
    }
    // A number too long for u64 is far above any limit the caller checks.
    Some(u64::from_str_radix(digits, radix).unwrap_or(u64::MAX))
}

/// Is the host of a `file:` URL one the URL standard accepts? (Every accepted host but `localhost` then fails
/// in `file_url_to_path`; the two failures have different messages.)
fn valid_file_host(buffer: &str) -> bool {
    if let Some(inner) = buffer.strip_prefix('[') {
        return inner
            .strip_suffix(']')
            .is_some_and(|address| address.parse::<std::net::Ipv6Addr>().is_ok());
    }
    let Some(decoded) = percent_decode(buffer) else {
        return false;
    };
    let domain = String::from_utf8_lossy(&decoded).to_lowercase();
    if domain.is_empty() {
        return false;
    }
    let forbidden = |c: char| {
        c <= '\u{20}'
            || matches!(
                c,
                '#' | '/'
                    | ':'
                    | '<'
                    | '>'
                    | '?'
                    | '@'
                    | '['
                    | '\\'
                    | ']'
                    | '^'
                    | '|'
                    | '%'
                    | '\u{7f}'
            )
    };
    if domain.chars().any(forbidden) {
        return false;
    }
    // "ends in a number": then it must be an IPv4 address
    let mut parts: Vec<&str> = domain.split('.').collect();
    if parts.last() == Some(&"") && parts.len() > 1 {
        parts.pop();
    }
    let last = parts.last().copied().unwrap_or("");
    let numeric = (!last.is_empty() && last.bytes().all(|b| b.is_ascii_digit()))
        || ipv4_number(last).is_some();
    if numeric {
        if parts.len() > 4 {
            return false;
        }
        let mut numbers = Vec::new();
        for part in &parts {
            match ipv4_number(part) {
                Some(number) => numbers.push(number),
                None => return false,
            }
        }
        let count = numbers.len();
        if numbers[..count - 1].iter().any(|n| *n > 255) {
            return false;
        }
        if numbers[count - 1] >= 256u64.pow(5 - count as u32) {
            return false;
        }
    }
    true
}

/// Percent-decoding of the URL standard: a `%` that two hex digits do not follow stays as it is.
fn percent_decode(text: &str) -> Option<Vec<u8>> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = |at: usize| bytes.get(at).and_then(|b| (*b as char).to_digit(16));
        if bytes[i] == b'%' {
            if let (Some(high), Some(low)) = (hex(i + 1), hex(i + 2)) {
                out.push((high * 16 + low) as u8);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    Some(out)
}

/// `decodeURIComponent(text)`; `None` where JavaScript throws `URIError: URI malformed`.
fn decode_uri_component(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let hex_pair = |at: usize| -> Option<u8> {
        if bytes.get(at) != Some(&b'%') {
            return None;
        }
        let high = (*bytes.get(at + 1)? as char).to_digit(16)?;
        let low = (*bytes.get(at + 2)? as char).to_digit(16)?;
        Some((high * 16 + low) as u8)
    };
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] != b'%' {
            out.push(bytes[i]);
            i += 1;
            continue;
        }
        let first = hex_pair(i)?;
        i += 3;
        if first < 0x80 {
            out.push(first);
            continue;
        }
        let length = match first {
            0xc0..=0xdf => 2,
            0xe0..=0xef => 3,
            0xf0..=0xf7 => 4,
            _ => return None,
        };
        let mut sequence = vec![first];
        for _ in 1..length {
            let next = hex_pair(i)?;
            if next & 0xc0 != 0x80 {
                return None;
            }
            sequence.push(next);
            i += 3;
        }
        // overlong forms, surrogates and values above U+10FFFF are malformed, as in V8
        std::str::from_utf8(&sequence).ok()?;
        out.extend(sequence);
    }
    String::from_utf8(out).ok()
}

/// `fileURLToPath(url)` on POSIX, for a `url` that starts with `file:`. An `Err` carries the message of the
/// error Node throws.
pub fn file_url_to_path(url: &str) -> Result<String, Error> {
    let invalid = || Error::new("Invalid URL");
    // The URL parser drops leading and trailing C0 controls and spaces, and every tab and newline.
    let cleaned: String = url
        .trim_matches(|c: char| c <= '\u{20}')
        .chars()
        .filter(|c| !matches!(c, '\t' | '\n' | '\r'))
        .collect();
    let Some(rest) = cleaned.strip_prefix("file:") else {
        return Err(invalid());
    };
    let chars: Vec<char> = rest.chars().collect();
    let slash = |c: Option<&char>| matches!(c, Some('/' | '\\'));
    let mut at = 0;
    let mut host = String::new();
    let mut buffer = String::new();
    // file state, file slash state, file host state
    if slash(chars.first()) && slash(chars.get(1)) {
        at = 2;
        while at < chars.len() && !matches!(chars[at], '/' | '\\' | '?' | '#') {
            buffer.push(chars[at]);
            at += 1;
        }
        if is_windows_drive_letter(&buffer) {
            // the drive letter is the start of the path
        } else {
            if !buffer.is_empty() {
                if !valid_file_host(&buffer) {
                    return Err(invalid());
                }
                let decoded = percent_decode(&buffer).unwrap_or_default();
                host = String::from_utf8_lossy(&decoded).to_lowercase();
                if host == "localhost" {
                    host.clear();
                }
                buffer.clear();
            }
            // path start state
            if slash(chars.get(at)) {
                at += 1;
            }
        }
    } else if slash(chars.first()) {
        at = 1;
    }
    // path state
    let mut segments: Vec<String> = Vec::new();
    loop {
        let c = chars.get(at).copied();
        let ends_path = matches!(c, None | Some('?' | '#'));
        if ends_path || matches!(c, Some('/' | '\\')) {
            if is_double_dot(&buffer) {
                let keeps_drive = segments.len() == 1
                    && matches!(segments[0].as_bytes(), [letter, b':'] if letter.is_ascii_alphabetic());
                if !keeps_drive {
                    segments.pop();
                }
                if ends_path {
                    segments.push(String::new());
                }
            } else if is_single_dot(&buffer) {
                if ends_path {
                    segments.push(String::new());
                }
            } else {
                if segments.is_empty() && is_windows_drive_letter(&buffer) {
                    buffer.replace_range(1..2, ":");
                }
                segments.push(std::mem::take(&mut buffer));
            }
            buffer.clear();
            if ends_path {
                break;
            }
        } else if let Some(c) = c {
            buffer.push(c);
        }
        at += 1;
    }
    if !host.is_empty() {
        return Err(Error::new(
            "File URL host must be \"localhost\" or empty on linux",
        ));
    }
    let pathname: String = segments
        .iter()
        .map(|segment| format!("/{segment}"))
        .collect();
    let bytes = pathname.as_bytes();
    for n in 0..bytes.len() {
        if bytes[n] == b'%'
            && bytes.get(n + 1) == Some(&b'2')
            && bytes.get(n + 2).is_some_and(|b| b | 0x20 == b'f')
        {
            return Err(Error::new(
                "File URL path must not include encoded / characters",
            ));
        }
    }
    // The parser percent-encodes some characters of the path and `decodeURIComponent` gives them back: only
    // the escapes the URL itself spells are left to decode.
    decode_uri_component(&pathname).ok_or_else(|| Error::new("URI malformed"))
}

// ─── The language ─────────────────────────────────────────────────────────────────────────────────

/// `JSON.parse(text)` for a `text` that starts with `"`: the string, or the message of V8's `SyntaxError`.
pub fn json_parse_string(text: &str) -> Result<String, Error> {
    let at = |position: usize| format!("at position {position} (line 1 column {})", position + 1);
    let chars: Vec<char> = text.chars().collect();
    let mut units: Vec<u16> = Vec::new();
    // `position` counts UTF-16 units, `i` characters.
    let mut position = 1;
    let mut i = 1;
    loop {
        let Some(&c) = chars.get(i) else {
            return Err(Error::new(format!(
                "Unterminated string in JSON {}",
                at(position)
            )));
        };
        if c == '"' {
            i += 1;
            position += 1;
            break;
        }
        if c < '\u{20}' {
            return Err(Error::new(format!(
                "Bad control character in string literal in JSON {}",
                at(position)
            )));
        }
        if c != '\\' {
            let mut pair = [0u16; 2];
            units.extend_from_slice(c.encode_utf16(&mut pair));
            i += 1;
            position += c.len_utf16();
            continue;
        }
        let Some(&escape) = chars.get(i + 1) else {
            return Err(Error::new("Unexpected end of JSON input"));
        };
        i += 2;
        position += 2;
        let unit = match escape {
            '"' => u16::from(b'"'),
            '\\' => u16::from(b'\\'),
            '/' => u16::from(b'/'),
            'b' => 0x08,
            'f' => 0x0c,
            'n' => 0x0a,
            'r' => 0x0d,
            't' => 0x09,
            'u' => {
                let mut value: u32 = 0;
                for _ in 0..4 {
                    let Some(digit) = chars.get(i).and_then(|c| c.to_digit(16)) else {
                        return Err(Error::new(format!(
                            "Bad Unicode escape in JSON {}",
                            at(position)
                        )));
                    };
                    value = value * 16 + digit;
                    i += 1;
                    position += 1;
                }
                value as u16
            }
            _ => {
                return Err(Error::new(format!(
                    "Bad escaped character in JSON {}",
                    at(position - 1)
                )));
            }
        };
        units.push(unit);
    }
    let mut line = 1;
    let mut column = position + 1;
    while let Some(&c) = chars.get(i) {
        match c {
            ' ' | '\t' | '\r' => column += 1,
            '\n' => {
                line += 1;
                column = 1;
            }
            _ => {
                return Err(Error::new(format!(
                "Unexpected non-whitespace character after JSON at position {position} (line {line} column {column})"
            )));
            }
        }
        i += 1;
        position += 1;
    }
    Ok(String::from_utf16_lossy(&units))
}

/// `Number(text)` for a string.
pub fn js_number(text: &str) -> f64 {
    let text = js_trim(text);
    if text.is_empty() {
        return 0.0;
    }
    let radix = |digits: &str, radix: u32| -> f64 {
        if digits.is_empty() {
            return f64::NAN;
        }
        let mut value = 0.0;
        for c in digits.chars() {
            match c.to_digit(radix) {
                Some(digit) => value = value * f64::from(radix) + f64::from(digit),
                None => return f64::NAN,
            }
        }
        value
    };
    for (prefixes, base) in [(["0x", "0X"], 16), (["0o", "0O"], 8), (["0b", "0B"], 2)] {
        for prefix in prefixes {
            if let Some(digits) = text.strip_prefix(prefix) {
                return radix(digits, base);
            }
        }
    }
    let unsigned = text.strip_prefix(['+', '-']).unwrap_or(text);
    if unsigned == "Infinity" {
        return if text.starts_with('-') {
            f64::NEG_INFINITY
        } else {
            f64::INFINITY
        };
    }
    // StrDecimalLiteral: digits [. [digits]] [exponent] | . digits [exponent]
    let bytes = unsigned.as_bytes();
    let mut i = 0;
    let digits = |i: &mut usize| {
        let start = *i;
        while *i < bytes.len() && bytes[*i].is_ascii_digit() {
            *i += 1;
        }
        *i - start
    };
    let whole = digits(&mut i);
    let mut fraction = 0;
    if bytes.get(i) == Some(&b'.') {
        i += 1;
        fraction = digits(&mut i);
    }
    if whole + fraction == 0 {
        return f64::NAN;
    }
    if matches!(bytes.get(i), Some(b'e' | b'E')) {
        i += 1;
        if matches!(bytes.get(i), Some(b'+' | b'-')) {
            i += 1;
        }
        if digits(&mut i) == 0 {
            return f64::NAN;
        }
    }
    if i != bytes.len() {
        return f64::NAN;
    }
    text.parse::<f64>().unwrap_or(f64::NAN)
}

/// The delay `setTimeout(fn, ms)` waits: Node turns a delay below 1 ms, above 2^31 - 1 ms or `NaN` into 1 ms.
pub fn timer_delay(ms: f64) -> Duration {
    const TIMEOUT_MAX: f64 = 2_147_483_647.0;
    if (1.0..=TIMEOUT_MAX).contains(&ms) {
        Duration::from_secs_f64(ms / 1000.0)
    } else {
        Duration::from_millis(1)
    }
}

// ─── node:os, node:fs ─────────────────────────────────────────────────────────────────────────────

/// `os.tmpdir()`: the first of `TMPDIR`, `TMP` and `TEMP` that is set and not empty, else `/tmp`, without a
/// trailing slash.
pub fn tmpdir() -> String {
    let mut dir = ["TMPDIR", "TMP", "TEMP"]
        .iter()
        .filter_map(std::env::var_os)
        .map(|value| value.to_string_lossy().into_owned())
        .find(|value| !value.is_empty())
        .unwrap_or_else(|| "/tmp".to_string());
    if dir.len() > 1 && dir.ends_with('/') {
        dir.pop();
    }
    dir
}

/// `mkdtemp(prefix)`: a new directory `<prefix>` plus six random characters, for its owner only.
pub fn mkdtemp(prefix: &str) -> Result<String, Error> {
    const ALPHABET: &[u8] = b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";
    for _ in 0..100 {
        // A fresh `RandomState` has fresh random keys: its hasher is the random source std offers.
        let mut seed = std::collections::hash_map::RandomState::new()
            .build_hasher()
            .finish();
        let mut path = prefix.to_string();
        for _ in 0..6 {
            path.push(ALPHABET[(seed % ALPHABET.len() as u64) as usize] as char);
            seed /= ALPHABET.len() as u64;
        }
        #[cfg_attr(not(unix), allow(unused_mut))]
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        match builder.create(&path) {
            Ok(()) => return Ok(path),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => {
                return Err(Error::new(node_fs_error(
                    &error,
                    "mkdtemp",
                    &format!("{prefix}XXXXXX"),
                )))
            }
        }
    }
    Err(Error::new(format!(
        "EEXIST: file already exists, mkdtemp '{prefix}XXXXXX'"
    )))
}

/// `rm(path, { recursive: true, force: true })`.
pub fn rm_recursive(path: &str) -> Result<(), Error> {
    let result = match fs::symlink_metadata(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => Err(error),
        Ok(meta) if meta.is_dir() => fs::remove_dir_all(path),
        Ok(_) => fs::remove_file(path),
    };
    match result {
        Err(error) if error.kind() != io::ErrorKind::NotFound => {
            Err(Error::new(node_fs_error(&error, "rm", path)))
        }
        _ => Ok(()),
    }
}

/// The message of a `cp` error of Node (a `SystemError`): `<what>: cp returned <code> (<detail>) <path>`.
fn cp_error(what: &str, code: &str, detail: &str, path: &str) -> Error {
    Error::new(format!("{what}: cp returned {code} ({detail}) {path}"))
}

#[cfg(unix)]
fn identity(meta: &fs::Metadata) -> (u64, u64) {
    use std::os::unix::fs::MetadataExt;
    (meta.ino(), meta.dev())
}

#[cfg(not(unix))]
fn identity(_meta: &fs::Metadata) -> (u64, u64) {
    (0, 0)
}

/// `areIdentical`: the same inode on the same device.
fn are_identical(src: &fs::Metadata, dest: &fs::Metadata) -> bool {
    let (ino, dev) = identity(dest);
    ino != 0 && dev != 0 && (ino, dev) == identity(src)
}

/// `isSrcSubdir`: is `dest` at or below `src`, by the text of the resolved paths?
fn is_src_subdir(src: &str, dest: &str) -> bool {
    let parts = |path: &str| -> Vec<String> {
        path::resolve(&[path])
            .split('/')
            .filter(|part| !part.is_empty())
            .map(str::to_string)
            .collect()
    };
    let src = parts(src);
    let dest = parts(dest);
    src.iter()
        .enumerate()
        .all(|(i, part)| dest.get(i) == Some(part))
}

/// What `checkPaths` found: `None` when the filter refused the source.
type Checked = Option<(fs::Metadata, Option<fs::Metadata>)>;

fn check_paths(src: &str, dest: &str, filter: &dyn Fn(&str) -> bool) -> Result<Checked, Error> {
    if !filter(src) {
        return Ok(None);
    }
    // `dereference: true`: `stat`, which follows symbolic links
    let src_stat = fs::metadata(src).map_err(|e| Error::new(node_fs_error(&e, "stat", src)))?;
    let dest_stat = match fs::metadata(dest) {
        Ok(meta) => Some(meta),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(Error::new(node_fs_error(&error, "stat", dest))),
    };
    if let Some(dest_stat) = &dest_stat {
        if are_identical(&src_stat, dest_stat) {
            return Err(cp_error(
                "Invalid src or dest",
                "EINVAL",
                "src and dest cannot be the same",
                dest,
            ));
        }
        if src_stat.is_dir() && !dest_stat.is_dir() {
            return Err(cp_error(
                "Cannot overwrite non-directory with directory",
                "EISDIR",
                &format!("cannot overwrite non-directory {dest} with directory {src}"),
                dest,
            ));
        }
        if !src_stat.is_dir() && dest_stat.is_dir() {
            return Err(cp_error(
                "Cannot overwrite directory with non-directory",
                "ENOTDIR",
                &format!("cannot overwrite directory {dest} with non-directory {src}"),
                dest,
            ));
        }
    }
    if src_stat.is_dir() && is_src_subdir(src, dest) {
        return Err(cp_error(
            "Invalid src or dest",
            "EINVAL",
            &format!("cannot copy {src} to a subdirectory of self {dest}"),
            dest,
        ));
    }
    Ok(Some((src_stat, dest_stat)))
}

/// `checkParentPaths`: no parent of `dest` may be `src` itself (by inode, so through links too).
fn check_parent_paths(src: &str, src_stat: &fs::Metadata, dest: &str) -> Result<(), Error> {
    let src_parent = path::resolve(&[&path::dirname(src)]);
    let mut dest = dest.to_string();
    loop {
        let dest_parent = path::resolve(&[&path::dirname(&dest)]);
        if dest_parent == src_parent || dest_parent == "/" {
            return Ok(());
        }
        let dest_stat = match fs::metadata(&dest_parent) {
            Ok(meta) => meta,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(Error::new(node_fs_error(&error, "stat", &dest_parent))),
        };
        if are_identical(src_stat, &dest_stat) {
            return Err(cp_error(
                "Invalid src or dest",
                "EINVAL",
                &format!("cannot copy {src} to a subdirectory of self {dest}"),
                &dest,
            ));
        }
        dest = dest_parent;
    }
}

#[cfg(unix)]
fn mode_of(meta: &fs::Metadata) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    meta.permissions().mode() & 0o7777
}

#[cfg(unix)]
fn set_mode(path: &str, mode: u32) -> Result<(), Error> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(mode))
        .map_err(|e| Error::new(node_fs_error(&e, "chmod", path)))
}

#[cfg(not(unix))]
fn mode_of(_meta: &fs::Metadata) -> u32 {
    0
}

#[cfg(not(unix))]
fn set_mode(_path: &str, _mode: u32) -> Result<(), Error> {
    Ok(())
}

/// What kind of file `cp` cannot copy, when it is one.
#[cfg(unix)]
fn uncopyable(meta: &fs::Metadata) -> Option<(&'static str, &'static str)> {
    use std::os::unix::fs::FileTypeExt;
    let kind = meta.file_type();
    if kind.is_file() || kind.is_char_device() || kind.is_block_device() {
        None
    } else if kind.is_socket() {
        Some(("Cannot copy a socket file", "cannot copy a socket file"))
    } else if kind.is_fifo() {
        Some(("Cannot copy a FIFO pipe", "cannot copy a FIFO pipe"))
    } else {
        Some((
            "Cannot copy an unknown file type",
            "cannot copy an unknown file type",
        ))
    }
}

#[cfg(not(unix))]
fn uncopyable(meta: &fs::Metadata) -> Option<(&'static str, &'static str)> {
    if meta.is_file() {
        None
    } else {
        Some((
            "Cannot copy an unknown file type",
            "cannot copy an unknown file type",
        ))
    }
}

enum CopyStep {
    /// `checkPaths` then `getStatsForCopy` of one directory entry.
    Entry(String, String),
    /// `setDestMode` of a directory `cp` made, once its entries are copied.
    Mode(String, u32),
}

/// `getStatsForCopy` and what it calls, for one source. Directories push their entries on `steps`.
fn copy_one(
    dest_stat: Option<&fs::Metadata>,
    src: &str,
    dest: &str,
    steps: &mut Vec<CopyStep>,
) -> Result<(), Error> {
    let src_stat = fs::metadata(src).map_err(|e| Error::new(node_fs_error(&e, "stat", src)))?;
    if src_stat.is_dir() {
        // onDir, mkDirAndCopy, copyDir
        if dest_stat.is_none() {
            fs::create_dir(dest).map_err(|e| Error::new(node_fs_error(&e, "mkdir", dest)))?;
            steps.push(CopyStep::Mode(dest.to_string(), mode_of(&src_stat)));
        }
        let entries =
            fs::read_dir(src).map_err(|e| Error::new(node_fs_error(&e, "opendir", src)))?;
        let mut names: Vec<String> = Vec::new();
        for entry in entries {
            let entry = entry.map_err(|e| Error::new(node_fs_error(&e, "scandir", src)))?;
            names.push(entry.file_name().to_string_lossy().into_owned());
        }
        // The stack gives the entries back in the order the directory listed them.
        for name in names.iter().rev() {
            steps.push(CopyStep::Entry(
                path::join(&[src, name]),
                path::join(&[dest, name]),
            ));
        }
        return Ok(());
    }
    if let Some((what, detail)) = uncopyable(&src_stat) {
        return Err(cp_error(what, "EINVAL", &format!("{detail}: {dest}"), dest));
    }
    // onFile: `force` is on by default, so a file that is there is replaced
    if dest_stat.is_some() {
        fs::remove_file(dest).map_err(|e| Error::new(node_fs_error(&e, "unlink", dest)))?;
    }
    fs::copy(src, dest).map_err(|e| {
        let text = node_fs_error(&e, "copyfile", src);
        Error::new(format!("{text} -> '{dest}'"))
    })?;
    set_mode(dest, mode_of(&src_stat))
}

/// `cp(src, dest, { recursive: true, dereference: true, filter })`: copy a tree, following symbolic links,
/// leaving out what `filter` refuses. An `Err` carries the message of the error Node rejects with.
pub fn cp(src: &str, dest: &str, filter: &dyn Fn(&str) -> bool) -> Result<(), Error> {
    let Some((src_stat, dest_stat)) = check_paths(src, dest, filter)? else {
        return Ok(());
    };
    check_parent_paths(src, &src_stat, dest)?;
    // checkParentDir
    let dest_parent = path::dirname(dest);
    match fs::metadata(&dest_parent) {
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            fs::create_dir_all(&dest_parent)
                .map_err(|e| Error::new(node_fs_error(&e, "mkdir", &dest_parent)))?;
        }
        Err(error) => return Err(Error::new(node_fs_error(&error, "stat", &dest_parent))),
    }
    // Node recurses per directory; a list of steps does the same work in the same order without the depth.
    let mut steps: Vec<CopyStep> = Vec::new();
    copy_one(dest_stat.as_ref(), src, dest, &mut steps)?;
    while let Some(step) = steps.pop() {
        match step {
            CopyStep::Mode(path, mode) => set_mode(&path, mode)?,
            CopyStep::Entry(src, dest) => {
                if let Some((_, dest_stat)) = check_paths(&src, &dest, filter)? {
                    copy_one(dest_stat.as_ref(), &src, &dest, &mut steps)?;
                }
            }
        }
    }
    Ok(())
}
