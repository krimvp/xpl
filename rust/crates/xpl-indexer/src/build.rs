//! Port of `packages/indexer/src/build.ts`: `build_index` and `write_index` (ARCHITECTURE.md §3).
//!
//! Pipeline: capture source -> TreeSitterProvider extracts declarations and heuristic relationships ->
//! normalize and merge -> optional semantic providers feed the same normalization and coverage merge ->
//! commit id and language summary. xpl owns IDs, hashes, source evidence and canonical positions.
//!
//! Rust: `build_index` does its work on a thread of `parse::PACK_STACK_BYTES` and waits for it (PORTING.md,
//! Decisions 19): the packs, the providers and the resolver recurse over syntax trees and call chains. So the
//! options must be `Send`: the callbacks are `Sync`.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use indexmap::{IndexMap, IndexSet};
use xpl_core::util::{cmp, js_trim};
use xpl_core::{
    split_lines, AnalysisCapability, AnalysisReport, AnalysisStatus, Error, FileLanguage, FilePath,
    IndexedFile, IndexedSymbol, LanguageInfo, LanguageRefs, Ordered, Reference, Resolution,
    SymbolIndex, INDEX_SCHEMA, RELATIONSHIP_CAPABILITIES,
};

use crate::abort::{throw_if_aborted, AbortSignal};
use crate::analysis::relationship_report;
use crate::ast::span_contains;
use crate::commit::{resolve_commit_id, validate_commit_id, CommitIdOptions, PathHash};
use crate::extraction_cache::{ExtractionCache, ExtractionReport};
use crate::files::{
    detect_git, discover_files, node_fs_error, read_source, DiscoverOptions, ExclusionReport,
    ExclusionScope, GitOptions, FILE_LANGUAGES,
};
use crate::hash::FileHasher;
use crate::languages::pack_for_file;
use crate::languages::types::{PackRefs, RepoView, Span};
use crate::parse::{ParserPool, PACK_STACK_BYTES};
use crate::progress::{IndexPhase, IndexProgress};
use crate::providers::{
    file_of_id, index_providers, merge_provider, normalize_provider, BlindSpot,
    ClassificationRequest, ClassifyFn, IndexProvider, MergedFacts, NormalizedProvider,
    PreviousFacts, ProviderClassification, ProviderInput, ProviderMode, ProviderSource,
};
use crate::repo::{GetText, SourceRepoView};
use crate::resolve::typescript_experiment::TypeScriptResolutionExperiment;
use crate::scip::node::path;
use crate::snapshot::IndexInputs;
use crate::symbols::{SymbolEntry, SymbolLookup};
use crate::tree_sitter::{
    syntax_classifier, web_tree_sitter_version, TreeSitterProvider, UsedPack,
};
use crate::wasm_files::{grammar_wasm, package_version, INDEXER_VERSION};

/// `BuildIndexOptions.onProgress`.
pub type OnProgress<'a> = dyn Fn(IndexProgress) + Sync + 'a;
/// `BuildIndexOptions.getText`.
pub type ReadText<'a> = dyn Fn(&str) -> Option<String> + Sync + 'a;

/// Options of `build_index` (ARCHITECTURE.md §3).
pub struct BuildIndexOptions<'a> {
    /// Stop between files/phases and cancel supported external providers.
    pub signal: Option<&'a AbortSignal>,
    pub on_progress: Option<&'a OnProgress<'a>>,
    /// Directory to index; paths in the index are relative to it.
    pub root: &'a str,
    /// Frozen source/configuration for watching. Caller must recheck inputs before publication.
    pub snapshot: Option<&'a IndexInputs>,
    /// Auxiliary reader used to record resolver configuration dependencies during capture.
    pub get_text: Option<&'a ReadText<'a>>,
    /// Git subprocess context for an isolated owned checkout; `None` for ordinary workspace indexing.
    pub git_options: Option<GitOptions>,
    /// Reuse file-local extraction in .explainer/cache. false neither reads nor writes the cache. Default true.
    pub cache: bool,
    /// Off-default, in-memory TypeScript heuristic investigation; not used by the CLI.
    pub experimental_resolution: Option<&'a mut TypeScriptResolutionExperiment>,
    /// Commit id override. Default: short HEAD when clean, else `wt-<hash>` (see §3).
    pub commit: Option<&'a str>,
    /// Precise (SCIP) references: "auto" (the default) falls back to heuristic refs, "require" fails instead,
    /// "off" skips. A string, as TypeScript checks it at run time.
    pub precise: Option<&'a str>,
    /// Restrict to these languages (`IndexedFile.language` values). Default: all.
    pub languages: Option<&'a [String]>,
    /// Providers to use instead of the additional provider registry (see providers.rs).
    pub providers: Option<Vec<Arc<dyn IndexProvider>>>,
}

