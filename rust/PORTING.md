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

### 9. The explainer model borrows, answers every lookup, and says where TypeScript would overflow

`ExplainerModel<'a>` (model.rs) borrows the `Explainer` and the `IndexModel` it is built from:
`ExplainerModel::new(&explainer, &index)`. Building one cannot fail, on any JSON. Its caches sit behind a
`Mutex`, so a model is `Send + Sync`.

- **Stored entries are `&'a Value`.** `edge`, `concept`, `view`, `tour`, `step` and the lists
  (`stored_edges()`, `concepts()`, `views()`, `tours()`, `groups()`) give the entry as the file holds it
  (Decision 1). The model lists an entry only when it is an object with a string `id`; of two entries with
  one id the lookups give the first and the lists keep both, as in TypeScript. `sequence.rs`, `flow.rs` and
  `levels.rs` take a view as `&Value` for the same reason: `validate` calls them on views it has not
  accepted.
- **A node is a `ModelNode<'a>`, built on each call.** Its computed fields are typed (`id`, `kind`, `label`,
  `parent`, `symbol_kind`, `kind_word`, `stored`, `structural`). What a stored node passes through is read
  by methods that give the value only when it has the type of a valid file: `summary()`, `detail()`,
  `role()`, `tech()`, `opens()`, `sketch()`, `members()`, `anchors()`, `provenance()`, and `entry()` for the
  stored node itself. `to_value()` is the object TypeScript builds, key for key, so
  `node.to_value().get(name)` is TypeScript's `node[name]` for a malformed value. There is no node cache:
  ask `has_node`, `parent`, `element_type` or `label` when you do not need the node.
- **A label that is not a string reads as JavaScript prints it** (`util::js_string`): `label` of a group
  without one is `"undefined"`. `util.rs` also has `js_truthy` and `js_strict_equal` for the places where
  the TypeScript tests a loose value with `if (x)` or `===`.
- **Every lookup returns (Decision 7).** Two stored groups that name each other as `parent` make
  TypeScript's `node`, `hasNode`, `parent`, `element`, `label` and `ancestors` throw
  `RangeError: Maximum call stack size exceeded` for every group whose parent chain runs into the loop. The
  Rust model answers instead: such a group is a node, its parent is the group it names, and `ancestors`
  stops at the first id it has seen. `looping_groups()` lists those groups, and `stack_overflow()` is
  `Some(Error)` with that message when there is one. `validateExplainer` throws on such an explainer, and
  `applyPatch` through it (the CLI prints the message and exits with 1): their ports return
  `model.stack_overflow()` as the error. `deriveGraph` throws only for a view that reaches one of those
  groups: a port that walks some of the nodes checks `looping_groups()` for the ids it looks up. A group
  that is its own parent is no loop in TypeScript either: its parent reads as `repo`.
- **A TypeScript `TypeError` on malformed JSON is an `Err`.** `resolve_frames` and `process_flow` return
  `Result`: a frame that is `null` gives the message TypeScript throws
  (`Cannot read properties of null (reading 'fromStep')`). `frame_arms` returns `Result<_, String>`, where
  `Err` is the text TypeScript returns in place of the list.
- **`apply` can build its model over the explainer it was given.** TypeScript builds it over the working
  copy it changes, but only asks `hasNode` and `parent` about structural ids, which the index answers. A
  model borrows its explainer, so it cannot be built over a value that is being changed.
