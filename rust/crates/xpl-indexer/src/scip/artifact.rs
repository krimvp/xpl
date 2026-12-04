//! Port of `packages/indexer/src/scip/artifact.ts`. Not ported yet.

// ─── Signature only, body comes with the SCIP port ──────────────────────────────────────────────
// `ScipArtifactOptions` and `scip_artifact_provider` as artifact.ts declares them, for the code that calls
// them before SCIP is ported (the CLI's index_options.rs). The function returns an error that says so.
// Whoever ports artifact.ts keeps the signature and writes the body.

use std::sync::Arc;

use serde_json::Value;
use xpl_core::{Error, FileLanguage};

use crate::providers::IndexProvider;

/// The options of `scipArtifactProvider`.
#[derive(Clone, Debug, Default)]
pub struct ScipArtifactOptions {
    pub artifact: Vec<u8>,
    /// JSON from disk is validated before any facts are imported.
    pub manifest: Option<Value>,
    /// Closed xpl language values; an unknown source extension is text. `None`: `FILE_LANGUAGES`.
    pub languages: Option<Vec<FileLanguage>>,
}

/// Independent provider. Existing SCIP tool adapters still upgrade syntax-extracted references.
///
/// Signature only: the body comes with the SCIP port. An `Err` is what TypeScript throws while it reads the
/// artifact and its manifest.
pub fn scip_artifact_provider(
    _options: ScipArtifactOptions,
) -> Result<Arc<dyn IndexProvider>, Error> {
    Err(Error::new(
        "reading a SCIP artifact is not ported to Rust yet",
    ))
}

// ─── End of the signatures ──────────────────────────────────────────────────────────────────────
