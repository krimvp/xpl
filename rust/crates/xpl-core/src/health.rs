//! Port of `packages/core/src/health.ts`.
//!
//! Health check (ARCHITECTURE.md §4.8): a quick list of classic problems in code nobody reads line by line, each
//! at a file and a line, with a severity, a plain explanation and a short fix. `xpl health` prints it.
//!
//! - `secret`: well-known key shapes, private key headers, JSON web tokens and connection URLs with a password,
//!   and literal values assigned to names like `password`, `secret`, `api_key` or `token` (long enough, mixed
//!   characters, not a placeholder or an environment lookup). A finding carries a masked `hint` (at most the first
//!   4 characters, then `…`), never the value.
//! - `browser-secret`: a variable with a prefix that build tools ship to the browser (`NEXT_PUBLIC_`, `VITE_`,
//!   `REACT_APP_`, `PUBLIC_`) holding a server key shape, or named like a secret (`SECRET`, `PRIVATE`,
//!   `PASSWORD`, `SERVICE_ROLE`). Browser keys that are public by design (`AIza…`, tokens without such a name)
//!   are left alone there.
//! - `env-file`: an indexed `.env` or `.env.<name>` file with values (example and template files excepted).
//! - `large-file`: a code file over `HEALTH_LARGE_FILE_LINES` lines.
//! - `unused-file`: a code file with symbols that no other file references (by the index) or names by path
//!   (`named_files`), and that is not an entry point (`ENTRY_STEMS`, `ENTRY_DIRS`, or a `main` its text declares:
//!   `entry_text`), a test, a config file or a type declaration file. A Go file is judged with its package.
//!   Marked `heuristic`; skipped when the index has no references or is pruned. A file without symbols (a list
//!   of re-exports, say) is never reported: imports through it resolve to the symbols it re-exports. Nor is a
//!   file whose language's analysis does not follow imports: a note says how many files xpl cannot tell about.
//!
//! Tests, fixtures, docs and examples (`SAMPLE_GLOBS`) hold fake secrets far more often than real ones: there,
//! key shapes are reported one severity lower and the guessing checks (assignments, tokens, URLs, `.env`, browser
//! variables) are skipped. The files are the index's, so its ignore rules apply. Pure: text comes through a
//! `TextCache`.
//!
//! # Where the Rust report differs (Rust only)
//!
//! One case: a hint is the start of the secret, cut by UTF-16 units as in TypeScript. A cut inside a
//! character above U+FFFF leaves half of it in JavaScript and leaves the character out here (PORTING.md,
//! Decision 4). Everything else is the same, the oddities included: `one_unit_repeated` and `entropy` count
//! as JavaScript does, and `key_shape_at` looks at the first match of each shape only.
//!
//! # The patterns with a look-behind or a back-reference (Rust only)
//!
//! Four TypeScript patterns need what the `regex` crate does not have. They are matched by hand here, which is
//! also what keeps a long line linear. Each note below says why the hand-written matcher finds the match the
//! JavaScript pattern finds; `tests/health.rs` compares them with Node on 2,595 made-up lines, each read as
//! code, as config, as JSON, as a sample and as an `.env` file.
//!
//! - The Google key ends with `(?![0-9A-Za-z_-])`: [`KeyShape::find`] takes each match of the fixed-length
//!   body in turn and keeps the first one that no key character follows.
//! - `URL_PASSWORD`, `QUOTED_ASSIGNMENT` and `BARE_ASSIGNMENT`: [`url_password`] and [`Assignments`].

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use indexmap::IndexMap;
use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::anchors::TextCache;
use crate::constants::TEST_FILE_GLOBS;
use crate::glob::matches_any_glob;
use crate::index_model::{base_name, dir_of, IndexModel};
use crate::languages::code_language_name;
use crate::schema::{
    AnalysisCapability, AnalysisStatus, FileLanguage, FilePath, IndexedFile, LanguageRefs, True,
};
use crate::string_enum;
use crate::util::{cmp, is_js_whitespace, js_trim, utf16_len, utf16_slice};

string_enum! {
    pub enum HealthSeverity {
        High = "high",
        Medium = "medium",
        Low = "low",
    }
}

string_enum! {
    pub enum HealthCheckKind {
        Secret = "secret",
        BrowserSecret = "browser-secret",
        EnvFile = "env-file",
        LargeFile = "large-file",
        UnusedFile = "unused-file",
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HealthFinding {
    pub check: HealthCheckKind,
    pub severity: HealthSeverity,
    pub file: FilePath,
    /// 1-based.
    pub line: i64,
    /// One line, never the secret value.
    pub title: String,
    pub explanation: String,
    pub fix: String,
    /// For a secret: at most its first 4 characters, then `…`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
    /// Set when the finding is a guess from incomplete facts (`unused-file`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub heuristic: Option<True>,
}

/// `HealthReport.counts`: TypeScript's `Record<HealthSeverity, number>`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HealthCounts {
    pub high: i64,
    pub medium: i64,
    pub low: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HealthReport {
    /// By severity (high first), then file and line.
    pub findings: Vec<HealthFinding>,
    pub counts: HealthCounts,
    /// Files whose text was read.
    pub files: i64,
    /// Checks that could not run, and why.
    pub notes: Vec<String>,
}

/// Code files longer than this are reported as `large-file`.
pub const HEALTH_LARGE_FILE_LINES: i64 = 1000;

const SEVERITIES: [HealthSeverity; 3] = [
    HealthSeverity::High,
    HealthSeverity::Medium,
    HealthSeverity::Low,
];

/// Test code, fixtures, docs and examples: fake secrets dominate there.
static SAMPLE_GLOBS: LazyLock<Vec<&'static str>> = LazyLock::new(|| {
    let mut globs: Vec<&'static str> = TEST_FILE_GLOBS.to_vec();
    globs.extend([
        "**/__tests*__/**", // `__tests_dts__`: type tests
        "**/fixtures/**",
        "**/__fixtures__/**",
        "**/testdata/**",
        "**/e2e/**",
        "**/docs/**",
        "**/examples/**",
        "**/example/**",
        "*.md",
        "*.mdx",
        "*.rst",
        "*.example",
        "*.sample",
        "*.template",
        "*.dist",
    ]);
    globs
});

// ─── Explanations ───────────────────────────────────────────────────────────────────────────────

struct Prose {
    explanation: &'static str,
    fix: &'static str,
}

