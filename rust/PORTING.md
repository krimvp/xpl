# Porting xpl to Rust: the rules

`rust/` holds a port of `@xpl/core`, `@xpl/indexer` and `@xpl/cli`. The viewer stays TypeScript: it runs in
a browser and reads the same files. Until the port replaces the TypeScript CLI, the TypeScript code is **the
oracle**: where this document, a comment or your reading of the code disagrees with what the TypeScript
does when you run it, the TypeScript wins.

The goal is that a user cannot tell which implementation ran: the same files on disk, the same output, the
same exit codes, the same error text.

## Layout

| TypeScript             | Rust                                                                         |
| ---------------------- | ---------------------------------------------------------------------------- |
| `packages/core/src`    | `rust/crates/xpl-core/src` (no filesystem, process, clock or network access) |
| `packages/indexer/src` | `rust/crates/xpl-indexer/src`                                                |
| `packages/cli/src`     | `rust/crates/xpl-cli/src` (binary `xpl`)                                     |
| `packages/*/test`      | `rust/crates/*/tests`                                                        |

One Rust module per TypeScript file, with the same name in snake_case (`index-model.ts` is
`index_model.rs`; `languages/go.ts` next to `languages/go/` is `languages/go/mod.rs`). Function names are
the TypeScript names in snake_case, type names are unchanged. Keep the order of items in a file and carry
over the comments that say why. Someone will read the two files side by side.

The crate boundaries are the package boundaries of `AGENTS.md`: logic goes in the lowest crate that can own
it, and `xpl-core` stays pure.

## What must be identical

1. **Files on disk.** The index (`index-<commit>.json`), explainers, requests, bundles, job and revision
   records. Same field names, same values, same field order, same indentation and trailing newline. A field
   that TypeScript leaves out (`undefined`) is left out (`Option` with `skip_serializing_if`); `null` is
   written only where TypeScript writes `null`.
2. **Hashes and ids.** `hashText` and every id rule. An explainer written by one implementation validates
   under the other.
3. **Positions.** Lines and columns are 1-based and inclusive, and **columns count UTF-16 code units**
   (`schema.ts`, amendment 1). So do `span` offsets and everything else TypeScript computes from a string
   index.
4. **Output.** Standard output and standard error of every command, `--json` output, `--help` text, exit
   codes.
5. **Order.** Every list comes out in the same order.

## JavaScript behaviour the port must reproduce

- **String length and indices are UTF-16.** `s.length`, `s.slice`, `s.indexOf`, `s[i]` count code units.
  Where such a number reaches output (a column, a range, a cut-off length, a padded table, an error
  message), compute it in UTF-16 units. `xpl_core::util` holds the helpers; add to them, do not write a
  second copy.
- **String comparison** (`<`, `cmp` in `util.ts`, default `sort()`) orders by UTF-16 code unit. Use
  `xpl_core::util::cmp`. Byte order of UTF-8 differs for characters above U+FFFF.
- **`Array.prototype.sort` is stable.** Use `sort_by`, never `sort_unstable*`.
- **`Map`, `Set` and object keys iterate in insertion order.** Use `IndexMap` / `IndexSet` (or a `Vec`)
  wherever the order can reach output. A `HashMap` is fine only when it is never iterated. Objects with
  integer-like keys iterate those keys first, in numeric order.
- **`localeCompare`** is `xpl_core::collate::locale_compare`: the ICU `en-US` order, which is what Node
  gives when `LANG` is unset, `C` or `en_US.UTF-8`. It is not the order of `util::cmp`. The TypeScript
  output changes under other locales; the port's does not.
- **Regular expressions.** In JavaScript without the `u` flag, `\d`, `\w` and `\b` are ASCII only; `\s` is
  Unicode white space plus U+FEFF; `.` does not match `\n`, `\r`, U+2028, U+2029. The `regex` crate is
  Unicode by default: write `(?-u:\w)` or an explicit class. Look-behind, look-ahead and back-references
  need `fancy-regex`. Compile each pattern once (`std::sync::LazyLock`).
