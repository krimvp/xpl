//! Port of `packages/core/src/analysis.ts`.
//!
//! What the analysis covered, in words: for a change guide (`change_omissions`), for an author
//! (`describe_analysis`) and for a reader (`reader_coverage`).

use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use indexmap::{IndexMap, IndexSet};
use regex::Regex;

use crate::constants::EXCLUSION_REASONS;
use crate::languages::code_language_name;
use crate::schema::{
    AnalysisCapability, AnalysisResult, AnalysisStatus, ChangeRecord, ChangeStatus,
    ExclusionReason, FileLanguage, FilePath, LanguageRefs, Resolution, SymbolIndex,
};
use crate::util::{cmp, utf16_slice};

pub const RELATIONSHIP_CAPABILITIES: [AnalysisCapability; 7] = [
    AnalysisCapability::Call,
    AnalysisCapability::Import,
    AnalysisCapability::Extends,
    AnalysisCapability::Implements,
    AnalysisCapability::TypeRef,
    AnalysisCapability::Read,
    AnalysisCapability::Write,
];
/// The limit the heuristic resolver reports on every relationship; a language tool's references lift it.
pub const HEURISTIC_REFS_LIMIT: &str = "References matched by name are hints; some can be missing.";
pub const STRUCTURE_CAPABILITIES: [AnalysisCapability; 3] = [
    AnalysisCapability::Symbols,
    AnalysisCapability::DeclarationRanges,
    AnalysisCapability::Nesting,
];

fn label(capability: AnalysisCapability) -> &'static str {
    match capability {
        AnalysisCapability::FileAnchors => "file anchors",
        AnalysisCapability::Symbols => "named symbols",
        AnalysisCapability::DeclarationRanges => "full declaration ranges",
        AnalysisCapability::Nesting => "nesting",
        AnalysisCapability::Call => "calls",
        AnalysisCapability::Import => "imports",
        AnalysisCapability::Extends => "inheritance",
        AnalysisCapability::Implements => "implementations",
        AnalysisCapability::TypeRef => "type references",
        AnalysisCapability::Read => "reads",
        AnalysisCapability::Write => "writes",
        AnalysisCapability::Request => "web requests",
    }
}

fn labels(capabilities: &[AnalysisCapability]) -> String {
    capabilities
        .iter()
        .map(|capability| label(*capability))
        .collect::<Vec<&str>>()
        .join(", ")
}

/// One line of what a change guide did not check, and the changed files it is about (none for a tool's report).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChangeOmission {
    pub text: String,
    pub files: Vec<FilePath>,
}

/// Why files were left out, as the middle of "N files ... were not analyzed." ("1 MB": `MAX_FILE_BYTES` of the
/// indexer.) `None` is TypeScript's "unknown": the file is missing from the index for no recorded reason.
fn excluded_files(reason: Option<ExclusionReason>) -> &'static str {
    match reason {
        Some(ExclusionReason::Oversized) => "over the 1 MB size limit",
        Some(ExclusionReason::Generated) => "made by xpl itself (guides, patches, exported pages)",
        Some(ExclusionReason::Lockfile) => "listing pinned dependency versions (lockfiles)",
        Some(ExclusionReason::Binary) => "in a binary format, not text",
        Some(ExclusionReason::Dependency) => "of installed dependencies",
        Some(ExclusionReason::NonFile) => "stored as links or submodules, not plain files",
        Some(ExclusionReason::Unreadable) => "that xpl could not read",
        None => "missing from the index",
    }
}

/// Why the index has no analysis of a changed file, in a few words ("no diff: over the 1 MB size limit"): its
/// `excluded` reason, else "not in the index". Takes `ChangedFile.excluded`.
pub fn not_analyzed_reason(excluded: Option<ExclusionReason>) -> &'static str {
    match excluded {
        Some(ExclusionReason::Oversized) => "over the 1 MB size limit",
        Some(ExclusionReason::Generated) => "made by xpl itself",
        Some(ExclusionReason::Lockfile) => "a lockfile",
        Some(ExclusionReason::Binary) => "not a text file",
        Some(ExclusionReason::Dependency) => "an installed dependency",
        Some(ExclusionReason::NonFile) => "not a plain file",
        Some(ExclusionReason::Unreadable) => "xpl could not read it",
        None => "not in the index",
    }
}