const LEAK: Prose = Prose {
    explanation: "A key written into the code works for anyone who can read the code or its history, and code gets copied, shared and published.",
    fix: "Revoke the key and make a new one, then read it from an environment variable or a secret store, never from the code.",
};
const GUESS: Prose = Prose {
    explanation: "This looks like a password or key written into the code. Anyone who can read the code can use it.",
    fix: "If it is real, change it and read it from an environment variable or a secret store instead.",
};
const SAMPLE: Prose = Prose {
    explanation: "This file looks like test or example code, where keys are usually fake, but this one has the shape of a real key.",
    fix: "Check whether it is real. If it is, revoke it; use an obviously fake value in tests and examples.",
};
const BROWSER: Prose = Prose {
    explanation: "Variables with this prefix are copied into the code sent to every visitor's browser, so this secret is public.",
    fix: "Revoke the key, keep it only on the server under a name without the public prefix, and call the service from server code.",
};
const ENV_SECRETS: Prose = Prose {
    explanation: ".env files hold local settings and secrets, and are meant to stay on one machine. This one is in the project's files, so its values are shared with everyone who gets the code.",
    fix: "Add .env files to .gitignore, remove this one from the repository, change the secrets in it, and commit a .env.example with empty values instead.",
};
const ENV_SETTINGS: Prose = Prose {
    explanation: ".env files are meant to stay on one machine. This one holds only settings now, but secrets usually end up in it later.",
    fix: "Add .env files to .gitignore, remove this one from the repository, and commit a .env.example instead.",
};
const LARGE: Prose = Prose {
    explanation: "AI assistants and people both make more mistakes in very long files: changes land in the wrong place and the file is hard to review.",
    fix: "Split it into smaller files by what each part does.",
};
const UNUSED: Prose = Prose {
    explanation: "Nothing else in the project refers to this file or names its path, so it may be left over. This is a guess from the index: code loaded through an alias, a pattern, a framework or from outside the project is not seen.",
    fix: "Check whether anything still uses it, and delete it if nothing does.",
};

/// A finding: TypeScript's `{ check, severity, ...at, title, ...prose, hint? }`.
fn finding(
    check: HealthCheckKind,
    severity: HealthSeverity,
    file: &str,
    line: i64,
    title: String,
    prose: &Prose,
    hint: Option<String>,
) -> HealthFinding {
    HealthFinding {
        check,
        severity,
        file: file.to_string(),
        line,
        title,
        explanation: prose.explanation.to_string(),
        fix: prose.fix.to_string(),
        hint,
        heuristic: None,
    }
}

// ─── Secrets ────────────────────────────────────────────────────────────────────────────────────

/// JavaScript's `\s` as a character class of the `regex` crate, without the brackets: Unicode white space and
/// U+FEFF, but not U+0085 (`util::is_js_whitespace` is the same set).
const S: &str = r"\t\n\x0B\x0C\r \u{a0}\u{1680}\u{2000}-\u{200a}\u{2028}\u{2029}\u{202f}\u{205f}\u{3000}\u{feff}";

fn pattern(source: &str) -> Regex {
    // a pattern of this file that does not compile is a bug of this file, caught by every test
    #[allow(clippy::expect_used)]
    Regex::new(&source.replace("\\s", S)).expect("a fixed pattern")
}

struct KeyShape {
    re: Regex,
    /// The pattern ends with `(?![0-9A-Za-z_-])`.
    not_followed_by_key_character: bool,
    title: &'static str,
    severity: HealthSeverity,
    /// Server-only: a browser variable must never hold one (browser keys that are public by design are not).
    server: bool,
}

impl KeyShape {
    /// `shape.re.exec(line)?.[0]`: the first match in the line.
    fn find<'a>(&self, line: &'a str) -> Option<&'a str> {
        if !self.not_followed_by_key_character {
            return self.re.find(line).map(|found| found.as_str());
        }
        // The body has a fixed length and no choice in it, so at a start it matches in one way or not at all.
        // JavaScript tries the starts in order and takes the first where the body matches and the look-ahead
        // holds; so does this loop, which resumes one character after a match the look-ahead rejects.
        let bytes = line.as_bytes();
        let mut from = 0;
        while let Some(found) = self.re.find_at(line, from) {
            let more = bytes
                .get(found.end())
                .is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_' || *b == b'-');
            if !more {
                return Some(found.as_str());
            }
            // the match starts with an ASCII letter, so the next byte starts a character
            from = found.start() + 1;
        }
        None
    }
}

static KEY_SHAPES: LazyLock<Vec<KeyShape>> = LazyLock::new(|| {
    let shape =
        |source: &str, title: &'static str, severity: HealthSeverity, server: bool| KeyShape {
            re: pattern(source),
            not_followed_by_key_character: false,
            title,
            severity,
            server,
        };
    use HealthSeverity::{High, Medium};
    vec![
        shape(
            r"(?-u:\b)(?:AKIA|ASIA)[0-9A-Z]{16}(?-u:\b)",
            "AWS access key",
            High,
            true,
        ),
        shape(
            r"(?-u:\b)(?:sk|rk)_live_[0-9A-Za-z]{10,}",
            "Stripe live secret key",
            High,
            true,
        ),
        shape(
            r"(?-u:\b)(?:sk|rk)_test_[0-9A-Za-z]{10,}",
            "Stripe test secret key",
            Medium,
            true,
        ),
        shape(
            r"(?-u:\b)(?:ghp|gho|ghu|ghs|ghr)_[0-9A-Za-z]{36,}|(?-u:\b)github_pat_[0-9A-Za-z_]{22,}",
            "GitHub token",
            High,
            true,
        ),
        shape(
            r"(?-u:\b)xox[abposr]-[0-9A-Za-z-]{10,}",
            "Slack token",
            High,
            true,
        ),
        KeyShape {
            not_followed_by_key_character: true,
            ..shape(
                r"(?-u:\b)AIza[0-9A-Za-z_-]{35}",
                "Google API key",
                High,
                false,
            )
        },
        shape(
            r"(?-u:\b)sk-[0-9A-Za-z_-]{20,}",
            "Secret API key (sk-…)",
            High,
            true,
        ),
        shape(
            r"-----BEGIN (?:[A-Z0-9]+ )*PRIVATE KEY-----",
            "Private key",
            High,
            true,
        ),
    ]
});

static JWT: LazyLock<Regex> = LazyLock::new(|| {
    pattern(
        r#"(?:[:=]|=>)[\s]*["'`]?(eyJ[0-9A-Za-z_-]{10,}\.eyJ[0-9A-Za-z_-]{10,}\.[0-9A-Za-z_-]{10,})"#,
    )
});

/*
 * The name and scheme patterns below are linear in the line. Each starts only where a run of name (or scheme)
 * characters starts (the lookbehind), skips the run's leading digits, dots and dashes, and takes the rest of
 * the run whole (`(?=(…))\N`, an atomic group), so a match is tried once per run. Without that, a run of
 * 80,000 letters in a generated file was tried at each letter and scanned to its end each time: seconds per line.
 */

/// `[^\s"'`]`
fn is_quote(ch: char) -> bool {
    matches!(ch, '"' | '\'' | '`')
}

