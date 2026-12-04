//! Port of `packages/indexer/src/tree-sitter.ts`.
//!
//! Rust: `TreeSitterProvider` is not an `IndexProvider`. TypeScript's class keeps what one run found in
//! fields the build reads afterwards (`usedPacks`, `resourceSites`, ...); here `analyze` takes `&mut self`
//! for the same purpose, which the shared registry's `&self` cannot give. Only `build_index` runs it.

use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;
use std::time::Instant;

use indexmap::IndexMap;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::json;
use xpl_core::util::{js_slice, json_stringify, utf16_at, utf16_len};
use xpl_core::{
    split_lines, AnalysisCapabilities, AnalysisStatus, Error, FileLanguage, IndexedFile, Reference,
    ReferenceKind, Resolution,
};

use crate::abort::{throw_if_aborted, AbortSignal};
use crate::analysis::{extraction_reports, ExtractionOutcome, PackLanguage};
use crate::analysis::{HEURISTIC_SUPPORT, STRUCTURE_SUPPORT};
use crate::ast::node_span;
use crate::extraction_cache::{ExtractionCache, ExtractionProfile};
use crate::files::FILE_LANGUAGES;
use crate::hash::FileHasher;
use crate::http::{collect_http_sites, HttpSites};
use crate::languages::pack_for_file;
use crate::languages::types::{FileFacts, InferRefsInput, LanguagePack, PackRefs, RepoView};
use crate::parse::{parse_file, with_parsed_file, ParserPool};
use crate::progress::{IndexPhase, IndexProgress};
use crate::providers::{
    file_of_id, normalize_provider, provider_range, source_lines, ClassificationRequest,
    ClassifiedReference, ProviderClassification, ProviderDeclaration, ProviderInput,
    ProviderOutput, ProviderRelationship, ProviderSource,
};
use crate::repo::SourceRepoView;
use crate::resolve::heuristic::{resolve_heuristic, ResolverFile, ResolverInput};
use crate::resolve::typescript_experiment::TypeScriptResolutionExperiment;
use crate::resources::{collect_resource_sites, ResourceSite};
use crate::symbols::{SymbolEntry, SymbolLookup};
use crate::syntax::Point;
use crate::syntax_errors::{
    find_syntax_errors, significant_syntax_errors, syntax_error_warning, SyntaxErrorFile,
};
use crate::wasm_files::{package_version, INDEXER_VERSION};

/// A pack and one language it was used for: an entry of `TreeSitterProvider.usedPacks`.
#[derive(Clone, Copy)]
pub struct UsedPack {
    pub pack: &'static dyn LanguagePack,
    pub language: FileLanguage,
}

/// `pkg.dependencies["web-tree-sitter"]`.
pub(crate) fn web_tree_sitter_version() -> &'static str {
    package_version("web-tree-sitter").unwrap_or("?")
}

/// Tree-sitter extraction and heuristic resolution keep their internal language-pack seams.
pub struct TreeSitterProvider<'e> {
    experiment: Option<&'e mut TypeScriptResolutionExperiment>,
    pub used_packs: Vec<UsedPack>,
    pub resource_sites: Vec<ResourceSite>,
    pub http_sites: Vec<HttpSites>,
    pub warnings: Vec<String>,
    pub resolution_ms: f64,
}

