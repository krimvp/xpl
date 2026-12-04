//! Port of `packages/indexer/src/languages/types.ts`: the language-pack interface (ARCHITECTURE.md §3).
//!
//! A pack turns one parsed file into plain facts. It never assigns symbol ids, `~2` duplicate suffixes,
//! hashes or parents, and it never resolves anything: the framework (src/build.rs, src/symbols.rs) does
//! that, and the language-agnostic heuristic resolver (src/resolve/heuristic.rs) consumes the facts of all
//! files to produce `Reference`s. Every top-level symbol counts as exported (importable by its path).
//!
//! Conventions every pack follows:
//!
//! - All positions are `Span`s: 1-based, inclusive lines AND columns, columns counted in UTF-16 code units
//!   (JS string indices). Build them with `node_span` / `span_between` from `crate::ast`; they turn
//!   tree-sitter's 0-based, end-exclusive points into this convention.
//! - Paths (`SymbolDraft.path`, `TypeFact.scope_path`, ...) are dot-separated and *pre-dedup*: the pack never
//!   appends `~2`. If two drafts have the same path the framework numbers them in source order, and the
//!   resolver strips `~N` again before comparing against pack-space paths.
//! - A pack cannot keep nodes in its output: a `Node` borrows the tree, which is dropped right after
//!   `extract`.
//! - The receiver of a member access is normalised to `"this"` (TS `this`; Python `self`/`cls`; Go receiver
//!   variable names) so the resolver has one rule for it. TS `super` stays `"super"` (base-class members).
//!
//! Qualifier segments (`SiteDraft.qualifier`, `TypeFact.init_call.qualifier`) describe the receiver
//! expression of a member access or call, left to right:
//!
//! ```text
//!   this.pool.lease()        -> qualifier ["this", "pool"], name "lease"
//!   worker.run(job)          -> qualifier ["worker"],       name "run"
//!   Queue.create()           -> qualifier ["Queue"],        name "create"
//!   a.b().c()                -> qualifier ["a", "b()"],     name "c"     (`x()` = result of calling x)
//!   new Foo().bar()          -> qualifier ["Foo()"],        name "bar"   (calling a class = an instance)
//!   (x as Foo).bar()         -> qualifier [":Foo"],         name "bar"   (":T" = a value of declared type T)
//! ```
//!
//! A pack that cannot express a receiver (`arr[0].run()`) should not emit the site at all.
//!
//! How the Rust shapes differ from the TypeScript ones (PORTING.md, Decisions 10):
//!
//! - An optional field is an `Option`; an optional `true` flag (`anchorOnly`, `local`, `implicit`,
//!   `typeOnly`, `bare`) is a `bool` that is `false` when TypeScript leaves the key out; an optional list
//!   (`exports`, `warnings`) is a `Vec` that is empty when TypeScript leaves the key out.
//! - Every fact type reads and writes the JSON TypeScript's value would give with `JSON.stringify`, apart
//!   from key order: a test can compare `extract` with what TypeScript returned, and the extraction cache
//!   stores the facts as they are.
//! - An optional method of the TypeScript interface is a trait method with a default that does what a
//!   missing method does.
//! - A `WeakMap<RepoView, X>` or `WeakMap<Tree, X>` of a pack becomes `repo.cache()` or `tree.cache()`, a
//!   [`PackCache`].

use std::any::{Any, TypeId};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use indexmap::IndexSet;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use xpl_core::{
    string_enum, AnalysisCapabilities, Error, FileLanguage, FilePath, Range, ReferenceKind,
    SymbolId, SymbolKind, SymbolPath,
};

use crate::parse::MAX_TREE_DEPTH;
use crate::resolve::heuristic::ResolverFile;
use crate::symbols::{SymbolEntry, SymbolLookup};
use crate::syntax::{Node, SyntaxTree};
use crate::wasm_files::GrammarId;

/// 1-based, inclusive lines and columns (UTF-16 code units): a `Range` whose columns are always present.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Span {
    pub start_line: i64,
    pub start_col: i64,
    pub end_line: i64,
    pub end_col: i64,
}

impl Span {
    pub const fn new(start_line: i64, start_col: i64, end_line: i64, end_col: i64) -> Span {
        Span {
            start_line,
            start_col,
            end_line,
            end_col,
        }
    }