/// The end of the run of characters from `from` that `stop` does not name, and the character that ends it.
fn run_until(line: &str, from: usize, stop: impl Fn(char) -> bool) -> (usize, Option<char>) {
    match line[from..].char_indices().find(|(_, ch)| stop(*ch)) {
        Some((offset, ch)) => (from + offset, Some(ch)),
        None => (line.len(), None),
    }
}

/// `scheme://user:password@host`: the user and the password of the first one in the line.
///
/// TypeScript's
/// `/(?<![\w+.-])[+.-]*[a-z](?=([a-z0-9+.-]*))\1:\/\/([^\s:@/"'`]*):([^\s@/"'`]+)@[^\s"'`]/i`.
///
/// Why this finds the same match. Every character the pattern takes before `://` is a scheme character
/// (`[A-Za-z0-9+.-]`), and the atomic group takes all of them, so a match that reaches `://` at `p` covers a
/// run of scheme characters that ends at `p`. The look-behind rules out a start inside such a run, so the
/// start is the start of the whole run, and the character before it must not be `_` (the one look-behind
/// character that is no scheme character). After the leading `+.-` the next character must be a letter, and
/// only the whole of `[+.-]*` leads there. After `://` nothing can be matched in two ways either: the user
/// ends at the first character its class leaves out, which must be `:`, and the password at the first one
/// its class leaves out, which must be `@`. So each `://` gives one candidate, the candidates are in the order
/// of their starts, and the first that holds is JavaScript's match.
fn url_password(line: &str) -> Option<(&str, &str)> {
    let bytes = line.as_bytes();
    let scheme = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'.' | b'-');
    let mut from = 0;
    while let Some(found) = line[from..].find("://") {
        let at = from + found;
        from = at + 3;
        let mut start = at;
        while start > 0 && scheme(bytes[start - 1]) {
            start -= 1;
        }
        if start > 0 && bytes[start - 1] == b'_' {
            continue;
        }
        let mut letter = start;
        while letter < at && matches!(bytes[letter], b'+' | b'.' | b'-') {
            letter += 1;
        }
        if letter == at || !bytes[letter].is_ascii_alphabetic() {
            continue;
        }
        let user_from = at + 3;
        let (user_to, after_user) = run_until(line, user_from, |ch| {
            is_js_whitespace(ch) || is_quote(ch) || matches!(ch, ':' | '@' | '/')
        });
        if after_user != Some(':') {
            continue;
        }
        let password_from = user_to + 1;
        let (password_to, after_password) = run_until(line, password_from, |ch| {
            is_js_whitespace(ch) || is_quote(ch) || matches!(ch, '@' | '/')
        });
        if after_password != Some('@') || password_to == password_from {
            continue;
        }
        let host = line[password_to + 1..].chars().next();
        if host.is_some_and(|ch| !is_js_whitespace(ch) && !is_quote(ch)) {
            return Some((&line[user_from..user_to], &line[password_from..password_to]));
        }
    }
    None
}

/// `[\w$.-]`: a character of a name.
fn is_name_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'_' | b'$' | b'.' | b'-')
}

/// The end of `\s*` from `from`.
fn skip_space(line: &str, from: usize) -> usize {
    run_until(line, from, |ch| !is_js_whitespace(ch)).0
}

/// One match of `QUOTED_ASSIGNMENT` or `BARE_ASSIGNMENT`: the name (group 2) and the value (group 4, or 3).
struct Assignment<'a> {
    name: &'a str,
    value: &'a str,
}

/// `line.matchAll(QUOTED_ASSIGNMENT)`, or `line.matchAll(BARE_ASSIGNMENT)` with `bare`.
///
/// `name = "value"`, `name: 'value'`, `"name": "value"`, `name := "value"`, `'name' => 'value'`:
///
/// ```text
/// /(?:(["'])|(?<![\w$.-])[\d.-]*)(?=([A-Za-z_$][\w$.-]*))\2\1\s*(?::=|=>|(?<![=!<>])=(?![=>])|:)\s*(["'`])([^"'`\n]*)\3/g
/// ```
///
/// The same in config files, where a value may be unquoted:
///
/// ```text
/// /(?:(["'])|(?<![\w$.-])[\d.-]*)(?=([A-Za-z_$][\w$.-]*))\2\1\s*(?::=|(?<![=!<>])=(?![=>])|:)[ \t]*["'`]?([^\s"'`#,;]+)/g
/// ```
///
/// Why this finds the same matches. At a start, the pattern has one way to reach the operator. At a quote
/// only the first branch applies (a name cannot start with a quote): the name is the whole run of name
/// characters after it (the look-ahead is atomic) and the same quote must close it. Elsewhere only the second
/// branch applies, where no name character comes before: `[\d.-]*` must take all the leading digits, dots and
/// dashes, because the name starts with none of them, and the name is the rest of the run. `\s*` must take
/// all the white space, since no operator starts with any. The operators are tried in the order of the
/// pattern, and after each the rest has one way to match: the quoted value runs to the next quote, which must
/// be the opening one; the bare value is the whole run of value characters, behind its optional quote (without
/// the quote the value would start with it, and it cannot). A start that fails gives way to the next
/// character, and the search goes on where a match ended, as `matchAll` does.
struct Assignments<'a> {
    line: &'a str,
    at: usize,
    bare: bool,
}

impl<'a> Assignments<'a> {
    fn new(line: &'a str, bare: bool) -> Assignments<'a> {
        Assignments { line, at: 0, bare }
    }

    /// `[A-Za-z_$][\w$.-]*` at `from`: where the name ends.
    fn name_end(&self, from: usize) -> Option<usize> {
        let bytes = self.line.as_bytes();
        let first = *bytes.get(from)?;
        if !(first.is_ascii_alphabetic() || first == b'_' || first == b'$') {
            return None;
        }
        let mut end = from + 1;
        while end < bytes.len() && is_name_byte(bytes[end]) {
            end += 1;
        }
        Some(end)
    }

    /// The operator and the value after a name: the value and where the match ends.
    fn rest(&self, after: usize) -> Option<(&'a str, usize)> {
        let line = self.line;
        let bytes = line.as_bytes();
        let at = skip_space(line, after);
        let operators: &[&str] = if self.bare {
            &[":=", "=", ":"]
        } else {
            &[":=", "=>", "=", ":"]
        };
        for operator in operators {
            if !line[at..].starts_with(operator) {
                continue;
            }
            // `(?<![=!<>])=(?![=>])`
            if *operator == "="
                && (at > 0 && matches!(bytes[at - 1], b'=' | b'!' | b'<' | b'>')
                    || matches!(bytes.get(at + 1), Some(b'=' | b'>')))
            {
                continue;
            }
            let from = at + operator.len();
            let value = if self.bare {
                self.bare_value(from)
            } else {
                self.quoted_value(from)
            };
            if value.is_some() {
                return value;
            }
        }
        None
    }

    /// `\s*(["'`])([^"'`\n]*)\3`
    fn quoted_value(&self, from: usize) -> Option<(&'a str, usize)> {
        let line = self.line;
        let open = skip_space(line, from);
        let quote = line[open..].chars().next().filter(|ch| is_quote(*ch))?;
        let (end, closing) = run_until(line, open + 1, |ch| is_quote(ch) || ch == '\n');
        (closing == Some(quote)).then(|| (&line[open + 1..end], end + 1))
    }

    /// `[ \t]*["'`]?([^\s"'`#,;]+)`
    fn bare_value(&self, from: usize) -> Option<(&'a str, usize)> {
        let line = self.line;
        let mut start = run_until(line, from, |ch| ch != ' ' && ch != '\t').0;
        if line[start..].chars().next().is_some_and(is_quote) {
            start += 1;
        }
        let (end, _) = run_until(line, start, |ch| {
            is_js_whitespace(ch) || is_quote(ch) || matches!(ch, '#' | ',' | ';')
        });
        (end > start).then(|| (&line[start..end], end))
    }
}

impl<'a> Iterator for Assignments<'a> {
    type Item = Assignment<'a>;

