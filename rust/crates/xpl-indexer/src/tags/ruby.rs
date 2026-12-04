//! Port of `packages/indexer/src/tags/ruby.ts`.
//!
//! Ruby declarations through the syntax-only tags provider. Dynamic dispatch is not resolved.

use xpl_core::{Error, FileLanguage, SymbolKind};

use crate::parse::{MAX_TREE_DEPTH, STACK_OVERFLOW_MESSAGE};
use crate::providers::ProviderDeclaration;
use crate::syntax::Node;
use crate::wasm::GrammarId;

use super::{Resolved, TagsProfile, TagsProvider};

struct Owner {
    parts: Vec<String>,
    rooted: bool,
}

/// TypeScript recurses once per `::` of the owner. An owner of some 5,000 to 8,000 names overflows its stack
/// there, and the provider fails. Here the walk is a loop, and an owner nested deeper than `MAX_TREE_DEPTH`
/// is that same error (PORTING.md, Decisions 19).
fn owner_parts(node: Node<'_>) -> Result<Option<Owner>, Error> {
    // innermost name first
    let mut parts: Vec<String> = Vec::new();
    let mut node = node;
    let rooted = loop {
        if parts.len() >= MAX_TREE_DEPTH {
            return Err(Error::new(STACK_OVERFLOW_MESSAGE));
        }
        if node.is("constant") {
            parts.push(node.text().to_string());
            break false;
        }
        if !node.is("scope_resolution") {
            return Ok(None);
        }
        let Some(name) = node
            .child_for_field_name("name")
            .filter(|name| name.is("constant"))
        else {
            return Ok(None);
        };
        parts.push(name.text().to_string());
        match node.child_for_field_name("scope") {
            None => break true,
            Some(scope) => node = scope,
        }
    };
    parts.reverse();
    Ok(Some(Owner { parts, rooted }))
}

fn ruby_path(
    tag: &str,
    node: Node<'_>,
    lexical_scopes: &[&ProviderDeclaration],
    declarations: &[ProviderDeclaration],
) -> Result<Resolved, Error> {
    if tag != "variable" && tag != "class" && tag != "module" {
        return Ok(Resolved::Lexical);
    }
    let target = node.child_for_field_name(if tag == "variable" { "left" } else { "name" });
    let Some(target) = target.filter(|target| target.is("scope_resolution")) else {
        return Ok(Resolved::Lexical);
    };
    let Some(name) = target
        .child_for_field_name("name")
        .filter(|name| name.is("constant"))
    else {
        return Ok(Resolved::Omitted);
    };
    let Some(scope) = target.child_for_field_name("scope") else {
        return Ok(Resolved::Path {
            path: name.text().to_string(),
            parent: None,
        });
    };
    let Some(owner) = owner_parts(scope)? else {
        return Ok(Resolved::Omitted);
    };
    let suffix = owner.parts.join(".");
    let mut prefixes: Vec<String> = Vec::new();
    let is_owner =
        |fact: &ProviderDeclaration| matches!(fact.kind, SymbolKind::Class | SymbolKind::Other);
    if !owner.rooted {
        for scope in lexical_scopes.iter().rev() {
            if is_owner(scope) {
                prefixes.push(format!(
                    "{}.{suffix}",
                    scope.path.as_deref().unwrap_or_default()
                ));
            }
        }
    }
    prefixes.push(suffix);
    for path in &prefixes {
        for found in declarations.iter().rev() {
            if found.path.as_deref() == Some(path) && is_owner(found) {
                return Ok(Resolved::Path {
                    path: format!("{path}.{}", name.text()),
                    parent: Some(found.identity.clone()),
                });
            }
        }
    }
    Ok(Resolved::Omitted)
}

/// The `ruby-tags` provider.
pub fn provider() -> TagsProvider {
    TagsProvider::new(TagsProfile {
        id: "ruby-tags",
        language: FileLanguage::Ruby,
        grammar: GrammarId::Ruby,
        version: "tree-sitter-ruby@0.23.1/query-v5",
        query: || include_str!("../../../../../packages/indexer/src/tags/ruby.scm"),
        kinds: &[("module", SymbolKind::Other)],
        method_parents: &[],
        label: |tag, name, context| match context {
            Some(context) if tag == "method" && !context.is_empty() => format!("{context}.{name}"),
            _ => name.to_string(),
        },
        resolve: Some(ruby_path),
        scope: None,
        limitations: &[
            "Syntax tags cover named classes, modules, methods and constant assignments; scoped owners require a preceding same-file class or module declaration.",
            "Scoped owners are resolved from source declarations in this file only; cross-file namespaces and metaprogrammed declarations are unavailable.",
            "Declarations exclude leading comments and attributes; conditional code is included without execution.",
        ],
        calls: None,
    })
}
