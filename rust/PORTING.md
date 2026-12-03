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
- **`xpl doctor`, the `update` check.** It asks the npm registry over HTTPS. Rust needs a TLS client for
  that. Not decided here: whoever ports `doctor` proposes the crate, or the check stays off.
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
