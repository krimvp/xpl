//! Port of `packages/indexer/src/languages/index.ts`.
//!
//! Registry of language packs. One pack per language family; `pack_for(language)` maps an
//! `IndexedFile.language` to its pack (`None` for "text"), `pack_for_file(path, language)` also finds the pack
//! of a `text` file by its extension (`LanguagePack::extensions`, for a format that has no language of its own;
//! none does now). Other text files are indexed without symbols.
//!
//! The registry is complete: it lists the `pub static` of every pack module. A module whose pack is not ported
//! yet holds a [`NotPorted`] value under the final name. To port a pack, replace that one static in the pack's
//! own module (`pub static GO_PACK: GoPack = GoPack;`); nothing here changes.

use std::collections::HashMap;
use std::sync::LazyLock;

use xpl_core::{AnalysisCapabilities, Error, FileLanguage, FilePath};

pub mod go;
pub mod java;
pub mod json;
pub mod keys;
pub mod python;
pub mod toml;
pub mod ts_modules;
pub mod ts_scope;
pub mod types;
pub mod typescript;
pub mod yaml;

pub use go::GO_PACK;
pub use java::JAVA_PACK;
pub use json::JSON_PACK;
pub use python::PYTHON_PACK;
pub use toml::TOML_PACK;
pub use types::{
    ClassifiedSite, ExportFact, FileContext, FileFacts, ImportBinding, LanguagePack, RepoView,
    SiteDraft, SiteKind, Span, SymbolDraft, TypeFact,
};
pub use typescript::TYPESCRIPT_PACK;
pub use yaml::YAML_PACK;

use crate::wasm_files::GrammarId;
use types::{ConfigurationReader, PackRefs, PackageScope};

/// All registered packs.
pub static LANGUAGE_PACKS: [&dyn LanguagePack; 7] = [
    &TYPESCRIPT_PACK,
    &PYTHON_PACK,
    &GO_PACK,
    &JAVA_PACK,
    &YAML_PACK,
    &JSON_PACK,
    &TOML_PACK,
];

/// All registered packs: TypeScript's `languagePacks`.
pub fn language_packs() -> &'static [&'static dyn LanguagePack] {
    &LANGUAGE_PACKS
}

static BY_LANGUAGE: LazyLock<HashMap<FileLanguage, &'static dyn LanguagePack>> =
    LazyLock::new(|| {
        let mut map = HashMap::new();
        for pack in LANGUAGE_PACKS {
            for language in pack.languages() {
                map.insert(*language, pack);
            }
        }
        map
    });

static BY_EXTENSION: LazyLock<HashMap<&'static str, &'static dyn LanguagePack>> =
    LazyLock::new(|| {
        let mut map = HashMap::new();
        for pack in LANGUAGE_PACKS {
            for extension in pack.extensions() {
                map.insert(*extension, pack);
            }
        }
        map
    });

/// The pack that handles files of `language`, if any.
pub fn pack_for(language: FileLanguage) -> Option<&'static dyn LanguagePack> {
    BY_LANGUAGE.get(&language).copied()
}

/// The pack that handles the file at `path` whose `IndexedFile.language` is `language`: `pack_for(language)`,
/// or for a `text` file the pack that claims its extension.
pub fn pack_for_file(path: &str, language: FileLanguage) -> Option<&'static dyn LanguagePack> {
    let pack = pack_for(language);
    if pack.is_some() || language != FileLanguage::Text {
        return pack;
    }
    let base = path.rsplit('/').next().unwrap_or(path);
    let dot = base.rfind('.')?;
    BY_EXTENSION
        .get(base[dot..].to_lowercase().as_str())
        .copied()
}

/// Rust only: what a pack module holds until its pack is ported. It handles no language, so the files of
/// that language are indexed without symbols, as `text` files are.
#[derive(Debug)]
pub struct NotPorted(pub &'static str);

impl ConfigurationReader for NotPorted {}

impl LanguagePack for NotPorted {
    fn capabilities(&self) -> AnalysisCapabilities {
        AnalysisCapabilities::new()
    }
    fn id(&self) -> &'static str {
        self.0
    }
    fn languages(&self) -> &'static [FileLanguage] {
        &[]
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
    fn extract(&self, _ctx: &FileContext<'_>) -> Result<FileFacts, Error> {
        Err(Error::new(format!("the {} pack is not ported yet", self.0)))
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
}
