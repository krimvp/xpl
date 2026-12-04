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
before you commit. `cargo test` needs neither Node nor the TypeScript CLI.

The differential tests (`crates/xpl-cli/tests/differential*.rs`) compare the Rust binary with the TypeScript CLI
and take most of an hour. `cargo test` skips them and says so; `rust/scripts/diff.sh` runs them (it sets
`XPL_DIFF=1`, which a test that runs Node also needs). Run it before you merge a change to what a command prints
or writes.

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

A UTF-16 column costs TypeScript nothing and costs Rust a walk of the line. Where many columns fall on one
line, measure the line once: `normalize_provider` looks columns up in `LineColumns`, a table per line built
on first use, because a minified JSON file puts 2000 keys on one 700 KB line.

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

### 10. The command interface

A command file has the same two parts as in TypeScript, in this order: the spec, then `run`.

```rust
pub fn show_command() -> CommandSpec {
    CommandSpec::new("show", "xpl show <id> [--refs]", "Show a symbol or a file", run)
        .details(["..."])
        .option(OptionDef::boolean("refs", "Also list the references"))
        .option(OptionDef::string("context", "<n>", "Lines of context").short('c'))
        .positional(PositionalSpec::new("id"))
}

pub fn run(ctx: &Ctx, args: &Args) -> CliResult {
    let id = args.positional(0).unwrap_or_default();
    let context = args.int("context")?.unwrap_or(3);
    if ctx.json { ctx.emit(json!({ "id": id })) } else { ctx.out(id) }
    Ok(0)
}
```

- **`CommandSpec`** (`command.rs`) holds what `--help` and `completion` print (`name`, `usage`, `summary`,
  `details`, `options`, `positionals`) and `run: fn(&Ctx, &Args) -> CliResult`. `cli::commands()` is the
  table, in the order of `COMMANDS`. A command that runs another one calls its `run` with
  `Args::new([("out", path.into())], ["map", name])`, as `start` and `update` do in TypeScript.
- **Options** are a list of `OptionDef`, in the order help prints them. `Args` reads them with the methods of
  the TypeScript class: `flag`, `str`, `list`, `int`, `int_bounds` (`int(name, { min, max })`), `choice`,
  and `positional(i)`. `args.rs` is a hand port of the part of `node:util` `parseArgs` the CLI uses; its
  messages are checked against Node in `tests/golden/args.json`.
- **Commands are synchronous.** No async runtime. What TypeScript awaits is a blocking call; what it runs
  beside something else is a thread.
- **One error type, `CliError`** (`errors.rs`), with the three cases `run()` tells apart in TypeScript.
  `CliError::new(message)` is `new CliError`: exit code 1, `.code(n)` and `.extra(key, value)` set the rest.
  `CliError::usage(message)` is `new UsageError`: exit code 2, and the dispatcher adds the usage line.
  `CliError::other(message)` is anything else TypeScript throws (`new Error`, an error of core): exit code
  1, and the `--json` object has `ok` and `error` only. `?` turns an `xpl_core::Error` and an `FsError` into
  `other`, because that is what they are in TypeScript when nobody catches them.
