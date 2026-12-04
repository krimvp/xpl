//! Port of `packages/cli/src/target.ts`.
//!
//! What a command argument names: repo, `dir:`, `file:` or `sym:` (ARCHITECTURE.md §4.3), resolved
//! against the index through core's `normalize_element_id`, so `src/a.ts#A.b`, `src/a.ts` and `./src/`
//! work too, and mistakes come back with core's "did you mean" suggestions.

use std::sync::LazyLock;

use regex::Regex;
use xpl_core::{
    normalize_element_id, parse_id, IndexModel, IndexedFile, IndexedSymbol, NormalizeIdOptions,
    ParsedId, SymbolId, SymbolKind, TextCache, REPO_ID,
};

use crate::errors::{CliError, CliResult};
use crate::format::editor_line_count;

/// The file and the symbol borrow from the model the target was resolved against.
#[derive(Clone, Debug, PartialEq)]
pub enum Target<'a> {
    Repo,
    Dir {
        id: String,
        path: String,
    },
    File {
        id: String,
        path: String,
        file: &'a IndexedFile,
    },
    Symbol {
        id: String,
        symbol_id: SymbolId,
        symbol: &'a IndexedSymbol,
    },
}

pub const REPO_TARGET: Target<'static> = Target::Repo;

impl Target<'_> {
    /// `target.id`.
    pub fn id(&self) -> &str {
        match self {
            Target::Repo => REPO_ID,
            Target::Dir { id, .. } | Target::File { id, .. } | Target::Symbol { id, .. } => id,
        }
    }

    /// `target.type`: `repo`, `dir`, `file` or `symbol`.
    pub fn type_name(&self) -> &'static str {
        match self {
            Target::Repo => "repo",
            Target::Dir { .. } => "dir",
            Target::File { .. } => "file",
            Target::Symbol { .. } => "symbol",
        }
    }
}

/// The third argument of `resolveTarget`.
#[derive(Clone, Copy)]
pub struct TargetKinds<'k> {
    pub kinds: &'k [SymbolKind],
    pub kind_hint: &'k str,
}

/// `/\.? Did you mean: .*\?$/`.
static DID_YOU_MEAN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\.? Did you mean: [^\n\r\u{2028}\u{2029}]*\?$").expect("a valid pattern")
});
/// `/^(?:sym|file|dir):/`.
static ID_PREFIX: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(?:sym|file|dir):").expect("a valid pattern"));
/// `/^([^#]*\/)?([^#/]+)\.[A-Za-z]+$/`.
static FILE_EXTENSION: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^([^#]*/)?([^#/]+)\.[A-Za-z]+$").expect("a valid pattern"));

pub fn resolve_target<'a>(model: &'a IndexModel, input: &str) -> CliResult<Target<'a>> {
    resolve_target_of(model, input, None)
}

