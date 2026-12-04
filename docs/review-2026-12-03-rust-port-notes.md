# Notes for the port to Rust, from the review of 2026-12-03

This is the reference part of the [review of 2026-12-03](review-2026-12-03.md): what the four reviewers wrote
down for the people who port core, the indexer and the CLI to Rust. It covers `main` at `569f0b9`. The four
reports are merged here and the overlap between them is removed; no fact was left out on purpose.

How to read it:

- A path that starts with `core/`, `indexer/`, `cli/` or `viewer/` is under `packages/`; every other path is
  from the repository root. `` `core/src/lint.ts:552,553,607` `` means lines 552, 553 and 607 of that file.
- "Verified" means a reviewer ran it (Node 22, Linux) and saw the result. Anything else was read from the
  code.
- Ids such as I2 or L4 are findings of the review.
- Where two reports disagreed, or this record checked a claim again, the text says so.

Contents: 1 rules that hold everywhere, 2 core, 3 indexer, 4 CLI, 5 the viewer's contract, 6 findings to
settle before the port.

**The first decision.** The viewer runs core in the browser: its page needs 31 of core's 37 modules, about
16,500 of 18,700 lines (section 5.1). So `@xpl/core` cannot be "ported and removed". Either the Rust core is
compiled to WebAssembly and loaded by the single-file page, or two implementations of the same rules exist and
must agree byte for byte on hashes, fingerprints, ids, sort order and graph derivation (section 5.5). Every
rule in section 1 matters twice in the second case.

## 1. Rules that hold everywhere

### 1.1 Strings are UTF-16: columns, lengths, slices

A JS string is a sequence of UTF-16 code units. A Rust `str` is UTF-8 bytes. Every length, index and column
below is in UTF-16 units today.

**The contract.** `Range.startCol` and `endCol` are 1-based, inclusive, and count UTF-16 code units
(`core/src/schema.ts:72-84`). Lines are 1-based and inclusive. `SourceHit.range` is documented as "inclusive
UTF-16 columns" (`core/src/query.ts:58,230-236`). The viewer needs UTF-16 columns for CodeMirror and validates
a link's range against `string.length` of each line (`viewer/src/store.ts:866-902`); its `range` URL parameter
uses the same unit. A hash covers whole lines.

**Spans are line offsets.** The CLI report asks whether the 0-based offsets that `show`, `anchors` and
`search` print, and that spans store, count UTF-16 units. They do not count characters at all: `Anchor.span`
is `{from, to}` in lines relative to the symbol's first line (`core/src/schema.ts:284-310`), or to line 1 of
the file for a file-relative span. Only `Range` columns are in UTF-16 units. A port that gets columns wrong
breaks every reference on a line with non-ASCII text before the position; spans are not affected.

**Limits counted in UTF-16 units** (the number is also in the message):

- `core/src/validate.ts:232-235` (audience 120); `core/src/user-edits.ts:191` (id 200);
  `core/src/feedback.ts:66` (all `text()` limits, 20 to 100,000) and `core/src/feedback.ts:273` (5,000,000);
  the lint limits `mapSummaryChars`, `talkNoteChars`, `titleSentenceChars`
  (`core/src/lint.ts:2376,2923,3308`); `core/src/health.ts:281` (8 to 200).
- CLI and server: note 5,000, label 500, view 200, job error 5,000, progress 2,000, and `MAX_LINE_CHARS` 400
  in `cli/src/commands/show.ts`.

**Slices by UTF-16 index that are shown.** `excerpt`, 72 units (`core/src/lint.ts:784-795`);
`core/src/anchors.ts:938` (`slice(0, 40)`); `maskHint` (`core/src/health.ts:252-254`); `shortSha`
(`core/src/change.ts:31-33`, ASCII in practice). A slice can cut a surrogate pair. Rust byte slicing would
panic there.

**Padding.** `padEnd` and `padStart` build the columns of help (`cli/src/cli.ts`), of
`cli/src/commands/build-index.ts:232`, of `change`, `health` and of `renderIssue` in `cli/src/format.ts`. They
count UTF-16 units.

**Edit distance and similarity** run over UTF-16 units and feed the ranking of suggestions
(`core/src/index-model.ts:65-76,431-450`).

**Case mapping.** `core/src/query.ts:151-170`: the case-insensitive literal search lower-cases the whole line
(`toLowerCase` is the full Unicode mapping, with the final-sigma rule; `"İ"` becomes 2 units) and maps the
match back to source columns with a per-character walk. Rust `to_lowercase` follows the same Unicode rules,
but its offsets are bytes. `pathSlug` (`core/src/live.ts:423-428`) and `core/src/health.ts:289-295` lower-case
and then filter to ASCII. The indexer's `classesByLowerName` uses `toLowerCase()`, full Unicode lowering, not
ASCII.

**Other UTF-16 operations in the indexer.** `indexer/src/languages/java.ts:438` splits with `source.split("")`
(code units). `.length` is used as a column (`indexer/src/ast.ts:28`,
`indexer/src/languages/go/implements.ts:124`). `charCodeAt(0) === 0xfeff` detects a BOM
(`indexer/src/scip/map.ts:156`). Section 3.2 lists every column conversion of the indexer.

**One UTF-16 oddity in a regex.** `/^(.)\1*$/` at `core/src/health.ts:261` means "all one character", and `.`
is one UTF-16 unit there, so two equal emoji do not match (verified). `entropy` counts code points but divides
by the UTF-16 length (`core/src/health.ts:266-272`); it is wrong only for astral characters.

### 1.2 Lines, decoding and trimming

- **Lines.** `splitLines` is `text.split(/\r?\n/)` (`core/src/text.ts:10-12`). A lone `\r` is not a line
  break: `splitLines("a\rb").length === 1` (verified). A trailing newline gives a final empty line. Rust's
  `str::lines()` handles `\r\n` and `\n` the same way but drops that final empty line; do not use it. Use
  `split('\n')` and strip one trailing `\r`. Finding I3 comes from this strip: tree-sitter counts the `\r` in
  columns, the line array does not hold it.
- **Other splitters.** `core/src/change.ts:441` repeats the regex. `core/src/graph.ts:767,773` and parts of
  lint use `split("\n")`, so a `\r` stays on the line; harmless today because the callers trim.
- **Reading files.** The indexer reads with `readFile(…, "utf8")`. Invalid UTF-8 becomes U+FFFD, a BOM is kept
  as the first character (one UTF-16 unit, three bytes), and a lone `\r` stays inside a line. tree-sitter must
  parse that decoded text, not the raw bytes, or rows and columns drift. `String::from_utf8_lossy` should
  replace the same way (both follow the "maximal subpart" rule), but only the Node side was run (`"\xff\xfe"`
  in a Python file indexed normally). Add test vectors for truncated multi-byte sequences.
- **Size and binary checks.** `MAX_FILE_BYTES` (1 MiB, `indexer/src/files.ts:25`) is checked on the file size
  and again on `Buffer.byteLength(text)` (`indexer/src/files.ts:287,305`). A file is binary when a NUL is in
  its first 8192 bytes.
- **Trimming.** JS `trim()` strips U+FEFF and all of `\s`; Rust `trim()` does not strip U+FEFF. It matters in
  `normalizeLines` (`core/src/text.ts:27-34`) and wherever the indexer trims text.
- **Lone surrogates.** A JS string can hold one; a Rust `String` cannot.
  `hashText("a\uD800b") === hashText("a\uFFFDb")` (verified): the encoder writes U+FFFD. `JSON.parse` accepts
  `"\ud800"`; `serde_json` rejects it. `JSON.stringify` writes a lone surrogate as `\udXXX`. Decide at the
  JSON boundary what the port does. The indexer uses `JSON.parse` as an unescaper for string literals (section
  3.5), so such an escape can reach it from source code.
- **`TextDecoder`.** `indexer/src/scip/proto.ts` decodes strings non-fatally with `ignoreBOM: true`: invalid
  bytes become U+FFFD and a BOM is kept.

### 1.3 Sort orders

There are three orders in the code today. Only the first two are safe to copy.

**1. `<` on strings, and `cmp`.** `cmp` (`core/src/util.ts:7`) is `<` on JS strings: UTF-16 code unit order.
Rust orders `str` by UTF-8 bytes, which is code point order. The two differ exactly when an astral character
(U+10000 and up) meets one in U+E000 to U+FFFF: JS sorts U+1F600 before U+E000 (verified). Compare
`encode_utf16()` sequences to be exact. Lint itself uses U+E000 and U+E001 as placeholders
(`core/src/lint.ts:662-663`).

- core, every "sorted by id" output: `core/src/graph.ts:497,750,833`,
  `core/src/stubs.ts:218,222,230,261,308,333`, `core/src/model.ts:135,242`,
  `core/src/index-model.ts:114,124-130,172-176`, `core/src/focus.ts:408,434`,
  `core/src/change.ts:504-509,670`, `core/src/health.ts:711,737-743`, `core/src/implementations.ts:123-131`,
  `core/src/live.ts:344`.
- The same comparison written inline: `core/src/readiness.ts:31,53`, `core/src/live.ts:344`,
  `core/src/analysis.ts:247`, `core/src/lint.ts:2670`.
- indexer: kept files (`indexer/src/files.ts:386`), the provider merge (`indexer/src/providers.ts:493`), the
  final reference sort (`indexer/src/build.ts:174-187,492`). Section 3.4 has the full rules.

**2. Default `.sort()`.** With no comparator it is also UTF-16 code unit order.

- core: `core/src/validate.ts:874`, `core/src/review.ts:113,131`, `core/src/user-edits.ts:66,188,199`,
  `core/src/analysis.ts:163,287`, `core/src/source-files.ts:58`.
- indexer: `indexer/src/repo.ts:23`, `indexer/src/files.ts:351`, `indexer/src/scip/run.ts:365,540,597`,
  `indexer/src/scip/map.ts:335,458,468`, `indexer/src/languages/java.ts:483`,
  `indexer/src/languages/python/modules.ts:73`, `indexer/src/languages/ts-modules.ts:292`,
  `indexer/src/build.ts:124,563`, `indexer/src/snapshot.ts:220`.
- CLI: `cli/src/repo.ts:296,378`, `cli/src/pr-creation.ts:323-324`, `cli/src/stage.ts:67-68,285`,
  `cli/src/draft-map.ts:174-175`, `cli/src/draft-class.ts:154`, `cli/src/answers.ts:71`,
  `cli/src/server.ts:660`, `cli/src/draft.ts:1760,1914,1974,1979,1997`, `cli/src/outside.ts:544,801`,
  `cli/src/bundle-data.ts:238,247,254`, `cli/src/commands/build-index.ts:71`.

**3. `localeCompare` with no locale.** This is ICU collation in the locale of the process. Rust has no
built-in equal, and the result changes between machines (findings I6 and L4). Core has none.

- indexer, 7 sites: `indexer/src/providers.ts:288,295,358`, `indexer/src/files.ts:364`,
  `indexer/src/snapshot.ts:73,160`, `indexer/src/resolve/typescript-experiment.ts:133`. The one at line 358
  feeds the `analysis[].snapshot` hash.
- CLI, 20 calls on 19 lines (the CLI report says 21; `grep` at this commit gives 20):
  `cli/src/draft.ts:178,1588,1725,2109,2125,2138,2165,2860`, `cli/src/draft-map.ts:230,287,301,526,585,599`,
  `cli/src/draft-class.ts:62`, `cli/src/draft-states.ts:108`, `cli/src/draft-data.ts:82`,
  `cli/src/outside.ts:607`, `cli/src/stage.ts:296`. The same files use plain `.sort()` for other lists, so two
  orders are mixed.
- viewer, 2 sites, found by `grep` when this record was written and not in the reports:
  `viewer/src/components/FileTree.tsx:89` and `viewer/src/callers.ts:81`. They order what the page shows, not
  stored data.
- **What users see today** (verified on 2026-12-03 on this machine): Node's `localeCompare` and
  `Intl.Collator()` resolve to `en-US` when `LANG` and `LC_ALL` are unset, `C` or `en_US.UTF-8`. So the output
  users normally see is the ICU en-US order, for example
  `["_x","$x","1","10","9","a","A","a_b","a-b","a.b","a/b","ab","aB","Ab","b","B","é","ø","z","Z"]`. It
  changes under other locales such as `da_DK`, where `aa` sorts after `z`, or `cs_CZ`, where `ch` sorts after
  `h`.
- In the en-US order a lower-case letter comes right before its upper-case form and punctuation is weighed
  before letters (`a`, `A`, `a_b`, `a-b`, `ab`, `aB`, `Ab`, `b`). In code unit order every ASCII upper-case
  letter comes before every lower-case one, so `Queue` sorts before `a`. Drafts will differ between the two
  implementations for mixed-case and punctuated names unless one order is chosen.
- **Recommended by the reviewers:** decide the order first. Fix the TypeScript code to a code-unit or
  code-point comparison, then port. Reproducing today's values in Rust would need ICU collation. The order
  also decides which draft elements survive the caps (12 change steps, 7 repo steps, 8 path steps), so it
  changes content, not only order.

**Stability.** `Array.prototype.sort` is stable, and several comparators rely on it for ties:
`core/src/analysis.ts:107-109` (the comment says so), `core/src/query.ts:195` (rank only; path order comes
from `IndexModel`), `core/src/lint.ts:2417`, `core/src/focus.ts:319-321`, `indexer/src/tags.ts:139` and
`indexer/src/symbols.ts:36`. `indexer/src/languages/go/modules.ts:208` uses an explicit index. Rust `sort_by`
is stable; `sort_unstable_by` is not.

**Number formatting next to sorting.** `toLocaleString("en")` is used once, for thousands commas
(`cli/src/commands/health.ts:21`).

### 1.4 Insertion order

`Map`, `Set` and object keys iterate in insertion order in JS, and that order reaches output. Use `IndexMap`
or a `Vec`, never `HashMap` iteration.

- **Integer-like keys come first.** In a JS object, keys that look like array indices come first in numeric
  order, then the others in insertion order: keys `"10","9","a","b"` serialize as `{"9":…,"10":…,"a":…,"b":…}`
  (verified). A `BTreeMap` gives `"10","9"`. It matters for the canonical hash inputs (section 2.1), for
  `package.json` `exports` (section 3.5), and wherever an id is all digits.
- **`JSON.parse`** keeps the last duplicate key and the insertion order of keys. `serde_json` needs
  `preserve_order`.
- **core.** Issue order follows `Object.entries` of a patch element (`core/src/apply.ts:727,993`). `changed`
  ids come in patch order (`core/src/apply.ts:1829`). `collectAnchors` order is nodes, edges, concepts, view
  steps, tour steps (`core/src/anchors.ts:1024-1080`); it defines report order and the `path` of review
  evidence. `unique()` keeps the first seen (`core/src/util.ts:38`). The first wins on duplicate ids
  (`core/src/model.ts:109-134`, `core/src/index-model.ts:113-123`). Callers and tests maps are filled in order
  and then sorted (`core/src/change.ts:578-580`). `mergeFocusByFile` lists files in order of first appearance
  (`core/src/focus.ts:310-342`). Feedback merge: `core/src/feedback.ts:205-228`. `packIndex` builds its id
  table in first-use order (`core/src/index-pack.ts:81-91`). Lint findings come in document order.
