//! Port of `packages/indexer/src/resolve/heuristic.ts`.
//!
//! The heuristic reference resolver (ARCHITECTURE.md §3, "Heuristic resolution").
//!
//! Language-agnostic: it consumes the facts the language packs extracted (sites, import bindings, type
//! facts, exports) plus the built symbols, and turns every syntactic site into a `Reference` when it can
//! find the target. Sites it cannot resolve are dropped. Every reference has `resolution: "heuristic"`;
//! self-references (`from === to`) are dropped, except a call: recursion (`fact(n - 1)` in `fact`) is a `call`.
//!
//! What is resolved, in order, for a site `qualifier.name`:
//!
//! 1. no qualifier: the lexical scope chain (nested functions, namespaces), then top-level symbols of the
//!    file, then import bindings (via `LanguagePack::resolve_module`, following re-exports), then
//!    `from x import *`-style star exports, then - for directory or named-package languages - top-level
//!    symbols of other files in that directory or package. A name the pack marks `local` (a local, a parameter
//!    or a nested function binds it around the site) only resolves through the scope chain: a callback
//!    parameter `fact` is not the module's `fact`;
//! 2. qualifier `this` (`self`/receiver): a member of the enclosing class, then of its base classes;
//!    `this.f.m()`: the declared type of field `f` (field facts, constructor parameter properties), then
//!    a member of that type; `super.m()`: a member of the base class;
//! 3. qualifier root that is a local or parameter: its declared type (type facts) or, for `const w =
//!    this.pool.lease()`, the declared return type of the callee (`Promise<T>` already unwrapped);
//! 4. qualifier root that is a class, namespace or imported module: static members (`Class.m()`,
//!    `ns.f()`, `mod.Type`); qualified type names resolve through imports; a module-level variable of
//!    another file (`import { bus }`, `pkg.Default`, a package variable of a sibling Go file) has the type
//!    the facts of its own file give it (`bus = new EventBus()`);
//! 5. last resort, only when the receiver's type is completely unknown: a class named like the qualifier
//!    (case-insensitive) that has the member (`queue.pop()` -> `Queue.pop`), preferring the same file, then
//!    the same Go/Java package, then imports; file-scoped languages may use another file in the same directory;
//!    a class elsewhere in the repository is not taken, and ambiguity drops the site. Calls and writes only.
//!
//! A `read` site resolves the same way (1-4) but only to variables: package-level variables and constants,
//! fields and properties. `import type` / `TYPE_CHECKING` bindings (`ImportBinding.type_only`) are `type-ref`
//! references instead of `import`s.
//!
//! Receivers whose type is known but not part of the repository (`Map`, `Array`, `Promise`, a bare npm
//! import) are "opaque": nothing is guessed for them.
//!
//! Not handled: overload resolution, generics/type arguments, union types, control-flow narrowing,
//! reassigned locals with different types, dynamic access, CommonJS `module.exports`
//! shapes (tsconfig path aliases are the TypeScript pack's `resolve_module`, see ts_modules.rs).
//!
//! How the Rust differs from the TypeScript:
//!
//! - **Order.** The memoised values with a cycle guard (`fact_value`, `bases`, `qualified_value`) depend on
//!   which site asks first. The port visits files, bindings, exports and sites in TypeScript's order, on one
//!   thread, and evaluates every list TypeScript maps over in full (`facts.map(..)` before `first_value`).
//! - **Cache keys** are the strings TypeScript builds (`file\0scope\0name`), so two keys are one key here
//!   exactly when they are one key there.
//! - **Scans replaced by a lookup**, with the same candidates in the same order: the other files of a package
//!   (`lookup_path`, `lexical_uncached`, `field_value`) are found through `scope_symbols` / `scope_fields`
//!   in place of a walk over every file of the package, and `name_match` keeps what its first scan of the
//!   classes of one name found (`NameMatches`). The comments at those places say why the result is the same.
//! - **Depth.** TypeScript's stack overflows on a chain of some thousand classes that each extend a member of
//!   the next (`RangeError: Maximum call stack size exceeded`, which ends the build). The port counts the
//!   nesting of its three recursive knots and returns that error at `MAX_NESTING` (PORTING.md, Decision 7).
//!   The limit is not TypeScript's: its own depends on the Node version and the stack size.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use indexmap::IndexMap;
use serde_json::Value as JsonValue;
use xpl_core::{
    module_scope_id, Error, FileLanguage, FilePath, IndexedSymbol, Range, Reference, ReferenceKind,
    Resolution, SymbolKind,
};

use crate::ast::span_contains;
use crate::languages::types::{
    ExportFact, ImportBinding, LanguagePack, PackageScope, RepoView, SiteDraft, SiteKind, Span,
    TypeFact, TypeFactKind,
};
use crate::parse::STACK_OVERFLOW_MESSAGE;
use crate::symbols::{SymbolEntry, SymbolLookup};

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
    pub data: Option<JsonValue>,
}

// ─── End of the part ported with the base ───────────────────────────────────────────────────────

/// What `ResolverInput.on_name_match` is told.
#[derive(Clone, Copy, Debug)]
pub struct NameMatchEvent<'e> {
    pub file: &'e str,
    pub receiver: &'e str,
    pub member: &'e str,
    pub target: &'e IndexedSymbol,
}

#[derive(Clone, Copy)]
pub struct ResolverInput<'a> {
    pub files: &'a [ResolverFile],
    /// Experiment only: retain every file's lookup facts, but visit sites in this subset.
    pub resolve_files: Option<&'a HashSet<FilePath>>,
    /// Every symbol of every file, in source order per file.
    pub entries: &'a [SymbolEntry],
    /// Innermost-symbol lookup over the same symbols.
    pub lookup: &'a SymbolLookup,
    pub repo: &'a dyn RepoView,
    /// Diagnostics: called whenever the last-resort name-based match (`queue.pop()` -> `Queue.pop`) decides.
    pub on_name_match: Option<&'a dyn Fn(NameMatchEvent<'_>)>,
}

// ─── Values ───────────────────────────────────────────────────────────────────────────────────────

type Sym<'a> = &'a IndexedSymbol;
/// The repository files a module specifier names.
type Files = Rc<[FilePath]>;

/// A name that resolved to something.
#[derive(Clone)]
enum Entity<'a> {
    Sym(Sym<'a>),
    Module(Files),
    /// A module that resolves to repository files but does not (visibly) define the imported name.
    Missing(Files),
    /// Known to exist outside the repository (bare import, unknown type name).
    Opaque,
}

/// What an expression evaluates to, as far as member lookups are concerned.
#[derive(Clone)]
enum Value<'a> {
    /// `next`: for `super()` of a class with several bases, the other bases in order (Python's mixins).
    Type {
        sym: Sym<'a>,
        next: Option<Rc<[Sym<'a>]>>,
    },
    Module(Files),
    Opaque,
    Unknown,
}

impl<'a> Value<'a> {
    fn of(sym: Sym<'a>) -> Value<'a> {
        Value::Type { sym, next: None }
    }
}

/// Which symbols a lookup takes. The TypeScript passes the predicate and its name (`want`, `wantKey`); the
/// two always go together, so one value stands for both here.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Want {
    Any,
    Call,
    Type,
    Write,
    Read,
}

/// Receivers that are the language's own types or globals (by pack id): never guessed as a class of the repository.
fn builtin_receiver(pack: &str, receiver: &str) -> bool {
    let names: &[&str] = match pack {
        "python" => &[
            "object",
            "type",
            "super",
            "int",
            "float",
            "complex",
            "bool",
            "str",
            "bytes",
            "bytearray",
            "list",
            "tuple",
            "dict",
            "set",
            "frozenset",
            "range",
            "slice",
            "memoryview",
            "property",
            "classmethod",
            "staticmethod",
            "Exception",
            "BaseException",
        ],
        "typescript" => &[
            "Object",
            "Array",
            "Promise",
            "Math",
            "JSON",
            "Number",
            "String",
            "Boolean",
            "Symbol",
            "BigInt",
            "Reflect",
            "Proxy",
            "Date",
            "RegExp",
            "Error",
            "Map",
            "Set",
            "WeakMap",
            "WeakSet",
            "Intl",
            "console",
            "globalThis",
            "window",
            "document",
        ],
        _ => &[],
    };
    names.contains(&receiver)
}

fn is_type_like(s: &IndexedSymbol) -> bool {
    matches!(
        s.kind,
        SymbolKind::Class
            | SymbolKind::Interface
            | SymbolKind::Type
            | SymbolKind::Enum
            | SymbolKind::Other
    )
}