    fn next(&mut self) -> Option<Assignment<'a>> {
        let line = self.line;
        let bytes = line.as_bytes();
        while self.at < bytes.len() {
            let at = self.at;
            let b = bytes[at];
            // where the name starts and where the operator is looked for
            let name = if b == b'"' || b == b'\'' {
                self.name_end(at + 1)
                    .filter(|end| bytes.get(*end) == Some(&b))
                    .map(|end| (at + 1, end, end + 1))
            } else if is_name_byte(b) && (at == 0 || !is_name_byte(bytes[at - 1])) {
                let mut start = at;
                while start < bytes.len()
                    && (bytes[start].is_ascii_digit() || matches!(bytes[start], b'.' | b'-'))
                {
                    start += 1;
                }
                self.name_end(start).map(|end| (start, end, end))
            } else {
                None
            };
            if let Some((start, end, after)) = name {
                if let Some((value, next)) = self.rest(after) {
                    self.at = next;
                    return Some(Assignment {
                        name: &line[start..end],
                        value,
                    });
                }
            }
            // Bytes, not characters: a byte inside a character is no quote and no name character, and the
            // slices above start and end at ASCII characters or at the ends of whole characters.
            self.at = at + 1;
        }
        None
    }
}

/// Name endings that say "this holds a secret" (lower case, `_` and `-` removed).
const SECRET_NAME_ENDINGS: [&str; 10] = [
    "password",
    "passwd",
    "pwd",
    "secret",
    "secretkey",
    "apikey",
    "accesskey",
    "authkey",
    "privatekey",
    "token",
];
/// Prefixes of the variables that build tools copy into the code sent to the browser.
const BROWSER_PREFIX: &str = "(?:NEXT_PUBLIC|VITE|REACT_APP|PUBLIC)_";
static BROWSER_VARIABLE: LazyLock<Regex> = LazyLock::new(|| {
    pattern(&format!(
        r#"(?-u:\b)({BROWSER_PREFIX}[A-Z0-9_]*)["']?[\s]*[:=][\s]*["'`]?([^\s"'`#,;]*)"#
    ))
});
static BROWSER_NAME: LazyLock<Regex> = LazyLock::new(|| pattern(&format!("^{BROWSER_PREFIX}")));
static BROWSER_SECRET_NAME: LazyLock<Regex> =
    LazyLock::new(|| pattern("SECRET|PRIVATE|PASSWORD|PASSWD|SERVICE_ROLE"));
/// `.` is every character but a line terminator, and `$` the end of the line.
static ENV_LINE: LazyLock<Regex> = LazyLock::new(|| {
    pattern(
        r"^[\s]*(?:export[\s]+)?([A-Za-z_][A-Za-z0-9_.-]*)[\s]*=[\s]*([^\n\r\u{2028}\u{2029}]*)$",
    )
});
/// `/KEY|SECRET|TOKEN|PASS|PWD|PRIVATE|CREDENTIAL|AUTH|DSN/i`, on a name in upper case.
const ENV_SECRET_NAME: [&str; 9] = [
    "KEY",
    "SECRET",
    "TOKEN",
    "PASS",
    "PWD",
    "PRIVATE",
    "CREDENTIAL",
    "AUTH",
    "DSN",
];
/// `/\s+#.*$/`: the value has no line terminator in it, so `.*$` takes the rest of it.
static ENV_COMMENT: LazyLock<Regex> = LazyLock::new(|| pattern(r"[\s]+#"));
const PLACEHOLDER_PARTS: [&str; 25] = [
    "xxx",
    "changeme",
    "change_me",
    "change-me",
    "your",
    "example",
    "placeholder",
    "dummy",
    "sample",
    "redacted",
    "todo",
    "fixme",
    "replace",
    "insert",
    "<",
    ">",
    "${",
    "{{",
    "%(",
    "process.env",
    "environ",
    "getenv",
    "***",
    "...",
    "…",
];
const PLACEHOLDER_WORDS: [&str; 6] = ["password", "secret", "pass", "admin", "root", "postgres"];

/// At most the first 4 characters (fewer for a short value: a quarter of it), then `…`.
fn mask_hint(value: &str) -> String {
    format!("{}…", utf16_slice(value, 0, (utf16_len(value) / 4).min(4)))
}

fn is_placeholder(value: &str) -> bool {
    let lower = value.to_lowercase();
    PLACEHOLDER_WORDS.contains(&lower.as_str())
        || PLACEHOLDER_PARTS.iter().any(|part| lower.contains(part))
        || one_unit_repeated(value)
}

/// `/^(.)\1*$/`: one UTF-16 unit, repeated, that is no line terminator. Two equal emoji are not one unit
/// repeated.
fn one_unit_repeated(value: &str) -> bool {
    let mut units = value.encode_utf16();
    match units.next() {
        Some(first) => {
            !matches!(first, 0x0a | 0x0d | 0x2028 | 0x2029) && units.all(|unit| unit == first)
        }
        None => false,
    }
}

/// Shannon entropy in bits per character.
///
/// As in TypeScript, the characters counted are code points and the length is in UTF-16 units, so the
/// number is off for a value with characters above U+FFFF.
fn entropy(value: &str) -> f64 {
    // in the order of first appearance: the order of the sum is the order of TypeScript's `Map`
    let mut counts: IndexMap<char, f64> = IndexMap::new();
    for ch in value.chars() {
        *counts.entry(ch).or_insert(0.0) += 1.0;
    }
    let length = utf16_len(value) as f64;
    let mut bits = 0.0;
    for n in counts.values() {
        bits -= (n / length) * log2(n / length);
    }
    bits
}