impl<'e> TreeSitterProvider<'e> {
    pub fn new(
        experiment: Option<&'e mut TypeScriptResolutionExperiment>,
    ) -> TreeSitterProvider<'e> {
        TreeSitterProvider {
            experiment,
            used_packs: Vec::new(),
            resource_sites: Vec::new(),
            http_sites: Vec::new(),
            warnings: Vec::new(),
            resolution_ms: 0.0,
        }
    }

    pub fn id(&self) -> &'static str {
        "tree-sitter"
    }

    pub fn languages(&self) -> &'static [FileLanguage] {
        FILE_LANGUAGES
    }

    pub fn capabilities(&self) -> AnalysisCapabilities {
        let mut capabilities = STRUCTURE_SUPPORT.clone();
        capabilities.extend(HEURISTIC_SUPPORT.iter().map(|(k, v)| (*k, *v)));
        capabilities
    }

    /// An `Err` is a rejected promise in TypeScript.
    pub fn analyze(&mut self, input: &ProviderInput<'_>) -> Result<ProviderOutput, Error> {
        let mut warnings: Vec<String> = Vec::new();
        // 2. Read, hash, parse once, extract facts, free the tree.
        let mut files: Vec<IndexedFile> = Vec::new();
        let mut declarations: Vec<ProviderDeclaration> = Vec::new();
        let mut resolver_files: Vec<ResolverFile> = Vec::new();
        let mut used_packs: Vec<UsedPack> = Vec::new();
        let mut used_pack_keys: HashSet<(&'static str, FileLanguage)> = HashSet::new();
        let mut syntax_errors: Vec<SyntaxErrorFile> = Vec::new();
        let mut resource_sites: Vec<ResourceSite> = Vec::new();
        let mut http_sites: Vec<HttpSites> = Vec::new();
        let mut extraction_outcomes: HashMap<String, ExtractionOutcome> = HashMap::new();
        let mut identities: HashMap<String, String> = HashMap::new();
        let progress = |completed: usize| {
            if let Some(on_progress) = input.on_progress {
                on_progress(IndexProgress {
                    phase: IndexPhase::Extracting,
                    completed: Some(completed as i64),
                    total: Some(input.sources.len() as i64),
                    provider: None,
                });
            }
        };
        progress(0);
        let record_identities = self.experiment.is_some();
        let indexed = index_files(
            input.sources,
            input.extraction_cache,
            input.signal,
            record_identities.then_some(&mut identities),
        )?;
        for indexed in indexed {
            let outcome = add_file(
                &indexed,
                &mut declarations,
                &mut resolver_files,
                &mut syntax_errors,
                &mut warnings,
                &mut resource_sites,
                &mut http_sites,
            )?;
            let IndexedSource { file, pack, .. } = indexed;
            if let Some(pack) = pack {
                if used_pack_keys.insert((pack.id(), file.language)) {
                    used_packs.push(UsedPack {
                        pack,
                        language: file.language,
                    });
                }
            }
            extraction_outcomes.insert(file.path.clone(), outcome);
            files.push(file);
            progress(files.len());
        }
        if !syntax_errors.is_empty() {
            warnings.push(syntax_error_warning(&syntax_errors));
        }
        let pack_languages: Vec<PackLanguage<'_>> = used_packs
            .iter()
            .map(|used| PackLanguage {
                pack: used.pack,
                language: used.language,
            })
            .collect();
        let analysis = extraction_reports(&files, &pack_languages, &extraction_outcomes);

        throw_if_aborted(input.signal)?;
        if let Some(on_progress) = input.on_progress {
            on_progress(IndexProgress::new(IndexPhase::Resolving));
        }
        immediate(input.signal)?;
        // 3. Heuristic references for every language whose pack derives them.
        let version = web_tree_sitter_version();
        let mut output = ProviderOutput {
            provider: "tree-sitter".to_string(),
            version: version.to_string(),
            configuration: "builtin-packs".to_string(),
            tool: format!("web-tree-sitter@{version}"),
            // index_file hashed the same text: `hash_text(source.text)`
            source_hashes: files
                .iter()
                .map(|f| (f.path.clone(), f.hash.clone()))
                .collect::<IndexMap<_, _>>(),
            declarations,
            relationships: Vec::new(),
            analysis,
            blind: None,
        };
        let entries = normalize_provider(input, &output)?.entries;
        let lookup = SymbolLookup::new(&entries);
        let texts: HashMap<&str, &str> = input
            .sources
            .iter()
            .map(|s| (s.path.as_str(), s.text.as_str()))
            .collect();
        let read_text = input.read_text;
        let paths: Vec<String> = files.iter().map(|f| f.path.clone()).collect();
        let repo = SourceRepoView::new(
            input.root,
            &paths,
            Some(Box::new(move |path: &str| {
                texts
                    .get(path)
                    .map(|text| text.to_string())
                    .or_else(|| read_text(path))
            })),
        );
        let heuristic_files: Vec<ResolverFile> = resolver_files
            .into_iter()
            .filter(|f| f.pack.refs() == PackRefs::Heuristic)
            .collect();
        let resolution_started = Instant::now();
        let resolver_input = ResolverInput {
            files: &heuristic_files,
            resolve_files: None,
            entries: &entries,
            lookup: &lookup,
            repo: &repo,
            on_name_match: None,
        };
        let mut refs = match self.experiment.as_deref_mut() {
            Some(experiment) => experiment.resolve(&resolver_input, input.sources, &identities)?,
            None => resolve_heuristic(&resolver_input)?,
        };
        let inferred = infer_pack_refs(&heuristic_files, &entries, &lookup, &repo, &refs);
        refs.extend(inferred);

        self.resolution_ms = resolution_started.elapsed().as_secs_f64() * 1000.0;
        self.used_packs = used_packs;
        self.resource_sites = resource_sites;
        self.http_sites = http_sites;
        self.warnings = warnings;
        let lines_of = source_lines(input.sources);
        output.relationships = refs
            .iter()
            .map(|r| {
                let file = file_of_id(&r.from);
                Ok(ProviderRelationship {
                    from: r.from.clone(),
                    to: r.to.clone(),
                    kind: r.kind.as_str().to_string(),
                    file: file.to_string(),
                    evidence: provider_range(&r.site, &lines_of.get(file)?)?,
                    resolution: r.resolution,
                })
            })
            .collect::<Result<_, Error>>()?;
        Ok(output)
    }
}

