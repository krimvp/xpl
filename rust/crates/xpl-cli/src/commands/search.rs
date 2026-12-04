//! Port of `packages/cli/src/commands/search.ts`.

use serde_json::{json, Value};
use xpl_core::util::JsonMap;
use xpl_core::{
    matches_glob, query, IndexModel, QueryHit, QueryKind, QueryOptions, Range, SourceScope,
    SymbolIndex, TextCache, TextOrigin,
};

use crate::args::{Args, OptionDef, PositionalSpec};
use crate::command::CommandSpec;
use crate::context::Ctx;
use crate::errors::{CliError, CliResult};
use crate::format::{plural, truncate};
use crate::repo::{open_workspace, OpenOptions, Workspace};
use crate::target::{resolve_target, Target};

const DEFAULT_LIMIT: i64 = 50;
const MAX_TEXT: usize = 160;

/// Where hits may lie: which files are searched, and for a symbol scope which lines of them.
struct Scope {
    entries: Vec<ScopeEntry>,
}

/// `ScopeEntry.file`, and for a symbol scope its `range`: only these lines of the file.
enum ScopeEntry {
    Glob(String),
    Repo,
    /// The directory's path and a slash.
    Dir(String),
    File(String),
    Symbol {
        file: String,
        range: Range,
    },
}

impl ScopeEntry {
    fn file(&self, path: &str) -> bool {
        match self {
            ScopeEntry::Glob(pattern) => matches_glob(path, pattern),
            ScopeEntry::Repo => true,
            ScopeEntry::Dir(prefix) => path.starts_with(prefix.as_str()),
            ScopeEntry::File(file) | ScopeEntry::Symbol { file, .. } => path == file,
        }
    }
}

impl SourceScope for Scope {
    fn has_file(&self, path: &str) -> bool {
        self.entries.iter().any(|entry| entry.file(path))
    }

    fn has_line(&self, path: &str, line: i64) -> bool {
        self.entries.iter().any(|entry| {
            entry.file(path)
                && match entry {
                    ScopeEntry::Symbol { range, .. } => {
                        line >= range.start_line && line <= range.end_line
                    }
                    _ => true,
                }
        })
    }
}

/// `--under`: a directory, a file or a symbol id (any form the other commands take), or a glob on repo paths
/// (`src/flask/**`, `tests/*.py`; a pattern without a slash matches file names at any depth). Several values
/// (repeated or comma-separated) widen the scope. An id the index does not know is an error with suggestions.
fn parse_scope(ws: &Workspace, values: &[String]) -> CliResult<Option<Scope>> {
    if values.is_empty() {
        return Ok(None);
    }
    let mut entries: Vec<ScopeEntry> = Vec::new();
    for raw in values {
        // `raw.replace(/^(?:\.?\/)+/, "")`
        let mut value = raw.as_str();
        while let Some(rest) = value.strip_prefix("./").or_else(|| value.strip_prefix('/')) {
            value = rest;
        }
        if value.is_empty() {
            return Err(CliError::usage(
                "--under is empty: give a directory, a file or a glob",
            ));
        }
        if value.contains(['*', '?']) {
            entries.push(ScopeEntry::Glob(value.to_string()));
            continue;
        }
        entries.push(match resolve_target(&ws.model, value)? {
            Target::Repo => ScopeEntry::Repo,
            Target::Dir { path, .. } => ScopeEntry::Dir(format!("{path}/")),
            Target::File { path, .. } => ScopeEntry::File(path),
            Target::Symbol { symbol, .. } => ScopeEntry::Symbol {
                file: symbol.file.clone(),
                range: symbol.range,
            },
        });
    }
    Ok(Some(Scope { entries }))
}

pub fn search_command() -> CommandSpec {
    CommandSpec::new(
        "search",
        "xpl search <pattern> [--regex] [-i] [--limit <n>] [--under <dir|glob>] [--code]",
        "Search the text; print each hit with its symbol id and offset",
        run,
    )
    .details([
        "Searches the text of every indexed file, line by line. The pattern is a substring, or a regex with --regex.",
        "Each hit is <file>:<line>  <symbol id> +<offset>  <line text>.",
        "+<offset> is the line's offset in that symbol, from 0: the number a span uses.",
        "Code comes first, then config (yaml, json, toml), then docs and other text. --code keeps only code.",
        "--under keeps the search in a folder, a file, a symbol or a glob (dir:src/flask, tests/**).",
    ])
    .option(OptionDef::boolean("regex", "Treat the pattern as a JavaScript regular expression"))
    .option(OptionDef::boolean("ignore-case", "Case-insensitive match").short('i'))
    .option(OptionDef::string("limit", "<n>", format!("Show at most n hits (default {DEFAULT_LIMIT}, 0 = all); the total is always counted")))
    .option(OptionDef::string("under", "<dir|glob>", "Only search here: a folder, file or symbol id, or a glob (tests/**)").multiple())
    .option(OptionDef::boolean("code", "Only files in a code language (not docs, text or config); code comes first anyway"))
    .positional(PositionalSpec::new("pattern"))
}

