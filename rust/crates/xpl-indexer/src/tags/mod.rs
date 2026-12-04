//! Port of `packages/indexer/src/tags.ts`.
//!
//! Standard @name/@definition.* captures become source-backed declarations, with optional bounded call
//! analysis.
//!
//! TypeScript registers a provider when its module is imported (`build.ts` imports `tags/rust.js`,
//! `tags/ruby.js`, `tags/php.js`, in that order). A Rust module has no such moment: the provider registry
//! starts with them (`providers.rs`, `REGISTRY`). [`register_tags_providers`] registers fresh ones again.

pub mod php;
pub mod ruby;
pub mod rust;

use std::collections::HashSet;
use std::sync::Arc;

use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tree_sitter::Parser;
use xpl_core::util::json_stringify;
use xpl_core::{
    split_lines, AnalysisCapabilities, AnalysisCapability, AnalysisReport, AnalysisResult,
    AnalysisStatus, CapabilitySupport, Error, FileLanguage, Ordered, Resolution, SymbolKind,
    RELATIONSHIP_CAPABILITIES,
};

use crate::abort::{throw_if_aborted, AbortSignal};
use crate::extraction_cache::ExtractionProfile;
use crate::hash::FileHasher;
use crate::languages::types::ConfigurationReader;
use crate::parse::STACK_OVERFLOW_MESSAGE;
use crate::providers::{
    register_provider, ColumnEncoding, IndexProvider, ProviderDeclaration, ProviderInput,
    ProviderMode, ProviderOutput, ProviderRange, ProviderRelationship, ProviderSource,
};
use crate::syntax::{Node, Query, SyntaxTree};
use crate::syntax_errors::{find_syntax_errors, significant_syntax_errors, syntax_error_warning};
use crate::wasm::{create_parser, GrammarId};

/// What `TagsProfile.resolve` answers.
pub enum Resolved {
    /// `undefined`: the declaration takes its path and parent from the lexical nesting.
    Lexical,
    /// `null`: the declaration is left out.
    Omitted,
    Path {
        path: String,
        parent: Option<String>,
    },
}

/// What `TagsProfile.scope` answers.
pub struct TagScope {
    pub end_index: usize,
    pub range: ProviderRange,
}

/// `TagsProfile.calls.extract`.
pub type ExtractCalls = fn(
    root: Node<'_>,
    file: &str,
    declarations: &[ProviderDeclaration],
) -> Result<Vec<ProviderRelationship>, Error>;

/// `TagsProfile.calls.resolveProject`.
pub type ResolveProject = fn(
    sources: &[ProviderSource],
    declarations: &[ProviderDeclaration],
    eligible: &HashSet<String>,
    signal: Option<&AbortSignal>,
) -> Result<Vec<ProviderRelationship>, Error>;

/// `TagsProfile.resolve`.
pub type ResolveTag = fn(
    tag: &str,
    node: Node<'_>,
    lexical_scopes: &[&ProviderDeclaration],
    declarations: &[ProviderDeclaration],
) -> Result<Resolved, Error>;

/// `TagsProfile.scope`.
pub type ScopeOfTag = fn(tag: &str, node: Node<'_>, root: Node<'_>) -> Option<TagScope>;

/// `TagsProfile.calls`.
pub struct TagsCalls {
    pub extract: ExtractCalls,
    pub limitations: &'static [&'static str],
    /// Relationship kinds the analysis reports as partly covered; default only `call`.
    pub kinds: Option<&'static [AnalysisCapability]>,
    pub resolve_project: Option<ResolveProject>,
}

pub struct TagsProfile {
    pub id: &'static str,
    pub language: FileLanguage,
    pub grammar: GrammarId,
    pub version: &'static str,
    pub query: fn() -> &'static str,
    /// In the order TypeScript writes the object: the extraction cache key holds it as JSON.
    pub kinds: &'static [(&'static str, SymbolKind)],
    pub method_parents: &'static [&'static str],
    pub label: fn(tag: &str, name: &str, context: Option<&str>) -> String,
    pub resolve: Option<ResolveTag>,
    pub scope: Option<ScopeOfTag>,
    pub limitations: &'static [&'static str],
    pub calls: Option<TagsCalls>,
}

