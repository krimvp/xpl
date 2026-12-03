//! Port of `packages/cli/src/args.ts`.
//!
//! Command-line parsing. Every command declares its options; the global ones (`--root`, `--json`,
//! `--index`, `-h`, `-v`) are added to all of them, so they may appear before or after the command name.
//!
//! TypeScript builds on `node:util` `parseArgs`. There is no such thing in Rust, and no `clap` (PORTING.md):
//! [`parse_args`] below is a hand port of the part of `parseArgs` the CLI uses, token for token, and
//! [`parse_command_args`] writes xpl's own error texts where TypeScript rewrites Node's.

use std::sync::LazyLock;

use indexmap::IndexMap;
use xpl_core::util::{js_trim, utf16_len};

use crate::errors::{CliError, CliResult};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OptionType {
    Boolean,
    String,
}

/// One option of a command. In TypeScript the name is the key of the `OptionDefs` record; here it is a field
/// and `OptionDefs` is a list, in the order help prints.
#[derive(Clone, Debug)]
pub struct OptionDef {
    pub name: String,
    /// `type` in TypeScript.
    pub kind: OptionType,
    pub short: Option<char>,
    pub multiple: bool,
    /// Placeholder shown in help for options with a value, e.g. `<n>`.
    pub arg: Option<String>,
    pub desc: String,
}
pub type OptionDefs = Vec<OptionDef>;

impl OptionDef {
    /// `name: { type: "boolean", desc }`.
    pub fn boolean(name: &str, desc: impl Into<String>) -> OptionDef {
        OptionDef {
            name: name.to_string(),
            kind: OptionType::Boolean,
            short: None,
            multiple: false,
            arg: None,
            desc: desc.into(),
        }
    }

    /// `name: { type: "string", arg, desc }`.
    pub fn string(name: &str, arg: &str, desc: impl Into<String>) -> OptionDef {
        OptionDef {
            name: name.to_string(),
            kind: OptionType::String,
            short: None,
            multiple: false,
            arg: Some(arg.to_string()),
            desc: desc.into(),
        }
    }

    /// `short: "o"`.
    pub fn short(mut self, short: char) -> OptionDef {
        self.short = Some(short);
        self
    }

    /// `multiple: true`: the option may be repeated; read it with [`Args::list`].
    pub fn multiple(mut self) -> OptionDef {
        self.multiple = true;
        self
    }
}

static GLOBAL_OPTIONS: LazyLock<OptionDefs> = LazyLock::new(|| {
    vec![
        OptionDef::string(
            "root",
            "<dir>",
            "Repository root (default: current directory)",
        ),
        OptionDef::boolean("json", "Machine-readable JSON output"),
        OptionDef::string(
            "index",
            "<path>",
            "Symbol index to use (default: the guide's own index, else the index of the current commit id, else the newest)",
        ),
        OptionDef::boolean("help", "Show help").short('h'),
        OptionDef::boolean("version", "Show the version").short('v'),
    ]
});

/// `GLOBAL_OPTIONS`.
pub fn global_options() -> &'static [OptionDef] {
    &GLOBAL_OPTIONS
}

/// `{ ...GLOBAL_OPTIONS, ...options }`: the global options, then the command's own. An option of the command
/// with the name of a global one replaces it and keeps its place, as a spread does.
pub fn with_global_options(options: &[OptionDef]) -> OptionDefs {
    let mut all: OptionDefs = GLOBAL_OPTIONS.clone();
    for def in options {
        match all.iter_mut().find(|known| known.name == def.name) {
            Some(known) => *known = def.clone(),
            None => all.push(def.clone()),
        }
    }
    all
}

/// The value `parseArgs` stores for an option: `string | boolean | (string | boolean)[]`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ArgValue {
    Bool(bool),
    Str(String),
    List(Vec<ArgValue>),
}