- **Object spread** decides the stored key order and which value wins: `core/src/apply.ts:1049` (the given
  provenance over the default), `core/src/apply.ts:1156`, `core/src/user-edits.ts:216-219` (`id` first, then
  the edit's fields), `core/src/bundle.ts:97-108`, `core/src/prune.ts:150`,
  `core/src/index-pack.ts:159-166,171-173`.
- **indexer.** Python fields are flushed declared first, then inferred
  (`indexer/src/languages/python/extract.ts`). The `mergeProvider` dedup keeps the first position and the last
  value. `indexer/src/languages/go/implements.ts` iterates `types` and `byMethod` in entry order before its
  final sort. The `refs` map of `indexer/src/scip/map.ts:306,331`. Mounts at `indexer/src/http.ts:661`.
  Workspace packages: "first name wins" after a sort (`indexer/src/languages/ts-modules.ts`).
- **CLI.** Key order of every written JSON file is insertion order (`orderKeys` in
  `cli/src/commands/change.ts` puts `change` after `index`). The server validates a body by comparing
  `Object.keys(body)` with an expected list.

### 1.5 Regular expressions

The Rust `regex` crate has no look-around and no back-references. Places that need them (use `fancy-regex`,
which backtracks, or hand-written matchers):

- **Look-behind:** `core/src/lint.ts:552,553,607,804,905,1024,1162,1173,1278,1401`;
  `core/src/health.ts:193,196,199`; `cli/src/draft-data.ts:550`.
- **Look-ahead:** many in lint (for example `core/src/lint.ts:552-553,675,678,3297`); `core/src/graph.ts:149`
  (`/\s=(?!>)|;/`); `core/src/health.ts:164,193-199`; `(?=\s|$)` at `indexer/src/scip/run.ts:629`.
- **Back-references:** `core/src/lint.ts:651,675,678,2088`; `core/src/health.ts:193,196,199` (`(?=(…))\N`, an
  atomic-group trick that only a backtracking engine needs), `core/src/health.ts:261`,
  `core/src/health.ts:418`.
- **Two cubic patterns** (finding C5): `core/src/lint.ts:678` and `core/src/lint.ts:564-567`. Replace them
  with scanners in any language.
- **ASCII or Unicode classes.** Without the `u` flag, JS `\d`, `\w`, `\b` and `/i` are ASCII-based: `/[a-z]/i`
  does not match U+212A (verified). JS `\s` does include Unicode spaces, U+FEFF and U+2028/9. In Rust `regex`
  all of them are Unicode by default: write `(?-u:\w)` or explicit classes. Places where it changes results:
  `core/src/ids.ts:100,105`, `core/src/glob.ts`, the `\b` word lists of
  `core/src/lint.ts:1240-1258,1404,1659,2062,2098,2168,2348`, `core/src/health.ts:143-181,284-285`,
  `core/src/graph.ts:163-165,183,188`.
- **Unicode property classes with `u`:** `\p{L}`, `\p{N}`, `\p{Lu}`, `\p{Ll}` in lint (for example
  `core/src/lint.ts:2093`); `DOTTED_NAME` at `indexer/src/languages/python/ast.ts:31` (`\p{L}\p{N}`);
  `indexer/src/languages/java.ts:463` (`\p{ID_Start}`, `\p{ID_Continue}`);
  `indexer/src/languages/go/modules.ts:17`; `indexer/src/languages/go/implements.ts:68` (`\p{Lu}`).
- **JS-only syntax:** `[^]` (any character) at `indexer/src/resources.ts:23`; `[\s\S]*?` in several internal
  patterns.
- **Stateful global regexes.** Module-level `/g` regexes are used with `matchAll` and `replace` (safe) but
  also with `exec` loops and `lastIndex`: `core/src/lint.ts:914-916,1053,1496,1527,1601`. Each loop resets or
  exhausts `lastIndex` today. Port them as iterators.
- **User-supplied patterns.** `core/src/query.ts:137-149` compiles the user's pattern with `new RegExp`, with
  `i` for `-i`. `xpl search --regex` is documented as a JavaScript regex. The accepted syntax (look-around,
  back-references, ASCII `\d`) is user-visible and changes with the engine: use `fancy-regex` or document the
  change. A zero-width match yields a range without columns (`core/src/query.ts:233-235`).
- **Globs.** `core/src/glob.ts:16-50` builds a JS regex per glob, with a cache of 500. A direct glob matcher
  is simpler in Rust.
- **`String.replace`.** With a string pattern it replaces the first occurrence only, and `$1`/`$2` in the
  replacement are group references (`core/src/lint.ts:651,2375`, `core/src/health.ts:418`).
  `core/src/bundle.ts:128` passes a function so that `$` in the payload is not read as a reference.
- **`split` with a limit.** `String.prototype.split(sep, limit)` at `indexer/src/languages/go/build.ts:49`
  truncates; it does not keep the rest.
- **The tags queries** have no predicates (`#eq?`, `#match?`), so there is no regex dialect question there
  (section 3.3).

### 1.6 Numbers and dates

- **`toFixed`.** `average.toFixed(1)` (`core/src/lint.ts:1899`): `(20.25).toFixed(1) === "20.3"` in JS
  (verified), and Rust `format!("{:.1}", 20.25)` gives `20.2`. 81 words in 4 sentences is such a case. The CLI
  prints sizes with `toFixed(1)` too.
- **`Number()` on digits.** `Number(step[2])` (`core/src/ids.ts:256`) turns any digit count into an `f64`:
  `parseId("step:99999999999999999999").n === 1e20` (verified). A `u32` parse would turn the id into
  `unknown`. The CLI uses `Number(match)` on digit strings the same way.
- **Integers in JSON.** `Number.isInteger` and `Number.isSafeInteger` check JSON numbers
  (`core/src/anchors.ts:167-178`, `core/src/change.ts:186`, `core/src/feedback.ts:97-118`,
  `core/src/query.ts:181-184`). `1.0` in JSON is an integer to JS, not to `serde_json`'s `as_u64`.
  `Math.floor` runs on author numbers (`core/src/stubs.ts:106-109`, `core/src/graph.ts:994`).
- **Number printing.** JS prints `1.0` as `1`, `2e21` as `2e+21`, `-0` as `0`, and otherwise the shortest
  round-trip digits. It matters wherever JSON bytes are compared or hashed (section 1.7).
- **Floating point at a threshold.** `Math.log2` and an entropy threshold of 3 bits
  (`core/src/health.ts:266-287`).
- **Protobuf.** Varints are read into doubles (`indexer/src/scip/proto.ts`: `readVarint` multiplies by 128,
  exact to 2^53; `readInt32` wraps with `| 0`).
- **`Math.min(...array)`** (`indexer/src/resolve/heuristic.ts:1088`) throws on very large arrays in JS.
- **Dates written.** `new Date().toISOString()`, always UTC with milliseconds and `Z`, in about 30 places of
  the CLI. `Date.now()` for deadlines.
- **Dates read.** `Date.parse` accepts impossible dates in V8: `Date.parse("2024-02-30T00:00:00Z")` is 1
  March, and `T24:00:00` is accepted (verified). `core/src/feedback.ts:75-76`, `core/src/bundle.ts:155` and
  the job ledger (`cli/src/jobs.ts:110`) accept them; `Date.parse` also accepts more than RFC 3339.
  `core/src/review.ts:49-55` adds a `toISOString` round trip to refuse them. `chrono` refuses both, so stored
  feedback with such a time would stop parsing.
- **Timing values** from `performance.now()` feed `extraction.wallMs` and `work.*Ms`. They are printed, not
  stored in the index.

### 1.7 JSON that must be byte-equal

Three kinds of JSON are compared as bytes or hashed, so the serializer must match `JSON.stringify` exactly.

- **Hash inputs** (section 2.1): `JSON.stringify` of an object rebuilt with sorted keys. Mismatch makes every
  stored review "out of date" and every feedback request "outdated", and makes the server answer 409 to the
  page.
- **Files the CLI writes** (section 4.7): `JSON.stringify(value, null, 2) + "\n"`. serde needs
  `preserve_order` and a 2-space pretty printer.
- **The index** (section 3.4): `JSON.stringify(index) + "\n"`, compact, with keys in insertion order and
  optional keys absent, never `null`.
- **Equality by string.** Some code compares `JSON.stringify(a) === JSON.stringify(b)`: feedback "same
  content" (`core/src/feedback.ts:198-202,221,239`), which holds because `parseFeedbackRequest` always builds
  keys in one order (`core/src/feedback.ts:148-165`); `analysis.ts` of the indexer; the extraction cache,
  where the stored `input` string must equal the expected one (section 3.7).

What `JSON.stringify` does, for all of them:

- Numbers print as in section 1.6: integers without `.0`, `1e21` style exponents, `-0` as `0`.
- Strings: control characters as `\u00XX` in lower case; `/` is not escaped; non-ASCII is not escaped; U+2028
  and U+2029 are written raw; a lone surrogate is written as `\udXXX`.
- `undefined` fields are dropped; `null` is kept; array order is kept; `NaN` and `Infinity` become `null`.
- Key order is insertion order, with the integer-like rule of section 1.4.
- The bundle script adds three replacements on top (section 5.2).

### 1.8 `undefined`, `null`, missing and `""`; unknown fields

- **Clone and equality.** `cloneJson` (`core/src/util.ts:12-14`) is a JSON round trip: it drops `undefined`,
  keeps key order, and turns `NaN` and `Infinity` into `null`. `deepEqual` (`core/src/util.ts:21-35`) treats
  missing and `undefined` as equal, ignores key order, and holds `null !== undefined`.
- **`null` in a patch clears an optional field** (`core/src/apply.ts:1008-1011,1149,1331`). `makeAnchor`
  treats JSON `null` as absent except for `file` and `role` (`core/src/anchors.ts:585-589`).
- **Two spellings of "none".** A stored `anchor.span === null` means no span
  (`core/src/anchors.ts:256,385,443`); `anchor.symbol === ""` means no symbol (`core/src/anchors.ts:233,639`).
  In Rust this needs `Option<Option<T>>`, or a patch type separate from the stored type.
- **`UserEdit.before` and `after`** use `null` for "field absent" (`core/src/user-edits.ts:15,167`).
- **Types that allow invalid states.** `Range` has optional columns that must come as a pair.
  `Provenance.origin` is optional in stored files, and its default differs by kind: `static` for elements,
  `llm` for tours (`core/src/apply.ts:1175-1179`). `ChangedFile.oldPath` is valid only with
  `status: "renamed"`.
- **Unknown fields in a patch are rejected:** top-level keys (`core/src/apply.ts:515-528`); element, view,
  tour, step, frame, arm, scope, editor and provenance fields (`core/src/apply.ts:729-735`); anchor fields
  (`core/src/anchors.ts:590-596`); feedback answers (`core/src/feedback.ts:294`); user edits
  (`core/src/user-edits.ts:188`).
- **Unknown fields in a stored explainer are preserved.** `applyPatch` clones the whole file and merges
  (`core/src/apply.ts:392,1144`); `reresolveExplainer` clones (`core/src/anchors.ts:1176`); validation does
  not report them, except explainer `scope` keys (`core/src/validate.ts:224`), `stubs` keys (a warning,
  `core/src/validate.ts:1332-1336`), flow link keys (`core/src/validate.ts:1478`) and review record keys
  (`core/src/review.ts:27-30`). They are also part of `artifactIdentity`. Typed structs with
  `#[serde(deny_unknown_fields)]` would change behaviour, and structs without a `flatten` catch-all would
  silently drop data and change hashes.
- **New elements are built field by field** (`core/src/apply.ts:1500-1567,1684-1712,1749-1755`), but `frames`
  and `next` are stored as the cloned input (`core/src/apply.ts:873,974`).
- **Unknown-shaped index entries are preserved** by `packIndex` (`core/src/index-pack.ts:114,145`): an array
  of mixed tuples and objects, with an optional trailing tuple element.
- **Feedback files are rebuilt from known fields** (`core/src/feedback.ts:148-165`): unknown fields are
  dropped.
- **JSON guards differ.** `isRecord` (`core/src/util.ts`) refuses arrays. `record` in
  `core/src/user-edits.ts:29`, `object` in `core/src/feedback.ts:59`, `list`/`str`/`record` in
  `core/src/lint.ts:1909-1912` and `records`/`arr` in `core/src/model.ts:561-568` each differ a little; the
  lint `record` accepts arrays and returns `{}` for anything else.
- **In the index,** optional keys appear only when present and are never `null` (section 3.4).

### 1.9 Recursion depth, exceptions and identity

- **Stack overflow.** In JS a stack overflow is a caught `RangeError`; in Rust it aborts the process. Fix
  findings C3 and C9 (parent cycles in `core/src/model.ts`) and bound the recursions on untrusted depth before
  porting: `core/src/validate.ts:867-889`, `core/src/lint.ts:1971-1990,2834-2865`,
  `core/src/prune.ts:271-277`, `core/src/readiness.ts:25-36`.
- **Recursion is everywhere in the indexer:** each pack's `visit`, `indexer/src/http.ts:376`,
  `indexer/src/resources.ts:120`, `indexer/src/syntax-errors.ts`, `indexer/src/tags/rust.ts`. In JS a too-deep
  file is one caught error and one warning (finding I8). Port the walks as loops or add a depth limit, and
  decide what the warning text is. JSON and YAML already stop at depth 64
  (`indexer/src/languages/keys.ts:12`).
- **Caps that exist.** Parent walks are capped at 64 hops (`core/src/index-model.ts:242-249,273-284`,
  `core/src/change.ts:451,494,554`); path search stops at 100 paths and 1,000 inspected references
  (`core/src/change.ts:679-709`).
- **Exceptions as results.** `UserEditError` carries a `conflict` flag (`core/src/user-edits.ts:20-27`).
  `reviewFingerprint` throws and `checkReview` catches (`core/src/review.ts:140-224`). `parseFeedback*` throw
  with nested messages (`core/src/feedback.ts:174-184`). `query` throws on a bad pattern. `mapChecks` swallows
  any `deriveGraph` error (`core/src/lint.ts:2647-2651`). `TextCache` swallows reader errors
  (`core/src/anchors.ts:60-64,82-86`). `analyzeChange` swallows `getText` errors
  (`core/src/change.ts:439-444`). In the CLI, `CliError` and `UsageError` decide the exit code (section 4.2).
- **Caches keyed by object identity.** `asIndexModel` uses a `WeakMap` and `instanceof`
  (`core/src/index-model.ts:458-472`, `core/src/anchors.ts:103`). `partViews` dedupes views by reference
  (`core/src/live.ts:451`), `designLevel` compares `parts[0] !== view` (`core/src/live.ts:618`), and
  `heldFiles` keeps a `Set<ChangedFile>` of object references (`core/src/live.ts:151`). The indexer keeps
  `WeakMap` caches keyed by tree or repo view (`indexer/src/languages/java.ts:23,434`, `python/*`,
  `ts-modules.ts`, `go/modules.ts`). Use ids or indices.
- **Module-level state.** `indexer/src/http.ts:75` keeps `constants` in a module variable that
  `collectHttpSites` resets per file; it is safe only because the collection is synchronous.
- **In-place mutation of shared values.** `parseBundle` mutates and returns its input
  (`core/src/bundle.ts:140,169,187-188`). `mergeExisting` mutates `merged.provenance`
  (`core/src/apply.ts:1180-1187`). `order()` sorts in place (`core/src/change.ts:669-670`).
- **A generator fixes a search order.** `byDistance` (`core/src/anchors.ts:507-521`) gives `searchSpan` its
  order: nearest first, the lower line first on ties. The order decides which of two identical spans is
  reported as `moved`.
- **`node.id`** of tree-sitter is unique per tree only and is never written to the index.

## 2. Core

Scope of the report: `packages/core/src`, 38 files and 18.7k lines, all read.

### 2.1 Hashes that are stored and compared

These must be byte-exact. No test holds a fixed value for any of them (a `grep` for a literal
`sha256-v2:<12 hex>` in `core/test` finds none). `core/test/text.test.ts` checks `hashText` against
`/^sha256-v2:[0-9a-f]{12}$/` and relative equality only, and `core/test/readiness.test.ts:396` checks
key-order independence, not the bytes. The committed fixture explainers pin `hashText` indirectly through CLI
tests. **Generate golden vectors from the TypeScript code before porting.**

- **`hashText`** (`core/src/text.ts:37-45`): `"sha256-v2:"` plus the first 12 hex digits of SHA-256 over the
  UTF-8 bytes of `lines.join("\n")`, where the lines come from `splitLines`. So CRLF becomes LF and nothing
  else changes. The implementation is `@noble/hashes` (`core/src/text.ts:5`), pure JS and synchronous, because
  the browser needs it.
- **The indexer's fast hash.** File and symbol hashes use the same definition (`indexer/src/hash.ts:27`); a
  symbol hash covers its whole lines (`FileHasher.hashRange`, called in `indexer/src/symbols.ts`).
  `indexer/test/hash.test.ts` and `indexer/src/hash.ts:16-42` compare the fast hash with core's on a fixed
  sample of seven lines. A port needs the vectors as data.
- **`artifactIdentity`** (`core/src/readiness.ts:47-61`): `explainerHash` is
  `hashText(JSON.stringify(canonical(explainer)))`. `sourceHash` is the same over the `{path, hash}` list of
  the index, sorted by path with `<`, plus `base` and `head` when the explainer has a change. `canonical`
  (`core/src/readiness.ts:25-36`) drops `undefined` fields and rebuilds every object with keys sorted by `<`.
- **`reviewFingerprint`** (`core/src/review.ts:104-122,199-200`): the same shape. `project` drops every
  `provenance` key, and the `span` and `resolved` of anything that has a string `file`, `role` and `hash`.
- **To reproduce the hash input exactly:**
  - Keys are sorted by UTF-16 code unit and then inserted into a JS object, so integer-like keys come first in
    numeric order (section 1.4). A `layout` keyed by element ids never has such keys today, but unknown fields
    are kept (section 1.8), so the rule is reachable.
  - Numbers and strings print as `JSON.stringify` prints them (section 1.7).
  - `undefined` fields are dropped, `null` is kept, array order is kept.
- **Where the values are stored.** Review fingerprints and feedback contexts are in files. A mismatch makes
  every existing review "out of date" and every feedback request "outdated". The page sends `artifactIdentity`
  to the server with every author edit (section 5.5).
- **Other hashes** (indexer and CLI): section 3.4 lists the commit id, the snapshot hash, cache keys and the
  artifact digest. The server's ETag is a sha1 (section 4.5).

### 2.2 Functions that take the explainer as loose JSON

The stored explainer is typed as `Explainer` but handled as loose JSON, and there is no single "parse once,
then typed" step. The same explainer value flows into both groups below.

**Tolerant.** These read fields by name with guards and must keep working on a damaged or hand-edited file.
Port them over `serde_json::Value`, or a tolerant parse, not strict structs:

- all of `core/src/validate.ts`;
- `core/src/apply.ts` (`AnyRecord = Record<string, any>` at line 311; the spec tables at
  `core/src/apply.ts:110-256`);
- `collectAnchors` (`core/src/anchors.ts:993-1082`);
- the `ExplainerModel` constructor (`core/src/model.ts:109-143,561-568`);
- `core/src/graph.ts:475-478`; `core/src/levels.ts`; `core/src/flow.ts:23-25`; `core/src/sequence.ts:10-13`;
  `core/src/stubs.ts:100-111`;
- `core/src/review.ts:21-101`; `core/src/user-edits.ts:33-98`;
- all of `core/src/lint.ts` (`list`/`str`/`record` at lines 1909-1912);
- `core/src/live.ts:109-112,175-200,287-295`; `core/src/change.ts:59-101,124-197`;
- `core/src/prune.ts:186-223,270-277` (it walks every string value);
- `core/src/focus.ts:127,145,164`;
- `parseBundle` (`core/src/bundle.ts:135-192`), which checks a few fields and casts the rest.

**Strict.** These trust the TypeScript type and can be strict: `core/src/query.ts`,
`core/src/related-files.ts`, `core/src/analysis.ts`, `analyzeChange` (`core/src/change.ts:410-549`),
`core/src/implementations.ts`, `core/src/health.ts`, `core/src/index-pack.ts`.

**Where the mismatch already bites** (review findings C8 and C11): `core/src/query.ts:28-31` reads
`v.scope.question` with no guard; `core/src/related-files.ts:112`, `core/src/analysis.ts:85,99` and
`core/src/source-files.ts:91` trust the type; `unpackIndex` does not check tuple positions
(`core/src/index-pack.ts:176-178`).

**Two validators.** A new field must be added in the spec tables of `core/src/apply.ts:110-256` and in the
hand-written checks of `core/src/validate.ts`; `core/src/user-edits.ts:33-98` checks a third subset.
Constructor names exist twice (`CONSTRUCTOR_METHODS` at `core/src/change.ts:296-300`, `CONSTRUCTORS` at
`core/src/implementations.ts:207`), and `nameOf` with the `~\d+` suffix rule is written at
`core/src/implementations.ts:33` and inline at `core/src/change.ts:572`. A port is the moment to make each of
these one thing.

### 2.3 Who uses which part of core

- **The viewer** imports about 85 runtime names (section 5.1).
- **Not used by the viewer, so CLI and indexer only:** `validateExplainer` and `lintExplainer` (directly; the
  viewer reaches lint through `checkReadiness`), `reresolveExplainer`, `createExplainer`, `pruneIndex`,
  `packIndex` and `unpackIndex` (directly), `healthCheck`, `analyzeChange` (directly), `implementationsOf` and
  the override functions, `referencedFiles`, `baseSourceFiles`, `planStubs`, `suggestIds`, `suggestSymbols`,
  `globToRegExp`.
- **The indexer** uses only `hashText`, `splitLines`, `sliceLineArray`, `isTestFile`, `moduleScopeId`,
  `globToRegExp` and constants.
- **Lint tests live in the CLI** (`cli/test/lint.test.ts`). A port of core alone would carry no lint tests
  with it.
- **`lint.ts`** (3,435 lines) is four modules in one file: word lists and limits (to about line 540), a
  markdown tokenizer and sentence splitter (`mask`, `sentences`, `words`, about lines 660-1100), the prose
  rules (`class Linter`, to line 1907), and structure rules (`orderChecks`, `farRanges`, `manyRanges`,
  `changeChecks`, `mapChecks`, `structureChecks`, `designChecks`, lines 1930-3153). The structure rules import
  `deriveGraph`, `codeFocus` and `liveSummary`, so lint depends on almost all of core.

## 3. Indexer

Scope of the report: `packages/indexer/src`, 60 files. The index contract: `Span` and `Range` are 1-based and
inclusive, columns are UTF-16 code units, and `hash` covers whole lines.

### 3.1 web-tree-sitter against the native crate

Counts are occurrences in `indexer/src`.

| web-tree-sitter | uses | native `tree-sitter` crate | note |
| --- | --- | --- | --- |
| `Parser.init({wasmBinary})`, `Language.load(bytes)` (`indexer/src/wasm.ts:76-77,104`) | 2 | none; `tree_sitter_x::LANGUAGE.into()` | the wasm lookup (`wasm-files.ts`, `XPL_WASM_DIR`, `setWasmDir`) disappears, but the wasm bytes are in the cache key (3.7) |
| `parser.parse(string)` → `Tree \| null` | `parse.ts`, `indexer/src/tags.ts:116`, `indexer/src/tags/rust.ts:215,329` | `parse(&[u8]/&str, None)` → `Option<Tree>` | the input must be the decoded string (1.2) |
| `tree.delete()`, `parser.delete()` | 12 | `Drop` | `ParserPool` (one parser per grammar, `parse.ts`) becomes one parser per thread |
| `node.startIndex/endIndex` | 34 | `start_byte()/end_byte()` | UTF-16 units against bytes |
| `node.startPosition/endPosition` `{row, column}` | 35 | `start_position()` → `Point{row, column}` | the column is in UTF-16 units against bytes |
| `node.text` | about 300 | `utf8_text(src)` | web slices the JS string |
| `childForFieldName` | 428 | `child_by_field_name` | same |
| `childrenForFieldName` | 9 | `children_by_field_name(name, &mut cursor)` | needs a cursor |
| `namedChildren`, `children` (arrays) | 152, 15 | `named_children(&mut cursor)` | the code indexes them and uses `.at(-1)`, `.filter`, `.find` |
| `namedChild(i)`, `namedChildCount`, `lastNamedChild`, `child(i)` | 30, 2, 2, 1 | `named_child(i)`, …; no `last_named_child` | |
| `parent` | 123 | `parent()` | O(depth) in both: it descends from the root. The source of finding I8. Prefer a cursor, or pass the ancestors down |
| `nextSibling` | 1 (`indexer/src/languages/json.ts:89`) | `next_sibling()` | |
| `descendantsOfType(types)` | 14 (`typescript.ts`, `python/{scope,extract,shapes}.ts`, `go/extract.ts`) | not in the crate | write a pre-order cursor walk; the results are consumed in document order |
| `descendantForPosition(start, end)` | 4 | `descendant_for_point_range` | the callers pass Span columns (UTF-16), see 3.2 |
| `isNamed`, `isError`, `isMissing`, `hasError` | 11 | `is_named()` … | |
| `node.id` | tags dedup (`tags.ts`), pack maps | `id()` | unique per tree only; never written to the index |
| `new Query(language, text)`, `query.matches(root)` (`indexer/src/tags.ts:113,118-119`) | 1 | `Query::new`, `QueryCursor::matches` (a streaming iterator) | capture names `name`, `context`, `definition.*`; copy the captures out of each match |

**Grammars.** The wasm files are loaded through `initParser()` and `loadLanguage()`. The build ships 11
grammar files and the `web-tree-sitter.wasm` runtime, 12 `.wasm` files in all, plus 3 tags queries. (The
viewer report says 13 grammars; `indexer/src/wasm-files.ts:30-44` and `packages/cli/dist/wasm/` hold 11 and
the runtime.)

**Crates.** `tree-sitter-typescript` 0.23.2 (two languages: `LANGUAGE_TYPESCRIPT`, `LANGUAGE_TSX`),
`tree-sitter-python` 0.25.0, `tree-sitter-go` 0.25.0, `tree-sitter-java` 0.23.5, `tree-sitter-json` 0.24.8,
`tree-sitter-rust` 0.24.0, `tree-sitter-ruby` 0.23.1, `tree-sitter-php` 0.24.2 (by its file name the wasm is
the `php` grammar with HTML text, not `php_only`), YAML 0.7.1 and TOML 0.7.0 from tree-sitter-grammars (the
TOML crate has another name than the npm package; check it). Check that each crate's parser ABI is accepted by
the core version that pairs with web-tree-sitter 0.27.0, and diff node types and field names against the wasm
builds: the packs match on literal node type strings throughout.

**Shapes that do not carry over.** `LanguagePack` is five interfaces in one (`extract`, `classifySite`,
`resolveModule`, `inferRefs`, `packageScope`/`packageName`, `offByDefault`, `errorInTypePosition`); only Go
has `inferRefs` and `offByDefault`, only Java has `packageName`, only JSON has `errorInTypePosition`.
`classifySite` duplicates `extract` in four ways: Go and Python share shape code (`go/shapes.ts`,
`python/shapes.ts`), TypeScript derives it again (`indexer/src/languages/typescript.ts:2247` onward), and Java
keeps the list of sites per tree and searches it linearly for every position
(`indexer/src/languages/java.ts:507-514`). Rust, Ruby and PHP use `.scm` queries through `TagsProvider`; the
other languages use hand-written walks.

### 3.2 UTF-16 code units against bytes: every place it matters

In JS, tree-sitter columns are already UTF-16, so the code adds 1 and is done. In Rust every item below needs
a conversion per line (bytes to UTF-16 units), or it is wrong on any line with a non-ASCII character before
the position.

**The one conversion point today.** Packs call `nodeSpan` and `pointsToSpan` (`indexer/src/ast.ts:17-37`).
Providers hand over a `ProviderRange` with an explicit `encoding`, and `normalizeColumn` converts strictly
(`indexer/src/providers.ts:114-137`; it counts `Buffer.byteLength` per character, lines 126-136). SCIP's UTF-8
columns (scip-go) and UTF-16 columns (the others) go through the same code
(`indexer/src/scip/map.ts:160-174`), BOM handling included.

**Columns that reach the index JSON:**

- `indexer/src/ast.ts:17-37`, `pointsToSpan` and `nodeSpan`/`spanBetween`: every symbol range, identifier,
  reference site, import site, HTTP site and resource site. Line 28 uses `lines[lastRow].length` (a UTF-16
  length) when a node ends at column 0 of a later row.
- `indexer/src/languages/yaml.ts:140-142` and `indexer/src/languages/toml.ts:65-71,145-147`: raw
  `startPosition` and `endPosition` into `pointsToSpan`.
- `indexer/src/tags.ts:66-70,177`, `indexer/src/tags/php.ts:40-41`,
  `indexer/src/tags/rust.ts:122-123,231-232,550-551`: a `ProviderRange` with `encoding: "utf16"`. The simplest
  port emits `"utf8"` and lets `normalizeColumn` convert.
- `indexer/src/languages/go/implements.ts:124`: `endCol = startCol + node.name.length - 1`, the UTF-16 length
  of a name.
- `indexer/src/syntax-errors.ts:44`: rows only, safe.

**Raw tree-sitter columns compared with Span columns** (silent in JS, wrong in Rust without conversion):

- `indexer/src/languages/typescript.ts:1844-1845` (`scopeOf` calls
  `draftIndex.innermost(row + 1, column + 1)`).
- `indexer/src/languages/go/extract.ts:641-660` (`receiverAt`, `isLocalAt(…, at.row + 1, at.column + 1)`),
  `indexer/src/languages/go/extract.ts:728-729` (`scopePathOf`), `indexer/src/languages/go/extract.ts:738-739`
  (`scopeAfter` builds a Span from `endPosition`), `indexer/src/languages/go/extract.ts:775-780`
  (`declaredInScope`), `indexer/src/languages/go/extract.ts:223-224` (methods keep raw `Point`s).

**Span columns (UTF-16) passed back to tree-sitter.**
`descendantForPosition({row: line - 1, column: col - 1}, …)` in `syntaxClassifier` of
`indexer/src/tree-sitter.ts`, at `indexer/src/languages/go/classify.ts:46-49`, in
`indexer/src/languages/python/classify.ts` and at `indexer/src/languages/typescript.ts:2247`. The callers come
from SCIP occurrences. Convert the column to bytes for that line first.

**Span columns used as JS string indexes.** Fine while lines stay UTF-16-indexable; in Rust, slice by
converted byte offsets: `indexer/src/tree-sitter.ts:383`, `indexer/src/providers.ts:171-174,243`,
`indexer/src/scip/map.ts:163,179,549,663` (`line[startCol - 2] === "."`),
`indexer/src/scip/artifact.ts:274,297`.

**Offsets used only inside the indexer.** They are consistent in either unit, but they are in cache payloads
(3.7): `indexer/src/tags.ts:139,145-190` and `indexer/src/tags/rust.ts:64,318` (the identity
`"<path>:<startIndex>:<endIndex>"`), `indexer/src/tags/php.ts:30-38`,
`indexer/src/languages/python/extract.ts:428,440,509,548`, `indexer/src/languages/python/shapes.ts:397-415`,
`indexer/src/languages/typescript.ts:1720,1752` (reads sorted by `startIndex`),
`indexer/src/languages/java.ts:400`.

### 3.3 Query files

- `indexer/src/tags/php.scm` (8 lines), `indexer/src/tags/ruby.scm` (7), `indexer/src/tags/rust.scm` (24). No
  predicates.
- They are loaded with `readFileSync` at first use: from `<wasmDir>/<lang>-tags.scm` when a wasm directory is
  set (the bundled CLI), else next to the module (`tags/php.ts`, `tags/ruby.ts`,
  `indexer/src/tags/rust.ts:18-24`). In Rust use `include_str!`.
- The query text is part of the tags cache profile, with the version strings
  `tree-sitter-php@0.24.2/query-v1`, `tree-sitter-ruby@0.23.1/query-v5`, `tree-sitter-rust@0.24.0/query-v6`
  and the configuration `tags-query-v1`.
- Match handling (`indexer/src/tags.ts:118-140`): per match, the `name` and `context` captures plus every
  `definition.*` capture; tags sorted by `startIndex` ascending, then `endIndex` descending (stable, so ties
  keep match order); duplicates dropped by `node.id`.
- The Rust tags file adds about 500 lines of its own resolver (imports, receiver calls) with other rules than
  `resolve/heuristic.ts`. It keeps the tree of every Rust file alive in the WASM heap until the pass ends
  (`indexer/src/tags/rust.ts:304,331`) and parses each Rust file three times (tags, `moduleImports`,
  `receiverCalls`); `receiverCalls` filters all methods per call (`indexer/src/tags/rust.ts:518,535`). Its
  recursion is unbounded (`indexer/src/tags/rust.ts:78-108,355-493`), and `resolveProject` errors are not
  isolated per file (finding I8).

### 3.4 Ordering rules of the index JSON

- **files.** Candidates are deduplicated and sorted with the default sort (`indexer/src/files.ts:351`); kept
  files are sorted by `<` (`indexer/src/files.ts:386`). Both are UTF-16 code unit order (section 1.3).
- **symbols.** Per file, drafts are sorted by start position, then larger extent first, then input order
  (`indexer/src/symbols.ts:36`). `~N` suffixes are numbered in that order (`indexer/src/symbols.ts:72`), which
  is why the emit order of each pack matters for equal ranges. Across providers, `mergeProvider` sorts entries
  by file (`<`), start line, start column, end line descending, end column descending, stable
  (`indexer/src/providers.ts:493`). `normalizeProvider` groups by file with `localeCompare` and breaks ties
  with `identity.localeCompare` (`indexer/src/providers.ts:288-295`); that matters only for identical ranges.
- **refs.** One final `refs.sort(compareRefs)` (`indexer/src/build.ts:492`, comparator at
  `indexer/src/build.ts:174-187`): file of `from` (`<`), start line, start column, end line, end column, kind
  (`<`), `from`, `to`. Missing columns count as 0. Duplicates (same from, to, kind and site) are merged
  earlier, and the later one wins (`mergeProvider`). `indexer/src/scip/map.ts:232-245` sorts the same way
  beforehand; `indexer/src/languages/go/implements.ts:243` sorts by `from`, `to`. `docs/ARCHITECTURE.md:445`
  names only "file, position and kind".
- **languages** summary: sorted by name (`indexer/src/build.ts:563`). Grammar versions in `tool`: sorted
  (`indexer/src/build.ts:124`).
- **JSON shape.** `JSON.stringify(index) + "\n"` (`writeIndex` in `indexer/src/build.ts`). Key order is
  insertion order: `schema, commit, tool, languages, root, files, symbols, refs, providers, analysis` in the
  reviewer's runs. Optional keys (resource references, for one) appear only when present and are never `null`.
  Some objects are built with conditional spreads, so the key order inside symbols and refs follows the order
  of assignment in `symbols.ts`, `tree-sitter.ts` and `providers.ts`. Byte-identical output needs serde
  structs in exactly that field order, with `skip_serializing_if`. Numbers are integers; strings use JS
  escaping (section 1.7).
- **tool string** (`indexer/src/build.ts:511-512`):
  `xpl-indexer@0.0.0 web-tree-sitter@0.27.0 tree-sitter-…@…`. A Rust build must decide what it writes there;
  anything that compares `tool` will see a change.
- **`root`.** The index keeps the absolute repository path in `index.root`, and bundles carry it (finding V3).
- **Hashes.** File hash and symbol hash: section 2.1. `analysis[].snapshot` hashes the sorted `path`/hash
  list, joined as `file\0hash` lines (`indexer/src/providers.ts:356-361`); the sort is `localeCompare` today
  (finding I6). Commit id: `--commit`, else 7 hex of `git rev-parse HEAD` when the root is the clean toplevel,
  else `"wt-" + hex(sha256(Σ "path\0hash\n"))[..10]` over the sorted files (`indexer/src/commit.ts:30-38`).
  Cache keys and checksums are full SHA-256 (3.7). Artifact digest: SHA-256 of the SCIP bytes
  (`indexer/src/scip/artifact.ts:100`).
- **Precise or heuristic.** A language is reported `refs: "precise"` as soon as one file and one kind has a
  precise report (`indexer/src/build.ts:469-481`), and `--precise require` is met by that. SCIP occurrences
  that xpl cannot place become `blind` positions (`indexer/src/scip/map.ts:656-668`); the `misnamed` check
  hands a known scip-python error back to the heuristic resolver (`indexer/src/scip/map.ts:546-555`).
- **Symbol ids are strings that are parsed again.** `file#path` is split at the first `#` in 15 places and
  paths at `.` in several more (findings I2 and I5; the sites are in section 6). Names with `.`, `#` and `~`
  go into ids unescaped: `indexer/src/symbols.ts:72`, `indexer/src/languages/json.ts:67-71`,
  `indexer/src/languages/yaml.ts:137-139`, `keySegments` in `toml.ts`, and string-literal member names in
  `typescript.ts`. Introduce an id type, or one `fileOfId`, before the port.

### 3.5 Dependence on JavaScript semantics

Sorts, insertion order, regular expressions, numbers and UTF-16 operations are in section 1. What is specific
to the indexer:

- **Object key order of `exports`.** `indexer/src/languages/ts-modules.ts` walks `package.json` `exports`
  conditions as `types, import, module, node, default, require`, then the remaining keys in `Object.keys`
  order. JS puts integer-like keys first, in numeric order. `serde_json` needs `preserve_order`, plus that
  integer rule if exact parity matters.
- **Resolver memoisation order** (`indexer/src/resolve/heuristic.ts`). Cycle guards store a placeholder
  (unknown or empty) in `entityCache`, `receiverCache`, `chainCache` and `basesCache` while a value is
  computed, and intermediate results are cached. The outcome for a cyclic case can depend on which site asks
  first. The visit order is: files in path order, then imports, exports, and sites in the order each pack
  emitted them. Keep that order and keep the resolver single-threaded, or results change.
- **Scope keys.** The scope key of a non-"named" pack is the directory, without the pack id
  (`indexer/src/resolve/heuristic.ts:233-236`), and `lookupPath` (lines 520-524) and `lexical` (lines 594-600)
  do not check the pack; `nameMatch` does (line 1082). That is finding I4; do not copy it. `nameMatch` and
  `rank` (`indexer/src/resolve/heuristic.ts:1067-1096,1102-1114`) are not cached (finding I7).
- **`JSON.parse` as an unescaper:** `indexer/src/languages/json.ts:15`, `indexer/src/languages/yaml.ts:24`,
  `indexer/src/languages/toml.ts:35`, `indexer/src/resources.ts:27`, each with a fallback to the raw text when
  parsing fails. Lone-surrogate escapes (`"\ud800"`) parse in JS and cannot be a Rust `String`.
- **Depth limits in the TypeScript pack:** 16 at `indexer/src/languages/typescript.ts:320,363` and 6 at
  `indexer/src/languages/typescript.ts:474`. One of them cuts long method chains (finding I12).
- **Linear bookkeeping in `build.ts`:** `files.find` per text file (`indexer/src/build.ts:290`), `includes`
  over file lists (`indexer/src/build.ts:353,356,433`), `JSON.stringify` comparisons in `analysis.ts`.
  `resources.ts` compiles `globToRegExp(site.path)` once per file per site, and
  `indexer/src/scip/artifact.ts:397` filters all definitions once per document.

### 3.6 Node APIs in use

**child_process: git** (`indexer/src/files.ts:128-140`). `execFile("git", [...options.args, ...args], {cwd,
maxBuffer: 512 MiB, env: {…, GIT_OPTIONAL_LOCKS: "0"}})`. Any error gives `undefined` (finding I9: discovery
then walks the tree with no `.gitignore`, `indexer/src/files.ts:330-333`). Commands:

- `rev-parse --is-inside-work-tree --show-toplevel` (`indexer/src/files.ts:148`, then a `realpath` compare);
- `ls-files --cached --others --exclude-standard -z` (`indexer/src/files.ts:203`);
- `rev-parse HEAD` (`indexer/src/commit.ts:42`);
- `status --porcelain=v1 -z --untracked-files=all --ignore-submodules=all -- . :(exclude).explainer`
  (`indexer/src/commit.ts:75`);
- in `indexer/src/snapshot.ts`: `rev-parse --git-path info/exclude`, `config --path --get core.excludesFile`,
  `config --list --show-origin -z`.

**child_process: the SCIP tools** (`indexer/src/scip/run.ts:104-177`). `spawn(command, args, {cwd, env, stdio:
ignore/pipe/pipe, detached on POSIX, shell on Windows})`; `process.kill(-pid, "SIGTERM")`, then `SIGKILL`
after 3 s; time-out 10 min or `XPL_SCIP_TIMEOUT_MS`; 256 KiB of each stream kept; 12 lines quoted in errors; 5
warning lines per run. The tools run one after another, never in parallel. `checkedRun` hashes every file
again after the tool ran (`indexer/src/scip/resolvers.ts:118-138`). Commands:

- `npx --yes @sourcegraph/scip-typescript@0.4.0 index --cwd <root> --no-progress-bar --output
  <tmp>/<name>.scip <projects…>`, with cwd = root (`indexer/src/scip/run.ts:404-418`); env adds
  `npm_config_update_notifier/fund/audit=false`, `NO_COLOR=1`, and `NODE_OPTIONS … --max-old-space-size=4096`.
- `npx --yes @sourcegraph/scip-python@0.6.6 index --cwd <root> --project-name <n> --project-version 0.0.0
  --environment <tmp>/environment.json --quiet --output <tmp>/index.scip`, plus `PYTHONPATH` set to repository
  directories (`indexer/src/scip/run.ts:556-578`).
- `go run github.com/scip-code/scip-go/cmd/scip-go@v0.2.7 index --output <tmp>/module-<i>.scip`, with cwd =
  the module inside a private copy, `GOFLAGS += -mod=mod` unless workspace or vendored, and `GOWORK` rewritten
  into the copy. `copyGoTree` copies the whole root with `dereference: true`
  (`indexer/src/scip/run.ts:610-615`).
- The versions are pinned at `indexer/src/scip/run.ts:52-55`, by version only. `go run pkg@v0.2.7` is checked
  by Go's checksum database; the `npx` packages are checked against nothing xpl holds. **Fix finding I1 while
  porting:** do not start `npx` with the indexed repository as cwd.

**fs.**

- Discovery: `readdir` with file types, `lstat`, `readFile`; 64 files read in parallel
  (`indexer/src/files.ts:375`).
- `SourceRepoView.readText` (`readFileSync`, `indexer/src/repo.ts`) blocks `../` and absolute paths but
  follows symlinks.
- Cache read and write (`indexer/src/extraction-cache.ts`): `stat` with bigint, `readdir`, `mkdir`,
  `writeFile` with flag `wx` to `<target>.<uuid>.tmp`, then `rename`.
- Index write (`indexer/src/build.ts`): `.explainer/.gitignore` with `index-*.json`, `cache/`, `revisions/`
  (`indexer/src/build.ts:586`); a temporary `.index-<commit>.json.<uuid>.tmp`, then `rename`; `statSync`.
- wasm and query files (`indexer/src/wasm.ts`, `tags/*.ts`).
- SCIP: `mkdtemp(join(tmpdir(), "xpl-scip-"))`, `cp` recursive with `dereference`, `rm` recursive and forced,
  `existsSync`.
- `indexer/src/snapshot.ts`: `stat` with bigint before and after each read, comparing dev, ino, size, mtimeNs
  and ctimeNs.

**Other modules.**

- **crypto:** `createHash("sha256")` (the hashes of 3.4), `randomUUID()` for temporary names.
- **os:** `tmpdir()` (`indexer/src/scip/run.ts:326`), `homedir()` (`snapshot.ts`, for git's global ignore
  file).
- **timers:** `setImmediate` from `node:timers/promises` as a cancellation point between files
  (`tree-sitter.ts`, `indexer/src/tags.ts:108`); `setTimeout` for the tool time-out and the kill grace
  (`indexer/src/scip/run.ts:137,148`).
- **perf_hooks:** `performance.now()` in `build.ts`, `extraction-cache.ts`, `tree-sitter.ts`.
- **process:** `process.env` (`XPL_WASM_DIR`, `XPL_SCIP_TIMEOUT_MS`, `GOWORK`, `GOFLAGS`, `GOENV`, `GOROOT`,
  `HOME`, `XDG_CONFIG_HOME`, `APPDATA`, `NODE_OPTIONS`, `PYTHONPATH`) and `process.platform`.

**Concurrency.** 64 file reads (`indexer/src/files.ts:375`), 16 extractions (`indexer/src/tree-sitter.ts:65`),
one parser per grammar. Results of the 16 parallel extractions are consumed in source order
(`indexer/src/tree-sitter.ts:65-83`). Everything else is sequential. Extraction is the part that can go to a
thread pool; feed the results back in source order.

### 3.7 The extraction cache

- **Location:** `<root>/.explainer/cache/extraction-v1/<sha256 hex of input>.json`. Fixed; there is no option.
- **Entry:** `{ "input": <string>, "payload": <string>, "checksum": sha256(input + "\0" + payload) }`.
- **`input`** is `JSON.stringify` of `{format: "xpl-extraction@1", revision: 10, indexer: "0.0.0", provider,
  version, grammar, configuration, fingerprint, path, language, source}` in that key order. `fingerprint` is
  the JSON of `[{package, version, file, sha256}]` for the runtime wasm and the grammar wasm. `source` is the
  full file text.
- **`payload`** is the JSON of the pack's `FileFacts` plus `outcome`, `resourceSites`, HTTP sites and
  `warnings`, or a tags file's declarations.
- **A read** needs the stored `input` to equal the expected one and the checksum to match. Failed extractions
  are not stored.
- **The census.** Before use, a directory census must show that `.explainer`, `cache` and `extraction-v1` are
  not aliases of a repository directory. It stats and reads every directory under the root, one at a time,
  follows directory symlinks, and skips only the root `.explainer` and `.git`
  (`indexer/src/extraction-cache.ts:67-86`; finding I10: 10,482 outside directories walked through one link).
  A directory that cannot be read rejects the census and turns the cache off
  (`indexer/src/extraction-cache.ts:118-121`).
- **Freshness** after an xpl upgrade rests on the hand-raised `EXTRACTION_REVISION = 10`, because
  `indexer: pkg.version` is always `"0.0.0"`.
- **The checksum is not authentication.** A forged entry with a recomputed checksum is accepted, and a cloned
  repository can commit this folder (finding I11).
- **Sharing with Rust: do not.** The key contains hashes of `.wasm` files a Rust build does not load, the
  payload contains UTF-16 offsets (the tags identities of 3.2) and the pack-internal `FileFacts` layout, and
  equality is on a `JSON.stringify` string. Give the Rust build its own directory (`extraction-rs-v1`) and
  format, key it on crate versions plus a revision constant, and keep the same envelope idea. Decide whether
  the census is worth its cost before porting it.

### 3.8 What `xpl index` shows that comes from this package

The indexer prints nothing itself. It returns `{index, warnings, exclusions, extraction, work}` and calls
`onProgress`; `cli/src/commands/build-index.ts:157-260` does the printing.

- **Progress events** (`indexer/src/progress.ts`): phases `Discovering`, `Reading`, `Extracting` (with
  `completed` and `total`), `Resolving`, `Provider` (with the provider id), `Finishing`.
- **`extraction`:** `{enabled, scope, hits, misses, writeFailures, wallMs, bypassReason?}`. **`work`:**
  `{heuristicResolutionMs, semanticRuns, semanticMs}`. The CLI prints "Extraction (cache enabled): N hits, M
  misses …", "Cache writes failed: …", "Cache bypassed: <reason>." and "Fresh work: heuristic resolution X ms
  wall; semantic providers N runs, Y ms wall."
- **Warning texts built here** (tests and users see them verbatim):
  - `<path>: <language> extraction failed: <message>` (`indexer/src/tree-sitter.ts:341`);
  - `N file(s) have syntax errors; symbols near these lines may be incomplete: a.ts:12,40, …, and K more`
    (`indexer/src/syntax-errors.ts:85`; 5 files, 3 lines each);
  - `cannot read directory <dir>: <message>` (`indexer/src/files.ts:223`);
  - `syntax provider "<id>" failed (<message>); previous checked facts remain` and `precise provider "<id>"
    failed (<message>); using heuristic references for <languages>` (`indexer/src/build.ts:460-462`);
  - the key-limit texts (`indexer/src/languages/keys.ts:33-41`);
  - the SCIP texts (`indexer/src/scip/resolvers.ts:63-104`, `indexer/src/scip/run.ts:291-304,441-443,473`);
  - the errors for `precise: "require"` (`indexer/src/build.ts:344,456,486`).
- **`exclusions`** lists skipped files by reason (`generated`, `dependency`, `oversized`, `binary`, …). The
  CLI prints the summary lines such as "Excluded files: none." and "Git-ignored files are not counted."
- **A rejected fact is silent.** One out-of-range node removes the file from `analyzedFiles`
  (`indexer/src/providers.ts:198-213,364-381`), and the only trace is `analysis[].diagnostics`, which names an
  internal identity such as `Cargo.toml:00000000`, not a line (finding I3).

### 3.9 Suggested order

1. **Foundations** (sequential, small): `splitLines`, `hashText`/`FileHasher` with shared test vectors,
   `Span`/`pointsToSpan`/`normalizeColumn`, a UTF-16 column helper per line, the id type, the JSON
   serialisation order. Fix findings I2, I5 and I6 here, in the TypeScript code first, so both sides agree.
2. **Discovery and commit id:** `files.ts`, `commit.ts`, `repo.ts`. Testable against the existing JSON
   (`files`, `commit`). Decide finding I9 here.
3. **Symbol assembly and the provider merge:** `symbols.ts`, `providers.ts`, `analysis.ts`,
   `syntax-errors.ts`. From this point a diff tool can compare the two indexes file by file.
4. **Language packs, in parallel** (each is independent and has snippet tests to replay):
   - the config packs with `keys.ts`: `json.ts`, `yaml.ts`, `toml.ts` (the smallest; fixes finding I3);
   - tags: `tags.ts` with `php`, `ruby`, then `rust.ts` (the Rust resolver is separable);
   - `java.ts` (519 lines, self-contained);
   - Go: `go/extract.ts`, `shapes.ts`, `classify.ts`, `signature.ts`, `build.ts`, `modules.ts`,
     `implements.ts`;
   - Python: `python/*.ts` (8 files);
   - TypeScript: `typescript.ts`, `ts-scope.ts`, `ts-modules.ts` (the largest; start early).

   `http.ts` and `resources.ts` walk the same trees and can follow the pack of each language.
5. **Heuristic resolver:** `resolve/heuristic.ts`, single-threaded, same visit order (3.5). It needs all
   packs' facts, so compare it first on facts exported from the TypeScript build. Fix findings I4 and I7 here.
6. **SCIP:** `scip/proto.ts` and `symbol.ts` (pure, parallel with anything), `map.ts`, `artifact.ts`, then
   `run.ts` and `resolvers.ts` (process handling; fix finding I1 while porting).
7. **Cache and snapshot last:** `extraction-cache.ts` (a new format, 3.7), `snapshot.ts`, the `build.ts`
   orchestration, progress events and warning texts.

Throughout: keep one golden corpus (the fixtures plus the temporary repositories of this review: CRLF, BOM,
emoji, invalid UTF-8, `#` paths, duplicate keys) and compare the Rust index with the TypeScript one byte for
byte, minus `tool`. The indexer suite (22,400 lines, about 930 cases) tests packs through source snippets and
the resolver through small repositories; it carries over as golden input and output pairs. The real SCIP tools
never run in `npm test` (`indexer/test/scip-integration.test.ts:28` is skipped unless `XPL_TEST_SCIP=1`;
`indexer/test/snapshot.test.ts:187` skips without `XPL_TEST_SCIP_PYTHON`).

## 4. CLI

Scope of the report: `packages/cli/src`, 78 files and 24,383 lines; `packages/cli/test`, 58 files and 27,934
lines.

### 4.1 Command table

`COMMANDS` is `cli/src/cli.ts:45-76`. Help, errors and the completion scripts
(`cli/src/commands/completion.ts`) are generated from that one table. R = reads; W = files written (all under
`.explainer/` unless noted); Det = the same input gives the same bytes; Net = network; Git and the last column
= processes started.

| Command | R | W | Det | Net | Git | Other children / server |
|---|---|---|---|---|---|---|
| `index` | source tree | `index-<commit>.json`, `.gitignore`, `cache/extraction-v1/` | yes (the index holds no time; one hash depends on the locale, I6) | only through the SCIP tools | yes | `npx`, `go` with `--precise` (indexer) |
| `outline` | index | no | yes | no | `git remote` (repo name) | no |
| `show` | index, source, guides | no | yes | no | `git remote`; `git show` for base text | no |
| `refs` | index | no | yes | no | no | no |
| `search` | index, source | no | yes (a JS regex with `--regex`) | no | no | no |
| `guides` | all explainers | no | yes | no | no | no |
| `start` | index | new explainer, draft patch in `tmpdir()/xpl-first-guide-*` | no (temp path, time) | no | yes | runs index and draft in process |
| `update` | index, explainer | index, explainer, patch (`-o` or `tmpdir()/xpl-update-*`) | no | no | yes | no |
| `live` | all | index files, explainer, `live/<name>.json`, `.gitignore` | no | no | yes | HTTP server; `claude` with `--backend claude`; browser |
| `new` | index | explainer | no (created time) | no | `git remote` | no |
| `apply` | index, explainer, patch or stdin | explainer | yes apart from provenance times | no | no | no |
| `validate` | index, explainer | no | yes | no | no | no |
| `anchors` | index, explainer, source | no | yes | no | no | no |
| `resolve` | index, explainer | explainer with `--write` (it always takes the lock) | yes | no | no | no |
| `status` | index, explainer, requests | no | yes | no | maybe (change base) | no |
| `feedback` | explainer, requests | `requests.json`, export file | no (times, uuids) | no | no | no |
| `revise` | explainer, requests | `revisions/<run>/…`, explainer on `--accept`, `-o` file | no | no | no | no |
| `lint` | explainer or patch | no | yes | no | no | no |
| `ready` | index, explainer | no | yes | no | no | no |
| `health` | index, source | no | yes | no | no | no |
| `change` | index, explainer | explainer | yes for fixed commits | no | yes (rev-parse, merge-base, diff, ls-files) | no |
| `pr` (prepare, create, finish, link, check-link, cleanup) | PR data | cache dir (default `~/.cache/xpl/pr`), handoff and result files | no | `gh api`, `git fetch` from github.com | yes | `gh`; a child `xpl` through the skill launcher |
| `draft` | index, explainer, source | `-o` file | yes within one locale (L4) | no | `draft change` reads git | tree-sitter for `path` |
| `view` | all | through HTTP: explainer, `requests.json` | n/a | no | `git show` per base file | HTTP server; `open` / `xdg-open` / `cmd` |
| `service` | all | `service/*`, index (watch), explainer, requests | n/a | loopback `fetch` | yes | a detached copy of itself; `claude` |
| `bundle` | index, explainer, source | one HTML file | yes for fixed input (check `generatedAt`-style fields in core) | no | `git show` for base files | no |
| `stage` | as bundle | `<dir>/version-*/{index.html,manifest.json}`, `current` symlink | no (version id, time) | no | yes | no |
| `doctor` | install files | no | no | `registry.npmjs.org` (1.5 s, off with `XPL_NO_UPDATE_CHECK=1`) | `git --version` | `npx`, `go`, agent `--version`, `node <skill>/bin/xpl --version` (5 s each) |
| `skill` | bundled skill | skill folder under `~/.claude` / `~/.agents` / the repo | yes | no | no | no |
| `completion` | command table | no | yes | no | no | no |

Hidden: `__smoke` (a self-test of the built artifact) and `help [command]`.

- `draft` has the kinds `change`, `repo`, `path`, `map`, `class`, `states` and `data`.
- `pr` has six actions in code (`cli/src/commands/pr.ts:67-142`).
- `cli/src/commands/draft.ts` uses tree-sitter directly (`ParserPool`, `control-blocks.ts`) for `draft path`.
  That is indexer work done in the CLI at command time; the control blocks could be an indexer function.
- A read-only `resolve` takes the write lock (`cli/src/commands/resolve.ts:77`; finding L5).
- Every command reads and parses the whole index JSON again and hashes every indexed file for the staleness
  check (about 0.2 s at 95k lines), unless `XPL_SKIP_STALE_CHECK` is set.
- Index selection has six rules (`cli/src/repo.ts:208-232`). One of them is the watch pointer: a `watch.json`
  that is not `stopped` wins (`cli/src/repo.ts:214-215`), even when its owner is gone (finding L2).

### 4.2 Argument parsing, errors, exit codes

- **Two passes** of `node:util parseArgs` (`cli/src/cli.ts:363-439`, `cli/src/args.ts`). Pass 1: global
  options only, non-strict, with tokens, to find the command word. Pass 2: strict, the command's options plus
  the globals. Global options may come before or after the command: `--root <dir>`, `--json`,
  `--index <file>`, `--help/-h`, `--version/-v`.
- **`parseArgs` rules to copy:** `--name=value` and `--name value`; short flags only where declared
  (`-h -v -i -o`); `--` ends options; a string option followed by something that starts with `-` is an
  "ambiguous argument" error; a repeated string option keeps the last value unless the option is a list;
  booleans take no value (`--flag=x` is an error).
- **Messages.** `args.ts` rewrites Node's English messages by regex (`Unknown option '…'`,
  `Option '…' argument is ambiguous`). The Rust parser must produce xpl's final texts directly; the tests
  assert them.
