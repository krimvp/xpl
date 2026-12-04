//! Port of `packages/indexer/src/resolve/typescript-experiment.ts`.
//!
//! Off-default TypeScript-pack investigation. Retains plain references in one process, never on disk.
//! Bump SEMANTIC_REVISION when resolver/module rules change independently of the extraction key.
//! Imports, re-exports and same-directory candidates form a conservative dependency graph. Discovery
//! and configuration changes invalidate the project, including unresolved sites with no existing edge.
//! Every lookup table, pack inference, resource pass and external provider still runs fresh.
//!
//! How the Rust differs from the TypeScript: the texts that TypeScript builds with `JSON.stringify` only to
//! compare two builds (`identities`, `discovery`, `configuration`) are built with `serde_json` here. They say
//! the same things, so two of them are equal here exactly when they are equal there.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::Instant;

use indexmap::{IndexMap, IndexSet};
use xpl_core::collate::locale_compare;
use xpl_core::util::{cmp, js_slice};
use xpl_core::{Error, FilePath, Reference};

use crate::languages::types::{LanguagePack, PackCache, RepoView, SiteKind};
use crate::languages::TYPESCRIPT_PACK;
use crate::providers::ProviderSource;
use crate::resolve::heuristic::{resolve_heuristic, ResolverInput};
use crate::resources::posix_dirname;
use crate::symbols::SymbolEntry;

const SEMANTIC_REVISION: u32 = 1;

struct Snapshot {
    root: String,
    discovery: String,
    configuration: String,
    reads: Vec<String>,
    identities: HashMap<String, String>,
    dependents: HashMap<String, HashSet<String>>,
    refs: HashMap<String, Vec<Reference>>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct InvalidationReport {
    pub resolved_files: Vec<String>,
    pub reused_files: Vec<String>,
    /// Empty when dependency coverage allows reuse; otherwise the project-wide fallback reason.
    pub fallback: String,
    pub dependency_edges: usize,
    pub bookkeeping_ms: f64,
    pub resolution_ms: f64,
}

pub struct TypeScriptResolutionExperiment {
    pub report: InvalidationReport,
    previous: Option<Snapshot>,
}

impl Default for TypeScriptResolutionExperiment {
    fn default() -> Self {
        Self::new()
    }
}

/// The repository as the build sees it, noting every text a pack reads through it. It is a view of its own,
/// so what a pack worked out for the build's view (`cache`) does not answer for it: the packs read again.
struct RecordingRepo<'a> {
    inner: &'a dyn RepoView,
    reads: RefCell<IndexMap<String, Option<Rc<str>>>>,
    cache: PackCache,
}

impl RepoView for RecordingRepo<'_> {
    fn root(&self) -> &str {
        self.inner.root()
    }
    fn files(&self) -> &IndexSet<FilePath> {
        self.inner.files()
    }
    fn files_in_dir(&self, dir: &str) -> &[FilePath] {
        self.inner.files_in_dir(dir)
    }
    fn read_text(&self, path: &str) -> Option<Rc<str>> {
        let text = self.inner.read_text(path);
        self.reads
            .borrow_mut()
            .insert(path.to_string(), text.clone());
        text
    }
    fn cache(&self) -> &PackCache {
        &self.cache
    }
}

fn milliseconds(from: Instant) -> f64 {
    from.elapsed().as_secs_f64() * 1000.0
}

/// A text that two values share exactly when they are equal.
fn signature<T: serde::Serialize>(value: &T) -> Result<String, Error> {
    serde_json::to_string(value).map_err(|error| Error::new(error.to_string()))
}

impl TypeScriptResolutionExperiment {
    pub fn new() -> TypeScriptResolutionExperiment {
        TypeScriptResolutionExperiment {
            report: InvalidationReport {
                resolved_files: Vec::new(),
                reused_files: Vec::new(),
                fallback: "initial build".to_string(),
                dependency_edges: 0,
                bookkeeping_ms: 0.0,
                resolution_ms: 0.0,
            },
            previous: None,
        }
    }