impl Want {
    fn test(self, s: &IndexedSymbol) -> bool {
        match self {
            Want::Any => true,
            Want::Call => !matches!(
                s.kind,
                SymbolKind::Interface | SymbolKind::Type | SymbolKind::Key
            ),
            Want::Type => is_type_like(s),
            Want::Write => !matches!(
                s.kind,
                SymbolKind::Class
                    | SymbolKind::Interface
                    | SymbolKind::Type
                    | SymbolKind::Enum
                    | SymbolKind::Key
            ),
            // Variables and fields are read. A function or method used as a value (a callback, a Go method value, a
            // Python property) is too, without inventing an invocation. A class or other type used
            // as a value (`isinstance(x, C)`, `raise Error`, a class passed on) becomes a type-ref, as in precise mode.
            Want::Read => matches!(
                s.kind,
                SymbolKind::Variable
                    | SymbolKind::Function
                    | SymbolKind::Method
                    | SymbolKind::Class
                    | SymbolKind::Interface
                    | SymbolKind::Enum
                    | SymbolKind::Type
            ),
        }
    }

    /// TypeScript's `wantKey`.
    fn key(self) -> &'static str {
        match self {
            Want::Any => "any",
            Want::Call => "call",
            Want::Type => "type",
            Want::Write => "write",
            Want::Read => "read",
        }
    }
}

/// Safety bound for chained evaluations (facts are memoised and cycle-safe, so this is rarely reached).
const MAX_EVAL_DEPTH: usize = 64;
const MAX_BASE_DEPTH: usize = 6;

/// Rust only. How deep `bases`, `fact_value` and `qualified_value` may nest before the resolver gives up with
/// the error TypeScript's stack overflow gives. Every recursion of the resolver passes through one of the three.
/// Measured on a chain of classes that each extend a member of the next: TypeScript resolves at most 1,180
/// of them (Node 22, default stack; fewer, about 900, before V8 has compiled the resolver), so every input
/// TypeScript resolves stays below the limit. The limit itself takes under 32 MiB of stack in a debug build,
/// which is inside the 256 MiB stack the CLI works on and far more than a thread has by default.
const MAX_NESTING: usize = 10_000;

/// Where a site is: the file, the enclosing symbol and that symbol's pack-space path. (TypeScript's `Ctx` also
/// holds the language pack, which nothing reads.)
#[derive(Clone, Copy)]
struct Ctx<'a> {
    file: &'a str,
    from: Option<Sym<'a>>,
    /// Pack-space (pre-dedup) path of the enclosing symbol; "" at module level.
    scope: &'a str,
    /// 1-based position of the site (`None` when evaluating a module-level declaration).
    line: Option<i64>,
    col: Option<i64>,
}

struct FileIndex<'a> {
    file: &'a ResolverFile,
    /// Rust only: the position of `scope_key` in `Resolver.by_scope`. Two files have one scope key exactly
    /// when they have one scope id.
    scope_id: usize,
    /// Symbols by pack-space path, in source order (duplicates share a key).
    symbols: HashMap<&'a str, Vec<Sym<'a>>>,
    bindings: IndexMap<&'a str, Vec<&'a ImportBinding>>,
    exports_by_name: HashMap<&'a str, Vec<&'a ExportFact>>,
    stars: Vec<&'a ExportFact>,
    fields: HashMap<String, Vec<&'a TypeFact>>,
    vars: HashMap<String, Rc<[&'a TypeFact]>>,
    returns: HashMap<&'a str, Vec<&'a TypeFact>>,
}

fn dir_of(path: &str) -> &str {
    match path.rfind('/') {
        Some(i) => &path[..i],
        None => "",
    }
}

fn last_segment(path: &str) -> &str {
    match path.rfind('.') {
        Some(i) => &path[i + 1..],
        None => path,
    }
}

fn parent_path_of(path: &str) -> &str {
    match path.rfind('.') {
        Some(i) => &path[..i],
        None => "",
    }
}

fn push_to<K: std::hash::Hash + Eq, V>(map: &mut HashMap<K, Vec<V>>, key: K, value: V) {
    map.entry(key).or_default().push(value);
}

/// `/^[A-Za-z_$][\w$]*$/`, and with `extra` the first character may also be one of those.
fn is_plain_name(text: &str, extra: &[u8]) -> bool {
    let bytes = text.as_bytes();
    let Some(first) = bytes.first() else {
        return false;
    };
    let start =
        first.is_ascii_alphabetic() || matches!(first, b'_' | b'$') || extra.contains(first);
    start
        && bytes[1..]
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'$'))
}

/// One variable's facts in one enclosing scope.
#[derive(Clone)]
struct ScopeFacts<'a> {
    facts: Rc<[&'a TypeFact]>,
    scope: &'a str,
}

struct BaseSite<'a> {
    ctx: Ctx<'a>,
    site: &'a SiteDraft,
}

/// Rust only: what `name_match` found when it first looked at the classes of one lower-cased name for one
/// member, one `want` and one pack, with the places a class must be in to rank below 3.
struct NameMatches<'a> {
    /// `(class, member)` for every class that has the member, in the order of `classes_by_lower_name`.
    found: Vec<(Sym<'a>, Sym<'a>)>,
    /// Positions in `found`, by the file of the class, by the scope of that file, and by its directory.
    by_file: HashMap<&'a str, Vec<usize>>,
    by_scope: HashMap<usize, Vec<usize>>,
    by_dir: HashMap<&'a str, Vec<usize>>,
}

struct Resolver<'a> {
    input: ResolverInput<'a>,
    /// Every file of the input, in its order. `files` maps a path to the last file with that path, as
    /// TypeScript's `Map.set` does.
    file_indexes: Vec<FileIndex<'a>>,
    files: HashMap<&'a str, usize>,
    /// Positions in `file_indexes`, per scope id.
    by_scope: Vec<Vec<usize>>,
    /// Rust only. Per scope id: for a symbol path, the files of the scope that have a symbol there, in the order
    /// of `by_scope`; and the same for a field key, where a file is read through `files` as `field_value` reads it.
    scope_symbols: Vec<HashMap<&'a str, Vec<usize>>>,
    scope_fields: Vec<HashMap<&'a str, Vec<usize>>>,
    classes_by_lower_name: HashMap<String, Vec<Sym<'a>>>,
    owners_of_members: HashSet<&'a str>,
    base_sites: HashMap<&'a str, Vec<BaseSite<'a>>>,
    bases_cache: RefCell<HashMap<&'a str, Rc<[Sym<'a>]>>>,
    module_cache: RefCell<HashMap<String, Files>>,
    entity_cache: RefCell<HashMap<String, Option<Entity<'a>>>>,
    chain_cache: RefCell<HashMap<String, Rc<[&'a str]>>>,
    /// Keyed by the address of the fact: a fact is one object of the input, as in TypeScript.
    fact_cache: RefCell<HashMap<*const TypeFact, Value<'a>>>,
    var_chain_cache: RefCell<HashMap<String, Rc<[ScopeFacts<'a>]>>>,
    fact_ids: RefCell<HashMap<*const TypeFact, usize>>,
    receiver_cache: RefCell<HashMap<String, Value<'a>>>,
    refs: RefCell<Vec<Reference>>,
    seen_refs: RefCell<HashSet<String>>,
    off_cache: RefCell<HashMap<&'a str, bool>>,
    /// Rust only: see `name_match` and `rank`.
    name_match_cache: RefCell<HashMap<String, Rc<NameMatches<'a>>>>,
    imported_cache: RefCell<HashMap<&'a str, Rc<HashSet<FilePath>>>>,
    /// Rust only: see `MAX_NESTING`.
    nesting: Cell<usize>,
    overflowed: Cell<bool>,
}

/// Rust only: one level of `Resolver.nesting`, given back when dropped.
struct Nested<'r>(&'r Cell<usize>);

impl Drop for Nested<'_> {
    fn drop(&mut self) {
        self.0.set(self.0.get() - 1);
    }
}