/// `await setImmediate(undefined, { signal })` of `node:timers/promises`: rejects, when the signal has fired,
/// with an `AbortError` whose message is not the one of `signal.throwIfAborted()`.
fn immediate(signal: Option<&AbortSignal>) -> Result<(), Error> {
    if signal.is_some_and(AbortSignal::aborted) {
        return Err(Error::new("The operation was aborted"));
    }
    Ok(())
}

/// `from -> to (kind)` at a site: what makes two references the same one.
fn ref_key(r: &Reference) -> String {
    let s = &r.site;
    format!(
        "{}\0{}\0{}\0{}:{}-{}:{}",
        r.from,
        r.to,
        r.kind.as_str(),
        s.start_line,
        s.start_col.unwrap_or(0),
        s.end_line,
        s.end_col.unwrap_or(0)
    )
}

/// References the packs infer from all their files at once (`LanguagePack::infer_refs`, e.g. Go's implicit
/// interfaces). Runs once per pack that declares the hook and has heuristic files; returns only refs that are
/// new, marked heuristic.
fn infer_pack_refs(
    files: &[ResolverFile],
    entries: &[SymbolEntry],
    lookup: &SymbolLookup,
    repo: &dyn RepoView,
    refs: &[Reference],
) -> Vec<Reference> {
    let mut seen: HashSet<String> = refs.iter().map(ref_key).collect();
    let mut out: Vec<Reference> = Vec::new();
    let mut packs: Vec<&'static dyn LanguagePack> = Vec::new();
    for file in files {
        if !packs.iter().any(|p| p.id() == file.pack.id()) {
            packs.push(file.pack);
        }
    }
    for pack in packs {
        let own: Vec<ResolverFile> = files
            .iter()
            .filter(|f| f.pack.id() == pack.id())
            .cloned()
            .collect();
        let inferred = pack.infer_refs(&InferRefsInput {
            files: &own,
            entries,
            lookup,
            repo,
            refs,
        });
        for inferred in inferred {
            if inferred.from == inferred.to {
                continue;
            }
            let r = Reference {
                provider: None,
                from: inferred.from,
                to: inferred.to,
                kind: inferred.kind,
                site: inferred.site,
                resolution: Resolution::Heuristic,
            };
            if !seen.insert(ref_key(&r)) {
                continue;
            }
            out.push(r);
        }
    }
    out
}