impl From<bool> for ArgValue {
    fn from(value: bool) -> ArgValue {
        ArgValue::Bool(value)
    }
}
impl From<&str> for ArgValue {
    fn from(value: &str) -> ArgValue {
        ArgValue::Str(value.to_string())
    }
}
impl From<String> for ArgValue {
    fn from(value: String) -> ArgValue {
        ArgValue::Str(value)
    }
}
impl From<Vec<String>> for ArgValue {
    fn from(value: Vec<String>) -> ArgValue {
        ArgValue::List(value.into_iter().map(ArgValue::Str).collect())
    }
}

/// `{ min?, max? }` of [`Args::int_bounds`].
const MAX_SAFE_INTEGER: i64 = 9_007_199_254_740_991;

/// Parsed options and positionals of one command, with typed accessors that raise usage errors.
#[derive(Clone, Debug, Default)]
pub struct Args {
    values: IndexMap<String, ArgValue>,
    pub positionals: Vec<String>,
}

impl Args {
    /// `new Args({ precise, out: path }, ["map", name])`: the arguments of a command that another command
    /// runs (`start` and `update` do). Leave out a value that is `undefined` in TypeScript.
    pub fn new<K, P>(
        values: impl IntoIterator<Item = (K, ArgValue)>,
        positionals: impl IntoIterator<Item = P>,
    ) -> Args
    where
        K: Into<String>,
        P: Into<String>,
    {
        Args {
            values: values
                .into_iter()
                .map(|(name, value)| (name.into(), value))
                .collect(),
            positionals: positionals.into_iter().map(Into::into).collect(),
        }
    }

    pub fn flag(&self, name: &str) -> bool {
        self.values.get(name) == Some(&ArgValue::Bool(true))
    }

    pub fn str(&self, name: &str) -> Option<&str> {
        match self.values.get(name) {
            Some(ArgValue::Str(value)) => Some(value),
            _ => None,
        }
    }

    /// Every occurrence of a repeatable option; each value may itself be comma-separated.
    pub fn list(&self, name: &str) -> Vec<String> {
        let raw: Vec<&str> = match self.values.get(name) {
            Some(ArgValue::List(items)) => items
                .iter()
                .filter_map(|item| match item {
                    ArgValue::Str(value) => Some(value.as_str()),
                    _ => None,
                })
                .collect(),
            Some(ArgValue::Str(value)) => vec![value.as_str()],
            _ => Vec::new(),
        };
        raw.into_iter()
            .flat_map(|value| value.split(','))
            .map(js_trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
            .collect()
    }

    /// A non-negative integer option, or `None` when not given.
    pub fn int(&self, name: &str) -> CliResult<Option<i64>> {
        self.int_bounds(name, None, None)
    }

    /// `args.int(name, { min, max })`: an integer option within bounds (default: 0 and up).
    pub fn int_bounds(
        &self,
        name: &str,
        min: Option<i64>,
        max: Option<i64>,
    ) -> CliResult<Option<i64>> {
        let Some(raw) = self.str(name) else {
            return Ok(None);
        };
        let min = min.unwrap_or(0);
        let max = max.unwrap_or(MAX_SAFE_INTEGER);
        let digits = js_trim(raw);
        // a number too long for an i64 is above every bound
        let value = if !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) {
            digits.parse::<i64>().ok()
        } else {
            None
        };
        match value {
            Some(value) if value >= min && value <= max => Ok(Some(value)),
            _ => {
                let need = if max == MAX_SAFE_INTEGER {
                    if min == 0 {
                        "a non-negative integer".to_string()
                    } else {
                        format!("an integer >= {min}")
                    }
                } else {
                    format!("an integer between {min} and {max}")
                };
                Err(CliError::usage(format!(
                    "--{name} must be {need} (got \"{raw}\")"
                )))
            }
        }
    }

