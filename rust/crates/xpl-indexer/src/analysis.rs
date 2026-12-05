//! The analysis report of an index: what each pack extracted and which relationships it could resolve.

use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use indexmap::{IndexMap, IndexSet};
use xpl_core::util::utf16_last_index_of;
use xpl_core::{
    hash_text, AnalysisCapabilities, AnalysisCapability, AnalysisReport, AnalysisResult,
    AnalysisStatus, CapabilitySupport, Error, FileLanguage, IndexedFile, Ordered, ReferenceKind,
    Resolution, HEURISTIC_REFS_LIMIT, RELATIONSHIP_CAPABILITIES, STRUCTURE_CAPABILITIES,
};

use crate::languages::types::LanguagePack;
use crate::providers::{
    file_of_id, provider_range, source_lines, ProviderInput, ProviderOutput, ProviderRelationship,
    RelationshipResult,
};

pub static STRUCTURE_SUPPORT: LazyLock<AnalysisCapabilities> = LazyLock::new(|| {
    IndexMap::from([
        (AnalysisCapability::Symbols, CapabilitySupport::Supported),
        (
            AnalysisCapability::DeclarationRanges,
            CapabilitySupport::Supported,
        ),
        (AnalysisCapability::Nesting, CapabilitySupport::Supported),
    ])
});
pub static HEURISTIC_SUPPORT: LazyLock<AnalysisCapabilities> = LazyLock::new(|| {
    RELATIONSHIP_CAPABILITIES
        .iter()
        .map(|kind| (*kind, CapabilitySupport::Partial))
        .collect()
});
pub static PRECISE_SUPPORT: LazyLock<AnalysisCapabilities> = LazyLock::new(|| {
    RELATIONSHIP_CAPABILITIES
        .iter()
        .map(|kind| (*kind, CapabilitySupport::Supported))
        .collect()
});

/// `ExtractionOutcome.status` is one of `Supported`, `Partial` and `Failed`.
/// Serialisable for the extraction cache, which stores it with the facts of a file.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ExtractionOutcome {
    pub status: AnalysisStatus,
    pub limitations: Vec<String>,
    pub diagnostics: Option<Vec<String>>,
}

/// One entry of `extraction_reports`' `packs`: a pack and one of the languages it was used for.
#[derive(Clone, Copy)]
pub struct PackLanguage<'a> {
    pub pack: &'a dyn LanguagePack,
    pub language: FileLanguage,
}

