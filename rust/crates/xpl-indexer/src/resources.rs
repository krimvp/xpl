//! Port of `packages/indexer/src/resources.ts`.
//!
//! Files a piece of code loads or discovers by path (ARCHITECTURE.md §3, Resources). `collect_resource_sites`
//! reads one parsed file: imports of data files, and calls that read a file or expand a glob, where the path
//! is built from literals, `__dirname`, `__file__` and joins. `resolve_resources` runs once per build and
//! keeps the sites whose path names files of the repository.
//!
//! How the Rust differs from the TypeScript:
//!
//! - `collect_resource_sites` walks the tree with its own stack in place of recursion; the nodes come in the
//!   same order.
//! - A double-quoted literal with the escape of half a surrogate pair (`"\ud83d"`) is a string to `JSON.parse`
//!   and no string here: a Rust string cannot hold it. TypeScript makes a site with a path no file has.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};
use xpl_core::{
    glob_to_reg_exp, FileLanguage, FilePath, Range, ResourceKind, ResourceReference,
    ResourceResolution,
};

use crate::ast::node_span;
use crate::files::{node_join, posix_normalize};
use crate::languages::types::FileContext;
use crate::symbols::{SymbolEntry, SymbolLookup};
use crate::syntax::Node;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResourceSite {
    pub file: String,
    pub path: String,
    /// `loads` or `discovers`.
    pub kind: ResourceKind,
    pub site: Range,
    pub resolution: ResourceResolution,
}

#[derive(Clone)]
struct PathValue {
    path: String,
    inferred: bool,
}

/// `/^(?:[a-z]+:|\/|\\)/i`. Without the `u` flag, `i` folds only ASCII letters onto `[a-z]`.
fn external_path(path: &str) -> bool {
    if path.starts_with(['/', '\\']) {
        return true;
    }
    let letters = path.bytes().take_while(u8::is_ascii_alphabetic).count();
    letters > 0 && path.as_bytes().get(letters) == Some(&b':')
}

/// `path.posix.dirname(path)` of Node.
pub(crate) fn posix_dirname(path: &str) -> &str {
    let bytes = path.as_bytes();
    if bytes.is_empty() {
        return ".";
    }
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
            // We saw the first non-path separator
            matched_slash = false;
        }
    }
    match end {
        None if has_root => "/",
        None => ".",
        Some(1) if has_root => "//",
        Some(end) => &path[..end],
    }
}

fn literal(node: Node<'_>) -> Option<String> {
    let text = node.text();
    let kind = node.kind();
    if !kind.contains("string") && !kind.contains("template") {
        return None;
    }
    // `/^(?:"[^]*"|'[^]*'|`[^]*`)$/`: one quote at both ends
    let mut chars = text.chars();
    let (first, last) = (chars.next()?, chars.next_back()?);
    if first != last || !matches!(first, '"' | '\'' | '`') {
        return None;
    }
    if text.contains("${") || kind.contains("interpolation") {
        return None;
    }
    if first == '"' {
        // `JSON.parse(text)`
        return serde_json::from_str::<String>(text).ok();
    }
    let inner = &text[1..text.len() - 1];
    if first == '`' {
        return Some(inner.to_string());
    }
    // `/\\[^'\\]/`: a backslash before anything but a quote or a backslash, at any place of the text
    let mut previous = None;
    for c in text.chars() {
        if previous == Some('\\') && c != '\'' && c != '\\' {
            return None;
        }
        previous = Some(c);
    }
    // `.replace(/\\(['\\])/g, "$1")`
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars().peekable();
    while let Some(c) = chars.next() {
        match chars.peek() {
            Some(&next @ ('\'' | '\\')) if c == '\\' => {
                out.push(next);
                chars.next();
            }
            _ => out.push(c),
        }
    }
    Some(out)
}