pub fn run(ctx: &Ctx, args: &Args) -> CliResult {
    let pattern = args.positional(0).unwrap_or("");
    if pattern.is_empty() {
        return Err(CliError::usage("the search pattern is empty"));
    }
    let ignore_case = args.flag("ignore-case");
    let regex = args.flag("regex");
    let code_only = args.flag("code");
    let limit = args.int("limit")?.unwrap_or(DEFAULT_LIMIT);
    let under = args.list("under");

    // Syntax errors take precedence over a missing workspace, as in the other query commands.
    if regex {
        // `new RegExp(pattern, flags)`: core's engine for JavaScript patterns is private to `query`, so the
        // pattern is compiled by a search of an index that has no files. The message is the same.
        let nothing = IndexModel::new(SymbolIndex::default());
        query(
            &nothing,
            &TextCache::new(|_| None),
            &QueryOptions {
                pattern,
                regex,
                ignore_case,
                kinds: Some(&[QueryKind::Source]),
                limit: Some(0),
                offset: None,
                code_only: false,
                scope: None,
                guides: &[],
                text_origin: None,
            },
        )
        .map_err(|error| CliError::usage(error.message))?;
    }

    let ws = open_workspace(ctx, OpenOptions::default())?;
    let scope = parse_scope(&ws, &under)?;
    let result = query(
        &ws.model,
        ws.texts(),
        &QueryOptions {
            pattern,
            regex,
            ignore_case,
            code_only,
            limit: Some(limit),
            offset: None,
            scope: scope.as_ref().map(|scope| scope as &dyn SourceScope),
            kinds: Some(&[QueryKind::Source]),
            guides: &[],
            text_origin: Some(TextOrigin::WorkingTree),
        },
    )
    .map_err(|error| CliError::usage(error.message))?;
    let hits: Vec<_> = result
        .hits
        .iter()
        .filter_map(|hit| match hit {
            QueryHit::Source(hit) => Some(hit),
            _ => None,
        })
        .collect();
    let total = result.total;
    let searched = result.scope.searched_files.len();
    let file_count = result.matched_files;
    if !result.scope.unavailable_files.is_empty() {
        ctx.warn(&format!(
            "source unavailable for {}: {}",
            plural(result.scope.unavailable_files.len(), "indexed file"),
            result.scope.unavailable_files.join(", ")
        ));
    }

    if ctx.json {
        let mut data = JsonMap::new();
        data.insert("pattern".to_string(), json!(pattern));
        data.insert("regex".to_string(), json!(regex));
        data.insert("ignoreCase".to_string(), json!(ignore_case));
        if !under.is_empty() {
            data.insert("under".to_string(), json!(under));
        }
        if code_only {
            data.insert("code".to_string(), json!(true));
        }
        data.insert("searched".to_string(), json!(searched));
        data.insert("total".to_string(), json!(total));
        data.insert("files".to_string(), json!(file_count));
        data.insert(
            "hits".to_string(),
            Value::Array(
                hits.iter()
                    .map(|hit| {
                        json!({
                            "file": hit.file,
                            "line": hit.line,
                            "id": hit.id,
                            "offset": hit.offset,
                            "text": hit.text,
                        })
                    })
                    .collect(),
            ),
        );
        data.insert(
            "scope".to_string(),
            serde_json::to_value(&result.scope).unwrap_or(Value::Null),
        );
        ctx.emit(Value::Object(data));
        return Ok(0);
    }
    if total == 0 {
        let mut whereabouts: Vec<String> = Vec::new();
        if !under.is_empty() {
            whereabouts.push(format!("under {}", under.join(", ")));
        }
        if code_only {
            whereabouts.push("code files only".to_string());
        }
        let quote = if regex { "/" } else { "\"" };
        ctx.out(&format!(
            "no matches for {quote}{pattern}{quote} in {}{}",
            plural(searched, "indexed file"),
            if whereabouts.is_empty() {
                String::new()
            } else {
                format!(" ({})", whereabouts.join(", "))
            }
        ));
        return Ok(0);
    }
    let mut lines: Vec<String> = hits
        .iter()
        .map(|hit| {
            format!(
                "{}:{}  {} +{}  {}",
                hit.file,
                hit.line,
                hit.id,
                hit.offset,
                truncate(&hit.text, MAX_TEXT)
            )
        })
        .collect();
    if total > hits.len() {
        lines.push(format!(
            "... {} more matches (showing {} of {total} in {}); raise --limit or narrow the pattern{}",
            total - hits.len(),
            hits.len(),
            plural(file_count, "file"),
            if under.is_empty() {
                " (--under <dir>, --code)"
            } else {
                ""
            }
        ));
    }
    ctx.out(&lines.join("\n"));
    Ok(0)
}