    /// The same span as a `Range` with columns: what a `Reference.site` holds.
    pub fn range(self) -> Range {
        Range {
            start_line: self.start_line,
            start_col: Some(self.start_col),
            end_line: self.end_line,
            end_col: Some(self.end_col),
        }
    }
}

impl From<Span> for Range {
    fn from(span: Span) -> Range {
        span.range()
    }
}

/// A parsed file, as handed to `LanguagePack::extract` / `classify_site`. The tree is only valid during the call.
#[derive(Clone, Copy, Debug)]
pub struct FileContext<'a> {
    /// Repo-root-relative POSIX path.
    pub file: &'a str,
    pub language: FileLanguage,
    /// Full text, exactly as read from disk (may contain `\r\n` and a BOM).
    pub source: &'a str,
    /// `split_lines(source)`: line `n` (1-based) is `lines[n - 1]`.
    pub lines: &'a [&'a str],
    pub tree: &'a SyntaxTree<'a>,
}

/// Read-only view of the indexed repository, for `resolve_module` (and anything else a pack needs to look at
/// across files, e.g. `go.mod` or `pyproject.toml`).
pub trait RepoView {
    /// Absolute path of the indexed root.
    fn root(&self) -> &str;
    /// Every indexed file path (repo-root-relative POSIX), in the order the view was given them.
    fn files(&self) -> &IndexSet<FilePath>;
    /// Indexed files that live directly in `dir` (`""` = the root), sorted.
    fn files_in_dir(&self, dir: &str) -> &[FilePath];
    /// Text under the root, indexed or not (cached); `None` when missing or unreadable.
    /// A supplied reader may also cover ancestor configuration paths relative to root.
    fn read_text(&self, path: &str) -> Option<Rc<str>>;
    /// Rust only. What a pack worked out once for this repository: where TypeScript has a
    /// `WeakMap<RepoView, X>`, a pack calls `repo.cache().get_or_init::<X>(..)`.
    fn cache(&self) -> &PackCache;
}

/// Rust only: one value per type, kept as long as its owner (a `RepoView` or a `SyntaxTree`) lives.
///
/// Give each cache a type of its own (`struct GoModules { .. }`): the type is the key.
///
/// ```ignore
/// struct SourceRoots(Vec<String>);
/// let roots = repo.cache().get_or_init(|| SourceRoots(find_roots(repo)));
/// ```
#[derive(Default)]
pub struct PackCache {
    slots: RefCell<HashMap<TypeId, Rc<dyn Any>>>,
}

impl PackCache {
    /// The cached value of type `T`, when there is one.
    pub fn get<T: 'static>(&self) -> Option<Rc<T>> {
        let slot = self.slots.borrow().get(&TypeId::of::<T>()).cloned()?;
        slot.downcast::<T>().ok()
    }

    /// Store `value` as the value of type `T`, replacing an earlier one.
    pub fn set<T: 'static>(&self, value: T) -> Rc<T> {
        let value = Rc::new(value);
        self.slots
            .borrow_mut()
            .insert(TypeId::of::<T>(), value.clone());
        value
    }

    /// The cached value of type `T`; `init` makes it on first use. `init` may use the cache for other types.
    pub fn get_or_init<T: 'static>(&self, init: impl FnOnce() -> T) -> Rc<T> {
        match self.get::<T>() {
            Some(value) => value,
            None => self.set(init()),
        }
    }
}

/// Pure configuration reads through the supplied view; never starts an analysis tool.
pub trait ConfigurationReader {
    /// TypeScript's optional `readConfiguration`. The default reads nothing.
    fn read_configuration(&self, _file: &str, _repo: &dyn RepoView) {}
}

// ─── Facts ────────────────────────────────────────────────────────────────────────────────────────

