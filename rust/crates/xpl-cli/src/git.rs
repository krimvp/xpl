//! Port of `packages/cli/src/git.ts`.
//!
//! Git for `xpl change` and base anchors: resolving revisions to full SHAs, the files and hunks of a diff between two
//! commits (`git diff --name-status -M` and `git diff -U0`), and reading a file at a commit (`git show <sha>:<path>`).
//! Every path is relative to the xpl root (`--relative`, `./<path>`), so a root below the git top level works.
//! Read-only: never writes to the repository.
//!
//! Git is the `git` on the PATH, started with an argument list and never through a shell. Its environment is
//! the one of this process (TypeScript reads `process.env` here, not the `env` of the context), or
//! `GitOptions::env` when the caller gives one.

use std::process::{Command, Stdio};
use std::sync::LazyLock;

use regex::Regex;
use xpl_core::util::{cmp, js_trim};
use xpl_core::{ChangeHunk, ChangeRecord, ChangeStatus, ChangedFile};
use xpl_indexer::files::read_utf8;
use xpl_indexer::GitOptions;

use crate::errors::{CliError, CliResult};

const MAX_BUFFER: usize = 512 * 1024 * 1024;

/// Never write git's index lock just to answer a read-only question; never ask for credentials.
fn git_env(command: &mut Command, env: Option<&Vec<(String, String)>>) {
    if let Some(env) = env {
        command.env_clear().envs(env.iter().map(|(k, v)| (k, v)));
    }
    command
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0");
}

/// Runs git in `cwd`: stdout, or a `CliError` with git's own message.
fn run_git(cwd: &str, args: &[&str], options: &GitOptions) -> CliResult<String> {
    let failed = |message: &str| {
        CliError::new(format!(
            "git {} failed: {}",
            args.first().copied().unwrap_or(""),
            message.split('\n').next().unwrap_or("")
        ))
    };
    let mut command = Command::new("git");
    command
        .args(&options.args)
        .args(args)
        .current_dir(cwd)
        .stdin(Stdio::null());
    git_env(&mut command, options.env.as_ref());
    let output = match command.output() {
        Ok(output) => output,
        // what Node says when the program cannot be started
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err(failed("spawn git ENOENT"))
        }
        Err(error) => return Err(failed(&format!("spawn git {error}"))),
    };
    if output.status.success() && output.stdout.len() <= MAX_BUFFER {
        return Ok(read_utf8(&output.stdout));
    }
    let stderr = read_utf8(&output.stderr);
    let stderr = js_trim(&stderr);
    if !stderr.is_empty() {
        return Err(failed(stderr));
    }
    if output.stdout.len() > MAX_BUFFER {
        return Err(failed("stdout maxBuffer length exceeded"));
    }
    // `error.message` of Node's `execFile`: the command line
    let mut line = vec!["git"];
    line.extend(options.args.iter().map(String::as_str));
    line.extend(args);
    Err(failed(&format!("Command failed: {}", line.join(" "))))
}

/// True when `root` is inside a git work tree.
pub fn is_git_work_tree(root: &str) -> bool {
    run_git(
        root,
        &["rev-parse", "--is-inside-work-tree"],
        &GitOptions::default(),
    )
    .is_ok_and(|out| js_trim(&out) == "true")
}

/// A full commit SHA (SHA-1 or SHA-256).
pub static FULL_SHA: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[0-9a-f]{40}(?:[0-9a-f]{24})?$").expect("a valid pattern"));

/// The full SHA of a revision (`main`, `HEAD~2`, `2284ff0^`), or `None` when it names no commit.
pub fn resolve_commit(root: &str, rev: &str) -> Option<String> {
    if rev.is_empty() || rev.starts_with('-') {
        return None;
    }
    let out = run_git(
        root,
        &[
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("{rev}^{{commit}}"),
        ],
        &GitOptions::default(),
    )
    .ok()?;
    let out = js_trim(&out);
    FULL_SHA.is_match(out).then(|| out.to_string())
}

/// The best common ancestor of two commits (`git merge-base`), for a `<a>...<b>` range.
pub fn merge_base(root: &str, a: &str, b: &str) -> Option<String> {
    let out = run_git(root, &["merge-base", a, b], &GitOptions::default()).ok()?;
    let out = js_trim(&out);
    FULL_SHA.is_match(out).then(|| out.to_string())
}