const KINDS: [(&str, SymbolKind); 7] = [
    ("class", SymbolKind::Class),
    ("interface", SymbolKind::Interface),
    ("function", SymbolKind::Function),
    ("method", SymbolKind::Method),
    ("type", SymbolKind::Type),
    ("enum", SymbolKind::Enum),
    ("variable", SymbolKind::Variable),
];

pub(crate) fn range(node: Node<'_>) -> ProviderRange {
    let (start, end) = (node.start_position(), node.end_position());
    ProviderRange {
        start: (start.row as i64, start.column as i64),
        end: (end.row as i64, end.column as i64),
        encoding: ColumnEncoding::Utf16,
    }
}

/// Rust only. What `await setImmediate(undefined, { signal })` rejects with when the signal has fired. It is
/// not the message of `signal.throwIfAborted()`.
const IMMEDIATE_ABORT_MESSAGE: &str = "The operation was aborted";

/// Rust only. `target.push(...items)` passes every item as an argument, and JavaScript keeps arguments on
/// its stack: above about 124,000 items (measured on Node 22, in this provider) the call throws a
/// `RangeError`, and the provider fails. The exact number depends on the stack size, as the depth of a
/// recursion does (PORTING.md, Decisions 19); this one stands for it.
pub(crate) const MAX_SPREAD_ARGUMENTS: usize = 124_000;

/// `target.push(...items)`.
fn push_spread<T>(target: &mut Vec<T>, items: Vec<T>) -> Result<(), Error> {
    if items.len() > MAX_SPREAD_ARGUMENTS {
        return Err(Error::new(STACK_OVERFLOW_MESSAGE));
    }
    target.extend(items);
    Ok(())
}

/// Rust only. What `extract` returns for one file, and what the extraction cache stores.
#[derive(Serialize, Deserialize)]
struct TagsExtraction {
    declarations: Vec<ProviderDeclaration>,
    relationships: Vec<ProviderRelationship>,
    recovered: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    warning: Option<String>,
}

/// Reusable tagging adapter: profiles supply tags, labels and optional bounded file-local calls.
pub struct TagsProvider {
    id: &'static str,
    languages: [FileLanguage; 1],
    profile: TagsProfile,
}

impl TagsProvider {
    pub fn new(profile: TagsProfile) -> TagsProvider {
        TagsProvider {
            id: profile.id,
            languages: [profile.language],
            profile,
        }
    }