impl<'a> BuildIndexOptions<'a> {
    /// The options of `buildIndex({ root })`.
    pub fn new(root: &'a str) -> BuildIndexOptions<'a> {
        BuildIndexOptions {
            signal: None,
            on_progress: None,
            root,
            snapshot: None,
            get_text: None,
            git_options: None,
            cache: true,
            experimental_resolution: None,
            commit: None,
            precise: None,
            languages: None,
            providers: None,
        }
    }
}

/// `BuildIndexResult.work`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct BuildWork {
    pub heuristic_resolution_ms: f64,
    pub semantic_ms: f64,
    pub semantic_runs: i64,
}

#[derive(Clone, Debug)]
pub struct BuildIndexResult {
    pub index: SymbolIndex,
    pub warnings: Vec<String>,
    pub exclusions: ExclusionReport,
    pub extraction: ExtractionReport,
    pub work: BuildWork,
}

fn resolve_root(root: &str) -> Result<String, Error> {
    let abs = path::resolve(&[root]);
    match fs::metadata(&abs) {
        Err(_) => Err(Error::new(format!(
            "cannot index \"{root}\": no such directory"
        ))),
        Ok(info) if !info.is_dir() => Err(Error::new(format!(
            "cannot index \"{root}\": not a directory"
        ))),
        Ok(_) => Ok(abs),
    }
}