/// `Math.log2` as V8 computes it (`base::ieee754::log2`, which is FreeBSD's `e_log2.c`), bit for bit.
///
/// `f64::log2` asks the system's C library, whose answer is one bit off V8's for about one in eighty of the
/// fractions `n / length` an entropy is summed from. A value whose entropy is exactly 3 in mathematics (24
/// characters: one 9 times, two 3 times, nine once) lands on either side of `>= 3` with such a bit.
fn log2(mut x: f64) -> f64 {
    const TWO54: f64 = f64::from_bits(0x4350_0000_0000_0000); // 2**54
    const IVLN2HI: f64 = f64::from_bits(0x3ff7_1547_6520_0000); // 1.44269504072144627571
    const IVLN2LO: f64 = f64::from_bits(0x3de7_05fc_2eef_a200); // 1.67517131648865118353e-10
    const LOW_WORD: u64 = 0xffff_ffff;

    let mut hx = (x.to_bits() >> 32) as i32;
    let lx = x.to_bits() as u32;
    let mut k: i32 = 0;
    if hx < 0x0010_0000 {
        // x < 2**-1022
        if ((hx & 0x7fff_ffff) as u32 | lx) == 0 {
            return f64::NEG_INFINITY; // log(+-0) = -inf
        }
        if hx < 0 {
            return f64::NAN; // log(-#) = NaN
        }
        k -= 54;
        x *= TWO54; // subnormal number, scale up x
        hx = (x.to_bits() >> 32) as i32;
    }
    if hx >= 0x7ff0_0000 {
        return x + x;
    }
    if hx == 0x3ff0_0000 && lx == 0 {
        return 0.0; // log(1) = +0
    }
    k += (hx >> 20) - 1023;
    hx &= 0x000f_ffff;
    let i = (hx + 0x9_5f64) & 0x10_0000;
    // normalize x or x/2
    x = f64::from_bits((((hx | (i ^ 0x3ff0_0000)) as u32 as u64) << 32) | (x.to_bits() & LOW_WORD));
    k += i >> 20;
    let y = f64::from(k);
    let f = x - 1.0;
    let hfsq = 0.5 * f * f;
    let r = k_log1p(f);
    // f - hfsq with the low word cleared: the extra precision the C code keeps for arguments near 1
    let hi = f64::from_bits((f - hfsq).to_bits() & !LOW_WORD);
    let lo = (f - hi) - hfsq + r;
    let mut val_hi = hi * IVLN2HI;
    let mut val_lo = (lo + hi) * IVLN2LO + lo * IVLN2HI;
    let w = y + val_hi;
    val_lo += (y - w) + val_hi;
    val_hi = w;
    val_lo + val_hi
}

/// `k_log1p` of the same C code: `log(1 + f) - f + f * f / 2`.
fn k_log1p(f: f64) -> f64 {
    const LG1: f64 = f64::from_bits(0x3fe5_5555_5555_5593); // 6.666666666666735130e-01
    const LG2: f64 = f64::from_bits(0x3fd9_9999_9997_fa04); // 3.999999999940941908e-01
    const LG3: f64 = f64::from_bits(0x3fd2_4924_9422_9359); // 2.857142874366239149e-01
    const LG4: f64 = f64::from_bits(0x3fcc_71c5_1d8e_78af); // 2.222219843214978396e-01
    const LG5: f64 = f64::from_bits(0x3fc7_4664_96cb_03de); // 1.818357216161805012e-01
    const LG6: f64 = f64::from_bits(0x3fc3_9a09_d078_c69f); // 1.531383769920937332e-01
    const LG7: f64 = f64::from_bits(0x3fc2_f112_df3e_5244); // 1.479819860511658591e-01
    let s = f / (2.0 + f);
    let z = s * s;
    let w = z * z;
    let t1 = w * (LG2 + w * (LG4 + w * LG6));
    let t2 = z * (LG1 + w * (LG3 + w * (LG5 + w * LG7)));
    let r = t2 + t1;
    let hfsq = 0.5 * f * f;
    s * (hfsq + r)
}

static WORDS_AND_SEPARATORS: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"^[a-z0-9]+(?:[._:/-][a-z0-9]+)+$"));