    /// An `Err` is an exception of TypeScript: the stack overflow of `resolve_heuristic`, or the `TypeError` for
    /// a reference from a file that is not one of the input (a path with a `#` in it).
    pub fn resolve(
        &mut self,
        input: &ResolverInput<'_>,
        sources: &[ProviderSource],
        extraction_identities: &HashMap<String, String>,
    ) -> Result<Vec<Reference>, Error> {
        let started = Instant::now();
        let mut paths: Vec<&str> = input.files.iter().map(|f| f.path.as_str()).collect();
        paths.sort_by(|a, b| cmp(a, b));
        let own_paths = || {
            paths
                .iter()
                .map(|path| path.to_string())
                .collect::<Vec<_>>()
        };
        let typescript =
            |source: &&ProviderSource| TYPESCRIPT_PACK.languages().contains(&source.language);
        let unsupported = input
            .files
            .iter()
            .any(|f| f.pack.id() != TYPESCRIPT_PACK.id());
        let unavailable = sources.iter().filter(typescript).any(|s| {
            !paths.contains(&s.path.as_str()) || !extraction_identities.contains_key(&s.path)
        });
        if unsupported || unavailable {
            self.previous = None;
            let resolution_started = Instant::now();
            let refs = resolve_heuristic(input)?;
            let resolution_ms = milliseconds(resolution_started);
            self.report = InvalidationReport {
                resolved_files: own_paths(),
                reused_files: Vec::new(),
                fallback: if unsupported {
                    "unsupported heuristic pack"
                } else {
                    "extraction identity unavailable"
                }
                .to_string(),
                dependency_edges: 0,
                bookkeeping_ms: milliseconds(started) - resolution_ms,
                resolution_ms,
            };
            return Ok(refs);
        }

        // Module resolution can read ignored/unindexed configs and observe missing ones. Re-read both.
        let repo = RecordingRepo {
            inner: input.repo,
            reads: RefCell::default(),
            cache: PackCache::default(),
        };
        for path in self.previous.iter().flat_map(|previous| &previous.reads) {
            repo.read_text(path);
        }
        let mut dependents: HashMap<String, HashSet<String>> = paths
            .iter()
            .map(|path| (path.to_string(), HashSet::new()))
            .collect();
        let mut by_dir: HashMap<&str, Vec<&str>> = HashMap::new();
        for path in &paths {
            by_dir.entry(posix_dirname(path)).or_default().push(path);
        }
        let mut dependency_edges = 0;
        for file in input.files {
            let mut dependencies: IndexSet<String> = by_dir
                .get(posix_dirname(&file.path))
                .into_iter()
                .flatten()
                .map(|peer| peer.to_string())
                .collect();
            let modules: IndexSet<&str> = (file.imports.iter().map(|b| b.module.as_str()))
                .chain(file.exports.iter().filter_map(|e| e.module.as_deref()))
                .chain(
                    (file.sites.iter())
                        .filter(|s| s.kind == SiteKind::Import)
                        .map(|s| s.name.as_str()),
                )
                .collect();
            for spec in modules {
                dependencies.extend(file.pack.resolve_module(spec, &file.path, &repo));
            }
            dependencies.shift_remove(&file.path);
            for dependency in dependencies {
                // Non-code targets are covered by the project configuration signature below.
                let Some(callers) = dependents.get_mut(&dependency) else {
                    continue;
                };
                callers.insert(file.path.clone());
                dependency_edges += 1;
            }
        }

        let mut entries: HashMap<&str, Vec<&SymbolEntry>> = HashMap::new();
        for entry in input.entries {
            entries
                .entry(entry.symbol.file.as_str())
                .or_default()
                .push(entry);
        }
        let mut identities: HashMap<String, String> = HashMap::new();
        for path in &paths {
            let identity = signature(&(
                SEMANTIC_REVISION,
                extraction_identities.get(*path),
                entries.get(path),
            ))?;
            identities.insert(path.to_string(), identity);
        }
        let discovery = signature(
            &sources
                .iter()
                .map(|s| (&s.path, s.language))
                .collect::<Vec<_>>(),
        )?;
        let configuration = {
            let reads = repo.reads.borrow();
            let mut sorted_reads: Vec<(&String, Option<&str>)> = reads
                .iter()
                .map(|(path, text)| (path, text.as_deref()))
                .collect();
            sorted_reads.sort_by(|(a, _), (b, _)| locale_compare(a, b));
            signature(&(
                sources
                    .iter()
                    .filter(|s| !typescript(s))
                    .collect::<Vec<_>>(),
                sorted_reads,
            ))?
        };
        let previous = self.previous.as_ref();
        let fallback = match previous {
            None => "initial build",
            Some(previous) if previous.root != input.repo.root() => "repository changed",
            Some(previous) if previous.discovery != discovery => "file discovery changed",
            Some(previous) if previous.configuration != configuration => "configuration changed",
            Some(_) => "",
        };
        let mut dirty: IndexSet<String> = paths
            .iter()
            .filter(|path| {
                !fallback.is_empty()
                    || previous.and_then(|previous| previous.identities.get(**path))
                        != identities.get(**path)
            })
            .map(|path| path.to_string())
            .collect();
        // Traverse old and new dependencies: a removed import must also retire its previous facts.
        let mut at = 0;
        while at < dirty.len() {
            let path = dirty[at].clone();
            at += 1;
            let old = previous.and_then(|previous| previous.dependents.get(&path));
            for callers in [old, dependents.get(&path)].into_iter().flatten() {
                dirty.extend(callers.iter().cloned());
            }
        }
        let resolve_files: HashSet<FilePath> = dirty.into_iter().collect();
        let dirty = &resolve_files;
        let resolution_started = Instant::now();
        // the resolver reads through the same view: what it reads is read again at the start of the next build
        let fresh = resolve_heuristic(&ResolverInput {
            repo: &repo,
            resolve_files: Some(dirty),
            ..*input
        })?;
        let resolution_ms = milliseconds(resolution_started);
        let mut refs: IndexMap<&str, Vec<Reference>> =
            paths.iter().map(|path| (*path, Vec::new())).collect();
        for reference in fresh {
            let file = match reference.from.find('#') {
                Some(at) => &reference.from[..at],
                None => js_slice(&reference.from, 0, Some(-1)),
            };
            let Some(at) = refs.get_index_of(file) else {
                return Err(Error::new(
                    "Cannot read properties of undefined (reading 'push')",
                ));
            };
            refs[at].push(reference);
        }
        for path in &paths {
            if !dirty.contains(*path) {
                let kept = previous.and_then(|previous| previous.refs.get(*path));
                refs.insert(path, kept.cloned().unwrap_or_default());
            }
        }
        let result: Vec<Reference> = refs.values().flatten().cloned().collect();
        self.previous = Some(Snapshot {
            root: input.repo.root().to_string(),
            discovery,
            configuration,
            reads: repo.reads.into_inner().into_keys().collect(),
            identities,
            dependents,
            refs: refs
                .into_iter()
                .map(|(path, refs)| (path.to_string(), refs))
                .collect(),
        });
        self.report = InvalidationReport {
            resolved_files: own_paths()
                .into_iter()
                .filter(|path| dirty.contains(path))
                .collect(),
            reused_files: own_paths()
                .into_iter()
                .filter(|path| !dirty.contains(path))
                .collect(),
            fallback: fallback.to_string(),
            dependency_edges,
            bookkeeping_ms: milliseconds(started) - resolution_ms,
            resolution_ms,
        };
        Ok(result)
    }
}