/// A symbol the pack found. Order does not matter (the framework sorts by position).
///
/// `range` is the full extent of the declaration *including* decorators, `export`/modifiers and (TS) the
/// `declare` keyword, but *excluding* leading comments (ARCHITECTURE.md §2.9). The index stores whole lines
/// only; the columns are kept internally for innermost-symbol lookups.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SymbolDraft {
    /// Dotted path, e.g. `Runner.dispatch`, `outer.inner`, `retry.maxRetries`. Never empty.
    pub path: SymbolPath,
    pub kind: SymbolKind,
    pub range: Span,
    /// Exact source identifier span, when the pack can prove it. Used to join checked SCIP identities.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identifier: Option<Span>,
    /// Path of the logical parent (usually the path minus its last segment). The framework resolves it to
    /// the draft with that path (the one containing this draft if several were numbered `~N`). If no draft
    /// has that path (e.g. a Go method whose receiver type lives in another file) the symbol has no parent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_path: Option<SymbolPath>,
    /// The symbol exists to be anchored and outlined and is never referenced by name: a test block (TS
    /// `describe("Queue", ...)`), whose title is not a name in the code. The resolvers leave it out when they look
    /// names up, so it cannot capture `Queue()` from the code under test, and no reference points at it; it still
    /// is the `from` of the references inside it. Not stored in the index.
    #[serde(default, skip_serializing_if = "is_false")]
    pub anchor_only: bool,
}

impl SymbolDraft {
    /// A draft without identifier and parent: `{ path, kind, range }`.
    pub fn new(path: impl Into<SymbolPath>, kind: SymbolKind, range: Span) -> SymbolDraft {
        SymbolDraft {
            path: path.into(),
            kind,
            range,
            identifier: None,
            parent_path: None,
            anchor_only: false,
        }
    }
}

fn is_false(value: &bool) -> bool {
    !*value
}

string_enum! {
    pub enum SiteKind {
        Call = "call",
        Import = "import",
        Extends = "extends",
        Implements = "implements",
        TypeRef = "type-ref",
        Write = "write",
        Read = "read",
    }
}

/// A syntactic reference site: something in the code that mentions a name.
///
/// - `call`: `name(...)`, `recv.name(...)`, `new Name(...)`, composite literals (Go), JSX components.
///   `site` is the whole call expression, or only the callee if the call spans more than 10 lines.
/// - `import`: a module-level import that has no `ImportBinding` (`import "./x"`, dynamic `import("./x")`,
///   `require("./x")` outside a declaration). `name` is the module specifier, `qualifier` is empty.
/// - `extends` / `implements`: heritage clauses; Python class bases are `extends`. `site` is the base name.
/// - `type-ref`: a name in a type position. `site` is the type name (qualified names included).
/// - `write`: assignment (`=`, `+=`, `++`) to a field or module variable. `site` is the assignment
///   expression, or only its target if it spans more than 10 lines.
/// - `read`: a use of a module- or package-level variable or constant (`LIMIT`, `config.LIMIT`), or of a field
///   of a value whose type is known (`this.queue`, `job.attempts`), that is not a call and not a write. `name`
///   and `qualifier` as for a call (`this.pool.size` -> ["this", "pool"], `size`); `site` is the identifier or
///   member expression (only the member's name if it spans more than 10 lines). Locals and parameters are not
///   references: the pack leaves out bare names that are bound around the use. What the name resolves to
///   decides: variables and fields are reads; a function or method used as a value remains a `read` (it
///   establishes no invocation), and a class or enum used as a value is a `type-ref`. A bare name bound around
///   the use is only a candidate when it is a nested function (then `local`).
///
/// The "from" symbol of a site is *not* given: the framework finds the innermost symbol containing
/// `site.start_line/start_col`, or the module scope (`"<file>#"`). That also attributes sites correctly when
/// several symbols share a path (`~2`), which a pack-space path cannot.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SiteDraft {
    pub kind: SiteKind,
    /// The referenced name: last segment of the callee / type / module specifier.
    pub name: String,
    /// Receiver chain (see the file comment). Empty for plain names.
    pub qualifier: Vec<String>,
    pub site: Span,
    /// Optional and ignored: the pack-space path of the enclosing symbol, if a pack happens to know it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_path: Option<SymbolPath>,
    /// A bare name (no qualifier) that a function, block, loop or parameter around the site binds: a local
    /// callable (`const f = () => 1; f()`, a callback parameter) or a nested function. The resolver then only
    /// looks among the symbols nested in the enclosing functions, never at a module-level symbol or an import
    /// of the same name.
    #[serde(default, skip_serializing_if = "is_false")]
    pub local: bool,
}