- **Accessors:** `flag`, `str`, `list` (comma split, trimmed, repeated options joined), `int` (with `min` and
  `max`, and a UsageError text), `choice`. `revise --select "a, b"` splits on `,` without trimming
  (`cli/src/commands/revise.ts:76-77`), unlike `Args.list` (suspected).
- **"Did you mean":** Levenshtein distance ≤ 2 over command names (also a prefix match) and over the option
  names of the command. `xpl hlep` gives no suggestion, because `help` is not in the table.
- **Exit codes:** 0 ok; 1 for a `CliError`, a failed check (`validate`, `lint`, `ready`, a rejected `apply`)
  and unknown exceptions; 2 for a `UsageError` and for no command; 130 for a cancelled `index` (SIGINT,
  `build-index.ts`). A `CliError` can carry its own code.
- **Three usage errors exit 1 today** (finding L8): `cli/src/commands/feedback.ts:55`,
  `cli/src/commands/revise.ts:63-71`, `cli/src/commands/build-index.ts:146`. Decide whether to copy or fix.
- **Output:** results on stdout; `error: …` and `warning: …` on stderr; a usage error adds the wrapped usage
  line and `Run "xpl <cmd> --help" for details.` Unknown option: exit 2, the usage line, and for example "Did
  you mean: --depth?".
