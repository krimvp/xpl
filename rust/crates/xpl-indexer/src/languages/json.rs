//! Port of `packages/indexer/src/languages/json.ts`.
//!
//! JSON language pack: every object key is a symbol (`kind: "key"`), path = dotted key path, array items
//! addressed by index (`items.0.id`), max key depth 6. A key's range is its whole `"key": value` pair.
//! Comments (JSONC) are tolerated by the grammar. No reference sites.

use std::sync::LazyLock;

use regex::Regex;
use xpl_core::util::js_trim;
use xpl_core::{AnalysisCapabilities, Error, FileLanguage, FilePath};

use crate::analysis::STRUCTURE_SUPPORT;
use crate::ast::node_span;
use crate::syntax::Node;
use crate::wasm_files::GrammarId;

use super::keys::{KeyCollector, MAX_KEY_DEPTH, MAX_NESTING};
use super::types::{
    ClassifiedSite, ConfigurationReader, FileContext, FileFacts, LanguagePack, PackRefs,
    PackageScope, RepoView,
};

/// Rust only: `JSON.parse(raw)` where TypeScript uses it as an unescaper. `Some` when the text is one JSON
/// string (white space around it allowed), with its escapes read; `None` when `JSON.parse` throws or gives a
/// value of another type. The three config packs call it, each with its own fallback to the raw text.
///
/// One input cannot give what JavaScript gives: an escape that is half of a surrogate pair (`"\ud800"`) is a
/// string of one lone surrogate there, and U+FFFD here, because a Rust string cannot hold it.
pub(crate) fn json_parse_string(raw: &str) -> Option<String> {
    let body = raw.trim_matches([' ', '\t', '\n', '\r']);
    let mut chars = body.strip_prefix('"')?.chars();
    let mut units: Vec<u16> = Vec::with_capacity(body.len());
    loop {
        match chars.next()? {
            '"' => break,
            '\\' => units.push(match chars.next()? {
                '"' => 0x22,
                '\\' => 0x5c,
                '/' => 0x2f,
                'b' => 0x08,
                'f' => 0x0c,
                'n' => 0x0a,
                'r' => 0x0d,
                't' => 0x09,
                'u' => {
                    let mut unit = 0u16;
                    for _ in 0..4 {
                        unit = unit * 16 + chars.next()?.to_digit(16)? as u16;
                    }
                    unit
                }
                _ => return None,
            }),
            ch if ch < ' ' => return None,
            ch => units.extend(ch.encode_utf16(&mut [0; 2]).iter()),
        }
    }
    // anything after the closing quote is a second value
    if chars.next().is_some() {
        return None;
    }
    Some(String::from_utf16_lossy(&units))
}

static LEADING_QUOTE_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new("^\"").expect("a pattern"));
static TRAILING_QUOTE_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new("\"$").expect("a pattern"));

/// Unescaped text of a JSON string node.
fn string_value(node: Node<'_>) -> String {
    let raw = node.text();
    if let Some(parsed) = json_parse_string(raw) {
        return parsed;
    }
    // e.g. an unterminated string in a file being edited: fall through
    let raw = LEADING_QUOTE_RE.replace(raw, "");
    TRAILING_QUOTE_RE.replace(&raw, "").into_owned()
}

struct JsonWalker<'a> {
    keys: KeyCollector,
    ctx: &'a FileContext<'a>,
}

impl<'a> JsonWalker<'a> {
    fn new(ctx: &'a FileContext<'a>) -> JsonWalker<'a> {
        JsonWalker {
            keys: KeyCollector::new(),
            ctx,
        }
    }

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
        match node.kind() {
            "document" => {
                for child in node.named_children() {
                    self.visit(child, segments, key_depth, parent_path);
                }
            }
            "object" => {
                for child in node.named_children() {
                    if child.is("pair") {
                        self.pair(child, segments, key_depth, parent_path);
                    }
                }
            }
            "array" => {
                let mut index = 0;
                for item in node.named_children() {
                    if item.is("comment") {
                        continue;
                    }
                    let mut below = segments.to_vec();
                    below.push(index.to_string());
                    self.visit(item, &below, key_depth, parent_path);
                    index += 1;
                }
            }
            _ => {} // scalars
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
        let Some(key) = pair.child_for_field_name("key") else {
            return;
        };
        let name = string_value(key);
        if name.is_empty() {
            return;
        }
        let mut below = segments.to_vec();
        below.push(name);
        let path = below.join(".");
        if !self
            .keys
            .add(&path, node_span(pair, self.ctx.lines), parent_path)
        {
            return;
        }
        if let Some(value) = pair.child_for_field_name("value") {
            self.visit(value, &below, key_depth + 1, Some(&path));
        }
    }
}

#[derive(Debug)]
pub struct JsonPack;

pub static JSON_PACK: JsonPack = JsonPack;

impl ConfigurationReader for JsonPack {}

impl LanguagePack for JsonPack {
    fn capabilities(&self) -> AnalysisCapabilities {
        STRUCTURE_SUPPORT.clone()
    }
    fn id(&self) -> &'static str {
        "json"
    }
    fn languages(&self) -> &'static [FileLanguage] {
        &[FileLanguage::Json]
    }
    fn grammar_for(&self, _language: FileLanguage) -> GrammarId {
        GrammarId::Json
    }
    fn package_scope(&self) -> PackageScope {
        PackageScope::File
    }
    fn refs(&self) -> PackRefs {
        PackRefs::None
    }
    // JSONC (`tsconfig.json`, `.vscode/*.json`) allows a trailing comma: an `ERROR` of just `,` in an object, or a
    // MISSING value before an array's `]`. The keys around it are read all the same.
    fn error_in_type_position(&self, error: Node<'_>) -> bool {
        (!error.is_missing() && js_trim(error.text()) == ",")
            || (error.is_missing()
                && error.parent().is_some_and(|parent| parent.is("array"))
                && error.next_sibling().is_some_and(|next| next.is("]")))
    }

    fn extract(&self, ctx: &FileContext<'_>) -> Result<FileFacts, Error> {
        let mut walker = JsonWalker::new(ctx);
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
