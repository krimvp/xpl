//! Port of `packages/cli/src/format.ts`.
//!
//! Small text helpers shared by the commands.
//!
//! `plural(n, one, many = one + "s")` is two functions here: [`plural`] and [`plural_many`].

use std::borrow::Cow;
use std::fmt::Display;

use xpl_core::util::{utf16_len, utf16_slice};
use xpl_core::{symbol_kind_word, IndexModel, IndexedSymbol, Issue, Range, SourceText, Span};

/// `plural(n, one)`: `2 files`, `1 file`.
pub fn plural<N: Display + PartialEq + From<u8>>(n: N, one: &str) -> String {
    plural_many(n, one, &format!("{one}s"))
}

/// `plural(n, one, many)`: `2 boxes`, `1 box`.
pub fn plural_many<N: Display + PartialEq + From<u8>>(n: N, one: &str, many: &str) -> String {
    let word = if n == N::from(1) { one } else { many };
    format!("{n} {word}")
}

/// `a class`, `an interface`, `an enum`: the noun with its indefinite article.
pub fn with_article(noun: &str) -> String {
    let vowel = noun
        .chars()
        .next()
        .is_some_and(|first| "aeiouAEIOU".contains(first));
    format!("{} {noun}", if vowel { "an" } else { "a" })
}

/// The reader's word for a symbol's kind (core `symbol_kind_word`): a Go struct is `struct`, a variable declared in a
/// type is `field`. The index and `--json` keep the stored kind (`class`, `variable`), which `--kind` filters take.
pub fn kind_word(model: &IndexModel, symbol: &IndexedSymbol) -> &'static str {
    symbol_kind_word(
        model.file(&symbol.file).map(|file| file.language.as_str()),
        symbol.kind.as_str(),
        model
            .parent_symbol(&symbol.id)
            .map(|parent| parent.kind.as_str()),
    )
    .unwrap_or(symbol.kind.as_str())
}

/// A file's last line as an editor and `wc -l` number it: a final newline ends the last line and starts none.
/// The index counts that empty "line" (`IndexedFile.lines`, the region a whole-file anchor hashes); without the
/// text, that count is all there is.
pub fn editor_line_count(lines: Option<&SourceText>, indexed: i64) -> i64 {
    let Some(lines) = lines else {
        return indexed;
    };
    let count = lines.line_count();
    if count > 1 && lines.line(count - 1) == Some("") {
        count as i64 - 1
    } else {
        count as i64
    }
}

/// `value.toFixed(digits)` for a value that is not negative and below 1e21: the exact decimal value of the
/// double, rounded half up. `format!("{:.1}")` rounds half to even (`20.25` gives `20.2`, JavaScript `20.3`).
pub(crate) fn to_fixed(value: f64, digits: usize) -> String {
    // every digit of the double: Rust prints the exact value at any precision
    let exact = format!("{value:.1100}");
    let (whole, fraction) = exact.split_once('.').unwrap_or((&exact, ""));
    let mut kept: Vec<u8> = whole.bytes().chain(fraction.bytes().take(digits)).collect();
    if fraction
        .as_bytes()
        .get(digits)
        .is_some_and(|next| *next >= b'5')
    {
        let mut at = kept.len();
        loop {
            if at == 0 {
                kept.insert(0, b'1');
                break;
            }
            at -= 1;
            if kept[at] == b'9' {
                kept[at] = b'0';
            } else {
                kept[at] += 1;
                break;
            }
        }
    }
    let mut text = String::from_utf8_lossy(&kept).into_owned();
    if digits > 0 {
        text.insert(text.len() - digits, '.');
    }
    text
}

pub fn format_bytes(bytes: i64) -> String {
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    if bytes < 1024 * 1024 {
        return format!("{} KB", to_fixed(bytes as f64 / 1024.0, 1));
    }
    format!("{} MB", to_fixed(bytes as f64 / (1024.0 * 1024.0), 1))
}

/// `text.slice(0, units)` as Node prints it (Rust only): a cut inside a character above U+FFFF leaves half
/// of it, which reaches the terminal as U+FFFD.
pub(crate) fn head_units(text: &str, units: usize) -> Cow<'_, str> {
    let head = utf16_slice(text, 0, units);
    if utf16_len(head) < units.min(utf16_len(text)) {
        Cow::Owned(format!("{head}\u{fffd}"))
    } else {
        Cow::Borrowed(head)
    }
}

/// Cuts a line to `max` characters, marking the cut with an ellipsis.
pub fn truncate(text: &str, max: usize) -> String {
    if utf16_len(text) <= max {
        text.to_string()
    } else {
        format!("{}…", head_units(text, max.saturating_sub(1)))
    }
}

/// `42-88`: a symbol or file range, always with both ends (parseable as a range).
pub fn range_text(range: &Range) -> String {
    format!("{}-{}", range.start_line, range.end_line)
}

/// `46` or `76-78`: the lines of a reference site.
pub fn lines_text(range: &Range) -> String {
    if range.start_line == range.end_line {
        range.start_line.to_string()
    } else {
        format!("{}-{}", range.start_line, range.end_line)
    }
}

/// `+4` or `+34..36`: line offsets as an anchor `span` uses them.
pub fn offset_text(offset: &Span) -> String {
    if offset.from == offset.to {
        format!("+{}", offset.from)
    } else {
        format!("+{}..{}", offset.from, offset.to)
    }
}

/// Up to `max` items joined by ", ", then an ellipsis. TypeScript's default for `max` is 3.
pub fn list_text<S: AsRef<str>>(items: &[S], max: usize) -> String {
    let join = |items: &[S]| {
        items
            .iter()
            .map(AsRef::as_ref)
            .collect::<Vec<&str>>()
            .join(", ")
    };
    if items.len() <= max {
        join(items)
    } else {
        format!("{}, ...", join(&items[..max]))
    }
}

/// One line per issue: `error   nodes[1].anchors[0] (id): message`. With `name`, a hint's `<explainer>` placeholder
/// becomes the guide's name, so the command it names runs as printed.
pub fn render_issue(issue: &Issue, name: Option<&str>) -> String {
    let location = if issue.path.is_empty() {
        "(explainer)"
    } else {
        issue.path.as_str()
    };
    let id = match &issue.element_id {
        Some(element_id) if !location.contains(element_id.as_str()) => format!(" [{element_id}]"),
        _ => String::new(),
    };
    // `name ? ... : ...`: an empty name replaces nothing
    let message = match name.filter(|name| !name.is_empty()) {
        Some(name) => issue.message.replace("<explainer>", name),
        None => issue.message.clone(),
    };
    // `padEnd(7)`: both severities are ASCII
    format!("{:<7} {location}{id}: {message}", issue.severity.as_str())
}

pub fn render_issues(issues: &[Issue], name: Option<&str>) -> Vec<String> {
    issues
        .iter()
        .map(|issue| render_issue(issue, name))
        .collect()
}

/// `2 errors, 1 warning`.
pub fn issue_summary(issues: &[Issue]) -> String {
    let errors = issues
        .iter()
        .filter(|issue| issue.severity == xpl_core::IssueSeverity::Error)
        .count();
    let warnings = issues.len() - errors;
    format!(
        "{}, {}",
        plural(errors, "error"),
        plural(warnings, "warning")
    )
}