/// What `index_file` found in one file, before `add_file` adds it to the build.
struct IndexedSource<'s> {
    discovered: &'s ProviderSource,
    file: IndexedFile,
    lines: Vec<&'s str>,
    pack: Option<&'static dyn LanguagePack>,
    extracted: Option<FileExtraction>,
}

/// `index_file` of every source, in order. TypeScript runs 16 at a time and waits for all of them before it
/// adds any; the files are added in source order either way.
fn index_files<'s>(
    sources: &'s [ProviderSource],
    cache: Option<&ExtractionCache>,
    signal: Option<&AbortSignal>,
    mut identities: Option<&mut HashMap<String, String>>,
) -> Result<Vec<IndexedSource<'s>>, Error> {
    const BATCH: usize = 16;
    let pool = ParserPool::new();
    let mut out = Vec::with_capacity(sources.len());
    for (at, source) in sources.iter().enumerate() {
        if at % BATCH == 0 {
            immediate(signal)?;
            throw_if_aborted(signal)?;
        }
        let mut on_identity = |identity: &str| {
            if let Some(identities) = identities.as_deref_mut() {
                identities.insert(source.path.clone(), identity.to_string());
            }
        };
        out.push(index_file(source, &pool, cache, &mut on_identity)?);
    }
    Ok(out)
}

/// Hash, parse and extract one captured source file. Touches nothing shared.
fn index_file<'s>(
    discovered: &'s ProviderSource,
    pool: &ParserPool,
    cache: Option<&ExtractionCache>,
    on_identity: &mut dyn FnMut(&str),
) -> Result<IndexedSource<'s>, Error> {
    let text = discovered.text.as_str();
    let lines = split_lines(text);
    let file = IndexedFile {
        path: discovered.path.clone(),
        language: discovered.language,
        hash: FileHasher::new(&lines).hash_file(),
        lines: lines.len() as i64,
    };
    let Some(pack) = pack_for_file(&discovered.path, discovered.language) else {
        return Ok(IndexedSource {
            discovered,
            file,
            lines,
            pack: None,
            extracted: None,
        });
    };
    let extract = || Ok(extract_file(discovered, pool, pack));
    let extracted = match cache {
        Some(cache) => cache.extract(
            discovered,
            &ExtractionProfile {
                provider: format!("tree-sitter:{}", pack.id()),
                version: INDEXER_VERSION.to_string(),
                grammar: pack.grammar_for(discovered.language),
                configuration: json_stringify(&json!({
                    "capabilities": pack.capabilities(),
                    "refs": pack.refs().as_str(),
                })),
            },
            extract,
            |value: &FileExtraction| value.outcome.status != AnalysisStatus::Failed,
            Some(on_identity),
        )?,
        None => extract()?,
    };
    Ok(IndexedSource {
        discovered,
        file,
        lines,
        pack: Some(pack),
        extracted: Some(extracted),
    })
}

/// Add the facts of one file to the build, in source order (it decides declaration identities).
fn add_file(
    indexed: &IndexedSource<'_>,
    declarations: &mut Vec<ProviderDeclaration>,
    resolver_files: &mut Vec<ResolverFile>,
    syntax_errors: &mut Vec<SyntaxErrorFile>,
    warnings: &mut Vec<String>,
    resource_sites: &mut Vec<ResourceSite>,
    http_sites: &mut Vec<HttpSites>,
) -> Result<ExtractionOutcome, Error> {
    let (Some(pack), Some(extracted)) = (indexed.pack, &indexed.extracted) else {
        return Ok(ExtractionOutcome {
            status: AnalysisStatus::Supported,
            limitations: Vec::new(),
            diagnostics: None,
        });
    };
    let discovered = indexed.discovered;
    resource_sites.extend(extracted.resource_sites.iter().cloned());
    if let Some(http) = &extracted.http_sites {
        http_sites.push(http.clone());
    }
    if let Some(errors) = &extracted.syntax_errors {
        syntax_errors.push(errors.clone());
    }
    warnings.extend(extracted.warnings.iter().cloned());
    let Some(facts) = &extracted.facts else {
        return Ok(extracted.outcome.clone());
    };
    for (i, draft) in facts.symbols.iter().enumerate() {
        declarations.push(ProviderDeclaration {
            identity: format!("{}:{i:08}", discovered.path),
            file: discovered.path.clone(),
            name: draft
                .path
                .rsplit('.')
                .next()
                .unwrap_or_default()
                .to_string(),
            path: Some(draft.path.clone()),
            kind: draft.kind,
            parent: None,
            parent_path: draft.parent_path.clone(),
            identifier: draft
                .identifier
                .map(|identifier| provider_range(&identifier.range(), &indexed.lines))
                .transpose()?,
            declaration: Some(provider_range(&draft.range.range(), &indexed.lines)?),
            anchor_only: draft.anchor_only,
        });
    }
    resolver_files.push(ResolverFile {
        path: discovered.path.clone(),
        language: discovered.language,
        pack,
        sites: facts.sites.clone(),
        imports: facts.imports.clone(),
        type_facts: facts.type_facts.clone(),
        exports: facts.exports.clone(),
        data: facts.data.clone(),
    });
    Ok(extracted.outcome.clone())
}

