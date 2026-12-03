//! Port of `packages/indexer/src/resolve/heuristic.ts`. Only the types below are ported yet.

use serde_json::Value;
use xpl_core::{FileLanguage, FilePath};

use crate::languages::types::{ExportFact, ImportBinding, LanguagePack, SiteDraft, TypeFact};

// ─── Ported with the base of the indexer ────────────────────────────────────────────────────────
// `languages/types.rs` needs `ResolverFile` (`InferRefsInput.files`). Whoever ports the resolver keeps this
// type as it is and puts the module comment, `ResolverInput` and the rest of the file around it.

/// One file's facts, as the framework hands them to the resolver.
#[derive(Clone)]
pub struct ResolverFile {
    pub path: FilePath,
    pub language: FileLanguage,
    pub pack: &'static dyn LanguagePack,
    pub sites: Vec<SiteDraft>,
    pub imports: Vec<ImportBinding>,
    pub type_facts: Vec<TypeFact>,
    pub exports: Vec<ExportFact>,
    /// `FileFacts.data`: for `LanguagePack::infer_refs`, ignored by the resolver.
    pub data: Option<Value>,
}

// ─── End of the part ported with the base ───────────────────────────────────────────────────────
