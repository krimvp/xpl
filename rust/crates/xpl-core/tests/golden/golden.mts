/**
 * Writes what the TypeScript `@xpl/core` answers, for the Rust tests in `../golden.rs` to compare with.
 * Run by `regenerate.sh`, from a checkout with `node_modules`: `npx tsx golden.mts <this directory>`.
 *
 *   cases.json               answers that need no index: util, text, glob, languages, ids, constants
 *   <name>.expected.json     answers about `<name>.index.json`: the index model, ids, analysis, packing
 *
 * Every entry carries its arguments, so the Rust side does not rebuild the inputs: it calls the function
 * with the arguments it reads and compares the result.
 */
import { readdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";

const repo = process.env.XPL_REPO ?? process.cwd();
const out = process.argv[2]!;
const core = await import(join(repo, "packages/core/src/index.ts"));
const util = await import(join(repo, "packages/core/src/util.ts"));

/** One line per entry of each top-level list, so a change shows up as the lines that changed. */
function write(name: string, value: Record<string, unknown>): void {
  const parts = Object.entries(value).map(([key, part]) =>
    Array.isArray(part) && part.length > 0
      ? `${JSON.stringify(key)}:[\n${part.map((entry) => JSON.stringify(entry)).join(",\n")}\n]`
      : `${JSON.stringify(key)}:${JSON.stringify(part)}`,
  );
  writeFileSync(join(out, name), `{\n${parts.join(",\n")}\n}\n`);
}

/** `undefined` as `null`, so that a missing answer is visible in the file. */
const orNull = <T,>(value: T | undefined): T | null => (value === undefined ? null : value);
/** A string that JSON can carry: no half of a surrogate pair. */
const whole = (text: string): boolean => text.isWellFormed();

// ─── cases.json ─────────────────────────────────────────────────────────────────────────────────

const STRINGS = [
  "",
  "a",
  "abc",
  "Z",
  "~",
  "héllo",
  "日本語",
  "a😀b",
  "😀",
  "😁",
  "a😀b😀c",
  "é",
  "ä",
  "ä",
  "👨‍👩",
  "x﻿y",
  "﻿ a  ",
  "\u0085x\u0085",
  " x ",
  "​x​",
  "᠎x",
  "\t\n\v\f\r x   　",
  "İ",
  "ΑΣ",
  "ǅ",
  "ß",
  "STRASSE Ünï",
  "\u{10FFFF}",
  "\u{10000}",
  "",
  "�",
  "￿",
  "퟿",
  "a～",
  "a😀",
  'q"\\\b\f\n\r\t\u0001\u001f\u007f é😀</',
];
const CUTS = [-99, -2, -1, 0, 1, 2, 3, 5, 99];
const NUMBERS = [
  0,
  -0,
  1,
  -1,
  12,
  1.5,
  -2.25,
  0.1,
  0.1 + 0.2,
  1 / 3,
  123.456,
  1e20,
  1e21,
  1.2e21,
  1e300,
  1e-6,
  1e-7,
  1.5e-7,
  0.000001234,
  12345678.9,
  2 ** 53,
  2 ** 53 + 2,
  5e-324,
  1.7976931348623157e308,
  100,
  1e5,
  123456789012345680000,
  0.5,
  4294967295,
  -1e-7,
  25e-1,
];
const JSON_TEXTS = [
  "null",
  "true",
  "[]",
  "{}",
  "[[],{}]",
  '{"a":[],"b":{}}',
  '"\\u00e9\\ud83d\\ude00\\u2028\\u0007\\/"',
  '{"b":1,"2":"x","a":[1,2.0,1.5,{"z":null}],"1":true,"01":0,"4294967294":1,"4294967295":2,"-1":3,"1.5":4,"":5}',
  '{"x": 12.0,"y":1e2,"z":-0,"big":9007199254740993,"huge":1e30,"neg":-0.0,"f":1.10,"g":123456789012345678901234567890,"tiny":1e-7}',
  '{"a":1,"b":2,"a":3}',
  '{"10":1,"9":2,"x":3,"0":4,"00":5}',
  '[1,[2,[3,[]]],{"k":{"k":{"k":[{}]}}}]',
  '{"nested":{"3":"c","1":"a","b":"b"},"list":[{"2":2,"1":1}]}',
  '"plain"',
  "-12.50",
  '{"s":"line\\nbreak\\ttab \\" quote \\\\ back"}',
  // fractions that a parser which does not round exactly reads one bit off
  "[0.9166666666666667,123.45600000000002,0.30000000000000004,5e-324,1.7976931348623157e308,0.1,2.2250738585072014e-308]",
];
const EQUAL_PAIRS: [unknown, unknown][] = [
  [1, 1],
  [1, 1.0],
  [1, "1"],
  [null, null],
  [null, {}],
  [[], []],
  [[], {}],
  [
    [1, 2],
    [1, 2],
  ],
  [
    [1, 2],
    [2, 1],
  ],
  [[1], [1, 2]],
  [
    { a: 1, b: 2 },
    { b: 2, a: 1 },
  ],
  [{ a: 1 }, { a: 1, b: 2 }],
  [{ a: { b: [1, { c: null }] } }, { a: { b: [1, { c: null }] } }],
  [{ a: { b: [1, { c: null }] } }, { a: { b: [1, { c: 0 }] } }],
  ["a", "a"],
  [true, 1],
  [{ a: null }, {}],
  [0, -0],
];

function utilCases(): Record<string, unknown> {
  const slices: unknown[] = [];
  const indexOf: unknown[] = [];
  for (const s of STRINGS) {
    for (const start of CUTS) {
      for (const end of [undefined, ...CUTS]) {
        const cut = s.slice(start, end);
        if (whole(cut)) slices.push([s, start, orNull(end), cut]);
      }
    }
    for (const needle of ["", "a", "😀", "b", "x", "́", "c", "é"]) {
      for (const from of [0, 1, 2, 3, 99]) indexOf.push([s, needle, from, s.indexOf(needle, from)]);
      indexOf.push([s, needle, null, s.lastIndexOf(needle)]);
    }
  }
  const sorted = [...STRINGS].sort(util.cmp);
  return {
    strings: STRINGS.map((s) => ({
      s,
      length: s.length,
      units: Array.from({ length: s.length }, (_, i) => s.charCodeAt(i)),
      trim: s.trim(),
      trimStart: s.trimStart(),
      trimEnd: s.trimEnd(),
      lower: s.toLowerCase(),
      quote: JSON.stringify(s),
    })),
    slices,
    indexOf,
    cmp: STRINGS.flatMap((a) => STRINGS.map((b) => [a, b, Math.sign(util.cmp(a, b))])),
    sorted: [sorted],
    sortedUnique: [util.sortedUnique([...STRINGS, ...STRINGS].reverse())],
    unique: [util.unique(["b", "a", "b", "c", "a", ""])],
    numbers: NUMBERS.map((n) => [JSON.stringify(n), String(n)]),
    json: JSON_TEXTS.map((text) => {
      const value = JSON.parse(text);
      return { text, compact: JSON.stringify(value), pretty: JSON.stringify(value, null, 2) };
    }),
    deepEqual: EQUAL_PAIRS.map(([a, b]) => [a, b, util.deepEqual(a, b)]),
    isRecord: [null, 1, "a", [], {}, { a: 1 }, true].map((value) => [value, util.isRecord(value)]),
  };
}

const TEXTS = [
  "",
  "\n",
  "one",
  "one\ntwo\nthree\nfour",
  "one\r\ntwo\r\nthree\r\n",
  "a\rb\nc",
  "a\r\r\nb",
  "\r\n\r\n",
  "  indented\n\n\ttabbed  \n﻿bom \n   \n",
  "héllo 😀\n日本語\n",
  "\u0085 nel \u0085\nx",
  "if (x) {\n  y();\n}",
  "if (x) {\r\n  y();\r\n}",
  "trailing\r",
];
const RANGES = [
  [1, 1],
  [1, 2],
  [2, 3],
  [3, 9],
  [3, 2],
  [0, 1],
  [-2, 2],
  [5, 5],
  [1, 99],
];

function textCases(): Record<string, unknown> {
  return {
    texts: TEXTS.map((text) => {
      const lines = core.splitLines(text);
      return {
        text,
        lines,
        normalized: core.normalizeLines(lines),
        hash: core.hashText(text),
        hashNormalized: core.hashNormalized(text),
        ranges: RANGES.map(([startLine, endLine]) => [
          startLine,
          endLine,
          core.sliceLines(text, { startLine, endLine }),
          core.sliceLineArray(lines, { startLine, endLine }),
          core.hashRange(text, { startLine, endLine }),
        ]),
      };
    }),
  };
}

const GLOB_PATTERNS = [
  ...core.TEST_FILE_GLOBS,
  "*",
  "**",
  "**/",
  "/**",
  "**/*",
  "*/*",
  "**/**",
  "**/**/a.ts",
  "**/*/**",
  "a/**/b",
  "a/***/b",
  "a**b",
  "**a",
  "a**",
  "?",
  "??",
  "???",
  "*.ts",
  "**/*.ts",
  "src/*.ts",
  "src/**",
  "src/**/z.ts",
  "[a].ts",
  "a{b,c}",
  "a\\b",
  "a.b",
  "a+b(1)|c^$",
  "é*",
  "😀",
  "😀?",
  "?😀",
  "*😀*",
  "docs/**/*.md",
  "a/",
  "/a",
  "//",
  "x\ny",
  "**/x*",
  "*y",
  "**y",
  "x?y",
  "x*y",
  "x**y",
  "**/x**y",
];
const GLOB_PATHS = [
  "",
  "a",
  "b",
  "ab",
  "abc",
  "a/b",
  "a/x/b",
  "a/x/y/b",
  "a//b",
  "a/",
  "/a",
  "/",
  "//",
  "a.ts",
  "src/a.ts",
  "src/deep/a.ts",
  "src/z.ts",
  "src/a/z.ts",
  "src/a/b/z.tsx",
  "src",
  "src/",
  "lib/a.ts",
  "[a].ts",
  "ac",
  "a{b,c}",
  "a\\b",
  "a.b",
  "aXb",
  "a+b(1)|c^$",
  "é",
  "éa/b",
  "étude.ts",
  "😀",
  "😀a",
  "a😀",
  "x😀y",
  "😀😀",
  "日本",
  "docs/a.md",
  "docs/x/y/a.md",
  "docs/a.mdx",
  "x\ny",
  "x\ry",
  "x y",
  "x y",
  "x y",
  "xy",
  "x/y",
  "dir/x\ny",
  "dir/x\nq/y",
  "x\n/y",
  "internal/runner/retry_test.go",
  "test/retry.test.ts",
  "src/queue.spec.js",
  "packages/core/test/helpers.ts",
  "jobrunner/test_retry.py",
  "src/__tests__/a.tsx",
  "tests/conftest.py",
  "conftest.py",
  "index.test-d.ts",
  "src/latest.ts",
  "src/contest/a.ts",
  "src/types/hooks.d.ts",
  "a/b/c",
  "aaa",
];
const GLOB_LISTS: unknown[] = [
  null,
  [],
  ["", 3],
  ["**/*_test.go", "docs/**"],
  [null, "*.ts", { a: 1 }, ""],
  "not a list",
  { 0: "*.ts" },
  ["?"],
];

function globCases(): Record<string, unknown> {
  const marks = (test: (path: string) => boolean) =>
    GLOB_PATHS.map((path) => (test(path) ? "1" : "0")).join("");
  return {
    paths: [GLOB_PATHS],
    patterns: GLOB_PATTERNS.map((pattern) => ({
      pattern,
      source: core.globToRegExp(pattern).source,
      // one character per path of `paths`: 1 where `globToRegExp(pattern).test(path)`, and where `matchesGlob`
      test: marks((path) => core.globToRegExp(pattern).test(path)),
      matches: marks((path) => core.matchesGlob(path, pattern)),
    })),
    matchers: GLOB_LISTS.map((patterns) => {
      const matcher = core.globMatcher(patterns === null ? undefined : patterns);
      return { patterns, matches: matcher ? marks(matcher) : null };
    }),
    isTestFile: GLOB_PATHS.map((path) => [path, core.isTestFile(path)]),
  };
}

const LANGUAGES = [
  "typescript",
  "tsx",
  "javascript",
  "python",
  "go",
  "java",
  "rust",
  "ruby",
  "php",
  "yaml",
  "json",
  "toml",
  "text",
];
const SYMBOL_KINDS = [
  "class",
  "interface",
  "function",
  "method",
  "type",
  "variable",
  "enum",
  "key",
  "other",
];

function languageCases(): Record<string, unknown> {
  const words: unknown[] = [];
  for (const language of [null, ...LANGUAGES, "cobol"]) {
    for (const kind of [...SYMBOL_KINDS, "weird"]) {
      for (const parent of [null, ...SYMBOL_KINDS, "weird"]) {
        const word = core.symbolKindWord(language ?? undefined, kind, parent ?? undefined);
        if (word !== undefined) words.push([language, kind, parent, word]);
      }
    }
  }
  return {
    names: LANGUAGES.map((language) => [language, orNull(core.CODE_LANGUAGE_NAMES[language])]),
    codeLanguages: [[...core.CODE_LANGUAGES]],
    isCode: [...LANGUAGES, "cobol", ""].map((language) => [
      language,
      core.CODE_LANGUAGES.has(language),
    ]),
    // of every combination of a language (or none), a kind and a parent kind (or none), the ones with a word
    kindWordInputs: [
      { languages: [null, ...LANGUAGES, "cobol"], kinds: [...SYMBOL_KINDS, "weird"] },
    ],
    kindWords: words,
  };
}

const IDS = [
  "",
  "repo",
  "repo:",
  ":x",
  "foo",
  "x:y",
  "dir:",
  "dir:src/core",
  "file:",
  "file:src/a.ts",
  "file:3",
  "sym:",
  "sym:src/a.ts",
  "sym:src/a.ts#",
  "sym:#A",
  "sym:src/a.ts#A.b",
  "sym:a#b.ts#X",
  "grp:",
  "grp:sched",
  "concept:retry",
  "concept:retry-policy",
  "edge:",
  "edge:1",
  "edge:job-completed",
  "edge:calls:retry",
  "edge:calls:a->b",
  "edge:calls:",
  "edge::x",
  "edge:calls:sym:a.ts#A.b->sym:b.ts#B.c",
  "edge:imports:file:a.ts->file:b.ts",
  "edge:calls:grp:x->dir:y",
  "edge:emits:file:a->file:b",
  "edge:custom:file:a->file:b",
  "edge:requests:repo->repo",
  "edge:calls:file:a->b->file:c",
  "edge:calls:file:a->file:b->file:c",
  "edge:calls:concept:a->file:b",
  "view:dispatch",
  "view:",
  "tour:intro",
  "frame:retry",
  "dispatch:3",
  "dispatch:03",
  "dispatch:-3",
  "dispatch:3.5",
  "dispatch:",
  "dispatch:99999999999999999999999",
  "a.b_c-d:12",
  "-x:1",
  "é:1",
  "x:１",
  "view:3",
  "stub:3",
  "ghost:",
  "ghost:dir:src/core",
  "ghost:ghost:x",
  "stub:",
  "stub:in",
  "stub:in:",
  "stub:in:file:a.ts->ghost:dir:lib",
  "stub:out:file:a.ts->ghost:dir:lib",
  "stub:sideways:file:a.ts->ghost:dir:lib",
  "stub:in:->ghost:dir:lib",
  "stub:in:file:a.ts->ghost:",
  "stub:in:file:a.ts",
  "stub:out:a->ghost:b->ghost:c",
  "scheduling",
  "group:scheduling",
  "retry-policy",
  "a b",
  "f.ts#",
  "f.ts#P",
  "#",
  "##",
  "a#",
  "src/a.ts#A.b",
  "a#b.ts#X",
  "nohash",
  "sym:f.ts#P.q",
  "file:f.ts",
  "view:view:x",
];
const KNOWN_IDS = [
  "grp:scheduling",
  "grp:retry-policy",
  "grp:storage",
  "concept:retry-policy",
  "concept:retry",
  "concept:backoff",
  "edge:job-completed",
  "edge:retry-policy",
  "view:apply-flow",
  "view:overview",
  "view:dispatch",
  "tour:intro",
  "tour:overview",
  "frame:retry",
  "apply-flow:1",
  "apply-flow:4",
  "apply:4",
  "dispatch:1",
  "dispatch:4",
  "overview:4",
  "file:src/retry.ts",
  "sym:src/a.ts#retry",
  "repo",
  "concept:retry",
];
const WANTED_IDS = [
  "concept:retry",
  "concept:rety-policy",
  "grp:retry-policy",
  "retry-policy",
  "group:scheduling",
  "scheduling",
  "apply:4",
  "aply-flow:4",
  "apply-flow:9",
  "dispatch:4",
  "view:overveiw",
  "view:aply-flow",
  "tour:overview",
  "edge:job-complete",
  "frame:retry-policy",
  "zzz",
  "",
  "concept:",
  "file:src/retry.ts",
  "Concept:Retry",
  "grp:STORAGE",
  "dispatch",
];

function idCases(): Record<string, unknown> {
  const describe: unknown[] = [];
  for (const [file, path] of [
    ["src/runner.ts", "Runner.dispatch"],
    ['we"ird\\.ts', "A.b\n"],
    ["é😀.ts", "日本"],
  ] as const) {
    for (const opts of [
      {},
      { anchor: true },
      { anchor: true, extra: ", span 2-3" },
      { extra: "x" },
    ])
      describe.push([file, path, opts, core.describeSymbolCandidate({ file, path }, opts)]);
  }
  const many = Array.from({ length: 12 }, (_, n) => `dispatch:${n + 1}`);
  return {
    parse: IDS.map((id) => [id, core.parseId(id), orNull(core.nodeKindOfId(id)), core.isSlug(id)]),
    symbolIds: IDS.map((id) => [
      id,
      core.splitSymbolId(id),
      // with a `hasFile` that knows two files: "src/a.ts" and "a#b.ts"
      core.splitSymbolId(id, (path: string) => path === "a#b.ts" || path === "src/a.ts"),
      core.elementIdForSymbolId(id),
      orNull(core.symbolIdForElementId(id)),
      core.isModuleScopeId(id),
      core.viewSlug(id),
    ]),
    suggest: WANTED_IDS.flatMap((wanted) =>
      [1, 3, 10].map((limit) => [wanted, limit, core.suggestIds(wanted, KNOWN_IDS, limit)]),
    ),
    known: [KNOWN_IDS],
    list: [0, 1, 7, 8, 9, 12].flatMap((length) =>
      [8, 3].map((max) => [many.slice(0, length), max, core.listIds(many.slice(0, length), max)]),
    ),
    describe,
    refToEdge: Object.entries(core.REF_TO_EDGE_KIND),
    edgeToRef: core.EDGE_KINDS.map((kind: string) => [kind, orNull(core.EDGE_TO_REF_KIND[kind])]),
    similarity: [
      ["dispatch", "dispach"],
      ["Runner.dispatch", "runner.DISPATCH"],
      ["", ""],
      ["", "a"],
      ["a", "a"],
      ["abc", "xyz"],
      ["retry", "retry-policy"],
      ["tests", "test"],
      ["flask", "flaskr"],
      ["İstanbul", "istanbul"],
      ["😀a", "😀b"],
      ["日本語", "日本"],
      ["kitten", "sitting"],
    ].map(([a, b]) => [a, b, core.nameSimilarity(a!, b!)]),
    paths: ["", "a", "a/b", "a/b/c.ts", "/a", "a/", "a//b", "é/😀.ts"].map((path) => [
      path,
      core.dirOf(path),
      core.baseName(path),
    ]),
  };
}

function constantCases(): Record<string, unknown> {
  return {
    constants: [
      ["INDEX_SCHEMA", core.INDEX_SCHEMA],
      ["EXCLUSION_REASONS", core.EXCLUSION_REASONS],
      ["EXPLAINER_SCHEMA", core.EXPLAINER_SCHEMA],
      ["DEFAULT_EDGE_KINDS", core.DEFAULT_EDGE_KINDS],
      ["TEST_FILE_GLOBS", core.TEST_FILE_GLOBS],
      ["NODE_ROLES", core.NODE_ROLES],
      ["OUTSIDE_ROLES", core.OUTSIDE_ROLES],
      ["REPO_ID", core.REPO_ID],
      ["DERIVED_EDGE_KINDS", core.DERIVED_EDGE_KINDS],
      ["EDGE_KINDS", core.EDGE_KINDS],
      ["RESERVED_PREFIXES", core.RESERVED_PREFIXES],
      ["RELATIONSHIP_CAPABILITIES", core.RELATIONSHIP_CAPABILITIES],
      ["HEURISTIC_REFS_LIMIT", core.HEURISTIC_REFS_LIMIT],
      ["STRUCTURE_CAPABILITIES", core.STRUCTURE_CAPABILITIES],
      ["INDEX_PACKING", core.INDEX_PACKING],
    ],
    notAnalyzed: [null, ...core.EXCLUSION_REASONS].map((excluded) => [
      excluded,
      core.notAnalyzedReason({ excluded: excluded ?? undefined }),
    ]),
  };
}

write("cases.json", {
  util: [utilCases()],
  text: [textCases()],
  glob: [globCases()],
  languages: [languageCases()],
  ids: [idCases()],
  constants: [constantCases()],
});

// ─── <name>.expected.json ───────────────────────────────────────────────────────────────────────

/** At most `max` of `items`, evenly spread, the first one included. */
function sample<T>(items: readonly T[], max: number): T[] {
  if (items.length <= max) return [...items];
  const step = items.length / max;
  return Array.from({ length: max }, (_, n) => items[Math.floor(n * step)]!);
}

/** A typo: the two characters in the middle change places. */
function swapMiddle(text: string): string {
  if (text.length < 2) return `${text}x`;
  const at = Math.floor(text.length / 2);
  const swapped = text.slice(0, at - 1) + text[at] + text[at - 1] + text.slice(at + 1);
  return whole(swapped) ? swapped : `${text}x`;
}

function expected(index: any, full: boolean): Record<string, unknown> {
  const m = new core.IndexModel(index);
  const files: any[] = sample(m.files, 150);
  const symbols: any[] = sample(m.symbols, 80);
  const ids = (list: readonly any[]) => list.map((s) => s.id);
  /** A reference in few characters: its place in `index.refs`. */
  const place = new Map<unknown, number>(index.refs.map((r: unknown, n: number) => [r, n]));
  const refs = (list: readonly any[]) => list.map((r) => place.get(r));

  const suggestSymbols: unknown[] = [];
  for (const [n, s] of sample(m.symbols, 25).entries()) {
    const last = s.path.slice(s.path.lastIndexOf(".") + 1);
    const other = m.files[(n * 7) % m.files.length]!.path;
    const hint = { kind: s.kind, lines: s.range.endLine - s.range.startLine + 1, hash: s.hash };
    const asks: [string, string, number, object][] = [
      [s.file, swapMiddle(s.path), 5, {}],
      [s.file, `Foo.${last}`, 5, {}],
      [s.file, s.path.toUpperCase(), 3, {}],
      [other, s.path, 5, {}],
      [other, s.path, 5, hint],
      [s.file, `${s.path}Renamed`, 5, { kind: hint.kind, lines: hint.lines }],
      [s.file, last.slice(0, -1), 1, { kind: hint.kind }],
      [other, `Nothing.like.${last}`, 5, { hash: hint.hash }],
    ];
    for (const [file, path, limit, h] of asks)
      suggestSymbols.push([file, path, limit, h, ids(m.suggestSymbols(file, path, limit, h))]);
  }

  const suggestFiles: unknown[] = [];
  for (const f of sample(m.files, 20)) {
    const base = core.baseName(f.path);
    for (const input of [
      base,
      `lib/${base}`,
      base.toUpperCase(),
      base.slice(0, -1),
      swapMiddle(f.path),
    ])
      for (const limit of [5, 2]) suggestFiles.push([input, limit, m.suggestFiles(input, limit)]);
  }
  for (const input of ["", "zzz", "a", ".", "/", "test", "index", "README", "é"])
    suggestFiles.push([input, 5, m.suggestFiles(input, 5)]);

  const loose: string[] = [
    "",
    " ",
    "repo",
    " repo ",
    ".",
    "./",
    "/",
    "grp:x",
    "concept:y",
    "dispatch:3",
    "view:v",
    "edge:calls:file:a->file:b",
    "ghost:dir:src",
    "stub:in:file:a->ghost:dir:b",
    "file:",
    "sym:",
    "dir:",
    "dir:.",
    "dir:./",
    "x:y",
    "#",
    "a#b",
    "sym:#x",
    "nowhere/at/all",
    "src",
    "SRC",
    "tests",
    "test",
    "lib",
    "﻿src ",
    "src\\",
  ];
  for (const f of sample(m.files, 12)) {
    const base = core.baseName(f.path);
    const dir = core.dirOf(f.path);
    loose.push(
      f.path,
      `./${f.path}`,
      `././${f.path}/`,
      `file:${f.path}`,
      `dir:${f.path}`,
      `${f.path}#`,
      `sym:${f.path}#`,
      f.path.toUpperCase(),
      base,
      f.path.slice(0, -1),
      `file:${f.path.slice(0, -1)}`,
      `dir:${dir}`,
      `file:${dir}`,
      `${dir}/`,
      `dir:${swapMiddle(dir)}`,
      `dir:${core.baseName(dir)}`,
      `dir:${core.baseName(dir)}s`,
      f.path.replace(/\//g, "\\"),
      `${swapMiddle(f.path)}#X`,
    );
  }
  for (const s of sample(m.symbols, 20)) {
    const last = s.path.slice(s.path.lastIndexOf(".") + 1);
    loose.push(
      `sym:${s.id}`,
      s.id,
      `./${s.id}`,
      s.id.slice(0, -1),
      `sym:${s.file}#${swapMiddle(s.path)}`,
      `${s.file}#Foo.${last}`,
      `${s.file}#${s.path.toUpperCase()}`,
      `sym:${s.file}#${last}`,
    );
  }
  const normalize = [...new Set(loose)].map((input) => [input, core.normalizeElementId(input, m)]);

  const head = sample(m.files, 6).map((f: any) => f.path);
  const hunks: unknown[] = [];
  const change = (over: object) => ({ base: "0000000", head: index.commit, files: [], ...over });
  const changes = [
    change({ files: head.map((path: string) => ({ path, status: "modified", hunks })) }),
    change({
      head: "ffffffffffffffffffffffffffffffffffffffff",
      files: [
        ...head
          .slice(0, 2)
          .map((path: string) => ({ path, status: "renamed", oldPath: `old/${path}`, hunks })),
        { path: "gone.ts", status: "deleted", hunks },
        { path: "also-gone.bin", status: "deleted", hunks, excluded: "binary" },
        { path: "new/unindexed.ts", status: "added", hunks },
        { path: "package-lock.json", status: "modified", hunks, excluded: "lockfile" },
        { path: "big.sql", status: "added", hunks, excluded: "oversized" },
        { path: "big2.sql", status: "added", hunks, excluded: "oversized" },
        { path: "vendor/x.js", status: "added", hunks, excluded: "dependency" },
        { path: "link", status: "added", hunks, excluded: "non-file" },
        { path: "locked", status: "added", hunks, excluded: "unreadable" },
        { path: ".explainer/a.explainer.json", status: "added", hunks, excluded: "generated" },
        { path: "img.png", status: "added", hunks, excluded: "binary" },
      ],
    }),
    change({
      worktree: true,
      files: head.map((path: string) => ({ path, status: "added", hunks })),
    }),
    change({ worktree: true, head: `wt-${index.commit}`, files: [] }),
    change({ files: m.files.map((f: any) => ({ path: f.path, status: "modified", hunks })) }),
  ];

  const fileAnswers = [...files, { path: "nope.ts", lines: 3 }].map((f) => ({
    path: f.path,
    has: m.hasFile(f.path),
    lines: orNull(m.file(f.path)?.lines),
    inFile: ids(m.symbolsInFile(f.path)),
    top: ids(m.topLevelSymbols(f.path)),
    moduleScope: [
      m.moduleScopeId(f.path),
      m.isModuleScope(`${f.path}#`),
      orNull(m.fileOfSymbolId(`${f.path}#`)),
    ],
    from: refs(m.refsFrom(`${f.path}#`)),
    // the innermost symbol at lines 0, 1, 4, 7, ... up to past the end
    innermost: Array.from({ length: Math.floor((f.lines + 4) / 3) + 1 }, (_, n) =>
      orNull(m.innermostSymbolAt(f.path, n === 0 ? 0 : n * 3 - 2)?.id),
    ),
  }));
  const symbolAnswers = symbols.map((s) => {
    const top = m.topLevelSymbols(s.file)[0]?.id ?? "";
    return {
      id: s.id,
      at: orNull(m.symbolAt(s.file, s.path)?.id),
      children: ids(m.childSymbols(s.id)),
      parent: orNull(m.parentSymbol(s.id)?.id),
      top,
      within: [
        m.symbolWithin(s.id, s.id),
        m.symbolWithin(s.id, top),
        m.symbolWithin(top, s.id),
        m.symbolWithin(s.id, "nope#x"),
      ],
      fileOf: orNull(m.fileOfSymbolId(s.id)),
      from: refs(m.refsFrom(s.id)),
      to: refs(m.refsTo(s.id)),
    };
  });

  const packed = core.packIndex(index);
  const packedJson = JSON.stringify(packed);
  return {
    model: [
      {
        commit: m.commit,
        files: m.files.map((f: any) => f.path),
        symbolCount: m.symbols.length,
        symbols: ids(sample(m.symbols, 100)),
        refCount: m.refs.length,
        directories: m.directories,
      },
    ],
    dirs: ["", "nope", ...m.directories].map((dir: string) => ({
      dir,
      has: m.hasDirectory(dir),
      parent: orNull(m.dirParent(dir)),
      children: m.dirChildren(dir),
      under: m.filesUnder(dir),
    })),
    ...(full
      ? { files: fileAnswers, symbols: symbolAnswers, suggestSymbols, suggestFiles, normalize }
      : {}),
    analysis: [{ describe: core.describeAnalysis(index), reader: core.readerCoverage(index) }],
    omissions: changes.map((record) => [record, core.changeOmissions(record, index)]),
    pack: [
      {
        ids: packed.ids.length,
        packedSymbols: packed.symbols.filter(Array.isArray).length,
        packedRefs: packed.refs.filter(Array.isArray).length,
        // the packed index as `xpl bundle` writes it into a page: the whole text for a small one
        json: packedJson.length < 40_000 ? packedJson : null,
        length: packedJson.length,
        hash: core.hashNormalized(packedJson),
      },
    ],
  };
}
/** The indexes that get every question. The others get the short ones: the model's lists, analysis, packing. */
const FULL = [
  "ts-jobrunner.index.json",
  "go-jobrunner.index.json",
  "java-jobrunner.index.json",
  "xpl.index.json",
];

for (const name of readdirSync(out).sort()) {
  if (!name.endsWith(".index.json")) continue;
  const index = JSON.parse(readFileSync(join(out, name), "utf8"));
  write(name.replace(/\.index\.json$/, ".expected.json"), expected(index, FULL.includes(name)));
}