- **With `--json`:** one object, `JSON.stringify(x, null, 2)`, `{ok:true, …data, warnings?}` or
  `{ok:false, error, usage?, …extra}` on stdout, and nothing on stderr. Key order is insertion order, and
  tests compare text in places. `doctor --json` builds its own envelope (`cli/src/commands/doctor.ts:263`) and
  prints through `ctx.out`, so collected warnings are not in it.
- **Help:** wrapped at 110 columns (`HELP_WIDTH`), continuation lines indented under the first option,
  `[kind]` tagged rows for `draft`, and a last line that points to `cli.md` and
  `https://krimvp.github.io/xpl/docs/reference/`. `cli.test.ts` checks the shape (short help: at most 8 prose
  lines).
- **No colours anywhere.** TTY checks: only `process.stderr.isTTY` (`cli/src/cli.ts:79`) to print index
  progress lines (`cli/src/commands/build-index.ts:164,188`), and `process.stdin.isTTY` to refuse `apply -`
  with no pipe (`cli/src/commands/apply.ts:29`).
- **Paths:** `--root` must be an existing directory. Paths in options resolve against the cwd, guides against
  the root. `xpl index --commit` accepts only letters, digits, `.`, `_` and `-`.
- **Pipes:** piping into `head -1` exits 0 quietly (the EPIPE handler, `cli/src/main.ts:14`).
- **Duplicated formatting.** The line format `<line> <offset>│ code` is built three times
  (`cli/src/commands/show.ts:283,430`, `cli/src/commands/anchors.ts:428`). Sizes and plurals are shared
  (`cli/src/format.ts`).