    /// One of `allowed`, or `None` when not given. Returns the entry of `allowed`, so a `&'static` list
    /// gives a `&'static str` to match on.
    pub fn choice<'a>(&self, name: &str, allowed: &[&'a str]) -> CliResult<Option<&'a str>> {
        let Some(raw) = self.str(name) else {
            return Ok(None);
        };
        match allowed.iter().find(|candidate| **candidate == raw) {
            Some(found) => Ok(Some(found)),
            None => Err(CliError::usage(format!(
                "--{name} must be one of {} (got \"{raw}\")",
                allowed.join(", ")
            ))),
        }
    }

    /// `args.positionals[i]`, when given.
    pub fn positional(&self, i: usize) -> Option<&str> {
        self.positionals.get(i).map(String::as_str)
    }
}

#[derive(Clone, Debug)]
pub struct PositionalSpec {
    pub name: String,
    /// `required !== false` in TypeScript: true unless said otherwise.
    pub required: bool,
    /// Absorbs every remaining positional.
    pub rest: bool,
}

impl PositionalSpec {
    /// `{ name }`: a required positional.
    pub fn new(name: &str) -> PositionalSpec {
        PositionalSpec {
            name: name.to_string(),
            required: true,
            rest: false,
        }
    }

    /// `{ name, required: false }`.
    pub fn optional(name: &str) -> PositionalSpec {
        PositionalSpec {
            name: name.to_string(),
            required: false,
            rest: false,
        }
    }

    /// `rest: true`.
    pub fn rest(mut self) -> PositionalSpec {
        self.rest = true;
        self
    }
}

/// Parses `argv` (the command name already removed) against a command's option table.
pub fn parse_command_args(
    argv: &[String],
    options: &[OptionDef],
    positionals: &[PositionalSpec],
) -> CliResult<Args> {
    let all = with_global_options(options);
    let parsed = match parse_args(argv, &all, true) {
        Ok(parsed) => parsed,
        Err(error) => return Err(CliError::usage(usage_message(&error, argv, &all))),
    };
    let given = parsed.positionals;
    let required: Vec<&PositionalSpec> = positionals
        .iter()
        .filter(|p| p.required && !p.rest)
        .collect();
    if given.len() < required.len() {
        let missing = required[given.len()];
        return Err(CliError::usage(format!("missing <{}>", missing.name)));
    }
    let has_rest = positionals.iter().any(|p| p.rest);
    if !has_rest && given.len() > positionals.len() {
        return Err(CliError::usage(format!(
            "unexpected argument \"{}\"",
            given[positionals.len()]
        )));
    }
    Ok(Args {
        values: parsed.values,
        positionals: given,
    })
}