fn callee(node: Node<'_>) -> Option<Node<'_>> {
    node.child_for_field_name("function")
        .or_else(|| node.child_for_field_name("constructor"))
}

fn receiver(node: Node<'_>) -> Option<Node<'_>> {
    node.child_for_field_name("object")
        .or_else(|| node.child_for_field_name("value"))
        .or_else(|| node.child_for_field_name("operand"))
}

/// `fn.text.split(".").pop()`
fn last_name(text: &str) -> &str {
    text.rsplit('.').next().unwrap_or(text)
}

/// `node.childForFieldName("arguments")?.namedChildren ?? []`: comments count here.
fn arguments_of(node: Node<'_>) -> Vec<Node<'_>> {
    node.child_for_field_name("arguments")
        .map(Node::named_children)
        .unwrap_or_default()
}

fn join(parts: &[&str]) -> String {
    node_join("", parts)
}

fn evaluate(node: Option<Node<'_>>, ctx: &FileContext<'_>, depth: usize) -> Option<PathValue> {
    let node = node?;
    if depth > 12 {
        return None;
    }
    if let Some(text) = literal(node) {
        return Some(PathValue {
            path: text,
            inferred: false,
        });
    }
    let kind = node.kind();
    if kind == "identifier" {
        let path = match node.text() {
            "__dirname" => posix_dirname(ctx.file),
            "__file__" => ctx.file,
            _ => return None,
        };
        return Some(PathValue {
            path: path.to_string(),
            inferred: false,
        });
    }
    if kind == "parenthesized_expression" {
        return evaluate(node.named_child(0), ctx, depth + 1);
    }
    if ["attribute", "member_expression", "selector_expression"].contains(&kind) {
        let name = node
            .child_for_field_name("attribute")
            .or_else(|| node.child_for_field_name("property"))
            .or_else(|| node.child_for_field_name("field"))
            .map_or("", Node::text);
        let base = evaluate(receiver(node), ctx, depth + 1)?;
        if name == "parent" {
            return Some(PathValue {
                path: posix_dirname(&base.path).to_string(),
                inferred: base.inferred,
            });
        }
        if name == "pathname" || name == "href" {
            return Some(base);
        }
    }
    if ["binary_expression", "binary_operator", "boolean_operator"].contains(&kind) {
        let left = evaluate(node.child_for_field_name("left"), ctx, depth + 1);
        let right = evaluate(node.child_for_field_name("right"), ctx, depth + 1);
        let operator = node
            .child_for_field_name("operator")
            .or_else(|| node.children().into_iter().find(|child| !child.is_named()))
            .map_or("", Node::text);
        if let (Some(left), Some(right)) = (&left, &right) {
            let inferred = left.inferred || right.inferred;
            if operator == "/" {
                if external_path(&right.path) {
                    return None;
                }
                return Some(PathValue {
                    path: join(&[&left.path, &right.path]),
                    inferred,
                });
            }
            if operator == "+" {
                return Some(PathValue {
                    path: format!("{}{}", left.path, right.path),
                    inferred,
                });
            }
        }
        if let (true, Some(right)) = (["??", "||", "or"].contains(&operator), right) {
            return Some(PathValue {
                path: right.path,
                inferred: true,
            });
        }
    }
    if ["call", "call_expression", "new_expression"].contains(&kind) {
        let function = callee(node);
        // without a callee the name is `undefined`, which is none of the names below
        let name = function.map(|function| last_name(function.text()));
        let args = arguments_of(node);
        let first = args.first().copied();
        if name == Some("Path") || name == Some("PurePath") {
            return evaluate(first, ctx, depth + 1);
        }
        if name == Some("URL")
            && args
                .get(1)
                .is_some_and(|arg| arg.text() == "import.meta.url")
        {
            let value = evaluate(first, ctx, depth + 1)?;
            if external_path(&value.path) {
                return None;
            }
            return Some(PathValue {
                path: join(&[posix_dirname(ctx.file), &value.path]),
                inferred: value.inferred,
            });
        }
        if let Some(name @ ("join" | "joinpath" | "resolve")) = name {
            let mut values: Vec<Option<PathValue>> = args
                .iter()
                .map(|arg| evaluate(Some(*arg), ctx, depth + 1))
                .collect();
            if let (true, Some(function)) = (name == "joinpath", function) {
                values.insert(0, evaluate(receiver(function), ctx, depth + 1));
            }
            let values: Vec<PathValue> = values.into_iter().collect::<Option<_>>()?;
            if values.is_empty() {
                return None;
            }
            if (name != "join" || ctx.language == FileLanguage::Python)
                && values.iter().any(|value| external_path(&value.path))
            {
                return None;
            }
            let paths: Vec<&str> = values.iter().map(|value| value.path.as_str()).collect();
            return Some(PathValue {
                path: join(&paths),
                inferred: values.iter().any(|value| value.inferred),
            });
        }
    }
    None
}

pub fn collect_resource_sites(ctx: &FileContext<'_>) -> Vec<ResourceSite> {
    if !matches!(
        ctx.language,
        FileLanguage::Typescript
            | FileLanguage::Tsx
            | FileLanguage::Javascript
            | FileLanguage::Python
            | FileLanguage::Go
    ) {
        return Vec::new();
    }
    let mut result: Vec<ResourceSite> = Vec::new();
    let site_of = |node: Node<'_>| -> Range {
        let span = node_span(node, ctx.lines);
        Range {
            start_line: span.start_line,
            start_col: Some(span.start_col),
            end_line: span.end_line,
            end_col: Some(span.end_col),
        }
    };
    let mut stack = vec![ctx.tree.root_node()];
    while let Some(node) = stack.pop() {
        if node.is("import_statement") && !node.children().iter().any(|child| child.is("type")) {
            let path = evaluate(node.child_for_field_name("source"), ctx, 0).map(|v| v.path);
            if let Some(path) = path {
                // `/^\.\.?\//` and `/\.(?:json|yaml|yml|toml)$/`
                let relative = path.starts_with("./") || path.starts_with("../");
                let data = [".json", ".yaml", ".yml", ".toml"]
                    .iter()
                    .any(|end| path.ends_with(end));
                if relative && data {
                    result.push(ResourceSite {
                        file: ctx.file.to_string(),
                        path: posix_normalize(&join(&[posix_dirname(ctx.file), &path])),
                        kind: ResourceKind::Loads,
                        site: site_of(node),
                        resolution: ResourceResolution::Static,
                    });
                }
            }
        }
        if node.is("call") || node.is("call_expression") {
            let function = callee(node);
            let name = function.map_or("", |function| last_name(function.text()));
            let glob = matches!(name, "glob" | "Glob" | "globSync" | "iglob" | "rglob");
            let read = matches!(
                name,
                "readFile"
                    | "readFileSync"
                    | "ReadFile"
                    | "readTextFile"
                    | "open"
                    | "read_text"
                    | "read_bytes"
            );
            // `/^(?:load|read)(?:Config|Configuration|Plugins|Template|Schema)$/`
            let custom = name
                .strip_prefix("load")
                .or_else(|| name.strip_prefix("read"))
                .is_some_and(|rest| {
                    matches!(
                        rest,
                        "Config" | "Configuration" | "Plugins" | "Template" | "Schema"
                    )
                });
            if glob || read || custom {
                let args = arguments_of(node);
                let mut value = evaluate(args.first().copied(), ctx, 0);
                if name == "read_text" || name == "read_bytes" {
                    value = evaluate(function.and_then(receiver), ctx, 0);
                }
                if let (true, Some(function), Some(found)) = (glob, function, value.clone()) {
                    let object = receiver(function);
                    if let Some(base) = evaluate(object, ctx, 0) {
                        let middle = if name == "rglob" { "**" } else { "" };
                        value = Some(PathValue {
                            path: join(&[&base.path, middle, &found.path]),
                            inferred: base.inferred || found.inferred,
                        });
                    } else if object.is_some_and(|object| object.text() == "import.meta") {
                        value = Some(PathValue {
                            path: join(&[posix_dirname(ctx.file), &found.path]),
                            inferred: found.inferred,
                        });
                    } else if name == "rglob" {
                        value = None;
                    }
                    if let Some(options) = args.get(1).filter(|o| o.text().contains("cwd")) {
                        let pair = options.named_children().into_iter().find(|child| {
                            child
                                .child_for_field_name("key")
                                .is_some_and(|key| key.text().replace(['"', '\''], "") == "cwd")
                        });
                        let cwd =
                            evaluate(pair.and_then(|p| p.child_for_field_name("value")), ctx, 0);
                        value = match (cwd, value) {
                            (Some(cwd), Some(value)) => Some(PathValue {
                                path: join(&[&cwd.path, &value.path]),
                                inferred: cwd.inferred || value.inferred,
                            }),
                            _ => None,
                        };
                    }
                }
                if let Some(value) =
                    value.filter(|value| !value.path.is_empty() && !external_path(&value.path))
                {
                    let path = posix_normalize(&value.path);
                    if path != ".." && !path.starts_with("../") {
                        result.push(ResourceSite {
                            file: ctx.file.to_string(),
                            path,
                            kind: if glob {
                                ResourceKind::Discovers
                            } else {
                                ResourceKind::Loads
                            },
                            site: site_of(node),
                            resolution: if value.inferred || custom {
                                ResourceResolution::Inferred
                            } else {
                                ResourceResolution::Static
                            },
                        });
                    }
                }
            }
        }
        stack.extend(node.named_children().into_iter().rev());
    }
    result
}

pub fn resolve_resources(
    sites: &[ResourceSite],
    files: &[FilePath],
    symbols: &[SymbolEntry],
) -> Vec<ResourceReference> {
    let known: HashSet<&str> = files.iter().map(String::as_str).collect();
    let lookup = SymbolLookup::new(symbols);
    let mut out = Vec::new();
    for site in sites {
        let targets: Vec<FilePath> = if site.kind == ResourceKind::Discovers {
            let pattern = glob_to_reg_exp(&site.path);
            files
                .iter()
                .filter(|file| pattern.test(file))
                .cloned()
                .collect()
        } else if known.contains(site.path.as_str()) {
            vec![site.path.clone()]
        } else {
            Vec::new()
        };
        if targets.is_empty() {
            continue;
        }
        let from = lookup.from_id(
            &site.file,
            site.site.start_line,
            Some(site.site.start_col.unwrap_or(1)),
        );
        out.push(ResourceReference {
            from,
            files: targets,
            kind: site.kind,
            site: site.site,
            resolution: site.resolution,
            pattern: (site.kind == ResourceKind::Discovers).then(|| site.path.clone()),
        });
    }
    out
}