/// Could a literal be a real password or key? 8 to 200 characters, no spaces, no URL, not a placeholder, at
/// least two kinds of character (lower, upper, digit, symbol other than `_-./`) and 3 bits of entropy per
/// character: that leaves out labels (`password_reset`), paths and words. Lower-case words and digits joined by
/// separators are names too (`app.session.token`, `refresh-token-v2`).
fn looks_secret(value: &str) -> bool {
    let length = utf16_len(value);
    if !(8..=200).contains(&length) || value.chars().any(is_js_whitespace) || value.contains("://")
    {
        return false;
    }
    if value.starts_with('$') || is_placeholder(value) {
        return false;
    }
    if WORDS_AND_SEPARATORS.is_match(value) {
        return false;
    }
    let kinds = [
        value.bytes().any(|b| b.is_ascii_lowercase()),
        value.bytes().any(|b| b.is_ascii_uppercase()),
        value.bytes().any(|b| b.is_ascii_digit()),
        // `[^\w\-./]`
        value
            .chars()
            .any(|ch| !(ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-' | '.' | '/'))),
    ]
    .iter()
    .filter(|kind| **kind)
    .count();
    kinds >= 2 && entropy(value) >= 3.0
}

fn has_secret_name(name: &str) -> bool {
    let last = match name.rfind('.') {
        Some(dot) => &name[dot + 1..],
        None => name,
    };
    let last: String = last
        .to_lowercase()
        .chars()
        .filter(|ch| *ch != '-' && *ch != '_')
        .collect();
    SECRET_NAME_ENDINGS
        .iter()
        .any(|ending| last.ends_with(ending))
}

fn key_shape_at(line: &str) -> Option<(&'static KeyShape, &str)> {
    for shape in KEY_SHAPES.iter() {
        if let Some(found) = shape.find(line) {
            if !found.contains("EXAMPLE") && !is_placeholder(found) {
                return Some((shape, found));
            }
        }
    }
    None
}

fn lower(severity: HealthSeverity) -> HealthSeverity {
    if severity == HealthSeverity::High {
        HealthSeverity::Medium
    } else {
        HealthSeverity::Low
    }
}

fn is_env_file(path: &str) -> bool {
    let base = base_name(path);
    base == ".env" || base.starts_with(".env.")
}

struct LineOptions {
    sample: bool,
    bare: bool,
    env: bool,
}

/// The secret findings of one line (at most one), or `None`.
fn line_secret(file: &str, line: &str, n: i64, opts: &LineOptions) -> Option<HealthFinding> {
    use HealthCheckKind::{BrowserSecret, Secret};
    let browser = if opts.sample {
        None
    } else {
        BROWSER_VARIABLE.captures(line)
    };
    if let Some(browser) = browser {
        let name = browser.get(1).map_or("", |group| group.as_str());
        let value = browser.get(2).map_or("", |group| group.as_str());
        let shape = key_shape_at(value);
        if shape.is_some_and(|(shape, _)| shape.server)
            || (BROWSER_SECRET_NAME.is_match(name)
                && utf16_len(value) >= 8
                && !is_placeholder(value))
        {
            return Some(finding(
                BrowserSecret,
                HealthSeverity::High,
                file,
                n,
                format!("Secret in browser variable {name}"),
                &BROWSER,
                Some(mask_hint(shape.map_or(value, |(_, found)| found))),
            ));
        }
        // A public variable holding a public key or a setting: what the prefix is for.
        if !value.is_empty() {
            return None;
        }
    }
    if let Some((shape, value)) = key_shape_at(line) {
        let hint = (shape.title != "Private key").then(|| mask_hint(value));
        return Some(if opts.sample {
            finding(
                Secret,
                lower(shape.severity),
                file,
                n,
                format!("{} in test or example code", shape.title),
                &SAMPLE,
                hint,
            )
        } else {
            finding(
                Secret,
                shape.severity,
                file,
                n,
                shape.title.to_string(),
                &LEAK,
                hint,
            )
        });
    }
    if opts.sample {
        return None;
    }
    if let Some(jwt) = JWT.captures(line) {
        return Some(finding(
            Secret,
            HealthSeverity::Medium,
            file,
            n,
            "JSON web token".to_string(),
            &GUESS,
            Some(mask_hint(jwt.get(1).map_or("", |group| group.as_str()))),
        ));
    }
    if let Some((user, password)) = url_password(line) {
        if password != user && utf16_len(password) >= 6 && !is_placeholder(password) {
            return Some(finding(
                Secret,
                HealthSeverity::Medium,
                file,
                n,
                "Password in a connection URL".to_string(),
                &GUESS,
                Some(mask_hint(password)),
            ));
        }
    }
    if opts.env {
        return None; // a .env file's values are its own finding
    }
    for Assignment { name, value } in Assignments::new(line, opts.bare) {
        if has_secret_name(name) && looks_secret(value) {
            return Some(finding(
                Secret,
                HealthSeverity::Medium,
                file,
                n,
                format!("Hardcoded secret in {name}"),
                &GUESS,
                Some(mask_hint(value)),
            ));
        }
    }
    None
}

/// The value of a `.env` line: `match[2].replace(/\s+#.*$/, "").trim().replace(/^(["'])(.*)\1$/, "$2")`.
fn env_value(raw: &str) -> &str {
    let value = match ENV_COMMENT.find(raw) {
        Some(comment) => &raw[..comment.start()],
        None => raw,
    };
    let value = js_trim(value);
    let quoted = |quote: char| {
        value
            .strip_prefix(quote)
            .and_then(|rest| rest.strip_suffix(quote))
    };
    quoted('"').or_else(|| quoted('\'')).unwrap_or(value)
}

/// The `.env` finding of a file: at its first secret-named value, else at its first value.
fn env_file_finding<'a>(file: &str, lines: impl Iterator<Item = &'a str>) -> Option<HealthFinding> {
    let mut first: Option<i64> = None;
    for (i, line) in lines.enumerate() {
        let Some(found) = ENV_LINE.captures(line) else {
            continue;
        };
        let value = env_value(found.get(2).map_or("", |group| group.as_str()));
        if value.is_empty() {
            continue;
        }
        let name = found.get(1).map_or("", |group| group.as_str());
        // A browser variable is public by design; when it holds a secret, `browser-secret` reports its line.
        let upper = name.to_ascii_uppercase();
        if ENV_SECRET_NAME.iter().any(|part| upper.contains(part))
            && !BROWSER_NAME.is_match(name)
            && !is_placeholder(value)
        {
            return Some(finding(
                HealthCheckKind::EnvFile,
                HealthSeverity::High,
                file,
                i as i64 + 1,
                "Committed .env file with secrets".to_string(),
                &ENV_SECRETS,
                None,
            ));
        }
        first.get_or_insert(i as i64 + 1);
    }
    first.map(|line| {
        finding(
            HealthCheckKind::EnvFile,
            HealthSeverity::Medium,
            file,
            line,
            "Committed .env file".to_string(),
            &ENV_SETTINGS,
            None,
        )
    })
}

// ─── Files ──────────────────────────────────────────────────────────────────────────────────────

/// File names (up to the first dot) that a runtime, a framework or a package loads by convention.
const ENTRY_STEMS: [&str; 18] = [
    "main",
    "index",
    "cli",
    "server",
    "app",
    "__main__",
    "__init__",
    "mod",
    "lib",
    "build",
    "setup",
    "manage",
    "wsgi",
    "asgi",
    "middleware",
    "page",
    "layout",
    "route",
];
const ENTRY_DIRS: [&str; 6] = ["scripts", "bin", "cmd", "pages", "routes", "migrations"];

fn is_entry_point(path: &str) -> bool {
    let base = base_name(path);
    // `vite.config.ts`, and the variants a tool is pointed at by name (`vite --config vite.config-ssr.js`)
    if base.starts_with('.')
        || base.contains(".config.")
        || base.contains(".config-")
        || base.ends_with(".d.ts")
    {
        return true;
    }
    let stem = base.split('.').next().unwrap_or(base);
    if ENTRY_STEMS.contains(&stem) {
        return true;
    }
    let mut dirs = path.split('/');
    dirs.next_back();
    dirs.any(|dir| ENTRY_DIRS.contains(&dir))
}

/// JavaScript's `^` with the `m` flag: the start of the text, or after a line terminator.
const LINE_START: &str = r"(?:^|[\n\r\u{2028}\u{2029}])";

static ENTRY_JAVA: LazyLock<Regex> = LazyLock::new(|| {
    pattern(r"(?-u:\b)static[\s]+(?:public[\s]+|final[\s]+)*void[\s]+main[\s]*\(")
});
static ENTRY_PYTHON: LazyLock<Regex> = LazyLock::new(|| {
    pattern(&format!(
        r#"{LINE_START}if[\s]+__name__[\s]*==[\s]*["']__main__["'][\s]*:"#
    ))
});
static ENTRY_GO_PACKAGE: LazyLock<Regex> =
    LazyLock::new(|| pattern(&format!(r"{LINE_START}package[\s]+main(?-u:\b)")));
static ENTRY_GO_MAIN: LazyLock<Regex> =
    LazyLock::new(|| pattern(&format!(r"{LINE_START}func[\s]+main[\s]*\([\s]*\)")));
static ENTRY_RUST: LazyLock<Regex> = LazyLock::new(|| {
    pattern(&format!(
        r"{LINE_START}[\s]*(?:pub[\s]+)?(?:async[\s]+)?fn[\s]+main[\s]*\("
    ))
});

/// Source text that makes a file a program's entry point, which nothing refers to by design: Java's
/// `static void main`, Python's `if __name__ == "__main__"`, Go's `func main` in package main and Rust's
/// `fn main`. TypeScript's `ENTRY_TEXT[language]`; `None` for a language without such a text.
fn entry_text(language: FileLanguage) -> Option<fn(&str) -> bool> {
    match language {
        FileLanguage::Java => Some(|text| ENTRY_JAVA.is_match(text)),
        FileLanguage::Python => Some(|text| ENTRY_PYTHON.is_match(text)),
        FileLanguage::Go => {
            Some(|text| ENTRY_GO_PACKAGE.is_match(text) && ENTRY_GO_MAIN.is_match(text))
        }
        FileLanguage::Rust => Some(|text| ENTRY_RUST.is_match(text)),
        _ => None,
    }
}

fn declares_entry(file: &IndexedFile, texts: &TextCache<'_>) -> bool {
    let Some(test) = entry_text(file.language) else {
        return false;
    };
    let Some(source) = texts.lines(&file.path) else {
        return false;
    };
    // `lines.join("\n")`: the text with every line break as `\n`
    let text = source.as_str();
    let joined: Cow<'_, str> = if text.contains("\r\n") {
        Cow::Owned(text.replace("\r\n", "\n"))
    } else {
        Cow::Borrowed(text)
    };
    test(&joined)
}