/// The text of a `parseArgs` error as xpl prints it. TypeScript gets there by matching Node's English
/// message with three regular expressions; this writes the same texts from the parsed error.
fn usage_message(error: &ParseArgsError, argv: &[String], all: &[OptionDef]) -> String {
    let def = |name: &str| all.iter().find(|def| def.name == name);
    match error {
        // `--limit -1`: parseArgs takes "-1" for an option, and says so in its own words
        ParseArgsError::Ambiguous { raw_name, .. } if raw_name.starts_with("--") => {
            let flag = raw_name;
            // `-${short}` of an option without a short form is "-undefined" in TypeScript
            let short = def(&flag[2..])
                .and_then(|def| def.short)
                .map_or_else(|| "-undefined".to_string(), |short| format!("-{short}"));
            // the value after the first time the option is given, as TypeScript looks it up
            let value = argv
                .iter()
                .position(|a| a == flag || *a == short)
                .and_then(|at| argv.get(at + 1))
                .map_or("undefined", String::as_str);
            let arg = def(&flag[2..]).and_then(|def| def.arg.as_deref()).unwrap_or("");
            // a number option (`<n>`, `<port>`) takes no negative value: say that, not how to write one
            let number = matches!(arg, "<n>" | "<port>" | "<seconds>");
            let negative = value
                .strip_prefix('-')
                .and_then(|rest| rest.chars().next())
                .is_some_and(|c| c.is_ascii_digit());
            if number && negative {
                return format!("{flag} must be a non-negative integer (got \"{value}\")");
            }
            format!(
                "{flag} needs a value (got \"{value}\"; a value that starts with \"-\" is written {flag}={value})"
            )
        }
        // a short option before a dashed value (`-o -x`): TypeScript passes Node's three lines on
        ParseArgsError::Ambiguous { raw_name, name } => format!(
            "Option '{raw_name}' argument is ambiguous.\nDid you forget to specify the option argument for '{raw_name}'?\nTo specify an option argument starting with a dash use '--{name}=-XYZ' or '{raw_name}-XYZ'."
        ),
        ParseArgsError::UnknownOption { raw_name } => {
            // `/Unknown option '([^']+)'/`: the option as typed, up to a quote in it
            let unknown = raw_name.split('\'').next().unwrap_or(raw_name);
            let typed = unknown.trim_start_matches('-');
            let near: Vec<String> = all
                .iter()
                .filter(|def| edit_distance(&def.name, typed) <= 2)
                .map(|def| format!("--{}", def.name))
                .collect();
            if !near.is_empty() {
                format!("unknown option {unknown}. Did you mean: {}?", near.join(", "))
            } else if unknown.starts_with("--")
                && unknown[2..].chars().next().is_some_and(|c| c.is_ascii_alphabetic())
            {
                // `--audience` is an option of another command; `-x` or `-1` may be a value meant for a positional
                format!("unknown option {unknown}")
            } else {
                format!("unknown option {unknown}. A value that starts with \"-\" goes after \"--\".")
            }
        }
        ParseArgsError::MissingValue { short_and_long } => {
            format!("Option '{short_and_long} <value>' argument missing")
        }
        ParseArgsError::TakesNoValue { short_and_long } => {
            format!("Option '{short_and_long}' does not take an argument")
        }
    }
}

/// Levenshtein distance, for "did you mean" suggestions of commands and options. Counts UTF-16 units, as
/// the TypeScript does.
pub fn edit_distance(a: &str, b: &str) -> usize {
    let a: Vec<u16> = a.encode_utf16().collect();
    let b: Vec<u16> = b.encode_utf16().collect();
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for i in 1..=a.len() {
        let mut row = vec![i];
        for j in 1..=b.len() {
            let same = usize::from(a[i - 1] != b[j - 1]);
            row.push((prev[j] + 1).min(row[j - 1] + 1).min(prev[j - 1] + same));
        }
        prev = row;
    }
    prev[b.len()]
}

// ─── node:util parseArgs ────────────────────────────────────────────────────────────────────────
//
// What follows is `parseArgs({ args, options, allowPositionals: true, strict, tokens: true })` of Node 22
// (lib/internal/util/parse_args): `argsToTokens`, then the strict checks and `storeOption`. The CLI never
// sets `default` or `allowNegative`, so neither is here. `tests/args.rs` compares it with Node on a list of
// command lines.

/// One token of `parseArgs`' `tokens`. `index` is the position in `args` the token came from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Token {
    Option {
        name: String,
        raw_name: String,
        index: usize,
        value: Option<String>,
        inline_value: Option<bool>,
    },
    Positional {
        index: usize,
        value: String,
    },
    OptionTerminator {
        index: usize,
    },
}

/// The result of [`parse_args`]: `values`, `positionals` and `tokens`.
#[derive(Clone, Debug, Default)]
pub struct ParsedArgs {
    pub values: IndexMap<String, ArgValue>,
    pub positionals: Vec<String>,
    pub tokens: Vec<Token>,
}

/// What strict `parseArgs` throws. Node's message for each is in [`usage_message`] or in the test.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ParseArgsError {
    /// `Unknown option '--x'`.
    UnknownOption { raw_name: String },
    /// `Option '-o, --out <value>' argument missing`.
    MissingValue { short_and_long: String },
    /// `Option '--json' does not take an argument`.
    TakesNoValue { short_and_long: String },
    /// `Option '--limit' argument is ambiguous.` (the value given starts with `-`).
    Ambiguous { raw_name: String, name: String },
}