- **Error texts from Node.** `fileErrorText` embeds Node's `ENOENT: no such file or directory, open '…'`
  strings; tests match parts of them.

### 4.3 Child processes

Git is never run through a shell.

**git** (`cli/src/git.ts:22`, async `execFile`; `cli/src/git.ts:93`, sync). Env = the parent's plus
`GIT_OPTIONAL_LOCKS=0` and `GIT_TERMINAL_PROMPT=0` (`cli/src/git.ts:15-40`); max output 512 MiB; cwd = root.
Revisions that are empty or start with `-` are refused; `git show` accepts only a full 40-hex sha and
`./<path>`.

- `git rev-parse --is-inside-work-tree`, `git rev-parse --show-toplevel`, `git rev-parse HEAD`
- `git rev-parse --verify --quiet <rev>^{commit}`
- `git merge-base <a> <b>`
- `git show <40-hex>:./<path>` (sync; the only sync child)
- `git -c core.quotepath=off diff -M --no-color --no-ext-diff --no-textconv --relative --name-status -z <base>
  [<head>] -- . ':(exclude).explainer'`
- the same with `-U0 --src-prefix=a/ --dst-prefix=b/` in place of `--name-status -z` (hunks are parsed from
  text)
- `git -c core.quotepath=off ls-files --others --exclude-standard -z`
- `git remote get-url origin`, `git remote` (`cli/src/repo-name.ts:95`, 5 s time-out, reads `process.env`
  directly)
- The indexer has its own git calls for discovery (section 3.6).

**The PR flow** (`prProcess` at `cli/src/pr.ts:89`; time-out 120 s; 32 MiB). Env adds `GH_PROMPT_DISABLED=1`,
`GIT_TERMINAL_PROMPT=0`, `GIT_OPTIONAL_LOCKS=0`, `GCM_INTERACTIVE=Never`. It removes `GIT_DIR`,
`GIT_WORK_TREE`, `GIT_INDEX_FILE`, `GIT_COMMON_DIR`, `GIT_OBJECT_DIRECTORY`,
`GIT_ALTERNATE_OBJECT_DIRECTORIES`, `GIT_NAMESPACE`, `GIT_SHALLOW_FILE`, and `GIT_CONFIG_PARAMETERS` for the
child xpl (`cli/src/pr-creation.ts:98`).

- `gh api --hostname github.com repos/<owner>/<repo>/pulls/<n>`; `gh api repos/<repo>`
- `gh api --paginate --slurp repos/<repo>/issues/<n>/comments?per_page=100`
- `gh api --method PATCH|POST|DELETE repos/<repo>/issues/[comments/<id>|<n>/comments] -f body=<text>`
- git, with the prefix `-c core.hooksPath=/dev/null -c core.fsmonitor=false --git-dir=<repo>/.git
  --work-tree=<repo>`: `init --quiet --template=`; `fetch --quiet --no-tags --no-recurse-submodules --depth=1
  https://github.com/<repo>.git <sha | refs/pull/<n>/head>`;
  `-c submodule.recurse=false checkout --quiet --detach <sha>`; `ls-tree -r -z <head>`; `rev-parse HEAD`.
  After the checkout every blob hash of the work tree is compared with `git ls-tree`
  (`cli/src/pr-checkout.ts`). The cache folder carries an ownership marker, and results are written read-only.
- The child xpl: `process.execPath <skill>/bin/xpl <cmd> --root <repo> --index <idx> --json`, with `XPL_CLI`,
  `GIT_DIR`, `GIT_WORK_TREE`, `GIT_CONFIG_COUNT=2` and the matching `GIT_CONFIG_KEY_n`/`VALUE_n`. In Rust,
  `process.execPath` becomes `std::env::current_exe()`, and the skill launcher (`bin/xpl`, a Node script
  today) must change with it.
- `xpl pr prepare` passes `--precise` through to the child `xpl index` on the PR head (finding L11); the
  default is `off`.

**claude** (`cli/src/claude-runner.ts:175`). `process.execPath -e <launcher> -- <claude args>`; the launcher
spawns `claude` and reports on fd 3.

- Args: `--print --output-format json --no-session-persistence --restricted --permission-mode dontAsk
  --permission-prompts none --tools Read,Glob,Grep,Write --settings <json> --strict-mcp-config --mcp-config
  '{"mcpServers":{}}' --disallowedTools 'mcp__*' --add-dir <root> <skillDir>`.
- The settings JSON is `{disableAllHooks:true, permissions:{allow:["Edit(/<output>)"],
  deny:["Edit(/<root>/**)", "Edit(/<skillDir>/**)"]}}`.
- cwd = `mkdtemp(tmpdir()/xpl-claude-)` or `xpl-live-`; env = the caller's env; `detached` except on win32
  (its own process group, `cli/src/claude-runner.ts:206`).
- stdio = 4 pipes. The prompt is written to stdin. fd 3 is a lifeline: the parent writes `start`, the child
  answers `{code}`.
- Time-out 300 s by default (`--job-timeout`); stdout capped at 1 MB; a stderr tail of 8,000 chars. The output
  must be a regular file with one link and at most 5 MB. The process group is killed on time-out.
- The Node launcher exists only to get the lifeline pipe. In Rust spawn `claude` directly with
  `pre_exec(setsid)` and keep the same group kill and `/proc` scan.
- **`/proc`.** `cli/src/job-process.ts` reads `/proc/<pid>/stat` start ticks and
  `/proc/sys/kernel/random/boot_id`, with a 2 s cleanup deadline. On other platforms it throws
  (`cli/src/job-process.ts:34-36`, reached from `cli/src/claude-runner.ts:264`; finding L10). This is the only
  code that reads `/proc`.