fn file_count(n: usize) -> String {
    format!("{n} {}", if n == 1 { "file" } else { "files" })
}

fn were(n: usize) -> &'static str {
    if n == 1 {
        "was"
    } else {
        "were"
    }
}

static COMMIT_ID_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[0-9a-fA-F]{7,}$").expect("a valid pattern"));

/// `changeMatchesIndex` of `change.ts`, which is not ported yet. The port of `change.ts` should export its own and
/// this copy should go.
fn change_matches_index(change: &ChangeRecord, index_commit: &str) -> bool {
    if change.worktree.is_some() {
        return change.head == index_commit;
    }
    !COMMIT_ID_RE.is_match(index_commit) || change.head.starts_with(index_commit)
}

/// What a change guide did not check, from the change record and the loaded index's recorded coverage, for a
/// reader: one line per reason the index left changed files out (`ChangedFile.excluded`), with those files; one
/// for the removed files (the index holds the head only); one per partial, unsupported or failed report of a
/// tool. Every changed file the index lacks is in exactly one line's `files`.
pub fn change_omissions(change: &ChangeRecord, index: &SymbolIndex) -> Vec<ChangeOmission> {
    let head_paths: HashSet<&str> = change
        .files
        .iter()
        .filter(|file| file.status != ChangeStatus::Deleted)
        .map(|file| file.path.as_str())
        .collect();
    let indexed: HashSet<&str> = index.files.iter().map(|file| file.path.as_str()).collect();
    let mut omissions: Vec<ChangeOmission> = Vec::new();
    if !change_matches_index(change, &index.commit) {
        let text = if change.worktree.is_some() {
            format!(
                "The index is {}, not the working tree the change was recorded at ({}): what it says about the changed code may be out of date.",
                index.commit, change.head
            )
        } else {
            format!(
                "The index is of commit {}, not of the change's last commit {}: what it says about the changed code may be out of date.",
                utf16_slice(&index.commit, 0, 7),
                utf16_slice(&change.head, 0, 7)
            )
        };
        omissions.push(ChangeOmission {
            text,
            files: Vec::new(),
        });
    }
    let mut left: HashMap<Option<ExclusionReason>, Vec<FilePath>> = HashMap::new();
    let mut removed: Vec<FilePath> = Vec::new();
    for file in &change.files {
        if file.status == ChangeStatus::Deleted {
            removed.push(file.path.clone());
        } else if !indexed.contains(file.path.as_str()) {
            left.entry(file.excluded)
                .or_default()
                .push(file.path.clone());
        }
    }
    // the reason with the most files first (a stable sort: ties in `EXCLUSION_REASONS` order)
    let mut reasons: Vec<(Option<ExclusionReason>, Vec<FilePath>)> = EXCLUSION_REASONS
        .iter()
        .map(|reason| Some(*reason))
        .chain([None])
        .filter_map(|reason| left.remove(&reason).map(|paths| (reason, paths)))
        .collect();
    reasons.sort_by_key(|(_, paths)| Reverse(paths.len()));
    for (reason, paths) in reasons {
        omissions.push(ChangeOmission {
            text: format!(
                "{} {} {} not analyzed.",
                file_count(paths.len()),
                excluded_files(reason),
                were(paths.len())
            ),
            files: paths,
        });
    }
    if !removed.is_empty() {
        omissions.push(ChangeOmission {
            text: format!(
                "{} removed {} {} not analyzed: the index holds the code after the change only.",
                removed.len(),
                if removed.len() == 1 { "file" } else { "files" },
                were(removed.len())
            ),
            files: removed,
        });
    }
    let language_of = language_of(index);
    for report in index.analysis.iter().flatten() {
        let changed: Vec<&FilePath> = report
            .files
            .iter()
            .filter(|path| head_paths.contains(path.as_str()))
            .collect();
        if changed.is_empty() {
            continue;
        }
        // a language tool checked the references of these files: the name matcher's partial result is not the limit
        let precise = changed.iter().all(|path| {
            language_of
                .get(path.as_str())
                .and_then(|language| index.languages.get(language.as_str()))
                .is_some_and(|info| info.refs == LanguageRefs::Precise)
        });
        for result in &report.results {
            if result.status == AnalysisStatus::Supported {
                continue;
            }
            if precise
                && result
                    .limitations
                    .iter()
                    .any(|limit| limit == HEURISTIC_REFS_LIMIT)
            {
                continue;
            }
            let analyzed = changed
                .iter()
                .filter(|path| result.analyzed_files.contains(path))
                .count();
            let detail = match result.limitations.first() {
                Some(limit) if !limit.is_empty() => format!(" Reported limit: {limit}"),
                _ => String::new(),
            };
            omissions.push(ChangeOmission {
                text: format!(
                    "{} report: {} {}; {analyzed} of {} changed paths in its scope analyzed.{detail}",
                    report.provider,
                    labels(&result.capabilities),
                    result.status,
                    changed.len()
                ),
                files: Vec::new(),
            });
        }
    }
    omissions
}

