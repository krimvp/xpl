//! Port of `packages/indexer/src/languages/go.ts`.
//!
//! Go language pack (ARCHITECTURE.md §3).
//!
//! Symbols (kind; path):
//! - `func` -> `function`; methods -> `method`, path `Recv.Name` with pointer receivers and type parameters
//!   stripped (`func (q *Queue[T]) Pop()` -> `Queue.Pop`). A method is a child of its receiver type only when
//!   that type is declared in the same file; otherwise it is top-level in its file (the path is the same)
//! - `type` declarations: struct -> `class`, interface -> `interface`, anything else (aliases included) -> `type`
//! - struct fields -> `variable`, path `Type.field` (nested anonymous structs `Type.field.sub`); interface
//!   methods -> `method`, path `Iface.Method`. Embedded fields are not symbols but `extends` sites
//! - top-level `var` / `const` specs -> `variable`, one per name (a grouped block gives one symbol per name).
//!   The blank identifier declares nothing; function-local types and closures are not symbols
//! - ranges exclude doc comments; a type symbol's range starts at its name (see ./extract.rs)
//!
//! Sites: calls (`f()`, `pkg.F()`, `x.M()`, `r.field.M()`, `f[T]()`, method expressions), composite literals
//! `T{...}` / `&pkg.T{...}` as calls of T, type names in type positions (`type-ref`; including the conversion
//! `(*T)(x)`), embedded struct fields and interface elements (`extends`), and assignments / `++` / `--` to
//! fields and package variables (`write`). The receiver variable of a method is the qualifier root `"this"`.
//! Names of the language itself (`int`, `error`, `len(...)`) are not sites.
//!
//! Reads: a bare name in a value position (not declared, assigned, labelled, used as a key, called or the
//! operand of `++`), and the field of a selector `x.f` that is not called or assigned, are `read` sites; the
//! resolver keeps the ones that resolve to a package variable / constant or to a struct field. Bare names that
//! a local hides at that position (`local_scopes`), the receiver variable, the packages of the file's imports and
//! the predeclared names are left out; a local or parameter of known type makes `x.f` resolvable.
//!
//! Facts: field types, parameter / named-result / result types, and the locals of `x := f()`, `x := &T{}`,
//! `var x T`, `v := x.(T)`, `switch v := x.(type)` and friends, each with Go's scope (`visible_in`); locals of
//! unknown type are facts too, so that they shadow imports and package-level names.
//!
//! Imports: every import spec is a binding (alias, `_` and `.` included; a dot import is also a star export).
//! The binding's name is the alias, or the package name assumed from the import path like goimports does (the
//! `package` clause of the target is not looked up; a last element `vN` yields both readings).
//! `resolve_module` maps import paths through every `go.mod` of the repository (module paths, local `replace`
//! directives) to package directories.
//!
//! `infer_refs` adds `implements` refs for implicit interface satisfaction: method names plus a coarse
//! signature check (./implements.rs, ./signature.rs).
//!
//! Not handled: type inference beyond the evident (no signature or generics inference, no element types of
//! slices and maps, only the first result of a multi-value call gets a type), receivers that are index
//! expressions, function-local type declarations, cgo, vendor directories, packages whose `package` clause differs from
//! their directory name, and package-level variables (of another file, or `pkg.Var`) as receivers: the resolver
//! looks type facts up per file.

use xpl_core::{
    AnalysisCapabilities, AnalysisCapability, CapabilitySupport, Error, FileLanguage, FilePath,
};

use crate::analysis::{HEURISTIC_SUPPORT, STRUCTURE_SUPPORT};
use crate::languages::types::{
    ClassifiedSite, ConfigurationReader, FileContext, FileFacts, InferRefsInput, InferredRef,
    LanguagePack, PackRefs, PackageScope, RepoView,
};
use crate::wasm_files::GrammarId;

pub mod build;
pub mod classify;
pub mod extract;
pub mod implements;
pub mod modules;
pub mod shapes;
pub mod signature;

use build::off_by_default;
use classify::classify_go_site;
use extract::extract_go;
use implements::infer_go_implements;
use modules::resolve_go_module;

#[derive(Debug)]
pub struct GoPack;

pub static GO_PACK: GoPack = GoPack;

impl ConfigurationReader for GoPack {}

impl LanguagePack for GoPack {
    fn id(&self) -> &'static str {
        "go"
    }
    fn capabilities(&self) -> AnalysisCapabilities {
        let mut capabilities = STRUCTURE_SUPPORT.clone();
        capabilities.extend(
            HEURISTIC_SUPPORT
                .iter()
                .map(|(kind, support)| (*kind, *support)),
        );
        capabilities.insert(
            AnalysisCapability::DeclarationRanges,
            CapabilitySupport::Partial,
        );
        capabilities
    }
    fn languages(&self) -> &'static [FileLanguage] {
        &[FileLanguage::Go]
    }
    fn grammar_for(&self, _language: FileLanguage) -> GrammarId {
        GrammarId::Go
    }
    fn package_scope(&self) -> PackageScope {
        PackageScope::Directory
    }
    fn off_by_default(&self, path: &str, repo: &dyn RepoView) -> bool {
        off_by_default(path, repo.read_text(path).as_deref())
    }
    fn refs(&self) -> PackRefs {
        PackRefs::Heuristic
    }

    fn extract(&self, ctx: &FileContext<'_>) -> Result<FileFacts, Error> {
        extract_go(ctx)
    }
    fn classify_site(&self, ctx: &FileContext<'_>, line: i64, col: i64) -> Option<ClassifiedSite> {
        classify_go_site(ctx, line, col)
    }
    fn resolve_module(&self, spec: &str, from_file: &str, repo: &dyn RepoView) -> Vec<FilePath> {
        resolve_go_module(spec, from_file, repo)
    }
    fn infer_refs(&self, input: &InferRefsInput<'_>) -> Vec<InferredRef> {
        infer_go_implements(input)
    }
}
