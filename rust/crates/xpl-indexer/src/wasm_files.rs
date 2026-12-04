//! Port of `packages/indexer/src/wasm-files.ts`: the table of grammars.
//!
//! TypeScript loads each grammar from a `.wasm` file inside an npm package, so this file there is about
//! where those files are. The Rust port links the grammars in (one crate per grammar, pinned to the version
//! of the npm package), so nothing is located at run time. What stays:
//!
//! - [`GrammarId`], [`GRAMMAR_IDS`] and [`is_grammar_id`], unchanged;
//! - [`grammar_wasm`] and [`RUNTIME_WASM`]: the npm package and file name of each grammar. The index records
//!   the npm names and versions in its `tool` strings (`web-tree-sitter@0.27.0 tree-sitter-go@0.25.0`), and
//!   the Rust port writes the same text (PORTING.md, Decisions 15), so the names are still needed;
//! - [`package_version`]: `pkg.dependencies[name]` of `packages/indexer/package.json`;
//! - [`all_wasm_sources`], for the same reason.
//!
//! No port: `resolvePackageWasm`, `setWasmDir`, `getWasmDir`, `resolveWasmFile`. There is no file to find.
//!
//! Rust only: [`grammar_crate`] and [`RUNTIME_CRATE`], the crates that are linked in. The extraction cache
//! names them in its key (PORTING.md, Decisions 13).

use xpl_core::string_enum;

string_enum! {
    /// Grammars we ship. Every `FileLanguage` with a grammar of its own is one ("javascript" files are parsed
    /// with the "typescript" or, for JSX, the "tsx" grammar; "text" files are not parsed).
    ///
    /// The order is the key order of TypeScript's `GRAMMAR_WASM`.
    pub enum GrammarId {
        Typescript = "typescript",
        Tsx = "tsx",
        Python = "python",
        Rust = "rust",
        Ruby = "ruby",
        Go = "go",
        Java = "java",
        Php = "php",
        Yaml = "yaml",
        Json = "json",
        Toml = "toml",
    }
}

/// One `.wasm` file of the TypeScript build: the npm package that ships it and its file name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WasmSource {
    /// npm package that ships the file.
    pub pkg: &'static str,
    /// File name inside the package.
    pub file: &'static str,
}

/// TypeScript's `GRAMMAR_WASM[id]`.
pub const fn grammar_wasm(id: GrammarId) -> WasmSource {
    let (pkg, file) = match id {
        GrammarId::Typescript => ("tree-sitter-typescript", "tree-sitter-typescript.wasm"),
        GrammarId::Tsx => ("tree-sitter-typescript", "tree-sitter-tsx.wasm"),
        GrammarId::Python => ("tree-sitter-python", "tree-sitter-python.wasm"),
        GrammarId::Rust => ("tree-sitter-rust", "tree-sitter-rust.wasm"),
        GrammarId::Ruby => ("tree-sitter-ruby", "tree-sitter-ruby.wasm"),
        GrammarId::Go => ("tree-sitter-go", "tree-sitter-go.wasm"),
        GrammarId::Java => ("tree-sitter-java", "tree-sitter-java.wasm"),
        GrammarId::Php => ("tree-sitter-php", "tree-sitter-php.wasm"),
        GrammarId::Yaml => (
            "@tree-sitter-grammars/tree-sitter-yaml",
            "tree-sitter-yaml.wasm",
        ),
        GrammarId::Json => ("tree-sitter-json", "tree-sitter-json.wasm"),
        GrammarId::Toml => (
            "@tree-sitter-grammars/tree-sitter-toml",
            "tree-sitter-toml.wasm",
        ),
    };
    WasmSource { pkg, file }
}

/// The web-tree-sitter runtime itself.
pub const RUNTIME_WASM: WasmSource = WasmSource {
    pkg: "web-tree-sitter",
    file: "web-tree-sitter.wasm",
};

pub const GRAMMAR_IDS: &[GrammarId] = GrammarId::ALL;

pub fn is_grammar_id(id: &str) -> bool {
    GrammarId::parse(id).is_some()
}

/// Every wasm file a bundled TypeScript CLI ships: the runtime plus one file per grammar.
pub fn all_wasm_sources() -> Vec<WasmSource> {
    let mut sources = vec![RUNTIME_WASM];
    sources.extend(GRAMMAR_IDS.iter().map(|id| grammar_wasm(*id)));
    sources
}

/// `version` of `packages/indexer/package.json`: what TypeScript reads as `pkg.version`.
pub const INDEXER_VERSION: &str = "0.0.0";

/// `pkg.dependencies[name]` of `packages/indexer/package.json`, for the packages that reach output.
///
/// A test compares this table with `package.json`, and the grammar versions with `Cargo.lock`.
pub fn package_version(pkg: &str) -> Option<&'static str> {
    Some(match pkg {
        "@tree-sitter-grammars/tree-sitter-toml" => "0.7.0",
        "@tree-sitter-grammars/tree-sitter-yaml" => "0.7.1",
        "tree-sitter-go" => "0.25.0",
        "tree-sitter-java" => "0.23.5",
        "tree-sitter-json" => "0.24.8",
        "tree-sitter-php" => "0.24.2",
        "tree-sitter-python" => "0.25.0",
        "tree-sitter-ruby" => "0.23.1",
        "tree-sitter-rust" => "0.24.0",
        "tree-sitter-typescript" => "0.23.2",
        "web-tree-sitter" => "0.27.0",
        _ => return None,
    })
}

// ─── Rust only ──────────────────────────────────────────────────────────────────────────────────

/// A crate that is linked into the Rust build, with the version `Cargo.lock` pins.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CrateSource {
    pub name: &'static str,
    pub version: &'static str,
}

/// The tree-sitter runtime of the Rust build (where TypeScript has `web-tree-sitter`).
pub const RUNTIME_CRATE: CrateSource = CrateSource {
    name: "tree-sitter",
    version: "0.27.0",
};

/// The crate that holds the grammar `id`.
pub const fn grammar_crate(id: GrammarId) -> CrateSource {
    let (name, version) = match id {
        GrammarId::Typescript | GrammarId::Tsx => ("tree-sitter-typescript", "0.23.2"),
        GrammarId::Python => ("tree-sitter-python", "0.25.0"),
        GrammarId::Rust => ("tree-sitter-rust", "0.24.0"),
        GrammarId::Ruby => ("tree-sitter-ruby", "0.23.1"),
        GrammarId::Go => ("tree-sitter-go", "0.25.0"),
        GrammarId::Java => ("tree-sitter-java", "0.23.5"),
        GrammarId::Php => ("tree-sitter-php", "0.24.2"),
        GrammarId::Yaml => ("tree-sitter-yaml", "0.7.1"),
        GrammarId::Json => ("tree-sitter-json", "0.24.8"),
        GrammarId::Toml => ("tree-sitter-toml-ng", "0.7.0"),
    };
    CrateSource { name, version }
}