impl SiteDraft {
    /// A site that is not `local` and has no `from_path`: `{ kind, name, qualifier, site }`.
    pub fn new(
        kind: SiteKind,
        name: impl Into<String>,
        qualifier: Vec<String>,
        site: Span,
    ) -> SiteDraft {
        SiteDraft {
            kind,
            name: name.into(),
            qualifier,
            site,
            from_path: None,
            local: false,
        }
    }
}

/// A name a file brings into scope from another module.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportBinding {
    /// The name as used in this file (the alias if there is one).
    pub local_name: String,
    /// Module specifier exactly as written (`./queue.ts`, `jobrunner.queue`, `github.com/x/y/internal/queue`).
    pub module: String,
    /// Name in the target module; `None` = the module itself (namespace / `import x as y` / Go package).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub imported_name: Option<String>,
    /// The specifier (or the whole statement when there is no finer node).
    pub site: Span,
    /// Lookup-only binding inferred from a qualified name, not an import statement. Emits no import edge.
    #[serde(default, skip_serializing_if = "is_false")]
    pub implicit: bool,
    /// The binding only exists for types: TS `import type { A }` / `import { type A }`, Python imports under
    /// `if TYPE_CHECKING:`. Its reference is a `type-ref`, not an `import`: erased at run time, not a dependency.
    #[serde(default, skip_serializing_if = "is_false")]
    pub type_only: bool,
}

string_enum! {
    /// `TypeFact.kind`.
    pub enum TypeFactKind {
        Field = "field",
        Param = "param",
        Local = "local",
        Return = "return",
    }
}

/// `TypeFact.initCall`: a callee in the shape of a `SiteDraft`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct InitCall {
    pub qualifier: Vec<String>,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TypeFact {
    /// The symbol path that owns the declaration:
    /// - `field`: the class / interface / struct (`Runner`); `name` is the field name.
    /// - `param`, `local`: the enclosing function or method (`Runner.dispatch`); `""` for module-level variables.
    /// - `return`: the function or method itself (`WorkerPool.lease`); `name` is its last path segment.
    pub scope_path: SymbolPath,
    pub name: String,
    pub kind: TypeFactKind,
    /// The declared or inferred type name, base name only: generics stripped, `T | undefined` reduced to `T`,
    /// `Promise<T>` unwrapped for `return`, pointers stripped. May be qualified (`mod.Type`), resolved through
    /// imports. Omit it when only `init_call` / `init_chain` is known. `"this"` (return facts) means "the
    /// receiver's own type" (fluent methods).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub type_name: Option<String>,
    /// The value is the result of this call (`const worker = await this.pool.lease()`): the resolver looks the
    /// callee up and uses its declared return type. Same shape as a `SiteDraft` callee.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub init_call: Option<InitCall>,
    /// The value is the value of this receiver chain, in the syntax of `SiteDraft.qualifier`: an alias such as
    /// `const index = model.index` (["model", "index"]) or `const q = this.queue` (["this", "queue"]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub init_chain: Option<Vec<String>>,
    /// Where the name is in scope, when that is narrower than everything inside `scope_path`: a callback's
    /// parameters, a `const` declared in a nested block. The resolver only uses the fact for sites inside this
    /// span and prefers the innermost one, so two callbacks that both declare `q` do not mix their types. Omit
    /// it for names visible in the whole `scope_path` (Python/Go function scope, module-level variables).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub visible_in: Option<Span>,
}

impl TypeFact {
    /// A fact with nothing known yet: `{ scopePath, name, kind }`.
    pub fn new(
        scope_path: impl Into<SymbolPath>,
        name: impl Into<String>,
        kind: TypeFactKind,
    ) -> TypeFact {
        TypeFact {
            scope_path: scope_path.into(),
            name: name.into(),
            kind,
            type_name: None,
            init_call: None,
            init_chain: None,
            visible_in: None,
        }
    }
}

/// What a module exposes beyond its top-level symbols (all top-level symbols are considered exported).
///
/// - `{ name: "default", localName: "Foo" }`: `export default Foo` / `export { Foo as default }`.
/// - `{ name: "Bar", localName: "Foo" }`: `export { Foo as Bar }`.
/// - `{ name: "Bar", module: "./x", importedName: "Foo", site }`: `export { Foo as Bar } from "./x"`.
/// - `{ name: "ns", module: "./x", site }`: `export * as ns from "./x"` (no `importedName`).
/// - `{ name: "*", module: "./x", site }`: `export * from "./x"`, or Python `from x import *` (the resolver
///   also consults it for names used in the same file).
///
/// Re-exports with a `module` also yield an `import` reference from the file to the target.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportFact {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub module: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub imported_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub site: Option<Span>,
    /// A type-only re-export (`export type { A } from "./a"`, `export type * from`): its reference is a `type-ref`.
    #[serde(default, skip_serializing_if = "is_false")]
    pub type_only: bool,
}

