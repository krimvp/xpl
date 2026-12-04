//! Port of `packages/indexer/src/snapshot.ts`. Not ported yet.

// ─── Signature only, body comes with build.rs ───────────────────────────────────────────────────
// `IndexInputs` and `capture_index_inputs` as snapshot.ts declares them, for the code that calls them before
// the index build is ported (the CLI's repo.rs asks for the fingerprint of a watched tree). The function
// returns an error that says so. Whoever ports snapshot.ts keeps the types and writes the body.

use std::sync::Arc;

use indexmap::IndexMap;
use xpl_core::{string_enum, Error};

use crate::files::GitOptions;
use crate::providers::{IndexProvider, ProviderSource};

string_enum! {
    /// `"off" | "auto" | "require"`: which semantic providers a build runs (`--precise`).
    pub enum PreciseMode {
        Off = "off",
        Auto = "auto",
        Require = "require",
    }
}

/// Source and local configuration captured for a watched build. Recheck revision before publishing.
#[derive(Clone, Debug)]
pub struct IndexInputs {
    pub root: String,
    /// Captured clean HEAD label; absent means derive the id from captured files, never live staging.
    pub clean_head: Option<String>,
    pub sources: Vec<ProviderSource>,
    /// Includes ignored local configuration; missing paths read as `None`.
    pub texts: IndexMap<String, String>,
    /// Content/discovery/HEAD identity: touching a file alone does not start a build.
    pub fingerprint: String,
    /// Includes ctime/mtime/inode, so a changed-and-restored input supersedes a running build.
    pub revision: String,
}

/// The options of `captureIndexInputs`.
#[derive(Clone, Default)]
pub struct CaptureOptions<'a> {
    pub root: &'a str,
    pub git_options: Option<&'a GitOptions>,
    /// Supplied provider artifact and manifest paths, including ignored or external files.
    pub input_paths: &'a [String],
    /// Match the subsequent build's selection, but run only pure configuration readers.
    pub precise: Option<PreciseMode>,
    /// `None`: the registered providers.
    pub providers: Option<&'a [Arc<dyn IndexProvider>]>,
}

/// Signature only: the body comes with build.rs.
pub fn capture_index_inputs(_options: &CaptureOptions<'_>) -> Result<IndexInputs, Error> {
    Err(Error::new(
        "capturing the inputs of a watched index is not ported to Rust yet (it comes with the index build)",
    ))
}

// ─── End of the signatures ──────────────────────────────────────────────────────────────────────