/// Text of `path` (relative to `root`) at `commit`, or `None` when it cannot be read (no git, no such file at that
/// commit). Synchronous, because anchors resolve synchronously; `TextCache` memoises it. Only full SHAs are accepted:
/// the commit comes from an explainer file, and anything else could be read by git as an option.
pub fn git_show_reader(
    root: &str,
    options: GitOptions,
) -> impl Fn(&str, &str) -> Option<String> + Send + Sync {
    let root = root.to_string();
    move |commit: &str, path: &str| {
        if !FULL_SHA.is_match(commit) {
            return None;
        }
        if path.is_empty()
            || path.contains('\0')
            || path.starts_with('/')
            || path.split('/').any(|part| part == "..")
        {
            return None;
        }
        let mut command = Command::new("git");
        command
            .args(&options.args)
            .args(["show", &format!("{commit}:./{path}")])
            .current_dir(&root)
            .stdin(Stdio::null())
            .stderr(Stdio::null());
        git_env(&mut command, options.env.as_ref());
        let output = command.output().ok()?;
        if !output.status.success() || output.stdout.len() > MAX_BUFFER {
            return None;
        }
        Some(read_utf8(&output.stdout))
    }
}

// ─── Diffs ──────────────────────────────────────────────────────────────────────────────────────

/// Options every diff here uses: renames found, plain output whatever the user's git config says.
const DIFF_OPTIONS: [&str; 8] = [
    "-c",
    "core.quotepath=off",
    "diff",
    "-M",
    "--no-color",
    "--no-ext-diff",
    "--no-textconv",
    "--relative",
];

/// One entry of `git diff --name-status -z`: status letter and paths.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NameStatus {
    pub status: ChangeStatus,
    pub path: String,
    pub old_path: Option<String>,
}

/// Parses `git diff --name-status -z` output: `M\0path\0`, `R087\0old\0new\0`, ...
pub fn parse_name_status(out: &str) -> Vec<NameStatus> {
    let parts: Vec<&str> = out.split('\0').collect();
    let mut entries = Vec::new();
    let mut i = 0;
    let next = |i: &mut usize| {
        let part = parts.get(*i).copied().unwrap_or("");
        *i += 1;
        part
    };
    while i < parts.len() {
        let code = next(&mut i);
        if code.is_empty() {
            continue;
        }
        let letter = code.chars().next();
        if letter == Some('R') || letter == Some('C') {
            let old_path = next(&mut i);
            let path = next(&mut i);
            // a copy leaves its source in place: for the change it is a new file
            entries.push(if letter == Some('R') {
                NameStatus {
                    status: ChangeStatus::Renamed,
                    path: path.to_string(),
                    old_path: Some(old_path.to_string()),
                }
            } else {
                NameStatus {
                    status: ChangeStatus::Added,
                    path: path.to_string(),
                    old_path: None,
                }
            });
            continue;
        }
        let path = next(&mut i);
        let status = match letter {
            Some('A') => ChangeStatus::Added,
            Some('D') => ChangeStatus::Deleted,
            _ => ChangeStatus::Modified,
        };
        entries.push(NameStatus {
            status,
            path: path.to_string(),
            old_path: None,
        });
    }
    entries
}