    /// The relationship kinds this profile's bounded analysis reports on (none without `calls`).
    fn relationship_kinds(&self) -> &'static [AnalysisCapability] {
        match &self.profile.calls {
            Some(calls) => calls.kinds.unwrap_or(&[AnalysisCapability::Call]),
            None => &[],
        }
    }

    /// The `extract` closure of TypeScript's `analyze`: the facts of one file.
    fn extract(
        &self,
        source: &ProviderSource,
        query_text: &str,
        parser: &mut Option<Parser>,
        query: &mut Option<Query>,
    ) -> Result<TagsExtraction, Error> {
        let parser = parser.get_or_insert_with(|| create_parser(self.profile.grammar));
        let query = match query {
            Some(query) => query,
            None => query.insert(Query::new(self.profile.grammar, query_text)?),
        };
        let mut declarations: Vec<ProviderDeclaration> = Vec::new();
        let Some(tree) = SyntaxTree::parse(parser, &source.text) else {
            return Err(Error::new(format!(
                "{}: parser returned no tree",
                source.path
            )));
        };
        struct Tag<'t> {
            node: Node<'t>,
            tag: &'t str,
            name: Node<'t>,
            label: String,
        }
        let mut tags: Vec<Tag<'_>> = Vec::new();
        for m in query.matches(tree.root_node()) {
            let name = m.captures.iter().find(|c| c.name == "name").map(|c| c.node);
            let context = m
                .captures
                .iter()
                .find(|c| c.name == "context")
                .map(|c| c.node.text());
            let Some(name) = name else { continue };
            for c in &m.captures {
                let Some(tag) = c.name.strip_prefix("definition.") else {
                    continue;
                };
                tags.push(Tag {
                    node: c.node,
                    tag,
                    name,
                    label: (self.profile.label)(tag, name.text(), context),
                });
            }
        }
        tags.sort_by(|a, b| {
            a.node
                .start_index()
                .cmp(&b.node.start_index())
                .then(b.node.end_index().cmp(&a.node.end_index()))
        });
        struct Entry<'t> {
            end: usize,
            /// Position of the declaration in `declarations`.
            declaration: usize,
            tag: &'t str,
        }
        let mut stack: Vec<Entry<'_>> = Vec::new();
        let mut seen: HashSet<usize> = HashSet::new();
        let mut omitted_scope_end = 0;
        for tag in &tags {
            if tag.node.start_index() < omitted_scope_end {
                continue;
            }
            if !seen.insert(tag.node.id()) {
                continue;
            }
            while stack
                .last()
                .is_some_and(|top| top.end <= tag.node.start_index())
            {
                stack.pop();
            }
            let parent = stack.last().map(|top| (top.declaration, top.tag));
            let kind = self
                .profile
                .kinds
                .iter()
                .chain(&KINDS)
                .find(|(name, _)| *name == tag.tag)
                .map(|(_, kind)| *kind);
            let Some(kind) = kind else { continue };
            let resolved = match self.profile.resolve {
                Some(resolve) => {
                    let lexical_scopes: Vec<&ProviderDeclaration> = stack
                        .iter()
                        .map(|entry| &declarations[entry.declaration])
                        .collect();
                    resolve(tag.tag, tag.node, &lexical_scopes, &declarations)?
                }
                None => Resolved::Lexical,
            };
            if matches!(resolved, Resolved::Omitted) {
                // Children of an ownerless namespace cannot acquire the outer lexical parent.
                if tag.tag == "class" || tag.tag == "module" {
                    omitted_scope_end = tag.node.end_index();
                }
                continue;
            }
            let scope = self
                .profile
                .scope
                .and_then(|scope| scope(tag.tag, tag.node, tree.root_node()));
            let lexical_path = || match parent {
                Some((parent, _)) => format!(
                    "{}.{}",
                    declarations[parent].path.as_deref().unwrap_or_default(),
                    tag.label
                ),
                None => tag.label.clone(),
            };
            let (path, parent_identity) = match resolved {
                Resolved::Path { path, parent } => (path, parent.filter(|p| !p.is_empty())),
                _ => (
                    lexical_path(),
                    parent.map(|(parent, _)| declarations[parent].identity.clone()),
                ),
            };
            let declaration = ProviderDeclaration {
                identity: format!(
                    "{}:{}:{}",
                    source.path,
                    tag.node.start_index(),
                    tag.node.end_index()
                ),
                file: source.path.clone(),
                name: tag.name.text().to_string(),
                path: Some(path),
                kind: if kind == SymbolKind::Function
                    && parent.is_some_and(|(_, tag)| self.profile.method_parents.contains(&tag))
                {
                    SymbolKind::Method
                } else {
                    kind
                },
                parent: parent_identity,
                parent_path: None,
                // A tag may name a multiline receiver type rather than one identifier.
                identifier: (tag.name.start_position().row == tag.name.end_position().row)
                    .then(|| range(tag.name)),
                declaration: Some(scope.as_ref().map_or_else(|| range(tag.node), |s| s.range)),
                anchor_only: false,
            };
            declarations.push(declaration);
            stack.push(Entry {
                end: scope.map_or_else(|| tag.node.end_index(), |s| s.end_index),
                declaration: declarations.len() - 1,
                tag: tag.tag,
            });
        }
        let errors =
            significant_syntax_errors(&source.path, &find_syntax_errors(tree.root_node(), None));
        let relationships = match (&errors, &self.profile.calls) {
            (None, Some(calls)) => (calls.extract)(tree.root_node(), &source.path, &declarations)?,
            _ => Vec::new(),
        };
        Ok(TagsExtraction {
            declarations,
            relationships,
            recovered: errors.is_some(),
            warning: errors.map(|errors| syntax_error_warning(&[errors])),
        })
    }

    /// The file-local options of the profile, as the extraction cache key holds them.
    fn configuration(&self, query_text: &str) -> String {
        let kinds: serde_json::Map<String, Value> = self
            .profile
            .kinds
            .iter()
            .map(|(tag, kind)| (tag.to_string(), json!(kind)))
            .collect();
        let mut configuration = serde_json::Map::new();
        configuration.insert("queryText".to_string(), json!(query_text));
        configuration.insert("kinds".to_string(), Value::Object(kinds));
        configuration.insert(
            "methodParents".to_string(),
            json!(self.profile.method_parents),
        );
        configuration.insert("limitations".to_string(), json!(self.profile.limitations));
        if let Some(calls) = &self.profile.calls {
            configuration.insert("callLimitations".to_string(), json!(calls.limitations));
        }
        json_stringify(&Value::Object(configuration))
    }

    /// The report for the files that were all `recovered` or all not, starting with `file`.
    fn report(&self, file: &str, recovered: bool) -> AnalysisReport {
        let strings = |items: &[&str], more: Option<&str>| -> Vec<String> {
            items
                .iter()
                .copied()
                .chain(more)
                .map(str::to_string)
                .collect()
        };
        let relationship_kinds = self.relationship_kinds();
        let mut results = vec![Ordered::new(AnalysisResult {
            capabilities: vec![
                AnalysisCapability::Symbols,
                AnalysisCapability::DeclarationRanges,
                AnalysisCapability::Nesting,
            ],
            status: AnalysisStatus::Partial,
            analyzed_files: vec![file.to_string()],
            limitations: strings(
                self.profile.limitations,
                recovered.then_some("Syntax errors may leave declarations incomplete."),
            ),
            resolution: None,
        })];
        if let Some(calls) = &self.profile.calls {
            results.push(Ordered::with_keys(
                AnalysisResult {
                    capabilities: relationship_kinds.to_vec(),
                    status: if recovered {
                        AnalysisStatus::Failed
                    } else {
                        AnalysisStatus::Partial
                    },
                    analyzed_files: if recovered {
                        Vec::new()
                    } else {
                        vec![file.to_string()]
                    },
                    limitations: strings(
                        calls.limitations,
                        recovered
                            .then_some("Syntax errors suppress direct call analysis in this file."),
                    ),
                    resolution: Some(Resolution::Heuristic),
                },
                &[
                    "capabilities",
                    "status",
                    "resolution",
                    "analyzedFiles",
                    "limitations",
                ],
            ));
        }
        results.push(Ordered::new(AnalysisResult {
            capabilities: RELATIONSHIP_CAPABILITIES
                .into_iter()
                .filter(|kind| !relationship_kinds.contains(kind))
                .collect(),
            status: AnalysisStatus::Unsupported,
            analyzed_files: Vec::new(),
            limitations: vec![
                "These relationship kinds are unavailable in this syntax provider.".to_string(),
            ],
            resolution: None,
        }));
        AnalysisReport {
            provider: self.id.to_string(),
            capabilities: self.capabilities(),
            files: vec![file.to_string()],
            results,
            version: None,
            configuration: None,
            snapshot: None,
            diagnostics: None,
        }
    }
}