fn is_code(file: &IndexedFile) -> bool {
    code_language_name(file.language).is_some()
}

/// Files that some other file references: a symbol or module reference, or a resource it loads.
fn referenced_files(model: &IndexModel) -> HashSet<&str> {
    let mut used: HashSet<&str> = HashSet::new();
    for reference in model.refs() {
        let from = model.file_of_symbol_id(&reference.from);
        let to = model.file_of_symbol_id(&reference.to);
        if let Some(to) = to {
            if from != Some(to) {
                used.insert(to);
            }
        }
    }
    for resource in model.index().resources.iter().flatten() {
        let from = model.file_of_symbol_id(&resource.from);
        for file in &resource.files {
            if from != Some(file.as_str()) {
                used.insert(file);
            }
        }
    }
    used
}

/// Files the index's analysis looked at without following imports (Rust tags record calls only, say): no
/// reference into such a file says nothing about whether it is used. `None` on a legacy index with no
/// recorded analysis.
fn import_blind_files(model: &IndexModel) -> Option<HashSet<&str>> {
    let reports = model.index().analysis.as_ref()?;
    let mut followed: HashSet<&str> = HashSet::new();
    for report in reports {
        for result in &report.results {
            if result.capabilities.contains(&AnalysisCapability::Import)
                && result.status != AnalysisStatus::Unsupported
                && result.status != AnalysisStatus::Failed
            {
                followed.extend(result.analyzed_files.iter().map(String::as_str));
            }
        }
    }
    Some(
        model
            .files()
            .iter()
            .map(|file| file.path.as_str())
            .filter(|path| !followed.contains(path))
            .collect(),
    )
}

/// Whether the unused-file check applies to `file` at all, before the index's references are asked.
fn unused_candidate(model: &IndexModel, file: &IndexedFile, texts: &TextCache<'_>) -> bool {
    is_code(file)
        // A file without symbols of its own (a re-export list, a script) is reached through what it imports.
        && !model.symbols_in_file(&file.path).is_empty()
        && model
            .index()
            .languages
            .get(file.language.as_str())
            .is_none_or(|language| language.refs != LanguageRefs::None)
        && !matches_any_glob(&file.path, &SAMPLE_GLOBS)
        && !is_entry_point(&file.path)
        && !declares_entry(file, texts)
}

/// Folders of the Go packages that are used: another file references one of the package's files, or one is
/// an entry point. Go compiles every file of a folder into its package, so all of them are used then, including
/// one whose symbols no other file names (an `init`, a build-tagged variant).
fn used_go_packages<'a>(
    model: &'a IndexModel,
    used: &HashSet<&str>,
    texts: &TextCache<'_>,
) -> HashSet<&'a str> {
    let mut packages: HashSet<&str> = HashSet::new();
    for file in model.files() {
        if file.language == FileLanguage::Go
            && !matches_any_glob(&file.path, &SAMPLE_GLOBS)
            && (used.contains(file.path.as_str())
                || is_entry_point(&file.path)
                || declares_entry(file, texts))
        {
            packages.insert(dir_of(&file.path));
        }
    }
    packages
}

/// Prose mentions a file without loading it.
const PROSE_GLOBS: [&str; 4] = ["*.md", "*.mdx", "*.rst", "*.txt"];

/// What separates the paths written in a line: anything but name characters, `/` and `.`
/// (`/[^\w$@+~./-]+/`). True for a character of a path.
fn is_path_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'_' | b'$' | b'@' | b'+' | b'~' | b'.' | b'/' | b'-')
}

/// `rel` from folder `dir` (repo-relative), or `None` when it leaves the repository.
fn join_path(dir: &str, rel: &str) -> Option<FilePath> {
    let mut parts: Vec<&str> = if dir.is_empty() {
        Vec::new()
    } else {
        dir.split('/').collect()
    };
    for segment in rel.split('/') {
        if segment.is_empty() || segment == "." {
            continue;
        }
        if segment != ".." {
            parts.push(segment);
        } else {
            parts.pop()?;
        }
    }
    Some(parts.join("/"))
}

/// The path without the extension of its file name (`src/a.test.ts` -> `src/a.test`).
fn without_extension(path: &str) -> &str {
    match path.rfind('.') {
        // `dot > path.lastIndexOf("/") + 1`
        Some(dot) if dot > path.rfind('/').map_or(0, |slash| slash + 1) => &path[..dot],
        _ => path,
    }
}