/// A C-style quoted path from a diff header (`"a/sp\303\251cial"`), unquoted; unquoted paths pass through.
///
/// TypeScript walks the text by UTF-16 unit, so a character outside the BMP between the quotes comes out as
/// two U+FFFD (each half of the pair is encoded alone). That is reproduced.
pub fn unquote_path(text: &str) -> String {
    if !text.starts_with('"') || !text.ends_with('"') || text.len() < 2 {
        return text.to_string();
    }
    let body: Vec<u16> = text[1..text.len() - 1].encode_utf16().collect();
    let mut bytes: Vec<u8> = Vec::new();
    let mut i = 0;
    while i < body.len() {
        let unit = body[i];
        if unit != u16::from(b'\\') {
            // `Buffer.from(ch, "utf8")` of one unit: half of a surrogate pair is U+FFFD
            match char::from_u32(u32::from(unit)) {
                Some(ch) => bytes.extend(ch.encode_utf8(&mut [0; 4]).bytes()),
                None => bytes.extend("\u{FFFD}".bytes()),
            }
            i += 1;
            continue;
        }
        let next = body.get(i + 1).copied();
        let is_octal = |unit: &u16| (u16::from(b'0')..=u16::from(b'7')).contains(unit);
        if next.as_ref().is_some_and(is_octal) {
            // `body.slice(i + 1, i + 4)`, then `parseInt(octal, 8)`: the octal digits it starts with
            let octal = &body[i + 1..body.len().min(i + 4)];
            let value = octal
                .iter()
                .take_while(|unit| is_octal(unit))
                .fold(0u32, |value, unit| {
                    value * 8 + u32::from(*unit - u16::from(b'0'))
                });
            // a byte array keeps the low 8 bits
            bytes.push((value & 0xff) as u8);
            i += octal.len();
        } else {
            let byte = match next.and_then(|unit| u8::try_from(unit).ok()) {
                Some(b'n') => 10,
                Some(b't') => 9,
                Some(b'r') => 13,
                Some(b'b') => 8,
                Some(b'f') => 12,
                Some(b'v') => 11,
                Some(b'a') => 7,
                // `next.charCodeAt(0)`: the low 8 bits of the unit; nothing after the backslash is NaN, so 0
                _ => next.map_or(0, |unit| (unit & 0xff) as u8),
            };
            bytes.push(byte);
            i += 1;
        }
        i += 1;
    }
    read_utf8(&bytes)
}

/// One file of a `git diff -U0` patch: the paths its headers name, and its hunks.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PatchSection {
    pub old_path: Option<String>,
    pub new_path: Option<String>,
    pub hunks: Vec<ChangeHunk>,
}

static HUNK: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^@@ -([0-9]+)(?:,([0-9]+))? \+([0-9]+)(?:,([0-9]+))? @@").expect("a valid pattern")
});

/// Parses the output of `git diff -U0 --src-prefix=a/ --dst-prefix=b/` into one section per file, in order.
pub fn parse_patch(out: &str) -> Vec<PatchSection> {
    let mut sections: Vec<PatchSection> = Vec::new();
    let mut in_hunks = false;
    let strip = |raw: &str, prefix: &str| -> Option<String> {
        let path = unquote_path(js_trim(raw));
        if path == "/dev/null" {
            return None;
        }
        Some(match path.strip_prefix(prefix) {
            Some(rest) => rest.to_string(),
            None => path,
        })
    };
    // `Number(digits)`: a count too long for an integer does not happen in a diff
    let number = |digits: &str| digits.parse::<i64>().unwrap_or(i64::MAX);
    for line in out.split('\n') {
        if line.starts_with("diff --git ") {
            sections.push(PatchSection::default());
            in_hunks = false;
            continue;
        }
        let Some(current) = sections.last_mut() else {
            continue;
        };
        if let Some(hunk) = HUNK.captures(line) {
            in_hunks = true;
            let count = |group: usize| hunk.get(group).map_or(1, |m| number(m.as_str()));
            current.hunks.push(ChangeHunk {
                old_start: number(&hunk[1]),
                old_lines: count(2),
                new_start: number(&hunk[3]),
                new_lines: count(4),
            });
            continue;
        }
        if in_hunks {
            continue; // content lines; a removed "-- x" line reads "--- x" and is not a header
        }
        if let Some(rest) = line.strip_prefix("--- ") {
            if let Some(path) = strip(rest, "a/") {
                current.old_path = Some(path);
            }
        } else if let Some(rest) = line.strip_prefix("+++ ") {
            if let Some(path) = strip(rest, "b/") {
                current.new_path = Some(path);
            }
        } else if let Some(rest) = line.strip_prefix("rename from ") {
            current.old_path = Some(unquote_path(rest));
        } else if let Some(rest) = line.strip_prefix("rename to ") {
            current.new_path = Some(unquote_path(rest));
        }
    }
    sections
}