impl ConfigurationReader for TagsProvider {}

impl IndexProvider for TagsProvider {
    fn mode(&self) -> ProviderMode {
        ProviderMode::Syntax
    }

    fn id(&self) -> &str {
        self.id
    }

    fn languages(&self) -> &[FileLanguage] {
        &self.languages
    }

    fn capabilities(&self) -> AnalysisCapabilities {
        [
            AnalysisCapability::Symbols,
            AnalysisCapability::DeclarationRanges,
            AnalysisCapability::Nesting,
        ]
        .iter()
        .chain(self.relationship_kinds())
        .map(|kind| (*kind, CapabilitySupport::Partial))
        .collect()
    }

    fn analyze(&self, input: &ProviderInput<'_>) -> Result<ProviderOutput, Error> {
        let mut parser: Option<Parser> = None;
        let mut declarations: Vec<ProviderDeclaration> = Vec::new();
        let mut relationships: Vec<ProviderRelationship> = Vec::new();
        let mut analysis: IndexMap<bool, AnalysisReport> = IndexMap::new();
        let mut source_hashes: IndexMap<String, String> = IndexMap::new();
        let mut eligible: HashSet<String> = HashSet::new();
        let mut query: Option<Query> = None;
        let query_text = (self.profile.query)();
        for source in input.sources.iter().filter(|s| {
            input.languages.contains(&s.language) && self.languages.contains(&s.language)
        }) {
            if input.signal.is_some_and(AbortSignal::aborted) {
                return Err(Error::new(IMMEDIATE_ABORT_MESSAGE));
            }
            throw_if_aborted(input.signal)?;
            source_hashes.insert(
                source.path.clone(),
                FileHasher::new(&split_lines(&source.text)).hash_file(),
            );
            let result = match input.extraction_cache {
                Some(cache) => cache.extract(
                    source,
                    &ExtractionProfile {
                        provider: self.id.to_string(),
                        version: self.profile.version.to_string(),
                        grammar: self.profile.grammar,
                        configuration: self.configuration(query_text),
                    },
                    || self.extract(source, query_text, &mut parser, &mut query),
                    |_| true,
                    None,
                )?,
                None => self.extract(source, query_text, &mut parser, &mut query)?,
            };
            push_spread(&mut declarations, result.declarations)?;
            push_spread(&mut relationships, result.relationships)?;
            if !result.recovered {
                eligible.insert(source.path.clone());
            }
            if let Some(warning) = &result.warning {
                (input.warn)(warning);
            }
            // All other outcomes are fixed by this profile; syntax recovery changes the limitations.
            let recovered = result.recovered;
            if let Some(report) = analysis.get_mut(&recovered) {
                report.files.push(source.path.clone());
                for result in &mut report.results {
                    if result.status == AnalysisStatus::Partial {
                        result.value.analyzed_files.push(source.path.clone());
                    }
                }
                continue;
            }
            analysis.insert(recovered, self.report(&source.path, recovered));
        }
        if let Some(resolve_project) = self
            .profile
            .calls
            .as_ref()
            .and_then(|calls| calls.resolve_project)
        {
            push_spread(
                &mut relationships,
                resolve_project(input.sources, &declarations, &eligible, input.signal)?,
            )?;
        }
        Ok(ProviderOutput {
            provider: self.id.to_string(),
            version: self.profile.version.to_string(),
            configuration: "tags-query-v1".to_string(),
            tool: self.profile.version.to_string(),
            source_hashes,
            declarations,
            relationships,
            analysis: analysis.into_values().map(Ordered::new).collect(),
            blind: None,
        })
    }
}

/// Rust only. Register the three tags providers, in the order TypeScript's imports register them. Registering
/// again replaces a provider in its place.
pub fn register_tags_providers() {
    register_provider(Arc::new(rust::provider()));
    register_provider(Arc::new(ruby::provider()));
    register_provider(Arc::new(php::provider()));
}