/// Everything `extract` returns for one file.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileFacts {
    pub symbols: Vec<SymbolDraft>,
    pub sites: Vec<SiteDraft>,
    pub imports: Vec<ImportBinding>,
    pub type_facts: Vec<TypeFact>,
    /// Empty where TypeScript leaves `exports` out.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exports: Vec<ExportFact>,
    /// Human-readable problems; the framework prefixes them with the file path.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
    /// Pack-private data for `LanguagePack::infer_refs` (it comes back as `ResolverFile.data`). The framework does
    /// not look at it. It must be plain JSON data for the extraction cache; it is never stored in the index.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClassifiedSite {
    pub kind: SiteKind,
    /// Same convention as `SiteDraft.site`.
    pub site: Span,
    /// A `read` of a bare name (`LIMIT`), not of a member (`this.limit`): what it names is a variable or constant,
    /// never a field. An indexer that reports the field of an object literal there (`{ retry }` with a contextual
    /// type: the property `retry`, not the variable) is not describing a read of that field, and the SCIP mapper
    /// drops it.
    #[serde(default, skip_serializing_if = "is_false")]
    pub bare: bool,
}

/// A reference a pack infers after resolution (`LanguagePack::infer_refs`); the framework adds `resolution: "heuristic"`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct InferredRef {
    pub from: SymbolId,
    pub to: SymbolId,
    pub kind: ReferenceKind,
    pub site: Range,
}

/// What `LanguagePack::infer_refs` is given. Everything is read-only.
#[derive(Clone, Copy)]
pub struct InferRefsInput<'a> {
    /// The files of the languages this pack handles (in build order) with the facts `extract` returned for them.
    pub files: &'a [ResolverFile],
    /// Every symbol of every file, in source order per file.
    pub entries: &'a [SymbolEntry],
    /// Innermost-symbol lookup over the same symbols.
    pub lookup: &'a SymbolLookup,
    pub repo: &'a dyn RepoView,
    /// Every reference the heuristic resolver produced, for all packs.
    pub refs: &'a [xpl_core::Reference],
}

// ─── The pack ─────────────────────────────────────────────────────────────────────────────────────

string_enum! {
    /// `LanguagePack.packageScope`.
    pub enum PackageScope {
        File = "file",
        Directory = "directory",
        Named = "named",
    }
}

string_enum! {
    /// `LanguagePack.refs`.
    pub enum PackRefs {
        Heuristic = "heuristic",
        None = "none",
    }
}