/// The language of each indexed file (the last entry of a path that is listed twice, as a JavaScript `Map`).
fn language_of(index: &SymbolIndex) -> HashMap<&str, FileLanguage> {
    index
        .files
        .iter()
        .map(|file| (file.path.as_str(), file.language))
        .collect()
}

/// What `describe_analysis` returns.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AnalysisDescription {
    pub summary: String,
    pub details: Vec<String>,
}

/// Describes the original analysis run, even when a bundle has pruned symbols and references.
pub fn describe_analysis(index: &SymbolIndex) -> AnalysisDescription {
    let Some(analysis) = &index.analysis else {
        return AnalysisDescription {
            summary: "Analysis coverage unknown (legacy index).".to_string(),
            details: vec![
                "File anchors are available for indexed files. What the analysis covered was not recorded, so an empty result does not prove there is none."
                    .to_string(),
            ],
        };
    };
    let issues: Vec<&AnalysisResult> = analysis
        .iter()
        .flat_map(|report| report.results.iter())
        .map(|result| &result.value)
        .filter(|result| result.status != AnalysisStatus::Supported)
        .collect();
    let failed = issues
        .iter()
        .filter(|result| result.status == AnalysisStatus::Failed)
        .count();
    let summary = format!(
        "Analysis coverage: {} files; {}{}",
        index.files.len(),
        if failed > 0 {
            "some analysis failed; "
        } else {
            ""
        },
        if issues.is_empty() {
            "reported analysis succeeded."
        } else {
            "some analysis is limited or unavailable."
        }
    );
    let language_of = language_of(index);
    let mut details: Vec<String> = Vec::new();
    for report in analysis {
        let distinct: IndexSet<&str> = report
            .files
            .iter()
            .filter_map(|file| language_of.get(file.as_str()))
            .map(|language| language.as_str())
            .collect();
        let mut languages: Vec<&str> = distinct.into_iter().collect();
        languages.sort_by(|a, b| cmp(a, b));
        let languages = languages.join("/");
        for result in &report.results {
            details.push(format!(
                "{} ({}): {} {} ({}/{} files analyzed).{}",
                if languages.is_empty() {
                    "files"
                } else {
                    languages.as_str()
                },
                report.provider,
                labels(&result.capabilities),
                result.status,
                result.analyzed_files.len(),
                report.files.len(),
                if result.limitations.is_empty() {
                    String::new()
                } else {
                    format!(" {}", result.limitations.join(" "))
                }
            ));
        }
    }
    AnalysisDescription { summary, details }
}