- **Numbers.** `JSON.stringify(1.0)` writes `1`; serde writes `1.0` for an `f64`. Use integer types for
  whole numbers. Where a fraction is printed (`toFixed`, percentages), reproduce the rounding.
- **`JSON.stringify` drops `undefined`**, keeps `null`, and writes object keys in insertion order. Declare
  struct fields in the order TypeScript writes them; `serde_json` is built with `preserve_order`.
- **`trim()`** removes Unicode white space and line terminators, the same set as Rust's `str::trim` except
  U+FEFF (JavaScript trims it, Rust does not) and U+0085 (Rust trims it, JavaScript does not).
- **Errors.** A thrown `Error` becomes a `Result::Err` with the same message text. No `panic!`, `unwrap` or
  `expect` on anything a user or a file can cause.
- **Async** code becomes plain blocking code. No async runtime.

## Dependencies

Use what the workspace `Cargo.toml` declares. A new crate needs a reason in your report, a look at what it
pulls in, and an exact reason the standard library does not do. No `clap`: `args.ts` is ported by hand, its
help text and error text are part of the output.

Tree-sitter grammars are pinned to the versions of `packages/indexer/package.json`, so both implementations
parse alike.

## Tests

- Port the TypeScript test file of each module you port: `packages/core/test/anchors.test.ts` becomes
  `rust/crates/xpl-core/tests/anchors.rs`, one `#[test]` per `it(...)`, named after it. Assert the same
  literals. Shared helpers (`helpers.ts`) go in `tests/common/mod.rs`.
- A test that only checks TypeScript types has nothing to port. Say so in your report; never drop a
  behaviour test without saying why.
- Fixtures are read from the repository (`fixtures/`, via `env!("CARGO_MANIFEST_DIR")`), never copied and
  never changed.
- Where a function takes and returns JSON, also compare against the TypeScript on real data: call it from
  the main checkout (`cd /home/user/xpl && npx tsx -e '...'`, or
  `node /home/user/xpl/packages/cli/dist/xpl.mjs`), store the result under `tests/golden/` and commit the
  script that made it next to it.
- A test proves something only if it can fail. When you are unsure about an edge case, run the TypeScript.
  Do not guess.

## Checks

From `rust/`: `cargo fmt --all`, `cargo clippy --all-targets -- -D warnings`, `cargo test`. All three pass
before you commit.

## Decisions

Decisions that every module depends on are recorded here by the person who made them.

### 1. The index is typed, an explainer is a JSON document, and typed structs describe a valid entry