/// `kinds`: the symbol kinds the command takes. A suggestion of another kind (an interface for a command that needs an
/// enum) is dropped, so the next run is not refused for it; with none left, `kind_hint` says how to find one.
pub fn resolve_target_of<'a>(
    model: &'a IndexModel,
    input: &str,
    kinds: Option<TargetKinds<'_>>,
) -> CliResult<Target<'a>> {
    let normalized = normalize_element_id(input, model, NormalizeIdOptions::default());
    let id = match normalized {
        Ok(id) => id,
        Err(normalized) => {
            if let (Some(kinds), Some(candidates)) = (
                kinds,
                normalized
                    .candidates
                    .as_ref()
                    .filter(|candidates| !candidates.is_empty()),
            ) {
                let kept: Vec<&String> = candidates
                    .iter()
                    .filter(|id| {
                        let sym = match parse_id(id) {
                            ParsedId::Symbol { symbol_id, .. } => model.symbol(symbol_id),
                            _ => None,
                        };
                        sym.is_some_and(|sym| kinds.kinds.contains(&sym.kind))
                    })
                    .collect();
                let base = DID_YOU_MEAN.replace(&normalized.error, "");
                return Err(if kept.is_empty() {
                    CliError::new(format!("{base}. {}", kinds.kind_hint))
                } else {
                    let list: Vec<&str> = kept.iter().map(|id| id.as_str()).collect();
                    CliError::new(format!("{base}. Did you mean: {}?", list.join(", ")))
                        .extra("candidates", list)
                });
            }
            // nothing close to suggest: say how to find an id
            let stripped = ID_PREFIX.replace(input, "");
            // a file's name without its extension (`src/nope.ts`: nope)
            let named = FILE_EXTENSION.replace(&stripped, "${1}${2}");
            let word = named
                .split(['#', '/', '.'])
                .rfind(|part| !part.is_empty())
                .unwrap_or(input);
            let no_candidates = normalized
                .candidates
                .as_ref()
                .is_none_or(|candidates| candidates.is_empty());
            let hint = if no_candidates
                && !normalized.error.contains("`xpl outline")
                && !normalized.error.contains("`xpl search")
            {
                format!(" Find ids with `xpl search {word}` or `xpl outline`.")
            } else {
                String::new()
            };
            let mut error = CliError::new(format!("{}{hint}", normalized.error));
            if let Some(candidates) = normalized.candidates {
                error = error.extra("candidates", candidates);
            }
            return Err(error);
        }
    };
    match parse_id(&id) {
        ParsedId::Repo => Ok(REPO_TARGET),
        ParsedId::Dir { path } => Ok(Target::Dir {
            path: path.to_string(),
            id: id.clone(),
        }),
        ParsedId::File { path } => {
            let file = model
                .file(path)
                .ok_or_else(|| CliError::new(format!("unknown file \"{path}\"")))?;
            Ok(Target::File {
                path: path.to_string(),
                file,
                id: id.clone(),
            })
        }
        ParsedId::Symbol { symbol_id, .. } => {
            let symbol = model
                .symbol(symbol_id)
                .ok_or_else(|| CliError::new(format!("unknown symbol \"{symbol_id}\"")))?;
            Ok(Target::Symbol {
                symbol_id: symbol_id.to_string(),
                symbol,
                id: id.clone(),
            })
        }
        _ => Err(CliError::new(format!(
            "\"{input}\" is not something the index knows: use repo, dir:<path>, file:<path> or sym:<file>#<symbol> \
             (the ids of groups, concepts, arrows and steps exist only in a guide)"
        ))),
    }
}

fn file_scope(model: &IndexModel, path: &str, out: &mut Vec<SymbolId>) {
    out.push(model.module_scope_id(path));
    out.extend(model.symbols_in_file(path).iter().map(|s| s.id.clone()));
}

fn symbol_subtree(model: &IndexModel, id: &str, out: &mut Vec<SymbolId>) {
    out.push(id.to_string());
    for child in model.child_symbols(id).iter() {
        symbol_subtree(model, &child.id, out);
    }
}

/// The reference endpoints a target contains: a symbol and its descendants; a file's module scope
/// (`<file>#`) and all its symbols; a directory's files likewise; everything for the repo.
pub fn subtree_ids(model: &IndexModel, target: &Target<'_>) -> Vec<SymbolId> {
    let mut out: Vec<SymbolId> = Vec::new();
    match target {
        Target::Symbol { symbol_id, .. } => symbol_subtree(model, symbol_id, &mut out),
        Target::File { path, .. } => file_scope(model, path, &mut out),
        Target::Dir { path, .. } => {
            for path in model.files_under(path) {
                file_scope(model, path, &mut out);
            }
        }
        Target::Repo => {
            for file in model.files().iter() {
                file_scope(model, &file.path, &mut out);
            }
        }
    }
    out
}

/// One line naming a target: `sym:src/a.ts#A.b (method) src/a.ts:12-30`. A file ends at its last line as `wc -l`
/// counts it when its text is given.
pub fn describe_target(target: &Target<'_>, texts: Option<&TextCache<'_>>) -> String {
    match target {
        Target::Repo => "repo".to_string(),
        Target::Dir { id, .. } => format!("{id} (dir)"),
        Target::File { id, path, file } => {
            let lines = texts.and_then(|texts| texts.lines(path));
            format!(
                "{id} ({}) {path}:1-{}",
                file.language,
                editor_line_count(lines.as_deref(), file.lines)
            )
        }
        Target::Symbol { id, symbol, .. } => format!(
            "{id} ({}) {}:{}-{}",
            symbol.kind, symbol.file, symbol.range.start_line, symbol.range.end_line
        ),
    }
}