/// A language pack. Each pack is one `pub static` value (`pub static GO_PACK: GoPack = GoPack;`) that the
/// registry in `languages/mod.rs` lists; the rest of the indexer holds it as `&'static dyn LanguagePack`.
/// Two packs are the same pack when their `id()` is equal.
pub trait LanguagePack: ConfigurationReader + Sync {
    /// Independent advertised abilities. Missing keys are unsupported.
    fn capabilities(&self) -> AnalysisCapabilities;
    /// Pack id, e.g. "typescript" (one pack may serve several file languages).
    fn id(&self) -> &'static str;
    /// The `IndexedFile.language` values this pack handles.
    fn languages(&self) -> &'static [FileLanguage];
    /// Extensions (lowercase, with the dot) of `text` files this pack handles too: a format `FileLanguage` has no
    /// name for. Such files are `text` in the index but are parsed and extracted by this pack. No pack uses it
    /// at the moment (TOML has its own language now).
    fn extensions(&self) -> &'static [&'static str] {
        &[]
    }
    /// Grammar used to parse a file of `language` (e.g. javascript -> "tsx"; `text` for `extensions`).
    fn grammar_for(&self, language: FileLanguage) -> GrammarId;
    /// How far a top-level name is visible without an import: `File` (TS, Python), `Directory` (Go),
    /// or `Named` (Java files with the same package declaration, even across source roots).
    fn package_scope(&self) -> PackageScope;
    /// Namespace shared by files of a named package (Java); only used when the package scope is `Named`.
    fn package_name(&self, _file: &str, _repo: &dyn RepoView) -> String {
        String::new()
    }
    /// Optional. A module's imports are names other modules can import from it (Python: `from .a import x` in
    /// `__init__.py` makes `pkg.x`). Without it (TS, Go), only what the module exports is, `export { x } from`.
    fn imports_reexport(&self) -> bool {
        false
    }
    /// Optional. The file is left out of a default build (Go: a `//go:build` line or a `_GOOS` / `_GOARCH` file
    /// name that a linux/amd64 build without custom tags does not match). When several files of a package declare
    /// a name, the resolver tries these last.
    fn off_by_default(&self, _path: &str, _repo: &dyn RepoView) -> bool {
        false
    }
    /// `Heuristic` if `extract` produces sites (refs are derived), `None` for config formats and stubs.
    fn refs(&self) -> PackRefs;
    /// Extract symbols, sites, bindings and type facts from a parsed file. Must not fail on syntax errors.
    ///
    /// An `Err` is what a thrown exception is in TypeScript: the framework reports
    /// `<file>: <language> extraction failed: <message>` and the file keeps no symbols.
    fn extract(&self, ctx: &FileContext<'_>) -> Result<FileFacts, Error>;
    /// Classify the identifier at 1-based (`line`, `col`) with the same rules `extract` uses for its sites
    /// (used later to classify SCIP occurrences). `None` means "not one of the site kinds", i.e. a plain
    /// read, a declaration or something else. The returned `site` equals what `extract` emits for that site.
    fn classify_site(&self, ctx: &FileContext<'_>, line: i64, col: i64) -> Option<ClassifiedSite>;
    /// Candidate repository files (in priority order) for a module specifier used in `from_file`. Only files
    /// present in `repo.files()` may be returned. External modules (bare specifiers, stdlib) return `[]`. A
    /// package that spans several files (Go) returns all of them.
    fn resolve_module(&self, spec: &str, from_file: &str, repo: &dyn RepoView) -> Vec<FilePath>;
    /// Optional. For languages where `from module import name` can import a module: the specifier of the
    /// submodule `name` of `module` (Python: `pkg` + `sub` -> `pkg.sub`, `.` + `x` -> `.x`). The resolver tries
    /// it through `resolve_module` when `module` does not define `name`. Leave it out when `name` cannot be one.
    fn submodule_spec(&self, _module: &str, _name: &str) -> Option<String> {
        None
    }
    /// Optional. Is this syntax-error node (`ERROR` or a MISSING token) inside a type expression, where the parser
    /// recovered without disturbing anything a pack extracts (TypeScript: `[symbol: string]`, a valid labelled tuple
    /// element the grammar cannot read, makes an `ERROR` inside the tuple only)? A file whose errors are all of
    /// that kind is not reported as having syntax errors. Leave it out when no such errors are known. (JSON uses it
    /// for the trailing commas of JSONC, `tsconfig.json`: the keys are all read.)
    fn error_in_type_position(&self, _error: Node<'_>) -> bool {
        false
    }
    /// Optional post-resolution pass for references that no single site expresses (Go: a type implements an
    /// interface by having its methods, so `implements` refs are inferred from the symbols). Called once per
    /// build, after the heuristic resolver, for packs whose files were resolved heuristically. The result must be
    /// deterministic. The framework marks the refs `resolution: "heuristic"`, drops self-references and
    /// duplicates of existing refs, and - like every heuristic ref - replaces them by precise refs where a
    /// precise provider covers the language.
    fn infer_refs(&self, _input: &InferRefsInput<'_>) -> Vec<InferredRef> {
        Vec::new()
    }
    /// Rust only. The deepest tree `extract` and `classify_site` are given; `parse_file` fails a deeper one
    /// with the error TypeScript reports when its stack overflows, so the file loses its symbols and the build
    /// goes on (PORTING.md, Decisions 14). A pack whose walks recurse once per level keeps the default. A pack
    /// that bounds its own depth (the config formats: `MAX_NESTING`) or walks with a loop returns `None`.
    fn max_tree_depth(&self) -> Option<usize> {
        Some(MAX_TREE_DEPTH)
    }
}