/// All output is file-local and JSON data; the tree is dropped before the cache sees it.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct FileExtraction {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    facts: Option<FileFacts>,
    outcome: ExtractionOutcome,
    resource_sites: Vec<ResourceSite>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    http_sites: Option<HttpSites>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    syntax_errors: Option<SyntaxErrorFile>,
    warnings: Vec<String>,
}

fn extract_file(
    source: &ProviderSource,
    pool: &ParserPool,
    pack: &'static dyn LanguagePack,
) -> FileExtraction {
    let mut result = FileExtraction {
        facts: None,
        outcome: ExtractionOutcome {
            status: AnalysisStatus::Supported,
            limitations: Vec::new(),
            diagnostics: None,
        },
        resource_sites: Vec::new(),
        http_sites: None,
        syntax_errors: None,
        warnings: Vec::new(),
    };
    let parsed = (|| -> Result<(), Error> {
        let Some(parsed) = parse_file(pool, &source.path, source.language, &source.text)? else {
            return Ok(());
        };
        let ctx = parsed.ctx();
        result.facts = Some(pack.extract(&ctx)?);
        result.resource_sites = collect_resource_sites(&ctx);
        result.http_sites = collect_http_sites(&ctx);
        let errors = significant_syntax_errors(
            &source.path,
            &find_syntax_errors(ctx.tree.root_node(), Some(pack)),
        );
        if let Some(errors) = errors {
            result.outcome.status = AnalysisStatus::Partial;
            result
                .outcome
                .limitations
                .push("Syntax errors may leave symbols and references incomplete.".to_string());
            if !is_test_data(&source.path) {
                result.syntax_errors = Some(errors);
            }
        }
        Ok(())
    })();
    if let Err(error) = parsed {
        result.facts = None;
        result.outcome.diagnostics = Some(vec![format!("{}: {}", source.path, error.message)]);
        result.warnings.push(format!(
            "{}: {} extraction failed: {}",
            source.path,
            source.language.as_str(),
            error.message
        ));
    }
    match &result.facts {
        None => {
            result.outcome.status = AnalysisStatus::Failed;
            result.outcome.limitations =
                vec!["Source analysis failed; only file anchors are available.".to_string()];
        }
        Some(facts) if !facts.warnings.is_empty() => {
            result.outcome.status = AnalysisStatus::Partial;
            result
                .outcome
                .limitations
                .extend(facts.warnings.iter().cloned());
            let diagnostics: Vec<String> = facts
                .warnings
                .iter()
                .map(|w| format!("{}: {w}", source.path))
                .collect();
            result.warnings.extend(diagnostics.iter().cloned());
            result.outcome.diagnostics = Some(diagnostics);
        }
        Some(_) => {}
    }
    result
}

static TEST_DATA_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?:^|/)(?:testdata|fixtures|__fixtures__)/").expect("a fixed pattern")
});

fn is_test_data(path: &str) -> bool {
    TEST_DATA_RE.is_match(path)
}