- **File errors.** There is no `From<std::io::Error>`: its text is not Node's. `fsutil::fs_error(&error,
"open", path)` makes an `FsError` with Node's `code` and message (`ENOENT: no such file or directory, open
'/x'`). Where TypeScript catches a file error and writes its own sentence, match on `FsError::code`.
- **Paths are `String`** (Decision 2). `node_path.rs` has `join`, `resolve`, `dirname`, `basename`,
  `relative`, `normalize` with Node's results, checked against Node in `tests/golden/node_path.json`. Do not
  use `std::path` to build a path that is printed or stored: `Path::join` keeps `..`.
- **`Ctx`** (`context.rs`) has the fields of the TypeScript one: `io`, `root`, `cwd`, `env`, `json`,
  `index_option`, and `out`, `warn`, `emit`, `warnings()`. `emit` takes `json!({ ... })` and prints
  `{ ok: true, ...data, warnings? }`. A copy that prints elsewhere (`{ ...ctx, json: false, out, emit }`) is
  `ctx.with_json(false).with_out(..).with_emit(..)`. `RepoEnv` is the same type.

### 11. A command reads the process only through `Io`

Tests run commands in-process, on parallel threads (`tests/common/mod.rs`, `invoke`). So nothing below
`cli::run` may read or change what the whole process shares.

| State             | Rule                                                                                                                                                                                                                  |
| ----------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Working directory | `ctx.cwd`. Never `std::env::current_dir` or `set_current_dir`. A child process gets `.current_dir(..)`.                                                                                                               |
| Environment       | `ctx.env` (an `IndexMap`). Never `std::env::var` or `set_var`. A child process gets its variables from `ctx.env`. Two places read the real environment because TypeScript does: `repo_name.rs` (git) and `XPL_DEBUG`. |
| Output            | `ctx.out`, `ctx.warn`, `ctx.emit`, `ctx.io.err`. Never `println!` or `eprintln!`.                                                                                                                                     |
| Exit code         | `run` returns it. Never `std::process::exit`. `main` exits with what `cli::run` returned.                                                                                                                             |
| Standard input    | `ctx.io.read_stdin` when set (tests), else the stdin of the process, read by `apply`.                                                                                                                                 |
| Terminal          | `ctx.io.is_tty` (is stderr a terminal). Progress stays off without it.                                                                                                                                                |
| Colours           | None. The CLI prints no colour codes, in TypeScript or here.                                                                                                                                                          |
| Signals           | `let watch = ctx.io.watch_signals();` then ask `watch.signal().aborted()`, or sleep in `wait_timeout`.                                                                                                                |

`AbortSignal` is a flag, not an event source: `AbortController::abort` sets it, `AbortSignal::any` joins
several. `watch_signals` is `process.once("SIGINT", stop)` and `process.once("SIGTERM", stop)`: only the
`Io` of the real process installs handlers, for as long as the watch lives, and a second Ctrl+C ends the
process. The `Io` of a test follows `io.signal` alone. Without a watch a signal ends the process at once, as
in Node. The handlers are Unix only; elsewhere Ctrl+C ends the process.

A closed stdout pipe (`xpl ... | head`) ends the process with exit code 0, as `main.ts` does.

### 12. What the binary carries, and where a Rust build answers differently

`packages/cli/build.ts` copies files next to `xpl.mjs`. `crates/xpl-cli/build.rs` compiles them in
(`include_bytes!`), each with its SHA-256, and `embedded.rs` hands them out:

| TypeScript                               | Rust                                                                              |
| ---------------------------------------- | --------------------------------------------------------------------------------- |
| `version` of `packages/cli/package.json` | `embedded::VERSION`, read by `build.rs` from the same file                        |
| `dist/viewer.html`                       | `embedded::viewer_html()`, from `packages/viewer/dist/index.html`                 |
| `dist/skill/code-explainer/**`           | `embedded::skill_files()`, byte for byte                                          |
| `dist/integrity.json`                    | `embedded::files()`: path, SHA-256 and bytes of every file above                  |
| `dist/wasm/*.wasm`, `*-tags.scm`         | Nothing here: `xpl-indexer` compiles its grammars and embeds its own `.scm` files |

The viewer page is the one file that is not in git. `XPL_BUILD_VIEWER_HTML=<file>` names a page built
elsewhere (in a worktree: the one of the main checkout). A **release** build without the page fails with
`build the viewer first: npm run build`, unless `XPL_BUILD_WITHOUT_VIEWER=1`. A **debug** build
(`cargo build`, `cargo test`, `cargo clippy`) goes on without it and prints a warning, so the checks run on
a clone where Node never ran. Tests set `XPL_VIEWER_HTML` to a stub page, as the TypeScript tests do. At run
time `XPL_VIEWER_HTML` wins; else the page inside is used; `viewerHtmlCandidates` and `findViewerHtml` have
no port.

A user can tell a Rust build from the TypeScript one in these places, and nowhere else. `--help` of every
command, `--version` (`0.3.0`) and every error text of the shell are the same bytes (`tests/differential.rs`).

- **`xpl doctor`, the `node` row.** TypeScript prints the Node version. Rust keeps the row and its place:
  `ok required node: not needed (native binary)`, with an empty `recovery`.
- **`xpl doctor`, the `artifact` row.** Same shape, `<version>, <n> files verified in <path>`. The path is
  that of the binary, and `n` counts the embedded files (no `xpl.mjs`, `package.json` or `.wasm`). The check
  hashes the embedded bytes again. Its recovery is `Reinstall xpl.`
- **`xpl doctor`, the `grammars` row.** Same text. `XPL_WASM_DIR` has no effect, so the recovery is
  `Reinstall xpl.`
- **`xpl doctor`, the platform.** The same names as Node: `linux`, `darwin`, `win32`, and `x64`, `arm64`.
- **`xpl doctor`, the `update` check.** The same request and row. It trusts the system's certificates, where
  Node trusts its own list and `NODE_EXTRA_CA_CERTS` (decision 30).
- **`xpl doctor --help`** still says it checks Node. The text changes when a Rust build ships, in both.
- **`xpl skill install`.** The installed `bin/xpl` is a Node script that imports `xpl.mjs`. It cannot start
  a binary. A Rust build writes an `sh` launcher there that runs the binary recorded as `cli` in
  `xpl-install.json` (the running binary), or `XPL_CLI`. `doctor` runs that launcher directly, not with Node.
- **`xpl __smoke`.** The first line is `wasm dir: (built in)`.
- **No viewer page.** A build without one says `the viewer is unavailable: this xpl was built without the
viewer page. Set XPL_VIEWER_HTML=<file>, or run npm run build in the xpl repository and build xpl again`
  (with backticks around the npm command), where TypeScript lists the three files it looked for.
- **`XPL_DEBUG`** prints a Rust backtrace where TypeScript prints a JavaScript stack.
- **A bug.** A panic prints `xpl: <message>` and exits 1, like the `catch` of `main.ts`. A write error on
  stdout other than a closed pipe prints `xpl: <error>` and exits 1; Node prints a stack and exits 1.
- **`parseJson`.** The value is read by `serde_json` and the message is written by a scanner that follows
  V8's (`fsutil.rs`, checked on 156 texts in `tests/golden/json_parse.json`). Three inputs differ: a lone
  surrogate escape (`"\ud800"`) and a number beyond a double (`1e999`) are errors in Rust and values in Node,
  and nesting deeper than 128 is an error in Rust. Half of a surrogate pair inside the text V8 quotes prints
  as U+FFFD.
- **Windows.** `node_path.rs` is the POSIX flavour, and the signal handlers are Unix only. A Windows build
  needs both.

### 13. The big-stack thread

`main` runs `cli::run` on a thread with a 256 MiB stack and exits with the code it returns
(`cli::run_on_big_stack`). The test helper `invoke` does the same, so a test sees the stack of the real
command. Memory is taken only as the stack grows. This does not replace Decision 7: code that recurses over
input still counts its depth. When the thread panics, `main` has already printed `xpl: <message>` and exits
with 1.

### 14. The syntax tree: the native tree-sitter runtime, fed UTF-16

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

### 15. A language pack is a `static` that implements `LanguagePack`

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
   tests with `common::on_big_stack` (Decision 19).

### 16. Text is read as Node reads it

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

### 17. Discovery runs git as TypeScript does, and a signal stops it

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

### 18. The extraction cache shares the directory with TypeScript and no entry

Both implementations use `.explainer/cache/extraction-v1/` and the same entry file: `{input, payload,
checksum}`, named by the SHA-256 of `input`, taken only when the stored `input` is exactly the one asked
for. The `input` differs, so neither can ask for the other's entry:

|                | TypeScript                       | Rust                                    |
| -------------- | -------------------------------- | --------------------------------------- |
| `format`       | `xpl-extraction@1`               | `xpl-extraction-rust@1`                 |
| `revision`     | its own counter                  | its own counter (`EXTRACTION_REVISION`) |
| what parsed it | SHA-256 of the two `.wasm` files | name and version of the two crates      |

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

### 19. A deep tree is an error for the file, not a crash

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

### 20. The `tool` string and the versions say what TypeScript says

An index names what made it (`tool`, the versions of providers). The Rust indexer writes the strings
TypeScript writes, so an index does not differ by who built it: `wasm_files::INDEXER_VERSION`,
`package_version("web-tree-sitter")`, `grammar_wasm(id)` and `RUNTIME_WASM` repeat
`packages/indexer/package.json` (the npm package, its version, the `.wasm` file name). A test compares
them with what TypeScript reads from `package.json`. `grammar_crate(id)` and `RUNTIME_CRATE` name the
Rust crates and are used only in the extraction cache key (Decision 18).

`resolvePackageWasm`, `setWasmDir`, `getWasmDir`, `resolveWasmFile`, `initParser` and `loadedWasmMatches`
have no port: the grammars are linked into the binary, so there is no file to find or to check.

### 21. Source text comes through a `TextCache`; stored anchors, change records and review scopes are JSON

`anchors.rs`, `change.rs`, `review.rs` and `query.rs` read the code an explainer points at. They share these
rules.

- **Reading text.** A reader is a closure: `GetText` is `dyn Fn(&str) -> Option<String>` (the file at the
  head), `GetTextAt` is `dyn Fn(&str, &str) -> Option<String>` (commit, path: the code before a change).
  `None` stands for "not there" and for "the reader threw". Every function takes a `&TextCache`, built with
  `TextCache::new(|file| ...)` or `TextCache::with_text_at(head, base)`. There is no `to_text_cache`: where
  TypeScript accepts a bare `GetText`, write `TextCache::new`. Build one cache for a batch and pass it down:
  it reads each file once and keeps its lines (`SourceText`). A cache is not `Sync`. `analyze_change` alone
  takes `Option<&GetText>`, as TypeScript does.
- **What is stored is `&Value`.** `resolve_with`, `describe_anchor`, `is_base_anchor`, `collect_anchors`,
  `reresolve_explainer`, the lookups of `change.rs` (`changed_file`, `base_file_of`, `describe_no_base`,
  `change_shape_issues`), `review_shape_issues`, `review_fingerprint` and `check_review` run on files nothing
  has checked, so they take the anchor, `explainer.get("change")` or `review.scope` as stored JSON and read
  it with JavaScript's rules. `ChangeEnds` and `ChangedFileFields` let `describe_change`, `has_base_version`
  and their like take the typed record or the JSON.
- **What was checked or just built is typed.** `make_anchor` takes the input as `&Value` (it reports its
  wrong fields itself) and returns `Result<Anchor, String>`: `Err` is TypeScript's `{ ok: false, error }`.
  `analyze_change` and `change_status_of_range` take `ChangeRecord` and `ChangedFile`. A shape check returns
  `Vec<ShapeIssue>` (`path`, `message`).
- **Typed answers do not echo junk.** `ResolvedAnchor`, `AnchorSite` and the entries of `ResolveReport` are
  structs. Where TypeScript copies a malformed value into its answer (a cached range that is text, an
  element id that is a number, `userFields` that is no list), the Rust answer holds the typed reading of it;
  the header of `anchors.rs` lists each case. `review_source_files` returns paths and leaves out entries
  that are no text.
- **`resolve_with`, `resolve_anchor` and `reresolve_explainer` return `Result`** (Decision 9): `Err` is the
  `TypeError` TypeScript throws for an anchor of the head whose `file` is no text, or whose `symbol` is no
  text. `validate` rules such an anchor out before it resolves it, so it can `expect` there; the CLI
  commands that resolve unchecked anchors print the message as TypeScript does.
- **`query` takes JavaScript regular expressions.** `src/query/js_regexp.rs` parses the pattern as V8 does
  and writes it out for the `regex` crate, or for `fancy-regex` when it has a lookaround or a
  backreference. Its header lists what is not covered (a lookbehind without a fixed length, backreferences
  with `ignoreCase`, three V8 backtracking rules); `tests/query.rs` holds the patterns that show each gap.
  The module is private to `query`: `glob.rs` and the fixed patterns of Decision 5 do not use it.
- **`util::js_integer`** reads a whole number from loose JSON as `Number.isInteger` sees it (`2.0` is 2).
- **Goldens of these modules.** `regexp.cases.json` (2234 patterns against V8), `source.cases.json` (small
  worlds, with loose input) and `<name>.source.json` (every fixture index, and the committed explainers of
  the ts, py and go fixtures). `common::golden_sources()` reads the last kind with the texts of the files;
  set `XPL_REPO` to the checkout `regenerate.sh` read to compare xpl's own index as well.

### 22. A graph view is JSON in, a typed graph out; `derive_graph` returns `Result`

`graph.rs` and the modules that read a derived graph (`focus.rs`, `source_files.rs`, `related_files.rs`,
`prune.rs`) share these rules. The header of `graph.rs` has the detail.

- **The view is `&Value`**, as `model.view(id)` returns it and as `levels.rs` takes and returns it. Lint and
  the viewer derive views nothing has checked, so `include`, `hidden`, `edgeKinds`, `excludeFiles`, `stubs`
  and `boxText` are read with JavaScript's rules. To derive a changed view, change the JSON (`set_field`)
  and pass it: there is no typed `GraphView` builder.
- **Options are a struct**: `derive_graph(view, &model, &DeriveOptions { edge_kinds, text })`, and
  `&DeriveOptions::default()` for TypeScript's `deriveGraph(view, model)`. `text` is a `&TextCache`
  (Decision 21); only a `boxText: "members"` view and the word "constant" read it.
- **`derive_graph` returns `Result<DerivedGraph, Error>`.** `Err` carries what TypeScript throws: the
  `RangeError` (`STACK_OVERFLOW_MESSAGE`) for a view that reaches a group whose `parent` chain loops, and
  the `TypeError` for an `edgeKinds` that cannot be iterated, a view that is `null`, or a stored edge whose
  `from` or `to` is no text. Validation reports each of these before it derives, so after a clean
  `validate` a caller can `expect`; a command that derives an unchecked view prints the message.
- **The graph is typed and serialises to TypeScript's object.** `serde_json::to_value(&graph)` has the keys
  TypeScript writes, in its order, for every explainer validation accepts. Write a graph into a bundle or
  into `--json` output that way; do not rebuild it by hand. `DerivedGraph<'a>` borrows from the explainer:
  an edge's `anchors` are `EdgeAnchor::Derived(Anchor)` (computed from the index) or
  `EdgeAnchor::Stored(&Value)` (the stored edge's own, as the file holds them). Use `anchor.file()`,
  `anchor.role()` or `anchor.to_value()` instead of matching.
- **Typed fields do not echo junk** (as in Decision 21). The port decides as TypeScript does which boxes
  and edges there are, their ids, counts and order. A stored edge's `kind` that is no edge kind reads as
  `None`; a `label` or `summary` that is truthy but no text reads as JavaScript prints it; a node's `role`,
  `tech`, `opens` or `summary` of the wrong type is left out.
- **`Representation` answers "which box of this view draws this element".** `Representation::new(&model,
&include)` keeps one memo; ask it for every element of one view. `repr(x, &include, &model)` is
  TypeScript's function and builds a new one per call: do not call it in a loop over references.
- **View edits return `Cow<Value>`**: `expand_stub`, `drill_in`, `collapse`. `Cow::Borrowed` is "TypeScript
  returned the view it was given" (the viewer compares by identity). `default_include(root, depth, &model)`
  takes the depth as `Option<f64>`, the number as stored.
- **Ids are the test.** Edge ids (`edge:<kind>:<from>-><to>`), ghost ids and stub ids are compared with
  TypeScript character for character in `graph.cases.json` and `<name>.graph.json`; anything that stores or
  prints one can rely on that.

### 23. A command gets the repository and the index from `repo.rs`

`outline`, `show`, `refs` and `search` are the pattern for every command that reads code.

```rust
pub fn run(ctx: &Ctx, args: &Args) -> CliResult {
    let ws = open_workspace(ctx, OpenOptions::default())?;       // openWorkspace(ctx)
    let target = resolve_target(&ws.model, args.positional(0).unwrap_or_default())?;
    let text = ws.texts().lines("src/a.ts");                      // ws.texts.lines(file)
    ...
}
```

- **`open_workspace(env, OpenOptions { .. })`** is `openWorkspace(env, opts)`: it picks the index file
  (`--index`, the guide's own, the one of the current commit id, the newest), checks it against the working
  tree and warns, in the words and the order of TypeScript. `OpenOptions::default()` is `{}`; set the fields
  TypeScript sets (`explainer`, `require_fresh_index`, `skip_freshness_check`, `defer_stale_warning`,
  `skip_explainer_index`, `tree`).
- **`Workspace`** has `root`, `index_file`, `index_rel`, `stale`, and `model: Arc<IndexModel>`. Pass
  `&ws.model` to core; `ws.index()` is `ws.index` and `ws.texts()` is `ws.texts`, the `TextCache` of the
  working tree (Decision 21). `ws.tree` is the `WorkingTree`: `commit()` and `file_hashes()` are computed
  once and return `CliResult`, because they run git and read files.
- **An index file is read typed**, once per process and file state (`load_index_file`, a cache of six).
  One answer differs from TypeScript: a file with the right `schema` whose `files`, `symbols` or `refs` are
  missing or of another type is refused with "is not a complete xpl symbol index (...)". TypeScript reads it
  as it is and fails later with a `TypeError`, or prints `undefined`.
- **Guides**: `load_explainer(env, name)` returns a `LoadedExplainer` (`abs`, `rel`, `name`, `explainer`);
  `load_read_explainer(ctx, name, command)` is the one for a command whose guide argument is optional.
- **Targets**: `resolve_target(&model, input)` returns `Target::{Repo, Dir, File, Symbol}`, which borrow the
  file and the symbol from the model; `resolve_target_of` takes the symbol kinds a command accepts.
  `describe_target` is the header line of `show`.
- **Words**: `format.rs` has `plural`, `plural_many`, `with_article`, `range_text`, `lines_text`,
  `list_text`, `truncate`, `format_bytes`. `head_units(text, n)` cuts at UTF-16 units and, like Node's
  output, turns half a surrogate pair into U+FFFD.
- **Git**: `git.rs` runs `git` with the arguments of `git.ts`, as a list, never through a shell.
  `capture_index_inputs` (indexer) and `scip_artifact_provider` are signatures that return an error until
  the index build is ported; `staleness_of` reaches the first one only while a watch service is running.
- **Tests** start from an index the Rust CLI builds: `common::indexed_copy(fixture)`, `index_dir(dir)`,
  `build_index(dir, more)`. `xpl_ts(dir, argv)` runs the TypeScript CLI, for the differential tests only.
  `tests/differential_commands.rs` compares the two binaries on command lines it derives from each index:
  add the command lines of a new read-only command there (`XPL_DIFF_ONLY=ts-jobrunner` runs one directory).

### 24. Focus, related files, source files and pruning take the model and return `Result`

`focus.rs`, `related_files.rs`, `source_files.rs` and `prune.rs` follow Decision 22; these are the shapes
their callers (validate, lint, bundle, the viewer's data) pass and get.

- **`Err` is what TypeScript throws** on an explainer validation would reject: the `RangeError` for a group
  whose `parent` chain loops, and the `TypeError`s of junk (an edge end, a `via` hop or a concept's `related`
  entry that is no text, an edge's `anchors` that is no list). After a clean `validate` a caller can `expect`.
- **Options are structs with `Default`**: `FocusOptions { derived_edges }` (from `derived_edge_map(&graph)`;
  pass it whenever a view's graph is at hand, or every derived edge rescans the index's references),
  `ReferencedFilesOptions { stubs }`, `PruneOptions { files, explainer, both_ends }`. `related_files(ids,
&model, extra_focus)` takes TypeScript's optional third argument as a slice (`&[]` for none).
- **`prune_index` takes the `IndexModel`** and returns `PruneResult { index: Cow<SymbolIndex>, .. }`:
  `Cow::Borrowed` is "nothing to drop, the input itself". Serialise `result.index` as it is: its keys are the
  indexer's, with `pruned` last.
- **A `FocusRange` and a `RelatedFileSet` are typed** and serialise to TypeScript's objects for every
  explainer validation accepts; a range's keys are always `startLine, startCol, endLine, endCol` (TypeScript
  copies the order of the range it read). Junk in a stored anchor or edge reads as the module headers say.
- **Ids are passed as `&[impl AsRef<str>]`**; an id that is no text is never passed (TypeScript skips it).
  `build_reverse_index` returns a `ReverseIndex`; ask it with `lookup(file, line)`.

### 25. `validate_explainer` returns `Result<Vec<Issue>, Error>`; the options are a struct

`validate.rs` follows Decisions 7, 9 and 21. What `applyPatch`, lint, readiness and the CLI need to know:

- **The call.** `validate_explainer(&explainer, &index_model, &texts, &ValidateOptions { mode, assume_ids })`.
  `mode: None` is strict, as TypeScript's default; `assume_ids` is TypeScript's `assumeIds`, in the order
  the caller adds them (they become suggestions in that order). `validate_json(&value, ...)` takes a value
  that may not be an object and answers TypeScript's one issue for it.
- **`Err` is what TypeScript throws** instead of returning issues: the `RangeError` for a group whose
  `parent` chain loops (`ExplainerModel::stack_overflow`), and the `TypeError` for an edge with `via` whose
  `id` is no text, a flow or sequence view with `steps` whose `id` is no text, a flow step that compares a
  participant that is no text, and a `null` frame. The validate.rs header lists them. TypeScript's
  `applyPatch` and `xpl validate` let the throw through, so a port passes the `Err` on (`?`) and the CLI
  prints its message.
- **Issues are typed and serialise to TypeScript's objects**, keys in its order (`severity`, `path`,
  `elementId`, `message`, `code`, `userLocked`). Print or write them with `serde_json`.
- **Comparison with TypeScript.** `tests/golden/validate.cases.json` records every call of
  `validateExplainer` that the unit tests of core make (golden.mts runs them with the function wrapped), with
  the index, options and texts it read, so the port of a test that validates through `applyPatch` can check
  the issues of each call (`tests/validate_waiting.rs`). `<name>.validate.json` holds the committed
  explainers and thousands of one-field mutations of them.

### 26. Lint returns `Result`, and a finding serialises to TypeScript's object

`lint.rs` is TypeScript's `lint.ts`. The readiness check and the CLI's `xpl lint` read it this way.

- **`lint_explainer(&explainer, Option<&ExplainerModel>)` returns `Result<LintResult, Error>`.** `Err`
  carries what TypeScript throws on an explainer that validation would reject: `code_focus` on groups whose
  members loop, `live.rs` (`unassigned_files`, `removed_boxes` and the rest of the design checks) on a box id
  that is no text, a `nodes` that is no list or a malformed change record, and the `TypeError` of a text that
  holds lint's own placeholder characters (U+E000, a number, U+E001) for a code span that is not there. A
  command that lints an unchecked explainer prints the message, as the TypeScript CLI does.
- **Write a finding with `serde_json::to_value`.** `LintFinding` has the keys TypeScript writes, in its order.
  `view_after_field` exists only for that order (a frame inside a view and `tour-covers-map` put `view`
  after `field`); do not set it by hand.
- **Rules are a `LintRule` enum**, serialised as their codes (`"todo-left"`). `lint_rule_name(rule)` is
  `LINT_RULES[rule]`. `LINT_LIMITS`, `FILLER_WORDS`, `TOOL_WORDS`, `ABSOLUTE_WORDS` and `ABSOLUTE_IDIOMS`
  keep TypeScript's order; `filler_hint(word)` and `tool_word_hint(word)` look a word up.
- **Quotes cut before a surrogate pair** (Decision 4). Where TypeScript cuts inside one, its quote ends in
  half a character and Rust's is one character shorter; the golden test marks those answers `lossy`.

### 27. `apply_patch` returns `Result<ApplyResult, Error>`; the caller writes `result.explainer` itself

`apply.rs` follows Decisions 1, 9, 21 and 25. What the CLI (`xpl apply`, `draft`, `lint`, `revise`, `live`,
the server) and `user_edits.rs` need to know:

- **The call.** `apply_patch(&explainer, &patch, &index_model, &texts, &ApplyOptions { actor })`. The
  explainer is the document as read (`Explainer`), the patch the parsed JSON as sent (`serde_json::Value`, any
  value: a patch that is no object gets TypeScript's issue). `actor` is `Actor::Llm` or `Actor::User`
  (`Actor::parse` reads the `--actor` text); TypeScript's issue for any other actor has no port. The model
  is built from the index once (`IndexModel::new`): TypeScript's raw `SymbolIndex` overload has no port.
- **`Err` is what TypeScript throws**: every `Err` of `validate_explainer` (Decision 25), and V8's
  `TypeError`s for the malformed stored lists and patch field names the apply.rs header lists (review notes
  C4 and C8). TypeScript's callers let the throw through, so pass it on with `?` and print its message.
- **`ApplyResult { ok, explainer, issues, changed }`.** On `ok: false` nothing is applied: `explainer` is a
  copy of the input and `changed` is empty. `issues` serialise as Decision 25 says. A result that is `ok`
  with nothing in `changed` and an issue with `code: protected` is the refusal `xpl apply` turns into
  exit 1; with no protected issue it is "no changes".
- **Writing it.** Write only when `ok`, `changed` is not empty and it is not a dry run, as
  `util::json_stringify_pretty(&result.explainer.into_value())` followed by `"\n"`: TypeScript's
  `jsonFile`, byte for byte, keys in the order TypeScript creates them.
- **Comparison with TypeScript.** `tests/golden/apply.cases.json` records every call of `applyPatch` and
  `applyUserEdits` that the unit tests of core make and a sample of those of the CLI and the viewer
  (`apply.all.json`, git-ignored, holds them all), each with the explainer, the input, the index, the actor
  and the texts it read, and the result; `<name>.apply.json` holds patches of every kind on the committed
  explainers. A port of a CLI test that applies a patch can replay its calls with `recorded_applies` and
  `apply_answer` (tests/common).

### 28. A bundle is a `JsonMap`; readiness and the bundle data are functions with option structs

`readiness.rs` and `bundle.rs` in core, and `readiness.rs`, `bundle_data.rs` and `guide_library.rs` in the CLI.
What `xpl bundle`, `xpl view`, `stage.rs` and `server.rs` need to know:

- **`ViewerBundle` and `GuideSnapshot` are `JsonMap`s**, keys in TypeScript's order. Build one with
  `make_bundle(BundleParts { explainer, index, files, base_files, mode, tour, server })` (`index` is
  `serde_json::to_value(&*embedded.index)`), then insert what bundle.ts adds after it, in its order:
  `sourceWarning`, `exportInfo` (`{ status, report }`), `guideId`, `guides`. Source texts are a `JsonMap` of
  strings, so `json_stringify` writes integer-like paths first, as JavaScript does.
- **Write a page with `inject_bundle(html, &bundle, &SerializeOptions { pack_index: true })`**, or the
  script text with `serialize_bundle`. Read one with `fsutil::parse_json(text, ..)` and then
  `parse_bundle_value`: `parse_bundle(text)` gives serde's message for text that is not JSON.
- **Readiness:** `check_readiness(&explainer, &index_model, &texts, &ReadinessOptions { scope,
source_warning, decision_note, require_review })` returns `Result<ReadinessReport, Error>`; `Err` is what
  TypeScript throws. `workspace_readiness(env, &loaded, note, require_review)` is the CLI's adapter: it
  returns `WorkspaceReadiness { ws, explainer, drift, report }`, `explainer` with fresh anchors. An empty
  `--note` counts as none. `describe_readiness(&report)` is the text.
- **Bundle data:** `collect_files(&CollectOptions { choice, boundary_max, .. CollectOptions::new(root,
&model, texts, &explainer) })` (`new` holds TypeScript's defaults: measured, with stubs) and
  `embed_index(&EmbedOptions { .. })` return `Result`. `embed_index` borrows the index when nothing is
  pruned (`Cow`). `collect_base_files` reads `loaded.explainer` in bundle.ts and the fresh one in
  stage.ts and guide-library.ts: keep each caller's choice. `Drift`, `Boundary`, `ChangedSelection` and
  `EmbeddedCount` serialise to the objects `--json` prints.
- **The library:** `local_guide_catalog(env)` returns `LocalGuideCatalog { guides, errors }`, which
  serialises to the `/api/guides` and `xpl guides --json` objects. `guide_snapshot(env, &loaded,
&SnapshotOptions { draft, choice, index_choice, boundary_max, note, require_review })` returns the
  snapshot or the `CliError` with `readiness` in its extra fields. `LIBRARY_MAX_GUIDES` and
  `LIBRARY_MAX_BYTES` are `usize`; count a snapshot's bytes with `json_stringify(..).len()`.
- **Comparison with TypeScript.** `tests/differential_ready.rs` (xpl-cli) builds each guide's bundle the way
  bundle.ts does and compares its script text with the page of TypeScript's `xpl bundle --draft`, byte for
  byte: copy its `rust_bundle` when porting the command.

### 29. A draft's patch is a `serde_json::Value` in TypeScript's key order

`xpl draft` prints the patch, so `draft.rs` builds it by hand as JSON (`json!` keeps the order written, through
`preserve_order`), not from the typed patch structs, whose keys come in another order. The other draft modules
(draft-class, data, map, states) and `commands/draft.rs` do the same:

- **The input is `DraftInput { explainer, model, texts, commits }`**, the answer a `Draft { kind, patch, notes,
entry }`. `Err` is what TypeScript throws (a `null` view, `draftPath` with no entries); the command prints its
  message.
- **Anchors are `AnchorInput` while they are worked on**, and `anchor_value` writes them (`file, symbol, at,
span, role`, the keys that are set). Tour steps come from `tour_step`, new ids from `FreeIds`, notes from
  `note`, `todo` and `tick`: they hold the texts TypeScript prints.
- **Comparison with TypeScript.** `tests/golden/draft.mts` records the calls and answers per corpus, and
  `tests/draft_golden.rs` replays them and compares the printed patches as text.

### 30. doctor's update check uses `ureq` with rustls and the system's certificates

`xpl doctor` asks `https://registry.npmjs.org/@krimvp%2Fxpl/latest` for the latest version, as TypeScript does.
The standard library has no TLS, so `xpl-cli` depends on `ureq` 3: blocking (no async runtime), without its
default features (no gzip), with `rustls` (ring) and `platform-verifier`. The release binary grows by 2.1 MiB
(24,400,080 to 26,596,880 bytes).

- **Certificates.** The system's store, through rustls-platform-verifier; on Linux it reads `SSL_CERT_FILE` and
  `SSL_CERT_DIR`. Node trusts its own Mozilla list plus `NODE_EXTRA_CA_CERTS`. Both accept the registry's
  public certificate. The `rustls` feature also links webpki-roots, which the check does not use: the other way
  to get ring, `rustls-no-provider` with a provider passed in, goes through an API ureq does not keep stable.
- **No proxy.** Node 22's `fetch` ignores `HTTPS_PROXY` (it reads it only with `NODE_USE_ENV_PROXY=1`), so the
  agent is built with `proxy(None)`: behind a proxy with no direct route, both print no `update` row. ureq would
  otherwise read the variables from the process, past `Ctx` (decision 11).
- **The rest is TypeScript's.** One timeout of 1.5 s for the whole exchange, redirects and body included.
  `XPL_NO_UPDATE_CHECK=1` skips the request. Any error, a status outside 2xx, or a `version` that is not text
  gives no row; `compare_versions` (already in `doctor.rs` for the skill check) decides whether it is newer.
- **Tests.** TypeScript stubs `fetch`. Rust adds no seam for a test, so that test stays ignored, the other
  `doctor` tests set `XPL_NO_UPDATE_CHECK=1` (offline, as TypeScript's stub makes them), and `compare_versions`
  has a unit test in `doctor.rs`.

### 31. Writes to a guide and to the request store go through `apply.rs` and `requests.rs`

`commands/apply.rs`, `requests.rs`, `revision.rs` and `answers.rs` in the CLI. What `jobs.rs`, `server.rs`,
`live` and `draft` need to know:

- **A guide is changed under its lock.** `with_locked_explainer(ctx, name, |loaded, save| ..)` takes the file
  lock of apply.ts, loads the guide and hands over `save`, which writes `explainer_file(&next)` atomically.
  Write a guide no other way, or two writers can lose an edit that TypeScript keeps. `read_patch(ctx, source,
arg)` reads a patch file or `-` as apply.ts does.
- **The request store is changed only by `import_requests`, `append_request`, `record_outcomes` and
  `record_answer`.** Each takes the repository lock, reads the store, merges, checks and writes it atomically.
  `read_requests(root)` returns the requests and the error TypeScript would throw, without throwing.
- **A `Hook` stands where TypeScript awaits a callback.** `before_publish` and the like are `Option<Hook>`, a
  `&mut dyn FnMut() -> CliResult<()>`; an `Err` is a throw. A test that spies on `fs.promises.rename` in
  TypeScript passes a failing hook instead; where no hook reaches the spied call, the test stays ignored.
- **Revisions.** `select_revision(ctx, name, ids, include, service_job)` and `continue_revision(ctx, name,
run_id, RevisionAction { proposal, decisions, accept, review_token, assert_current, service_job })` return
  `RevisionReview { data, issues, readiness }`; `data` is the JSON revise.ts prints. A service job passes its
  id and the guard that throws once the job is no longer current (`AssertCurrent`). `revision_status(ctx,
run_id)` is the status of a run, or `None`.
- **Answers.** `select_answer(ctx, name, request_id)` returns the `AnswerInput` the answer job reads
  (`to_value()` is its JSON), and `answer_context_reason` says why a stored answer no longer fits its guide.
- **Time and ids.** `iso_now()`, `iso_string(millis)` and `random_uuid()` give `Date.toISOString` and
  `crypto.randomUUID` text. The differential tests replace v4 UUIDs and today's times before they compare.

### 32. `xpl pr create` and `finish` run the installed launcher directly

Decision 12 makes `bin/xpl` of a Rust build an `sh` launcher. `pr-creation.ts` runs that file with
`process.execPath`, so a Rust build runs it directly (`pr_creation::installed_command`), as `doctor` does. A
user sees it in two places, and the differential test (`tests/differential_stage_pr.rs`) replaces both:

- **The handoff.** `command` in `handoff.json` and the printed `invocation` start with the launcher, with no
  Node path before it.
- **A failed installed command** reads `<launcher> <subcommand> failed: …` where TypeScript writes
  `<node> <launcher> failed: …`.

Whoever ports a caller of the installed skill does the same: run `bin/xpl` itself, never with a Node path.

### 33. The server is `std::net`; child processes start from the binary itself

`server.rs`, `jobs.rs`, `claude_runner.rs`, `commands/service.rs` and `commands/view.rs` in the CLI.

- **The HTTP server is `std::net` with a small HTTP/1.1 reader**, one thread per connection. It writes what
  Node's `http` module writes: the handler's headers, then `Date`, `Connection: keep-alive` and
  `Keep-Alive: timeout=5`; Node's raw `400 Bad Request` for a request it cannot parse; a lingering close after
  `Connection: close`. `RequestUrl` parses a target as WHATWG `URL` does. The only new dependency is `sha1`,
  for the `/api/explainer` ETag. `server::fetch` is the client `xpl service` uses to reach its own server.
- **`start_view_server(ViewServerOptions)` returns a `ViewServer`** with `url`, `port` and `close()`. A command
  hands it to `ctx.io.on_server` (tests reach the server through it, as `invoke`'s `onServer` does).
- **Claude runs under the xpl binary itself**: `run_claude` starts `xpl --xpl-claude-launcher -- <claude args>`
  in its own process group, which starts `claude` and reports its exit code on fd 3, as the Node launcher
  does. So `claude` gets the same argv, env and group as under TypeScript, and no Node is needed. `main.rs`
  checks for the flag before anything else. A program that links `xpl_cli` but is not the xpl binary (a test
  binary) names it once with `claude_runner::set_launcher_program(path)`.
- **`xpl service start` in the background** starts the binary again with `NODE_CHANNEL_FD=3` and waits for
  the line `{"type":"xpl-service-ready"}` on that fd, the message Node's IPC channel carries in TypeScript.
  The child removes the variable from its env, as Node does.
- **Jobs are a raw `JsonMap` ledger** (`.explainer/service/jobs.json`), changed under `with_repository_lock`,
  so a record keeps TypeScript's keys and order.