**The background service** (`cli/src/commands/service.ts:225`).
`process.execPath <xpl.mjs> service start … --json`, detached, with an IPC channel; the parent waits at most
15 s for `{type:"xpl-service-ready"}`. Node IPC does not exist in Rust: use a pipe (the child writes one line)
or poll `instance.json` and `/api/service`. The child's stdout and stderr go to
`.explainer/service/service.log` (opened 0600). `alive(pid)` is `process.kill(pid, 0)` and counts EPERM as
alive (`cli/src/commands/service.ts:129-136`).

**The browser** (`cli/src/commands/view.ts:13-25`). `open <url>` (darwin), `cmd /c start "" <url>` (win32),
`xdg-open <url>`; detached, stdio ignored, errors ignored.

**doctor** (`cli/src/commands/doctor.ts`). `git --version`, `npx --version`, `go version` (env
`GOTOOLCHAIN=local`, `GOENV=off`, `HOME=""`, …), `<claude|codex|pi|droid> --version`,
`node <skill>/bin/xpl --version`; 5 s each.

### 4.4 Environment variables

- **Read by the CLI:** `XPL_WASM_DIR` (`cli/src/main.ts:11`); `XPL_DEBUG` (`cli/src/main.ts:23`,
  `cli/src/cli.ts:474`: print stacks); `XPL_VIEWER_HTML` (`cli/src/viewer-html.ts:30`); `XPL_SKIP_STALE_CHECK`
  (`cli/src/repo.ts:329`, a truthy flag); `XPL_NO_UPDATE_CHECK` (`cli/src/commands/doctor.ts:232`, exactly
  `"1"`); `HOME` (`cli/src/setup.ts:25-26`, before `os.homedir()`); `XDG_CACHE_HOME`
  (`cli/src/pr-checkout.ts:92`).
- **Read by the indexer:** the list in section 3.6 (`XPL_WASM_DIR`, `XPL_SCIP_TIMEOUT_MS`, the Go variables,
  `HOME`, `XDG_CONFIG_HOME`, `APPDATA`, `NODE_OPTIONS`, `PYTHONPATH`).
- **Set for children:** `XPL_CLI`, and the `GIT_*`, `GH_*` and `GCM_*` values of section 4.3.
- **Tests and scripts:** `XPL_TEST_SCIP`, `XPL_TEST_SCIP_PYTHON`, `XPL_TEST_CLAUDE_ANSWER`,
  `XPL_CHROMIUM_PATH`.
- **Injected or global.** Most code reads `ctx.env` (injected). `cli/src/repo-name.ts:102`,
  `cli/src/git.ts:15`, `cli/src/main.ts` and `cli/src/cli.ts:474` read `process.env` directly.

### 4.5 The HTTP server

`cli/src/server.ts`, 934 lines. This section merges the server side (CLI report) with what the page sends and
expects (viewer report). `viewer/e2e/server.spec.ts` serves these routes from Playwright's request
interception and says in its header that the recorded requests "are the contract `xpl view` has to serve". It
is the closest thing to a written contract and can be reused against a Rust server.

**The listener.** `node:http`, one listener, default `127.0.0.1:4747`. If the default port is busy and none
was asked for, it retries on port 0 (`cli/src/commands/view.ts:46-66`). `service` takes
`args.int("port") ?? saved?.port` (`cli/src/commands/service.ts:421`) and saves `server.port` (line 536), so a
saved fallback port has no fallback (finding L7). No TLS, no keep-alive tuning, no compression. In Rust a
small blocking server (a thread per connection) is enough; nothing streams. There is no SSE and no WebSocket:
only polling.

**Every response:** `Cache-Control: no-store` and `X-Content-Type-Options: nosniff`. No CORS headers at all.

**Guards, in order:**

1. The Host allow-list: `localhost`, `127.0.0.1` or `[::1]` with the right port. It is set only on loopback
   binds (`cli/src/server.ts:913-914`, checked at `cli/src/server.ts:356`). A non-loopback bind has no Host
   check and no token (finding L1). Only `xpl view` has `--host`; `service` and `live` always bind `127.0.0.1`
   (`cli/src/commands/service.ts:520`).
2. The method table: 405 with `Allow`. OPTIONS gives 405.
3. For POST and PUT: `Content-Type: application/json` (else 415); `Origin` must be same-origin when present
   (else 403); body at most 8 MiB (413 with `Connection: close`); the body must be a JSON object with exactly
   the expected keys.

**Errors:** `{error, …extra}`. `CliError.extra.status` picks the status, else 400; unknown errors give 500.

**What the page calls.** All calls are in `viewer/src/data.ts`, class `ServerApi`
(`viewer/src/data.ts:112-398`). The base is `bundle.server.api` (`/api`). Every request carries
`X-Xpl-Attachment: encodeURIComponent(JSON.stringify({root, guide}))` when the bundle has an attachment
(`viewer/src/data.ts:237-248`) and times out after 5 s unless noted. Ids in paths are `encodeURIComponent`
with `:` left readable (`/views/view:overview`).

| method, path                              | `data.ts` lines | request                                              | response the viewer expects                                              |
| ----------------------------------------- | --------------- | ---------------------------------------------------- | ------------------------------------------------------------------------ |
| GET `/explainer`                          | 368-381         | `If-None-Match: <etag>`                              | 304, or 200 with the explainer JSON and an `ETag` header                 |
| GET `/bundle`                             | 144-147         |                                                      | a `ViewerBundle` as JSON; `server.attachment` must equal the page's      |
| GET `/export`                             | 138-141         |                                                      | the same, complete, with fresh source and `exportInfo`                   |
| GET `/file?path=`                         | 285-299         |                                                      | text; or a JSON string, or `{text}` / `{content}`                        |
| GET `/base-file?path=`                    | 302-307         |                                                      | text                                                                     |
| PUT `/views/<id>`                         | 340-350         | `{type, ...changed fields}`                          | any 2xx                                                                  |
| PUT `/tours/<id>`                         | 353-362         | `{title, steps}` (the whole tour)                    | any 2xx                                                                  |
| PUT `/edits`                              | 310-326         | `{version: {explainerHash, sourceHash}, edits: UserEdit[]}` | `{explainer, inverse: UserEdit[]}`; 409 on a version or field conflict |
| PUT `/review`                             | 329-337         | `{review}`                                           | any 2xx; 4xx means "inspect again"                                       |
| GET `/requests`                           | 383-387         |                                                      | `{requests: FeedbackRequest[]}`                                          |
| POST `/requests`                          | 389-397         | one `FeedbackRequest`                                | any 2xx                                                                  |
| GET `/guides`                             | 148-154         |                                                      | `{guides: (GuideDescriptor \| {id, metadataError})[], errors: {id, error}[]}` |
| GET `/live`                               | 157-162         |                                                      | `LiveStatus`, or 404 when the server is not `xpl live`                   |
| GET `/watch`                              | 164-170         |                                                      | `WatchAttention`, or 404 on an older service                             |
| POST `/watch`                             | 172-186         | `{action: pause\|resume\|stop, instanceId}`, 120 s   | `WatchAttention` (nothing is read after `stop`)                          |
| GET `/jobs`                               | 188-193         |                                                      | `{available, reason, jobs: Job[]}`, or 404                               |
| POST `/jobs`                              | 194-204         | `{id, selectedRequestIds}`, 120 s                    | `{job}`                                                                  |
| POST `/jobs/<id>/cancel\|retry`           | 205-215         | `{}` or `{expectedAttempt}`, 120 s                   | `{job}`                                                                  |
| POST `/jobs/<id>/review\|accept`          | 216-230         | `{attemptId, reviewToken?, decisions?}`, 120 s       | `{review: RevisionReview}`                                               |
| GET `/answers`                            | 113-116         |                                                      | `{available, reason, jobs: AnswerAttempt[]}` (shape at lines 96-109)     |
| POST `/answers`                           | 118-126         | `{id, requestId}`                                    | any 2xx                                                                  |
| POST `/answers/<id>/retry\|cancel`        | 128-136         | `{expectedAttempt}` or `{}`                          | any 2xx                                                                  |

**What the server adds to that table:**

- `GET|HEAD /` and `/index.html`: the viewer HTML with the bundle injected (section 5.2). `?guide=<name>`
  serves another guide read-only (cap 20 MiB). The server also reads `?attachment=`
  (`cli/src/server.ts:552-557,366`); the viewer writes both into its links.
- `GET /api/guides[?id=]`, `GET /api/bundle`, `GET /api/export` (bundle plus readiness).
- `GET /api/explainer`: pretty JSON. `ETag` = sha1 of (text + source fingerprint + instance id);
  `If-None-Match` gives 304. The page polls this every 2 s. This is the whole live-reload mechanism.
- `GET /api/file?path=`: the path must be in the index (400 for a bad path such as `../../etc/passwd`, 404
  "not in the index"). `GET /api/base-file?path=`: changed files only, the text from `git show`.
- `PUT /api/edits`: the header `X-Xpl-Attachment` is the URI-encoded JSON `{root,guide}`; the body is
  `{version,edits}`; 409 on a mismatch. The server compares `explainerHash` and `sourceHash` strictly
  (`cli/src/server.ts:668-675`) and answers "This explanation changed since you inspected it. Reload and
  inspect it before saving."
- `PUT /api/review` (`{review}`), `PUT /api/views/<id>`, `PUT /api/tours/<id>` (id at most 200 chars). All are
  applied as a `user` patch through `applyPatch`.
- `GET|POST /api/requests`: POST gives 201. It also accepts the old shape
  `{elementId|id, note ≤ 5000, kind, view ≤ 200, label ≤ 500}` and stores it as outdated.
- `GET /api/live`: 404 unless the server was started by `xpl live`.
- Only under `xpl service`: `GET /api/service`; `POST /api/service/stop` (Bearer token); `GET|POST /api/watch`
  (`{action: pause|resume|stop, instanceId}`; token, or attachment plus instance id; 403 without);
  `GET|POST /api/jobs`; `GET|POST /api/answers`; `GET /api/jobs/<uuid>`; `GET|POST /api/jobs/<uuid>/review`;
  `POST /api/jobs/<uuid>/accept` (`{attemptId, reviewToken}`); `POST …/cancel|supersede|retry`
  (`{expectedAttempt}`).
- `/favicon.ico`: 204 with `max-age=3600`, the one cached response.

**How the page reads errors.** For a non-2xx the viewer reads the body as JSON `{error}` or `{message}`, else
as text, and builds `"<status> <statusText>: <detail>"` (`viewer/src/data.ts:265-282`). The store then decides
by matching that string: `^4\d\d` drops a rejected author or review write (`viewer/src/store.ts:1354,1719`),
`^\d{3}` means "service unavailable" and anything else "disconnected" (`viewer/src/store.ts:2221`), and `^404`
on an unmanaged server stops polling for good (`viewer/src/store.ts:2228`). `viewer/src/data.ts:257` fakes a
`"409: ..."` message to fit. So the status code and a JSON `error` field are part of the contract.

**Polling** (`viewer/src/store.ts:2143-2246`, every 2 s while the tab is visible): GET `/watch` (managed
services), GET `/jobs`, GET `/live` (live pages), GET `/explainer` with the ETag; on a 200, GET `/bundle`,
then GET `/file` for every file the page had loaded that the new bundle lacks. The ETag must change whenever
the explainer, the index or the served source changes, and stay the same otherwise. The feedback panel adds
GET `/answers` and GET `/requests` once per second while open
(`viewer/src/components/FeedbackPanel.tsx:140-144`).

**Concurrency.** The server is stateless: it reads the explainer again for each request. Write handlers run
one at a time through a promise chain and then take the repository lock, so `xpl apply` in a terminal and the
page never fight. With threads in Rust, use one mutex for the same effect. The job worker runs beside the
server in the same process and holds at most one running job.

**The control client.** `xpl service` uses global `fetch` with a 1.5 s time-out against `instance.url`.

### 4.6 Watching and timers

- **No `fs.watch` or inotify anywhere.** `settleBuilds` in `cli/src/watch.ts` polls input metadata (a stat of
  each discovered file) every 500 ms. A build starts after 300 ms without change; there is one attempt per
  input revision; a build whose inputs moved is discarded. A test asserts that an unchanged poll reads no file
  content (`cli/test/watch.test.ts:246`).
- **`xpl live`:** the same cycle, plus the agent run after `--agent-quiet` seconds of quiet (default 20); it
  polls every 500 ms. It chooses its base in this order: `--since`; the merge-base with `origin/HEAD`,
  `origin/main`, `origin/master`, `main`, `master`; the remembered `live/<name>.json` (`xpl-live-state@1`);
  `HEAD`.
- **Other timers:** lock retry 20 ms with a 30 s deadline (`cli/src/fsutil.ts:46`); service start wait 15 s;
  stop wait loop 20 ms (`cli/src/commands/service.ts:401`); job cleanup 2 s; Claude time-out 300 s; `contact`
  1.5 s; doctor children 5 s; `prProcess` 120 s; repo-name git 5 s; page poll 2 s.
- **Signals:** `view`, `service` and `live` stop on SIGINT and SIGTERM (`cli/src/commands/view.ts:40-43`);
  `index` turns SIGINT into exit 130. All go through an `AbortSignal` in `Io`. Plain commands (`apply`,
  `resolve --write`, `new`, `change`, `feedback`) install no SIGINT handler (suspected: Ctrl+C during a write
  leaves the lock).
- **In Rust:** a signal flag checked in the poll loops is enough. No async runtime is needed anywhere in this
  package.

### 4.7 Files written and their formats

- **All JSON files:** `JSON.stringify(value, null, 2) + "\n"` (`cli/src/fsutil.ts:75`), written to
  `.<name>.<pid>.<8 hex>.tmp` in the same folder and renamed (`atomicWrite`, `cli/src/fsutil.ts:11-29`).
  Symlink targets are followed; a non-regular target (FIFO, `/dev/null`) is written in place. The temporary
  file gets the default mode, so a `600` file becomes `644`, and there is no `fsync` (finding L6).
  Byte-equality rules: section 1.7.
- **Locks:** an empty directory `<realpath(dir)>/<basename>.lock` (`cli/src/fsutil.ts:31-54`), retried every
  20 ms for 30 s, released in `finally`, never stolen. It holds no PID and no time, so nothing can tell a
  stale lock from a live one (finding L5). Every explainer write goes through `withLockedExplainer`
  (`cli/src/commands/apply.ts`) or `withRepositoryLock` plus `atomicWrite`; a grep of all write sites found
  none that bypasses it. Cross-process serialisation is tested with real processes
  (`cli/test/fsutil.test.ts:17`).
- **`.explainer/`:**
  - `<name>.explainer.json` (the schema is in core);
  - `requests.json`: an array of request records with `id` (uuid), `at` (ISO time) and
    `outcome{revision,status,reason,at}`;
  - `revisions/<runId>/{run.json, previous.json}` (`code-explainer/revision@1`; states selected → proposed →
    reviewed → committing → committed → done);
  - `live/<name>.json` (`xpl-live-state@1`);
  - `.gitignore`: lines appended when missing. The managed list is `index-*.json`, `cache/`, `revisions/`
    (`indexer/src/build.ts:586`); `cli/src/live.ts:95-97` adds `live/` and the live guide. Nothing adds
    `service/` (finding L3).
- **`.explainer/service/`** (folder mode 0700):
  - `context.json` (`xpl-service-context@1`: root, guide, backend, port, index, jobTimeout; it also holds the
    absolute skill path);
  - `instance.json` (instance id, pid, url, token = 32 random bytes as hex, state). The token is the bearer
    token for `/api/service/stop` and `/api/watch`;
  - `watch.json` (`xpl-watch@1`);
  - `jobs.json` (`xpl-jobs@1`: `{schema, root, jobs}`; validated strictly on read, including `Date.parse` of
    the time stamps; error text at most 5,000 and progress at most 2,000 UTF-16 units; it holds requests, and
    frozen source snapshots for answer jobs). The ledger has attempt fences and an owner check on each
    mutation, and a corrupt ledger is refused, not replaced (`cli/test/jobs.test.ts:547`);
  - `service.log`, `interrupted-<id>.json` (old tokens), `decisions-<attempt>.json`,
    `proposal-<attempt>.json`.
  - Five files with separate schemas, and three places that judge liveness (`alive`/`contact` in `service.ts`,
    `watch-state.ts`, `job-process.ts`). One function "who owns this repository now" would remove finding L2.
