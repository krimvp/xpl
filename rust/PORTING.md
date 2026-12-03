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
- **`localeCompare`**: read the call site, run it on mixed-case and non-ASCII input, and reproduce what it
  does for the inputs xpl gives it. Say in a comment what you matched.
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