/// Parsing stays behind the syntax adapter; consumers receive plain classification facts only.
///
/// Rust: the classifier owns its repository view, so a closure that `build_index` lends to the providers
/// borrows this value.
pub struct SyntaxClassifier<'a> {
    pool: &'a ParserPool,
    sources: &'a [ProviderSource],
    repo: SourceRepoView<'a>,
}

pub fn syntax_classifier<'a>(
    pool: &'a ParserPool,
    input: &ProviderInput<'a>,
) -> SyntaxClassifier<'a> {
    let sources = input.sources;
    let read_text = input.read_text;
    let paths: Vec<String> = sources.iter().map(|s| s.path.clone()).collect();
    SyntaxClassifier {
        pool,
        sources,
        repo: SourceRepoView::new(
            input.root,
            &paths,
            Some(Box::new(move |path: &str| {
                match sources.iter().find(|s| s.path == path) {
                    Some(source) => Some(source.text.clone()),
                    None => read_text(path),
                }
            })),
        ),
    }
}

impl SyntaxClassifier<'_> {
    /// `ProviderInput.classify`. An `Err` is the exception of a file that cannot be parsed.
    pub fn classify(
        &self,
        file: &str,
        candidates: &[ClassificationRequest],
    ) -> Result<Option<Vec<ProviderClassification>>, Error> {
        let Some(source) = self.sources.iter().find(|s| s.path == file) else {
            return Ok(None);
        };
        with_parsed_file(
            self.pool,
            file,
            source.language,
            &source.text,
            |ctx, pack| {
                candidates
                    .iter()
                    .map(|c| self.classify_one(ctx, pack, file, c))
                    .collect()
            },
        )
    }

    fn classify_one(
        &self,
        ctx: &crate::languages::types::FileContext<'_>,
        pack: &'static dyn LanguagePack,
        file: &str,
        c: &ClassificationRequest,
    ) -> ProviderClassification {
        let site = pack
            .classify_site(ctx, c.span.start_line, c.span.start_col)
            .and_then(|site| {
                Some(ClassifiedReference {
                    kind: ReferenceKind::parse(site.kind.as_str())?,
                    site: site.site,
                    bare: site.bare,
                })
            });
        let line = usize::try_from(c.span.start_line - 1)
            .ok()
            .and_then(|row| ctx.lines.get(row))
            .copied()
            .unwrap_or("");
        let token = if c.span.start_line == c.span.end_line {
            js_slice(line, c.span.start_col - 1, Some(c.span.end_col))
        } else {
            ""
        };
        let is_quote =
            |unit: Option<u16>| unit.is_some_and(|u| u == 0x22 || u == 0x27 || u == 0x60);
        let first = utf16_at(token, 0);
        let last = utf16_len(token)
            .checked_sub(1)
            .and_then(|at| utf16_at(token, at));
        let before = usize::try_from(c.span.start_col - 2)
            .ok()
            .and_then(|at| utf16_at(line, at));
        let after = usize::try_from(c.span.end_col)
            .ok()
            .and_then(|at| utf16_at(line, at));
        let specifier = if is_quote(first) && last == first {
            Some(js_slice(token, 1, Some(-1)).to_string())
        } else if is_quote(before) && after == before {
            Some(token.to_string())
        } else {
            None
        };
        let module_file = specifier.as_ref().and_then(|specifier| {
            pack.resolve_module(specifier, file, &self.repo)
                .into_iter()
                .find(|f| c.module_files.contains(f))
        });
        let row = usize::try_from(c.span.start_line - 1).unwrap_or(0);
        let column = usize::try_from(c.span.start_col - 1).unwrap_or(0);
        let mut node = ctx
            .tree
            .root_node()
            .descendant_for_position(Point::new(row, column), Point::new(row, column + 1));
        while let Some(parent) = node
            .and_then(|n| n.parent())
            .filter(|p| p.parent().is_some())
        {
            node = Some(parent);
        }
        ProviderClassification {
            site,
            specifier,
            module_file,
            statement: node.map(|node| node_span(node, ctx.lines)),
            failed: false,
        }
    }
}