/// Those of `paths` that another file names by path, the way tools load files by convention: an HTML script
/// tag, a `package.json` `main`, `exports` or script (`vite --config vite.config-dev.js`), a worker's
/// `new URL("./worker.js", import.meta.url)`, an SSR entry in a config (`entry: "/src/entry-server"`). A name
/// is read from the naming file's folder and from each folder above it (a leading `/` is dropped: an HTML
/// page's root, a project root); a name with a `/` may leave out the extension. Prose does not count.
fn named_files<'a>(
    model: &IndexModel,
    texts: &TextCache<'_>,
    paths: &[&'a str],
) -> HashSet<&'a str> {
    let wanted: HashSet<&str> = paths.iter().copied().collect();
    let file_names: HashSet<&str> = paths.iter().map(|path| base_name(path)).collect();
    let mut names = file_names.clone(); // file names with and without their extension
    let mut stems: HashMap<&str, Vec<&'a str>> = HashMap::new(); // the path without its extension -> the paths
    for path in paths {
        let stem = without_extension(path);
        stems.entry(stem).or_default().push(path);
        names.insert(base_name(stem));
    }
    let mut named: HashSet<&'a str> = HashSet::new();
    if paths.is_empty() {
        // nothing can be named; TypeScript reads every file here all the same, and `health_check` reads them next
        return named;
    }
    for file in model.files() {
        if matches_any_glob(&file.path, &PROSE_GLOBS) {
            continue;
        }
        let mut folders: Vec<&str> = Vec::new(); // the file's own folder first, then each one above it, then the root
        let mut dir = dir_of(&file.path);
        while !dir.is_empty() {
            folders.push(dir);
            dir = dir_of(dir);
        }
        folders.push("");
        let Some(source) = texts.lines(&file.path) else {
            continue;
        };
        // `line.split(NOT_PATH)` of every line: a line break is no path character, so the tokens of the
        // lines are the tokens of the text. An empty token names nothing.
        let text = source.as_str();
        let bytes = text.as_bytes();
        let mut at = 0;
        while at < bytes.len() {
            if !is_path_byte(bytes[at]) {
                at += 1;
                continue;
            }
            let start = at;
            while at < bytes.len() && is_path_byte(bytes[at]) {
                at += 1;
            }
            let token = &text[start..at];
            let bare = !token.contains('/');
            // A bare word names a file only with its extension (`seed.js`, not `seed`).
            let known = if bare { &file_names } else { &names };
            if !known.contains(base_name(token)) {
                continue;
            }
            // `./x` and `../x` are relative to the naming file; other names may be relative to a project root.
            let from = if token.starts_with("./") || token.starts_with("../") {
                &folders[..1]
            } else {
                &folders[..]
            };
            for folder in from {
                let Some(path) = join_path(folder, token) else {
                    continue;
                };
                if path == file.path {
                    continue;
                }
                if let Some(found) = wanted.get(path.as_str()) {
                    named.insert(found);
                } else if !bare {
                    named.extend(stems.get(path.as_str()).into_iter().flatten());
                }
            }
        }
    }
    named
}

/// The files to report as possibly unused, and per language the number of files xpl cannot tell about because
/// the index does not follow that language's imports.
fn unused_files<'a>(
    model: &'a IndexModel,
    used: &HashSet<&str>,
    texts: &TextCache<'_>,
) -> (HashSet<&'a str>, IndexMap<FileLanguage, i64>) {
    let packages = used_go_packages(model, used, texts);
    let candidates: Vec<&IndexedFile> = model
        .files()
        .iter()
        .filter(|file| {
            !used.contains(file.path.as_str())
                && !(file.language == FileLanguage::Go && packages.contains(dir_of(&file.path)))
                && unused_candidate(model, file, texts)
        })
        .collect();
    let paths: Vec<&str> = candidates.iter().map(|file| file.path.as_str()).collect();
    let named = named_files(model, texts, &paths);
    let blind = import_blind_files(model);
    let mut unused: HashSet<&str> = HashSet::new();
    let mut unknown: IndexMap<FileLanguage, i64> = IndexMap::new();
    for file in candidates {
        if named.contains(file.path.as_str()) {
            continue;
        }
        if blind
            .as_ref()
            .is_some_and(|blind| blind.contains(file.path.as_str()))
        {
            *unknown.entry(file.language).or_insert(0) += 1;
        } else {
            unused.insert(&file.path);
        }
    }
    (unused, unknown)
}

fn file_findings(file: &IndexedFile, unused: Option<&HashSet<&str>>) -> Vec<HealthFinding> {
    if !is_code(file) {
        return Vec::new();
    }
    let mut out: Vec<HealthFinding> = Vec::new();
    if file.lines > HEALTH_LARGE_FILE_LINES {
        out.push(finding(
            HealthCheckKind::LargeFile,
            HealthSeverity::Low,
            &file.path,
            1,
            format!("Very large file ({} lines)", file.lines),
            &LARGE,
            None,
        ));
    }
    if unused.is_some_and(|unused| unused.contains(file.path.as_str())) {
        out.push(HealthFinding {
            heuristic: Some(True),
            ..finding(
                HealthCheckKind::UnusedFile,
                HealthSeverity::Low,
                &file.path,
                1,
                "Possibly unused file".to_string(),
                &UNUSED,
                None,
            )
        });
    }
    out
}

// ─── The report ─────────────────────────────────────────────────────────────────────────────────

/// Every finding of the checks above over the indexed files, read through `texts`.
///
/// TypeScript's `healthCheck(index, text)`: build the `IndexModel` once and wrap a reader in a `TextCache`
/// (PORTING.md, Decisions 1 and 21).
pub fn health_check(model: &IndexModel, texts: &TextCache<'_>) -> HealthReport {
    let mut notes: Vec<String> = Vec::new();
    let mut unused: Option<HashSet<&str>> = None;
    if model.index().pruned.is_some() {
        notes.push(
            "The index is cut down to what a guide shows, so the check for possibly unused files was skipped."
                .to_string(),
        );
    } else if model.refs().is_empty() {
        notes
            .push("the index has no references, so xpl did not check for unused files".to_string());
    } else {
        let (files, unknown) = unused_files(model, &referenced_files(model), texts);
        unused = Some(files);
        let mut unknown: Vec<(FileLanguage, i64)> = unknown.into_iter().collect();
        unknown.sort_by(|(a, _), (b, _)| cmp(a.as_str(), b.as_str()));
        for (language, count) in unknown {
            notes.push(format!(
                "{language}: the index does not follow imports, so xpl cannot tell whether {count} {} unused.",
                if count == 1 { "file is" } else { "files are" }
            ));
        }
    }

    let mut findings: Vec<HealthFinding> = Vec::new();
    let mut files = 0;
    for file in model.files() {
        findings.extend(file_findings(file, unused.as_ref()));
        let Some(source) = texts.lines(&file.path) else {
            continue;
        };
        files += 1;
        let sample = matches_any_glob(&file.path, &SAMPLE_GLOBS);
        let env = is_env_file(&file.path);
        if env && !sample {
            findings.extend(env_file_finding(&file.path, source.lines()));
        }
        let bare = !is_code(file) && !file.path.ends_with(".json");
        let opts = LineOptions { sample, bare, env };
        for (i, line) in source.lines().enumerate() {
            findings.extend(line_secret(&file.path, line, i as i64 + 1, &opts));
        }
    }

    let rank = |severity: HealthSeverity| SEVERITIES.iter().position(|s| *s == severity);
    findings.sort_by(|a, b| {
        rank(a.severity)
            .cmp(&rank(b.severity))
            .then_with(|| cmp(&a.file, &b.file))
            .then_with(|| a.line.cmp(&b.line))
            .then_with(|| cmp(a.check.as_str(), b.check.as_str()))
    });
    let mut counts = HealthCounts::default();
    for finding in &findings {
        match finding.severity {
            HealthSeverity::High => counts.high += 1,
            HealthSeverity::Medium => counts.medium += 1,
            HealthSeverity::Low => counts.low += 1,
        }
    }
    HealthReport {
        findings,
        counts,
        files,
        notes,
    }
}