fn parse_language_filter(languages: Option<&[String]>) -> Result<Option<Vec<FileLanguage>>, Error> {
    let Some(languages) = languages else {
        return Ok(None);
    };
    let bad: Vec<&String> = languages
        .iter()
        .filter(|l| {
            !FILE_LANGUAGES
                .iter()
                .any(|known| known.as_str() == l.as_str())
        })
        .collect();
    if !bad.is_empty() {
        return Err(Error::new(format!(
            "unknown language{} {} (expected: {})",
            if bad.len() > 1 { "s" } else { "" },
            bad.iter()
                .map(|b| format!("\"{b}\""))
                .collect::<Vec<_>>()
                .join(", "),
            FILE_LANGUAGES
                .iter()
                .map(|l| l.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        )));
    }
    Ok(Some(
        languages
            .iter()
            .filter_map(|l| FileLanguage::parse(l))
            .collect(),
    ))
}

/// `tree-sitter-x@version` of a grammar package, from this package's pinned dependencies.
fn grammar_version(name: &str) -> String {
    // name.replace(/^@[^/]+\//, "")
    let short = match name.strip_prefix('@').and_then(|rest| rest.split_once('/')) {
        Some((scope, rest)) if !scope.is_empty() => rest,
        _ => name,
    };
    let version = package_version(name).unwrap_or("?");
    let version = version.strip_prefix(['^', '~']).unwrap_or(version);
    format!("{short}@{version}")
}

/// `grammar_version` of every grammar package the used packs parse with, sorted.
fn grammar_versions(packs: &[UsedPack]) -> Vec<String> {
    let mut names: IndexSet<&'static str> = IndexSet::new();
    for UsedPack { pack, language } in packs {
        names.insert(grammar_wasm(pack.grammar_for(*language)).pkg);
    }
    let mut names: Vec<&str> = names.into_iter().collect();
    names.sort_by(|a, b| cmp(a, b));
    names.into_iter().map(grammar_version).collect()
}

/// The heuristic references to keep where the precise tool saw an occurrence it could not link
/// (`RelationshipResult.blind`): per position, the reference with the smallest site that holds it.
///
/// Rust: the references are named by their position in `refs` (TypeScript keeps a set of the objects).
fn kept_at_blind(refs: &[Reference], blind: &[BlindSpot], precise: &[Reference]) -> HashSet<usize> {
    let mut kept = HashSet::new();
    if blind.is_empty() {
        return kept;
    }
    // an edge the tool has at the same line already is not kept twice
    let edge = |r: &Reference| {
        format!(
            "{}\0{}\0{}\0{}",
            r.from,
            r.to,
            r.kind.as_str(),
            r.site.start_line
        )
    };
    let known: HashSet<String> = precise.iter().map(edge).collect();
    let mut by_file: HashMap<&str, Vec<usize>> = HashMap::new();
    for (i, r) in refs.iter().enumerate() {
        by_file.entry(file_of_id(&r.from)).or_default().push(i);
    }
    let size = |r: &Reference| {
        (r.site.end_line - r.site.start_line) * 100_000
            + (r.site.end_col.unwrap_or(0) - r.site.start_col.unwrap_or(0))
    };
    for at in blind {
        let mut best: Option<usize> = None;
        for &i in by_file.get(at.file.as_str()).into_iter().flatten() {
            let r = &refs[i];
            if r.kind.as_str() == "import" || !span_contains(&site_span(r), at.line, at.col) {
                continue;
            }
            if best.is_none_or(|best| size(r) < size(&refs[best])) {
                best = Some(i);
            }
        }
        if let Some(best) = best {
            if !known.contains(&edge(&refs[best])) {
                kept.insert(best);
            }
        }
    }
    kept
}

fn site_span(r: &Reference) -> Span {
    Span::new(
        r.site.start_line,
        r.site.start_col.unwrap_or(1),
        r.site.end_line,
        r.site.end_col.unwrap_or(9_007_199_254_740_991),
    )
}

fn compare_refs(a: &Reference, b: &Reference) -> std::cmp::Ordering {
    cmp(file_of_id(&a.from), file_of_id(&b.from))
        .then(a.site.start_line.cmp(&b.site.start_line))
        .then(
            a.site
                .start_col
                .unwrap_or(0)
                .cmp(&b.site.start_col.unwrap_or(0)),
        )
        .then(a.site.end_line.cmp(&b.site.end_line))
        .then(
            a.site
                .end_col
                .unwrap_or(0)
                .cmp(&b.site.end_col.unwrap_or(0)),
        )
        .then_with(|| cmp(a.kind.as_str(), b.kind.as_str()))
        .then_with(|| cmp(&a.from, &b.from))
        .then_with(|| cmp(&a.to, &b.to))
}

/// Build the symbol index of `opts.root`.
///
/// Runs on a thread of `PACK_STACK_BYTES` and returns when it is done.
pub fn build_index(opts: BuildIndexOptions<'_>) -> Result<BuildIndexResult, Error> {
    std::thread::scope(|scope| {
        let worker = std::thread::Builder::new()
            .name("xpl-build-index".to_string())
            .stack_size(PACK_STACK_BYTES)
            .spawn_scoped(scope, move || build_on_this_thread(opts));
        match worker {
            Ok(worker) => worker
                .join()
                .unwrap_or_else(|panic| std::panic::resume_unwind(panic)),
            Err(error) => Err(Error::new(format!(
                "cannot start the indexing thread: {error}"
            ))),
        }
    })
}

fn build_on_this_thread(mut opts: BuildIndexOptions<'_>) -> Result<BuildIndexResult, Error> {
    let signal = opts.signal;
    throw_if_aborted(signal)?;
    let progress = |event: IndexProgress| -> Result<(), Error> {
        throw_if_aborted(signal)?;
        if let Some(on_progress) = opts.on_progress {
            on_progress(event);
        }
        throw_if_aborted(signal)
    };
    progress(IndexProgress::new(IndexPhase::Discovering))?;
    let root = resolve_root(opts.root)?;
    let git_options = GitOptions {
        signal: signal.cloned(),
        ..opts.git_options.clone().unwrap_or_default()
    };
    let precise = opts.precise.unwrap_or("auto");
    if !matches!(precise, "auto" | "off" | "require") {
        return Err(Error::new(format!(
            "invalid precise mode \"{precise}\" (expected auto, off or require)"
        )));
    }
    let language_filter = parse_language_filter(opts.languages)?;
    let warnings: RefCell<Vec<String>> = RefCell::new(Vec::new());
    let warn = |message: String| warnings.borrow_mut().push(message);

    // 1. Discover files.
    let git = detect_git(&root, Some(&git_options));
    let snapshot = opts.snapshot;
    let discovery = match snapshot {
        Some(_) => None,
        None => Some(discover_files(
            &root,
            &DiscoverOptions {
                signal: signal.cloned(),
                content: true,
                languages: language_filter.clone(),
                git: Some(git.clone()),
                git_options: Some(git_options.clone()),
            },
        )?),
    };
    if let Some(discovery) = &discovery {
        warnings
            .borrow_mut()
            .extend(discovery.warnings.iter().cloned());
    }

    if snapshot.is_some_and(|snapshot| snapshot.root != root) {
        return Err(Error::new("snapshot belongs to another root"));
    }
    let mut sources: Vec<ProviderSource> = match snapshot {
        Some(snapshot) => snapshot
            .sources
            .iter()
            .filter(|s| {
                language_filter
                    .as_ref()
                    .is_none_or(|filter| filter.contains(&s.language))
            })
            .cloned()
            .collect(),
        None => Vec::new(),
    };
    let discovered = discovery.as_ref().map_or(&[][..], |d| d.files.as_slice());
    progress(IndexProgress {
        phase: IndexPhase::Reading,
        completed: Some(0),
        total: Some(if snapshot.is_some() {
            sources.len()
        } else {
            discovered.len()
        } as i64),
        provider: None,
    })?;
    for (read, file) in discovered.iter().enumerate() {
        throw_if_aborted(signal)?;
        // Deleted or unreadable since discovery.
        if let Ok(text) = read_source(file) {
            sources.push(ProviderSource {
                path: file.path.clone(),
                language: file.language,
                text,
            });
        }
        progress(IndexProgress {
            phase: IndexPhase::Reading,
            completed: Some(read as i64 + 1),
            total: Some(discovered.len() as i64),
            provider: None,
        })?;
    }
    let files: Vec<IndexedFile> = sources
        .iter()
        .map(|s| {
            let lines = split_lines(&s.text);
            IndexedFile {
                path: s.path.clone(),
                language: s.language,
                hash: FileHasher::new(&lines).hash_file(),
                lines: lines.len() as i64,
            }
        })
        .collect();
    let paths: Vec<FilePath> = files.iter().map(|f| f.path.clone()).collect();
    let repo_text: Option<GetText<'_>> = match (opts.get_text, snapshot) {
        (Some(get_text), _) => Some(Box::new(get_text)),
        (None, Some(snapshot)) => Some(Box::new(|path: &str| snapshot.texts.get(path).cloned())),
        (None, None) => None,
    };
    let repo = SourceRepoView::new(&root, &paths, repo_text);
    for source in &sources {
        if let Some(pack) = pack_for_file(&source.path, source.language) {
            pack.read_configuration(&source.path, &repo);
        }
    }
    let source_text: HashMap<&str, &str> = sources
        .iter()
        .map(|s| (s.path.as_str(), s.text.as_str()))
        .collect();
    let extraction_cache = ExtractionCache::new(&root, opts.cache);
    let mut work = BuildWork::default();
    let read_text = |path: &str| -> Option<String> {
        match source_text.get(path) {
            Some(text) => Some(text.to_string()),
            None => repo.read_text(path).map(|text| text.to_string()),
        }
    };
    let warn_build = |message: &str| warn(message.to_string());
    let on_progress = |event: IndexProgress| {
        if let Some(on_progress) = opts.on_progress {
            on_progress(event);
        }
    };
    let languages: Vec<FileLanguage> = files
        .iter()
        .map(|f| f.language)
        .collect::<IndexSet<_>>()
        .into_iter()
        .collect();
    let empty_lookup = SymbolLookup::new(&[]);
    let provider_input = ProviderInput {
        signal,
        on_progress: Some(&on_progress),
        extraction_cache: Some(&extraction_cache),
        root: &root,
        languages: &languages,
        files: &files,
        lookup: &empty_lookup,
        warn: &warn_build,
        classify: None,
        sources: &sources,
        symbols: &[],
        read_text: &read_text,
    };
    let mut syntax = TreeSitterProvider::new(opts.experimental_resolution.take());
    let syntax_output = syntax.analyze(&provider_input)?;
    work.heuristic_resolution_ms = syntax.resolution_ms;
    let normalized_syntax = normalize_provider(&provider_input, &syntax_output)?;
    let MergedFacts {
        mut entries,
        mut refs,
        mut providers,
    } = merge_provider(
        &PreviousFacts::default(),
        &normalized_syntax,
        &HashSet::new(),
    );
    let additional_providers = opts.providers.take().unwrap_or_else(index_providers);
    let syntax_languages: HashSet<FileLanguage> = additional_providers
        .iter()
        .filter(|p| p.mode() == ProviderMode::Syntax)
        .flat_map(|p| p.languages().iter().copied())
        .collect();
    let language_of_file: HashMap<&str, FileLanguage> = files
        .iter()
        .map(|f| (f.path.as_str(), f.language))
        .collect();
    let mut analysis: Vec<Ordered<AnalysisReport>> = normalized_syntax
        .analysis
        .iter()
        .cloned()
        .map(|mut report| {
            if report.provider == "text" {
                report.value.files.retain(|file| {
                    !language_of_file
                        .get(file.as_str())
                        .is_some_and(|language| syntax_languages.contains(language))
                });
            }
            report
        })
        .filter(|report| !report.files.is_empty())
        .collect();
    let used_packs = std::mem::take(&mut syntax.used_packs);
    let resource_sites = std::mem::take(&mut syntax.resource_sites);
    let http_sites = std::mem::take(&mut syntax.http_sites);
    warnings
        .borrow_mut()
        .extend(std::mem::take(&mut syntax.warnings));
    drop(syntax);
    let heuristic_files: Vec<&ProviderSource> = sources
        .iter()
        .filter(|s| {
            pack_for_file(&s.path, s.language).is_some_and(|p| p.refs() == PackRefs::Heuristic)
        })
        .collect();

    // 4. Precise references replace the heuristic ones of the languages they cover.
    let ref_languages: IndexSet<FileLanguage> = sources
        .iter()
        .filter(|s| {
            pack_for_file(&s.path, s.language).is_some_and(|p| p.refs() == PackRefs::Heuristic)
                || additional_providers.iter().any(|p| {
                    p.mode() == ProviderMode::Syntax && p.languages().contains(&s.language)
                })
        })
        .map(|s| s.language)
        .collect();
    let mut precise_tools: IndexMap<FileLanguage, String> = IndexMap::new();
    let mut heuristic_tools: IndexMap<FileLanguage, String> = IndexMap::new();
    // Last replacement of each file/kind owns its resolution, even when it emitted no references.
    let mut relationship_analysis: IndexMap<String, Relationship> = IndexMap::new();
    // Per language: files that keep heuristic references because the precise tool did not describe them.
    let mut kept_heuristic_files: HashMap<FileLanguage, i64> = HashMap::new();
    {
        let available: Vec<&Arc<dyn IndexProvider>> = additional_providers
            .iter()
            .filter(|p| p.mode() == ProviderMode::Syntax || precise != "off")
            .collect();
        if precise == "require" {
            let mut uncovered: Vec<&str> = ref_languages
                .iter()
                .filter(|l| {
                    !available.iter().any(|r| {
                        r.mode() != ProviderMode::Syntax
                            && r.languages().contains(l)
                            && RELATIONSHIP_CAPABILITIES
                                .iter()
                                .any(|c| r.capabilities().contains_key(c))
                    })
                })
                .map(|l| l.as_str())
                .collect();
            if !uncovered.is_empty() {
                uncovered.sort_by(|a, b| cmp(a, b));
                return Err(Error::new(format!(
                    "precise references are required (precise: \"require\") but no precise provider is available for: {}",
                    uncovered.join(", ")
                )));
            }
        }
        let source_pool = ParserPool::new();
        let classifier = syntax_classifier(&source_pool, &provider_input);
        let classify = |file: &str,
                        candidates: &[ClassificationRequest]|
         -> Result<Option<Vec<ProviderClassification>>, Error> {
            classifier.classify(file, candidates)
        };
        for provider in available {
            throw_if_aborted(signal)?;
            let provider_languages: Vec<FileLanguage> = provider
                .languages()
                .iter()
                .copied()
                .filter(|l| files.iter().any(|f| f.language == *l))
                .collect();
            if provider_languages.is_empty() {
                continue;
            }
            progress(IndexProgress {
                phase: IndexPhase::Provider,
                completed: None,
                total: None,
                provider: Some(provider.id().to_string()),
            })?;
            let report_files: Vec<FilePath> = files
                .iter()
                .filter(|f| provider_languages.contains(&f.language))
                .map(|f| f.path.clone())
                .collect();
            let diagnostics: RefCell<Vec<String>> = RefCell::new(Vec::new());
            let mut observed: Option<Vec<Ordered<AnalysisReport>>> = None;
            let attempt = run_provider(
                provider.as_ref(),
                &ProviderRun {
                    base: &provider_input,
                    classify: &classify,
                    languages: &provider_languages,
                    entries: &entries,
                    refs: &refs,
                    providers: &providers,
                    report_files: &report_files,
                    warnings: &warnings,
                    diagnostics: &diagnostics,
                },
                &mut work,
                &mut observed,
            );
            match attempt {
                Ok(done) => {
                    entries = done.merged.entries;
                    refs = done.merged.refs;
                    providers = done.merged.providers;
                    analysis.extend(done.observed);
                    for (key, value) in done.relationships {
                        relationship_analysis.insert(key, value);
                    }
                }
                Err(error) => {
                    throw_if_aborted(signal)?;
                    let message = error.message;
                    let mut diagnostics = diagnostics.into_inner();
                    diagnostics.push(message.clone());
                    match observed {
                        Some(observed) => {
                            analysis.extend(observed.into_iter().map(|mut report| {
                                let mut all = report.value.diagnostics.take().unwrap_or_default();
                                all.extend(diagnostics.iter().cloned());
                                report.value.diagnostics = Some(all);
                                report
                            }))
                        }
                        None => analysis.push(relationship_report(
                            provider.id(),
                            &provider.capabilities(),
                            report_files.clone(),
                            None,
                            diagnostics,
                        )),
                    }
                    let syntax_mode = provider.mode() == ProviderMode::Syntax;
                    if precise == "require" {
                        return Err(Error::new(format!(
                            "{} provider \"{}\" failed: {message}",
                            if syntax_mode { "syntax" } else { "precise" },
                            provider.id()
                        )));
                    }
                    warn(if syntax_mode {
                        format!(
                            "syntax provider \"{}\" failed ({message}); previous checked facts remain",
                            provider.id()
                        )
                    } else {
                        format!(
                            "precise provider \"{}\" failed ({message}); using heuristic references for {}",
                            provider.id(),
                            provider_languages
                                .iter()
                                .map(|l| l.as_str())
                                .collect::<Vec<_>>()
                                .join(", ")
                        )
                    });
                }
            }
        }
        let mut precise_files: HashSet<&str> = HashSet::new();
        for Relationship {
            file,
            resolution,
            tool,
        } in relationship_analysis.values()
        {
            let Some(language) = language_of_file.get(file.as_str()) else {
                continue;
            };
            if *resolution == Some(Resolution::Heuristic) {
                heuristic_tools.insert(*language, tool.clone());
            }
            if *resolution != Some(Resolution::Precise) {
                continue;
            }
            precise_files.insert(file);
            precise_tools.insert(*language, tool.clone());
        }
        for language in precise_tools.keys() {
            let count = heuristic_files
                .iter()
                .filter(|f| f.language == *language && !precise_files.contains(f.path.as_str()))
                .count();
            if count > 0 {
                kept_heuristic_files.insert(*language, count as i64);
            }
        }
        if precise == "require" {
            let mut missing: Vec<&str> = ref_languages
                .iter()
                .filter(|l| !precise_tools.contains_key(*l))
                .map(|l| l.as_str())
                .collect();
            if !missing.is_empty() {
                missing.sort_by(|a, b| cmp(a, b));
                return Err(Error::new(format!(
                    "precise references are required but no usable precise relationship analysis was produced for: {}",
                    missing.join(", ")
                )));
            }
        }
    }
    // Web requests match routes after every other reference is known: a handler name resolves through them.
    let requests = crate::http::resolve_requests(&http_sites, &entries, &refs)?;
    refs.extend(requests);
    refs.sort_by(compare_refs);

    progress(IndexProgress::new(IndexPhase::Finishing))?;
    // 5. Commit id, language summary, tool string.
    let path_hashes: Vec<PathHash<'_>> = files.iter().map(PathHash::from).collect();
    let explicit = opts
        .commit
        .filter(|commit| !commit.is_empty())
        .or_else(|| snapshot.and_then(|s| s.clean_head.as_deref()));
    let commit = resolve_commit_id(&CommitIdOptions {
        commit: explicit,
        git: if snapshot.is_some() {
            None
        } else {
            git.as_ref()
        },
        files: &path_hashes,
        root: &root,
        git_options: Some(&git_options),
    })?;
    let languages = summarize_languages(
        &files,
        &entries,
        &used_packs,
        &precise_tools,
        &kept_heuristic_files,
        &heuristic_tools,
    );
    let tool = format!(
        "xpl-indexer@{INDEXER_VERSION} web-tree-sitter@{} {}",
        web_tree_sitter_version(),
        grammar_versions(&used_packs).join(" ")
    );
    let tool = js_trim(&tool).to_string();

    let resources = crate::resources::resolve_resources(&resource_sites, &paths, &entries);
    let index = SymbolIndex {
        schema: INDEX_SCHEMA.to_string(),
        commit,
        tool,
        languages,
        root: Some(root.clone()),
        files,
        symbols: entries.into_iter().map(|e| e.symbol).collect(),
        refs,
        providers: Some(providers),
        analysis: Some(analysis),
        resources: (!resources.is_empty()).then_some(resources),
        pruned: None,
    };
    throw_if_aborted(signal)?;
    Ok(BuildIndexResult {
        index,
        warnings: warnings.into_inner(),
        exclusions: match discovery {
            Some(discovery) => discovery.exclusions,
            None => ExclusionReport {
                scope: ExclusionScope::SnapshotUnavailable,
                reasons: Vec::new(),
            },
        },
        extraction: extraction_cache.report(),
        work,
    })
}