fn find_long_option_for_short(short: &str, options: &[OptionDef]) -> String {
    let mut buffer = [0; 4];
    options
        .iter()
        .find(|def| {
            def.short
                .is_some_and(|c| c.encode_utf8(&mut buffer) == short)
        })
        .map_or_else(|| short.to_string(), |def| def.name.clone())
}

fn option_type(options: &[OptionDef], name: &str) -> Option<OptionType> {
    options
        .iter()
        .find(|def| def.name == name)
        .map(|def| def.kind)
}

/// A string of UTF-16 units as text. Half of a surrogate pair (a short option group cut through an emoji)
/// becomes U+FFFD, which is also what Node writes to a terminal for it.
fn text(units: &[u16]) -> String {
    String::from_utf16_lossy(units)
}

const DASH: u16 = b'-' as u16;
const EQUALS: u16 = b'=' as u16;

fn args_to_tokens(args: &[String], options: &[OptionDef]) -> Vec<Token> {
    let mut tokens = Vec::new();
    let mut next_index: usize = 0;
    let mut index: usize = 0;
    let mut group_count = 0usize;
    let mut remaining: std::collections::VecDeque<Vec<u16>> = args
        .iter()
        .map(|arg| arg.encode_utf16().collect())
        .collect();
    while let Some(arg) = remaining.pop_front() {
        // the arguments a short group expands to keep the index of the group
        if group_count > 0 {
            group_count -= 1;
        } else {
            index = next_index;
            next_index += 1;
        }
        let has_next = !remaining.is_empty();

        // Everything after a bare '--' is a positional argument.
        if arg == [DASH, DASH] {
            tokens.push(Token::OptionTerminator { index });
            for rest in remaining.drain(..) {
                tokens.push(Token::Positional {
                    index: next_index,
                    value: text(&rest),
                });
                next_index += 1;
            }
            break;
        }

        let lone_short = arg.len() == 2 && arg[0] == DASH && arg[1] != DASH;
        if lone_short {
            // e.g. '-f'
            let long_option = find_long_option_for_short(&text(&arg[1..2]), options);
            let mut value = None;
            let mut inline_value = None;
            if option_type(options, &long_option) == Some(OptionType::String) && has_next {
                // e.g. '-f', 'bar'
                value = remaining.pop_front().map(|next| text(&next));
                inline_value = Some(false);
            }
            let took_value = value.is_some();
            tokens.push(Token::Option {
                name: long_option,
                raw_name: text(&arg),
                index,
                value,
                inline_value,
            });
            if took_value {
                next_index += 1;
            }
            continue;
        }

        let short_and_more = arg.len() > 2 && arg[0] == DASH && arg[1] != DASH;
        if short_and_more {
            let first_long = find_long_option_for_short(&text(&arg[1..2]), options);
            if option_type(options, &first_long) != Some(OptionType::String) {
                // Expand -fXzy to -f -X -z -y
                let mut expanded: Vec<Vec<u16>> = Vec::new();
                for i in 1..arg.len() {
                    let long_option = find_long_option_for_short(&text(&arg[i..=i]), options);
                    if option_type(options, &long_option) != Some(OptionType::String)
                        || i == arg.len() - 1
                    {
                        // Boolean option, or last short in group. Well formed.
                        expanded.push(vec![DASH, arg[i]]);
                    } else {
                        // String option in middle: expand -abfFILE to -a -b -fFILE
                        let mut with_value = vec![DASH];
                        with_value.extend_from_slice(&arg[i..]);
                        expanded.push(with_value);
                        break; // finished short group
                    }
                }
                group_count = expanded.len();
                for item in expanded.into_iter().rev() {
                    remaining.push_front(item);
                }
                continue;
            }
            // e.g. -fFILE
            tokens.push(Token::Option {
                name: first_long,
                raw_name: text(&arg[..2]),
                index,
                value: Some(text(&arg[2..])),
                inline_value: Some(true),
            });
            continue;
        }

        let long = arg.len() > 2 && arg[0] == DASH && arg[1] == DASH;
        // `arg.includes("=", 3)`: an equals sign right after `--` is part of the name
        let has_equals = long && arg[3.min(arg.len())..].contains(&EQUALS);
        if long && !has_equals {
            // e.g. '--foo'
            let long_option = text(&arg[2..]);
            let mut value = None;
            let mut inline_value = None;
            if option_type(options, &long_option) == Some(OptionType::String) && has_next {
                // e.g. '--foo', 'bar'
                value = remaining.pop_front().map(|next| text(&next));
                inline_value = Some(false);
            }
            let took_value = value.is_some();
            tokens.push(Token::Option {
                name: long_option,
                raw_name: text(&arg),
                index,
                value,
                inline_value,
            });
            if took_value {
                next_index += 1;
            }
            continue;
        }

        if long {
            // e.g. --foo=bar
            let equal_index = arg
                .iter()
                .position(|unit| *unit == EQUALS)
                .unwrap_or(arg.len() - 1);
            let long_option = text(&arg[2..equal_index]);
            tokens.push(Token::Option {
                raw_name: format!("--{long_option}"),
                name: long_option,
                index,
                value: Some(text(&arg[equal_index + 1..])),
                inline_value: Some(true),
            });
            continue;
        }

        tokens.push(Token::Positional {
            index,
            value: text(&arg),
        });
    }
    tokens
}

