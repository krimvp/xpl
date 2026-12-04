//! Port of `packages/indexer/src/tags/php.ts`.
//!
//! PHP declarations through syntax tags. Unbraced namespaces span following top-level declarations.

use xpl_core::{FileLanguage, SymbolKind};

use crate::providers::{ColumnEncoding, ProviderRange};
use crate::syntax::Node;
use crate::wasm::GrammarId;

use super::{TagScope, TagsProfile, TagsProvider};

fn scope(tag: &str, node: Node<'_>, root: Node<'_>) -> Option<TagScope> {
    if tag != "module"
        || !node.is("namespace_definition")
        || node.child_for_field_name("body").is_some()
    {
        return None;
    }
    let top = root.named_children();
    let next = top
        .iter()
        .find(|child| child.is("namespace_definition") && child.start_index() > node.start_index());
    let end_index = next.map_or_else(|| root.end_index(), |next| next.start_index());
    let last = top
        .iter()
        .rev()
        .find(|child| child.start_index() >= node.end_index() && child.end_index() <= end_index)
        .copied()
        .unwrap_or(node);
    let (start, end) = (node.start_position(), last.end_position());
    Some(TagScope {
        end_index,
        range: ProviderRange {
            start: (start.row as i64, start.column as i64),
            end: (end.row as i64, end.column as i64),
            encoding: ColumnEncoding::Utf16,
        },
    })
}

/// The `php-tags` provider.
pub fn provider() -> TagsProvider {
    TagsProvider::new(TagsProfile {
        id: "php-tags",
        language: FileLanguage::Php,
        grammar: GrammarId::Php,
        version: "tree-sitter-php@0.24.2/query-v1",
        query: || include_str!("../../../../../packages/indexer/src/tags/php.scm"),
        kinds: &[("module", SymbolKind::Other)],
        method_parents: &[],
        label: |_tag, name, _context| name.to_string(),
        resolve: None,
        scope: Some(scope),
        limitations: &[
            "Syntax tags cover named namespaces, classes, interfaces, traits, functions, methods and constants; anonymous and generated declarations are unavailable.",
            "Namespace and member parents are lexical; imports, inheritance and dynamic calls are not resolved.",
            "Unbraced namespace ranges extend through following top-level declarations; mixed PHP/HTML and conditional code are indexed syntactically without execution.",
        ],
        calls: None,
    })
}
