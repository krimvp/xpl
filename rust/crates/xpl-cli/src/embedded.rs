//! What the build puts inside the binary: the files `packages/cli/build.ts` copies into `dist/` for the
//! TypeScript CLI (Rust only; PORTING.md, "What the binary carries"). `build.rs` collects them.
//!
//! | TypeScript (`dist/`)            | here                                                        |
//! | ------------------------------- | ----------------------------------------------------------- |
//! | `pkg.version`                   | [`VERSION`]                                                 |
//! | `viewer.html`                   | [`viewer_html`]                                             |
//! | `skill/code-explainer/**`       | [`skill_files`]                                             |
//! | `integrity.json`                | [`files`]: path and SHA-256 of each file, taken at build    |
//! | `xpl.mjs`, `package.json`       | the executable itself (`std::env::current_exe()`)           |
//! | `wasm/*.wasm`, `wasm/*-tags.scm`| linked and embedded by `xpl-indexer`                        |

/// `pkg.version`: the version in `packages/cli/package.json` when the binary was built.
pub const VERSION: &str = env!("XPL_VERSION");

/// One file of the artifact, with the path `integrity.json` gives it (`viewer.html`,
/// `skill/code-explainer/SKILL.md`).
#[derive(Debug)]
pub struct EmbeddedFile {
    pub path: &'static str,
    /// SHA-256 of `bytes`, in hex, computed by the build.
    pub sha256: &'static str,
    pub bytes: &'static [u8],
}

include!(concat!(env!("OUT_DIR"), "/embedded_files.rs"));

/// Every embedded file, sorted by path: the inventory `xpl doctor` checks and `xpl skill install` copies from.
pub fn files() -> &'static [EmbeddedFile] {
    FILES
}

/// The files of the product skill, with their paths inside the skill folder (`SKILL.md`, `bin/xpl`).
pub fn skill_files() -> impl Iterator<Item = (&'static str, &'static EmbeddedFile)> {
    FILES.iter().filter_map(|file| {
        file.path
            .strip_prefix("skill/code-explainer/")
            .map(|inside| (inside, file))
    })
}

/// The viewer page, or `None` in a build made without it (a debug build on a clone where the viewer was
/// never built, or `XPL_BUILD_WITHOUT_VIEWER=1`).
pub fn viewer_html() -> Option<&'static str> {
    FILES
        .iter()
        .find(|file| file.path == "viewer.html")
        .and_then(|file| std::str::from_utf8(file.bytes).ok())
}