- **Bundle HTML** (`cli/src/commands/bundle.ts`, `core/src/bundle.ts`): section 5.2. `bundle` and `stage` pack
  the index (`packIndex`); `view` does not.
- **`stage`:** `<dir>/version-XXXXXX/{index.html, manifest.json}` (files 0444, folder 0555); the `current`
  symlink is swapped by renaming `.current-<uuid>`; the lock is `current.lock`.
- **PR cache:** `<cache>/…/.xpl-pr-owned.json`, `input.json`, `handoff.json`, `result-*/{guide.html,
  guide.explainer.json, index.json, result.json}` (0444).
- **Skill install** (`cli/src/setup.ts`): files copied from `dist/skill/code-explainer`, plus
  `xpl-install.json` `{version, cli, files}` (a sha256 per file). It verifies artifact hashes, stages next to
  the target, swaps by rename with a backup, and refuses targets it does not manage or that the user edited.
- **Ids and randomness:** `randomUUID()` for requests, jobs, attempts, runs and instances; `randomBytes` for
  tokens and temporary names.
- **`node:path`:** the draft code uses `posix` functions on index paths; file system code uses the platform
  flavour and `toPosix`. `realpath` is used to compare roots (the macOS `/private` prefix, case-insensitive
  volumes).
- **URLs:** `new URL(req.url, base)`, `decodeURIComponent` of the attachment header, `searchParams.get`.

### 4.8 What the build embeds and how it is found at run time

- **Build order** (`package.json` `build`): the viewer first, then `packages/cli/build.ts`, which refuses to
  run without `packages/viewer/dist/index.html`.
- **`dist/`:** `xpl.mjs` (an esbuild bundle of cli, core and indexer; ESM, shebang `#!/usr/bin/env node`);
  `viewer.html` (a copy of the viewer's single HTML file); `wasm/` (the grammar `.wasm` files, the
  `web-tree-sitter.wasm` runtime and `rust-tags.scm`, `ruby-tags.scm`, `php-tags.scm`);
  `skill/code-explainer/**` (a copy of the product skill and its `bin/xpl` launcher); `README.md`, `LICENSE`;
  `package.json` (name `@krimvp/xpl` from `publishName`, `bin: {xpl: "xpl.mjs"}`, `engines.node >= 22.12`,
  `files`); `integrity.json` (`{version, files: {path: sha256}}` over everything in `dist`, read by
  `xpl doctor`).
- **Lookup is relative to the running file:** `dirname(fileURLToPath(import.meta.url))` (`artifactDir`,
  `cli/src/setup.ts:14-15`; `cli/src/main.ts:10-11` for wasm unless `XPL_WASM_DIR`). The viewer page:
  `XPL_VIEWER_HTML`, else `viewer.html` beside `xpl.mjs`, else the source tree
  (`cli/src/viewer-html.ts:5-21`). `pkg.version` is imported from `package.json` at build time.
- **For one static binary:** `include_bytes!` the viewer HTML, the skill tree and the tag queries; link the
  tree-sitter grammars natively. Keep the `XPL_VIEWER_HTML` override. `doctor`'s "artifact" check and
  `skill install` verify files against `integrity.json` today; with embedded assets that becomes a check of
  what was installed against the embedded hashes. The skill launcher `bin/xpl` must become a shell stub or a
  recorded absolute path to the binary (`xpl-install.json` already stores `cli`).
- **Licence notices.** The shipped `viewer.html` and `xpl.mjs` carry no third-party notices today (finding
  P3); a binary that embeds them inherits the gap.

Section 5.7 lists everything else that assumes a Node bundle.

### 4.9 Tests, and a split for parallel porting

**The harness.** About 700 cases run the real `run(argv, io)` in process on a fixture copy and assert on
output, exit code and files. `invoke` in `cli/test/helpers.ts` passes `out`, `err`, `cwd`, `env`, `signal`,
`readStdin` and `onServer`. A Rust binary cannot be driven that way. Most cases need only argv, cwd, env,
stdin, stdout, stderr and the exit code, so they can be pointed at a binary. The ones that use `onServer`,
`signal` or spies (service, watch, jobs, live, revise, requests) need a different seam. Mocks are rare:
`vi.spyOn` on `rename` or `readFile` in four files, each to inject a failure at one point. `cli/src/main.ts`
is outside the harness (EPIPE exit, `XPL_WASM_DIR` selection, the mapping of a thrown error to exit 1, the
`XPL_DEBUG` stack).

**Skipped by environment:** `cli/test/answers.test.ts:516` (needs `XPL_TEST_CLAUDE_ANSWER=1`),
`cli/test/bundle.test.ts:587` (needs the built viewer), `cli/test/completion.test.ts:84,117` (need zsh and
fish), `cli/test/setup.test.ts:115` (needs Go), `cli/test/index.test.ts:252` (skipped on win32).

**Shared base first, 2.4k lines:** `args.ts` 172, `context.ts` 81, `errors.ts` 33, `format.ts` 99, `fsutil.ts`
150, `git.ts` 316, `repo.ts` 471, `command.ts` 18, `cli.ts` 486, `main.ts` 25, `target.ts` 140, `repo-name.ts`
141, `index-options.ts` 31, `guide-library.ts` 109, `inventory.ts` 51, `readiness.ts` 44, `viewer-html.ts` 49.
It fixes the `Ctx`/`Io` shape, the error and JSON envelope, the lock and the atomic write, index selection,
and the test harness that runs the binary. Settle the sort order (section 1.3) here.

| Group | Files | Lines | Depends on |
|---|---|---|---|
| 1. Read and query | `commands/{build-index,outline,show,refs,search,guides,health,anchors,status}.ts`, `outline-tree.ts`, `ref-data.ts`, `attention.ts` | 3.6k | base, core, indexer |
| 2. Explainer writes | `commands/{new,apply,resolve,change,validate,lint,ready,feedback,revise,start,update}.ts`, `lint.ts`, `revision.ts`, `requests.ts`, `answers.ts` | 3.1k | base, core (`applyPatch`); `start` and `update` call group 3, port them last |
| 3. Drafts (pure) | `draft.ts`, `draft-{map,class,states,data}.ts`, `outside.ts`, `live-draft.ts`, `control-blocks.ts`, `commands/draft.ts` | 7.9k | base, core; tree-sitter only in `control-blocks.ts`. Split `draft.ts` into change, repo and path first; three people can then work in this group |
| 4. Server and service | `server.ts`, `commands/{view,service,live}.ts`, `jobs.ts`, `job-process.ts`, `claude-runner.ts`, `watch.ts`, `watch-control.ts`, `watch-state.ts`, `live.ts` | 4.1k | base, group 2 (`requests`, `revision`, `answers`), bundle data from group 5 |
| 5. Bundle, stage, PR, setup | `commands/{bundle,stage,pr,doctor,skill,completion}.ts`, `bundle-data.ts`, `stage.ts`, `pr.ts`, `pr-checkout.ts`, `pr-creation.ts`, `pr-link.ts`, `setup.ts` | 3.3k | base, core bundle format |

**Order of risk:** group 4 (process groups, the IPC replacement, ledger recovery, timing tests), then group 3
(byte-equal draft output depends on sort order, UTF-16 lengths and tie-breaks across 7.9k lines), then group 5
(the HTML embedding and the JSON bytes must match what the viewer reads). Groups 1 and 2 are mostly table
printing and calls into core.

**Pure logic that lives in the CLI.** `draft.ts` is 3,572 lines with four jobs: shared helpers and the
self-check (`draftProblems`), `draftChange` (lines 810-1439), `draftRepo` (1621-2463), and
`pathSequence`/`followForwards`/`pathFrames`/`draftPath` (2800 to the end). About 9.3k lines (`draft*.ts`,
`outside.ts`, `live-draft.ts`, `ref-data.ts`, `outline-tree.ts`, `target.ts`) import only `@xpl/core`,
`format.js`, `errors.js`, each other, and `posix` from `node:path`. They take an index model and return data.
In Rust they are a natural library crate with no I/O.

## 5. The viewer's contract with the rest

Scope of the report: `packages/viewer` (32,018 lines of TS/TSX, 8,707 of CSS, 11,010 of unit tests, 17,712 of
e2e) and everything outside the three other packages.

### 5.1 What the viewer imports from `@xpl/core`

The viewer imports only from `@xpl/core`, never from the indexer or the CLI in `src/`. The numbers in brackets
are the viewer files that import the name.

| core module        | functions and constants                                                                                                   | types                                                                                         |
| ------------------ | ------------------------------------------------------------------------------------------------------------------------- | --------------------------------------------------------------------------------------------- |
| `model.ts`         | `ExplainerModel` (18)                                                                                                     |                                                                                               |
| `index-model.ts`   | `asIndexModel` (2), `isTestFile` (6)                                                                                      | `IndexModel`                                                                                  |
| `graph.ts`         | `deriveGraph` (5), `repr` (3), `collapse`, `drillIn`, `drillChildren`, `expandStub`, `excludedRefs`, `derivedEdgeAnchors` | `DerivedGraph`, `DerivedEdge`, `GraphNode`                                                    |
| `focus.ts`         | `codeFocus` (10), `derivedEdgeMap` (2), `viewCandidates` (2), `buildReverseIndex`, `mergeFocusByFile`, `baseAnchorFocus`  | `FocusRange`, `FileFocus`, `FocusOptions`, `ReverseIndex`                                     |
| `stubs.ts`         | `resolveStubPolicy` (3), `DEFAULT_STUB_MAX`, `STUB_MODES`, `isFoldedGhostKey`                                             | `Stub`, `Ghost`, `GhostTarget`, `StubMode`                                                    |
| `levels.ts`        | `expandInPlace` (3), `opensView` (2), `zoomTrail` (2), `canExpandInPlace`                                                 |                                                                                               |
| `flow.ts`          | `processFlow` (5)                                                                                                         | `ProcessFlow`                                                                                 |
| `sequence.ts`      | `participantLabels`, `resolveFrames`                                                                                      |                                                                                               |
| `live.ts`          | `designLevel` (3), `boxChangeWords` (2), `liveTrail` (2), `liftChange`, `liveSummary`, `removedBoxes`, `DESIGN_VIEW_ID`, `LIVE_TOUR_ID` | `LiveStatus`, `LiveFile`, `BoxChange`                                            |
| `change.ts`        | `basePathOf`, `changedFile`, `changeShapeIssues`, `changeStatusOfRange`, `hasBaseVersion`, `shortSha`                     |                                                                                               |
| `anchors.ts`       | `collectAnchors` (2), `isBaseAnchor` (2), `makeAnchor`, `describeAnchor`, `TextCache`, `ANCHOR_ROLES`                     | `MakeAnchorResult`                                                                            |
| `apply.ts`         | `applyPatch`                                                                                                              |                                                                                               |
| `user-edits.ts`    | `applyUserEdits`, `makeUserEdit`, `makeGraphEdits`                                                                        | `UserEdit`, `GraphEdit`                                                                       |
| `readiness.ts`     | `checkReadiness`, `artifactIdentity`                                                                                      | `ArtifactIdentity`, `ReadinessReport`, `ReadinessOptions`                                     |
| `review.ts`        | `checkReview`, `reviewFingerprint`, `reviewShapeIssues` (2), `reviewSourceFiles`                                          |                                                                                               |
| `feedback.ts`      | `parseFeedbackRequest` (2), `parseFeedbackFile`, `mergeFeedbackRequests`, `feedbackContextReason`, `FEEDBACK_SCHEMA`      | `FeedbackRequest`, `FeedbackFile`, `FeedbackKind`, `FeedbackAnswer`, `AnswerReference`        |
| `bundle.ts`        | `parseBundle` (2), `serializeBundle`, `BUNDLE_SCRIPT_ID` (2)                                                              | `ViewerBundle`, `GuideSnapshot`, `PublishedVersion`                                           |
| `query.ts`         | `query`, `guideCatalog`                                                                                                   | `QueryHit`, `QueryGuide`, `GuideDescriptor`                                                   |
| `text.ts`          | `hashText` (5), `splitLines` (2)                                                                                          |                                                                                               |
| `ids.ts`           | `parseId` (6), `elementIdForSymbolId` (3), `ghostId`, `EDGE_KINDS`, `DERIVED_EDGE_KINDS`, `REF_TO_EDGE_KIND`              |                                                                                               |
| `lint.ts`          | `quietText` (4), `shortText`                                                                                              |                                                                                               |
| `analysis.ts`      | `describeAnalysis`, `readerCoverage`, `changeOmissions`, `notAnalyzedReason`                                              |                                                                                               |
| `related-files.ts` | `relatedFiles` (2)                                                                                                        | `RelatedFileSet`                                                                              |
| `constants.ts`     | `DEFAULT_EDGE_KINDS` (2), `OUTSIDE_ROLES`                                                                                 |                                                                                               |
| `languages.ts`     | `CODE_LANGUAGE_NAMES`                                                                                                     |                                                                                               |
| types only         |                                                                                                                           | `schema.ts` (27 types), `patch.ts` `ExplainerPatch`, `jobs.ts` (6), `attention.ts` `WatchAttention` |

- **Counts.** The core report counts about 85 runtime names: 71 functions, 13 constants and "the two model
  classes". The table above shows that `IndexModel` is imported as a type only; the viewer builds it with
  `asIndexModel` (checked with `grep` for this record). The core report's list also names `mergeFocusByFile`,
  `relatedFiles`, `query`, `guideCatalog`, `parseBundle`, `serializeBundle`, `liftChange`, `liveSummary`,
  `removedBoxes`, `designLevel`, `readerCoverage`, `describeAnalysis`, `changeOmissions`, `processFlow`,
  `resolveFrames`, `participantLabels`, `zoomTrail`, `opensView`, `parseId`, `parseFeedbackFile`,
  `mergeFeedbackRequests`, `splitLines`, `shortText` and `quietText`; all are in the table.
- **The closure.** Following the imports between core modules, the page needs 31 of core's 37 modules, about
  16,500 of 18,700 lines. The six it does not run are `schema.ts`, `patch.ts`, `jobs.ts`, `attention.ts`
  (types only), `health.ts` and `prune.ts`. It also needs core's one dependency, `@noble/hashes` (SHA-256 in
  the browser, synchronous). `lintExplainer` is in the closure through `checkReadiness`
  (`core/src/readiness.ts:309`, called at `viewer/src/saveHtml.ts:55`), so the two cubic patterns of finding
  C5 run in the browser too.
- **Also from core:** `packages/viewer/scripts/make-bundle.ts` and the unit tests import `createExplainer`,
  `injectBundle`, `BUNDLE_SCHEMA`, `INDEX_SCHEMA` and `sliceLines`.
- **Costs the page pays.** `readerCoverage` is quadratic in indexed files (`core/src/analysis.ts:209,216-241`;
  finding C7), and `searchSpan` hashes region × span lines per drifted anchor (`core/src/anchors.ts:524-544`;
  finding C6).

### 5.2 The bundle, and how a page embeds it

**The type.** `ViewerBundle`, `core/src/bundle.ts:32-82`: `schema` (`"code-explainer/bundle@0"`), `explainer`,
`index`, `files`, and optional `guideId`, `guides`, `readOnlyGuide`, `baseFiles`, `mode`
(`explore | present | live`), `tour`, `server { api, attachment { root, guide, instanceId?, backend?,
backendAvailable? } }`, `sourceWarning`, `feedback`, `exportInfo { status, report }`,
`publication { current, previous }`, `launch`.

**The embedding** (`core/src/bundle.ts:93-133`; read at `viewer/src/data.ts:44-87`):

- One element: `<script id="xpl-data" type="application/json">…</script>`, inserted right before the last
  `</head>` of the built viewer page (else before `</body>`, else appended), or replacing an existing such
  script. The viewer reads its `textContent` and calls `JSON.parse`.
- Encoding: plain UTF-8 JSON on one line. No base64, no compression.
- Escaping, on top of `JSON.stringify`: every `<` becomes `\u003c`; U+2028 becomes `\u2028`; U+2029 becomes
  `\u2029`. Nothing else. So `</script>` and `<!--` cannot occur in the data.