**The index** (`SymbolIndex` and everything in it) is strict serde structs, with the fields in the order
the indexer writes them. Only xpl writes an index, so its shape is known. `serde_json::to_string(&index)`
plus `"\n"` gives back the file byte for byte (tested on every fixture and on xpl's own 22 MB index). A key
the structs do not know is dropped on read. `AnalysisReport` and `AnalysisResult` sit in `Ordered<T>`,
which remembers the key order it read, because the indexer writes `resolution` and `diagnostics` at
different positions in different places.

**An explainer** is `Explainer(pub JsonMap)`: the JSON as read. Three facts force this. People and models
write explainers, and a key xpl does not know must survive a read and a write at every depth. The order of
keys in a stored entry depends on its history (a field set later goes last). An invalid explainer must
reach the validator, which reports every problem with its path, where a typed read would stop at the first.

**The typed structs** (`Node`, `Edge`, `GraphView`, `SequenceStep`, `Anchor`, `Tour`, ...) are the shape of
a valid entry, with the fields in the order `applyPatch` writes a new one. Use them to build an entry
(`serde_json::to_value(&node)`) and to read one that has been validated
(`schema::decode::<Node>(&value) -> Option<Node>`). `ExplainerData` is the typed whole
(`Explainer::from_data`, `Explainer::data()`). Do not read an entry into a struct, change it and write it
back: that drops unknown keys and reorders the rest.

**A patch from outside** (a model or the viewer wrote it) is a `serde_json::Value`. The typed patch structs
(`ExplainerPatch`, `PatchNode`, `PatchField<T>` with `Keep` / `Clear` / `Set`) are for Rust code that
writes a patch.

The rule for `validate.rs`, `apply.rs` and every module that changes an explainer: work on `&Value` and
`JsonMap` as the TypeScript works on `unknown` and objects.

- Read a field by name with `value.get(field)`, `util::str_field`, `util::arr`. A dynamic field name
  (`node[field]`) is the same call.
- Set a field with `util::set_field`: an existing key keeps its place, a new key goes last, as an
  assignment does in JavaScript.
- Delete a field with `util::delete_field` (`shift_remove`). Never `Map::remove` or `swap_remove`: they
  move the last key into the hole and change the file. `rust/clippy.toml` rejects both.
- Iterate an object with `util::js_entries` where integer-like keys can occur (JavaScript lists them
  first).
- An object copied from a patch into the explainer (`scope`, `stubs`, `frames`, `arms`, flow links,
  `editor`, layout positions) keeps the key order of the patch: clone the `Value`. Nodes, edges, concepts,
  views, steps, tours and tour steps are created in the order of their struct.
- Write a file with `util::json_stringify_pretty(&value)` plus `"\n"`, which is `JSON.stringify(x, null, 2)`.

A string union is an enum made by `string_enum!` (`as_str`, `parse`, `ALL`, `Display`, serde). A field that
is only ever `true` has the type `True`.

`lib.rs` already re-exports every module of `index.ts`. Add `pub` items to your module; do not edit `lib.rs`.

### 2. Ids and paths are `String`

`FilePath`, `SymbolPath`, `SymbolId`, `Hash` and `ElementId` are aliases of `String`. The TypeScript
builds, cuts and compares them as plain strings everywhere (`id.startsWith("file:")`, `id.slice(4)`), and
most of them arrive from JSON that is not checked yet. A newtype would need a conversion at each of those
places and would catch little. The alias names the meaning in a signature. `ids::parse_id` gives the typed
view (`ParsedId`) where code needs to tell the kinds apart.

### 3. Whole numbers are `i64`, positions in a list are `usize`

Lines, columns, span offsets, counts and depths are `i64`. JavaScript numbers are signed, the TypeScript
subtracts them freely (`line - 1`, `end - start`), and a validator has to see a negative or huge number
from a hand-written file and report it. An unsigned or narrow type would fail the read instead.
`Ref.provider` and other positions in a `Vec` are `usize`. Layout positions and scores are `f64`. A number
kept as `Value` is written as it was read, except that `util::json_stringify*` writes `12.0` as `12`, as
`JSON.stringify` does.

`serde_json` is built with `float_roundtrip`. Without it a fraction can come back one bit off
(`0.9166666666666667` read as `0.9166666666666669`), and a read and a write would change the file.

### 4. UTF-16 helpers live in `util.rs`

Rust strings stay UTF-8. Every position that TypeScript computes from a string index goes through these:
`utf16_len`, `utf16_to_byte`, `byte_to_utf16`, `utf16_slice`, `js_slice` (negative indices, like
`s.slice`), `utf16_index_of`, `utf16_last_index_of`, `utf16_at`. Also in `util.rs`: `cmp` (order by UTF-16
unit), `js_trim`, `js_trim_start`, `js_trim_end`, `is_js_whitespace`, `js_number_to_string`, `json_quote`,
`json_stringify`.

One case cannot be the same: JavaScript can cut a string between the two halves of a surrogate pair, Rust
cannot. A cut inside a pair moves back to the start of that character, so the piece that starts there gets
the whole character and the piece that ends there gets none of it. xpl does not cut there on real input
(columns come from tree-sitter and from line starts).

Each helper is tested against values that Node printed (`tests/golden/cases.json`, section `util`, made by
`tests/golden/golden.mts`). Add a case there when you add a helper.

### 5. Regular expressions: `LazyLock<Regex>` with ASCII classes; glob has its own matcher

A fixed pattern is a `static NAME_RE: LazyLock<Regex>` next to its use, written with ASCII classes
(`[a-z0-9]`, `(?-u:\w)`), as `SLUG_RE` and `STEP_RE` in `ids.rs`. A pattern built from input is compiled
once per input and kept by the caller, never per call in a loop.

`glob.rs` does not use the `regex` crate. `glob_to_reg_exp` returns a `GlobRegExp`: the pattern cut into
pieces and matched over UTF-16 units. The reason is that the JavaScript regex it stands for matches by
UTF-16 unit (`?` is one unit, so half of an emoji) and its `.` stops at four line terminators, and neither
is cheap to get from `regex`. `GlobRegExp::source()` returns the text TypeScript gives to `new RegExp`, for
messages. The matcher agrees with the JavaScript regex on 56 patterns times 65 paths (`cases.json`, section
`glob`). Build a `GlobMatcher` once per pattern list.

### 6. One error type: `xpl_core::Error`

`Error { pub message: String }` is what TypeScript throws as `new Error(message)`. It holds the message and
nothing else, because the message is what the user sees and what both implementations must print alike.
A function that throws in TypeScript returns `Result<T, xpl_core::Error>` (`unpack_index`). There is no
`Result` alias at the crate root, so `Result` always means the standard one. A function that returns
problems as data in TypeScript (`validate`, `applyPatch`, `normalizeElementId`) returns them as data here
too, not as an `Err` of this type. The CLI wraps or converts it as it needs.

### Smaller choices the other modules meet

- `asIndexModel` has no port. A function that takes `SymbolIndex | IndexModel` in TypeScript takes
  `&IndexModel` here. Build the model once (`IndexModel::new(index)`) and pass it down: building it is the
  slow part.
- A default argument is a plain argument in Rust. Several optional arguments are an options struct with
  `Default`, named as in TypeScript (`NormalizeIdOptions`, `DescribeCandidateOptions`).
- A constant record used as a lookup is a function (`ref_to_edge_kind`, `edge_to_ref_kind`,
  `code_language_name`).
- Goldens: `tests/golden/regenerate.sh` builds a fresh index of each fixture with the TypeScript CLI and
  runs `golden.mts` for the expected values. xpl's own index is too big to commit: the script writes it,
  git ignores it, and the tests that need it pass without it. `tests/common/mod.rs` reads all of it
  (`golden_indexes()`, `expected(name)`, `cases(section)`).

### 7. Deep recursion must not abort the process

A stack overflow in JavaScript is a `RangeError` that the TypeScript catches in places (a file with
thousands of nested brackets loses its symbols, the build goes on). In Rust it kills the process. Code that
recurses over input of unbounded depth (syntax trees, group parents, nested JSON) counts its depth and
returns the error the TypeScript reports, or loops instead of recursing. The CLI runs its work on a thread
with a large stack, so ordinary deep code does not get near the limit.

### 8. The review notes

`docs/review-2026-12-03-rust-port-notes.md` lists, with `file:line`, the places where the TypeScript leans
on JavaScript behaviour. Read the part for your package before you port a file.

### 9. The syntax tree: the native tree-sitter runtime, fed UTF-16

TypeScript hands web-tree-sitter a JavaScript string, so every offset and column it reads from a node
counts UTF-16 code units, and the index stores those numbers. The Rust indexer gets the same numbers
without converting any:

- `SyntaxTree::parse` gives the native parser the source as UTF-16 (`Parser::parse_utf16_le`). This is the
  C code web-tree-sitter is compiled from, on the input it gets. A byte offset is then twice the UTF-16
  offset, and `Node` halves it, as web-tree-sitter does.
- `xpl_indexer::syntax::Node` wraps `tree_sitter::Node`. It has the members of web-tree-sitter's `Node`
  that the indexer uses, under snake_case names (the table is at the top of `src/syntax.rs`). `Node` is
  `Copy`; `node.text()` is a slice of the source, not a copy.
- A pack never calls `tree_sitter` itself and never converts a position. `node.start_index()`,
  `node.start_position().column` and `node_span(node, lines)` are the numbers TypeScript sees.

Rejected: parsing UTF-8 and converting every position (a conversion at each of some hundred call sites, and
one forgotten place gives a wrong column only on a line with a non-ASCII character), and running the
`.wasm` grammars in a wasm runtime (a large dependency, to run the same C code more slowly).

Two things web-tree-sitter does that the native API does not are reproduced in `descendants_of_type`: a
node that ends at row 0, column 0 is left out with everything below it, and when `"ERROR"` is one of the
types only error nodes come back.

The runtime is pinned to `tree-sitter = "=0.27.0"`, the release web-tree-sitter 0.27.0 is built from. A
later patch release already answers differently (`has_error` of an `ERROR` leaf). The grammar crates are
pinned to the versions of `packages/indexer/package.json`. Move a pin only together with the npm package,
and run the comparison below.

Proof. `tests/golden/syntax-dump.mts` writes one line per node with what the indexer reads from it: type,
offsets, points, flags, a hash of the text, parent, child counts, siblings, and the answers of
`childForFieldName`, `childrenForFieldName`, `descendantForPosition` and `descendantsOfType`; for Rust,
Ruby and PHP also the matches of the tags query. `tests/syntax.rs` writes the same text with the Rust
layer and compares the SHA-256 per file. Equal on 29 sample files with every grammar and with non-ASCII
text, CRLF, a BOM and syntax errors (1,321 nodes), on the 69 source files of the fixtures (47,198 nodes),
and on 884 files of this repository (3,263,381 nodes; `cargo test -p xpl-indexer --test syntax --
--ignored`, after `regenerate.sh` wrote the list; the test skips a file that changed since).

### 10. A language pack is a `static` that implements `LanguagePack`

- `LanguagePack` (`src/languages/types.rs`) has one method per member of the TypeScript interface. A
  constant member is a method (`id()`, `languages()`, `package_scope()`, `refs()`). An optional member is a
  method with a default that does what a missing member does. `extract` returns `Result`: an `Err` is a
  thrown exception.
- Each pack module holds one `pub static` (`pub static GO_PACK: GoPack = GoPack;`). The registry in
  `languages/mod.rs` lists all seven in TypeScript's order. A pack that is not ported yet is a `NotPorted`
  value under the final name: porting a pack replaces that one line and changes nothing else.
- The rest of the indexer holds a pack as `&'static dyn LanguagePack`. Two packs are the same when their
  `id()` is equal.
- The fact types (`SymbolDraft`, `SiteDraft`, `ImportBinding`, `TypeFact`, `ExportFact`, `FileFacts`,
  `ClassifiedSite`) are serde structs. An optional field is an `Option`. An optional `true` flag is a
  `bool`, and an optional list is a `Vec`: both are left out of the JSON when `false` or empty, as
  TypeScript leaves the key out. So `serde_json::to_value(&facts)` can be compared with what TypeScript's
  `extract` returned, and the extraction cache stores facts as they are.
- A `WeakMap<RepoView, X>` or `WeakMap<Tree, X>` of a pack is `repo.cache()` or `tree.cache()`: a
  `PackCache`, one value per Rust type (`cache.get_or_init(|| X::build(repo))`).
- A pack cannot keep a `Node` in its output: a node borrows the tree. Keep `node.id()` or a `Span`.
- `RepoView` is a trait, `SourceRepoView` (`src/repo.rs`) the one implementation, and a test may write its
  own. Paths are `&str`, as everywhere (Decision 2).

Proof that the types hold what the packs produce: `tests/golden/facts.json` is the output of TypeScript's
`extract` and `classifySite` for 34 files of all seven packs (147 symbols, 129 sites, 106 classified
sites). `tests/golden.rs` reads each into the Rust type and writes it back unchanged. The same holds for
every ts, py, go and java fixture file (72 files, 2,193 sites; `XPL_FACTS_DIR`).

To port a pack on this base:

1. In the pack's module (`src/languages/go/mod.rs`), replace `pub static GO_PACK: super::NotPorted = ...`
   with your type: `pub struct GoPack; pub static GO_PACK: GoPack = GoPack;`, and implement
   `ConfigurationReader` (empty unless the pack reads project configuration) and `LanguagePack` for it.
   Until then the pack handles no language and its files are indexed without symbols.
2. Walk the tree from `ctx.tree.root_node()` with `Node`: `kind()`, `text()`, `children()`,
   `named_children()`, `child_for_field_name("name")`, `descendants_of_type(&["call_expression"])`.
3. A symbol is `SymbolDraft::new(path, kind, node_span(node, ctx.lines))` with the optional fields set
   after; a site is `SiteDraft::new(kind, name, qualifier, node_span(name_node, ctx.lines))`. Spans come
   from `crate::ast` (`node_span`, `span_between`), never from your own arithmetic.
4. Port the pack's TypeScript tests with `common::extract(path, source)`, `common::symbols_of` and
   `common::symbol_lines` (TypeScript's `extract` and `symbolLines` of `helpers.ts`).
5. Compare with TypeScript on real files: `tests/golden/regenerate.sh --facts <dir> <out.json> <pack id>`
   writes, per file, the facts and a `classified` row (`classifySite` at the start of each site). Assert
   `serde_json::to_value(&common::extract(path, source))` equals `common::ts_facts(row["facts"])`, and
   `classify_site` against the rows. Commit the output and the command next to your tests.
6. If your walks recurse once per level of the tree, keep the default `max_tree_depth()` and run deep
   tests with `common::on_big_stack` (Decision 14).

### 11. Text is read as Node reads it

`files::read_utf8` is `String::from_utf8_lossy`: every maximal invalid sequence becomes one U+FFFD and a
leading BOM stays, which is what `buffer.toString("utf8")` and `readFileSync(path, "utf8")` give. It was
compared with Node on 115 byte sequences (truncated and overlong forms, surrogates, bytes above F4).
Every source file, every output of git and every configuration file a pack reads goes through it
(`read_source`, `RepoView::read_text`), so columns and hashes agree with TypeScript on any file.

Lines are `xpl_core::split_lines` (splits on `\n` or `\r\n`; a lone `\r` stays in its line). Columns count
UTF-16 code units of that line. The BOM is part of line 1, as in TypeScript.

File system paths are `&str`, and a failed file operation carries the message Node gives
(`node_fs_error`: `ENOENT: no such file or directory, open '/x/a.ts'`). `node_join` is `path.join` and
`posix_normalize` is `path.posix.normalize`; both were compared with Node on recorded inputs.

### 12. Discovery runs git as TypeScript does, and a signal stops it

- `run_git(cwd, args, &GitOptions)` runs the `git` on the PATH with the same arguments TypeScript passes,
  and gives `None` when git fails, is missing, or writes more than TypeScript's `maxBuffer`. `GitOptions`
  has TypeScript's `args` and `env`. No git library: the output of the real command is the contract.
- Discovery sorts as TypeScript does: `util::cmp` for the files, `locale_compare` where TypeScript calls
  `localeCompare`. The fallback to a directory walk when `git ls-files` fails is silent, as in TypeScript
  (review note A9).
- `AbortSignal` (`src/abort.rs`) is a shared flag with JavaScript's error message. The work checks it where
  TypeScript calls `throwIfAborted()`. One difference: a git command that is running when the signal fires
  runs to its end, and the check after it stops the work. TypeScript kills the command.
- There are no file-system mocks. A test makes a real directory or a real git repository
  (`common::make_repo`).

Compared with TypeScript: the files, languages, exclusion reports, hashes and commit ids of the seven
fixtures and of this repository at a pinned commit, by walk (964 files) and through git (992 files, and
the 120 files of the `packages/indexer` subtree). The repository's HEAD moves, so `regenerate.sh` pins the
commit (`XPL_GOLDEN_COMMIT`), `cases.json` records it, and the test checks that commit out of git into a
temporary directory.

### 13. The extraction cache shares the directory with TypeScript and no entry

Both implementations use `.explainer/cache/extraction-v1/` and the same entry file: `{input, payload,
checksum}`, named by the SHA-256 of `input`, taken only when the stored `input` is exactly the one asked
for. The `input` differs, so neither can ask for the other's entry:

|                 | TypeScript                           | Rust                                         |
| --------------- | ------------------------------------ | -------------------------------------------- |
| `format`        | `xpl-extraction@1`                   | `xpl-extraction-rust@1`                      |
| `revision`      | its own counter                      | its own counter (`EXTRACTION_REVISION`)      |
| what parsed it  | SHA-256 of the two `.wasm` files     | name and version of the two crates           |

Each sees the other's files as entries it did not ask for and leaves them alone. A user can switch
between the two builds in one checkout and both caches stay warm. The reason for the wall: the facts are
equal only once every pack is proven equal, and a cache that hides a difference would be the worst place
to find one. `tests/extraction_cache.rs` plants an entry TypeScript wrote for the same file and checks
that Rust does not read it, extracts afresh, and leaves the file byte for byte.

Bump `EXTRACTION_REVISION` in `src/extraction_cache.rs` when a ported pack's facts change. The crate
versions in the key (`wasm_files::grammar_crate`, `RUNTIME_CRATE`) are checked against `Cargo.lock` by
`tests/base.rs`.

Rust is stricter in one place: a stored payload must deserialize into the type asked for, else it is a
miss. TypeScript takes any JSON (review note A11).

### 14. A deep tree is an error for the file, not a crash

20,000 nested brackets parse into a tree 20,000 levels deep. TypeScript's recursive walks overflow the
JavaScript stack on it; the build catches the `RangeError`, the file loses its symbols and the build goes
on. Measured on Node 22, the depth at which that happens: java about 1,500, the Rust tags query 3,050,
typescript 3,800, python and go 9,500; json, yaml, toml, ruby and php take 20,000.

In Rust:

- Nothing in the base recurses over a tree. `SyntaxTree::max_depth`, `descendants_of_type`,
  `find_syntax_errors` and dropping a tree are loops.
- `parse_file` measures the tree and fails one deeper than the pack's `max_tree_depth()` with the message
  TypeScript reports, `Maximum call stack size exceeded`. The default is `parse::MAX_TREE_DEPTH`, 4,000.
  A pack that bounds its own depth or walks with a loop returns `None` (the config formats).
- A recursive walk of 4,000 levels needs more stack than a default thread has. Whoever runs packs (the
  build, the CLI) does it on a thread of `parse::PACK_STACK_BYTES` (256 MiB, 64 KiB per level). A pack test
  that goes deep uses `common::on_big_stack`.
- Code that parses for itself (a tags provider) calls `parse::check_tree_depth` before a recursive walk.

The limit is not TypeScript's: its own depends on the pack, the Node version and the stack size flag. A
file between the two limits has symbols in one implementation and a warning in the other. No real source
file is near either.

### 15. The `tool` string and the versions say what TypeScript says

An index names what made it (`tool`, the versions of providers). The Rust indexer writes the strings
TypeScript writes, so an index does not differ by who built it: `wasm_files::INDEXER_VERSION`,
`package_version("web-tree-sitter")`, `grammar_wasm(id)` and `RUNTIME_WASM` repeat
`packages/indexer/package.json` (the npm package, its version, the `.wasm` file name). A test compares
them with what TypeScript reads from `package.json`. `grammar_crate(id)` and `RUNTIME_CRATE` name the
Rust crates and are used only in the extraction cache key (Decision 13).

`resolvePackageWasm`, `setWasmDir`, `getWasmDir`, `resolveWasmFile`, `initParser` and `loadedWasmMatches`
have no port: the grammars are linked into the binary, so there is no file to find or to check.
