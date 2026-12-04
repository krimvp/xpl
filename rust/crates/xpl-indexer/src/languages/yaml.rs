//! Port of `packages/indexer/src/languages/yaml.ts`.
//!
//! YAML language pack: every mapping key is a symbol (`kind: "key"`), path = dotted key path, sequence items
//! addressed by index (`workers.0.name`), max key depth 6. A key's range is its whole `key: value` pair, so
//! `retry:` and its indented children are one symbol spanning all their lines. No reference sites.
//!
//! Merge keys (`<<`), empty keys, complex (`? ...`) keys and alias keys are not symbols. Duplicate paths
//! (repeated keys, several documents in one stream) are numbered `~2`, `~3`... by the framework.

use xpl_core::util::{js_slice, js_trim};
use xpl_core::{AnalysisCapabilities, Error, FileLanguage, FilePath};

use crate::analysis::STRUCTURE_SUPPORT;
use crate::ast::points_to_span;
use crate::syntax::Node;
use crate::wasm_files::GrammarId;

use super::json::json_parse_string;
use super::keys::{KeyCollector, MAX_KEY_DEPTH, MAX_NESTING};
use super::types::{
    ClassifiedSite, ConfigurationReader, FileContext, FileFacts, LanguagePack, PackRefs,
    PackageScope, RepoView,
};

/// The text of a scalar key node, unquoted; `None` for keys that are not plain/quoted scalars.
fn scalar_key(key: Option<Node<'_>>) -> Option<String> {
    let key = key?;
    for child in key.named_children() {
        match child.kind() {
            "plain_scalar" => return Some(js_trim(child.text()).to_string()),
            "double_quote_scalar" => {
                let raw = child.text();
                // not valid JSON escapes (e.g. \x41): fall back to the raw text
                return Some(
                    json_parse_string(raw)
                        .unwrap_or_else(|| js_slice(raw, 1, Some(-1)).to_string()),
                );
            }
            "single_quote_scalar" => {
                return Some(js_slice(child.text(), 1, Some(-1)).replace("''", "'"))
            }
            _ => {}
        }
    }
    None
}

const OPAQUE_VALUES: [&str; 7] = [
    "block_scalar",
    "plain_scalar",
    "double_quote_scalar",
    "single_quote_scalar",
    "flow_mapping",
    "flow_sequence",
    "alias",
];

/// The last node of `node` that is not a comment. tree-sitter-yaml attaches the comment lines that follow a
/// block (and precede the next key) to the block; they belong to the next key, so a key's range stops at its
/// last real token.
fn last_content_leaf(node: Node<'_>) -> Node<'_> {
    let mut current = node;
    loop {
        // Scalars (a block scalar's text is part of the node itself) and flow collections are opaque.
        if OPAQUE_VALUES.contains(&current.kind()) {
            return current;
        }
        let next = current
            .children()
            .into_iter()
            .rev()
            .find(|child| !child.is("comment"));
        match next {
            Some(next) => current = next,
            None => return current,
        }
    }
}

struct YamlWalker<'a> {
    keys: KeyCollector,
    ctx: &'a FileContext<'a>,
}

impl<'a> YamlWalker<'a> {
    fn new(ctx: &'a FileContext<'a>) -> YamlWalker<'a> {
        YamlWalker {
            keys: KeyCollector::new(),
            ctx,
        }
    }

    /// Visit a value node. `segments` is the path of the value; `parent_path` the nearest emitted key.
    fn visit(
        &mut self,
        node: Node<'_>,
        segments: &[String],
        key_depth: usize,
        parent_path: Option<&str>,
    ) {
        if segments.len() > MAX_NESTING {
            self.keys.nesting_limited = true;
            return;
        }
        let with_index = |index: usize| {
            let mut below = segments.to_vec();
            below.push(index.to_string());
            below
        };
        match node.kind() {
            "stream" | "document" | "block_node" | "flow_node" => {
                for child in node.named_children() {
                    self.visit(child, segments, key_depth, parent_path);
                }
            }
            "block_mapping" | "flow_mapping" => {
                for child in node.named_children() {
                    if child.is("block_mapping_pair") || child.is("flow_pair") {
                        self.pair(child, segments, key_depth, parent_path);
                    }
                }
            }
            "block_sequence" => {
                let mut index = 0;
                for item in node.named_children() {
                    if !item.is("block_sequence_item") {
                        continue;
                    }
                    for child in item.named_children() {
                        self.visit(child, &with_index(index), key_depth, parent_path);
                    }
                    index += 1;
                }
            }
            "flow_sequence" => {
                let mut index = 0;
                for item in node.named_children() {
                    if item.is("comment") {
                        continue;
                    }
                    if item.is("flow_pair") {
                        self.pair(item, &with_index(index), key_depth, parent_path);
                    } else {
                        self.visit(item, &with_index(index), key_depth, parent_path);
                    }
                    index += 1;
                }
            }
            _ => {} // scalars, aliases, block scalars, comments, tags, anchors
        }
    }

    fn pair(
        &mut self,
        pair: Node<'_>,
        segments: &[String],
        key_depth: usize,
        parent_path: Option<&str>,
    ) {
        if key_depth >= MAX_KEY_DEPTH {
            self.keys.depth_limited = true;
            return;
        }
        let Some(name) = scalar_key(pair.child_for_field_name("key")) else {
            return;
        };
        if name.is_empty() || name == "<<" {
            return;
        }
        let mut below = segments.to_vec();
        below.push(name);
        let path = below.join(".");
        let start = pair.start_position();
        let end = last_content_leaf(pair).end_position();
        let span = points_to_span(start.row, start.column, end.row, end.column, self.ctx.lines);
        if !self.keys.add(&path, span, parent_path) {
            return;
        }
        if let Some(value) = pair.child_for_field_name("value") {
            self.visit(value, &below, key_depth + 1, Some(&path));
        }
    }
}

#[derive(Debug)]
pub struct YamlPack;

pub static YAML_PACK: YamlPack = YamlPack;

impl ConfigurationReader for YamlPack {}

impl LanguagePack for YamlPack {
    fn capabilities(&self) -> AnalysisCapabilities {
        STRUCTURE_SUPPORT.clone()
    }
    fn id(&self) -> &'static str {
        "yaml"
    }
    fn languages(&self) -> &'static [FileLanguage] {
        &[FileLanguage::Yaml]
    }
    fn grammar_for(&self, _language: FileLanguage) -> GrammarId {
        GrammarId::Yaml
    }
    fn package_scope(&self) -> PackageScope {
        PackageScope::File
    }
    fn refs(&self) -> PackRefs {
        PackRefs::None
    }

    fn extract(&self, ctx: &FileContext<'_>) -> Result<FileFacts, Error> {
        let mut walker = YamlWalker::new(ctx);
        walker.visit(ctx.tree.root_node(), &[], 0, None);
        Ok(FileFacts {
            warnings: walker.keys.warnings(),
            symbols: walker.keys.drafts,
            ..FileFacts::default()
        })
    }

    fn classify_site(
        &self,
        _ctx: &FileContext<'_>,
        _line: i64,
        _col: i64,
    ) -> Option<ClassifiedSite> {
        None
    }

    fn resolve_module(&self, _spec: &str, _from_file: &str, _repo: &dyn RepoView) -> Vec<FilePath> {
        Vec::new()
    }

    // The walk stops at `MAX_NESTING`, whatever the depth of the tree.
    fn max_tree_depth(&self) -> Option<usize> {
        None
    }
}