- The extraction regex on the CLI side: `<script id="xpl-data" type="application/json">([\s\S]*?)</script>`.
- **Index packing.** `xpl bundle`, `xpl stage` and "Save as HTML" write the index packed
  (`packing: "xpl-index-pack@1"`, `core/src/index-pack.ts`): symbol ids once in `ids`, each symbol and
  reference a short number array. `parseBundle` unpacks. `xpl view` and `xpl live` serve it unpacked
  (verified: `packed: false`). A Rust writer may send either form, but a packed one must unpack to exactly the
  index the CLI validated against. `unpackIndex` does not check tuple positions
  (`core/src/index-pack.ts:176-178`): a position outside `ids` ends in a `TypeError` (suspected).
- **`parseBundle` also checks:** `schema`; `feedback` (through `parseFeedbackFile`); that `launch` is a
  string; `publication` (version names match `/^version-[A-Za-z0-9_-]+$/`, no `server` beside it); `guides`
  (unique keys, no nested `server` or `guides`).
- **Caution.** `injectBundle` replaces an existing data script with the regular expression
  `<script id="xpl-data"[^>]*>[\s\S]*?</script>` over the whole page. The viewer's own code holds the text
  `<script id="${…}">` in an error message (`viewer/src/data.ts:49`). Today the minifier keeps the id in a
  variable, so the expression finds nothing in the code (checked in `dist/index.html`). A port should insert
  at the known place and not search the script text. The viewer's own save path sets `script.textContent` on a
  DOM clone and never searches text (`viewer/src/saveHtml.ts:131-138`).
- **The page title** in the file is always "xpl viewer"; the viewer sets the real title at run time.
- **`index.root`.** The embedded index keeps the absolute repository path, and "Save as HTML" strips only
  `server` (`viewer/src/saveHtml.ts:123`; finding V3). The viewer never reads the field.
  `scripts/build-site.mjs:51-54` removes it by string replacement for the public demo. A Rust bundle writer
  should not emit it.

### 5.3 URL parameters

The viewer reads (`viewer/src/data.ts:53-80,418-462`; `viewer/src/url.ts`): `guide`, `snapshot`,
`source-hash`, `file`, `side` (`head|base`), `range` (`L[:C]-L[:C]`, 1-based, UTF-16 columns), `version`,
`mode`, `tour`, `step` (1-based), `step-id`, `view`, `perspective`, `focus` (repeatable). It writes
`attachment` (the JSON of root and guide) under a service (`viewer/src/url.ts:107-121`). Staged versions rely
on the path shape `/(current|version-<id>)/index.html` (`viewer/src/url.ts:25-33`,
`viewer/src/main.tsx:21-26`).

### 5.4 The server, seen from the page

The routes, the error format and the polling cycle are in section 4.5. Two more facts:

- The page keeps its own copy of what the server does to a view or tour edit (`withViewFields` in
  `viewer/src/edits.ts:9-32`, `withTour` in `viewer/src/tours.ts`). It sends only the fields, and the two
  results must hash the same (section 5.5, item 2).
- The first poll always downloads `/api/bundle` again, and a pending write makes every poll download it
  (finding V4). A Rust server will see that traffic.

### 5.5 Where the viewer computes what the CLI also computes

These must agree byte for byte between the TypeScript in the page and the Rust in the CLI.

1. **`artifactIdentity`** (`core/src/readiness.ts:47-61`; section 2.1). The page sends it as `version` in
   `PUT /edits` (`viewer/src/store.ts:1473,1551`); the server recomputes it and answers 409 on any difference
   (`cli/src/server.ts:668-675`). It is also the `context` of every feedback request
   (`viewer/src/store.ts:2072`), the feedback storage key, and the test that keeps or drops `publication` on
   save (`viewer/src/saveHtml.ts:126-130`). JSON string escaping, key order, number format and the handling of
   absent fields all enter the hash.
2. **The result of a view or tour edit.** The page applies it locally (`viewer/src/edits.ts:9-32`: spread the
   fields, append the names to `provenance.userFields` unless the origin is `user`) and sends only the fields.
   The server applies a user patch. The two explainers must hash the same, or the next `PUT /edits` gets 409
   until a poll adopts the server's copy. Verified today with a real server: equal after a view edit and after
   a tour note edit. No test pins it.
3. **`hashText`** (`core/src/text.ts:37-45`). The page checks loaded source against `index.files[].hash`
   before it lets an author pick evidence (`viewer/src/store.ts:1442`), and writes it into source links as
   `source-hash` (`viewer/src/url.ts:138`, `viewer/src/search-worker.ts:76`).
4. **`makeAnchor`, `applyUserEdits`, `makeUserEdit`, `makeGraphEdits`**
   (`viewer/src/store.ts:1427-1460,1464-1477,1546-1552,1663`). The page builds the edit, with anchor hashes
   and `before` values, and the server checks the preconditions field by field. Offline pages apply the same
   edits in the page.
5. **`applyPatch`** for an author review recorded offline (`viewer/src/store.ts:1695-1701`), with
   **`reviewFingerprint`** and **`checkReview`** (`Review.tsx`, `ExplanationInfo.tsx`). The page computes the
   fingerprint; the server checks it in `PUT /review`.
6. **`checkReadiness`** (`viewer/src/saveHtml.ts:50-60`). "Save as HTML" runs the same gate as `xpl ready` and
   `xpl bundle` and embeds its report as `exportInfo`. Findings, counts and identity should match what the CLI
   prints for the same guide. `core/src/readiness.ts:224-235` hashes every indexed file itself.
7. **Graph derivation:** `deriveGraph`, `expandInPlace`, `resolveStubPolicy`, `collapse`, `drillIn`,
   `expandStub`, `excludedRefs`, `derivedEdgeMap`. The ids they make (`edge:<kind>:<from>-><to>`, `ghost:…`,
   `ghost:rest:…`, `ghost:more:in|out`) are stored in tours (`focus`), in `hidden` and in feedback, are
   printed by `xpl status`, and are checked by lint (`tour-covers-map`). Same ids, same order, same stub
   cut-off, or stored ids stop matching what the page draws.
8. **`codeFocus`, `buildReverseIndex`, `viewCandidates`, `baseAnchorFocus`:** what a click highlights must be
   what `xpl anchors` prints.
9. **`liftChange`, `liveSummary`, `designLevel`, `removedBoxes`, `liveTrail`, `boxChangeWords`:** the live
   page computes its marks and its "What changed" list from the explainer; `xpl live` and lint (the `design-*`
   rules) reason about the same boxes.
10. **`shortText` and `quietText`** (the `TODO` test of lint rule `todo-left`), **`isTestFile`**, **`query`**
    (the page's search and `xpl search` share it), **`parseFeedbackRequest` and `mergeFeedbackRequests`** (the
    page and the server merge feedback revisions by the same rule), **`packIndex` and `unpackIndex`**,
    **`serializeBundle`**.

Positions everywhere are 1-based lines and UTF-16 columns (section 1.1). The "cut at 28 characters" for member
types is done by the viewer, as `docs/ARCHITECTURE.md:3538` says.

### 5.6 What the e2e suite and `packages/viewer/scripts` need

The e2e suite has 53 spec files and about 415 tests, on bundles built from the fixtures.

- **The built page.** `packages/viewer/dist/index.html` (the vite build) must exist
  (`viewer/e2e/global-setup.ts:122-124`).
- **`make-bundle.ts`.** `viewer/e2e/global-setup.ts` runs `npx tsx scripts/make-bundle.ts` six times. That
  script calls `buildIndex` from `@xpl/indexer` and `createExplainer`, `applyPatch`, `injectBundle` and
  `TextCache` from `@xpl/core` in process (`viewer/scripts/make-bundle.ts:41-56`); it does not run the CLI. It
  writes `dist/bundles/{ts,py,go,rs}-jobrunner.html`, `ts-change.html`, `py-architecture.html` and a
  `.bundle.json` beside each, and (without `--no-explainer`) the committed fixture explainers. With a Rust
  indexer this script either keeps the TypeScript indexer alive or is rewritten to run `xpl index`, `new`,
  `apply`, `change`, `bundle`. `--change` builds a change record without git, which the CLI has no command
  for.
- **Nine specs use CLI source directly.**
  - In process: `run` from `packages/cli/src/cli.js` (7 specs); `startViewServer` from `server.js` (5:
    `evidence`, `graph-author`, `jobs`, `questions`, `text-edit`); `createCtx` (`context.js`); `openJobs` and
    the `AnswerRunner` type (`jobs.js`); `claudeAnswerRunner` (`claude-runner.js`); `appendRequest`,
    `readRequests`, `importRequests`, `recordOutcomes` (`requests.js`); `loadExplainer`, `openWorkspace`
    (`repo.js`). `test/feedback-order.test.ts` uses `requests.js` too. Several pass options a binary does not
    expose (`viewerHtml`, a `control` object with a fixed token, an injected answer runner).
  - As a process: `node --import tsx packages/cli/src/main.ts` with `index --precise off`, `new`, `apply`,
    `feedback --json`, `feedback --outcomes`, and a served guide (`feedback-clock.spec.ts`,
    `feedback-order.spec.ts`). `live.spec.ts` calls `run(["live", "--no-open", "--port", "0", "--precise",
    "off", …])`. `versions.spec.ts` uses `run` for staging, and plain `git`.
  - They also read `packages/cli/test/fixtures/ts-example.patch.json`.
- **The other 44 specs** only open the bundles above from `file://`, or serve a fake API by request
  interception. They need nothing from the CLI at test time.
- **Screenshot scripts.** `viewer/scripts/pr-shots.ts` and `viewer/scripts/ux-shots.ts` need `vite build`, the
  same global setup, and for `--self` the commands in `scripts/pr-screenshots.sh:46-49`:
  `node packages/cli/dist/xpl.mjs index --precise off` and `bundle xpl -o
  packages/viewer/dist/bundles/self.html --allow-drift`.
- **The dev server.** `viewer/vite.config.ts:17-35` injects `dist/bundles/ts-jobrunner.bundle.json`.
- **Unit tests.** 40 files, 491 tests, logic only, in the `node` environment; no component is rendered. They
  import core values directly.

### 5.7 What assumes the CLI is a Node bundle

- **The build** and the contents of `dist/`: section 4.8.
- **The viewer page at run time** is found next to the running bundle (`cli/src/viewer-html.ts:5-21`). A
  binary needs the page embedded or shipped beside it, and the same override.
- **The skill launcher** `skill/code-explainer/bin/xpl` is a Node script. It resolves the CLI from `XPL_CLI`,
  else `xpl-install.json` (`cli`, an absolute path to `xpl.mjs`, and `version`), else
  `packages/cli/dist/xpl.mjs`; it reads `package.json` beside the CLI to compare versions; and it runs the CLI
  with `await import(...)`. A binary has to be spawned with the same argv, stdio, signals and exit code, or
  the launcher becomes a shell script. `bin/package.json` (`{"type":"module"}`) exists only for it. Its
  messages name `xpl.mjs` and `npm install && npm run build`.
- **`xpl skill install`** writes that `xpl-install.json`; `scripts/test-install.mjs:177-178` asserts that the
  path ends in `lib/node_modules/@krimvp/xpl/xpl.mjs`.
- **`scripts/test-install.mjs`:** `npm pack packages/cli/dist`; a whitelist of packed paths (`xpl.mjs`,
  `viewer.html`, `integrity.json`, `wasm/*.wasm|scm`, `skill/...`); an offline global install; then every CLI
  call runs with `PATH` holding only `node` and `git`, and with
  `NODE_OPTIONS=--permission --allow-fs-read=<scratch> ...`, so the checkout is unreadable. That sandbox is
  Node's; a binary is not confined by it. The script also deletes `xpl.mjs` to test a moved CLI, and corrupts
  `wasm/tree-sitter-go.wasm` to test `doctor`. It asserts that the published package has no dependencies and
  no install scripts (`scripts/test-install.mjs:83`; `cli/build.ts:80-97`).
- **`scripts/test-install-platform.mjs`** runs `process.execPath <pkg>/xpl.mjs` and
  `<skill>/bin/xpl --version` on macOS and Windows.
- **`scripts/build-site.mjs`** runs `npm run build`, then `process.execPath packages/cli/dist/xpl.mjs` for
  `index`, `apply`, `bundle`, `--help` and every `<command> --help` (lines 9, 29-48, 255-256). The docs page
  of commands is that help text.
- **`scripts/pr-preview.mjs:56`** runs `process.execPath [XPL_CLI, ...]`;
  `.github/workflows/pr-preview.yml:41-45` passes `packages/cli/dist/xpl.mjs`.
- **`scripts/check-release.mjs`** reads `version` and `publishName` from `packages/cli/package.json`.
  `release.yml` publishes `./packages/cli/dist` to npm with provenance. `platform-install.yml` and `ci.yml`
  pack and dry-run publish the same folder.
- **Hooks and scripts that name the path:** `.claude/hooks/session-start.sh:10-13`,
  `scripts/pr-screenshots.sh:46-49`, the skills `docs-sync` and `how`, AGENTS.md, the README, `cli.md`,
  `docs/java-scip.md`, `docs/rust-*.md`.
- **Root scripts that import the TypeScript indexer or CLI:** `scripts/java-scip.ts`,
  `scripts/extraction-cache-benchmark.ts`, `scripts/index-benchmark-metrics.ts`,
  `scripts/semantic-invalidation-*.ts` (two are run by tests in `packages/indexer` and `packages/cli`). None
  of them is in a `tsconfig` `include`.
- **Docs and install text:** `npm install --global @krimvp/xpl`, "Node 22.12 or newer", `xpl doctor` "checks
  Node, the bundled files", and SECURITY.md on `integrity.json`.

To ship a Rust binary, each of these changes: what is published (per-platform binaries, through npm or not),
where the viewer page and the skill live relative to the binary, what `integrity.json` covers, how the
launcher starts the CLI, and how the install test proves that the package does not read the checkout.

## 6. Findings to settle before or during the port

The review's findings that change what the port should copy. The reviewers' advice is to fix them in the
TypeScript code first, so that both sides agree and can be compared byte for byte.

- **One sort order (I6, L4).** The `localeCompare` sites are in section 1.3.
- **The id type (I2, I5).** `id.slice(0, id.indexOf("#"))` cuts a path that holds `#`. Sites:
  `indexer/src/tree-sitter.ts:157-158`, `indexer/src/build.ts:170-172`,
  `indexer/src/analysis.ts:182,246,248,270,271`, `indexer/src/providers.ts:504,507`,
  `indexer/src/http.ts:637`, `indexer/src/scip/map.ts:233-234`, `indexer/src/scip/resolvers.ts:109`. Duplicate
  ids and unescaped `.`, `#`, `~`: section 3.4.
- **CRLF and the "one bad fact drops the file" rule (I3).** `indexer/src/languages/toml.ts:65-71,144-149`,
  `indexer/src/providers.ts:114-151,198-213,364-381`. Clamp an end column to the stripped line length, drop
  only the bad fact, and raise a warning.
- **Recursion (C3, C9, I8).** Section 1.9. A Rust process aborts where the JS code catches a `RangeError`.
- **Golden hash vectors (section 2.1).** There are none today.
- **Provenance from the patch (C1).** `core/src/apply.ts:1029-1050` merges the patch's `provenance` over the
  default. Port the fixed rule, not this one: the patch should say no more than `commit`.
- **Freshness of span and find anchors (C2).** `core/src/anchors.ts:679-699,713-726` have no check against
  `file.hash`; whole anchors do (`core/src/anchors.ts:703-712`). `docs/ARCHITECTURE.md:1169` documents the
  rule for whole anchors only.
- **Prototype-named fields (C4).** `spec.fields[key]` on a plain object (`core/src/apply.ts:728`) finds
  inherited members. A Rust map has no such members, so the port gives the normal "unknown field" error; make
  the TypeScript side agree.
- **The two cubic patterns (C5)** and the span search (C6): replace them, do not translate them.
- **Scope keys across languages (I4)** and the uncached `nameMatch` (I7): section 3.5.
- **`npx` in the indexed repository (I1, L11)** and the silent fallback when git fails (I9): section 3.6.
- **Exit codes (L8), the Linux-only `/proc` scan (L10), the lock (L5), the file mode (L6), the saved port
  (L7), the dead service owner (L2), the unignored service folder (L3), the Host check (L1):** sections 4.2 to
  4.7.
- **`index.root` in bundles (V3):** section 5.2.
- **The reader's expand that edits the guide (V1).** It is in the viewer
  (`viewer/src/store.ts:1120-1135,1207-1213,1259-1278`), not in the port, but it produces the 409 that item 1
  of section 5.5 describes; a Rust server will be blamed for it.