/// What one additional provider is run with.
struct ProviderRun<'r, 'a> {
    base: &'r ProviderInput<'a>,
    classify: &'r ClassifyFn<'r>,
    languages: &'r [FileLanguage],
    entries: &'r [SymbolEntry],
    refs: &'r [Reference],
    providers: &'r [xpl_core::AnalysisProvenance],
    report_files: &'r [FilePath],
    warnings: &'r RefCell<Vec<String>>,
    diagnostics: &'r RefCell<Vec<String>>,
}

/// Which provider's run decides the resolution of one kind of reference in one file.
struct Relationship {
    file: FilePath,
    resolution: Option<Resolution>,
    tool: String,
}

/// What a provider that ran well adds to the build.
struct ProviderDone {
    merged: MergedFacts,
    observed: Vec<Ordered<AnalysisReport>>,
    relationships: Vec<(String, Relationship)>,
}

/// The `try` block of the provider loop of `buildIndex`. `observed` is set once the output is normalized: the
/// `catch` reports it.
fn run_provider(
    provider: &dyn IndexProvider,
    run: &ProviderRun<'_, '_>,
    work: &mut BuildWork,
    observed: &mut Option<Vec<Ordered<AnalysisReport>>>,
) -> Result<ProviderDone, Error> {
    let symbols: Vec<IndexedSymbol> = run
        .entries
        .iter()
        .map(|e| IndexedSymbol {
            range: e.span.range(),
            ..e.symbol.clone()
        })
        .collect();
    let lookup = SymbolLookup::new(run.entries);
    let warn = |message: &str| {
        run.warnings.borrow_mut().push(message.to_string());
        run.diagnostics.borrow_mut().push(message.to_string());
    };
    let input = ProviderInput {
        languages: run.languages,
        symbols: &symbols,
        lookup: &lookup,
        warn: &warn,
        classify: Some(run.classify),
        ..*run.base
    };
    let semantic = provider.mode() != ProviderMode::Syntax;
    if semantic {
        work.semantic_runs += 1;
    }
    let started = Instant::now();
    let output = provider.analyze(&input).and_then(|output| {
        throw_if_aborted(input.signal)?;
        Ok(output)
    });
    if semantic {
        work.semantic_ms += started.elapsed().as_secs_f64() * 1000.0;
    }
    let output = output?;
    let normalized: NormalizedProvider = normalize_provider(&input, &output)?;
    *observed = Some(normalized.analysis.clone());
    let observed_reports = &normalized.analysis;
    let capabilities = provider.capabilities();
    let advertised: Vec<AnalysisCapability> = capabilities.keys().copied().collect();
    // (report, result) positions of the results that count
    let mut usable: Vec<(usize, usize)> = Vec::new();
    for (r, report) in observed_reports.iter().enumerate() {
        for (i, result) in report.results.iter().enumerate() {
            if matches!(
                result.status,
                AnalysisStatus::Supported | AnalysisStatus::Partial
            ) && !result.analyzed_files.is_empty()
                && result.capabilities.iter().any(|c| advertised.contains(c))
            {
                usable.push((r, i));
            }
        }
    }
    if usable.is_empty() {
        let all_unavailable = !advertised.is_empty()
            && advertised.iter().all(|c| {
                observed_reports.iter().any(|report| {
                    report.results.iter().any(|r| {
                        r.capabilities.contains(c)
                            && matches!(
                                r.status,
                                AnalysisStatus::Failed | AnalysisStatus::Unsupported
                            )
                    })
                })
            });
        if all_unavailable {
            return Err(Error::new(format!(
                "all advertised {} failed or were unsupported",
                if semantic {
                    "relationship kinds"
                } else {
                    "capabilities"
                }
            )));
        }
        return Err(Error::new(format!(
            "the tool described none of the {} {} file(s)",
            run.report_files.len(),
            run.languages
                .iter()
                .map(|l| l.as_str())
                .collect::<Vec<_>>()
                .join("/")
        )));
    }
    let kept = kept_at_blind(
        run.refs,
        output.blind.as_deref().unwrap_or(&[]),
        &normalized.refs,
    );
    let merged = merge_provider(
        &PreviousFacts {
            entries: run.entries,
            refs: run.refs,
            providers: run.providers,
        },
        &normalized,
        &kept,
    );
    let heuristic_kinds: HashSet<String> = normalized
        .refs
        .iter()
        .filter(|r| r.resolution == Resolution::Heuristic)
        .map(|r| format!("{}\0{}", file_of_id(&r.from), r.kind.as_str()))
        .collect();
    let report_files: HashSet<&str> = run.report_files.iter().map(String::as_str).collect();
    let mut relationships = Vec::new();
    for (r, report) in observed_reports.iter().enumerate() {
        let in_report: HashSet<&str> = report.files.iter().map(String::as_str).collect();
        for (i, result) in report.results.iter().enumerate() {
            if !usable.contains(&(r, i)) {
                continue;
            }
            for kind in RELATIONSHIP_CAPABILITIES {
                if !capabilities.contains_key(&kind)
                    || !report.capabilities.contains_key(&kind)
                    || !result.capabilities.contains(&kind)
                {
                    continue;
                }
                for file in &result.analyzed_files {
                    if !in_report.contains(file.as_str()) || !report_files.contains(file.as_str()) {
                        continue;
                    }
                    let key = format!("{file}\0{}", kind.as_str());
                    let resolution = if heuristic_kinds.contains(&key) {
                        Some(Resolution::Heuristic)
                    } else {
                        result.resolution
                    };
                    relationships.push((
                        key,
                        Relationship {
                            file: file.clone(),
                            resolution,
                            tool: output.tool.clone(),
                        },
                    ));
                }
            }
        }
    }
    Ok(ProviderDone {
        merged,
        observed: normalized.analysis,
        relationships,
    })
}