/// The diagrams' words for each kind of relationship (the capabilities of `RELATIONSHIP_CAPABILITIES`).
fn arrow_word(capability: AnalysisCapability) -> &'static str {
    match capability {
        AnalysisCapability::Call => "calls",
        AnalysisCapability::Import => "imports",
        AnalysisCapability::Extends => "inherits",
        AnalysisCapability::Implements => "implements",
        AnalysisCapability::TypeRef => "type uses",
        AnalysisCapability::Read => "reads",
        AnalysisCapability::Write => "writes",
        // not a relationship of `RELATIONSHIP_CAPABILITIES`: never asked for
        _ => "",
    }
}

fn data_name(language: FileLanguage) -> Option<&'static str> {
    match language {
        FileLanguage::Json => Some("JSON"),
        FileLanguage::Yaml => Some("YAML"),
        FileLanguage::Toml => Some("TOML"),
        _ => None,
    }
}

fn word_list(words: &[&str], last: &str) -> String {
    match words {
        [] => String::new(),
        [only] => only.to_string(),
        [head @ .., tail] => format!("{} {last} {tail}", head.join(", ")),
    }
}

/// What `reader_coverage` returns.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReaderCoverage {
    pub summary: String,
    pub lines: Vec<String>,
}

#[derive(Clone, Copy, PartialEq)]
enum Best {
    Precise,
    Full,
    Some,
}

#[derive(Clone, Copy)]
struct Coverage {
    full: usize,
    precise: usize,
    some: usize,
    failed: bool,
}