/// Joins the name-status entries with the hunks of their patch sections (by path, else by position).
pub fn join_diff(entries: &[NameStatus], sections: &[PatchSection]) -> Vec<ChangedFile> {
    let mut used = vec![false; sections.len()];
    let matches = |section: &PatchSection, entry: &NameStatus| -> bool {
        if entry.status == ChangeStatus::Deleted {
            section.old_path.as_deref() == Some(entry.path.as_str())
        } else {
            section.new_path.as_deref() == Some(entry.path.as_str())
                || (section.new_path.is_none()
                    && section.old_path.as_deref()
                        == Some(entry.old_path.as_deref().unwrap_or(&entry.path)))
        }
    };
    entries
        .iter()
        .enumerate()
        .map(|(i, entry)| {
            let mut at = sections
                .iter()
                .enumerate()
                .position(|(j, section)| !used[j] && matches(section, entry));
            if at.is_none() {
                // a binary file or a mode change has no path headers: the sections come in the same order as the entries
                if let Some(same) = sections.get(i) {
                    if !used[i] && same.new_path.is_none() && same.old_path.is_none() {
                        at = Some(i);
                    }
                }
            }
            if let Some(at) = at {
                used[at] = true;
            }
            ChangedFile {
                path: entry.path.clone(),
                status: entry.status,
                old_path: entry.old_path.clone(),
                hunks: at.map_or_else(Vec::new, |at| sections[at].hunks.clone()),
                excluded: None,
            }
        })
        .collect()
}

/// The change between two commits (full SHAs), as `Explainer.change` stores it.
pub fn compute_change(
    root: &str,
    base: &str,
    head: &str,
    options: Option<&GitOptions>,
) -> CliResult<ChangeRecord> {
    let default = GitOptions::default();
    let options = options.unwrap_or(&default);
    let mut names_args = DIFF_OPTIONS.to_vec();
    names_args.extend(["--name-status", "-z", base, head]);
    let mut patch_args = DIFF_OPTIONS.to_vec();
    patch_args.extend(["-U0", "--src-prefix=a/", "--dst-prefix=b/", base, head]);
    let names = run_git(root, &names_args, options)?;
    let patch = run_git(root, &patch_args, options)?;
    Ok(ChangeRecord {
        base: base.to_string(),
        head: head.to_string(),
        worktree: None,
        files: join_diff(&parse_name_status(&names), &parse_patch(&patch)),
    })
}

/// xpl's own folder: its guides and indexes are not the code a working-tree change is about.
const NOT_XPL: [&str; 3] = ["--", ".", ":(exclude).explainer"];

/// The files the working tree changed since `base` (a full SHA), outside `.explainer/`: `git diff -M <base>` for what
/// git tracks, and each
/// untracked file `is_indexed` keeps (untracked files git does not ignore, `git ls-files --others --exclude-standard`)
/// as added, with one hunk for all of its lines. Git is only read: no `git add -N`, no temporary index. So a file
/// moved without `git mv` is a deleted and an added file, not a rename. Sorted by path, as git sorts a diff.
pub fn worktree_files(
    root: &str,
    base: &str,
    is_indexed: &dyn Fn(&str) -> bool,
    line_count: &dyn Fn(&str) -> Option<i64>,
) -> CliResult<Vec<ChangedFile>> {
    let options = GitOptions::default();
    let mut names_args = DIFF_OPTIONS.to_vec();
    names_args.extend(["--name-status", "-z", base]);
    names_args.extend(NOT_XPL);
    let mut patch_args = DIFF_OPTIONS.to_vec();
    patch_args.extend(["-U0", "--src-prefix=a/", "--dst-prefix=b/", base]);
    patch_args.extend(NOT_XPL);
    let names = run_git(root, &names_args, &options)?;
    let patch = run_git(root, &patch_args, &options)?;
    let others = run_git(
        root,
        &[
            "-c",
            "core.quotepath=off",
            "ls-files",
            "--others",
            "--exclude-standard",
            "-z",
        ],
        &options,
    )?;
    let mut files = join_diff(&parse_name_status(&names), &parse_patch(&patch));
    for path in others.split('\0') {
        if path.is_empty() || !is_indexed(path) {
            continue;
        }
        let lines = line_count(path).unwrap_or(0);
        files.push(ChangedFile {
            path: path.to_string(),
            status: ChangeStatus::Added,
            old_path: None,
            hunks: if lines > 0 {
                vec![ChangeHunk {
                    old_start: 0,
                    old_lines: 0,
                    new_start: 1,
                    new_lines: lines,
                }]
            } else {
                Vec::new()
            },
            excluded: None,
        });
    }
    files.sort_by(|a, b| cmp(&a.path, &b.path));
    Ok(files)
}

/// Lines of a text as git counts them in a hunk: a last line without a newline counts; an empty text has none.
pub fn git_line_count(text: &str) -> i64 {
    if text.is_empty() {
        return 0;
    }
    text.split('\n').count() as i64 - i64::from(text.ends_with('\n'))
}