fn summarize_languages(
    files: &[IndexedFile],
    entries: &[SymbolEntry],
    used_packs: &[UsedPack],
    precise_tools: &IndexMap<FileLanguage, String>,
    kept_heuristic_files: &HashMap<FileLanguage, i64>,
    heuristic_tools: &IndexMap<FileLanguage, String>,
) -> IndexMap<String, LanguageInfo> {
    let language_of: HashMap<&str, FileLanguage> = files
        .iter()
        .map(|f| (f.path.as_str(), f.language))
        .collect();
    let mut pack_of: HashMap<FileLanguage, &UsedPack> = HashMap::new();
    for used in used_packs {
        pack_of.insert(used.language, used);
    }
    let mut counts: IndexMap<FileLanguage, (i64, i64)> = IndexMap::new();
    for file in files {
        counts.entry(file.language).or_insert((0, 0)).0 += 1;
    }
    for entry in entries {
        if let Some(language) = language_of.get(entry.symbol.file.as_str()) {
            if let Some(count) = counts.get_mut(language) {
                count.1 += 1;
            }
        }
    }
    let mut languages: Vec<FileLanguage> = counts.keys().copied().collect();
    languages.sort_by(|a, b| cmp(a.as_str(), b.as_str()));
    let mut result = IndexMap::new();
    for language in languages {
        let (files, symbols) = counts[&language];
        let mut info = LanguageInfo {
            files,
            symbols,
            refs: LanguageRefs::None,
            tool: None,
            heuristic_files: None,
        };
        if let Some(tool) = precise_tools.get(&language) {
            info.refs = LanguageRefs::Precise;
            info.tool = Some(tool.clone());
            let kept = kept_heuristic_files.get(&language).copied().unwrap_or(0);
            if kept > 0 {
                info.heuristic_files = Some(kept);
            }
        } else if let Some(tool) = heuristic_tools.get(&language) {
            info.refs = LanguageRefs::Heuristic;
            info.tool = Some(tool.clone());
        } else if let Some(used) = pack_of
            .get(&language)
            .filter(|used| used.pack.refs() == PackRefs::Heuristic)
        {
            info.refs = LanguageRefs::Heuristic;
            info.tool = Some(format!(
                "xpl-heuristic@{INDEXER_VERSION} ({})",
                grammar_version(grammar_wasm(used.pack.grammar_for(language)).pkg)
            ));
        }
        result.insert(language.as_str().to_string(), info);
    }
    result
}