impl<'a> Resolver<'a> {
    fn new(input: ResolverInput<'a>) -> Resolver<'a> {
        let mut file_indexes: Vec<FileIndex<'a>> = Vec::with_capacity(input.files.len());
        let mut files: HashMap<&'a str, usize> = HashMap::new();
        let mut scope_ids: HashMap<String, usize> = HashMap::new();
        let mut by_scope: Vec<Vec<usize>> = Vec::new();
        for file in input.files {
            let scope_key = if file.pack.package_scope() == PackageScope::Named {
                format!(
                    "{}\0{}",
                    file.pack.id(),
                    file.pack.package_name(&file.path, input.repo)
                )
            } else {
                dir_of(&file.path).to_string()
            };
            let next_id = scope_ids.len();
            let scope_id = *scope_ids.entry(scope_key).or_insert(next_id);
            let mut index = FileIndex {
                file,
                scope_id,
                symbols: HashMap::new(),
                bindings: IndexMap::new(),
                exports_by_name: HashMap::new(),
                stars: Vec::new(),
                fields: HashMap::new(),
                vars: HashMap::new(),
                returns: HashMap::new(),
            };
            for binding in &file.imports {
                index
                    .bindings
                    .entry(binding.local_name.as_str())
                    .or_default()
                    .push(binding);
            }
            for fact in &file.exports {
                if fact.name == "*" {
                    index.stars.push(fact);
                } else {
                    push_to(&mut index.exports_by_name, fact.name.as_str(), fact);
                }
            }
            let mut vars: HashMap<String, Vec<&'a TypeFact>> = HashMap::new();
            for fact in &file.type_facts {
                match fact.kind {
                    TypeFactKind::Field => push_to(
                        &mut index.fields,
                        format!("{}\0{}", fact.scope_path, fact.name),
                        fact,
                    ),
                    TypeFactKind::Return => {
                        push_to(&mut index.returns, fact.scope_path.as_str(), fact);
                    }
                    _ => push_to(
                        &mut vars,
                        format!("{}\0{}", fact.scope_path, fact.name),
                        fact,
                    ),
                }
            }
            index.vars = vars
                .into_iter()
                .map(|(key, facts)| (key, Rc::from(facts)))
                .collect();
            files.insert(file.path.as_str(), file_indexes.len());
            if scope_id == by_scope.len() {
                by_scope.push(Vec::new());
            }
            by_scope[scope_id].push(file_indexes.len());
            file_indexes.push(index);
        }
        let mut resolver = Resolver {
            input,
            file_indexes,
            files,
            by_scope,
            scope_symbols: Vec::new(),
            scope_fields: Vec::new(),
            classes_by_lower_name: HashMap::new(),
            owners_of_members: HashSet::new(),
            base_sites: HashMap::new(),
            bases_cache: RefCell::default(),
            module_cache: RefCell::default(),
            entity_cache: RefCell::default(),
            chain_cache: RefCell::default(),
            fact_cache: RefCell::default(),
            var_chain_cache: RefCell::default(),
            fact_ids: RefCell::default(),
            receiver_cache: RefCell::default(),
            refs: RefCell::default(),
            seen_refs: RefCell::default(),
            off_cache: RefCell::default(),
            name_match_cache: RefCell::default(),
            imported_cache: RefCell::default(),
            nesting: Cell::new(0),
            overflowed: Cell::new(false),
        };
        // the files of a default build first: a package's other variants declare the same names
        for scope_id in 0..resolver.by_scope.len() {
            let off: Vec<bool> = resolver.by_scope[scope_id]
                .iter()
                .map(|&i| resolver.is_off_by_default(Some(resolver.file_indexes[i].file)))
                .collect();
            if off.contains(&true) {
                let mut list: Vec<(bool, usize)> = off
                    .into_iter()
                    .zip(resolver.by_scope[scope_id].iter().copied())
                    .collect();
                list.sort_by_key(|(off, _)| *off);
                resolver.by_scope[scope_id] = list.into_iter().map(|(_, i)| i).collect();
            }
        }
        for entry in input.entries {
            if entry.anchor_only {
                continue; // a test block: its title is not a name in the code
            }
            let Some(&at) = resolver.files.get(entry.symbol.file.as_str()) else {
                continue;
            };
            push_to(
                &mut resolver.file_indexes[at].symbols,
                entry.base_path.as_str(),
                &entry.symbol,
            );
            if let Some(parent) = &entry.symbol.parent {
                resolver.owners_of_members.insert(parent.as_str());
            }
            if matches!(entry.symbol.kind, SymbolKind::Class | SymbolKind::Interface) {
                push_to(
                    &mut resolver.classes_by_lower_name,
                    last_segment(&entry.base_path).to_lowercase(),
                    &entry.symbol,
                );
            }
        }
        // `extends` sites, by the class they belong to, for base-class lookups.
        for file in input.files {
            for site in &file.sites {
                if site.kind != SiteKind::Extends {
                    continue;
                }
                let Some(entry) = input.lookup.innermost_entry(
                    &file.path,
                    site.site.start_line,
                    Some(site.site.start_col),
                ) else {
                    continue;
                };
                push_to(
                    &mut resolver.base_sites,
                    entry.symbol.id.as_str(),
                    BaseSite {
                        ctx: Ctx {
                            file: &file.path,
                            from: Some(&entry.symbol),
                            scope: &entry.base_path,
                            line: Some(site.site.start_line),
                            col: Some(site.site.start_col),
                        },
                        site,
                    },
                );
            }
        }
        resolver.index_scopes();
        resolver
    }

    /// Rust only: fill `scope_symbols` and `scope_fields`.
    fn index_scopes(&mut self) {
        for list in &self.by_scope {
            let mut symbols: HashMap<&'a str, Vec<usize>> = HashMap::new();
            let mut fields: HashMap<&'a str, Vec<usize>> = HashMap::new();
            for &at in list {
                for path in self.file_indexes[at].symbols.keys() {
                    symbols.entry(path).or_default().push(at);
                }
                // `field_value` reads a file of the package through `files`: the last file with that path
                let read = self.files[self.file_indexes[at].file.path.as_str()];
                for fact in &self.file_indexes[read].file.type_facts {
                    if fact.kind == TypeFactKind::Field {
                        let with_scope = fields.entry(fact.scope_path.as_str()).or_default();
                        if with_scope.last() != Some(&at) {
                            with_scope.push(at);
                        }
                    }
                }
            }
            self.scope_symbols.push(symbols);
            self.scope_fields.push(fields);
        }
    }

    /// `this.files.get(path)`.
    fn file(&self, path: &str) -> Option<&FileIndex<'a>> {
        self.files.get(path).map(|&at| &self.file_indexes[at])
    }