pub fn extraction_reports(
    files: &[IndexedFile],
    packs: &[PackLanguage<'_>],
    outcomes: &HashMap<String, ExtractionOutcome>,
) -> Vec<Ordered<AnalysisReport>> {
    let paths: Vec<String> = files.iter().map(|f| f.path.clone()).collect();
    let mut reports = vec![Ordered::new(AnalysisReport {
        provider: "files".to_string(),
        capabilities: IndexMap::from([(
            AnalysisCapability::FileAnchors,
            CapabilitySupport::Supported,
        )]),
        files: paths.clone(),
        results: vec![Ordered::new(AnalysisResult {
            capabilities: vec![AnalysisCapability::FileAnchors],
            status: AnalysisStatus::Supported,
            analyzed_files: paths,
            limitations: Vec::new(),
            resolution: None,
        })],
        version: None,
        configuration: None,
        snapshot: None,
        diagnostics: None,
    })];
    for PackLanguage { pack, language } in packs {
        let scoped: Vec<String> = files
            .iter()
            .filter(|f| f.language == *language)
            .map(|f| f.path.clone())
            .collect();
        let capabilities = pack.capabilities();
        let mut results: Vec<Ordered<AnalysisResult>> = Vec::new();
        // Group identical outcomes, preserving separate capabilities without duplicating their file lists.
        for capability in STRUCTURE_CAPABILITIES
            .into_iter()
            .chain(RELATIONSHIP_CAPABILITIES)
        {
            let Some(ability) = capabilities.get(&capability) else {
                add_result(
                    &mut results,
                    capability,
                    AnalysisStatus::Unsupported,
                    Vec::new(),
                    vec!["No references are found in these files.".to_string()],
                    None,
                );
                continue;
            };
            for status in [
                AnalysisStatus::Supported,
                AnalysisStatus::Partial,
                AnalysisStatus::Failed,
            ] {
                let matching: Vec<String> = scoped
                    .iter()
                    .filter(|file| {
                        outcomes
                            .get(*file)
                            .is_some_and(|outcome| outcome.status == status)
                    })
                    .cloned()
                    .collect();
                if matching.is_empty() {
                    continue;
                }
                let relationship = RELATIONSHIP_CAPABILITIES.contains(&capability);
                let mut limitations: Vec<String> = matching
                    .iter()
                    .flat_map(|file| {
                        outcomes
                            .get(file)
                            .into_iter()
                            .flat_map(|o| o.limitations.iter())
                    })
                    .cloned()
                    .collect::<IndexSet<String>>()
                    .into_iter()
                    .collect();
                if relationship {
                    limitations.push(HEURISTIC_REFS_LIMIT.to_string());
                }
                if capability == AnalysisCapability::DeclarationRanges
                    && *ability == CapabilitySupport::Partial
                {
                    limitations.push("Some declaration ranges omit leading syntax.".to_string());
                }
                let observed = if status == AnalysisStatus::Failed {
                    AnalysisStatus::Failed
                } else if status == AnalysisStatus::Partial
                    || *ability == CapabilitySupport::Partial
                {
                    AnalysisStatus::Partial
                } else {
                    AnalysisStatus::Supported
                };
                add_result(
                    &mut results,
                    capability,
                    observed,
                    if status == AnalysisStatus::Failed {
                        Vec::new()
                    } else {
                        matching
                    },
                    limitations,
                    relationship.then_some(Resolution::Heuristic),
                );
            }
        }
        let diagnostics: Vec<String> = scoped
            .iter()
            .flat_map(|file| {
                outcomes
                    .get(file)
                    .and_then(|o| o.diagnostics.as_ref())
                    .into_iter()
                    .flatten()
            })
            .cloned()
            .collect();
        reports.push(Ordered::new(AnalysisReport {
            provider: pack.id().to_string(),
            capabilities,
            files: scoped,
            results,
            version: None,
            configuration: None,
            snapshot: None,
            diagnostics: (!diagnostics.is_empty()).then_some(diagnostics),
        }));
    }
    let text: Vec<String> = files
        .iter()
        .filter(|f| !packs.iter().any(|p| p.language == f.language))
        .map(|f| f.path.clone())
        .collect();
    if !text.is_empty() {
        reports.push(Ordered::new(AnalysisReport {
            provider: "text".to_string(),
            capabilities: IndexMap::new(),
            files: text,
            results: vec![Ordered::new(AnalysisResult {
                capabilities: STRUCTURE_CAPABILITIES
                    .into_iter()
                    .chain(RELATIONSHIP_CAPABILITIES)
                    .collect(),
                status: AnalysisStatus::Unsupported,
                analyzed_files: Vec::new(),
                limitations: vec![
                    "Only file anchors are available; named symbols and references are unavailable."
                        .to_string(),
                ],
                resolution: None,
            })],
            version: None,
            configuration: None,
            snapshot: None,
            diagnostics: None,
        }));
    }
    reports
}

fn add_result(
    results: &mut Vec<Ordered<AnalysisResult>>,
    capability: AnalysisCapability,
    status: AnalysisStatus,
    analyzed_files: Vec<String>,
    limitations: Vec<String>,
    resolution: Option<Resolution>,
) {
    let same = results.iter_mut().find(|r| {
        r.status == status
            && r.resolution == resolution
            && r.analyzed_files == analyzed_files
            && r.limitations == limitations
    });
    match same {
        Some(same) => same.capabilities.push(capability),
        None => results.push(Ordered::new(AnalysisResult {
            capabilities: vec![capability],
            status,
            analyzed_files,
            limitations,
            resolution,
        })),
    }
}

/// `resolver` in TypeScript is anything with an `id` and `capabilities`: an `IndexProvider`, or a plain pair.
pub fn relationship_report(
    id: &str,
    capabilities: &AnalysisCapabilities,
    files: Vec<String>,
    output: Option<&RelationshipResult>,
    diagnostics: Vec<String>,
) -> Ordered<AnalysisReport> {
    let diagnostics = (!diagnostics.is_empty()).then_some(diagnostics);
    let Some(output) = output else {
        return Ordered::new(AnalysisReport {
            provider: id.to_string(),
            capabilities: capabilities.clone(),
            files,
            results: vec![Ordered::new(AnalysisResult {
                capabilities: capabilities.keys().copied().collect(),
                status: AnalysisStatus::Failed,
                analyzed_files: Vec::new(),
                limitations: vec![
                    "Provider analysis failed; previous checked facts remain.".to_string()
                ],
                resolution: None,
            })],
            version: None,
            configuration: None,
            snapshot: None,
            diagnostics,
        });
    };
    let mut results: Vec<Ordered<AnalysisResult>> = Vec::new();
    let mut described: HashSet<&str> = output
        .described_files
        .iter()
        .flatten()
        .map(String::as_str)
        .collect();
    for r in &output.refs {
        described.insert(file_of_id(&r.from));
    }
    let blind = output.blind.as_ref().is_some_and(|blind| !blind.is_empty());
    for kind in RELATIONSHIP_CAPABILITIES {
        let Some(ability) = capabilities.get(&kind) else {
            add_result(
                &mut results,
                kind,
                AnalysisStatus::Unsupported,
                Vec::new(),
                vec![
                    "The precise tool does not find this kind of reference; references matched by name may remain."
                        .to_string(),
                ],
                None,
            );
            continue;
        };
        let observation = ReferenceKind::parse(kind.as_str())
            .and_then(|kind| output.coverage.as_ref()?.get(&kind));
        let analyzed_files: Vec<String> = files
            .iter()
            .filter(|f| match observation {
                Some(observation) => observation.analyzed_files.contains(f),
                None => described.contains(f.as_str()),
            })
            .cloned()
            .collect();
        let observed = observation.map(|observation| observation.status);
        let complete = observed == Some(AnalysisStatus::Supported)
            && *ability == CapabilitySupport::Supported
            && analyzed_files.len() == files.len()
            && !blind;
        let status = match observed {
            Some(status @ (AnalysisStatus::Failed | AnalysisStatus::Unsupported)) => status,
            _ if complete => AnalysisStatus::Supported,
            _ => AnalysisStatus::Partial,
        };
        let mut limitations: Vec<String> =
            observation.map_or_else(Vec::new, |observation| observation.limitations.clone());
        if status == AnalysisStatus::Partial {
            limitations.push(
                "A tool can miss a reference, so an empty result does not prove there is none."
                    .to_string(),
            );
        }
        if status != AnalysisStatus::Unsupported && analyzed_files.len() < files.len() {
            limitations.push("Files outside this analysis keep heuristic hints.".to_string());
        }
        if status != AnalysisStatus::Unsupported && blind {
            limitations.push("Some occurrences could not be linked to their targets.".to_string());
        }
        add_result(
            &mut results,
            kind,
            status,
            analyzed_files,
            limitations,
            Some(
                observation
                    .and_then(|observation| observation.resolution)
                    .unwrap_or(output.resolution),
            ),
        );
    }
    Ordered::new(AnalysisReport {
        provider: id.to_string(),
        capabilities: capabilities.clone(),
        files,
        results,
        version: None,
        configuration: None,
        snapshot: None,
        diagnostics,
    })
}

/// Converts concrete relationship adapters to the same source-backed facts as syntax extraction.
///
/// Fails where TypeScript throws: a reference whose `from` names a file that is not among `input.sources`.
pub fn relationship_output(
    input: &ProviderInput<'_>,
    id: &str,
    capabilities: &AnalysisCapabilities,
    output: &RelationshipResult,
    diagnostics: Vec<String>,
) -> Result<ProviderOutput, Error> {
    let scoped: Vec<String> = input
        .files
        .iter()
        .filter(|f| input.languages.contains(&f.language))
        .map(|f| f.path.clone())
        .collect();
    let in_scope: HashSet<&str> = scoped.iter().map(String::as_str).collect();
    let refs: Vec<_> = output
        .refs
        .iter()
        .filter(|r| in_scope.contains(file_of_id(&r.from)))
        .cloned()
        .collect();
    let mut described: IndexSet<String> = output
        .described_files
        .clone()
        .unwrap_or_else(|| scoped.clone())
        .into_iter()
        .collect();
    for r in &refs {
        described.insert(file_of_id(&r.from).to_string());
    }
    let analysis = relationship_report(
        id,
        capabilities,
        scoped,
        Some(&RelationshipResult {
            refs: refs.clone(),
            described_files: Some(described.into_iter().collect()),
            ..output.clone()
        }),
        diagnostics,
    );
    let source_hashes: IndexMap<String, String> = input
        .sources
        .iter()
        .map(|s| (s.path.clone(), hash_text(&s.text)))
        .collect();
    let lines_of = source_lines(input.sources);
    let mut relationships = Vec::with_capacity(refs.len());
    for r in &refs {
        let file = file_of_id(&r.from);
        relationships.push(ProviderRelationship {
            from: r.from.clone(),
            to: r.to.clone(),
            kind: r.kind.as_str().to_string(),
            file: file.to_string(),
            evidence: provider_range(&r.site, &lines_of.get(file)?)?,
            resolution: r.resolution,
        });
    }
    Ok(ProviderOutput {
        provider: id.to_string(),
        version: match utf16_last_index_of(&output.tool, "@") {
            Some(_) => output.tool.rsplit('@').next().unwrap_or("").to_string(),
            None => output.tool.clone(),
        },
        configuration: "tool-defaults".to_string(),
        tool: output.tool.clone(),
        source_hashes,
        declarations: Vec::new(),
        relationships,
        analysis: vec![analysis],
        blind: output.blind.clone(),
    })
}