/// Contents `.explainer/.gitignore` must have: the generated indexes are never committed.
const GITIGNORE_LINES: [&str; 3] = ["index-*.json", "cache/", "revisions/"];

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Write `<root>/.explainer/index-<commit>.json` (one line of JSON: indentation was 28% of its bytes, paid by
/// every command that parses it) and make sure `.explainer/.gitignore` ignores `index-*.json`. Returns the
/// absolute path of the index file.
pub fn write_index(
    root: &str,
    index: &SymbolIndex,
    signal: Option<&AbortSignal>,
) -> Result<String, Error> {
    throw_if_aborted(signal)?;
    let dir = path::join(&[&path::resolve(&[root]), ".explainer"]);
    let commit = validate_commit_id(&index.commit)?;
    fs::create_dir_all(&dir).map_err(|e| Error::new(node_fs_error(&e, "mkdir", &dir)))?;

    let ignore_path = path::join(&[&dir, ".gitignore"]);
    let existing = fs::read(&ignore_path)
        .ok()
        .map(|bytes| crate::files::read_utf8(&bytes));
    let old = existing.as_deref().unwrap_or("");
    let old_lines: Vec<&str> = old
        .split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line))
        .collect();
    let missing: Vec<&str> = GITIGNORE_LINES
        .iter()
        .copied()
        .filter(|line| !old_lines.iter().any(|old| js_trim(old) == *line))
        .collect();
    if !missing.is_empty() {
        let separator = if !old.is_empty() && !old.ends_with('\n') {
            "\n"
        } else {
            ""
        };
        let text = format!("{old}{separator}{}\n", missing.join("\n"));
        fs::write(&ignore_path, text)
            .map_err(|e| Error::new(node_fs_error(&e, "open", &ignore_path)))?;
    }

    let target = path::join(&[&dir, &format!("index-{commit}.json")]);
    let temp = path::join(&[
        &dir,
        &format!(
            ".index-{commit}.json.{}-{}-{}.tmp",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |since| since.as_nanos()),
            TEMP_COUNTER.fetch_add(1, Ordering::Relaxed)
        ),
    ]);
    let written = (|| -> Result<(), Error> {
        throw_if_aborted(signal)?;
        let mut text = serde_json::to_string(index).map_err(|e| Error::new(e.to_string()))?;
        text.push('\n');
        fs::write(&temp, text).map_err(|e| Error::new(node_fs_error(&e, "open", &temp)))?;
        throw_if_aborted(signal)?;
        fs::rename(&temp, &target).map_err(|e| {
            Error::new(format!(
                "{} -> '{target}'",
                node_fs_error(&e, "rename", &temp)
            ))
        })?;
        Ok(())
    })();
    let _ = fs::remove_file(&temp);
    written?;
    Ok(path::normalize(&target))
}