/// What xpl could read, for readers: a summary and one plain line per language, in the diagrams' words
/// ("names", "arrows", "matched by name"). `describe_analysis` keeps the analyzer's own report for authors.
pub fn reader_coverage(index: &SymbolIndex) -> ReaderCoverage {
    let Some(analysis) = &index.analysis else {
        return ReaderCoverage {
            summary: "What xpl could read was not recorded (an older index).".to_string(),
            lines: Vec::new(),
        };
    };
    struct Scoped<'a> {
        result: &'a AnalysisResult,
        scope: HashSet<&'a str>,
        analyzed: HashSet<&'a str>,
    }
    let results: Vec<Scoped<'_>> = analysis
        .iter()
        .flat_map(|report| {
            report.results.iter().map(|result| Scoped {
                result: &result.value,
                scope: report.files.iter().map(String::as_str).collect(),
                analyzed: result.analyzed_files.iter().map(String::as_str).collect(),
            })
        })
        .collect();
    let mut groups: IndexMap<&'static str, Vec<&str>> = IndexMap::new();
    let mut data: Vec<&str> = Vec::new();
    let mut data_names: IndexSet<&'static str> = IndexSet::new();
    let mut text: Vec<&str> = Vec::new();
    for file in &index.files {
        if let Some(name) = code_language_name(file.language) {
            groups.entry(name).or_default().push(&file.path);
        } else if let Some(name) = data_name(file.language) {
            data.push(&file.path);
            data_names.insert(name);
        } else {
            text.push(&file.path);
        }
    }
    // For each file, the best way the analysis covered `capability` there.
    let coverage = |files: &[&str], capability: AnalysisCapability| -> Coverage {
        let mut found = Coverage {
            full: 0,
            precise: 0,
            some: 0,
            failed: false,
        };
        let covering: Vec<&Scoped<'_>> = results
            .iter()
            .filter(|scoped| scoped.result.capabilities.contains(&capability))
            .collect();
        for file in files {
            let mut best: Option<Best> = None;
            for scoped in &covering {
                let result = scoped.result;
                if !scoped.scope.contains(file) {
                    continue;
                }
                if result.status == AnalysisStatus::Failed {
                    found.failed = true;
                }
                if !scoped.analyzed.contains(file) || result.status == AnalysisStatus::Failed {
                    continue;
                }
                if result.status == AnalysisStatus::Unsupported {
                    continue;
                }
                let supported = result.status == AnalysisStatus::Supported;
                let here = if result.resolution == Some(Resolution::Precise) && supported {
                    Best::Precise
                } else if supported && result.resolution != Some(Resolution::Heuristic) {
                    Best::Full
                } else {
                    Best::Some
                };
                if here == Best::Precise
                    || best.is_none()
                    || (here == Best::Full && best == Some(Best::Some))
                {
                    best = Some(here);
                }
            }
            if best == Some(Best::Precise) {
                found.precise += 1;
            }
            if matches!(best, Some(Best::Full | Best::Precise)) {
                found.full += 1;
            }
            if best.is_some() {
                found.some += 1;
            }
        }
        found
    };
    let mut limited = false;
    let mut failed_any = false;
    let mut by_name = false;
    let mut lines: Vec<String> = Vec::new();
    let mut sorted: Vec<(&str, &Vec<&str>)> =
        groups.iter().map(|(name, files)| (*name, files)).collect();
    sorted.sort_by(|a, b| cmp(a.0, b.0));
    for (name, files) in sorted {
        let mut parts: Vec<String> = Vec::new();
        let names: Vec<Coverage> = STRUCTURE_CAPABILITIES
            .iter()
            .map(|capability| coverage(files, *capability))
            .collect();
        if names.iter().all(|c| c.full == files.len()) {
            parts.push("names in full".to_string());
        } else {
            parts.push(
                if names.iter().any(|c| c.some > 0) {
                    "names in part"
                } else {
                    "no names"
                }
                .to_string(),
            );
            limited = true;
        }
        let arrows: Vec<(AnalysisCapability, Coverage)> = RELATIONSHIP_CAPABILITIES
            .iter()
            .map(|capability| (*capability, coverage(files, *capability)))
            .collect();
        let found: Vec<&(AnalysisCapability, Coverage)> =
            arrows.iter().filter(|(_, c)| c.some > 0).collect();
        let missing: Vec<&str> = arrows
            .iter()
            .filter(|(_, c)| c.some == 0)
            .map(|(capability, _)| arrow_word(*capability))
            .collect();
        let precise = arrows.iter().map(|(_, c)| c.precise).min().unwrap_or(0);
        let by_tool = !found.is_empty() && found.iter().all(|(_, c)| c.precise == files.len());
        let how = if by_tool {
            "checked by a language tool".to_string()
        } else if precise > 0 {
            format!(
                "checked by a language tool in {}, matched by name in the rest, so some can be missing",
                file_count(precise)
            )
        } else {
            "matched by name, so some can be missing".to_string()
        };
        if !found.is_empty() && !how.starts_with("checked by a language tool") {
            by_name = true;
        }
        if precise > 0 && found.iter().any(|(_, c)| c.precise < files.len()) {
            by_name = true;
        }
        if found.is_empty() {
            parts.push("no arrows".to_string());
        } else if missing.is_empty() {
            parts.push(format!("arrows {how}"));
        } else {
            let words: Vec<&str> = found
                .iter()
                .map(|(capability, _)| arrow_word(*capability))
                .collect();
            parts.push(format!("{} {how}", word_list(&words, "and")));
        }
        if !missing.is_empty() {
            limited = true;
            if !found.is_empty() {
                parts.push(format!("no {}", word_list(&missing, "or")));
            }
        }
        if names.iter().any(|c| c.failed) || arrows.iter().any(|(_, c)| c.failed) {
            failed_any = true;
            parts.push("the analysis failed in part".to_string());
        }
        lines.push(format!(
            "{name} ({}): {}.",
            file_count(files.len()),
            parts.join("; ")
        ));
    }
    if !data.is_empty() {
        let mut names: Vec<&str> = data_names.into_iter().collect();
        names.sort_by(|a, b| cmp(a, b));
        lines.push(format!(
            "{} ({}): keys only; no arrows.",
            names.join(", "),
            file_count(data.len())
        ));
    }
    if !text.is_empty() {
        lines.push(format!(
            "Text ({}): the whole file only.",
            file_count(text.len())
        ));
    }
    let summary = format!(
        "What xpl could read: {}.{}",
        file_count(index.files.len()),
        if failed_any {
            " The analysis failed in part."
        } else if limited {
            " Some languages only in part."
        } else if by_name {
            " Some arrows are matched by name and can be missing."
        } else {
            ""
        }
    );
    ReaderCoverage { summary, lines }
}