/// `parseArgs({ args, options, allowPositionals: true, strict, tokens: true })`.
pub fn parse_args(
    args: &[String],
    options: &[OptionDef],
    strict: bool,
) -> Result<ParsedArgs, ParseArgsError> {
    let tokens = args_to_tokens(args, options);
    let mut result = ParsedArgs::default();
    for token in &tokens {
        match token {
            Token::Option {
                name,
                raw_name,
                value,
                inline_value,
                ..
            } => {
                let def = options.iter().find(|def| def.name == *name);
                if strict {
                    // checkOptionUsage
                    let Some(def) = def else {
                        return Err(ParseArgsError::UnknownOption {
                            raw_name: raw_name.clone(),
                        });
                    };
                    let short_and_long = match def.short {
                        Some(short) => format!("-{short}, --{name}"),
                        None => format!("--{name}"),
                    };
                    if def.kind == OptionType::String && value.is_none() {
                        return Err(ParseArgsError::MissingValue { short_and_long });
                    }
                    if def.kind == OptionType::Boolean && value.is_some() {
                        return Err(ParseArgsError::TakesNoValue { short_and_long });
                    }
                    // checkOptionLikeValue
                    let option_like = value
                        .as_deref()
                        .is_some_and(|value| utf16_len(value) > 1 && value.starts_with('-'));
                    if *inline_value != Some(true) && option_like {
                        return Err(ParseArgsError::Ambiguous {
                            raw_name: raw_name.clone(),
                            name: name.clone(),
                        });
                    }
                }
                // storeOption
                if name == "__proto__" {
                    continue;
                }
                let new_value = match value {
                    Some(value) => ArgValue::Str(value.clone()),
                    None => ArgValue::Bool(true),
                };
                if def.is_some_and(|def| def.multiple) {
                    match result.values.get_mut(name) {
                        Some(ArgValue::List(items)) => items.push(new_value),
                        _ => {
                            result
                                .values
                                .insert(name.clone(), ArgValue::List(vec![new_value]));
                        }
                    }
                } else {
                    result.values.insert(name.clone(), new_value);
                }
            }
            Token::Positional { value, .. } => result.positionals.push(value.clone()),
            Token::OptionTerminator { .. } => {}
        }
    }
    result.tokens = tokens;
    Ok(result)
}
