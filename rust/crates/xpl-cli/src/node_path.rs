//! The functions of `node:path` the CLI uses, on `&str`, with Node's results (PORTING.md, "The command
//! interface"): paths are printed and stored, so they keep the form xpl has always given them.
//!
//! `std::path` does not do: `Path::join` keeps `..` and `.`, there is no `relative`, and `resolve` in Node
//! is pure text (it never asks the file system). Paths in the CLI are `String`: they are printed, compared
//! and cut as text.
//!
//! This is the POSIX flavour (`path.posix`). A Windows build needs the `win32` flavour here, and nowhere else.

/// `path.sep`.
pub const SEP: &str = "/";

/// The segments of `path` without `.` and empty ones, with `..` resolved. `..` above the start is kept when
/// `allow_above_root`, else dropped (`normalizeString` in Node).
fn normalize_string(path: &str, allow_above_root: bool) -> String {
    let mut out: Vec<&str> = Vec::new();
    for segment in path.split('/') {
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

/// `path.isAbsolute(path)`.
pub fn is_absolute(path: &str) -> bool {
    path.starts_with('/')
}

/// `path.normalize(path)`.
pub fn normalize(path: &str) -> String {
    if path.is_empty() {
        return ".".to_string();
    }
    let absolute = is_absolute(path);
    let trailing = path.ends_with('/');
    let mut out = normalize_string(path, !absolute);
    if out.is_empty() {
        if absolute {
            return "/".to_string();
        }
        return if trailing { "./" } else { "." }.to_string();
    }
    if trailing {
        out.push('/');
    }
    if absolute {
        format!("/{out}")
    } else {
        out
    }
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

/// `path.resolve(base, path)`: `path` when it is absolute, else `path` under `base`; `.` and `..` are
/// resolved as text. `base` is absolute in every call the CLI makes (the working directory of the `Io`, the
/// root); a relative `base` goes under the working directory of the process, as in Node.
pub fn resolve(base: &str, path: &str) -> String {
    let mut resolved = String::new();
    for part in [path, base] {
        if part.is_empty() {
            continue;
        }
        resolved = if resolved.is_empty() {
            part.to_string()
        } else {
            format!("{part}/{resolved}")
        };
        if is_absolute(part) {
            break;
        }
    }
    if !is_absolute(&resolved) {
        let cwd = std::env::current_dir()
            .map(|dir| dir.to_string_lossy().into_owned())
            .unwrap_or_default();
        resolved = format!("{cwd}/{resolved}");
    }
    let out = normalize_string(&resolved, false);
    format!("/{out}")
}

/// `path.dirname(path)`.
pub fn dirname(path: &str) -> String {
    if path.is_empty() {
        return ".".to_string();
    }
    let bytes = path.as_bytes();
    let has_root = bytes[0] == b'/';
    let mut end = None;
    let mut matched_slash = true;
    for i in (1..bytes.len()).rev() {
        if bytes[i] == b'/' {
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
        None => if has_root { "/" } else { "." }.to_string(),
        Some(1) if has_root => "//".to_string(),
        Some(end) => path[..end].to_string(),
    }
}

/// `path.basename(path)`.
pub fn basename(path: &str) -> &str {
    let trimmed = path.trim_end_matches('/');
    match trimmed.rfind('/') {
        Some(slash) => &trimmed[slash + 1..],
        None => trimmed,
    }
}

/// `path.relative(from, to)`.
pub fn relative(from: &str, to: &str) -> String {
    if from == to {
        return String::new();
    }
    let from = resolve("", from);
    let to = resolve("", to);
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