    /// Rust only: go one level deeper, or note that the stack would overflow (`MAX_NESTING`).
    fn nest(&self) -> Option<Nested<'_>> {
        if self.nesting.get() >= MAX_NESTING {
            self.overflowed.set(true);
            return None;
        }
        self.nesting.set(self.nesting.get() + 1);
        Some(Nested(&self.nesting))
    }

    // ── entry point ────────────────────────────────────────────────────────────────────────────────

    fn run(self) -> Result<Vec<Reference>, Error> {
        for file in self.input.files {
            if self
                .input
                .resolve_files
                .is_some_and(|only| !only.contains(&file.path))
            {
                continue;
            }
            for binding in &file.imports {
                self.resolve_binding(file, binding);
            }
            for fact in &file.exports {
                if let (Some(module), Some(site)) = (&fact.module, fact.site) {
                    self.resolve_reexport(file, fact, module, site);
                }
            }
            for site in &file.sites {
                self.resolve_site(file, site);
            }
            if self.overflowed.get() {
                return Err(Error::new(STACK_OVERFLOW_MESSAGE));
            }
        }
        Ok(self.refs.into_inner())
    }

    fn context_at(&self, file: &'a ResolverFile, span: Span) -> Ctx<'a> {
        let entry =
            self.input
                .lookup
                .innermost_entry(&file.path, span.start_line, Some(span.start_col));
        Ctx {
            file: &file.path,
            from: entry.map(|entry| &entry.symbol),
            scope: entry.map_or("", |entry| entry.base_path.as_str()),
            line: Some(span.start_line),
            col: Some(span.start_col),
        }
    }

    fn add(&self, ctx: &Ctx<'a>, to: &str, kind: ReferenceKind, span: Span) {
        let from = match ctx.from {
            Some(symbol) => symbol.id.clone(),
            None => module_scope_id(ctx.file),
        };
        // Preserve function values as reads, including `return f` inside f. Only self-calls prove recursion.
        let function_value = kind == ReferenceKind::Read
            && ctx
                .from
                .is_some_and(|s| matches!(s.kind, SymbolKind::Function | SymbolKind::Method));
        if from == to && kind != ReferenceKind::Call && !function_value {
            return;
        }
        let key = format!(
            "{from}\0{to}\0{kind}\0{}:{}-{}:{}",
            span.start_line, span.start_col, span.end_line, span.end_col
        );
        if !self.seen_refs.borrow_mut().insert(key) {
            return;
        }
        self.refs.borrow_mut().push(Reference {
            provider: None,
            from,
            to: to.to_string(),
            kind,
            site: Range {
                start_line: span.start_line,
                start_col: Some(span.start_col),
                end_line: span.end_line,
                end_col: Some(span.end_col),
            },
            resolution: Resolution::Heuristic,
        });
    }

    // ── imports ────────────────────────────────────────────────────────────────────────────────────

    fn resolve_binding(&self, file: &'a ResolverFile, binding: &'a ImportBinding) {
        if binding.implicit {
            return;
        }
        let ctx = self.context_at(file, binding.site);
        let entity = self.binding_entity(&file.path, binding, Want::Any, &mut HashSet::new(), 0);
        let kind = if binding.type_only {
            ReferenceKind::TypeRef
        } else {
            ReferenceKind::Import
        };
        self.add_import(&ctx, &entity, kind, binding.site);
    }

    /// The reference of an import or a re-export: to the symbol, or to the first file of the module.
    fn add_import(&self, ctx: &Ctx<'a>, entity: &Entity<'a>, kind: ReferenceKind, site: Span) {
        match entity {
            Entity::Sym(sym) => self.add(ctx, &sym.id, kind, site),
            Entity::Module(files) | Entity::Missing(files) => {
                // TypeScript reads `files[0]!`: neither kind is made with an empty list
                if let Some(first) = files.first() {
                    self.add(ctx, &module_scope_id(first), kind, site);
                }
            }
            Entity::Opaque => {}
        }
    }

    fn resolve_reexport(
        &self,
        file: &'a ResolverFile,
        fact: &'a ExportFact,
        module: &str,
        site: Span,
    ) {
        let ctx = self.context_at(file, site);
        let files = self.modules(&file.path, module);
        if files.is_empty() {
            return;
        }
        let entity = match &fact.imported_name {
            Some(imported_name) if fact.name != "*" => self
                .exported(&files, imported_name, Want::Any, &mut HashSet::new(), 0)
                .unwrap_or(Entity::Missing(files)),
            _ => Entity::Module(files),
        };
        let kind = if fact.type_only {
            ReferenceKind::TypeRef
        } else {
            ReferenceKind::Import
        };
        self.add_import(&ctx, &entity, kind, site);
    }

    /// Repository files a module specifier used in `file` may name (cached).
    fn modules(&self, file: &str, spec: &str) -> Files {
        let key = format!("{file}\0{spec}");
        let cached = self.module_cache.borrow().get(&key).cloned();
        if let Some(files) = cached {
            return files;
        }
        // TypeScript reads `this.files.get(file)!`: every caller passes a file of the input
        let Some(index) = self.file(file) else {
            return Rc::from(Vec::new());
        };
        let mut files = index.file.pack.resolve_module(spec, file, self.input.repo);
        if files.len() > 1 {
            let off: Vec<bool> = files
                .iter()
                .map(|f| self.is_off_by_default(self.file(f).map(|index| index.file)))
                .collect();
            if off.contains(&true) {
                let mut list: Vec<(bool, FilePath)> = off.into_iter().zip(files).collect();
                list.sort_by_key(|(off, _)| *off);
                files = list.into_iter().map(|(_, file)| file).collect();
            }
        }
        let files: Files = Rc::from(files);
        self.module_cache.borrow_mut().insert(key, files.clone());
        files
    }

    /// `LanguagePack::off_by_default`, once per file.
    fn is_off_by_default(&self, file: Option<&'a ResolverFile>) -> bool {
        let Some(file) = file else {
            return false;
        };
        let cached = self.off_cache.borrow().get(file.path.as_str()).copied();
        if let Some(off) = cached {
            return off;
        }
        let off = file.pack.off_by_default(&file.path, self.input.repo);
        self.off_cache.borrow_mut().insert(&file.path, off);
        off
    }

    /// What a binding names. `visited` and `depth` belong to the lookup this is a step of: bindings and star
    /// imports can form cycles (`a` imports `X` from `b`, `b` star-imports `a`), which only the shared `visited`
    /// set cuts. A lookup that starts here uses fresh ones.
    fn binding_entity(
        &self,
        file: &str,
        binding: &ImportBinding,
        want: Want,
        visited: &mut HashSet<String>,
        depth: usize,
    ) -> Entity<'a> {
        let files = self.modules(file, &binding.module);
        if files.is_empty() {
            return Entity::Opaque;
        }
        let Some(imported_name) = &binding.imported_name else {
            return Entity::Module(files);
        };
        if let Some(found) = self.exported(&files, imported_name, want, visited, depth) {
            return found;
        }
        // `from pkg import name` can import the submodule `pkg.name` (Python): the pack knows how to spell it.
        let spec = self.file(file).and_then(|index| {
            index
                .file
                .pack
                .submodule_spec(&binding.module, imported_name)
        });
        match spec.map(|spec| self.modules(file, &spec)) {
            Some(submodule) if !submodule.is_empty() => Entity::Module(submodule),
            _ => Entity::Missing(files),
        }
    }

    /// The entity `files` export under `name`: a top-level symbol, an explicit export (`export { a as b }`,
    /// `export default a`, re-exports), a re-exported import binding, or a star re-export.
    fn exported(
        &self,
        files: &[FilePath],
        name: &str,
        want: Want,
        visited: &mut HashSet<String>,
        depth: usize,
    ) -> Option<Entity<'a>> {
        if depth > 8 {
            return None;
        }
        for path in files {
            if !visited.insert(format!("{path}\0{name}")) {
                continue;
            }
            let Some(index) = self.file(path) else {
                continue;
            };
            if let Some(direct) = self.pick(index.symbols.get(name), want) {
                return Some(Entity::Sym(direct));
            }
            for fact in index.exports_by_name.get(name).into_iter().flatten() {
                if let Some(module) = &fact.module {
                    let targets = self.modules(path, module);
                    if targets.is_empty() {
                        return Some(Entity::Opaque);
                    }
                    let Some(imported_name) = &fact.imported_name else {
                        return Some(Entity::Module(targets));
                    };
                    let found = self.exported(&targets, imported_name, want, visited, depth + 1);
                    if found.is_some() {
                        return found;
                    }
                } else if let Some(local_name) = &fact.local_name {
                    if let Some(local) = self.pick(index.symbols.get(local_name.as_str()), want) {
                        return Some(Entity::Sym(local));
                    }
                    for binding in index
                        .bindings
                        .get(local_name.as_str())
                        .into_iter()
                        .flatten()
                    {
                        let entity =
                            self.binding_entity(path, binding, Want::Any, visited, depth + 1);
                        if !matches!(entity, Entity::Missing(_)) {
                            return Some(entity);
                        }
                    }
                }
            }
            // a plain import is not an export in TS or Go (`import { tm }` for the file's own use, while an
            // `export *` provides another `tm`); in Python it is
            if index.file.pack.imports_reexport() {
                for binding in index.bindings.get(name).into_iter().flatten() {
                    let entity = self.binding_entity(path, binding, Want::Any, visited, depth + 1);
                    if !matches!(entity, Entity::Missing(_)) {
                        return Some(entity);
                    }
                }
            }
            for star in &index.stars {
                // a star always names its module (`star.module!` in TypeScript)
                let Some(module) = &star.module else {
                    continue;
                };
                let targets = self.modules(path, module);
                let found = self.exported(&targets, name, want, visited, depth + 1);
                if found.is_some() {
                    return found;
                }
            }
        }
        None
    }

    fn pick(&self, list: Option<&Vec<Sym<'a>>>, want: Want) -> Option<Sym<'a>> {
        list?.iter().copied().find(|symbol| want.test(symbol))
    }

    // ── names in scope ─────────────────────────────────────────────────────────────────────────────

    /// Enclosing function/namespace scopes of `scope` (pack-space paths), innermost first.
    fn scope_chain(&self, file: &str, scope: &'a str) -> Rc<[&'a str]> {
        let key = format!("{file}\0{scope}");
        let cached = self.chain_cache.borrow().get(&key).cloned();
        if let Some(chain) = cached {
            return chain;
        }
        let mut out: Vec<&'a str> = Vec::new();
        let index = self.file(file);
        let mut s = scope;
        while !s.is_empty() {
            let symbol = index
                .and_then(|index| index.symbols.get(s))
                .and_then(|list| list.first());
            if symbol.is_some_and(|symbol| {
                matches!(
                    symbol.kind,
                    SymbolKind::Function | SymbolKind::Method | SymbolKind::Other
                )
            }) {
                out.push(s);
            }
            s = parent_path_of(s);
        }
        let chain: Rc<[&'a str]> = Rc::from(out);
        self.chain_cache.borrow_mut().insert(key, chain.clone());
        chain
    }

    /// The first symbol at `path` that `want` takes in another file of the scope of `index`.
    ///
    /// TypeScript walks every other file of the scope in the order of `byScope`. `scope_symbols` lists the
    /// files that have a symbol at `path` in that same order, and a file that has none answers nothing, so
    /// the first hit is the same one.
    fn in_other_files(&self, index: &FileIndex<'a>, path: &str, want: Want) -> Option<Sym<'a>> {
        let own = self.files.get(index.file.path.as_str()).copied();
        for &other in self.scope_symbols[index.scope_id].get(path)? {
            // `other === index`: `index` always comes from `files`
            if Some(other) == own {
                continue;
            }
            let found = self.pick(self.file_indexes[other].symbols.get(path), want);
            if found.is_some() {
                return found;
            }
        }
        None
    }

    /// A symbol by pack-space path in `file`, or in its directory/named package when shared.
    fn lookup_path(&self, file: &str, path: &str, want: Want) -> Option<Sym<'a>> {
        let index = self.file(file)?;
        let own = self.pick(index.symbols.get(path), want);
        if own.is_some() || index.file.pack.package_scope() == PackageScope::File {
            return own;
        }
        self.in_other_files(index, path, want)
    }

    /// Resolve a bare name as seen from `scope` in `file`.
    fn lexical(&self, file: &str, name: &str, scope: &'a str, want: Want) -> Option<Entity<'a>> {
        let key = format!("{file}\0{scope}\0{name}\0{}", want.key());
        let cached = self.entity_cache.borrow().get(&key).cloned();
        if let Some(cached) = cached {
            return cached;
        }
        let result = self.lexical_uncached(file, name, scope, want);
        self.entity_cache.borrow_mut().insert(key, result.clone());
        result
    }

    /// A bare name bound locally (`SiteDraft.local`): only a symbol nested in an enclosing function can be meant.
    fn nested(&self, file: &str, name: &str, scope: &'a str, want: Want) -> Option<Sym<'a>> {
        let index = self.file(file)?;
        for s in self.scope_chain(file, scope).iter() {
            let nested = self.pick(index.symbols.get(format!("{s}.{name}").as_str()), want);
            if nested.is_some() {
                return nested;
            }
        }
        None
    }

    fn lexical_uncached(
        &self,
        file: &str,
        name: &str,
        scope: &'a str,
        want: Want,
    ) -> Option<Entity<'a>> {
        let index = self.file(file)?;
        let chain = self.scope_chain(file, scope);
        for s in chain.iter() {
            if let Some(nested) = self.pick(index.symbols.get(format!("{s}.{name}").as_str()), want)
            {
                return Some(Entity::Sym(nested));
            }
        }
        // an import inside an enclosing function (Python: `def templatize(): from .template import templatize`)
        // binds the name there, over the module's own symbol of that name
        let bindings = index.bindings.get(name).map_or(&[][..], Vec::as_slice);
        for binding in bindings {
            let inside = chain.iter().any(|s| {
                index
                    .symbols
                    .get(s)
                    .and_then(|list| list.first())
                    .is_some_and(|symbol| {
                        binding.site.start_line >= symbol.range.start_line
                            && binding.site.start_line <= symbol.range.end_line
                    })
            });
            if inside {
                return Some(self.binding_entity(file, binding, want, &mut HashSet::new(), 0));
            }
        }
        if let Some(top) = self.pick(index.symbols.get(name), want) {
            return Some(Entity::Sym(top));
        }
        if let Some(binding) = bindings.first() {
            return Some(self.binding_entity(file, binding, want, &mut HashSet::new(), 0));
        }
        for star in &index.stars {
            let Some(module) = &star.module else {
                continue;
            };
            let found = self.exported(
                &self.modules(file, module),
                name,
                want,
                &mut HashSet::new(),
                0,
            );
            if found.is_some() {
                return found;
            }
        }
        if index.file.pack.package_scope() != PackageScope::File {
            return self.in_other_files(index, name, want).map(Entity::Sym);
        }
        None
    }

    // ── types, members, bases ──────────────────────────────────────────────────────────────────────

    /// Member `name` of an entity: a child symbol, or an export of a module.
    fn member_of(&self, entity: &Entity<'a>, name: &str, want: Want) -> Option<Entity<'a>> {
        match entity {
            Entity::Sym(sym) => self
                .find_member(sym, name, want, 0, &mut HashSet::new())
                .map(Entity::Sym),
            Entity::Module(files) => self.exported(files, name, want, &mut HashSet::new(), 0),
            _ => Some(Entity::Opaque),
        }
    }

    /// A (possibly dotted) type name as seen from `scope` in `file`. `None`: not found in the repository.
    fn type_entity(&self, type_name: &str, file: &str, scope: &'a str) -> Option<Entity<'a>> {
        let mut parts = type_name.split('.');
        let mut entity = self.lexical(file, parts.next().unwrap_or(""), scope, Want::Type)?;
        for part in parts {
            entity = self.member_of(&entity, part, Want::Type)?;
        }
        Some(entity)
    }

    fn entity_value(&self, entity: Option<&Entity<'a>>, depth: usize) -> Value<'a> {
        match entity {
            None => Value::Unknown,
            Some(Entity::Sym(s)) => {
                if is_type_like(s) {
                    return Value::of(s);
                }
                if s.kind == SymbolKind::Variable {
                    // An object literal / namespace-like variable exposes its members.
                    if self.owners_of_members.contains(s.id.as_str()) {
                        return Value::of(s);
                    }
                    // A module-level variable has the type its own file's facts give it (`bus = EventBus()`), also
                    // when another file uses it (`import { bus }`, `pkg.Default`).
                    let facts = self
                        .file(&s.file)
                        .and_then(|index| index.vars.get(&format!("\0{}", self.base_path(s))));
                    if let Some(facts) = facts {
                        let file: &'a str = &s.file;
                        return self.first_value(
                            facts
                                .iter()
                                .map(|fact| self.fact_value(fact, file, depth))
                                .collect(),
                        );
                    }
                }
                Value::Unknown
            }
            Some(Entity::Module(files)) => Value::Module(files.clone()),
            Some(_) => Value::Opaque,
        }
    }

    /// The value of an expression declared with type `type_name` (relative to `file`/`scope`).
    fn type_value(
        &self,
        type_name: &str,
        file: &str,
        scope: &'a str,
        ctx: Option<&Ctx<'a>>,
    ) -> Value<'a> {
        if type_name == "this" {
            return ctx.map_or(Value::Unknown, |ctx| self.this_value(ctx));
        }
        let Some(entity) = self.type_entity(type_name, file, scope) else {
            return Value::Opaque; // named, but not in the repository: known, external
        };
        match self.entity_value(Some(&entity), 0) {
            Value::Unknown => Value::Opaque,
            value => value,
        }
    }

    /// Immediate base classes / interfaces of a class-like symbol (cached).
    fn bases(&self, sym: Sym<'a>) -> Rc<[Sym<'a>]> {
        let cached = self.bases_cache.borrow().get(sym.id.as_str()).cloned();
        if let Some(cached) = cached {
            return cached;
        }
        let empty: Rc<[Sym<'a>]> = Rc::from(Vec::new());
        self.bases_cache.borrow_mut().insert(&sym.id, empty.clone()); // cycle guard
        let Some(_nested) = self.nest() else {
            return empty;
        };
        let mut out: Vec<Sym<'a>> = Vec::new();
        for BaseSite { ctx, site } in self.base_sites.get(sym.id.as_str()).into_iter().flatten() {
            let found = self.resolve_name(ctx, &site.qualifier, &site.name, Want::Type, None);
            if let Some(found) = found {
                // `out.includes(found)`: one symbol has one id
                if found.id != sym.id && !out.iter().any(|base| base.id == found.id) {
                    out.push(found);
                }
            }
        }
        let out: Rc<[Sym<'a>]> = Rc::from(out);
        self.bases_cache.borrow_mut().insert(&sym.id, out.clone());
        out
    }

    /// Member `name` of a class-like symbol, searching base classes too.
    fn find_member(
        &self,
        sym: Sym<'a>,
        name: &str,
        want: Want,
        depth: usize,
        seen: &mut HashSet<&'a str>,
    ) -> Option<Sym<'a>> {
        if seen.contains(sym.id.as_str()) || depth > MAX_BASE_DEPTH {
            return None;
        }
        seen.insert(&sym.id);
        let own = self.lookup_path(&sym.file, &format!("{}.{name}", self.base_path(sym)), want);
        if own.is_some() {
            return own;
        }
        for base in self.bases(sym).iter() {
            let found = self.find_member(base, name, want, depth + 1, seen);
            if found.is_some() {
                return found;
            }
        }
        None
    }

    /// `find_member` from the class itself: TypeScript's call without `depth` and `seen`.
    fn member(&self, sym: Sym<'a>, name: &str, want: Want) -> Option<Sym<'a>> {
        self.find_member(sym, name, want, 0, &mut HashSet::new())
    }

    /// Pack-space path of a built symbol (without a `~N` duplicate suffix).
    fn base_path(&self, sym: Sym<'a>) -> &'a str {
        match self.input.lookup.entry(&sym.id) {
            Some(entry) => &entry.base_path,
            None => &sym.path,
        }
    }

    // ── receivers ──────────────────────────────────────────────────────────────────────────────────

    /// The class-like container of the enclosing method (`this` / `self` / the receiver).
    fn this_value(&self, ctx: &Ctx<'a>) -> Value<'a> {
        let mut scope = ctx.scope;
        if let Some(from) = ctx.from {
            if is_type_like(from) && from.kind != SymbolKind::Other {
                return Value::of(from);
            }
        }
        while !scope.is_empty() {
            scope = parent_path_of(scope);
            if scope.is_empty() {
                break;
            }
            let Some(symbol) = self.lookup_path(ctx.file, scope, Want::Any) else {
                continue;
            };
            if matches!(symbol.kind, SymbolKind::Function | SymbolKind::Method) {
                continue;
            }
            return Value::of(symbol);
        }
        Value::Unknown
    }

    fn super_value(&self, ctx: &Ctx<'a>) -> Value<'a> {
        let this = self.this_value(ctx);
        let Value::Type { sym, .. } = this else {
            return this;
        };
        let bases = self.bases(sym);
        let Some(base) = bases.first() else {
            return Value::Unknown;
        };
        Value::Type {
            sym: base,
            next: (bases.len() > 1).then(|| Rc::from(&bases[1..])),
        }
    }

    /// Facts about a variable `name` in the scopes enclosing `scope`, innermost scope first (cached).
    fn var_chain(&self, file: &str, scope: &'a str, name: &str) -> Rc<[ScopeFacts<'a>]> {
        let key = format!("{file}\0{scope}\0{name}");
        let cached = self.var_chain_cache.borrow().get(&key).cloned();
        if let Some(chain) = cached {
            return chain;
        }
        let mut found: Vec<ScopeFacts<'a>> = Vec::new();
        if let Some(index) = self.file(file) {
            let mut s = scope;
            loop {
                if let Some(facts) = index.vars.get(&format!("{s}\0{name}")) {
                    found.push(ScopeFacts {
                        facts: facts.clone(),
                        scope: s,
                    });
                }
                if s.is_empty() {
                    break;
                }
                s = parent_path_of(s);
            }
        }
        let chain: Rc<[ScopeFacts<'a>]> = Rc::from(found);
        self.var_chain_cache.borrow_mut().insert(key, chain.clone());
        chain
    }

    /// The facts about the variable `name` that are in scope at the site of `ctx`: those of the innermost
    /// scope that has any visible one and, among them, the ones with the narrowest `visible_in`.
    fn var_facts(&self, ctx: &Ctx<'a>, name: &str) -> Option<ScopeFacts<'a>> {
        for ScopeFacts { facts, scope } in self.var_chain(ctx.file, ctx.scope, name).iter() {
            let visible: Rc<[&'a TypeFact]> = match (ctx.line, ctx.col) {
                (Some(line), Some(col)) => facts
                    .iter()
                    .copied()
                    .filter(|f| {
                        f.visible_in
                            .is_none_or(|span| span_contains(&span, line, col))
                    })
                    .collect(),
                _ => facts.clone(),
            };
            if visible.is_empty() {
                continue;
            }
            if visible.len() == 1 {
                return Some(ScopeFacts {
                    facts: visible,
                    scope,
                });
            }
            // Prefer the narrowest region (an inner callback's parameter over the enclosing function's).
            let mut narrowest: Vec<&'a TypeFact> = Vec::new();
            // `Infinity` is `i64::MAX`: no region has that many lines
            let mut best = i64::MAX;
            for fact in visible.iter().copied() {
                let size = fact
                    .visible_in
                    .map_or(i64::MAX, |span| span.end_line - span.start_line);
                if size < best {
                    best = size;
                    narrowest = vec![fact];
                } else if size == best {
                    narrowest.push(fact);
                }
            }
            return Some(ScopeFacts {
                facts: Rc::from(narrowest),
                scope,
            });
        }
        None
    }

    fn fact_id(&self, fact: &TypeFact) -> usize {
        let mut ids = self.fact_ids.borrow_mut();
        let next = ids.len();
        *ids.entry(fact as *const TypeFact).or_insert(next)
    }

    /// The context of a declaration: its file and the symbol that owns it.
    fn fact_ctx(&self, file: &'a str, scope: &'a str) -> Ctx<'a> {
        Ctx {
            file,
            from: if scope.is_empty() {
                None
            } else {
                self.lookup_path(file, scope, Want::Any)
            },
            scope,
            line: None,
            col: None,
        }
    }

    /// `fact_ctx` positioned where a fact's declaration region starts, so its own receivers resolve in scope.
    fn fact_ctx_for(&self, fact: &'a TypeFact, file: &'a str) -> Ctx<'a> {
        let mut ctx = self.fact_ctx(file, &fact.scope_path);
        if let Some(visible_in) = fact.visible_in {
            ctx.line = Some(visible_in.start_line);
            ctx.col = Some(visible_in.start_col);
        }
        ctx
    }

    /// What a type fact says a name holds (memoised per fact; a fact that depends on itself is unknown).
    fn fact_value(&self, fact: &'a TypeFact, file: &'a str, depth: usize) -> Value<'a> {
        let key = fact as *const TypeFact;
        let cached = self.fact_cache.borrow().get(&key).cloned();
        if let Some(cached) = cached {
            return cached;
        }
        self.fact_cache.borrow_mut().insert(key, Value::Unknown); // cycle guard
        let Some(_nested) = self.nest() else {
            return Value::Unknown;
        };
        let ctx = self.fact_ctx_for(fact, file);
        let mut value = Value::Unknown;
        if let Some(type_name) = &fact.type_name {
            value = self.type_value(type_name, file, &fact.scope_path, Some(&ctx));
        } else if let Some(init_call) = &fact.init_call {
            value = self.call_result(&init_call.qualifier, &init_call.name, &ctx, depth + 1);
        } else if let Some(init_chain) = &fact.init_chain {
            value = self.qualified_value(init_chain, &ctx, depth + 1);
        }
        self.fact_cache.borrow_mut().insert(key, value.clone());
        value
    }

    /// First resolved value among several facts about the same name (locals shadowed in different blocks).
    fn first_value(&self, values: Vec<Value<'a>>) -> Value<'a> {
        let resolved = values
            .iter()
            .position(|v| matches!(v, Value::Type { .. } | Value::Module(_)))
            .or_else(|| values.iter().position(|v| matches!(v, Value::Opaque)));
        match resolved {
            Some(at) => values.into_iter().nth(at).unwrap_or(Value::Unknown),
            None => Value::Unknown,
        }
    }

    /// The value of the receiver expression `qualifier` (see types.rs for the segment syntax).
    fn qualified_value(&self, qualifier: &[String], ctx: &Ctx<'a>, depth: usize) -> Value<'a> {
        let Some(root) = qualifier.first() else {
            return Value::Unknown;
        };
        if depth > MAX_EVAL_DEPTH {
            return Value::Unknown;
        }
        // Receivers repeat a lot (`this.queue`, `e`...); evaluate each once per enclosing scope. A local root
        // is identified by the facts in scope at the site, since two callbacks may declare the same name.
        let local = if is_plain_name(root, b"#@") && root != "this" && root != "super" {
            self.var_facts(ctx, root)
        } else {
            None
        };
        let root_key = match &local {
            Some(local) => {
                let ids: Vec<String> = local
                    .facts
                    .iter()
                    .map(|f| self.fact_id(f).to_string())
                    .collect();
                format!("#{}", ids.join(","))
            }
            None => root.clone(),
        };
        let key = format!(
            "{}\0{}\0{root_key}\u{1}{}",
            ctx.file,
            ctx.scope,
            qualifier[1..].join("\u{1}")
        );
        let cached = self.receiver_cache.borrow().get(&key).cloned();
        if let Some(cached) = cached {
            return cached;
        }
        let Some(_nested) = self.nest() else {
            return Value::Unknown;
        };
        let mut value = self.root_value(root, ctx, depth);
        for segment in &qualifier[1..] {
            if matches!(value, Value::Unknown | Value::Opaque) {
                break;
            }
            value = self.step(&value, segment, depth);
        }
        self.receiver_cache.borrow_mut().insert(key, value.clone());
        value
    }

    fn root_value(&self, segment: &str, ctx: &Ctx<'a>, depth: usize) -> Value<'a> {
        if segment == "this" {
            return self.this_value(ctx);
        }
        if segment == "super" {
            return self.super_value(ctx);
        }
        if let Some(type_name) = segment.strip_prefix(':') {
            return self.type_value(type_name, ctx.file, ctx.scope, Some(ctx));
        }
        if let Some(callee) = segment.strip_suffix("()") {
            return self.call_result(&[], callee, ctx, depth + 1);
        }
        if let Some(local) = self.var_facts(ctx, segment) {
            return self.first_value(
                local
                    .facts
                    .iter()
                    .map(|f| self.fact_value(f, ctx.file, depth))
                    .collect(),
            );
        }
        let entity = self.lexical(ctx.file, segment, ctx.scope, Want::Any);
        self.entity_value(entity.as_ref(), depth)
    }

    /// One `.segment` step from a value; a segment ending in `()` is a call.
    fn step(&self, value: &Value<'a>, segment: &str, depth: usize) -> Value<'a> {
        let (name, is_call) = match segment.strip_suffix("()") {
            Some(name) => (name, true),
            None => (segment, false),
        };
        match value {
            Value::Type { sym, .. } => {
                let member = self.member(sym, name, Want::Any);
                if is_call {
                    return match member {
                        Some(member) => self.return_value(member, Some(value), depth + 1),
                        None => Value::Unknown,
                    };
                }
                if let Some(field) = self.field_value(sym, name, depth, &mut HashSet::new(), 0) {
                    return field;
                }
                match member {
                    Some(member) if is_type_like(member) => Value::of(member),
                    Some(member) => self.return_value(member, Some(value), depth + 1), // a getter
                    None => Value::Unknown,
                }
            }
            Value::Module(files) => {
                let Some(entity) = self.exported(files, name, Want::Any, &mut HashSet::new(), 0)
                else {
                    return Value::Unknown;
                };
                if let (true, Entity::Sym(sym)) = (is_call, &entity) {
                    return self.callable_value(sym, None, depth + 1);
                }
                self.entity_value(Some(&entity), depth)
            }
            _ => value.clone(),
        }
    }

    /// The declared type of field `name` of `sym` (or of its base classes), if any fact says so.
    fn field_value(
        &self,
        sym: Sym<'a>,
        name: &str,
        depth: usize,
        seen: &mut HashSet<&'a str>,
        level: usize,
    ) -> Option<Value<'a>> {
        if seen.contains(sym.id.as_str()) || level > MAX_BASE_DEPTH {
            return None;
        }
        seen.insert(&sym.id);
        let scope = self.base_path(sym);
        let key = format!("{scope}\0{name}");
        // TypeScript lists the file of the symbol and then, for a package-wide pack, every other file of the
        // package, and takes the facts of the first file that has any for this field. `scope_fields` lists the
        // files of the package that have a field fact for this class at all, in the same order, so the first
        // file with facts for the field is the same file.
        let own = self.file(&sym.file);
        let mut paths: Vec<&'a str> = vec![&sym.file];
        if let Some(own) = own {
            if own.file.pack.package_scope() != PackageScope::File {
                for &other in self.scope_fields[own.scope_id]
                    .get(scope)
                    .into_iter()
                    .flatten()
                {
                    let path: &'a str = &self.file_indexes[other].file.path;
                    if path != sym.file {
                        paths.push(path);
                    }
                }
            }
        }
        for path in paths {
            let facts = self.file(path).and_then(|index| index.fields.get(&key));
            if let Some(facts) = facts {
                return Some(
                    self.first_value(
                        facts
                            .iter()
                            .map(|f| self.fact_value(f, path, depth))
                            .collect(),
                    ),
                );
            }
        }
        for base in self.bases(sym).iter() {
            let found = self.field_value(base, name, depth, seen, level + 1);
            if found.is_some() {
                return found;
            }
        }
        None
    }

    /// The value of calling `symbol`: a class gives an instance, functions/methods give their return type.
    fn callable_value(
        &self,
        symbol: Sym<'a>,
        receiver: Option<&Value<'a>>,
        depth: usize,
    ) -> Value<'a> {
        if symbol.kind == SymbolKind::Class {
            return Value::of(symbol);
        }
        self.return_value(symbol, receiver, depth)
    }

    fn return_value(
        &self,
        symbol: Sym<'a>,
        receiver: Option<&Value<'a>>,
        depth: usize,
    ) -> Value<'a> {
        if depth > MAX_EVAL_DEPTH {
            return Value::Unknown;
        }
        if symbol.kind == SymbolKind::Class {
            return Value::of(symbol);
        }
        let scope = self.base_path(symbol);
        let Some(facts) = self
            .file(&symbol.file)
            .and_then(|index| index.returns.get(scope))
        else {
            return Value::Unknown;
        };
        let values = facts
            .iter()
            .map(|fact| {
                if fact.type_name.as_deref() == Some("this") {
                    return receiver.cloned().unwrap_or(Value::Unknown);
                }
                self.fact_value(fact, &symbol.file, depth)
            })
            .collect();
        self.first_value(values)
    }

    /// The value of the call `qualifier.name(...)` evaluated in `ctx`.
    fn call_result(
        &self,
        qualifier: &[String],
        name: &str,
        ctx: &Ctx<'a>,
        depth: usize,
    ) -> Value<'a> {
        if depth > MAX_EVAL_DEPTH {
            return Value::Unknown;
        }
        if qualifier.is_empty() {
            if self.var_facts(ctx, name).is_some() {
                return Value::Opaque; // calling a local callable: its result is not tracked
            }
            return match self.lexical(ctx.file, name, ctx.scope, Want::Call) {
                None => Value::Unknown,
                Some(Entity::Sym(sym)) => self.callable_value(sym, None, depth + 1),
                Some(_) => Value::Opaque,
            };
        }
        let receiver = self.qualified_value(qualifier, ctx, depth + 1);
        match &receiver {
            Value::Type { sym, next } => {
                for sym in std::iter::once(sym).chain(next.iter().flat_map(|next| next.iter())) {
                    if let Some(member) = self.member(sym, name, Want::Call) {
                        return self.callable_value(member, Some(&receiver), depth + 1);
                    }
                }
                Value::Unknown
            }
            Value::Module(files) => {
                match self.exported(files, name, Want::Call, &mut HashSet::new(), 0) {
                    Some(Entity::Sym(sym)) => self.callable_value(sym, None, depth + 1),
                    _ => Value::Unknown,
                }
            }
            _ => receiver,
        }
    }

    // ── sites ──────────────────────────────────────────────────────────────────────────────────────

    fn resolve_site(&self, file: &'a ResolverFile, site: &'a SiteDraft) {
        let ctx = self.context_at(file, site.site);
        if site.kind == SiteKind::Import {
            let files = self.modules(&file.path, &site.name);
            if let Some(first) = files.first() {
                self.add(
                    &ctx,
                    &module_scope_id(first),
                    ReferenceKind::Import,
                    site.site,
                );
            }
            return;
        }
        let want = match site.kind {
            SiteKind::Call => Want::Call,
            SiteKind::Write => Want::Write,
            SiteKind::Read => Want::Read,
            _ => Want::Type,
        };
        // The name-based fallback only applies to calls and writes: a qualified type name is not guessed, and
        // neither is the receiver of a read (there are far more of those than of calls, and no member to check).
        let guess = match site.kind {
            SiteKind::Call | SiteKind::Write => site.qualifier.last().map(String::as_str),
            _ => None,
        };
        let mut target = if site.local && site.qualifier.is_empty() {
            self.nested(&file.path, &site.name, ctx.scope, want)
        } else {
            self.resolve_name(&ctx, &site.qualifier, &site.name, want, guess)
        };
        if target.is_none() && site.kind == SiteKind::TypeRef && !site.qualifier.is_empty() {
            // `Color.Red` in a type position: enum members are not symbols, the enum is the best target.
            if let Value::Type { sym, .. } = self.qualified_value(&site.qualifier, &ctx, 0) {
                if sym.kind == SymbolKind::Enum {
                    target = Some(sym);
                }
            }
        }
        // A function used as a value is a read, not an invocation. Keeping that distinction prevents
        // callback registration and returning a function from inventing call paths or recursion.
        // Re-export chains can also resolve a class, which remains a type reference here.
        let mut kind = match site.kind {
            SiteKind::Call => ReferenceKind::Call,
            SiteKind::Import => ReferenceKind::Import,
            SiteKind::Extends => ReferenceKind::Extends,
            SiteKind::Implements => ReferenceKind::Implements,
            SiteKind::TypeRef => ReferenceKind::TypeRef,
            SiteKind::Write => ReferenceKind::Write,
            SiteKind::Read => ReferenceKind::Read,
        };
        if let Some(found) = target {
            if site.kind == SiteKind::Read && found.kind != SymbolKind::Variable {
                if is_type_like(found) && found.kind != SymbolKind::Other {
                    kind = ReferenceKind::TypeRef;
                } else if !matches!(found.kind, SymbolKind::Function | SymbolKind::Method) {
                    target = None;
                }
            }
        }
        if let Some(target) = target {
            self.add(&ctx, &target.id, kind, site.site);
        }
    }

    /// The symbol `qualifier.name` refers to at `ctx`, if it can be found.
    fn resolve_name(
        &self,
        ctx: &Ctx<'a>,
        qualifier: &[String],
        name: &str,
        want: Want,
        guess: Option<&str>,
    ) -> Option<Sym<'a>> {
        if qualifier.is_empty() {
            return match self.lexical(ctx.file, name, ctx.scope, want)? {
                Entity::Sym(sym) => Some(sym),
                Entity::Module(files) if want == Want::Call => self.module_as_callee(&files, name),
                _ => None,
            };
        }
        let value = self.qualified_value(qualifier, ctx, 0);
        self.terminal(&value, name, want, ctx, guess)
    }

    /// A namespace import used directly as a callee (`const Foo = require("./foo"); new Foo()`): the module's
    /// export is most plausibly the symbol named like the binding, or its default export.
    fn module_as_callee(&self, files: &[FilePath], local_name: &str) -> Option<Sym<'a>> {
        for name in [local_name, "default"] {
            if let Some(Entity::Sym(sym)) =
                self.exported(files, name, Want::Call, &mut HashSet::new(), 0)
            {
                return Some(sym);
            }
        }
        None
    }

    /// Member `name` of a receiver value. `last_segment` enables the name-based fallback for unknown types.
    fn terminal(
        &self,
        value: &Value<'a>,
        name: &str,
        want: Want,
        ctx: &Ctx<'a>,
        last_segment: Option<&str>,
    ) -> Option<Sym<'a>> {
        match value {
            Value::Type { sym, next } => {
                for sym in std::iter::once(sym).chain(next.iter().flat_map(|next| next.iter())) {
                    if want != Want::Read {
                        let member = self.member(sym, name, want);
                        if member.is_some() {
                            return member;
                        }
                        continue;
                    }
                    // The nearest member of that name decides: a property that overrides a base class's attribute
                    // (`@property def name` over `name: str`) is not a variable, and the attribute below it is out of reach.
                    if let Some(member) = self.member(sym, name, Want::Any) {
                        return want.test(member).then_some(member);
                    }
                }
                None
            }
            Value::Module(files) => {
                match self.exported(files, name, want, &mut HashSet::new(), 0) {
                    Some(Entity::Sym(sym)) => Some(sym),
                    _ => None,
                }
            }
            Value::Unknown => self.name_match(last_segment?, name, want, ctx),
            Value::Opaque => None,
        }
    }

    /// `queue.pop()` with an untyped `queue`: the class called `Queue` that has a member `pop`.
    ///
    /// TypeScript looks at every class of that name each time: it asks each for the member and ranks it (the
    /// time grows with the square of the number of same-named classes). Here the first call for a (name,
    /// member, `want`, pack) does that scan and keeps what it found, and every call ranks only the classes that
    /// can rank below 3. The result is the same:
    ///
    /// - `name_match` is only reached from `resolve_site`, after the receiver was evaluated: no `bases` and no
    ///   fact is being computed then. `find_member` of a class reads the symbol tables and `bases`, and a value
    ///   of `bases` never changes once it is stored. So a later scan finds what the first one found, and it
    ///   computes nothing new: every `bases` it reaches was stored by the first one.
    /// - `rank` gives 3 unless the class is in the file of the site, in a file of its scope, in a file one of
    ///   its imports names, or in its directory. `NameMatches` finds the classes in those places.
    /// - Of the found classes only the best rank and the classes that have it decide, not their order.
    fn name_match(
        &self,
        receiver: &str,
        member: &str,
        want: Want,
        ctx: &Ctx<'a>,
    ) -> Option<Sym<'a>> {
        if !is_plain_name(receiver, b"") || receiver == "this" || receiver == "super" {
            return None;
        }
        let site = self.file(ctx.file)?;
        // `object.__new__(cls)`, `tuple.__len__(t)`, `Object.keys(x)`: the language's own types, not a class of ours
        let pack = site.file.pack.id();
        if builtin_receiver(pack, receiver) {
            return None;
        }
        let lower = receiver.to_lowercase();
        let classes = self.classes_by_lower_name.get(&lower)?;
        let key = format!("{lower}\0{member}\0{}\0{pack}", want.key());
        let cached = self.name_match_cache.borrow().get(&key).cloned();
        let matches = match cached {
            Some(matches) => matches,
            None => {
                let mut matches = NameMatches {
                    found: Vec::new(),
                    by_file: HashMap::new(),
                    by_scope: HashMap::new(),
                    by_dir: HashMap::new(),
                };
                for cls in classes {
                    let Some(of_class) = self.file(&cls.file) else {
                        continue;
                    };
                    if of_class.file.pack.id() != pack {
                        continue; // another language
                    }
                    let Some(target) = self.member(cls, member, want) else {
                        continue;
                    };
                    let at = matches.found.len();
                    matches.found.push((cls, target));
                    push_to(&mut matches.by_file, cls.file.as_str(), at);
                    push_to(&mut matches.by_scope, of_class.scope_id, at);
                    push_to(&mut matches.by_dir, dir_of(&cls.file), at);
                }
                let matches = Rc::new(matches);
                self.name_match_cache
                    .borrow_mut()
                    .insert(key, matches.clone());
                matches
            }
        };
        if matches.found.is_empty() {
            return None;
        }
        let imported = self.imported(ctx.file);
        let mut near: Vec<usize> = Vec::new();
        near.extend(matches.by_file.get(ctx.file).into_iter().flatten());
        near.extend(matches.by_scope.get(&site.scope_id).into_iter().flatten());
        near.extend(matches.by_dir.get(dir_of(ctx.file)).into_iter().flatten());
        for file in imported.iter() {
            near.extend(matches.by_file.get(file.as_str()).into_iter().flatten());
        }
        near.sort();
        near.dedup();
        let ranked: Vec<(usize, u8)> = near
            .into_iter()
            .map(|at| (at, self.rank(matches.found[at].0, ctx)))
            .collect();
        // a class anywhere else in the repository is no evidence: in prometheus, 18 of 22 such guesses were an
        // outside type with the same name (protobuf's `dto.Metric`, OTLP's `pmetric.Metric`, `io.Closer`)
        let best = ranked.iter().map(|(_, rank)| *rank).min()?;
        if best >= 3 {
            return None;
        }
        let mut top = ranked.iter().filter(|(_, rank)| *rank == best);
        let (Some((at, _)), None) = (top.next(), top.next()) else {
            return None;
        };
        let target = matches.found[*at].1;
        if let Some(on_name_match) = self.input.on_name_match {
            on_name_match(NameMatchEvent {
                file: ctx.file,
                receiver,
                member,
                target,
            });
        }
        Some(target)
    }

    /// Rust only: every file a binding of `file` names. `rank` asks whether a class is in one of them, once per
    /// class, and TypeScript resolves the bindings again each time.
    fn imported(&self, file: &'a str) -> Rc<HashSet<FilePath>> {
        let cached = self.imported_cache.borrow().get(file).cloned();
        if let Some(imported) = cached {
            return imported;
        }
        let mut imported: HashSet<FilePath> = HashSet::new();
        if let Some(index) = self.file(file) {
            for binding in index.bindings.values().flatten() {
                imported.extend(self.modules(file, &binding.module).iter().cloned());
            }
        }
        let imported = Rc::new(imported);
        self.imported_cache
            .borrow_mut()
            .insert(file, imported.clone());
        imported
    }

    /// Closeness of a candidate class to the site: same file, same package when shared, imported by the file,
    /// same directory for file-scoped languages, then elsewhere (never taken).
    fn rank(&self, cls: Sym<'a>, ctx: &Ctx<'a>) -> u8 {
        if cls.file == ctx.file {
            return 0;
        }
        // TypeScript reads `this.files.get(ctx.file)!`: `name_match` found it before it ranks
        let Some(index) = self.file(ctx.file) else {
            return 3;
        };
        let same_dir = dir_of(&cls.file) == dir_of(ctx.file);
        let same_package = self.file(&cls.file).map(|f| f.scope_id) == Some(index.scope_id);
        let package_wide = index.file.pack.package_scope() != PackageScope::File;
        if same_package && package_wide {
            return 1;
        }
        if self.imported(ctx.file).contains(&cls.file) {
            return if package_wide { 2 } else { 1 };
        }
        if !package_wide && same_dir {
            2
        } else {
            3
        }
    }
}

/// Resolve every site of `input.files` with the heuristics described at the top of this file.
///
/// An `Err` is the `RangeError` TypeScript throws when its stack overflows (`MAX_NESTING`). Call this on a
/// thread with the stack of `parse::PACK_STACK_BYTES`, as the CLI does: the deepest input it answers needs
/// 32 MiB.
pub fn resolve_heuristic(input: &ResolverInput<'_>) -> Result<Vec<Reference>, Error> {
    Resolver::new(*input).run()
}
