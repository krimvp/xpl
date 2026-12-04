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

// ─── model.cases.json and <name>.model.json: model.ts, stubs.ts, levels.ts, sequence.ts, flow.ts ────
//
// `<name>.model.json` holds what the model of a committed explainer answers, built over `<name>.index.json`:
// the explainers of the ts, py and go fixtures, and xpl's own (`xpl.model.json`, which git ignores like the
// index it needs). `model.cases.json` holds the answers that need no real index: JavaScript's conversions of
// loose JSON, and models of explainers with malformed entries over a small index.

/** The value, or what was thrown: TypeScript throws on some malformed explainers. */
function safe<T>(make: () => T): T | { throws: string } {
  try {
    return make();
  } catch (error) {
    return { throws: (error as Error).message };
  }
}

/** Every string in a JSON value that could be an id: short, without white space. */
function idStrings(value: unknown, out: Set<string>): void {
  if (typeof value === "string") {
    if (value.length <= 300 && !/\s/.test(value)) out.add(value);
  } else if (Array.isArray(value)) {
    for (const item of value) idStrings(item, out);
  } else if (typeof value === "object" && value !== null) {
    for (const item of Object.values(value)) idStrings(item, out);
  }
}

const UNKNOWN_IDS = [
  "repo",
  "",
  "nope",
  "dir:nope",
  "file:gone.ts",
  "sym:gone.ts#Gone",
  "grp:nope",
  "concept:nope",
  "edge:nope",
  "edge:calls:repo->repo",
  "edge:calls:repo->file:gone.ts",
  "ghost:repo",
  "view:nope",
  "tour:nope",
  "nope:1",
];

/** What the model says about one id. */
function idAnswer(m: any, id: string): Record<string, unknown> {
  const element = safe(() => m.element(id));
  return {
    id,
    node: safe(() => orNull(m.node(id))),
    has: safe(() => [m.hasNode(id), m.hasElement(id)]),
    type: safe(() => orNull(m.element(id)?.type)),
    derived:
      element && (element as any).type === "derived-edge"
        ? [(element as any).kind, (element as any).from, (element as any).to]
        : null,
    parent: safe(() => orNull(m.parent(id))),
    children: m.children(id),
    members: m.members(id),
    ancestors: safe(() => m.ancestors(id)),
    groups: m.groupIdsContaining(id),
    containing: safe(() => m.groupsContaining(id).map((g: any) => g.id)),
    label: safe(() => String(m.label(id))),
    stepView: orNull(m.stepViewId(id)),
    step: orNull(m.step(id)?.index),
  };
}

/** The anchors stored anywhere in an explainer, as places in code. */
function anchorPlaces(value: unknown, out: unknown[]): void {
  if (Array.isArray(value)) {
    for (const item of value) anchorPlaces(item, out);
  } else if (typeof value === "object" && value !== null) {
    const v = value as any;
    if (typeof v.file === "string" && typeof v.role === "string" && typeof v.hash === "string") {
      const range = v.resolved?.range;
      const lines = range ? { startLine: range.startLine, endLine: range.endLine } : undefined;
      out.push({ file: v.file, ...(v.symbol !== undefined ? { symbol: v.symbol } : {}), range: lines });
      out.push({ file: v.file, ...(lines ? { range: lines } : {}) });
      if (v.symbol !== undefined) out.push({ file: v.file, symbol: v.symbol });
    }
    for (const item of Object.values(v)) anchorPlaces(item, out);
  }
}

const bits = (flags: boolean[]): string => flags.map((flag) => (flag ? "1" : "0")).join("");

/** The candidates `deriveGraph` hands to `planStubs` for a view, and the ids it calls covered. */
function stubInputs(view: any, m: any): { candidates: any[]; covered: string[] } {
  const all = core.deriveGraph({ ...view, stubs: { mode: "all" }, hidden: [] }, m);
  const candidates = all.stubs.map((stub: any) => ({
    direction: stub.direction,
    inside: stub.inside,
    target: stub.ghost,
    kinds: stub.kinds,
    count: stub.count,
  }));
  const covered = new Set<string>();
  const visited = new Set<string>();
  const mark = (id: string) => {
    if (visited.has(id)) return;
    visited.add(id);
    covered.add(id);
    for (const ancestor of m.ancestors(id)) covered.add(ancestor);
    for (const member of m.members(id)) mark(member);
  };
  const include = Array.isArray(view.include) ? view.include : [];
  for (const id of new Set<string>(include)) if (typeof id === "string" && m.hasNode(id)) mark(id);
  return { candidates, covered: [...covered] };
}

function stubRuns(view: any, m: any): Record<string, unknown> {
  const { candidates, covered } = stubInputs(view, m);
  const coveredSet = new Set(covered);
  const plan = (policy: unknown, hidden: string[]) =>
    core.planStubs(
      candidates.map((c: any) => ({ ...c, kinds: new Set(c.kinds) })),
      { model: m, policy, covered: (id: string) => coveredSet.has(id), hidden: new Set(hidden) },
    );
  const own = core.resolveStubPolicy(view.stubs);
  const top = plan({ mode: "top", max: 8 }, []);
  const tight = plan({ mode: "top", max: 2 }, []);
  // ids that hide something: a ghost, a stub, a target, a box, a folded ghost and one of its stubs
  const hiddenSets: string[][] = [
    Array.isArray(view.hidden) ? view.hidden.filter((id: unknown) => typeof id === "string") : [],
    [top.ghosts[0]?.id, top.stubs.at(-1)?.id].filter((id) => id !== undefined),
    [candidates[0]?.target, candidates.at(-1)?.inside].filter((id) => id !== undefined),
    [tight.ghosts.find((g: any) => g.kind === "more")?.id, "ghost:nope"].filter((id) => id !== undefined),
    [
      tight.stubs.find((s: any) => s.ghost.startsWith("more:"))?.id,
      tight.ghosts.find((g: any) => g.kind === "rest")?.id,
      tight.ghosts.find((g: any) => g.kind === "rest")?.targets[0]?.target,
    ].filter((id) => id !== undefined),
  ];
  const policies = [
    own,
    { mode: "top", max: 8 },
    { mode: "top", max: 2 },
    { mode: "top", max: 0 },
    { mode: "all", max: 8 },
    { mode: "none", max: 8 },
  ];
  const runs: unknown[] = [];
  const seen = new Set<string>();
  for (const policy of policies) {
    for (const hidden of hiddenSets) {
      const key = JSON.stringify([policy, hidden]);
      if (seen.has(key)) continue;
      seen.add(key);
      runs.push({ policy, hidden, plan: plan(policy, hidden) });
    }
  }
  // the inputs are the ones `deriveGraph` uses: with nothing hidden, the plan is the view's own stubs and ghosts
  if (!Array.isArray(view.hidden) || view.hidden.length === 0) {
    const real = core.deriveGraph(view, m);
    const same = plan(own, []);
    if (!util.deepEqual({ stubs: real.stubs, ghosts: real.ghosts }, same))
      throw new Error(`planStubs over the rebuilt candidates differs from deriveGraph for ${view.id}`);
  }
  return { view: view.id, candidates, covered, runs };
}

function sequenceAnswer(view: any, m: any): Record<string, unknown> {
  return {
    view: view.id,
    frames: safe(() => core.resolveFrames(view)),
    arms: safe(() =>
      (Array.isArray(view.frames) ? view.frames : []).map((frame: any, n: number) => [
        n,
        core.frameArms(view, frame, 0, Math.max(0, (view.steps?.length ?? 1) - 1)),
      ]),
    ),
    participants: safe(() => core.participantLabels(view, m)),
    flow: safe(() => core.processFlow(view)),
    stepIndex: (Array.isArray(view.steps) ? view.steps : [])
      .filter((step: any) => typeof step?.id === "string")
      .map((step: any) => [step.id, core.stepIndex(view, step.id)]),
  };
}

function modelAnswers(explainer: any, index: any, samples: number): Record<string, unknown> {
  const im = new core.IndexModel(index);
  const m = new core.ExplainerModel(explainer, im);
  const ids = new Set<string>(UNKNOWN_IDS);
  idStrings(explainer, ids);
  for (const dir of sample(im.directories as string[], samples)) ids.add(core.dirId(dir));
  for (const file of sample(im.files as any[], samples)) ids.add(core.fileId(file.path));
  for (const sym of sample(im.symbols as any[], samples * 2)) ids.add(core.symId(sym.file, sym.path));
  const nodeIds = [...ids].filter((id) => safe(() => m.hasNode(id)) === true);
  for (const from of sample(nodeIds, 6))
    for (const to of sample(nodeIds, 5)) ids.add(core.derivedEdgeId("calls", from, to));

  const holders = sample(
    nodeIds.filter((id) => !id.startsWith("sym:")),
    80,
  );
  const inside = sample(nodeIds, 80);
  const places: any[] = [];
  anchorPlaces(explainer, places);
  const wheres = sample(places, 240);
  const views: any[] = m.views;
  const graphs = views.filter((view) => view.type === "graph");
  const everyBox = new Set<string>(nodeIds);
  return {
    lists: [
      {
        storedEdges: m.storedEdges.map((e: any) => e.id),
        concepts: m.concepts.map((c: any) => c.id),
        views: views.map((v) => v.id),
        tours: m.tours.map((t: any) => t.id),
        groups: m.groups.map((g: any) => g.id),
      },
    ],
    ids: [...ids].map((id) => idAnswer(m, id)),
    subtree: [
      { inside },
      ...holders.map((holder) => [
        holder,
        bits(inside.map((id) => m.subtreeContains(holder, id))),
      ]),
    ],
    containsCode: [
      { wheres },
      ...holders.map((holder) => [
        holder,
        bits(wheres.map((where) => m.containsCode(holder, where))),
      ]),
    ],
    levels: views.map((view) => {
      const level = safe(() => core.parentLevel(m, view.id)) as any;
      const opened = view.type === "graph" ? core.expandInPlace(view, m, everyBox) : view;
      return {
        view: view.id,
        parent: level ? [level.view.id, level.box] : null,
        trail: core.zoomTrail(m, view.id).map((l: any) => [l.view.id, l.box]),
        // `null`: the view came back as it was
        expanded: opened === view ? null : opened,
      };
    }),
    opens: nodeIds
      .filter((id) => m.node(id)?.opens !== undefined)
      .map((id) => [id, orNull(core.opensView(m, id)?.id), core.canExpandInPlace(m, id)]),
    stubs: graphs.map((view) => stubRuns(view, m)),
    sequence: views.filter((view) => view.type !== "graph").map((view) => sequenceAnswer(view, m)),
  };
}

// A small index for the explainers with malformed entries: two files, a class with a method, a function.
const SMALL_INDEX = {
  schema: core.INDEX_SCHEMA,
  commit: "c1",
  tool: "golden",
  languages: {},
  files: [
    { path: "src/a.ts", language: "typescript", hash: "sha256-v2:000000000000", lines: 40 },
    { path: "src/lib/b.go", language: "go", hash: "sha256-v2:000000000001", lines: 20 },
    { path: "top.rb", language: "ruby", hash: "sha256-v2:000000000002", lines: 9 },
  ],
  symbols: [
    sym("src/a.ts", "A", "class", 1, 30),
    sym("src/a.ts", "A.run", "method", 3, 9, "src/a.ts#A"),
    sym("src/a.ts", "A.count", "variable", 10, 10, "src/a.ts#A"),
    sym("src/a.ts", "helper", "function", 32, 38),
    sym("src/lib/b.go", "B", "class", 2, 8),
    sym("src/lib/b.go", "B.Do", "method", 10, 14, "src/lib/b.go#B"),
    sym("top.rb", "Top.self.run", "method", 2, 4),
    // a parent in another file, and a parent that is not in the index
    sym("top.rb", "Far", "function", 5, 6, "src/a.ts#A"),
    sym("top.rb", "Lost", "function", 7, 8, "top.rb#Nowhere"),
  ],
  refs: [],
};
function sym(file: string, path: string, kind: string, startLine: number, endLine: number, parent?: string) {
  return {
    id: `${file}#${path}`,
    file,
    path,
    kind,
    range: { startLine, endLine },
    hash: "sha256-v2:aaaaaaaaaaaa",
    ...(parent ? { parent } : {}),
  };
}

const shell = (parts: Record<string, unknown>) => ({
  schema: core.EXPLAINER_SCHEMA,
  title: "T",
  repo: { name: "acme/small", commit: "c1" },
  index: { path: ".explainer/index-c1.json", commit: "c1" },
  nodes: [],
  edges: [],
  concepts: [],
  views: [],
  tours: [],
  ...parts,
});
const grp = (id: string, over: Record<string, unknown> = {}) => ({
  id,
  kind: "group",
  label: id.slice(4),
  parent: "repo",
  members: [],
  anchors: [],
  provenance: { origin: "llm" },
  ...over,
});
const anchorAt = (file: string, over: Record<string, unknown> = {}) => ({
  file,
  role: "usage",
  hash: "sha256-v2:aaaaaaaaaaaa",
  ...over,
});
const seqStep = (id: unknown, over: Record<string, unknown> = {}) => ({
  id,
  from: "file:src/a.ts",
  to: "file:top.rb",
  label: `step ${String(id)}`,
  kind: "call",
  anchors: [],
  ...over,
});
const frame = (id: string, fromStep: unknown, toStep: unknown, over: Record<string, unknown> = {}) => ({
  id: `frame:${id}`,
  kind: "loop",
  label: id,
  fromStep,
  toStep,
  ...over,
});
const fiveSteps = ["s:1", "s:2", "s:3", "s:4", "s:5"].map((id) => seqStep(id));
const seq = (id: string, over: Record<string, unknown>) => ({
  id,
  type: "sequence",
  title: id,
  scope: { root: "repo", depth: 1 },
  participants: ["file:src/a.ts", "file:top.rb"],
  steps: fiveSteps,
  provenance: { origin: "llm" },
  ...over,
});

/** Explainers a person could leave behind after editing the file by hand. */
const ODD_EXPLAINERS: [string, unknown][] = [
  ["empty object", {}],
  ["lists that are not lists", shell({ nodes: "x", edges: null, concepts: 5, views: {}, tours: true })],
  ["repo is text", shell({ repo: "acme" })],
  ["repo name is a number", shell({ repo: { name: 5 } })],
  ["repo name is null", shell({ repo: { name: null } })],
  [
    "entries that are not records, and repeated ids",
    shell({
      nodes: [
        null,
        5,
        "grp:text",
        [],
        { id: 5 },
        { label: "no id" },
        grp("grp:first", { label: "first" }),
        grp("grp:first", { label: "second", members: ["file:top.rb"] }),
        { id: "file:src/a.ts", label: "First overlay" },
        { id: "file:src/a.ts", label: "Second overlay" },
      ],
      edges: [null, { id: "edge:e", label: "one", kind: "calls" }, { id: "edge:e", label: "two" }, { id: 7 }],
      concepts: [{ id: "concept:c", label: "one" }, "concept:text", { id: "concept:c", label: "two" }],
      tours: [{ id: "tour:t", title: "one" }, { id: "tour:t", title: "two" }, 5],
      views: [
        null,
        { id: "view:s", type: "sequence", steps: [null, { id: 5 }, { id: "s:1", label: 3 }, "x", { id: "s:1" }] },
        { id: "view:s", type: "flow", steps: [{ id: "s:2" }, { id: "s:1", label: "taken" }] },
        { id: "view:g", type: "graph", steps: [{ id: "s:3" }], include: ["grp:first", 5, null] },
        { id: "view:odd", type: "sequence", steps: "none" },
        { id: "view:untyped", steps: [{ id: "s:4" }] },
      ],
    }),
  ],
  [
    "a group with fields of the wrong type",
    shell({
      nodes: [
        {
          id: "grp:j",
          label: 7,
          members: ["file:src/a.ts", 5, null, "grp:k", "nope", ["x"]],
          parent: 5,
          anchors: "no",
          provenance: null,
          sketch: true,
          extra: { kept: [1, 2] },
          kind: "file",
          stored: "x",
        },
        { id: "grp:k" },
        { id: "grp:l", label: "", parent: "dir:nope", members: "file:top.rb", sketch: "yes", opens: 5 },
        { id: "grp:m", label: null, parent: "grp:m", members: [], summary: 4, role: "nope", tech: ["x"] },
        { id: "grp:n", label: ["a", null, 1], parent: "file:src/a.ts", provenance: "llm", opens: "view:nope" },
        { id: "grp:o", label: { text: "x" }, parent: "grp:k", provenance: { origin: "user" }, opens: "view:g" },
        { id: "grp:p", label: true, parent: "sym:src/a.ts#A.run" },
      ],
      views: [{ id: "view:g", type: "graph", include: ["grp:o", "grp:j", "file:src/a.ts"] }],
    }),
  ],
  [
    "overlays with fields of the wrong type",
    shell({
      nodes: [
        {
          id: "file:src/a.ts",
          label: 9,
          summary: null,
          detail: 4,
          members: [1, "x"],
          role: "x",
          tech: 0,
          opens: false,
          anchors: {},
          sketch: true,
          kind: "zzz",
          parent: "grp:nope",
          extra: 1,
        },
        { id: "sym:src/a.ts#A.run", label: "", provenance: 5, anchors: [null, 5, { file: 1 }], opens: "view:in" },
        { id: "sym:src/a.ts#A.count", label: "Count", summary: "", sketch: true },
        { id: "sym:src/lib/b.go#B", summary: "A Go struct.", role: "component", tech: "Go" },
        { id: "sym:top.rb#Top.self.run" },
        { id: "sym:top.rb#Far", label: "Far away" },
        { id: "dir:src/lib", label: "Library", members: null },
        { id: "repo", label: "The repo", summary: "All of it.", opens: "view:top" },
        { id: "file:gone.ts", label: "Gone" },
        { id: "nonsense", label: "Nonsense" },
        { id: "concept:c", label: "Not a node" },
      ],
      views: [
        { id: "view:top", type: "graph", include: ["repo", "sym:src/a.ts#A.run", "dir:src/lib"] },
        { id: "view:in", type: "graph", include: ["sym:src/a.ts#A.count", "repo"] },
        { id: "view:loop", type: "graph", include: [] },
      ],
    }),
  ],
  [
    "groups in each other, as members",
    shell({
      nodes: [
        grp("grp:a", { members: ["grp:b", "file:src/a.ts"] }),
        grp("grp:b", { members: ["grp:c"] }),
        grp("grp:c", { members: ["grp:a", "sym:src/lib/b.go#B", "grp:c"] }),
        grp("grp:d", { members: ["grp:d"] }),
        grp("grp:e", { members: ["grp:a", "grp:a", "dir:src/lib"], parent: "grp:d" }),
      ],
    }),
  ],
  [
    "groups in each other, as parents",
    shell({
      nodes: [
        grp("grp:a", { parent: "grp:b" }),
        grp("grp:b", { parent: "grp:a", members: ["file:top.rb"] }),
        grp("grp:c", { parent: "grp:a" }),
        grp("grp:d", { members: ["grp:a", "grp:x"] }),
        grp("grp:x", { parent: "grp:y" }),
        grp("grp:y", { parent: "grp:z" }),
        grp("grp:z", { parent: "grp:x" }),
        grp("grp:self", { parent: "grp:self" }),
        grp("grp:under-self", { parent: "grp:self" }),
        grp("grp:fine", { parent: "grp:d" }),
      ],
      edges: [{ id: "edge:in-loop", from: "grp:a", to: "grp:fine", kind: "custom", label: "x" }],
    }),
  ],
  [
    "labels of edges, concepts and steps",
    shell({
      edges: [
        { id: "edge:a", label: 0, kind: "calls" },
        { id: "edge:b" },
        { id: "edge:c", label: "", kind: 5 },
        { id: "edge:d", label: [], kind: "reads" },
        { id: "edge:e", label: { x: 1 } },
        { id: "edge:f", label: false, kind: null },
        { id: "edge:g", label: 1.5 },
        { id: "edge:calls:file:src/a.ts->file:top.rb", label: "stored on a derived id" },
        { id: "s:9", label: "an edge named like a step" },
        { id: "concept:x", label: "an edge named like a concept" },
      ],
      concepts: [{ id: "concept:x" }, { id: "concept:y", label: null }, { id: "concept:z", label: 12 }],
      views: [
        seq("view:s", {
          steps: [seqStep("s:9", { label: 3 }), seqStep("s:10", { label: undefined }), seqStep("edge:a")],
        }),
      ],
    }),
  ],
  [
    "a group whose anchors are its code",
    shell({
      nodes: [
        grp("grp:db", {
          anchors: [
            anchorAt("src/a.ts", { symbol: "A.run", resolved: { range: { startLine: 3, endLine: 9 } } }),
            anchorAt("top.rb"),
            anchorAt("src/lib/b.go", { at: "base" }),
            anchorAt("src/lib/b.go", { span: { from: 1, to: 2 } }),
            null,
            "text",
          ],
        }),
        grp("grp:odd", {
          anchors: [
            anchorAt("src/a.ts", { symbol: null, resolved: null }),
            anchorAt("src/a.ts", { symbol: 5, resolved: "text" }),
            anchorAt("src/a.ts", { symbol: "", resolved: { range: 7 } }),
            anchorAt("top.rb", { resolved: { range: { startLine: "2", endLine: null } } }),
            anchorAt("src/lib/b.go", { symbol: "B", resolved: { range: {} } }),
          ],
        }),
        grp("grp:both", { members: ["grp:db", "sym:src/lib/b.go#B.Do", "grp:both"] }),
      ],
    }),
  ],
];

/** Places in the small index to ask `containsCode` about. */
const SMALL_WHERES: unknown[] = [
  { file: "src/a.ts" },
  { file: "src/a.ts", symbol: "A.run" },
  { file: "src/a.ts", symbol: "A" },
  { file: "src/a.ts", symbol: "A.run.inner" },
  { file: "src/a.ts", symbol: "A.runner" },
  { file: "src/a.ts", symbol: "" },
  { file: "src/a.ts", symbol: "5.x" },
  { file: "src/a.ts", symbol: "null.x" },
  { file: "src/a.ts", range: { startLine: 4, endLine: 5 } },
  { file: "src/a.ts", range: { startLine: 1, endLine: 2 } },
  { file: "src/a.ts", range: { startLine: 9, endLine: 12 } },
  { file: "src/a.ts", symbol: "", range: { startLine: 4, endLine: 5 } },
  { file: "src/a.ts", symbol: "helper", range: { startLine: 33, endLine: 33 } },
  { file: "src/lib/b.go" },
  { file: "src/lib/b.go", symbol: "B.Do" },
  { file: "src/lib/b.go", symbol: "B.Do.x" },
  { file: "src/lib/b.go", range: { startLine: 10, endLine: 12 } },
  { file: "src/lib/b.go", range: { startLine: 1, endLine: 20 } },
  { file: "src/library/b.go" },
  { file: "top.rb" },
  { file: "top.rb", symbol: "Far" },
  { file: "top.rb", range: { startLine: 1, endLine: 2 } },
  { file: "top.rb", range: { startLine: 3, endLine: 9 } },
  { file: "top.rb", range: { startLine: 0, endLine: 0 } },
  { file: "nope.ts", symbol: "A" },
];

function oddModels(): unknown[] {
  return ODD_EXPLAINERS.map(([name, explainer]) => {
    const im = new core.IndexModel(SMALL_INDEX);
    const m = new core.ExplainerModel(explainer, im);
    const ids = new Set<string>(UNKNOWN_IDS);
    idStrings(explainer, ids);
    for (const dir of im.directories as string[]) ids.add(core.dirId(dir));
    for (const file of im.files as any[]) ids.add(core.fileId(file.path));
    for (const s of im.symbols as any[]) ids.add(core.symId(s.file, s.path));
    ids.add("edge:calls:grp:a->grp:fine").add("edge:reads:grp:j->sym:src/a.ts#A");
    const all = [...ids];
    const views: any[] = safe(() => m.views) as any[];
    return {
      name,
      explainer,
      lists: {
        storedEdges: m.storedEdges.map((e: any) => e.id),
        concepts: m.concepts.map((c: any) => c.id),
        views: views.map((v) => v.id),
        tours: m.tours.map((t: any) => t.id),
        groups: m.groups.map((g: any) => g.id),
      },
      ids: all.map((id) => idAnswer(m, id)),
      // "!": TypeScript overflows its stack (a group whose parents form a loop)
      subtree: all.map((holder) => [
        holder,
        all
          .map((id) => {
            const answer = safe(() => m.subtreeContains(holder, id));
            return answer === true ? "1" : answer === false ? "0" : "!";
          })
          .join(""),
      ]),
      containsCode: all.map((holder) => [
        holder,
        bits(SMALL_WHERES.map((where) => m.containsCode(holder, where))),
      ]),
      levels: views.map((view) => {
        const level = safe(() => core.parentLevel(m, view.id)) as any;
        const opened = safe(() => core.expandInPlace(view, m, new Set(all)));
        return {
          view: view.id,
          parent: level?.throws ? level : level ? [level.view.id, level.box] : null,
          trail: safe(() => core.zoomTrail(m, view.id).map((l: any) => [l.view.id, l.box])),
          expanded: opened === view ? null : opened,
        };
      }),
      opens: all.map((id) => [
        id,
        safe(() => orNull(core.opensView(m, id)?.id)),
        safe(() => core.canExpandInPlace(m, id)),
      ]),
    };
  });
}

/** Sequence and flow views with frames, arms and links of every shape, the wrong ones included. */
const ODD_VIEWS: unknown[] = [
  seq("view:plain", {}),
  seq("view:bare", { steps: undefined, participants: undefined, frames: undefined }),
  seq("view:not-lists", { steps: "x", participants: 5, frames: {} }),
  seq("view:nested", {
    frames: [
      frame("inner", "s:3", "s:3"),
      frame("outer", "s:1", "s:5"),
      frame("middle", "s:2", "s:4"),
      frame("apart", "s:1", "s:1"),
      frame("same-as-middle", "s:2", "s:4"),
      frame("overlaps", "s:4", "s:5"),
      frame("unknown", "s:9", "s:2"),
      frame("reversed", "s:4", "s:2"),
    ],
  }),
  seq("view:arms", {
    frames: [
      frame("ok", "s:1", "s:3", {
        kind: "alt",
        arms: [
          { label: "yes", fromStep: "s:1", toStep: "s:2" },
          { label: "no", fromStep: "s:3", toStep: "s:3" },
        ],
      }),
      frame("three", "s:1", "s:5", {
        kind: "alt",
        arms: [
          { label: "a", fromStep: "s:1", toStep: "s:1" },
          { label: "b", fromStep: "s:2", toStep: "s:4" },
          { label: "c", fromStep: "s:5", toStep: "s:5" },
        ],
      }),
      frame("gap", "s:1", "s:4", {
        kind: "alt",
        arms: [
          { label: "a", fromStep: "s:1", toStep: "s:1" },
          { label: "b", fromStep: "s:3", toStep: "s:4" },
        ],
      }),
      frame("overlap", "s:1", "s:4", {
        kind: "alt",
        arms: [
          { label: "a", fromStep: "s:1", toStep: "s:2" },
          { label: "b", fromStep: "s:2", toStep: "s:4" },
        ],
      }),
      frame("short", "s:1", "s:4", {
        kind: "alt",
        arms: [
          { label: "a", fromStep: "s:1", toStep: "s:2" },
          { label: "b", fromStep: "s:3", toStep: "s:3" },
        ],
      }),
      frame("late-start", "s:2", "s:5", {
        kind: "alt",
        arms: [
          { label: "a", fromStep: "s:3", toStep: "s:3" },
          { label: "b", fromStep: "s:4", toStep: "s:5" },
        ],
      }),
      frame("backwards", "s:1", "s:4", {
        kind: "alt",
        arms: [
          { label: "a", fromStep: "s:1", toStep: "s:2" },
          { label: "b", fromStep: "s:3", toStep: "s:2" },
        ],
      }),
      frame("past-the-end", "s:4", "s:5", {
        kind: "alt",
        arms: [
          { label: "a", fromStep: "s:4", toStep: "s:5" },
          { label: "b", fromStep: "s:1", toStep: "s:5" },
        ],
      }),
      frame("one-arm", "s:1", "s:2", { kind: "alt", arms: [{ label: "a", fromStep: "s:1", toStep: "s:2" }] }),
      frame("no-arms", "s:1", "s:2", { kind: "alt", arms: [] }),
      frame("loop-with-arms", "s:1", "s:2", { arms: [] }),
      frame("arms-not-a-list", "s:1", "s:2", { kind: "alt", arms: "two" }),
      frame("arms-null", "s:1", "s:2", { kind: "alt", arms: null }),
      frame("arm-not-a-record", "s:1", "s:2", { kind: "alt", arms: [null, 5] }),
      frame("arm-a-list", "s:1", "s:2", { kind: "alt", arms: [["x"], {}] }),
      frame("arm-label-missing", "s:1", "s:2", {
        kind: "alt",
        arms: [{ label: "a", fromStep: "s:1", toStep: "s:1" }, { fromStep: "s:2", toStep: "s:2" }],
      }),
      frame("arm-unknown-from", "s:1", "s:2", {
        kind: "alt",
        arms: [
          { label: "a", fromStep: "s:7", toStep: "s:1" },
          { label: "b", fromStep: "s:2", toStep: "s:2" },
        ],
      }),
      frame("arm-unknown-to", "s:1", "s:2", {
        kind: "alt",
        arms: [
          { label: "a", fromStep: "s:1", toStep: 5 },
          { label: "b", fromStep: "s:2", toStep: "s:2" },
        ],
      }),
      frame("arm-steps-missing", "s:1", "s:2", { kind: "alt", arms: [{ label: "a" }, { label: "b" }] }),
      frame("arm-steps-odd", "s:1", "s:2", {
        kind: "alt",
        arms: [
          { label: "a", fromStep: null, toStep: ["s:1"] },
          { label: "b", fromStep: { id: "s:2" }, toStep: true },
        ],
      }),
      { kind: "alt", arms: [], label: 5 },
      { id: 9, kind: 7, arms: [], fromStep: "s:1", toStep: "s:1" },
    ],
  }),
  seq("view:odd-frames", {
    frames: [5, "frame", [], {}, frame("ok", "s:2", "s:3"), frame("numbers", 1, 2), frame("nulls", null, null)],
  }),
  seq("view:null-frame", { frames: [frame("ok", "s:2", "s:3"), null] }),
  seq("view:steps-without-ids", {
    steps: [null, seqStep(undefined), seqStep("s:1"), 5, seqStep(7), seqStep("s:2"), seqStep(7), seqStep(null)],
    frames: [
      frame("no-steps", undefined, undefined),
      frame("by-number", 7, 7),
      frame("by-null", null, null),
      frame("mixed", "s:1", 7),
      frame("ok", "s:1", "s:2", {
        kind: "alt",
        arms: [
          { label: "a", fromStep: "s:1", toStep: 5 },
          { label: "b", fromStep: 7, toStep: "s:2" },
        ],
      }),
      frame("arms-by-number", "s:1", "s:2", {
        kind: "alt",
        arms: [
          { label: "a", fromStep: "s:1", toStep: 7 },
          { label: "b", fromStep: "s:2", toStep: "s:2" },
        ],
      }),
    ],
    participants: ["file:src/a.ts", "file:src/a.ts"],
  }),
  seq("view:twins", {
    participants: [
      "file:src/a.ts",
      "file:src/lib/b.go",
      "sym:src/a.ts#A.run",
      "sym:src/lib/b.go#B.Do",
      "grp:one",
      "grp:two",
      "dir:src",
      "dir:src/lib",
      "file:top.rb",
      "file:top.rb",
      "nope",
      "nope",
      "repo",
    ],
  }),
  seq("view:flow", {
    type: "flow",
    steps: [
      seqStep("f:1", {
        shape: "decision",
        next: [
          { step: "f:2", label: "yes" },
          { step: "f:4", label: "no" },
        ],
      }),
      seqStep("f:2", { next: [{ step: "f:1", kind: "recurse", label: "the child" }] }),
      seqStep("f:3", { shape: "terminal", next: [{ step: "f:2", kind: "return", label: "found" }] }),
      seqStep("f:4", { shape: "terminal" }),
    ],
    frames: [frame("first-two", "f:1", "f:2"), frame("all", "f:1", "f:4", { kind: "opt", label: "when ready" })],
  }),
  seq("view:flow-odd", {
    type: "flow",
    steps: [
      seqStep("f:1", { next: [{ step: "f:2" }, { step: "f:3" }, { step: "f:9" }, { step: "f:1", kind: "recurse" }] }),
      null,
      seqStep(5),
      seqStep("f:2", { next: [] }),
      seqStep("f:3", { next: "f:4" }),
      seqStep("f:4", { next: [{ kind: "return" }, { kind: "return", step: "f:1", label: null }, { label: "nowhere" }] }),
      seqStep("f:5", { shape: "terminal", next: [{ step: "f:1" }, { kind: "return" }, null, "f:1", 5, { kind: "recurse", step: "f:1" }] }),
      seqStep("f:6", { next: [{ step: "f:1", kind: "recurse" }, { step: "f:2", kind: "recurse", label: 5 }] }),
      seqStep("f:7", { shape: "diamond", next: [null, "f:1", 5, [], { step: null }, { step: 5 }, { step: "f:1", kind: "jump", label: ["x"] }] }),
      seqStep("f:8", { shape: null, next: [{ step: "f:1" }, { step: "f:2" }, { step: "f:3", kind: "return" }] }),
      seqStep("f:9", { shape: 5, next: [{ kind: "recurse" }] }),
      seqStep("f:10", { next: [{ step: "f:10" }, { step: "f:10" }] }),
    ],
    frames: [frame("a", "f:1", "f:3", { kind: 5, label: null }), frame("b", "f:2", "f:10", { label: ["x", 1] }), 7],
  }),
  { id: "view:graph", type: "graph", include: [] },
];

/** The explainer the views above are asked about (for the labels of their participants). */
const ODD_VIEWS_EXPLAINER = shell({
  nodes: [grp("grp:one", { label: "Same" }), grp("grp:two", { label: "Same" })],
});

function oddViews(): unknown[] {
  const im = new core.IndexModel(SMALL_INDEX);
  const m = new core.ExplainerModel(ODD_VIEWS_EXPLAINER, im);
  return ODD_VIEWS.map((view) => ({ input: view, ...sequenceAnswer(view, m) }));
}

const LOOSE_VALUES = [
  "null",
  "true",
  "false",
  "0",
  "-0",
  "1",
  "1.0",
  "-2.5",
  "1e21",
  "1e-7",
  "9007199254740993",
  '""',
  '"0"',
  '"text"',
  '" "',
  "[]",
  "[1]",
  '[1,"a",null,[2,[3,null]],{"x":1},true]',
  "[null]",
  "[[]]",
  "{}",
  '{"a":1}',
];

function looseCases(): Record<string, unknown> {
  const texts: (string | null)[] = [null, ...LOOSE_VALUES];
  const parse = (text: string | null): unknown => (text === null ? undefined : JSON.parse(text));
  return {
    // `null` as the text stands for `undefined`
    values: texts.map((text) => [text, String(parse(text)), Boolean(parse(text))]),
    strictEqual: texts.flatMap((a) => texts.map((b) => [a, b, parse(a) === parse(b)])),
    symbolLabel: [
      ["Runner.dispatch", "method"],
      ["NS.Runner.dispatch", "method"],
      ["outer.inner", "function"],
      ["workers.0.name", "key"],
      ["solo", "function"],
      ["solo", "method"],
      ["foo~2", "function"],
      ["Jobrunner.self.run", "method"],
      ["A.Jobrunner.self.run", "method"],
      ["self.run", "method"],
      ["a.self.self.run", "method"],
      ["Jobrunner.self.run", "function"],
      ["a..b", "method"],
      ["", "function"],
      [".", "method"],
      ["x.self.", "method"],
    ].map(([path, kind]) => [path, kind, core.symbolLabel({ path, kind })]),
    defaultLabel: [
      "repo",
      "dir:src/lib",
      "dir:nope/deeper",
      "file:src/a.ts",
      "file:gone/x.ts",
      "sym:src/a.ts#A.run",
      "sym:src/a.ts#A.count",
      "sym:top.rb#Top.self.run",
      "sym:gone.ts#Ghost.self.gone",
      "sym:gone.ts#a.b.c",
      "grp:x",
      "concept:c",
      "nonsense",
      "",
    ].map((id) => [id, core.defaultLabel(id, new core.IndexModel(SMALL_INDEX), "acme/small")]),
    stubPolicy: [
      null,
      "{}",
      '{"mode":"all"}',
      '{"mode":"none","max":3}',
      '{"max":0}',
      '{"max":2.9}',
      '{"max":-0}',
      '{"max":0.5}',
      '{"max":1e300}',
      '{"max":9007199254740993}',
      '{"mode":"some"}',
      '{"mode":1}',
      '{"mode":"TOP"}',
      '{"max":-1}',
      '{"max":-0.5}',
      '{"max":"3"}',
      '{"max":null}',
      '{"max":true}',
      '{"mode":"none","max":[3]}',
      "5",
      '"top"',
      "null",
      "[]",
      '[{"mode":"all"}]',
      '{"mode":"all","max":4,"extra":1}',
    ].map((text) => [text, core.resolveStubPolicy(parse(text))]),
    ghostKeys: [
      "more:in",
      "more:out",
      "more:",
      "more:both",
      "rest:file:src/a.ts",
      "rest:file:",
      "rest:file:a:b#c",
      "rest:dir:src",
      "rest:",
      "file:src/a.ts",
      "grp:g",
      "sym:a.ts#A",
      "repo",
      "",
      "ghost:more:in",
    ].map((key) => [
      key,
      core.parseGhostKey(key),
      core.isFoldedGhostKey(key),
      core.restGhostKey(key),
    ]),
    moreGhostKey: [core.moreGhostKey("in"), core.moreGhostKey("out"), core.MORE_IN, core.MORE_OUT],
    stubConstants: [core.STUB_MODES, core.DEFAULT_STUB_MODE, core.DEFAULT_STUB_MAX],
    levelLink: [null, "null", "5", '"recurse"', "{}", '{"kind":"recurse"}', '{"kind":"return"}', '{"kind":"jump"}', '{"kind":5}', '{"step":"x"}', '["recurse"]'].map(
      (text) => [text, core.levelLink(parse(text))],
    ),
  };
}

/**
 * Graph views over the small worlds of `packages/core/test/stubs.test.ts`, where the plan has work to do:
 * a file shown in part (a rest ghost), more ghosts than fit (the overflow ghosts), equal counts (ties),
 * stored edges that leave the view, groups, and an outside end that holds the inside one. Each entry carries
 * its index and its explainer, and for every view what `stubRuns` gives.
 */
async function stubWorlds(): Promise<unknown[]> {
  const helpers = await import(join(repo, "packages/core/test/helpers.ts"));
  const { makeWorld, emptyExplainer, graphView, group, edge } = helpers;
  const pad = (n: number) => String(n).padStart(2, "0");
  const twelve = Array.from({ length: 12 }, (_, i) => i);
  const RUN = "sym:hub.ts#Hub.run";
  const MAIN = "sym:app.ts#main";
  const crowded = makeWorld({
    files: [
      { path: "hub.ts", lines: 300 },
      { path: "app.ts", lines: 40 },
      ...twelve.map((i) => ({ path: `f${pad(i)}.ts`, lines: 10 })),
    ],
    symbols: [
      { id: "hub.ts#Hub", kind: "class", start: 1, end: 290 },
      { id: "hub.ts#Hub.run", start: 5, end: 20 },
      ...Array.from({ length: 10 }, (_, i) => ({ id: `hub.ts#Hub.m${i}`, start: 21 + i * 20, end: 40 + i * 20 })),
      { id: "app.ts#main", kind: "function", start: 1, end: 30 },
      ...twelve.map((i) => ({ id: `f${pad(i)}.ts#fn${pad(i)}`, kind: "function", start: 1, end: 9 })),
    ],
    refs: [
      ...Array.from({ length: 10 }, (_, i) => ({ from: "hub.ts#Hub.run", to: `hub.ts#Hub.m${i}`, line: 6 + i })),
      ...twelve.flatMap((i) =>
        Array.from({ length: i + 1 }, (_, k) => ({ from: "app.ts#main", to: `f${pad(i)}.ts#fn${pad(i)}`, line: 2 + k })),
      ),
      { from: "f00.ts#fn00", to: "hub.ts#Hub.run", line: 3 },
      { from: "f03.ts#fn03", to: "hub.ts#", kind: "import", line: 2 },
      { from: "hub.ts#Hub.m4", to: "hub.ts#Hub.run", line: 101 },
      { from: "hub.ts#Hub.m4", to: "app.ts#main", line: 102, kind: "read" },
    ],
  });
  // every file is called twice, and the references come in no order
  const tied = makeWorld({
    files: [{ path: "app.ts", lines: 40 }, ...twelve.map((i) => ({ path: `lib/g${pad(i)}.ts`, lines: 10 }))],
    symbols: [
      { id: "app.ts#main", kind: "function", start: 1, end: 30 },
      ...twelve.map((i) => ({ id: `lib/g${pad(i)}.ts#g${pad(i)}`, kind: "function", start: 1, end: 9 })),
    ],
    refs: [7, 2, 11, 0, 5, 9, 3, 1, 10, 6, 4, 8, 3, 8, 0, 11, 6, 1, 9, 4, 2, 7, 10, 5].map((i, n) =>
      n % 5 === 0
        ? { from: `lib/g${pad(i)}.ts#g${pad(i)}`, to: "app.ts#main", line: 2 }
        : { from: "app.ts#main", to: `lib/g${pad(i)}.ts#g${pad(i)}`, line: 2 + n },
    ),
  });
  const twin = makeWorld({
    files: [
      { path: "a/index.ts", lines: 30 },
      { path: "b/index.ts", lines: 30 },
      { path: "c/main.ts", lines: 30 },
    ],
    symbols: [
      { id: "a/index.ts#shown", kind: "function", start: 1, end: 5 },
      { id: "a/index.ts#hidden", kind: "function", start: 6, end: 9 },
      { id: "b/index.ts#shown", kind: "function", start: 1, end: 5 },
      { id: "b/index.ts#hidden", kind: "function", start: 6, end: 9 },
      { id: "c/main.ts#main", kind: "function", start: 1, end: 9 },
    ],
    refs: [
      { from: "a/index.ts#shown", to: "a/index.ts#hidden", line: 2 },
      { from: "b/index.ts#shown", to: "b/index.ts#hidden", line: 2 },
      { from: "c/main.ts#main", to: "c/main.ts#main", line: 2 },
      { from: "c/main.ts#main", to: "a/index.ts#shown", line: 3 },
      { from: "b/index.ts#hidden", to: "a/index.ts#shown", line: 7 },
    ],
  });
  const own = makeWorld({
    files: [
      { path: "pkg/a.ts", lines: 20 },
      { path: "pkg/b.ts", lines: 20 },
    ],
    symbols: [
      { id: "pkg/a.ts#f", kind: "function", start: 1, end: 5 },
      { id: "pkg/b.ts#g", kind: "function", start: 1, end: 5 },
    ],
  });
  const grouped = makeWorld({
    files: [
      { path: "src/runner.ts", lines: 50 },
      { path: "src/queue.ts", lines: 50 },
      { path: "src/worker.ts", lines: 50 },
      { path: "src/other.ts", lines: 50 },
    ],
    symbols: [
      { id: "src/runner.ts#Runner", kind: "class", start: 1, end: 40 },
      { id: "src/runner.ts#Runner.go", start: 5, end: 20 },
      { id: "src/queue.ts#Queue", kind: "class", start: 1, end: 40 },
      { id: "src/worker.ts#Worker", kind: "class", start: 1, end: 40 },
      { id: "src/worker.ts#Worker.run", start: 5, end: 20 },
      { id: "src/other.ts#Other", kind: "class", start: 1, end: 40 },
    ],
    refs: [
      { from: "src/worker.ts#Worker.run", to: "src/runner.ts#Runner.go", line: 6 },
      { from: "src/other.ts#Other", to: "src/queue.ts#Queue", line: 3 },
    ],
  });
  const view = (n: number, include: string[], over: Record<string, unknown> = {}) =>
    graphView(`view:v${n}`, include, over);
  const worlds: [string, any, Record<string, unknown>, any[]][] = [
    [
      "a file shown in part, and more ghosts than fit",
      crowded,
      {
        nodes: [group("grp:last", ["file:f10.ts", "file:f11.ts"]), group("grp:hub", ["file:hub.ts"])],
        edges: [
          edge("edge:wires", MAIN, "file:f00.ts", [], { kind: "emits" }),
          edge("edge:to-group", RUN, "grp:last", [], { kind: "writes" }),
          edge("edge:from-method", "sym:hub.ts#Hub.m7", MAIN, [], { kind: "custom" }),
        ],
      },
      [
        view(1, [RUN, MAIN]),
        view(2, [RUN, "sym:hub.ts#Hub.m0", MAIN], { edgeKinds: ["calls", "imports", "reads"] }),
        view(3, [RUN, "sym:f03.ts#fn03"], { edgeKinds: ["calls", "imports"] }),
        view(4, [RUN, MAIN], {
          stubs: { max: 3 },
          hidden: ["sym:hub.ts#Hub.m3", "ghost:file:f11.ts", "stub:out:sym:app.ts#main->ghost:file:f10.ts"],
        }),
        view(5, ["file:hub.ts", MAIN], { stubs: { mode: "all" } }),
        view(6, ["grp:last", RUN], { stubs: { max: 1 } }),
        view(7, ["grp:hub", "file:f00.ts"]),
        view(8, [MAIN]),
      ],
    ],
    [
      "ghosts with the same count",
      tied,
      {},
      [view(1, ["sym:app.ts#main"]), view(2, ["sym:app.ts#main"], { stubs: { max: 5 } }), view(3, ["file:app.ts", "file:lib/g03.ts"])],
    ],
    [
      "two files with the same name, each shown in part",
      twin,
      {},
      [view(1, ["sym:a/index.ts#shown", "sym:b/index.ts#shown"]), view(2, ["sym:a/index.ts#shown"])],
    ],
    [
      "an outside end that holds the inside one",
      own,
      {
        nodes: [group("grp:g", ["file:pkg/a.ts"])],
        edges: [
          edge("edge:own-file", "sym:pkg/a.ts#f", "file:pkg/a.ts"),
          edge("edge:own-dir", "sym:pkg/a.ts#f", "dir:pkg"),
          edge("edge:sibling", "sym:pkg/a.ts#f", "file:pkg/b.ts"),
          edge("edge:x", "file:pkg/a.ts", "grp:g"),
        ],
      },
      [view(1, ["sym:pkg/a.ts#f"]), view(2, ["file:pkg/a.ts"]), view(3, ["sym:pkg/a.ts#f"], { stubs: { mode: "all" } })],
    ],
    [
      "stored edges that end on a group",
      grouped,
      {
        nodes: [
          group("grp:app-core", ["file:src/runner.ts", "file:src/queue.ts"]),
          group("grp:outer", ["grp:app-core", "file:src/other.ts"]),
        ],
        edges: [
          edge("edge:x", "sym:src/worker.ts#Worker.run", "grp:app-core"),
          edge("edge:y", "grp:outer", "file:src/worker.ts", [], { kind: "reads" }),
        ],
      },
      [
        view(1, ["file:src/worker.ts", "file:src/other.ts"]),
        view(2, ["file:src/worker.ts"]),
        view(3, ["sym:src/worker.ts#Worker.run", "sym:src/runner.ts#Runner"]),
        view(4, ["grp:app-core"]),
      ],
    ],
  ];
  return worlds.map(([name, world, parts, views]) => {
    const explainer = emptyExplainer({ ...parts, views });
    const m = new core.ExplainerModel(explainer, world.model);
    return { name, index: world.index, explainer, stubs: views.map((v) => stubRuns(v, m)) };
  });
}

/**
 * The explainers of `packages/core/test/architecture.test.ts` ("zoom levels", "opening a box in place") as
 * `applyPatch` stores them over the job runner world of the test helpers: its `PATCH`, and the same with a
 * file that opens the system view (a cycle). The Rust tests of levels.rs read them until apply.rs is ported.
 */
async function appliedLevels(): Promise<unknown[]> {
  const helpers = await import(join(repo, "packages/core/test/helpers.ts"));
  const w = helpers.jobrunner();
  const F = {
    runner: "file:src/runner.ts",
    queue: "file:src/queue.ts",
    worker: "file:src/worker.ts",
    metrics: "file:src/metrics.ts",
  };
  const QUEUE_SITE = { file: "src/queue.ts", symbol: "Queue.requeue", role: "usage" };
  const WORKER_SITE = { file: "src/worker.ts", symbol: "Worker.run", role: "usage" };
  const PATCH = {
    nodes: [
      {
        id: "grp:app",
        label: "Job runner",
        role: "service",
        tech: "TypeScript",
        opens: "view:inside",
        members: [F.runner, F.queue, F.worker, F.metrics],
        summary: "Runs background jobs.",
      },
      {
        id: "grp:db",
        label: "Jobs database",
        role: "database",
        tech: "PostgreSQL",
        summary: "Keeps the jobs.",
        anchors: [QUEUE_SITE, WORKER_SITE],
      },
    ],
    edges: [
      { id: "edge:queue-db", from: F.queue, to: "grp:db", kind: "custom", label: "stores jobs", anchors: [QUEUE_SITE] },
      { id: "edge:worker-db", from: F.worker, to: "grp:db", kind: "custom", label: "reads jobs", anchors: [WORKER_SITE] },
    ],
    views: [
      { id: "view:system", type: "graph", title: "The job runner and its database", include: ["grp:app", "grp:db"] },
      {
        id: "view:inside",
        type: "graph",
        title: "Inside the job runner",
        include: [F.runner, F.queue, F.worker, F.metrics, "grp:db"],
      },
    ],
  };
  const applied = (patch: unknown) => {
    const r = core.applyPatch(helpers.emptyExplainer(), patch, w.index, w.getText, { actor: "llm" });
    const errors = r.issues.filter((i: any) => i.severity === "error");
    if (errors.length > 0) throw new Error(JSON.stringify(errors));
    return r.explainer;
  };
  return [
    { name: "PATCH", explainer: applied(PATCH) },
    {
      name: "PATCH, and a file that opens the system view",
      explainer: applied({ ...PATCH, nodes: [...PATCH.nodes, { id: F.runner, opens: "view:system" }] }),
    },
  ];
}

write("model.cases.json", {
  loose: [looseCases()],
  index: [SMALL_INDEX],
  wheres: SMALL_WHERES,
  models: oddModels(),
  viewsExplainer: [ODD_VIEWS_EXPLAINER],
  views: oddViews(),
  stubWorlds: await stubWorlds(),
  applied: await appliedLevels(),
});

/** The committed explainers, by the name of the golden index each one is built over. */
const EXPLAINERS: [string, string, number][] = [
  ["ts-jobrunner", "fixtures/ts-jobrunner/.explainer/jobrunner.explainer.json", 400],
  ["py-jobrunner", "fixtures/py-jobrunner/.explainer/jobrunner.explainer.json", 400],
  ["go-jobrunner", "fixtures/go-jobrunner/.explainer/jobrunner.explainer.json", 400],
  ["xpl", ".explainer/xpl.explainer.json", 150],
];

for (const [name, path, samples] of EXPLAINERS) {
  let indexText: string;
  try {
    indexText = readFileSync(join(out, `${name}.index.json`), "utf8");
  } catch {
    continue; // xpl's own index is only there after a full `regenerate.sh`
  }
  const text = readFileSync(join(repo, path), "utf8");
  write(`${name}.model.json`, {
    // the file the answers are about, and its hash: the Rust tests read the explainer from the repository
    explainer: [path, core.hashText(text)],
    ...modelAnswers(JSON.parse(text), JSON.parse(indexText), samples),
  });
}

// ─── feedback.cases.json: feedback.ts ───────────────────────────────────────────────────────────
//
// Every entry is `[...arguments, { ok: result } | { error: message }]`. The arguments are JSON, so no case
// has `undefined` or `NaN` in it; a missing field is a key that is not there.

function feedbackCases(): Record<string, unknown[]> {
  const tried = (make: () => unknown) => {
    try {
      return { ok: orNull(make()) };
    } catch (error) {
      return { error: (error as Error).message };
    }
  };
  const at = "2026-10-05T12:00:00.000Z";
  const context = { explainerHash: "guide-1", sourceHash: "source-1" };
  const range = { file: "src/a.ts", fromLine: 1, toLine: 5, side: "head" };
  const outcome = { status: "pending", revision: 0, reason: "Awaiting an explicit pass.", at };
  const base = { id: "question-1", elementId: "file:src/a.ts", kind: "explain", note: "What changed?", at, context, outcome };
  const without = (value: Record<string, unknown>, ...keys: string[]) =>
    Object.fromEntries(Object.entries(value).filter(([key]) => !keys.includes(key)));
  const sources = [
    { file: "src/a.ts", side: "head", text: "new();\nmore();\n", hash: core.hashText("new();\nmore();\n") },
    { file: "src/a.ts", side: "base", text: "old();\n", hash: core.hashText("old();\n") },
    { file: "src/unused.ts", side: "head", text: "x\r\ny", hash: core.hashText("x\r\ny") },
  ];
  const output = {
    text: "The call changed.",
    references: [
      { file: "src/a.ts", side: "base", fromLine: 1, toLine: 1, quote: "old();" },
      { file: "src/a.ts", side: "head", fromLine: 1, toLine: 2, quote: "new();\nmore();" },
    ],
  };
  const answer = core.validateFeedbackAnswer(output, base, sources, "job-1", at);
  const long = (n: number) => "x".repeat(n);

  const TIMES = [
    at,
    "2026-10-05T12:00:00Z",
    "2026-10-05T12:00:00+02:00",
    "2026-10-05T12:00:00.5-11:30",
    ...["00", "01", "12", "13", "99"].map((m) => `2024-${m}-01T00:00:00Z`),
    ...["00", "01", "28", "29", "30", "31", "32", "99"].map((d) => `2023-02-${d}T00:00:00Z`),
    ...["30", "31", "32"].map((d) => `2023-04-${d}T00:00:00Z`),
    ...["00", "23", "24", "25", "99"].map((h) => `2024-01-01T${h}:00:00Z`),
    ...["24:00:01", "24:01:00", "24:00:00.000", "24:00:00.001", "24:00:00.0", "24:00:00.0001", "24:00:00.0000000000", "24:00:00.0000000001", "24:00:00.1"].map((t) => `2024-01-01T${t}Z`),
    "2024-01-01T24:00:00+01:00",
    "2024-01-01T24:00:00.001-05:30",
    ...["59", "60", "99"].flatMap((n) => [`2024-01-01T00:${n}:00Z`, `2024-01-01T00:00:${n}Z`]),
    ...[".0", ".123456789", ".1234567890123456789", ".12345678901234567890"].map((f) => `2024-01-01T00:00:00${f}Z`),
    ...["+00:00", "-00:00", "+23:59", "+24:00", "-24:00", "+12:60", "+99:99", "-23:59"].map((z) => `2024-01-01T00:00:00${z}`),
    "0000-01-01T00:00:00Z",
    "9999-12-31T24:00:00-23:59",
    "2026-10-05 12:00:00Z",
    "2026-10-05t12:00:00z",
    "2026-10-05T12:00Z",
    "2026-10-05T12:00:00",
    "2026-10-05T12:00:00.Z",
    "2026-10-05T12:00:00+0200",
    "2026-10-05T12:00:00+02",
    " 2026-10-05T12:00:00Z",
    "2026-10-05T12:00:00Z\n",
    "２０２６-10-05T12:00:00Z",
    "26-10-05T12:00:00Z",
    "+002026-10-05T12:00:00Z",
    "2026-10-05",
    "yesterday",
    "",
    " ",
  ];

  const REQUESTS: unknown[] = [
    base,
    { ...base, range },
    { extra: 1, outcome: { ...outcome, extra: 2 }, context: { ...context, extra: 3 }, range: { ...range, extra: 4 }, explainer: "guide", label: "A box", view: "view:overview", note: " kept as it is ", sourceWarning: "The page was stale.", at, kind: "correct", elementId: "grp:a", id: "q" },
    { ...base, kind: "expand", outcome: without(outcome, "revision") },
    { ...base, context: null, outcome: { ...outcome, status: "outdated" } },
    { ...base, context: null },
    null,
    5,
    "request",
    [],
    [base],
    ...[5, "", " ", "generate", "Correct", "correct ", long(21), null].map((kind) => ({ ...base, kind })),
    without(base, "kind"),
    ...[null, [], "pending", 5].map((given) => ({ ...base, outcome: given })),
    without(base, "outcome"),
    ...[null, "1", -1, 1.5, 2 ** 53, 2 ** 53 - 1, 3, 1e3, true, []].map((revision) => ({ ...base, outcome: { ...outcome, revision } })),
    ...["approved", "", 5, "Pending", long(21)].map((status) => ({ ...base, outcome: { ...outcome, status } })),
    { ...base, outcome: without(outcome, "status") },
    ...["", " \n\t", long(5000), long(5001), "😀".repeat(2500), "😀".repeat(2501), 5, null, " ﻿ "].map((reason) => ({ ...base, outcome: { ...outcome, reason } })),
    { ...base, outcome: without(outcome, "reason") },
    { ...base, outcome: { ...outcome, at: "2026-13-05T12:00:00Z" } },
    { ...base, outcome: without(outcome, "at") },
    without(base, "context"),
    ...[[], "guide-1", 5, {}, { explainerHash: "a" }, { sourceHash: "b" }, { explainerHash: long(201), sourceHash: "b" }, { explainerHash: "a", sourceHash: " " }, { explainerHash: 5, sourceHash: "b" }].map((given) => ({ ...base, context: given })),
    ...[null, [], "src/a.ts:1-5", 5].map((given) => ({ ...base, range: given })),
    ...["", "/abs.ts", "a\\b.ts", "a\u0000b", "../outside.ts", "a/./b.ts", "a//b.ts", "a/", ".", "a/..", "..a/b..", long(2000), long(2001), 5, null].map((file) => ({ ...base, range: { ...range, file } })),
    { ...base, range: without(range, "file") },
    ...[0, -1, 1.5, "1", null, 6, 5, true].map((fromLine) => ({ ...base, range: { ...range, fromLine } })),
    ...[0, 2.5, "5", null, 1, 9007199254740992].map((toLine) => ({ ...base, range: { ...range, toLine } })),
    { ...base, range: without(range, "fromLine") },
    { ...base, range: without(range, "toLine") },
    ...["HEAD", "", 5, null, "both"].map((side) => ({ ...base, range: { ...range, side } })),
    { ...base, range: { ...range, side: "base" } },
    { ...base, range: without(range, "side") },
    ...["note", "view", "label", "explainer", "sourceWarning"].flatMap((field) => [
      { ...base, [field]: null },
      { ...base, [field]: 5 },
      { ...base, [field]: "" },
      { ...base, [field]: " " },
    ]),
    { ...base, note: long(5000), sourceWarning: long(5000), view: long(200), label: long(500), explainer: long(200) },
    { ...base, note: long(5001) },
    { ...base, sourceWarning: long(5001) },
    { ...base, view: long(201) },
    { ...base, label: long(501) },
    { ...base, explainer: long(201) },
    without(base, "id"),
    ...["", " ", 5, null, long(200), long(201)].map((id) => ({ ...base, id })),
    without(base, "elementId"),
    ...["", long(500), long(501), 7].map((elementId) => ({ ...base, elementId })),
    without(base, "at"),
    { ...base, at: 5 },
    { ...base, at: long(41) },
    { ...base, at: `2026-10-05T12:00:00.${"0".repeat(20)}Z` },
    { ...base, at: `2026-10-05T12:00:00.${"0".repeat(21)}Z` },
    // answers
    { ...base, answers: [] },
    { ...base, answers: [answer] },
    { ...base, answers: [answer, { ...answer, id: "job-2", extra: true }] },
    { ...base, answers: [answer, answer] },
    { ...base, answers: null },
    { ...base, answers: "none" },
    { ...base, answers: {} },
    { ...base, answers: [null] },
    { ...base, answers: ["job-1"] },
    { ...base, answers: [without(answer, "context")] },
    { ...base, answers: [{ ...answer, context: null }] },
    { ...base, answers: [{ ...answer, context: { explainerHash: "guide-1" } }] },
    { ...base, answers: [{ ...answer, context: { ...context, sourceHash: "other" } }] },
    { ...base, answers: [{ ...answer, requestId: "question-2" }] },
    { ...base, answers: [without(answer, "requestId")] },
    { ...base, answers: [{ ...answer, requestId: 5 }] },
    { ...base, answers: [{ ...answer, sources: [{ ...sources[0], text: "forged();" }, sources[1]] }] },
    { ...base, answers: [without(answer, "sources")] },
    { ...base, answers: [{ ...answer, sources: [sources[1]] }] },
    { ...base, answers: [{ ...answer, sources }] },
    { ...base, answers: [{ ...answer, id: "" }] },
    { ...base, answers: [{ ...answer, at: "today" }] },
    { ...base, answers: [{ ...answer, text: " " }] },
    { ...base, answers: [{ ...answer, references: [] }] },
    { ...base, answers: [without(answer, "references")] },
    { ...base, answers: [{ ...answer, references: [{ ...output.references[0], quote: "new();" }] }] },
    { ...base, context: null, outcome: { ...outcome, status: "outdated" }, answers: [] },
    { ...base, context: null, outcome: { ...outcome, status: "outdated" }, answers: [answer] },
    // more than one thing wrong: the first check that fails names the error
    { ...base, kind: "generate", id: "" },
    { ...base, id: "", outcome: { ...outcome, reason: "" } },
    { ...base, id: "", note: "" },
    { ...base, at: "today", answers: "none" },
    { ...base, range: { ...range, file: "/abs", fromLine: 0, side: "x" } },
    { ...base, range: { ...range, fromLine: 0, side: "x" } },
    { ...base, context: 5, range: null },
    { ...base, elementId: "", at: "today" },
    { ...base, outcome: { ...outcome, reason: "", at: "today" } },
    { ...base, outcome: { ...outcome, status: "approved", revision: -1 } },
  ];

  const FILES: unknown[] = [
    { schema: core.FEEDBACK_SCHEMA, requests: [] },
    { schema: core.FEEDBACK_SCHEMA, requests: [base, { ...base, id: "question-2", range }], extra: true },
    { schema: "code-explainer/feedback@2", requests: [] },
    { requests: [] },
    { schema: core.FEEDBACK_SCHEMA },
    { schema: core.FEEDBACK_SCHEMA, requests: {} },
    { schema: core.FEEDBACK_SCHEMA, requests: "none" },
    null,
    [],
    "file",
    { schema: core.FEEDBACK_SCHEMA, requests: [{ ...base, kind: "generate" }] },
    { schema: core.FEEDBACK_SCHEMA, requests: [base, { ...base, id: "second", outcome: { ...outcome, reason: "" } }] },
    { schema: core.FEEDBACK_SCHEMA, requests: [base, base, without(base, "id")] },
    { schema: core.FEEDBACK_SCHEMA, requests: [{ ...base, id: 5, kind: 5 }] },
    { schema: core.FEEDBACK_SCHEMA, requests: [{ ...base, id: "", kind: 5 }] },
    { schema: core.FEEDBACK_SCHEMA, requests: [null] },
    { schema: core.FEEDBACK_SCHEMA, requests: [base, "request"] },
    { schema: core.FEEDBACK_SCHEMA, requests: [[base]] },
    { schema: core.FEEDBACK_SCHEMA, requests: [{ id: "only-an-id" }] },
  ];

  const SOURCES: unknown[] = [
    sources,
    [],
    [{ ...sources[0], extra: 1, fromLine: 0, toLine: -1 }],
    null,
    {},
    "sources",
    [null],
    ["src/a.ts"],
    [{ ...sources[0], file: "../a.ts" }],
    [{ ...sources[0], file: "" }],
    [without(sources[0]!, "file")],
    [{ ...sources[0], side: "both" }],
    [without(sources[0]!, "side")],
    [{ ...sources[0], text: 5 }],
    [without(sources[0]!, "text")],
    [{ ...sources[0], text: "forged();" }],
    [{ ...sources[0], hash: "" }],
    [without(sources[0]!, "hash")],
    [{ ...sources[0], hash: 5 }],
    [sources[0], sources[0]],
    [sources[0], { ...sources[1], side: "head" }],
    [sources[0], { ...sources[0], side: "base" }],
    [{ file: "empty.ts", side: "head", text: "", hash: core.hashText("") }],
    [{ ...sources[0], file: "/abs", text: 5 }],
  ];

  const ref = output.references;
  const ANSWERS: unknown[][] = [
    [output, "question-1", context, sources, "job-1", at],
    [output, "question-1", null, sources, "job-1", at],
    [{ ...output, references: [ref[1]] }, "another request", { explainerHash: "e", sourceHash: "s" }, sources, "job-2", "2026-10-05T12:00:00+02:00"],
    [null, "question-1", context, sources, "job-1", at],
    [[output], "question-1", context, sources, "job-1", at],
    [{ ...output, patch: {} }, "question-1", context, sources, "job-1", at],
    [{ references: output.references }, "question-1", context, sources, "job-1", at],
    [{ text: "", references: output.references }, "question-1", context, sources, "job-1", at],
    [{ text: 5, references: output.references }, "question-1", context, sources, "job-1", at],
    [{ text: "No references." }, "question-1", context, sources, "job-1", at],
    [{ ...output, references: [] }, "question-1", context, sources, "job-1", at],
    [{ ...output, references: "src/a.ts" }, "question-1", context, sources, "job-1", at],
    [{ ...output, references: Array.from({ length: 100 }, () => ref[0]) }, "question-1", context, sources, "job-1", at],
    [{ ...output, references: Array.from({ length: 101 }, () => ref[0]) }, "question-1", context, sources, "job-1", at],
    [{ ...output, references: [null] }, "question-1", context, sources, "job-1", at],
    [{ ...output, references: [{ ...ref[0], quote: "new();" }] }, "question-1", context, sources, "job-1", at],
    [{ ...output, references: [{ ...ref[0], toLine: 3 }] }, "question-1", context, sources, "job-1", at],
    [{ ...output, references: [{ ...ref[1], toLine: 3, quote: "new();\nmore();\n" }] }, "question-1", context, sources, "job-1", at],
    [{ ...output, references: [{ ...ref[1], toLine: 4 }] }, "question-1", context, sources, "job-1", at],
    [{ ...output, references: [{ ...ref[1], fromLine: 2, quote: "more();" }] }, "question-1", context, sources, "job-1", at],
    [{ ...output, references: [{ ...ref[1], fromLine: 3, toLine: 3, quote: " " }] }, "question-1", context, sources, "job-1", at],
    [{ ...output, references: [{ file: "src/unused.ts", side: "head", fromLine: 1, toLine: 2, quote: "x\ny" }] }, "question-1", context, sources, "job-1", at],
    [{ ...output, references: [{ file: "src/unused.ts", side: "head", fromLine: 1, toLine: 2, quote: "x\r\ny" }] }, "question-1", context, sources, "job-1", at],
    [{ ...output, references: [{ ...ref[0], file: "src/missing.ts" }] }, "question-1", context, sources, "job-1", at],
    [{ ...output, references: [{ ...ref[0], file: "../a.ts" }] }, "question-1", context, sources, "job-1", at],
    [{ ...output, references: [{ ...ref[0], side: "tail" }] }, "question-1", context, sources, "job-1", at],
    [{ ...output, references: [{ ...ref[0], fromLine: 0 }] }, "question-1", context, sources, "job-1", at],
    [{ ...output, references: [without(ref[0]!, "quote")] }, "question-1", context, sources, "job-1", at],
    [{ ...output, references: [{ ...ref[0], quote: 5 }] }, "question-1", context, sources, "job-1", at],
    [{ ...output, references: [ref[0], ref[0]] }, "question-1", context, sources, "job-1", at],
    [output, "question-1", context, [sources[1]], "job-1", at],
    [output, "question-1", context, [], "job-1", at],
    [output, "question-1", context, [{ ...sources[0], text: "forged();" }, sources[1]], "job-1", at],
    [output, "question-1", context, [...sources, sources[0]], "job-1", at],
    [output, "question-1", context, sources, "", at],
    [output, "question-1", context, sources, long(201), at],
    [output, "question-1", context, sources, "job-1", "today"],
    [{ ...output, text: " " }, "question-1", context, sources, "", "today"],
  ];

  // typed requests, as `parseFeedbackRequest` returns them
  const parsed = (value: unknown) => core.parseFeedbackRequest(value);
  const first = parsed(base);
  const answered = parsed({ ...base, answers: [answer] });
  const second = parsed({ ...base, answers: [{ ...answer, id: "job-2" }] });
  const newer = parsed({ ...base, outcome: { ...outcome, revision: 1, status: "unresolved", reason: "Needs a guide revision." } });
  const newest = parsed({ ...base, outcome: { ...outcome, revision: 2, status: "addressed", reason: "Done." } });
  const sameRevision = parsed({ ...base, outcome: { ...outcome, reason: "Another reason, the same revision." } });
  const other = parsed({ ...base, id: "question-2" });
  const third = parsed({ ...base, id: "question-3", note: "What changed?  ", range });
  const MERGES: unknown[][] = [
    [],
    [first],
    [first, other, third],
    [third, first, other, first],
    [newer, answered, answered, first],
    [first, newer, newest, newer],
    [newest, first],
    [first, sameRevision],
    [sameRevision, first],
    [answered, second, newer],
    [second, answered],
    [first, parsed({ ...base, answers: [] })],
    [parsed({ ...base, answers: [] })],
    [first, parsed({ ...base, note: "Another question" })],
    [first, parsed({ ...base, range })],
    [first, parsed({ ...base, at: "2026-10-05T12:00:00Z" })],
    [first, parsed({ ...base, label: "A label" })],
    [answered, parsed({ ...base, answers: [{ ...answer, text: "Changed answer" }] })],
    [answered, parsed({ ...base, id: "question-2", answers: [{ ...answer, requestId: "question-2" }] })],
    [other, answered, parsed({ ...base, id: "question-2", answers: [{ ...answer, requestId: "question-2" }] })],
  ];

  const pending = [first, other, third, parsed({ ...base, id: "question-4", outcome: { ...outcome, status: "addressed" } })];
  const ASKED: unknown[] = [
    first,
    other,
    third,
    parsed({ ...base, id: "new" }),
    parsed({ ...base, id: "new", note: "  What changed? \n" }),
    parsed({ ...base, id: "new", note: "What changed" }),
    parsed({ ...without(base, "note"), id: "new" }),
    parsed({ ...base, id: "new", range }),
    parsed({ ...base, id: "new", range: { ...range, toLine: 6 } }),
    parsed({ ...base, id: "new", kind: "correct" }),
    parsed({ ...base, id: "new", elementId: "file:src/b.ts" }),
    parsed({ ...base, id: "new", explainer: "guide" }),
    parsed({ ...base, id: "new", context: { ...context, sourceHash: "later" } }),
    parsed({ ...base, id: "new", context: null, outcome: { ...outcome, status: "outdated" } }),
    parsed({ ...base, id: "new", view: "view:x", label: "L", at: "2027-01-01T00:00:00Z" }),
    parsed({ ...base, id: "question-4" }),
  ];

  const stale = parsed({ ...base, sourceWarning: "The index is older than the code." });
  const legacy = parsed({ ...base, context: null, outcome: { ...outcome, status: "outdated" } });
  const identities = [context, { ...context, sourceHash: "later" }, { ...context, explainerHash: "later" }];
  return {
    times: TIMES.map((text) => [text, tried(() => core.parseFeedbackRequest({ ...base, at: text }).at)]),
    requests: REQUESTS.map((value) => [value, tried(() => core.parseFeedbackRequest(value))]),
    files: FILES.map((value) => [value, tried(() => core.parseFeedbackFile(value))]),
    sources: SOURCES.map((value) => [value, tried(() => core.parseAnswerSources(value))]),
    answers: ANSWERS.map((args) => [
      ...args,
      tried(() => core.validateFeedbackAnswer(args[0], { id: args[1], context: args[2] }, args[3], args[4], args[5])),
    ]),
    merges: MERGES.map((requests) => [requests, tried(() => core.mergeFeedbackRequests(requests))]),
    sameContent: [first, sameRevision, answered, newer, other, third, stale, legacy].flatMap((a, i, all) =>
      all.slice(i).map((b) => [a, b, core.sameFeedbackContent(a, b)]),
    ),
    duplicates: ASKED.map((request) => [pending, request, orNull(core.duplicateRequest(pending, request)?.id)]),
    contextReasons: [first, stale, legacy].flatMap((request) =>
      identities.map((current) => [request, current, orNull(core.feedbackContextReason(request, current))]),
    ),
    sameContext: [null, ...identities].flatMap((a, _, all) => all.map((b) => [a, b, core.sameFeedbackContext(a, b)])),
    constants: [[core.FEEDBACK_SCHEMA, core.FEEDBACK_NOT_RECORDED]],
  };
}

write("feedback.cases.json", feedbackCases());

// ─── Added with anchors.rs, change.rs, implementations.rs, review.rs and query.rs ───────────────
//
// `regexp.cases.json` holds what V8 says about regular expressions through `query`: the message for a
// pattern it rejects, the hits for one it accepts. `source.cases.json` holds the answers that need no real
// index. `<name>.source.json` holds what the five modules answer about `<name>.index.json` and the files it
// was built from.

/** A generator of numbers below one that gives the same numbers on every run. */
function mulberry(seed: number): () => number {
  let a = seed >>> 0;
  return () => {
    a = (a + 0x6d2b79f5) >>> 0;
    let t = a;
    t = Math.imul(t ^ (t >>> 15), t | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

const RX_LINES = [
  "",
  "a",
  "abc",
  "ABC",
  "aBc abc ABC",
  "foo bar baz",
  "foo.bar(baz)",
  "const x = 42;",
  "  indented(line) { return a+b; }",
  "function dispatch(job: Job): Promise<void> {",
  'import { Runner } from "./runner.js";',
  "a1b22c333",
  "___",
  "x_y-z",
  "aaa",
  "aab",
  "abab",
  "abcabc",
  "aa bb aa",
  "ab12ab",
  "1 22 333 4444",
  "tab\there",
  "carriage\rreturn",
  "line\u2028sep",
  "para\u2029sep",
  "héllo wörld",
  "ÉCOLE école",
  "straße STRASSE",
  "σοφός ΣΟΦΟΣ ς",
  "İstanbul ıi I",
  "K \u212A k",
  "ſ s S",
  "ǅ ǆ Ǆ",
  "日本語のテキスト",
  "a😀b",
  "😀😀",
  "x😀",
  "😁 smile",
  "a.b*c+d?e",
  "[x] {y} (z) |w| ^v$",
  "\\back\\slash",
  "/slash/",
  "end$",
  "^start",
  "{1,2}",
  "a{2}",
  "]",
  "\u00a0nbsp",
  "\ufeffbom",
  "x\vy\fz",
  "\u0000nul",
  "0123456789",
  "ÿ Ÿ",
  "µ Μ μ",
  "ﬁ FI fi",
  "ẞ ß",
  "word boundary-test: é_a",
  "aA",
  "Aa",
  "xyzzy",
  "the quick brown fox",
  "The Quick Brown Fox",
  "a\u0301 e\u0301",
  "\u{1F600}\u{1F601}a",
  "k8s",
  "A\tB",
  "\x1b[0m",
  "\b\x07",
  "@#%&=~`'\";:,<>!",
];

/** Patterns written by hand: what V8 rejects, the Annex B leniencies, and what people search for. */
const RX_PATTERNS = [
  // rejected, one for each message
  "(",
  ")",
  "a)",
  "(?",
  "(?x)",
  "(?i:a)",
  "(?#c)",
  "(?>a)",
  "(?P<n>a)",
  "*",
  "a**",
  "a*+",
  "+a",
  "?",
  "{1}",
  "{1,}",
  "{1,2}",
  "^*",
  "$+",
  "\\b+",
  "\\B*",
  "a|*",
  "(*)",
  "a++",
  "a?+",
  "a{2}+",
  "a{2,1}",
  "a{2,1",
  "[",
  "[a",
  "[b-a]",
  "[\\d-\\w",
  "\\",
  "a\\",
  "[\\",
  "(?<",
  "(?<a",
  "(?<1>a)",
  "(?<a-b>x)",
  "(?<>x)",
  "(?<a>x)\\k<",
  "(?<a>)\\k<a",
  "(?<a>x)(?<a>y)",
  "(?<a>x)|(?<a>y)",
  "(?<a>x)\\k",
  "(?<a>x)\\k<b>",
  "(?<=a)*",
  "(?<=a)+b",
  "(?<!a)?",
  "(?<n>a)[\\k]",
  "(?<a>",
  "(?:",
  "(?=",
  "(?<=",
  "((a)",
  "a(b",
  "x{1}{2}",
  "x*{2}",
  "(?<a>x)\\k<a",
  "/(/",
  "a\nb(",
  // accepted: Annex B
  "a{",
  "a{1",
  "a{1,",
  "a{,2}",
  "a{ 1}",
  "a{1,2",
  "{",
  "}",
  "]",
  "x{y}",
  "[\\w-a]",
  "[a-\\w]",
  "[\\d-\\d]",
  "[a-\\d-z]",
  "\\k<a>",
  "\\k",
  "(?=a)*",
  "(?=a)+b",
  "(?!a){2}",
  "(?=a)?a",
  "(?:)*",
  "()+",
  "\\1",
  "\\1(a)",
  "(a)\\2",
  "(a)\\10",
  "\\8",
  "\\9",
  "\\08",
  "\\0",
  "\\00",
  "\\01",
  "\\377",
  "\\400",
  "\\47",
  "\\c",
  "\\ca",
  "\\cJ",
  "\\c1",
  "[\\c1]",
  "[\\c_]",
  "[\\c]",
  "[\\c*]",
  "\\x4",
  "\\x41",
  "\\x",
  "\\u004",
  "\\u0041",
  "\\u",
  "\\u{41}",
  "\\p{L}",
  "\\P{L}",
  "\\e",
  "\\a",
  "\\-",
  "\\_",
  "\\é",
  "\\😀",
  "a{99999999999}",
  "a{0}",
  "a{0,0}b",
  "a{2,}",
  "a{2,3}?",
  "[]",
  "[^]",
  "[]a]",
  "[^]a]",
  "[a-]",
  "[-a]",
  "[a-b-c]",
  "[--a]",
  "[\\b]",
  "[\\B]",
  "[\\-]",
  "[\\]]",
  "[[]",
  "[a\\]b]",
  "[\\x41-\\x43]",
  "[\\u00e0-\\u00ff]",
  "[\\0]",
  "[\\1]",
  "[\\8]",
  "[^\\W\\d]",
  "[\\s\\S]",
  "[^\\s\\S]",
  "[\\D\\d]+",
  "[😀]",
  "[^😀]",
  "[\\ud83d]",
  "\\ud83d\\ude00",
  "\\ud83d",
  "\\ude00",
  "(?<$a_1>x)",
  "(?<é>x)",
  "(?<\\u0061>x)\\k<a>",
  "\\k<n>(?<n>a)",
  "(?<n>\\k<n>a)",
  "(?<n>a)\\k<n>",
  "(a\\1)*",
  "(a)\\1",
  "(a)(b)\\2\\1",
  "(a|b)\\1",
  "(\\w)\\1",
  "(\\w+) \\1",
  "(?:(a)|b)\\1",
  "(a)?\\1b",
  "\\2(a)(b)",
  "(?<=a|bc)d",
  "(?<=a)b",
  "(?<!a)b",
  "(?<=\\d)\\D",
  "(?<=^|\\s)\\w",
  "(?<!\\w)a",
  "(?<=(a))\\1",
  "(?=(a))\\1",
  "(?!(a))\\1b",
  "a(?=b)",
  "a(?!b)",
  "(?=.*\\d)\\w+",
  "^(?!.*foo)",
  // what people search for
  "a",
  "A",
  "abc",
  "foo|bar",
  "^a",
  "a$",
  "^$",
  "^",
  "$",
  ".",
  ".*",
  ".+",
  ".?",
  "a.c",
  "a.*c",
  "a.*?c",
  "a+",
  "a+?",
  "a*",
  "a??",
  "(a|ab)(c|bcd)",
  "ab|a",
  "a|ab",
  "\\d+",
  "\\D+",
  "\\w+",
  "\\W+",
  "\\s+",
  "\\S+",
  "\\bfoo\\b",
  "\\b\\w",
  "\\w\\b",
  "\\B\\w",
  "\\b",
  "\\B",
  "\\bé",
  "é\\b",
  "\\b😀",
  "[abc]+",
  "[^abc]+",
  "[a-z]+",
  "[A-Z]+",
  "[a-zA-Z_][a-zA-Z0-9_]*",
  "[0-9]{2,}",
  "\\(.*\\)",
  "\\{.*?\\}",
  "\\[x\\]",
  "function\\s+\\w+",
  "import .* from",
  "\\.js\"",
  "x = \\d+;",
  "\\t",
  "\\r",
  "\\n",
  "\\v",
  "\\f",
  "\\0nul",
  "\\x00",
  "\\u2028",
  "\\u2029",
  ".sep",
  "e.r",
  "\\s",
  "\\S\\s\\S",
  "é",
  "É",
  "ß",
  "SS",
  "σ",
  "Σ",
  "ς",
  "i",
  "I",
  "İ",
  "ı",
  "k",
  "K",
  "\u212A",
  "s",
  "ſ",
  "ǅ",
  "ǆ",
  "Ǆ",
  "ÿ",
  "Ÿ",
  "µ",
  "μ",
  "Μ",
  "ﬁ",
  "ẞ",
  "[a-z]",
  "[A-Z]",
  "[α-ω]",
  "[Α-Ω]",
  "[à-þ]",
  "[À-Þ]",
  "[^a-z]",
  "[^A-Z ]",
  "[k]",
  "[^k]",
  "[\u212A]",
  "[^\u212A]",
  "[ſ]",
  "[^s ]",
  "[_-a]",
  "[Z-a]",
  "[^Z-a]",
  "[X-c]",
  "\\w",
  "\\W",
  "[\\W]",
  "[^\\W]",
  "[\\w]",
  "[^\\w]",
  "日本",
  "[日-語]",
  "😀",
  "😀+",
  "😀{2}",
  "😀?b",
  ".😀",
  "a.b",
  "a..b",
  "a[^x]b",
  "a[^x][^x]b",
  "^.$",
  "^..$",
  "\\S{2}$",
  "x.$",
  "^\\S+$",
  "[\\ud800-\\udbff]",
  "[\\ud800-\\udbff][\\udc00-\\udfff]",
  "[^\\ud800-\\udfff]+",
  "\\ud83d[\\ude00\\ude01]",
  "e\\u0301",
  "/",
  "\\/",
  "a/b",
  "<void>",
  "#",
  "@#%&=~`'\";:,<>!",
  "-",
  "a-z",
  "\\$",
  "\\^",
  "\\.",
  "\\*",
  "\\+",
  "\\?",
  "\\|",
  "\\\\",
  "\\{1,2\\}",
  "a\\{2\\}",
  "(?:a|b)+",
  "(?:ab)+",
  "(?:ab)*c",
  "(ab)*?c",
  "(a+)+b",
  "(a|b)*c",
  "(?:a{2}){2}",
  "a{1,3}?b",
  "(?:a|b){2,3}",
  "x*",
  "x*y",
  "(x*)y",
  "(?:x|y|z)zy",
  "\\x1b\\[",
  "[\\b\\x07]+",
  "\\cI",
  "[\\cI]",
  "[\\ci]",
  // what the Rust port does not cover (js_regexp.rs lists these)
  "(?<!a+)b",
  "(?<=a*)b",
  "(?<=\\w+ )bar",
  "((?<=a))*",
  "(?:|a)+",
  "(?:|a)+b",
  "(a*)*b",
  "(a?)+",
  "(?:a?)*?b",
  "(?:a|)*",
  "(a*)+$",
  "(?:(a)|b)*\\1",
  "(?:(a)|(b))+\\1\\2",
  "(?<=\\1(a))b",
  "(?<=(a)\\1)b",
];

/** A pattern made from a grammar that stays inside what the Rust port promises (see js_regexp.rs). */
function madePattern(random: () => number, allowBackref: boolean): string {
  const pick = <T,>(items: readonly T[]): T => items[Math.floor(random() * items.length)]!;
  const CHARS = [
    ..."abcABCxyz_ 12-=;(",
    "é",
    "É",
    "ß",
    "σ",
    "Σ",
    "ς",
    "k",
    "K",
    "\u212A",
    "s",
    "ſ",
    "i",
    "İ",
    "ı",
    "😀",
    "日",
  ].map((c) => ("(".includes(c) ? `\\${c}` : c));
  const ESCAPES = ["\\d", "\\w", "\\s", "\\D", "\\W", "\\S", ".", "\\.", "\\t", "\\x41", "\\u00e9", "\\/"];
  const CLASS_ITEMS = [
    "a",
    "b",
    "c",
    "A",
    "Z",
    "_",
    "1",
    " ",
    "é",
    "É",
    "ß",
    "σ",
    "Σ",
    "k",
    "\u212A",
    "ſ",
    "s",
    "ı",
    "a-c",
    "A-Z",
    "a-z",
    "0-9",
    "à-þ",
    "α-ω",
    "X-c",
    "\\d",
    "\\w",
    "\\s",
    "\\W",
    "\\D",
    "\\S",
    "\\-",
    "\\]",
    ".",
    "日",
    "\\ud83d",
    "\\ude00",
  ];
  const ASSERTIONS = ["^", "$", "\\b", "\\B"];
  const QUANTIFIERS = ["*", "+", "?", "{2}", "{1,2}", "{0,1}", "{2,}", "*?", "+?", "??", "{1,2}?"];
  const klass = (): string => {
    const count = 1 + Math.floor(random() * 3);
    let body = "";
    for (let n = 0; n < count; n++) body += pick(CLASS_ITEMS);
    return `[${random() < 0.25 ? "^" : ""}${body}]`;
  };
  /** Something that takes at least one unit, so that a repeat of it never repeats the empty string. */
  const solid = (depth: number): string => {
    const roll = random();
    if (roll < 0.45) return pick(CHARS);
    if (roll < 0.65) return pick(ESCAPES);
    if (roll < 0.85 || depth > 2) return klass();
    const parts = Array.from({ length: 1 + Math.floor(random() * 2) }, () => {
      let part = "";
      const terms = 1 + Math.floor(random() * 2);
      for (let n = 0; n < terms; n++) part += solid(depth + 1);
      return part;
    });
    return `(?:${parts.join("|")})`;
  };
  const term = (depth: number): string => {
    const roll = random();
    if (roll < 0.08) return pick(ASSERTIONS);
    if (roll < 0.14) {
      const body = solid(depth + 1);
      return `${pick(["(?=", "(?!"])}${body})`;
    }
    if (roll < 0.19) {
      // a lookbehind of fixed length
      const body = random() < 0.5 ? pick(CHARS) : klass();
      return `${pick(["(?<=", "(?<!"])}${body})`;
    }
    if (roll < 0.3 && depth < 3) {
      const parts = Array.from({ length: 1 + Math.floor(random() * 3) }, () => sequence(depth + 1));
      return `(?:${parts.join("|")})`;
    }
    const atom = solid(depth);
    return random() < 0.35 ? atom + pick(QUANTIFIERS) : atom;
  };
  const sequence = (depth: number): string => {
    let outText = "";
    const terms = 1 + Math.floor(random() * 3);
    for (let n = 0; n < terms; n++) outText += term(depth);
    return outText;
  };
  if (allowBackref && random() < 0.12) {
    // a group outside every repeat, referred to after it
    const body = `${solid(1)}${random() < 0.5 ? pick(["+", "*", "{1,2}"]) : ""}`;
    return `${random() < 0.5 ? sequence(1) : ""}(${body})${random() < 0.5 ? solid(1) : ""}\\1`;
  }
  const alternatives = Array.from({ length: random() < 0.2 ? 2 : 1 }, () => sequence(0));
  return alternatives.join("|");
}

/** A tiny index over one text file: `query` then answers about its lines alone. */
function oneFileIndex(path: string, text: string, language = "text") {
  return {
    schema: core.INDEX_SCHEMA,
    commit: "c1",
    tool: "golden",
    languages: {},
    files: [{ path, language, hash: core.hashText(text), lines: text.split("\n").length }],
    symbols: [],
    refs: [],
  };
}

function regexpCases(): Record<string, unknown[]> {
  const text = RX_LINES.join("\n");
  const model = new core.IndexModel(oneFileIndex("lines.txt", text));
  const texts = new core.TextCache(() => text);
  /** `[pattern, ignoreCase, message]` or `[pattern, ignoreCase, null, hits]`, a hit as `[line, startCol, endCol]`. */
  const ask = (pattern: string, ignoreCase: boolean): unknown[] => {
    try {
      const result = core.query(model, texts, { pattern, regex: true, ignoreCase, kinds: ["source"], limit: 0 });
      return [
        pattern,
        ignoreCase,
        null,
        result.hits.map((hit: any) => [hit.line, orNull(hit.range.startCol), orNull(hit.range.endCol)]),
      ];
    } catch (error) {
      return [pattern, ignoreCase, (error as Error).message];
    }
  };
  const written = RX_PATTERNS.flatMap((pattern) => [ask(pattern, false), ask(pattern, true)]);
  const random = mulberry(20261203);
  const made: unknown[] = [];
  for (let n = 0; n < 1500; n++) {
    const ignoreCase = n % 2 === 1;
    // with `i`, the Rust port compares a backreference exactly: those patterns are left out
    made.push(ask(madePattern(random, !ignoreCase), ignoreCase));
  }
  return { lines: [RX_LINES], written, made };
}

write("regexp.cases.json", regexpCases());

// ─── source.cases.json: anchors.ts, change.ts, review.ts and query.ts without a real index ──────

const helpers = await import(join(repo, "packages/core/test/helpers.ts"));

const SRC_A = [
  "import { x } from './x';",
  "",
  "export class Runner {",
  "  run(job) {",
  "    const a = 1;",
  "    const b = 2;",
  "    if (a > b) {",
  "      retry(job);",
  "      log('retrying');",
  "    }",
  "    return a + b;",
  "  }",
  "}",
  "",
  "export function helper() {",
  "  return 42;",
  "}",
];
const SRC_UNI = [
  "// héllo wörld 😀 – ünïcode, and a tab\there",
  "export function grüße(名前: string) {",
  '  const 😀 = "smile 😀"; const x = 1;',
  "  return `こんにちは ${名前}`; // ｆｕｌｌ　ｗｉｄｔｈ",
  "}",
  "const İ = 'İstanbul'; // REQUEUE requeue",
  "const 😀😀 = '😀'; requeue(😀😀);",
];
const SOURCE_SYMBOLS = [
  { id: "src/a.ts#Runner", kind: "class", start: 3, end: 13 },
  { id: "src/a.ts#Runner.run", start: 4, end: 12 },
  { id: "src/a.ts#helper", kind: "function", start: 15, end: 17 },
  { id: "src/uni.ts#grüße", kind: "function", start: 2, end: 5 },
  { id: "src/uni.ts#İ", kind: "variable", start: 6, end: 6 },
  { id: "test/a.test.ts#runs", kind: "function", start: 2, end: 6 },
];
const SOURCE_REFS = [
  { from: "src/a.ts#Runner.run", to: "src/a.ts#helper", line: 8 },
  { from: "src/uni.ts#grüße", to: "src/a.ts#Runner.run", line: 3 },
  { from: "test/a.test.ts#runs", to: "src/a.ts#Runner.run", line: 3 },
  { from: "test/a.test.ts#runs", to: "src/a.ts#Runner", line: 4 },
  { from: "src/uni.ts#", to: "src/a.ts#helper", kind: "read", line: 7 },
];
/** The world the answers are about, and the same world after an edit: lines moved, one line changed. */
const sourceWorld = (edited: boolean) =>
  helpers.makeWorld({
    commit: edited ? "c2" : "c1",
    files: [
      {
        path: "src/a.ts",
        text: (edited
          ? ["// new", ...SRC_A.slice(0, 6), "    const c = 3;", ...SRC_A.slice(6, 15), "  return 43;", "}"]
          : SRC_A
        ).join("\n"),
      },
      { path: "src/uni.ts", text: (edited ? ["", "// ΑΣ", ...SRC_UNI] : SRC_UNI).join("\n") },
      { path: "crlf.txt", language: "text", text: "one\r\ntwo\r\nthree\r\n\r\nrequeue two\r\n" },
      { path: "conf.yaml", language: "yaml", text: "queue:\n  retry: 3\n  name: requeue\n" },
      { path: "test/a.test.ts", lines: 8 },
      ...(edited ? [] : [{ path: "src/gone.ts", lines: 4 }]),
    ],
    symbols: edited
      ? [
          { id: "src/a.ts#Runner", kind: "class", start: 4, end: 15 },
          { id: "src/a.ts#Runner.run", start: 5, end: 14 },
          { id: "src/a.ts#helper", kind: "function", start: 17, end: 19 },
          { id: "src/uni.ts#grüße", kind: "function", start: 4, end: 7 },
          { id: "src/uni.ts#Other.grüße", kind: "function", start: 8, end: 8 },
          { id: "test/a.test.ts#runs", kind: "function", start: 2, end: 6 },
        ]
      : SOURCE_SYMBOLS,
    refs: edited ? SOURCE_REFS.slice(0, 4) : SOURCE_REFS,
  });

const SHA_A = "a".repeat(40);
const SHA_B = "b".repeat(40);
const SOURCE_BASE_TEXTS: Record<string, string> = {
  "src/a.ts": ["// was", ...SRC_A.slice(0, 10), "    return a - b; // ünï 😀", ...SRC_A.slice(11)].join("\n"),
  "src/before.ts": "one\ntwo\nthree\n",
  "src/old.ts": "gone\r\nfor\r\ngood\r\n",
};
const SOURCE_CHANGE = {
  base: SHA_A,
  head: SHA_B,
  files: [
    {
      path: "src/a.ts",
      status: "modified",
      hunks: [
        { oldStart: 12, oldLines: 1, newStart: 11, newLines: 1 },
        { oldStart: 1, oldLines: 1, newStart: 0, newLines: 0 },
      ],
    },
    { path: "src/uni.ts", status: "added", hunks: [{ oldStart: 0, oldLines: 0, newStart: 1, newLines: 7 }] },
    { path: "crlf.txt", status: "renamed", oldPath: "src/before.ts", hunks: [] },
    { path: "src/old.ts", status: "deleted", hunks: [{ oldStart: 1, oldLines: 3, newStart: 0, newLines: 0 }] },
    {
      path: "test/a.test.ts",
      status: "modified",
      hunks: [{ oldStart: 2, oldLines: 0, newStart: 3, newLines: 2 }],
    },
    { path: "big.bin", status: "modified", hunks: [], excluded: "binary" },
  ],
};

/** Change records: valid ones, and loose values the functions that read a stored record must take. */
const LOOSE_CHANGES: unknown[] = [
  SOURCE_CHANGE,
  { ...SOURCE_CHANGE, head: "wt-35af5f4417", worktree: true },
  { ...SOURCE_CHANGE, base: "ABCDEF1234", head: "c1" },
  { base: SHA_A, head: SHA_B, files: [] },
  { base: "abc", head: SHA_B, files: [{ path: "a", status: "moved", hunks: [] }] },
  {
    base: SHA_A.toUpperCase(),
    head: SHA_B.slice(1),
    files: [
      { path: "a", status: "renamed", hunks: [{ oldStart: 1 }] },
      { path: "a", status: "renamed", oldPath: "", hunks: [{ oldStart: 1, oldLines: 1.5, newStart: -1, newLines: 0 }] },
      { path: "b", status: "added", oldPath: "c", hunks: "x" },
      { path: "d.html", status: "modified", hunks: [], excluded: "oversized" },
      { path: "e", status: "modified", hunks: [null, 3, []], excluded: "huge" },
      { path: "", status: "deleted", hunks: [] },
      { path: 3, status: 4, hunks: [{ oldStart: 1, oldLines: 1, newStart: 1, newLines: 1, extra: true }] },
      null,
      "text",
      { path: "f", status: "modified", oldPath: null, hunks: [], excluded: null, more: 1 },
    ],
    extra: 1,
  },
  { ...SOURCE_CHANGE, head: "wt 35af", worktree: true },
  { ...SOURCE_CHANGE, worktree: "yes" },
  { ...SOURCE_CHANGE, worktree: false },
  { ...SOURCE_CHANGE, base: "wt-35af5f4417", head: "wt-35af5f4417", worktree: true },
  { base: 1, head: null },
  { base: SHA_A, head: SHA_B, files: {} },
  {},
  [],
  null,
  "x",
  3,
  true,
];
const CHANGE_FILES = ["src/a.ts", "src/uni.ts", "crlf.txt", "src/before.ts", "src/old.ts", "big.bin", "nope.ts", ""];
const INDEX_COMMITS = ["c1", SHA_B, SHA_B.slice(0, 7), SHA_B.slice(0, 6), "BBBBBBB", "wt-35af5f4417", "abcdef1", "ABCDEF1234", ""];

function changeCases(): Record<string, unknown[]> {
  const valid = LOOSE_CHANGES.slice(0, 4) as any[];
  const w = sourceWorld(false);
  const records = [
    SOURCE_CHANGE,
    { base: SHA_A, head: SHA_B, files: [] },
    {
      base: SHA_A,
      head: SHA_B,
      files: [
        {
          path: "src/a.ts",
          status: "modified",
          hunks: [
            { oldStart: 3, oldLines: 2, newStart: 4, newLines: 9 },
            { oldStart: 15, oldLines: 0, newStart: 14, newLines: 1 },
            { oldStart: 16, oldLines: 1, newStart: 16, newLines: 1 },
          ],
        },
        { path: "src/uni.ts", status: "modified", hunks: [{ oldStart: 1, oldLines: 7, newStart: 1, newLines: 7 }] },
        { path: "conf.yaml", status: "added", hunks: [{ oldStart: 0, oldLines: 0, newStart: 1, newLines: 4 }] },
        { path: "nope.ts", status: "modified", hunks: [{ oldStart: 1, oldLines: 1, newStart: 1, newLines: 1 }] },
      ],
    },
    {
      base: SHA_A,
      head: "c1",
      worktree: true,
      files: [
        { path: "src/a.ts", status: "added", hunks: [{ oldStart: 0, oldLines: 0, newStart: 1, newLines: 17 }] },
        { path: "test/a.test.ts", status: "added", hunks: [{ oldStart: 0, oldLines: 0, newStart: 1, newLines: 8 }] },
      ],
    },
  ];
  const ranges = [
    { startLine: 1, endLine: 1 },
    { startLine: 4, endLine: 12 },
    { startLine: 11, endLine: 11 },
    { startLine: 12, endLine: 20 },
    { startLine: 14, endLine: 14 },
    { startLine: 16, endLine: 16 },
    { startLine: 0, endLine: 0 },
  ];
  return {
    shas: ["", "abc", SHA_A, "wt-35af5f4417", "1234567", "12345678", "é😀abcdefgh"].map((sha) => [sha, core.shortSha(sha)]),
    shapes: LOOSE_CHANGES.map((value) => [value, core.changeShapeIssues(value)]),
    // the helpers that read a record: on the valid ones, and on no record at all
    records: [null, ...valid].map((change) => ({
      change,
      describe: change ? core.describeChange(change) : null,
      headText: change ? core.changeHeadText(change) : null,
      matches: change ? INDEX_COMMITS.map((commit) => [commit, core.changeMatchesIndex(change, commit)]) : [],
      baseVersionFiles: core.baseVersionFiles(change ?? undefined),
      headPaths: core.headPathsOf(change ?? undefined),
      files: CHANGE_FILES.map((file) => {
        const found = core.changedFile(change ?? undefined, file);
        return {
          file,
          changed: orNull(found),
          base: orNull(core.baseFileOf(change ?? undefined, file)),
          hasBase: found ? core.hasBaseVersion(found) : null,
          basePath: found ? core.basePathOf(found) : null,
          noBase: change ? core.describeNoBase(change, file) : null,
        };
      }),
    })),
    index: [w.index],
    texts: [w.texts],
    analyses: records.flatMap((record) => [
      [record, true, core.analyzeChange(record, w.model, w.getText)],
      [record, false, core.analyzeChange(record, w.model)],
    ]),
    statusOfRange: records.flatMap((record: any) =>
      record.files.flatMap((file: any) =>
        ranges.map((range) => [file, range, orNull(core.changeStatusOfRange(file, range))]),
      ),
    ),
    constants: [
      {
        statuses: core.CHANGE_STATUSES,
        instanceEntryMethods: [...core.INSTANCE_ENTRY_METHODS],
        constructorMethods: [...core.CONSTRUCTOR_METHODS],
        anchorRoles: core.ANCHOR_ROLES,
        noChangeRecord: core.NO_CHANGE_RECORD,
      },
    ],
  };
}

/** Inputs of `makeAnchor`: what a model writes, right and wrong. */
const ANCHOR_INPUTS: unknown[] = [
  { file: "src/a.ts", role: "definition" },
  { file: "src/a.ts", symbol: "Runner.run", role: "definition" },
  { file: "src/a.ts", symbol: "Runner.run", span: { from: 4, to: 5 }, role: "call-site" },
  { file: "src/a.ts", symbol: "Runner.run", span: { from: 4.0, to: 5 }, role: "call-site" },
  { file: "src/a.ts", span: { from: 14, to: 16 }, role: "config" },
  { file: "src/a.ts", symbol: "Runner.run", find: "retry(job);", role: "usage" },
  { file: "src/a.ts", symbol: "Runner.run", find: "retry(job); log('retrying');", role: "usage" },
  { file: "src/a.ts", symbol: "Runner.run", find: "\n  retry(job);\n\tlog('retrying');\n", role: "usage" },
  { file: "src/a.ts", symbol: "Runner.run", find: "const", role: "usage" },
  { file: "src/a.ts", symbol: "Runner.run", find: "return 42;", role: "usage" },
  { file: "src/a.ts", find: "return 42;", role: "usage" },
  { file: "src/a.ts", find: "retry(job);\n      nothing();", role: "usage" },
  { file: "src/a.ts", find: "   ", role: "usage" },
  { file: "src/a.ts", find: "}", role: "usage" },
  { file: "src/a.ts", find: "a", role: "usage" },
  { file: "src/a.ts", find: "import { x } from './x';\n\nexport class Runner {", role: "usage" },
  { file: "src/a.ts", find: "import { x } from './x'; export class Runner {", role: "usage" },
  { file: "src/a.ts", symbol: "Runner.run", find: "retry(job);", span: { from: 1, to: 1 }, role: "usage" },
  // text that is not ASCII, before and inside the span
  { file: "src/uni.ts", role: "definition" },
  { file: "src/uni.ts", symbol: "grüße", role: "definition" },
  { file: "src/uni.ts", symbol: "grüße", span: { from: 1, to: 2 }, role: "usage" },
  { file: "src/uni.ts", symbol: "grüße", find: 'const 😀 = "smile 😀";', role: "usage" },
  { file: "src/uni.ts", symbol: "grüße", find: "const x = 1;", role: "usage" },
  { file: "src/uni.ts", symbol: "grüße", find: "こんにちは ${名前}", role: "usage" },
  { file: "src/uni.ts", symbol: "grüße", find: "ｆｕｌｌ ｗｉｄｔｈ", role: "usage" },
  { file: "src/uni.ts", find: "😀", role: "usage" },
  { file: "src/uni.ts", find: "requeue(😀😀);", role: "usage" },
  { file: "src/uni.ts", find: "const   x\u00a0=\t1;", role: "usage" },
  { file: "src/uni.ts", find: "const İ = 'İstanbul'; // REQUEUE requeue\nconst 😀😀", role: "usage" },
  { file: "src/uni.ts", find: "ünïcode,   and a tab here", role: "usage" },
  { file: "src/uni.ts", find: "héllo wörld 😀 — ünïcode", role: "usage" },
  { file: "src/uni.ts", symbol: "İ", role: "definition" },
  { file: "src/uni.ts", symbol: "grusse", role: "definition" },
  { file: "src/uni.ts", symbol: "Grüße", role: "definition" },
  // CRLF and other files
  { file: "crlf.txt", find: "two\r\nthree", role: "usage" },
  { file: "crlf.txt", find: "two\nthree", role: "usage" },
  { file: "crlf.txt", find: "two", role: "usage" },
  { file: "crlf.txt", span: { from: 3, to: 3 }, role: "usage" },
  { file: "crlf.txt", span: { from: 3, to: 4 }, role: "usage" },
  { file: "crlf.txt", span: { from: 5, to: 5 }, role: "usage" },
  { file: "crlf.txt", span: { from: 5, to: 6 }, role: "usage" },
  { file: "conf.yaml", find: "retry: 3", role: "config" },
  { file: "conf.yaml", symbol: "queue.retry", role: "config" },
  // hashes
  { file: "src/a.ts", symbol: "helper", role: "definition", hash: "sha256:000000000000" },
  { file: "src/a.ts", symbol: "helper", role: "definition", hash: "" },
  { file: "src/a.ts", symbol: "helper", span: { from: 1, to: 1 }, role: "usage", hash: core.hashText("  return 42;") },
  { file: "src/a.ts", symbol: "helper", role: "definition", resolved: { commit: "old", range: { startLine: 1, endLine: 2 }, status: "missing" } },
  // wrong names
  { file: "a.ts", role: "usage" },
  { file: "src/A.ts", role: "usage" },
  { file: "nowhere/zzz.ts", role: "usage" },
  { file: "./src/a.ts", role: "usage" },
  { file: "src/a.ts", symbol: "Runer.run", role: "definition" },
  { file: "src/a.ts", symbol: "run", role: "definition" },
  { file: "src/a.ts", symbol: "Zzz", role: "definition" },
  { file: "src/a.ts", symbol: "src/a.ts#Runner.run", role: "definition" },
  { file: "src/a.ts", symbol: "sym:src/a.ts#Runner.run", role: "definition" },
  { file: "src/uni.ts", symbol: "helper", role: "definition" },
  { file: "src/gone.ts", symbol: "Runner.run", role: "definition" },
  // wrong shapes
  { file: "src/a.ts", symbol: "Runner.run", span: { from: 2, to: 20 }, role: "usage" },
  { file: "src/a.ts", span: { from: 3, to: 1 }, role: "usage" },
  { file: "src/a.ts", span: { from: -1, to: 1 }, role: "usage" },
  { file: "src/a.ts", span: { from: 1.5, to: 2 }, role: "usage" },
  { file: "src/a.ts", span: { from: "1", to: 2 }, role: "usage" },
  { file: "src/a.ts", span: { from: 1 }, role: "usage" },
  { file: "src/a.ts", span: { from: 1, to: 2, more: 3 }, role: "usage" },
  { file: "src/a.ts", span: [1, 2], role: "usage" },
  { file: "src/a.ts", span: "1..2", role: "usage" },
  { file: "src/a.ts", span: { from: 1, to: 1 }, role: "usage" },
  { file: "src/a.ts", span: { from: 13, to: 13 }, role: "usage" },
  { file: "src/a.ts", span: { from: 17, to: 17 }, role: "usage" },
  { file: "src/a.ts", span: { from: 0, to: 1e300 }, role: "usage" },
  { file: "src/a.ts", role: "nope" },
  { file: "src/a.ts", role: 3 },
  { file: "src/a.ts" },
  { file: "src/a.ts", role: "usage", bogus: 1 },
  { file: "src/a.ts", role: "usage", bogus: 1, other: 2 },
  { file: "", role: "usage" },
  { file: 3, role: "usage" },
  { role: "usage" },
  { file: "src/a.ts", role: "usage", symbol: 3 },
  { file: "src/a.ts", role: "usage", symbol: "" },
  { file: "src/a.ts", role: "usage", find: 3 },
  { file: "src/a.ts", role: "usage", find: "" },
  { file: "src/a.ts", role: "usage", hash: 3 },
  { file: "src/a.ts", symbol: "Runner.run", role: "definition", span: null, find: null, hash: null },
  { file: "src/a.ts", symbol: null, role: "test" },
  { file: null, role: "test" },
  { file: "src/a.ts", role: "usage", at: "head" },
  { file: "src/a.ts", role: "usage", at: null },
  { file: "src/a.ts", role: "usage", at: 3 },
  null,
  "src/a.ts",
  [],
  3,
  // the code before the change
  { file: "src/a.ts", at: "base", find: "return a - b;", role: "usage" },
  { file: "src/a.ts", at: "base", find: "ünï 😀", role: "usage" },
  { file: "src/a.ts", at: "base", span: { from: 0, to: 0 }, role: "usage" },
  { file: "src/a.ts", at: "base", span: { from: 30, to: 31 }, role: "usage" },
  { file: "src/a.ts", at: "base", role: "definition" },
  { file: "src/a.ts", at: "base", symbol: "Runner.run", role: "definition" },
  { file: "src/a.ts", at: "base", find: "nothing()", role: "usage" },
  { file: "src/a.ts", at: "base", find: "const", role: "usage" },
  { file: "src/before.ts", at: "base", span: { from: 1, to: 2 }, role: "definition" },
  { file: "crlf.txt", at: "base", find: "two", role: "definition" },
  { file: "src/old.ts", at: "base", find: "for\ngood", role: "usage" },
  { file: "src/old.ts", at: "base", span: { from: 0, to: 3 }, role: "usage" },
  { file: "src/uni.ts", at: "base", span: { from: 0, to: 0 }, role: "usage" },
  { file: "test/a.test.ts", at: "base", span: { from: 0, to: 0 }, role: "usage" },
  { file: "conf.yaml", at: "base", span: { from: 0, to: 0 }, role: "usage" },
  { file: "big.bin", at: "base", span: { from: 0, to: 0 }, role: "usage" },
  { file: "nope.ts", at: "base", span: { from: 0, to: 0 }, role: "usage" },
  { file: "src/a.ts", at: "base", find: "return a - b;", role: "usage", hash: "sha256-v2:000000000000" },
];

/** What a stored anchor can hold where a tool or a hand wrote something else. */
function looseAnchors(valid: any[]): unknown[] {
  const out: unknown[] = [...valid];
  // one of each kind gets every variant: a file, a symbol, spans in both, text that is not ASCII, the base
  const kinds = new Map<string, any>();
  for (const a of valid) {
    const kind = [a.file, a.at ?? "", a.symbol === undefined ? "" : "symbol", a.span === undefined ? "" : "span"].join(" ");
    if (!kinds.has(kind)) kinds.set(kind, a);
  }
  for (const a of sample([...kinds.values()], 9)) {
    const { resolved: _resolved, ...bare } = a;
    out.push(
      bare,
      { ...a, hash: "sha256:legacy" },
      { ...a, hash: "sha256-v2:000000000000" },
      { ...a, hash: "" },
      { ...a, hash: 3 },
      { ...bare, hash: "sha256-v2:000000000000" },
      { ...a, resolved: null },
      { ...a, resolved: "x" },
      { ...a, resolved: { commit: "c0", range: "x", status: "ok" } },
      { ...a, resolved: { commit: "c0", range: { startLine: "4", endLine: 12 }, status: "ok" } },
      { ...a, resolved: { commit: "c0", range: { startLine: 4.5, endLine: 12 }, status: "ok" } },
      { ...a, resolved: { commit: "c0", range: { startLine: 2, endLine: 3 }, status: "moved" } },
      { ...a, resolved: { commit: "c0", range: { startLine: 2, endLine: 3, startCol: 1, endCol: 9 }, status: "drifted" } },
      { ...a, resolved: { commit: "c0", range: { startLine: 2 }, status: "missing" } },
      { ...a, resolved: { range: { startLine: 0, endLine: 0 } } },
      { ...a, resolved: { range: { startLine: 1e300, endLine: 1e300 } } },
      { ...a, resolved: { range: null, status: "nope" } },
      { ...a, resolved: [] },
      { ...a, span: null },
      { ...a, span: { from: 5, to: 2 } },
      { ...a, span: { from: -1, to: 2 } },
      { ...a, span: { from: 0, to: 0 } },
      { ...a, span: { from: 1, to: 300 } },
      { ...a, span: { from: 2.0, to: 3.0 } },
      { ...a, span: { from: 1.5, to: 3 } },
      { ...a, span: { from: "1", to: 3 } },
      { ...a, span: { from: 1 } },
      { ...a, span: [1, 2] },
      { ...a, span: "1..2" },
      { ...a, span: 0 },
      { ...a, span: false },
      { ...a, span: true },
      { ...a, span: {} },
      { ...a, symbol: null },
      { ...a, symbol: "" },
      { ...a, symbol: 3 },
      { ...a, symbol: "Nope.thing" },
      { ...a, symbol: "run" },
      { ...a, file: "src/gone.ts" },
      { ...a, file: "nope.ts" },
      { ...a, file: 3 },
      { ...a, file: null },
      { ...a, at: "base" },
      { ...a, at: "head" },
      { ...a, at: null },
      { ...a, role: "nope" },
    );
  }
  out.push({}, { file: "src/a.ts" }, { file: "src/a.ts", hash: 1, span: { from: 0, to: 0 } });
  return out;
}

function anchorCases(): Record<string, unknown[]> {
  const w = sourceWorld(false);
  const edited = sourceWorld(true);
  const textAt = (commit: string, path: string) => (commit === SHA_A ? SOURCE_BASE_TEXTS[path] : undefined);
  const texts = () => new core.TextCache(w.getText, textAt);
  const editedTexts = () => new core.TextCache(edited.getText, textAt);
  const otherBase = "c".repeat(40);
  const otherChange = { ...SOURCE_CHANGE, base: otherBase };
  const otherTexts = () =>
    new core.TextCache(edited.getText, (commit: string, path: string) =>
      commit === otherBase && path === "src/a.ts" ? `x\ny\n${SOURCE_BASE_TEXTS[path]}` : undefined,
    );
  const made = ANCHOR_INPUTS.map((input) => [
    input,
    safe(() => core.makeAnchor(input as never, w.index, texts())),
    safe(() => core.makeAnchor(input as never, w.index, texts(), { change: SOURCE_CHANGE })),
    safe(() => core.makeAnchor(input as never, w.index, new core.TextCache(() => undefined))),
  ]);
  const valid = made.flatMap(([, , withChange]: any[]) => (withChange.ok ? [withChange.anchor] : []));
  const resolved = looseAnchors(valid).map((anchor) => [
    anchor,
    safe(() => core.describeAnchor(anchor as never)),
    safe(() => core.isBaseAnchor(anchor as never)),
    safe(() => core.resolveWith(anchor as never, w.model, texts(), SOURCE_CHANGE as never)),
    safe(() => core.resolveWith(anchor as never, w.model, texts())),
    safe(() => core.resolveWith(anchor as never, edited.model, editedTexts(), SOURCE_CHANGE as never)),
    safe(() => core.resolveWith(anchor as never, edited.model, otherTexts(), otherChange as never)),
    safe(() => core.resolveWith(anchor as never, w.model, new core.TextCache(() => undefined), SOURCE_CHANGE as never)),
  ]);

  // explainers: a well-formed one over the valid anchors, and ones with entries of the wrong type
  const A = (n: number) => valid[n % valid.length];
  const full = helpers.emptyExplainer({
    change: SOURCE_CHANGE,
    nodes: [
      helpers.group("grp:g", ["file:src/a.ts"], { anchors: [A(0), { ...A(1), symbol: "gone" }] }),
      helpers.group("grp:user", ["file:src/uni.ts"], { anchors: [A(2)], provenance: { origin: "user" } }),
    ],
    edges: [
      helpers.edge("edge:e", "file:src/a.ts", "file:src/uni.ts", [A(3), A(4)], { provenance: { origin: "static" } }),
    ],
    concepts: [
      helpers.concept("concept:a", valid.slice(0, 5), { provenance: { origin: "llm", userFields: ["summary"], commit: "c1" } }),
      helpers.concept("concept:b", valid.slice(20, 24), { provenance: { origin: "user" } }),
      helpers.concept("concept:c", valid.filter((a: any) => a.at === "base").slice(0, 3)),
      helpers.concept("concept:none", []),
    ],
    views: [
      helpers.sequenceView(
        "view:s",
        ["file:src/a.ts"],
        [
          { id: "s:1", from: "file:src/a.ts", to: "file:src/a.ts", label: "x", kind: "call", anchors: [A(5), { ...A(1), file: "src/gone.ts" }] },
          { id: "s:2", from: "file:src/a.ts", to: "file:src/a.ts", label: "y", kind: "call", anchors: [] },
        ],
        { provenance: { origin: "llm", userFields: ["steps", 3] } },
      ),
      { id: "view:g", type: "graph", title: "G", scope: { root: "repo", depth: 1 }, include: [], provenance: { origin: "llm" } },
      { id: "view:f", type: "flow", title: "F", scope: { root: "repo", depth: 1 }, steps: [{ id: "f:1", label: "one", anchors: [A(6)] }], provenance: { origin: "user" } },
    ],
    tours: [
      { id: "tour:t", title: "T", steps: [{ id: "t1", view: "view:s", focus: [], code: [A(7), A(8)] }, { id: "t2", view: "view:s", focus: [] }] },
      { id: "tour:u", title: "U", provenance: { origin: "user", userFields: ["steps"] }, steps: [{ id: "u1", view: "view:s", focus: [], code: [A(9)] }] },
    ],
  });
  const odd = [
    full,
    { ...full, change: undefined },
    { ...full, nodes: [null, "text", 3, { id: "grp:x" }, { id: 4, anchors: [A(0)] }, { anchors: [A(1), null, "a", 3] }, { id: "grp:y", anchors: "nope" }] },
    { ...full, edges: undefined, concepts: {}, views: "x", tours: null },
    { ...full, views: [null, { id: "view:x", type: "sequence", steps: [null, "s", { id: "s:9", anchors: [A(2)] }, { anchors: [A(3)] }, { id: 7, anchors: [A(4)] }] }, { id: "view:y", steps: "nope" }, { id: "view:z", type: "graph", steps: [{ id: "g:1", anchors: [A(5)] }] }] },
    { ...full, tours: [null, "t", { id: "tour:x", steps: [null, "text", { id: "x1", code: [A(0)] }, { code: [A(1)] }, { id: "x2", code: "nope" }, { id: 5, code: [A(2)] }] }, { id: "tour:broken", title: "Broken", steps: "nope" }, { steps: [{ id: "y1", code: [A(3)] }] }] },
    { ...full, concepts: [{ id: "concept:p", anchors: [A(0)], provenance: null }, { id: "concept:q", anchors: [A(1)], provenance: "user" }, { id: "concept:r", anchors: [A(2)], provenance: { origin: 3, userFields: "summary" } }, { id: "concept:s", anchors: [A(3)], provenance: { origin: "nobody", userFields: [1, "a", null] } }] },
    { ...full, index: undefined, repo: undefined },
    { ...full, index: "x", repo: 3 },
    { ...full, index: { path: 3 }, repo: { name: "n", url: "u", commit: "old" } },
    { schema: "x" },
    {},
  ].map((explainer) => JSON.parse(JSON.stringify(explainer)));
  const sites = (explainer: any) =>
    core.collectAnchors(explainer).map((site: any) => ({
      path: site.path,
      elementId: site.elementId,
      owner: site.owner,
      origin: orNull(site.origin),
      userFields: site.userFields,
      viewId: orNull(site.viewId),
      anchor: site.anchor,
    }));
  const explainers = odd.map((explainer) => ({
    explainer,
    sites: safe(() => sites(explainer)),
    reresolved: safe(() => core.reresolveExplainer(explainer, edited.model, editedTexts())),
    withPath: safe(() => {
      const result = core.reresolveExplainer(explainer, w.model, texts(), { indexPath: ".explainer/index-new.json" });
      const out = result.explainer;
      return { hash: core.hashText(JSON.stringify(out)), index: orNull(out.index), repo: orNull(out.repo), report: result.report };
    }),
    unread: safe(() => core.reresolveExplainer(explainer, edited.model, new core.TextCache(() => undefined)).report),
    hints: safe(() => {
      const hint = core.storedSymbolHints(explainer);
      return [
        ["src/a.ts", "Runner.run"],
        ["src/a.ts", "helper"],
        ["src/a.ts", "gone"],
        ["src/uni.ts", "grüße"],
        ["src/gone.ts", "Runner.run"],
      ].map(([file, symbol]) => [file, symbol, orNull(hint(file!, symbol!))]);
    }),
  }));
  // a hint steers the candidates of a symbol that is gone
  const hinted = [
    { file: "src/uni.ts", symbol: "grüße", role: "definition" },
    { file: "src/a.ts", symbol: "Runner.go", role: "definition" },
    { file: "src/a.ts", symbol: "helper2", role: "definition" },
  ].map((input) => [
    input,
    core.makeAnchor(input as never, edited.index, editedTexts(), { symbolHint: core.storedSymbolHints(full) }),
    core.makeAnchor(input as never, edited.index, editedTexts()),
  ]);
  return {
    index: [w.index],
    texts: [w.texts],
    editedIndex: [edited.index],
    editedTexts: [edited.texts],
    baseTexts: [SOURCE_BASE_TEXTS],
    change: [SOURCE_CHANGE],
    made,
    resolved,
    explainers,
    hintExplainer: [JSON.parse(JSON.stringify(full))],
    hinted,
  };
}

const REVIEW_TIMES = [
  "2026-10-04T12:00:00.000Z",
  "2026-10-04T12:00:00Z",
  "2026-02-30T12:00:00Z",
  "2024-02-29T23:59:59Z",
  "2023-02-29T00:00:00Z",
  "2026-10-04T24:00:00Z",
  "2026-10-04T23:60:00Z",
  "2026-10-04T23:59:60Z",
  "2026-13-01T00:00:00Z",
  "2026-00-10T00:00:00Z",
  "2026-01-00T00:00:00Z",
  "2026-04-31T00:00:00Z",
  "2026-12-31T23:59:59.999Z",
  "0000-01-01T00:00:00Z",
  "0001-01-01T00:00:00.000Z",
  "9999-12-31T23:59:59Z",
  "2000-02-29T00:00:00Z",
  "1900-02-29T00:00:00Z",
  "2026-10-04T12:00:00.00Z",
  "2026-10-04T12:00:00.0000Z",
  "2026-10-04T12:00:00+00:00",
  "2026-10-04 12:00:00Z",
  "2026-10-04T12:00Z",
  "2026-10-04",
  " 2026-10-04T12:00:00Z",
  "2026-10-04T12:00:00Z\n",
  "２０２６-10-04T12:00:00Z",
  "",
];

function reviewCases(): Record<string, unknown[]> {
  const w = sourceWorld(false);
  const all = anchorCases();
  const explainer: any = all.hintExplainer![0];
  const textAt = (commit: string, path: string) => (commit === SHA_A ? SOURCE_BASE_TEXTS[path] : undefined);
  const texts = () => new core.TextCache(w.getText, textAt);
  // the well-formed explainer has anchors that are stale on purpose: this one has only current ones
  const clean = JSON.parse(JSON.stringify(explainer));
  clean.nodes[0].anchors = [clean.nodes[0].anchors[0]];
  clean.views[0].steps[0].anchors = [clean.views[0].steps[0].anchors[0]];
  const scopes: unknown[] = [
    { content: "all", source: "anchored" },
    { content: "all", source: "repository" },
    { content: "all", source: "anchored", files: ["conf.yaml", "crlf.txt", "conf.yaml"] },
    { content: "all", source: "anchored", files: ["nope.ts"] },
    { content: "all", source: "repository", files: ["src/a.ts", 3, null] },
    { content: ["concept:a"], source: "anchored" },
    { content: ["concept:c", "grp:g", "view:s", "tour:t", "edge:e"], source: "anchored" },
    { content: ["tour:t", "concept:c"], source: "anchored", files: ["src/uni.ts"] },
    { content: ["concept:a", "concept:a"], source: "anchored" },
    { content: ["concept:nope"], source: "anchored" },
    { content: ["concept:a", 3], source: "anchored" },
    { content: [], source: "anchored" },
    { content: "concept:a", source: "anchored" },
    { content: "", source: "anchored" },
    { content: null, source: "anchored" },
    { source: "anchored" },
    { content: 5, source: "anchored" },
    { content: true },
    { content: {}, source: "x" },
    { content: "all" },
    { content: "all", source: "anchored", extra: { b: 1, a: [2, { d: 1, c: null }] } },
  ];
  const fingerprints: unknown[] = [];
  const subjects: unknown[] = [];
  for (const [name, subject] of [
    ["clean", clean],
    ["stale", explainer],
    ["no change", { ...clean, change: undefined }],
    ["no repo", { ...clean, repo: undefined }],
    ["no nodes", { ...clean, nodes: undefined }],
    ["null entries", { ...clean, concepts: [null, ...clean.concepts], tours: ["text", ...clean.tours] }],
    ["bare", { title: "T", repo: { name: "n" }, nodes: [], edges: [], concepts: [], views: [], tours: [] }],
  ] as [string, any][]) {
    const stored = JSON.parse(JSON.stringify(subject));
    subjects.push([name, stored]);
    for (const scope of scopes)
      fingerprints.push([
        name,
        scope,
        safe(() => core.reviewFingerprint(stored, w.index, texts(), scope as never)),
        safe(() => core.reviewFingerprint(stored, w.index, new core.TextCache(w.getText), scope as never)),
      ]);
  }
  const good = (scope: any) => ({
    reviewer: "Alex (self-reported)",
    reviewedAt: "2026-10-04T12:00:00.000Z",
    scope,
    omissions: ["Runtime initialization is outside this review."],
    fingerprint: core.reviewFingerprint(clean, w.index, texts(), scope),
  });
  const record = good({ content: ["concept:a"], source: "anchored" });
  const stored = { ...record, sourceCommit: "c1" };
  const shapes: unknown[] = [
    record,
    stored,
    ...REVIEW_TIMES.map((reviewedAt) => ({ ...record, reviewedAt })),
    { ...record, reviewedAt: 3 },
    { ...record, reviewer: " " },
    { ...record, reviewer: "\u00a0\ufeff" },
    { ...record, reviewer: 3 },
    { ...record, omissions: [""] },
    { ...record, omissions: [] },
    { ...record, omissions: "none" },
    { ...record, omissions: ["a", "a"] },
    { ...record, omissions: ["a", " a"] },
    { ...record, scope: { content: [], source: "anchored" } },
    { ...record, scope: { content: ["concept:value", "concept:value"], source: "anchored" } },
    { ...record, scope: { content: "all", source: "unknown" } },
    { ...record, scope: { content: "some", source: "anchored" } },
    { ...record, scope: { content: "all", source: "anchored", files: ["../a.ts"] } },
    { ...record, scope: { content: "all", source: "anchored", files: ["/a.ts"] } },
    { ...record, scope: { content: "all", source: "anchored", files: ["a/../b.ts", "a\\b.ts", "./a.ts", "a//b.ts", "a/./b", "a/", "", " ", "ok/é.ts", "C:/x"] } },
    { ...record, scope: { content: "all", source: "anchored", files: [] } },
    { ...record, scope: { content: "all", source: "anchored", files: "a.ts" } },
    { ...record, scope: { content: "all", source: "repository", files: ["a.ts", "a.ts"] } },
    { ...record, scope: { content: "all", source: "anchored", more: 1 } },
    { ...record, scope: null },
    { ...record, scope: "all" },
    { ...record, scope: [] },
    { ...record, fingerprint: { version: "unknown", contentHash: "fake", evidenceHash: "fake" } },
    { ...record, fingerprint: { ...record.fingerprint, contentHash: "sha256-v2:ABCDEF012345" } },
    { ...record, fingerprint: { ...record.fingerprint, evidenceHash: "sha256-v2:abcdef0123456" } },
    { ...record, fingerprint: { ...record.fingerprint, extra: 1 } },
    { ...record, fingerprint: null },
    { ...record, fingerprint: "x" },
    { ...record, sourceCommit: "forged" },
    { ...record, sourceCommit: "" },
    { ...record, sourceCommit: 3 },
    { ...record, origin: "user" },
    { reviewer: "A" },
    {},
    [],
    null,
    "review",
    3,
  ];
  // `{ ...clean, review, ...over }`: the file holds the two parts, the Rust test puts them over `clean`
  const checks: unknown[] = [];
  const NO_REVIEW = "(no review)";
  const variants: [unknown, Record<string, unknown>][] = [
    [NO_REVIEW, {}],
    [stored, {}],
    [record, {}],
    [{ ...stored, sourceCommit: "" }, {}],
    [{ ...stored, reviewer: "Another name", omissions: ["More."] }, {}],
    [{ ...stored, reviewedAt: "2026-02-30T12:00:00Z" }, {}],
    [{ ...stored, fingerprint: { ...stored.fingerprint, contentHash: "sha256-v2:000000000000" } }, {}],
    [{ ...stored, fingerprint: { ...stored.fingerprint, evidenceHash: "sha256-v2:000000000000" } }, {}],
    [stored, { title: "Another title" }],
    [stored, { concepts: clean.concepts.slice(1) }],
    [stored, { concepts: [{ ...clean.concepts[0], summary: "Changed." }, ...clean.concepts.slice(1)] }],
    [stored, { concepts: [{ ...clean.concepts[0], provenance: { origin: "user", commit: "c9" } }, ...clean.concepts.slice(1)] }],
    [{ ...good({ content: "all", source: "anchored" }), sourceCommit: "c1" }, {}],
    [{ ...good({ content: "all", source: "anchored" }), sourceCommit: "c1" }, { title: "Another title" }],
    [{ ...good({ content: "all", source: "repository" }), sourceCommit: "c1" }, {}],
    [{ ...good({ content: ["concept:c"], source: "anchored", files: ["crlf.txt"] }), sourceCommit: "c1" }, {}],
    [null, {}],
    ["x", {}],
    [0, {}],
    [false, {}],
    [{}, {}],
  ];
  for (const [review, over] of variants) {
    const subject = JSON.parse(JSON.stringify({ ...clean, ...(review === NO_REVIEW ? {} : { review }), ...over }));
    const edited = sourceWorld(true);
    checks.push([
      review,
      over,
      safe(() => core.checkReview(subject, w.index, texts())),
      // without the reader of the base, and against the edited files
      safe(() => core.checkReview(subject, w.index, new core.TextCache(w.getText))),
      safe(() => core.checkReview(subject, edited.index, new core.TextCache(edited.getText, textAt))),
      safe(() => core.checkReview(subject, w.index, new core.TextCache(() => undefined))),
    ]);
  }
  return {
    index: all.index!,
    texts: all.texts!,
    editedIndex: all.editedIndex!,
    editedTexts: all.editedTexts!,
    baseTexts: all.baseTexts!,
    shapes: shapes.flatMap((value) => [
      [value, true, core.reviewShapeIssues(value, true)],
      [value, false, core.reviewShapeIssues(value, false)],
    ]),
    sourceFiles: scopes.map((scope) => [scope, safe(() => core.reviewSourceFiles(scope as never, w.index))]),
    subjects,
    fingerprints,
    clean: [clean],
    checks,
  };
}

function queryCases(): Record<string, unknown[]> {
  const w = sourceWorld(false);
  const all = anchorCases();
  const guide: any = all.hintExplainer![0];
  const guides = [
    { id: "full", explainer: guide },
    {
      id: "retry-guide",
      explainer: {
        schema: "code-explainer@0",
        title: "How does retry work?",
        repo: { name: "jobs", commit: "old" },
        index: { path: ".explainer/index-old.json", commit: "old" },
        scope: { audience: "Queue maintainers" },
        nodes: [],
        edges: [],
        concepts: [
          { id: "concept:retry", label: "Retry policy", summary: "Requeue failed jobs", anchors: [], provenance: { origin: "llm" } },
          { id: "concept:bare", label: "Bare" },
          { id: "concept:İ", label: "İstanbul", summary: "" },
        ],
        views: [
          { id: "view:retry", title: "Retry", type: "graph", scope: { root: "repo", depth: 3, question: "When do jobs return to the queue?" }, include: [], provenance: { origin: "llm" } },
          { id: "view:seq", title: "Seq", type: "sequence", scope: { root: "dir:src", depth: 1, question: "When do jobs return to the queue?" }, participants: [], steps: [{ id: "s:1", label: "requeue the job", summary: "after a wait" }, { id: "s:2", label: "done" }], provenance: { origin: "llm" } },
          { id: "view:flow", title: "Flow", type: "flow", scope: { root: "dir:src", depth: 1, question: "" }, steps: [{ id: "f:1", label: "Requeue?", summary: "" }] },
        ],
        tours: [
          { id: "tour:retry", title: "Retry lifecycle", summary: "Failures wait before requeue", steps: [{ id: "retry-wait", view: "view:retry", focus: ["concept:retry"], note: "Wait with exponential backoff" }, { id: "no-note", view: "view:retry", focus: [] }, { id: "empty-note", view: "view:seq", focus: [], note: "" }] },
          { id: "tour:plain", title: "Plain", steps: [] },
        ],
      },
    },
    { id: "change", explainer: { ...guide, title: "requeue change", change: SOURCE_CHANGE, views: [] } },
    { id: "empty", explainer: { schema: "x", title: "", repo: { name: "n", commit: "r" }, index: { path: "p", commit: "i" }, nodes: [], edges: [], concepts: [], views: [], tours: [] } },
  ].map((entry) => JSON.parse(JSON.stringify(entry)));
  const pruned = { ...w.index, symbols: w.index.symbols.slice(0, 2), refs: [], pruned: { files: 9, symbols: 6, refs: 5 } };
  const analysed = {
    ...w.index,
    analysis: [
      {
        provider: "parser",
        capabilities: { symbols: "supported" },
        files: ["src/a.ts"],
        results: [{ capabilities: ["symbols"], status: "failed", analyzedFiles: [], limitations: ["Could not parse this file."] }],
      },
    ],
  };
  const asks: any[] = [
    { pattern: "requeue" },
    { pattern: "requeue", ignoreCase: true },
    { pattern: "REQUEUE", ignoreCase: true, limit: 0 },
    { pattern: "requeue", limit: 1 },
    { pattern: "requeue", limit: 1, offset: 1 },
    { pattern: "requeue", limit: 2, offset: 3 },
    { pattern: "requeue", limit: 0, offset: 2 },
    { pattern: "requeue", offset: 99 },
    { pattern: "requeue", kinds: ["source"] },
    { pattern: "requeue", kinds: ["symbol"] },
    { pattern: "r", kinds: ["symbol"], limit: 0 },
    { pattern: "R", kinds: ["symbol"], ignoreCase: true, limit: 0 },
    { pattern: "requeue", kinds: ["guide"], ignoreCase: true },
    { pattern: "requeue", kinds: ["concept", "tour", "step"], ignoreCase: true, limit: 0 },
    { pattern: "requeue", kinds: [], limit: 0 },
    { pattern: "requeue", codeOnly: true, limit: 0 },
    { pattern: "requeue", textOrigin: "working-tree" },
    { pattern: "two", limit: 0 },
    { pattern: "😀", limit: 0 },
    { pattern: "İ", limit: 0 },
    { pattern: "İ", ignoreCase: true, limit: 0 },
    { pattern: "i̇", ignoreCase: true, limit: 0 },
    { pattern: "i", ignoreCase: true, kinds: ["source"], limit: 0 },
    { pattern: "STANBUL", ignoreCase: true, limit: 0 },
    { pattern: "İSTANBUL'", ignoreCase: true, limit: 0 },
    { pattern: "wörld 😀", limit: 0 },
    { pattern: "WÖRLD 😀", ignoreCase: true, limit: 0 },
    { pattern: "ｗｉｄｔｈ", ignoreCase: true, limit: 0 },
    { pattern: " ", limit: 3 },
    { pattern: "\t", limit: 0 },
    { pattern: "\n", limit: 0 },
    { pattern: "retry", limit: 0 },
    { pattern: "Retry", limit: 0 },
    { pattern: "wait", ignoreCase: true, limit: 0 },
    { pattern: "queue", limit: 0, kinds: ["guide", "concept", "tour", "step"] },
    { pattern: "", limit: 0 },
    { pattern: "requeue", limit: -1 },
    { pattern: "requeue", offset: -1 },
    { pattern: "re(queue|try)", regex: true, limit: 0 },
    { pattern: "RE(QUEUE|TRY)", regex: true, ignoreCase: true, limit: 0 },
    { pattern: "^\\s*(const|return)\\b", regex: true, limit: 0 },
    { pattern: "^$", regex: true, limit: 0 },
    { pattern: "\\bİ", regex: true, limit: 0 },
    { pattern: "😀+", regex: true, limit: 0 },
    { pattern: ".", regex: true, limit: 2, offset: 5 },
    { pattern: "(", regex: true },
    { pattern: "a{2,1}", regex: true, ignoreCase: true },
    { pattern: "(", limit: 0 },
  ];
  const answers: unknown[] = [];
  for (const [n, ask] of asks.entries()) {
    for (const [which, index] of [["plain", w.index], ["pruned", pruned], ["analysed", analysed]] as [string, any][]) {
      // every ask on the plain index; the others on a few, for the scope they report
      if (which !== "plain" && n % 9 !== 0) continue;
      answers.push([which, ask, true, safe(() => core.query(index, w.getText, { ...ask, guides }))]);
    }
    if (n % 7 === 0)
      answers.push(["plain", ask, false, safe(() => core.query(w.index, (file: string) => (file === "src/uni.ts" ? undefined : w.texts[file]), { ...ask, guides }))]);
  }
  return {
    index: all.index!,
    texts: all.texts!,
    pruned: [pruned],
    analysed: [analysed],
    guides,
    catalog: [core.guideCatalog(guides)],
    answers,
  };
}

write("source.cases.json", {
  integers: [[2, 2.5, -0, -3, 1e300, -1e300, 2 ** 53, 0.1 + 0.2, 5e-324, "2", "", null, true, false, [], [2], {}].map(
    (value) => [value, Number.isInteger(value)],
  )],
  ...Object.fromEntries(Object.entries(changeCases()).map(([key, value]) => [`change.${key}`, value])),
  ...Object.fromEntries(Object.entries(anchorCases()).map(([key, value]) => [`anchors.${key}`, value])),
  ...Object.fromEntries(Object.entries(reviewCases()).map(([key, value]) => [`review.${key}`, value])),
  ...Object.fromEntries(Object.entries(queryCases()).map(([key, value]) => [`query.${key}`, value])),
});

// ─── <name>.source.json: the same five modules on the real indexes and the committed explainers ─

/** Where the files of an index are in the repository. */
const SOURCE_ROOTS: [string, string, string | undefined][] = [
  ["ts-jobrunner", "fixtures/ts-jobrunner", "fixtures/ts-jobrunner/.explainer/jobrunner.explainer.json"],
  ["py-jobrunner", "fixtures/py-jobrunner", "fixtures/py-jobrunner/.explainer/jobrunner.explainer.json"],
  ["go-jobrunner", "fixtures/go-jobrunner", "fixtures/go-jobrunner/.explainer/jobrunner.explainer.json"],
  ["java-jobrunner", "fixtures/java-jobrunner", undefined],
  ["php-jobrunner", "fixtures/php-jobrunner", undefined],
  ["rb-jobrunner", "fixtures/rb-jobrunner", undefined],
  ["rs-jobrunner", "fixtures/rs-jobrunner", undefined],
  ["xpl", "", ".explainer/xpl.explainer.json"],
];

/** The line every file starts with in the "shifted" texts: the code moved down, behind text that is not ASCII. */
const SHIFT_LINE = "// é😀 moved\n";

/** The last segment of a symbol's path: the name its declaration carries. */
const lastName = (s: { path: string }): string => s.path.split(".").pop()!;

function realSource(name: string, root: string, explainerPath: string | undefined, index: any): Record<string, unknown> {
  const m = new core.IndexModel(index);
  // a file's text counts only when it is the text the index was built from
  const real: Record<string, string> = {};
  for (const file of index.files) {
    try {
      const text = readFileSync(join(repo, root, file.path), "utf8");
      if (core.hashText(text) === file.hash) real[file.path] = text;
    } catch {
      // not in this checkout
    }
  }
  const READERS: Record<string, (file: string) => string | undefined> = {
    real: (file) => real[file],
    none: () => undefined,
    shifted: (file) => (real[file] === undefined ? undefined : SHIFT_LINE + real[file]),
  };
  const cache = (which: string) => new core.TextCache(READERS[which]!);
  const explainerText = explainerPath === undefined ? undefined : readFileSync(join(repo, explainerPath), "utf8");
  const explainer: any = explainerText === undefined ? undefined : JSON.parse(explainerText);
  const small = name !== "xpl";

  // implementations.ts: every symbol that has an answer, and some that have none
  const implementations: unknown[] = [];
  const asked = new Set<string>(sample(m.symbols, 40).map((s: any) => s.id));
  for (const s of m.symbols as any[]) {
    const row = [
      core.implementationsOf(m, s.id),
      core.implementedBy(m, s.id),
      core.overridesOf(m, s.id),
      core.overriddenBy(m, s.id),
    ];
    if (asked.has(s.id) || row.some((list) => list.length > 0)) implementations.push([s.id, ...row]);
  }
  implementations.push(["sym:nowhere.ts#Nope", [], [], [], []].map((x, n) => (n === 0 ? x : core.implementationsOf(m, "sym:nowhere.ts#Nope"))));

  // anchors.ts: makeAnchor for symbols by id parts, lines inside them, text of their first line, and typos
  const inputs: any[] = [];
  for (const s of sample(m.symbols, small ? 30 : 120) as any[]) {
    const text = real[s.file];
    const lines = text === undefined ? [] : text.split("\n");
    const first = (lines[s.range.startLine - 1] ?? "").replace(/\r$/, "");
    const length = s.range.endLine - s.range.startLine;
    inputs.push({ file: s.file, symbol: s.path, role: "definition" });
    inputs.push({ file: s.file, symbol: s.path, span: { from: 0, to: Math.min(1, length) }, role: "usage" });
    inputs.push({ file: s.file, symbol: s.path, span: { from: length, to: length + 1 }, role: "usage" });
    inputs.push({ file: s.file, span: { from: s.range.startLine - 1, to: s.range.endLine - 1 }, role: "usage" });
    inputs.push({ file: s.file, symbol: swapMiddle(s.path), role: "definition" });
    inputs.push({ file: s.file, symbol: lastName(s), role: "definition" });
    if (first.trim().length > 0) {
      inputs.push({ file: s.file, find: first.trim(), role: "usage" });
      inputs.push({ file: s.file, symbol: s.path, find: first.trim().slice(0, 12), role: "usage" });
    }
  }
  for (const f of sample(index.files, 12) as any[]) {
    inputs.push({ file: f.path, role: "config" });
    inputs.push({ file: swapMiddle(f.path), role: "config" });
    inputs.push({ file: f.path.split("/").pop(), role: "config" });
    inputs.push({ file: f.path, span: { from: f.lines - 1, to: f.lines }, role: "usage" });
  }
  const made = inputs.map((input) => [
    input,
    safe(() => core.makeAnchor(input, m, cache("real"))),
    safe(() => core.makeAnchor(input, m, cache("none"))),
  ]);

  const out: Record<string, unknown> = {
    root: [root],
    readable: [Object.keys(real).length, index.files.length],
    explainer: [explainerPath === undefined ? null : [explainerPath, core.hashText(explainerText!)]],
    implementations,
    made,
  };

  // change.ts: records made from the index
  const SHA = "d".repeat(40);
  const hunkOf = (s: any) => ({ oldStart: s.range.startLine, oldLines: 1, newStart: s.range.startLine, newLines: Math.max(1, Math.min(3, s.range.endLine - s.range.startLine + 1)) });
  const firstOf = (path: string) => (m.symbols as any[]).filter((s) => s.file === path && s.kind !== "module");
  const changedFiles = (step: number, pick: (symbols: any[]) => any[]) =>
    (index.files as any[])
      .filter((_, n) => n % step === 0)
      .map((f) => ({ path: f.path, status: "modified", hunks: pick(firstOf(f.path)).map(hunkOf) }));
  const records: any[] = [
    { base: SHA, head: index.commit, files: changedFiles(2, (symbols) => symbols.slice(0, 1)) },
    { base: SHA, head: index.commit, files: changedFiles(3, (symbols) => sample(symbols, 4)) },
    { base: SHA, head: index.commit, files: changedFiles(5, (symbols) => symbols.slice(-2)) },
    {
      base: SHA,
      head: index.commit,
      worktree: true,
      files: [
        ...(index.files as any[]).slice(0, 2).map((f) => ({ path: f.path, status: "added", hunks: [{ oldStart: 0, oldLines: 0, newStart: 1, newLines: f.lines }] })),
        ...(index.files as any[]).slice(2, 4).map((f) => ({ path: f.path, status: "renamed", oldPath: `old/${f.path}`, hunks: [{ oldStart: 2, oldLines: 2, newStart: 2, newLines: 1 }] })),
        { path: "gone/file.ts", status: "deleted", hunks: [{ oldStart: 1, oldLines: 9, newStart: 0, newLines: 0 }] },
        ...(index.files as any[]).slice(4, 5).map((f) => ({ path: f.path, status: "modified", binary: true, hunks: [] })),
      ],
    },
    { base: SHA, head: index.commit, files: [] },
  ];
  out.analyses = records.flatMap((record, n) => [
    [record, "real", core.analyzeChange(record, m, READERS.real)],
    // without the text every changed line counts, blank and comment lines too
    ...(n === 1 ? [[record, "none", core.analyzeChange(record, m)]] : []),
  ]);
  out.statusOfRange = records.slice(0, 2).flatMap((record) =>
    record.files.slice(0, 6).flatMap((file: any) =>
      firstOf(file.path)
        .slice(0, 6)
        .map((s: any) => [file, s.range, orNull(core.changeStatusOfRange(file, s.range))]),
    ),
  );

  // query.ts: words of the index, with and without case, regular expressions, pages, kinds
  const names: string[] = [...new Set((sample(m.symbols, 12) as any[]).map(lastName))].filter((n) => n.length > 2);
  const guides = explainer === undefined ? [] : [{ id: name, explainer }];
  const asks: any[] = [
    ...names.flatMap((n, i) => [
      { pattern: n, limit: 5 },
      { pattern: i % 2 === 0 ? n.toUpperCase() : n.toLowerCase(), ignoreCase: true, limit: 5, offset: i },
      { pattern: `\\b${n.slice(0, 3)}\\w*\\b`, regex: true, limit: 4 },
    ]),
    { pattern: "job", ignoreCase: true, limit: 10, offset: 20 },
    { pattern: "retry", ignoreCase: true, kinds: ["guide", "concept", "tour", "step"], limit: 0 },
    { pattern: "retry", ignoreCase: true, kinds: ["symbol"], limit: 0 },
    { pattern: "retry", kinds: ["source"], codeOnly: true, limit: 0 },
    { pattern: "the", limit: 3, textOrigin: "working-tree" },
    { pattern: "^\\s*(import|from|use|package|require)\\b.*$", regex: true, limit: 0 },
    { pattern: "(?<![\\w.])(?:[A-Z][a-z]+){2,}(?=\\()", regex: true, limit: 0 },
    { pattern: "\\b(\\w+)\\s*=\\s*\\1\\b", regex: true, limit: 0 },
    { pattern: "[^\\x00-\\x7f]+", regex: true, limit: 0 },
    { pattern: "\\d+(?:\\.\\d+)?", regex: true, limit: 2, offset: 7 },
    { pattern: "TODO|FIXME|XXX", regex: true, ignoreCase: true, limit: 0 },
    { pattern: "[", regex: true },
    { pattern: "zzz-not-there", limit: 0 },
  ];
  const whole = (result: any) => result;
  out.queries = asks.flatMap((ask) => [
    [ask, "real", safe(() => whole(core.query(index, READERS.real, { ...ask, guides })))],
    ...(ask.limit === 0 || ask.regex ? [] : [[ask, "none", safe(() => whole(core.query(index, READERS.none, { ...ask, guides })))]]),
  ]);
  // the scope is long and the same for every ask of one reader: keep it once per reader
  const scopes: Record<string, string> = {};
  for (const row of out.queries as any[]) {
    const result = row[2];
    if (result.scope === undefined) continue;
    const text = JSON.stringify(result.scope);
    scopes[row[1]] ??= text;
    if (scopes[row[1]] === text) result.scope = "(the scope of this reader)";
  }
  out.queryScopes = [Object.fromEntries(Object.entries(scopes).map(([which, text]) => [which, JSON.parse(text)]))];
  out.catalog = [core.guideCatalog(guides)];

  if (explainer === undefined) return out;

  // anchors.ts: every anchor of the explainer, against the real texts, without text, and with every file
  // moved down by a line
  const hints = core.storedSymbolHints(explainer);
  const sites: any[] = core.collectAnchors(explainer);
  out.sites = sites.map((site) => [site.elementId, site.path, orNull(site.origin), orNull(site.userFields)]);
  out.resolved = sites.map((site) => [
    site.anchor,
    core.describeAnchor(site.anchor),
    ...["real", "none", "shifted"].map((which) => safe(() => core.resolveWith(site.anchor, m, cache(which), explainer.change))),
  ]);
  out.hints = [
    ...new Map(
      sites
        .filter((site) => typeof site.anchor.symbol === "string")
        .map((site) => [`${site.anchor.file}#${site.anchor.symbol}`, [site.anchor.file, site.anchor.symbol, orNull(hints(site.anchor.file, site.anchor.symbol))]]),
    ).values(),
  ];
  out.reresolved = ["real", "none", "shifted"].flatMap((which) =>
    [undefined, ".explainer/index-next.json"].map((indexPath) => {
      const result = core.reresolveExplainer(explainer, m, cache(which), indexPath === undefined ? {} : { indexPath });
      // the explainer is long: its hash stands for it, and the anchors that changed are in `resolved` above
      return [which, orNull(indexPath), core.hashText(JSON.stringify(result.explainer)), result.report];
    }),
  );
  // the second pass over the shifted texts: what moved is now where the explainer says
  const once = core.reresolveExplainer(explainer, m, cache("shifted")).explainer;
  const twice = core.reresolveExplainer(once, m, cache("shifted"));
  out.settled = [[core.hashText(JSON.stringify(twice.explainer)), twice.report]];

  // review.ts: the files and fingerprints of scopes over the explainer, and records checked against them
  const ids: string[] = [
    ...(explainer.concepts ?? []).slice(0, 2).map((c: any) => c.id),
    ...(explainer.views ?? []).slice(0, 1).map((v: any) => v.id),
    ...(explainer.tours ?? []).slice(0, 1).map((t: any) => t.id),
    ...(explainer.nodes ?? []).slice(0, 1).map((n: any) => n.id),
    ...(explainer.edges ?? []).slice(0, 1).map((e: any) => e.id),
  ];
  const reviewScopes: any[] = [
    { content: "all", source: "anchored" },
    { content: "all", source: "repository" },
    { content: "all", source: "anchored", files: (sample(index.files, 3) as any[]).map((f) => f.path) },
    { content: ids, source: "anchored" },
    ...ids.map((id) => ({ content: [id], source: "anchored" })),
    { content: ids.slice(0, 1), source: "repository" },
    { content: ["concept:not-there"], source: "anchored" },
  ];
  out.fingerprints = reviewScopes.map((scope) => [
    scope,
    safe(() => core.reviewSourceFiles(scope, m)),
    ...["real", "none", "shifted"].map((which) => safe(() => core.reviewFingerprint(explainer, m, cache(which), scope))),
  ]);
  out.checks = reviewScopes.slice(0, 5).flatMap((scope) => {
    const fingerprint: any = safe(() => core.reviewFingerprint(explainer, m, cache("real"), scope));
    if (fingerprint.throws !== undefined) return [];
    const review = {
      reviewer: "Alex (self-reported)",
      reviewedAt: "2026-10-04T12:00:00Z",
      scope,
      omissions: [],
      fingerprint,
      sourceCommit: index.commit,
    };
    return ["real", "none", "shifted"].map((which) => [
      review,
      which,
      safe(() => core.checkReview({ ...explainer, review }, m, cache(which))),
      safe(() => core.checkReview({ ...explainer, title: `${explainer.title}!`, review }, m, cache(which))),
    ]);
  });
  return out;
}

for (const [name, root, explainerPath] of SOURCE_ROOTS) {
  let indexText: string;
  try {
    indexText = readFileSync(join(out, `${name}.index.json`), "utf8");
  } catch {
    continue; // xpl's own index is only there after a full `regenerate.sh`
  }
  write(`${name}.source.json`, realSource(name, root, explainerPath, JSON.parse(indexText)));
}

// ─── Added with graph.rs, focus.rs, prune.rs, related_files.rs and source_files.rs ──────────────
//
// graph.cases.json   deriveGraph, the view edits and the other exports of graph.ts on small worlds, with what a
//                    file edited by hand can hold
// <name>.graph.json  the same on the real indexes: every graph view of the committed explainer, and views made
//                    here (levels, files, code, types, groups), each with the options the callers pass

const ALL_KINDS: string[] = [...core.EDGE_KINDS];
/** Longer JSON than this is carried as the hash of its text, so the committed files stay small. */
const CARRY_WHOLE = 1200;
const digest = (value: unknown): string => core.hashText(JSON.stringify(value));

/**
 * A value as a golden file carries it: whole when it is short, else `{ digest: [...sizes, hash] }` with the hash
 * of its JSON text. The sizes are the length of a list, or the numbers of nodes, edges, stubs and ghosts of a graph.
 */
function carry(value: any, limit = CARRY_WHOLE): unknown {
  if (value === undefined) return null;
  if (value?.throws !== undefined || JSON.stringify(value).length <= limit) return value;
  if (Array.isArray(value)) return { digest: [value.length, digest(value)] };
  if (Array.isArray(value.nodes) && Array.isArray(value.ghosts))
    return { digest: [value.nodes.length, value.edges.length, value.stubs.length, value.ghosts.length, digest(value)] };
  return { digest: [1, digest(value)] };
}

type Reader = (file: string) => string | undefined;
interface GraphSpec {
  /** Keys put over the view: `{ ...view, ...over }`. */
  over?: Record<string, unknown>;
  /** A view edit applied after `over`: its name and its argument. */
  edit?: [string, unknown];
  edgeKinds?: string[];
  text?: boolean;
}

/** One call of `deriveGraph`: what was passed, the files it read, and the graph. */
function graphRun(base: any, m: any, getText: Reader | undefined, spec: GraphSpec): Record<string, unknown> {
  let view = spec.over === undefined ? base : { ...base, ...spec.over };
  let edited: unknown = null;
  if (spec.edit) {
    const before = view;
    const [op, arg] = spec.edit;
    view = safe(() =>
      op === "expandInPlace"
        ? core.expandInPlace(before, m, new Set(arg as string[]))
        : op === "drillIn"
          ? core.drillIn(before, arg, m)
          : op === "collapse"
            ? core.collapse(before, arg, m)
            : core.expandStub(before, { ghost: arg }),
    );
    edited = view === before ? "same" : carry(view);
  }
  const read = new Set<string>();
  const opts: Record<string, unknown> = {};
  if (spec.edgeKinds) opts.edgeKinds = spec.edgeKinds;
  if (spec.text && getText)
    opts.text = (file: string) => {
      const text = getText(file);
      if (text !== undefined) read.add(file);
      return text;
    };
  const graph = view?.throws !== undefined && spec.edit ? null : carry(safe(() => core.deriveGraph(view, m, opts)));
  // only what was passed: most runs pass little
  return {
    ...(spec.over ? { over: spec.over } : {}),
    ...(spec.edit ? { edit: spec.edit, edited } : {}),
    ...(spec.edgeKinds ? { edgeKinds: spec.edgeKinds } : {}),
    ...(opts.text ? { text: true, read: [...read].sort() } : {}),
    graph,
  };
}

const STUB_POLICIES = [
  { mode: "all" },
  { mode: "top" },
  { mode: "top", max: 0 },
  { mode: "top", max: 1 },
  { mode: "top", max: 3 },
  { mode: "all", max: 2 },
  { mode: "none" },
];
const KIND_SETS = [["calls"], ["imports", "references"], ["references", "reads", "writes", "extends"], []];
const EXCLUDES = [
  ["**/*_test.go", "**/test/**", "**/tests/**", "**/*.test.*", "**/test_*.py", "test/**", "tests/**"],
  ["**"],
  ["src/**"],
  [],
];

/**
 * The calls of `deriveGraph` for one view. The first six are the shapes its callers use: lint, readiness and
 * the CLI pass the view; the viewer adds the text; `xpl status` and the user edits show what is hidden; a
 * snapshot has no stubs. `full` adds every stub policy, edge kinds, excluded files, box texts, hidden ids,
 * boxes opened in place, and the view edits.
 */
function graphRuns(base: any, m: any, getText: Reader | undefined, index: any, full: boolean): unknown[] {
  const runs: unknown[] = [];
  const run = (spec: GraphSpec = {}) => runs.push(graphRun(base, m, getText, spec));
  const everything = { edgeKinds: ALL_KINDS, stubs: { mode: "all" }, hidden: [] };
  run();
  run({ text: true });
  run({ over: { hidden: [] } });
  run({ over: { stubs: { mode: "none" } }, text: true });
  run({ edgeKinds: ALL_KINDS });
  run({ over: everything, text: true });
  const all = safe(() => core.deriveGraph({ ...base, ...everything }, m));
  if (!full || all.throws !== undefined) return runs;

  for (const stubs of STUB_POLICIES) {
    run({ over: { stubs, hidden: [] } });
    run({ over: { stubs, hidden: [], edgeKinds: ALL_KINDS } });
  }
  for (const edgeKinds of KIND_SETS) {
    run({ edgeKinds });
    run({ over: { edgeKinds, stubs: { mode: "all" } } });
  }
  const firstFile: string | undefined = index.files[0]?.path;
  const excludes = [...EXCLUDES, ...(firstFile === undefined ? [] : [[firstFile], [`${firstFile.split("/")[0]}/**`]])];
  for (const excludeFiles of excludes) {
    run({ over: { excludeFiles } });
    run({ over: { ...everything, excludeFiles } });
  }
  run({ over: { boxText: "members" } });
  run({ over: { boxText: "members" }, text: true });
  run({ over: { ...everything, boxText: "members" }, text: true });
  run({ over: { boxText: "members", edgeKinds: ["references", "calls"], stubs: { mode: "top", max: 2 } }, text: true });
  run({ over: { boxText: "summary" } });

  const nodeIds: string[] = all.nodes.map((n: any) => n.id);
  const hiddenSets: string[][] = [
    nodeIds.slice(0, 1),
    nodeIds.filter((_, i) => i % 2 === 1),
    all.nodes.filter((n: any) => n.container).map((n: any) => n.id),
    [all.edges[0]?.id, all.stubs[0]?.id, all.ghosts[0]?.id, "ghost:more:out", "nope"].filter((id) => id !== undefined),
    [all.edges.at(-1)?.id, all.stubs.at(-1)?.ghost, nodeIds.at(-1)].filter((id) => id !== undefined),
  ];
  for (const hidden of hiddenSets) {
    run({ over: { hidden } });
    run({ over: { edgeKinds: ALL_KINDS, stubs: { mode: "top", max: 2 }, hidden, boxText: "members" }, text: true });
  }

  const expandable: string[] = all.nodes.filter((n: any) => n.expandable).map((n: any) => n.id);
  for (const ids of [...sample(expandable, 4).map((id) => [id]), expandable, ["nope"], []]) {
    run({ edit: ["expandInPlace", ids], text: true });
    run({ over: everything, edit: ["expandInPlace", ids] });
  }
  const top = core.deriveGraph({ ...base, edgeKinds: ALL_KINDS, stubs: { mode: "top", max: 2 }, hidden: [] }, m);
  const ghosts: string[] = [...new Set<string>([...all.stubs, ...top.stubs].map((s: any) => s.ghost))];
  for (const id of [...sample(nodeIds, 5), ...sample(ghosts, 4), "repo", "nope"]) {
    run({ edit: ["drillIn", id] });
    run({ over: everything, edit: ["drillIn", id], text: true });
  }
  const containers: string[] = all.nodes.filter((n: any) => n.container).map((n: any) => n.id);
  for (const id of [...sample(containers, 4), ...nodeIds.slice(0, 1), "repo", "nope"]) {
    run({ edit: ["collapse", id] });
    run({ over: everything, edit: ["collapse", id] });
  }
  const folded = top.stubs.map((s: any) => s.ghost).filter((ghost: string) => core.isFoldedGhostKey(ghost));
  for (const ghost of [...sample(ghosts, 4), ...sample(folded, 2), ...nodeIds.slice(0, 1), "more:in"]) {
    run({ edit: ["expandStub", ghost] });
    run({ over: everything, edit: ["expandStub", ghost] });
  }
  return runs;
}

const UNKNOWN_ELEMENTS = ["nope", "", "file:nope.ts", "sym:nope.ts#x", "dir:nope", "grp:nope", "ghost:x", "edge:x"];

/** The other exports of graph.ts, asked about a sample of the elements of a model. */
function graphAnswers(explainer: any, index: any, m: any, views: any[], max: number): Record<string, unknown> {
  const dirs = new Set<string>();
  for (const file of index.files) {
    const parts = file.path.split("/");
    for (let i = 1; i < parts.length; i++) dirs.add(`dir:${parts.slice(0, i).join("/")}`);
  }
  const groups: string[] = (Array.isArray(explainer.nodes) ? explainer.nodes : [])
    .map((n: any) => n?.id)
    .filter((id: unknown) => typeof id === "string");
  const elements: string[] = [
    "repo",
    ...sample([...dirs].sort(), max),
    ...sample(index.files.map((f: any) => `file:${f.path}`), max),
    ...sample(index.symbols.map((s: any) => `sym:${s.id}`), max),
    ...groups,
    ...UNKNOWN_ELEMENTS,
  ];
  const refAt = new Map<unknown, number>(index.refs.map((ref: unknown, i: number) => [ref, i]));
  const ends = [
    ...sample(elements.filter((id) => id.startsWith("file:")), 5),
    ...sample(elements.filter((id) => id.startsWith("sym:")), 5),
    ...sample(elements.filter((id) => id.startsWith("dir:")), 2),
    ...sample(groups, 3),
    "repo",
    "nope",
  ];
  const stored: any[] = (Array.isArray(explainer.edges) ? explainer.edges : []).filter(
    (e: any) => typeof e?.from === "string" && typeof e?.to === "string",
  );
  const vias: [string, string, string[]][] = [
    ...stored.map((e): [string, string, string[]] => [
      e.from,
      e.to,
      (Array.isArray(e.via) ? e.via : []).filter((id: unknown) => typeof id === "string"),
    ]),
    ...(ends.length >= 3 ? ([[ends[0]!, ends[1]!, [ends[2]!]], [ends[0]!, ends[0]!, []], [ends[1]!, ends[2]!, ["nope", ends[0]!]]] as [string, string, string[]][]) : []),
  ];
  const refSets: number[][] = [
    [],
    index.refs.map((_: unknown, i: number) => i),
    sample(index.refs.map((_: unknown, i: number) => i), 7),
    index.refs.map((_: unknown, i: number) => i).reverse().slice(0, 120),
    ...["call", "import", "type-ref", "read", "write", "extends", "implements"].map((kind) =>
      index.refs.flatMap((ref: any, i: number) => (ref.kind === kind ? [i] : [])).slice(0, 300),
    ),
  ];
  const scopes: Record<string, unknown>[] = [];
  for (const root of [undefined, "repo", ...sample([...dirs].sort(), 4), ...ends.slice(0, 3), ...sample(groups, 2), "nope"])
    for (const depth of [undefined, 0, 1, 2, 3, 2.7, -1, 40]) scopes.push({ ...(root === undefined ? {} : { root }), ...(depth === undefined ? {} : { depth }) });
  return {
    repr: views.flatMap((view, n) =>
      Array.isArray(view?.include)
        ? [[n, sample(elements, max * 2).map((id) => [id, safe(() => orNull(core.repr(id, view.include.filter((x: unknown) => typeof x === "string"), m)))])]]
        : [],
    ),
    hopRefs: ends.flatMap((a) =>
      ends.map((b) => [a, b, safe(() => carry(core.hopRefs(m, a, b).map((ref: unknown) => refAt.get(ref))))]),
    ),
    via: vias.map(([from, to, via]) => [
      from,
      to,
      via,
      core.viaHops({ from, to, via }),
      safe(() => carry(core.viaAnchors({ from, to, via }, m))),
    ]),
    anchors: refSets.map((set) => [
      set.length > 400 ? "all" : set,
      carry(core.derivedEdgeAnchors(set.map((i) => index.refs[i]), m.index)),
    ]),
    drillChildren: elements.map((id) => [id, safe(() => carry(core.drillChildren(m, id)))]),
    singleChildChain: elements.map((id) => [id, safe(() => core.singleChildChain(m, id))]),
    defaultInclude: scopes.map((scope) => [scope, safe(() => carry(core.defaultInclude(scope, m)))]),
  };
}

const madeView = (name: string, include: string[], over: Record<string, unknown> = {}) => ({
  id: `view:made-${name}`,
  type: "graph",
  title: name,
  scope: { root: "repo", depth: 1 },
  include,
  provenance: { origin: "llm" },
  ...over,
});

/** Views over a real index that show more than the committed ones: each level, files, code, types, groups. */
function madeViews(explainer: any, index: any, m: any): any[] {
  const files: string[] = index.files.map((f: any) => `file:${f.path}`);
  const dirs = new Set<string>();
  for (const file of index.files) {
    const parts = file.path.split("/");
    for (let i = 1; i < parts.length; i++) dirs.add(`dir:${parts.slice(0, i).join("/")}`);
  }
  const symbolsIn = new Map<string, string[]>();
  const childrenOf = new Map<string, string[]>();
  for (const s of index.symbols) {
    symbolsIn.set(s.file, [...(symbolsIn.get(s.file) ?? []), `sym:${s.id}`]);
    if (s.parent) childrenOf.set(s.parent, [...(childrenOf.get(s.parent) ?? []), `sym:${s.id}`]);
  }
  const busiest = [...symbolsIn].sort((a, b) => b[1].length - a[1].length || (a[0] < b[0] ? -1 : 1)).slice(0, 4);
  const types = index.symbols.filter((s: any) => ["class", "interface", "type", "enum"].includes(s.kind));
  const groups: string[] = (Array.isArray(explainer.nodes) ? explainer.nodes : [])
    .filter((n: any) => n?.kind === "group" && typeof n.id === "string")
    .map((n: any) => n.id);
  return [
    ...[0, 1, 2, 3].map((depth) => madeView(`depth-${depth}`, core.defaultInclude({ root: "repo", depth }, m))),
    madeView("files", files),
    madeView("dirs-and-files", [...sample([...dirs].sort(), 30), ...sample(files, 40)]),
    madeView("code", busiest.flatMap(([file, symbols]) => [`file:${file}`, ...symbols])),
    madeView(
      "types",
      sample(types, 40).flatMap((t: any) => [`sym:${t.id}`, ...(childrenOf.get(t.id) ?? [])]),
      { boxText: "members", edgeKinds: ["references", "extends", "implements"] },
    ),
    madeView("groups", [...groups, ...sample(files, 12)]),
    madeView("groups-open", [...groups, ...groups.flatMap((g) => m.members(g)), ...sample(files, 6)]),
  ];
}

/**
 * Puts the keys of every reference site in the order the indexer writes them. The test helpers write
 * `startLine, endLine, startCol, endCol`, and TypeScript hands the site on as the range of a derived anchor,
 * so the order would show in the text of a graph.
 */
function indexerSites(index: any): void {
  for (const ref of index.refs) {
    const { startLine, startCol, endLine, endCol, ...rest } = ref.site;
    for (const key of Object.keys(ref.site)) delete ref.site[key];
    Object.assign(ref.site, { startLine }, startCol === undefined ? {} : { startCol }, { endLine }, endCol === undefined ? {} : { endCol }, rest);
  }
}

/** A world of the test helpers with an explainer over it, as a golden file carries it. */
function graphWorld(name: string, world: any, explainer: any, views: any[], full = true): Record<string, unknown> {
  indexerSites(world.index);
  const m = new core.ExplainerModel(explainer, world.model);
  const getText: Reader = (file) => world.texts[file];
  return {
    name,
    index: world.index,
    explainer,
    texts: world.texts,
    views,
    runs: views.map((view) => graphRuns(view, m, getText, world.index, full)),
    ...graphAnswers(explainer, world.index, m, views, 30),
  };
}

/** The job runner of the test helpers with groups in groups, boxes that open views and every kind of stored edge. */
function richWorld(): Record<string, unknown> {
  const { jobrunner, JOBRUNNER, emptyExplainer, graphView, group, edge } = helpers;
  const world = jobrunner({
    refs: [
      ...JOBRUNNER.refs,
      { from: "src/runner.ts#Runner.dispatch", to: "src/runner.ts#Runner.dispatch", line: 50 },
      { from: "src/queue.ts#Queue.requeue", to: "src/queue.ts#Queue.pop", line: 20 },
      { from: "src/runner.ts#Runner.dispatch", to: "config/default.yaml#retry.maxRetries", line: 74, kind: "read" },
      { from: "src/runner.ts#Runner.log", to: "src/metrics.ts#onJobCompleted", line: 91, resolution: "heuristic" },
      { from: "src/runner.ts#Runner.log", to: "src/metrics.ts#onJobCompleted", line: 92 },
      { from: "test/retry.test.ts#", to: "src/runner.ts#backoffDelay", line: 4 },
      { from: "test/retry.test.ts#", to: "src/runner.ts#Runner", line: 2, kind: "import" },
      { from: "src/worker.ts#Worker", to: "src/runner.ts#Runner", line: 1, kind: "extends" },
      { from: "src/queue.ts#Queue", to: "src/worker.ts#Worker", line: 1, kind: "implements" },
      { from: "src/metrics.ts#onJobCompleted", to: "src/nowhere.ts#gone", line: 6 },
    ],
  });
  const DISPATCH = "sym:src/runner.ts#Runner.dispatch";
  const F = (name: string) => `file:src/${name}.ts`;
  const a = (file: string, line: number) => helpers.anchor(world, { file, span: { from: line - 1, to: line - 1 }, role: "usage" });
  const nodes = [
    group("grp:core", [F("runner"), F("queue")], { role: "service", tech: "TypeScript", opens: "view:inside-core", summary: "Runs the jobs." }),
    group("grp:infra", [F("metrics"), "dir:src/util"], { role: "database", opens: "view:nope" }),
    group("grp:outer", ["grp:core", F("worker")], { opens: "view:system", summary: "" }),
    group("grp:m1", ["grp:m2", "file:config/default.yaml"]),
    group("grp:m2", ["grp:m1", "file:test/retry.test.ts"]),
    group("grp:empty", []),
    group("grp:idea", [], { sketch: true, summary: "Not built yet." }),
    group("grp:methods", [DISPATCH, "sym:src/queue.ts#Queue.pop"], { opens: "view:flow" }),
  ];
  const edges = [
    edge("edge:calls:file:src/runner.ts->file:src/queue.ts", F("runner"), F("queue"), [a("src/runner.ts", 46)], {
      kind: "calls",
      label: "takes jobs from",
      summary: "The runner pops, requeues and acks.",
    }),
    edge("edge:calls:grp:core->file:src/worker.ts", "grp:core", F("worker"), [], { kind: "calls", label: "", summary: "" }),
    edge("edge:a", DISPATCH, "sym:src/queue.ts#Queue.pop", [a("src/runner.ts", 46)], { kind: "calls", label: "pops" }),
    edge("edge:b", "sym:src/runner.ts#Runner.start", "sym:src/queue.ts#Queue.requeue", [a("src/runner.ts", 22)], { kind: "calls", label: "pops" }),
    edge("edge:c", "sym:src/runner.ts#Runner.stop", "sym:src/queue.ts#Queue.ack", [], { kind: "calls", label: "other", summary: "Stops." }),
    edge("edge:d", F("runner"), F("metrics"), [], { kind: "emits", via: [F("worker"), "grp:nope", "sym:src/util/sleep.ts#sleep"] }),
    edge("edge:e", DISPATCH, DISPATCH, [], { kind: "calls", label: "retries" }),
    edge("edge:f", "grp:core", "file:test/retry.test.ts", [], { kind: "reads", provenance: { origin: "user" } }),
    edge("edge:g", F("worker"), F("runner"), [], { kind: "reads", summary: "Only a summary.", provenance: undefined }),
    edge("edge:h", F("metrics"), F("metrics"), [], { kind: "writes" }),
    edge("edge:i", "sym:src/metrics.ts#onJobCompleted", "file:config/default.yaml", [], { kind: "reads", via: ["grp:m1"] }),
    edge("edge:j", "grp:m1", "grp:core", [a("src/queue.ts", 3)], { kind: "configures" }),
    edge("edge:k", "sym:src/worker.ts#Worker.run", "sym:src/metrics.ts#onJobCompleted", [], { kind: "emits", via: [] }),
    edge("edge:a", F("runner"), F("worker"), [], { label: "a second edge:a" }),
    edge("edge:lost", "file:nope.ts", F("worker")),
  ];
  const view = (id: string, include: string[], over: Record<string, unknown> = {}) => graphView(`view:${id}`, include, over);
  const views = [
    view("system", ["grp:core", "grp:infra", F("worker"), "grp:idea", "grp:empty"]),
    view("inside-core", [F("runner"), F("queue"), "sym:src/runner.ts#Runner", DISPATCH], { boxText: "summary" }),
    view("outer", ["grp:outer", "grp:core", F("runner"), "grp:m1", "grp:m2", "grp:methods"], { hidden: ["grp:core"] }),
    view("code", [DISPATCH, "sym:src/runner.ts#Runner.start", "sym:src/queue.ts#Queue", "sym:src/queue.ts#Queue.pop", "sym:src/worker.ts#Worker.run", F("metrics")], {
      edgeKinds: ["calls", "imports", "references"],
      excludeFiles: ["src/util/**", "src/metrics.ts"],
      stubs: { mode: "top", max: 3 },
    }),
    view("levels", ["repo", "dir:src", F("runner"), "sym:src/runner.ts#Runner", DISPATCH, "dir:config", "file:config/default.yaml", "sym:config/default.yaml#retry"], {
      boxText: "members",
      hidden: ["dir:src", "ghost:file:src/queue.ts"],
    }),
    view("methods", ["grp:methods", "sym:src/queue.ts#Queue.requeue", "file:test/retry.test.ts"], { stubs: { mode: "all" } }),
    view("everything", [
      "repo",
      ...[...new Set(world.index.files.flatMap((f: any) => f.path.split("/").slice(0, -1).map((_: string, i: number, parts: string[]) => `dir:${parts.slice(0, i + 1).join("/")}`)))],
      ...world.index.files.map((f: any) => `file:${f.path}`),
      ...world.index.symbols.map((s: any) => `sym:${s.id}`),
      ...nodes.map((n: any) => n.id),
    ]),
    { id: "view:flow", type: "sequence", title: "flow", scope: { root: "repo", depth: 1 }, participants: [], steps: [], provenance: { origin: "llm" } },
  ];
  return graphWorld("rich", world, emptyExplainer({ nodes, edges, views }), views.slice(0, -1));
}

/** Declaration lines of every shape, each the line of one field of a type: what a row of a data model shows. */
const MEMBER_LINES = [
  "  NAME: number;",
  "  NAME?: string",
  "  NAME!: Worker;",
  "  readonly NAME: Worker[] = [];",
  "  private NAME: Map<string, Worker> = new Map();",
  "  NAME: (w: Worker) => void;",
  "  NAME: Array<(worker: Worker) => void>;",
  "  NAME: Options['baseUrl'];",
  "  NAME: Options[\"retry\"] | Worker;",
  "  NAME: Worker | undefined; // the worker",
  "  NAME = 0;",
  "  NAME = new Worker();",
  "  NAME: int = 0",
  "  NAME: Optional[Worker] = None  # a comment",
  "  NAME: Callable[[Worker], None]",
  "  NAME: Callable[[Worker, Callable[[int], Worker]], Worker]",
  "  NAME: dict[str, Worker]",
  "\tNAME int // note",
  "\tNAME *Worker `json:\"worker\"`",
  "\tNAME []Worker",
  "\tNAME map[string]*Worker",
  "\tNAME func(w *Worker) error",
  "\tNAME func(w *Worker) (int, error)",
  "\tNAME chan<- Worker",
  "  NAME",
  "  NAME;",
  "  NAME,",
  "  NAME: { a: Worker };",
  "  NAME: =>;",
  "  NAME: Worker = makeWorker(() => 1);",
  "  NAME: (a: number) => Worker;",
  "  NAME: () => (w: Worker) => Options;",
  "  static NAME: typeof Worker;",
  "  xNAME: number; NAME_2: string; NAME: Worker;",
  "  $NAME: number; NAME : Worker ;",
  "  NAME: Worker ;",
  "  NAME﻿: Worker;",
  "  NAME: Worker;\r",
  "  NAME: Record<string, Options['hooks'][number]>;",
  "  NAME: Worker[0];",
  "  NAME: Worker[];",
  "  NAME: Worker [ 'x' ];",
  "  NAME: Promise<Worker>, other",
  "  NAME: Worker =>x",
  "  NAME:Worker=1",
  "  NAME: string // é😀 Worker",
  "",
  "  other: number;",
  "  NAME: a.b.Worker<T>[] => c",
  "  NAME: func (a) (b)",
  "export const NAME = { run() {} };",
  "  const NAME = 1;",
  "declare const NAME: Worker;",
  "export declare const NAME: Worker;",
  "export  const\tNAME = 1;",
  "constNAME = 1; const",
  "let NAME = 1; // const NAME",
  "export default const NAME",
];

/** One type whose fields are declared by `MEMBER_LINES`, each with a reference to two other types. */
function memberWorld(): Record<string, unknown> {
  const names = MEMBER_LINES.map((_, i) => `f${i}`);
  const lines = ["class Model {", ...MEMBER_LINES.map((line, i) => line.replaceAll("NAME", names[i]!)), "}", "class Worker {}", "interface Options {}", "const top = 1;", "let low = 2;"];
  const end = MEMBER_LINES.length + 2;
  const world = helpers.makeWorld({
    files: [{ path: "m.ts", text: lines.join("\n") }, { path: "none.ts", lines: 4 }],
    symbols: [
      { id: "m.ts#Model", kind: "class", start: 1, end },
      ...names.map((name, i) => ({ id: `m.ts#Model.${name}`, kind: "variable", start: i + 2, end: i + 2 })),
      { id: "m.ts#Worker", kind: "class", start: end + 1, end: end + 1 },
      { id: "m.ts#Options", kind: "interface", start: end + 2, end: end + 2 },
      { id: "m.ts#top", kind: "variable", start: end + 3, end: end + 3 },
      { id: "m.ts#low", kind: "variable", start: end + 4, end: end + 4 },
      { id: "m.ts#far", kind: "variable", start: 900, end: 900 },
      { id: "none.ts#Bare", kind: "type", start: 1, end: 3 },
      { id: "none.ts#Bare.x", kind: "variable", start: 2, end: 2 },
    ],
    refs: names.flatMap((name, i) => [
      { from: `m.ts#Model.${name}`, to: "m.ts#Worker", line: i + 2, kind: "type-ref" },
      { from: `m.ts#Model.${name}`, to: "m.ts#Options", line: i + 2, kind: "type-ref" },
    ]),
  });
  // the text of none.ts is not there: its rows show no type
  delete world.texts["none.ts"];
  const view = (id: string, include: string[], over: Record<string, unknown> = {}) =>
    helpers.graphView(`view:${id}`, include, { boxText: "members", edgeKinds: ["references"], ...over });
  const fields = names.map((name) => `sym:m.ts#Model.${name}`);
  const others = ["sym:m.ts#Worker", "sym:m.ts#Options", "sym:m.ts#top", "sym:m.ts#low", "sym:m.ts#far", "sym:none.ts#Bare", "sym:none.ts#Bare.x"];
  const views = [
    view("table", ["sym:m.ts#Model", ...fields, ...others]),
    view("folded", ["sym:m.ts#Model", ...others]),
    view("in-file", ["file:m.ts", "sym:m.ts#Model", ...fields.slice(0, 9), ...others]),
    view("plain", ["sym:m.ts#Model", ...fields, ...others], { boxText: undefined }),
    view("some-hidden", ["sym:m.ts#Model", ...fields, ...others], { hidden: fields.slice(0, 20) }),
  ];
  return graphWorld("members", world, helpers.emptyExplainer({ views }), views, false);
}

/** Calls through an interface: one implementation, two, one of them in a test file, a heuristic one. */
function dispatchWorld(): Record<string, unknown> {
  const world = helpers.makeWorld({
    files: [
      { path: "app/run.go", lines: 40, language: "go" },
      { path: "queue/queue.go", lines: 40, language: "go" },
      { path: "queue/memory.go", lines: 40, language: "go" },
      { path: "queue/memory_test.go", lines: 40, language: "go" },
      { path: "store/store.go", lines: 40, language: "go" },
      { path: "store/disk.go", lines: 40, language: "go" },
      { path: "store/cloud.go", lines: 40, language: "go" },
    ],
    symbols: [
      { id: "app/run.go#Run", kind: "function", start: 1, end: 30 },
      { id: "app/run.go#Queue", kind: "interface", start: 31, end: 36 },
      { id: "app/run.go#Queue.Pop", kind: "method", start: 32, end: 32 },
      { id: "app/run.go#Queue.Push", kind: "method", start: 33, end: 33 },
      { id: "queue/queue.go#Store", kind: "interface", start: 1, end: 9 },
      { id: "queue/queue.go#Store.Save", kind: "method", start: 2, end: 2 },
      { id: "queue/memory.go#Memory", kind: "class", start: 1, end: 30 },
      { id: "queue/memory.go#Memory.Pop", kind: "method", start: 5, end: 9 },
      { id: "queue/memory.go#Memory.Push", kind: "method", start: 10, end: 14 },
      { id: "queue/memory_test.go#Fake", kind: "class", start: 1, end: 30 },
      { id: "queue/memory_test.go#Fake.Pop", kind: "method", start: 5, end: 9 },
      { id: "queue/memory_test.go#Fake.Push", kind: "method", start: 10, end: 14 },
      { id: "store/disk.go#Disk", kind: "class", start: 1, end: 30 },
      { id: "store/disk.go#Disk.Save", kind: "method", start: 5, end: 9 },
      { id: "store/cloud.go#Cloud", kind: "class", start: 1, end: 30 },
      { id: "store/cloud.go#Cloud.Save", kind: "method", start: 5, end: 9 },
      { id: "store/store.go#Base", kind: "class", start: 1, end: 9 },
    ],
    refs: [
      { from: "app/run.go#Run", to: "app/run.go#Queue.Pop", line: 4 },
      { from: "app/run.go#Run", to: "app/run.go#Queue.Pop", line: 5, resolution: "heuristic" },
      { from: "app/run.go#Run", to: "app/run.go#Queue.Push", line: 6 },
      { from: "app/run.go#Run", to: "queue/queue.go#Store.Save", line: 7 },
      { from: "queue/memory.go#Memory.Push", to: "queue/queue.go#Store.Save", line: 11 },
      { from: "queue/memory.go#Memory", to: "app/run.go#Queue", line: 1, kind: "implements" },
      { from: "queue/memory_test.go#Fake", to: "app/run.go#Queue", line: 1, kind: "implements", resolution: "heuristic" },
      { from: "store/disk.go#Disk", to: "queue/queue.go#Store", line: 1, kind: "implements" },
      { from: "store/cloud.go#Cloud", to: "queue/queue.go#Store", line: 1, kind: "implements" },
      { from: "store/disk.go#Disk", to: "store/store.go#Base", line: 2, kind: "extends" },
      { from: "queue/queue.go#Store", to: "app/run.go#Queue", line: 3, kind: "extends" },
    ],
  });
  const view = (id: string, include: string[], over: Record<string, unknown> = {}) => helpers.graphView(`view:${id}`, include, over);
  const files = world.index.files.map((f: any) => `file:${f.path}`);
  const views = [
    view("files", files),
    view("dirs", ["dir:app", "dir:queue", "dir:store"]),
    view("no-tests", files, { excludeFiles: ["**/*_test.go"] }),
    view("no-memory", files, { excludeFiles: ["queue/memory.go"] }),
    view("symbols", world.index.symbols.map((s: any) => `sym:${s.id}`)),
    view("caller-only", ["sym:app/run.go#Run", "file:queue/memory.go", "sym:queue/memory.go#Memory.Pop"]),
    view("types", ["sym:app/run.go#Queue", "sym:queue/queue.go#Store", "sym:store/disk.go#Disk", "file:store/store.go", "file:queue/memory.go"], { edgeKinds: ALL_KINDS }),
  ];
  return graphWorld("dispatch", world, helpers.emptyExplainer({ views }), views);
}

const LOOSE_REFS = [
  ["src/a.ts#A.run", "src/a.ts#helper", "call", 4],
  ["src/a.ts#A.run", "src/lib/b.go#B.Do", "call", 5],
  ["src/a.ts#helper", "src/a.ts#A.count", "read", 33],
  ["top.rb#Top.self.run", "src/a.ts#A", "type-ref", 3],
  ["src/lib/b.go#", "src/a.ts#A", "import", 1],
  ["top.rb#Far", "top.rb#Lost", "call", 5],
  ["src/a.ts#A.run", "src/a.ts#A.run", "call", 6],
  ["src/lib/b.go#B", "src/a.ts#A", "extends", 2],
].map(([from, to, kind, line]) => ({ from, to, kind, site: { startLine: line, endLine: line }, resolution: "heuristic" }));
const LOOSE_INDEX = { ...SMALL_INDEX, refs: LOOSE_REFS };
const A_TS = "file:src/a.ts";
const looseView = (over: Record<string, unknown> = {}) => ({
  id: "view:v",
  type: "graph",
  title: "v",
  scope: { root: "repo", depth: 1 },
  include: [A_TS, "sym:src/lib/b.go#B", "grp:g"],
  provenance: { origin: "llm" },
  ...over,
});
const looseEdge = (id: unknown, over: Record<string, unknown> = {}) => ({
  id,
  from: A_TS,
  to: "sym:src/lib/b.go#B",
  kind: "emits",
  label: "e",
  anchors: [],
  provenance: { origin: "llm" },
  ...over,
});

/** Views and explainers that validation rejects: `xpl lint` derives them all the same. Each is `[what, view, parts]`. */
function looseGraphs(): [string, unknown, Record<string, unknown>][] {
  const base = { nodes: [grp("grp:g", { members: ["file:top.rb"] })] };
  const cases: [string, unknown, Record<string, unknown>][] = [["a valid view", looseView(), base]];
  for (const view of [null, 5, [], "x", {}, true, { include: [A_TS] }])
    cases.push([`the view is ${JSON.stringify(view)}`, view, base]);
  for (const edgeKinds of [5, true, false, {}, 0, 1.5, -2, "calls", "", null, ["calls", 5, "nope", "imports", null], []])
    cases.push([`edgeKinds ${JSON.stringify(edgeKinds)}`, looseView({ edgeKinds }), base]);
  for (const include of [null, 5, A_TS, {}, [5, null, A_TS, A_TS, "nope", ["x"], { id: A_TS }, "sym:top.rb#Far"]])
    cases.push([`include ${JSON.stringify(include)}`, looseView({ include }), base]);
  for (const hidden of [5, A_TS, [5, A_TS, null], {}, null])
    cases.push([`hidden ${JSON.stringify(hidden)}`, looseView({ hidden }), base]);
  for (const stubs of [5, "all", { mode: 5 }, { max: -1 }, { mode: "all", max: "2" }, null, []])
    cases.push([`stubs ${JSON.stringify(stubs)}`, looseView({ stubs }), base]);
  for (const boxText of [5, "members", "summary", "nope", null, ["members"]])
    cases.push([`boxText ${JSON.stringify(boxText)}`, looseView({ boxText, include: [A_TS, "sym:src/a.ts#A", "sym:src/a.ts#A.count", "grp:g"], edgeKinds: ALL_KINDS }), base]);
  for (const excludeFiles of [5, "**", ["**"], [5, "src/**"], {}, null, [null], ["src/lib/**", "top.rb"]])
    cases.push([`excludeFiles ${JSON.stringify(excludeFiles)}`, looseView({ excludeFiles }), base]);

  const ends: unknown[] = [5, true, {}, null, undefined, [A_TS], [], "nope", "", "grp:nope", "edge:x", 0];
  for (const end of ends) {
    cases.push([`an edge from ${JSON.stringify(end)}`, looseView(), { ...base, edges: [looseEdge("edge:x", { from: end })] }]);
    cases.push([`an edge to ${JSON.stringify(end)}`, looseView(), { ...base, edges: [looseEdge("edge:x", { to: end })] }]);
    cases.push([`an edge with via from ${JSON.stringify(end)}`, looseView(), { ...base, edges: [looseEdge("edge:x", { from: end, via: ["file:top.rb"] })] }]);
    cases.push([`an edge with via to ${JSON.stringify(end)}`, looseView(), { ...base, edges: [looseEdge("edge:x", { to: end, via: ["file:top.rb"] })] }]);
  }
  cases.push(["both ends are wrong: the first one decides", looseView(), { ...base, edges: [looseEdge("edge:x", { from: "nope", to: 5 })] }]);
  cases.push(["both ends are wrong: the first one throws", looseView(), { ...base, edges: [looseEdge("edge:x", { from: 5, to: null })] }]);
  for (const id of [5, null, undefined, {}, "", "edge:x"])
    cases.push([`an edge with the id ${JSON.stringify(id)}`, looseView(), { ...base, edges: [looseEdge(id), looseEdge("edge:x", { label: "second" }), looseEdge(id, { label: "third" })] }]);
  const fields: [string, unknown[]][] = [
    ["kind", [5, "nope", undefined, null, "calls", "", {}]],
    ["label", [5, true, {}, [], 0, "", null, undefined, ["a", "b"], 1.5, false]],
    ["summary", [5, true, {}, [], 0, "", null, undefined]],
    ["anchors", [5, "x", {}, null, undefined, [5, null, "x", { file: "src/a.ts" }, { file: 5, role: "nope" }]]],
    ["via", [5, "x", {}, null, [], [5, "file:top.rb", "nope", null, "file:top.rb"], ["grp:g"]]],
    ["provenance", [5, { origin: 5 }, null, undefined, { origin: "user" }, { origin: "static" }, "llm"]],
  ];
  for (const [field, values] of fields)
    for (const value of values) {
      const what = `an edge with ${field} ${JSON.stringify(value)}`;
      cases.push([what, looseView(), { ...base, edges: [looseEdge("edge:x", { [field]: value })] }]);
      // lifted to the group and the file, next to a second one
      cases.push([
        `${what}, lifted`,
        looseView(),
        {
          ...base,
          edges: [
            looseEdge("edge:x", { from: "sym:src/a.ts#A.run", to: "file:top.rb", [field]: value }),
            looseEdge("edge:y", { from: "sym:src/a.ts#helper", to: "sym:top.rb#Far", [field]: value }),
            looseEdge("edge:z", { from: "sym:src/a.ts#A", to: "sym:top.rb#Lost" }),
          ],
        },
      ]);
      // over a derived edge, and leaving the view
      cases.push([
        `${what}, over a derived edge and as a stub`,
        looseView({ edgeKinds: ALL_KINDS, stubs: { mode: "all" } }),
        {
          ...base,
          edges: [
            looseEdge("edge:calls:file:src/a.ts->sym:src/lib/b.go#B", { [field]: value }),
            looseEdge("edge:out", { to: "sym:src/lib/b.go#B.Do", from: "sym:src/a.ts#helper", [field]: value }),
            looseEdge("edge:in", { from: "sym:src/lib/b.go#B.Do", to: "sym:src/a.ts#helper", [field]: value }),
          ],
        },
      ]);
    }
  const nodeFields: [string, unknown[]][] = [
    ["role", [5, "nope", "service", null, ""]],
    ["tech", [5, "", "Go", null, {}]],
    ["opens", [5, "", "view:v", "view:s", "view:nope", null]],
    ["summary", [5, "", "A summary.", null, true]],
    ["sketch", [true, false, "yes", 1, null]],
    ["members", [5, "file:top.rb", null, [5, "file:top.rb", "grp:g", "nope"]]],
    ["label", [5, "", null]],
    ["parent", ["grp:g", "nope", 5]],
  ];
  for (const [field, values] of nodeFields)
    for (const value of values)
      cases.push([
        `a group with ${field} ${JSON.stringify(value)}`,
        looseView({ boxText: "summary" }),
        { nodes: [grp("grp:g", { members: ["file:top.rb"], [field]: value })], views: [looseView(), seq("view:s", {})] },
      ]);

  // groups whose parents loop: TypeScript overflows its stack where a view reaches one
  const looping = [grp("grp:a", { parent: "grp:b" }), grp("grp:b", { parent: "grp:a" }), grp("grp:g", { members: ["grp:a", "file:top.rb"] }), grp("grp:h", { members: ["grp:g"] }), grp("grp:free", { members: ["sym:top.rb#Far"] })];
  const loops: [string, Record<string, unknown>, unknown[]][] = [
    ["includes a looping group", { include: [A_TS, "grp:a"] }, []],
    ["includes a group that holds one", { include: [A_TS, "grp:g"] }, []],
    ["includes a group that holds one, without stubs", { include: [A_TS, "grp:g"], stubs: { mode: "none" } }, []],
    ["includes a group that holds one, with nothing leaving it", { include: ["grp:g"], edgeKinds: [] }, []],
    ["includes a group that holds one two levels down", { include: ["sym:src/lib/b.go#B", "grp:h"] }, []],
    ["reaches none", { include: [A_TS, "grp:free"] }, []],
    ["has an edge from one", { include: [A_TS, "grp:free"] }, [looseEdge("edge:x", { from: "grp:a" })]],
    ["has an edge to one", { include: [A_TS, "grp:free"] }, [looseEdge("edge:x", { to: "grp:b" })]],
    ["has an edge to one, behind an end that is no node", { include: [A_TS, "grp:free"] }, [looseEdge("edge:x", { from: "nope", to: "grp:b" })]],
    ["has an edge through one", { include: [A_TS, "sym:src/lib/b.go#B"] }, [looseEdge("edge:x", { via: ["grp:b"] })]],
    ["has an edge through one, with an end outside", { include: [A_TS] }, [looseEdge("edge:x", { via: ["grp:b"] })]],
    ["has an edge over a derived one, from one", { include: [A_TS, "sym:src/lib/b.go#B"] }, [looseEdge("edge:calls:file:src/a.ts->sym:src/lib/b.go#B", { from: "grp:a" })]],
    ["hides one", { include: [A_TS, "grp:free"], hidden: ["grp:a"] }, []],
    ["has an edge that leaves the view to one", { include: [A_TS] }, [looseEdge("edge:x", { to: "grp:free" }), looseEdge("edge:y", { to: "grp:g" })]],
  ];
  for (const [what, over, edges] of loops) cases.push([`a view that ${what}`, looseView(over), { nodes: looping, edges }]);
  return cases;
}

/** A graph that carries a value of the file that no typed field can hold: the Rust tests read those whole. */
function passesJunk(graph: any): boolean {
  if (graph.throws !== undefined) return false;
  const text = (value: unknown) => value === undefined || typeof value === "string";
  return (
    graph.edges.some((e: any) => !ALL_KINDS.includes(e.kind) || !text(e.label) || !text(e.summary)) ||
    graph.nodes.some(
      (n: any) =>
        !text(n.label) || !text(n.tech) || !text(n.opens) || !text(n.summary) || !(n.role === undefined || core.NODE_ROLES.includes(n.role)),
    )
  );
}

function looseGraphCases(): unknown[] {
  const im = new core.IndexModel(LOOSE_INDEX);
  return looseGraphs().map(([what, view, parts]) => {
    const m = new core.ExplainerModel(shell(parts), im);
    const derive = (opts: Record<string, unknown>) => {
      const graph = safe(() => core.deriveGraph(view, m, opts));
      return carry(graph, passesJunk(graph) ? 1e9 : CARRY_WHOLE);
    };
    return [what, orNull(view), parts, derive({}), derive({ edgeKinds: ALL_KINDS })];
  });
}

async function graphWorlds(): Promise<unknown[]> {
  const worlds: unknown[] = [richWorld(), memberWorld(), dispatchWorld()];
  for (const made of (await stubWorlds()) as any[]) {
    indexerSites(made.index);
    const im = new core.IndexModel(made.index);
    const m = new core.ExplainerModel(made.explainer, im);
    const views = made.explainer.views.filter((v: any) => v.type === "graph");
    worlds.push({
      name: `stubs: ${made.name}`,
      index: made.index,
      explainer: made.explainer,
      texts: {},
      views,
      runs: views.map((view: any) => graphRuns(view, m, undefined, made.index, true)),
      ...graphAnswers(made.explainer, made.index, m, views, 20),
    });
  }
  return worlds;
}

/**
 * The explainers of `box-text.test.ts` and `sketch.test.ts` as `applyPatch` stores them over the job runner of
 * the test helpers: the Rust tests of graph.rs read them until apply.rs is ported.
 */
function appliedMaps(): unknown[] {
  const w = helpers.jobrunner();
  const apply = (patch: unknown) => core.applyPatch(helpers.emptyExplainer(), patch, w.index, w.getText, { actor: "llm" }).explainer;
  return [
    {
      name: "box-text",
      explainer: apply({
        nodes: [
          { id: "file:src/queue.ts", label: "Job queue", summary: "Holds the jobs waiting to run." },
          { id: "file:src/worker.ts", label: "Worker" },
        ],
        views: [
          { id: "view:cards", type: "graph", title: "The files", include: ["file:src/queue.ts", "file:src/worker.ts"], boxText: "summary" },
          { id: "view:plain", type: "graph", title: "The files", include: ["file:src/queue.ts", "file:src/worker.ts"] },
        ],
      }),
    },
    {
      name: "sketch",
      explainer: apply({
        nodes: [
          { id: "grp:client", label: "Client", role: "person", sketch: true, summary: "Sends jobs." },
          { id: "grp:runner", label: "Job runner", role: "service", sketch: true },
        ],
        edges: [{ id: "edge:submits", from: "grp:client", to: "grp:runner", kind: "custom", label: "submits jobs" }],
        views: [{ id: "view:idea", type: "graph", title: "The idea", include: ["grp:client", "grp:runner"], stubs: { mode: "none" } }],
      }),
    },
  ];
}

write("graph.cases.json", {
  applied: appliedMaps(),
  index: [LOOSE_INDEX],
  // every loose case is `[what, view, parts, graph, graph with every edge kind]`, its explainer `{ ...shell, ...parts }`
  shell: [shell({})],
  loose: looseGraphCases(),
  worlds: await graphWorlds(),
  memberLines: MEMBER_LINES,
});

for (const [name, root, explainerPath] of SOURCE_ROOTS) {
  if (explainerPath === undefined) continue;
  let indexText: string;
  try {
    indexText = readFileSync(join(out, `${name}.index.json`), "utf8");
  } catch {
    continue; // xpl's own index is only there after a full `regenerate.sh`
  }
  const index = JSON.parse(indexText);
  const text = readFileSync(join(repo, explainerPath), "utf8");
  const explainer = JSON.parse(text);
  const m = new core.ExplainerModel(explainer, new core.IndexModel(index));
  const hashes = new Map<string, string>(index.files.map((f: any) => [f.path, f.hash]));
  const texts = new Map<string, string | undefined>();
  // the text of a file as the index saw it: a file that changed since has none
  const getText: Reader = (file) => {
    if (!texts.has(file)) {
      let found: string | undefined;
      try {
        found = readFileSync(join(repo, root, file), "utf8");
      } catch {
        found = undefined;
      }
      texts.set(file, found !== undefined && core.hashText(found) === hashes.get(file) ? found : undefined);
    }
    return texts.get(file);
  };
  const own = explainer.views.filter((v: any) => v.type === "graph");
  const made = madeViews(explainer, index, m);
  // xpl's own index is large: its made views get the callers' shapes, and two of them everything
  const full = (view: any) => name !== "xpl" || ["view:made-depth-1", "view:made-types"].includes(view.id);
  const views = [...own, ...made];
  write(`${name}.graph.json`, {
    explainer: [explainerPath, core.hashText(text)],
    root: [root],
    views,
    runs: views.map((view, n) => graphRuns(view, m, getText, index, n < own.length || full(view))),
    ...graphAnswers(explainer, index, m, views, name === "xpl" ? 60 : 40),
  });
}

// ─── Added with health.rs, live.rs and jobs.rs ──────────────────────────────────────────────────
//
// One block, so that it merges with what other porters add.
//
//   health.cases.json          made-up lines for the secret patterns of health.ts, and small worlds for its
//                              file checks
//   <name>.health.json         the whole health report of `<name>.index.json`, over the files it was built from
//   outside/<name>.*           the same for other repositories of this machine (`regenerate.sh` indexes them;
//                              git ignores the directory, and the tests skip what is not there)
//   live/<fixture>.json        live guides of three fixtures, as `xpl live` and `xpl apply` made them of a
//                              change of the working tree, and what live.ts answers about each
//   live.cases.json            the functions of live.ts that need no guide, and explainers with malformed
//                              entries over the small world of live.test.ts
//   jobs.cases.json            the revision packets `xpl revise --json` prints, and the ledger entry of a job
//                              in each state

const testHelpers = await import(join(repo, "packages/core/test/helpers.ts"));

/** A finding without its place and with a hash for its prose: what one line of a made-up file gave. */
const briefFinding = (f: any) => [
  f.check,
  f.severity,
  f.title,
  orNull(f.hint),
  orNull(f.heuristic),
  core.hashText(`${f.explanation}\n${f.fix}`).slice(-8),
];

/**
 * Made-up lines, each as the pieces it is joined from: a committed file must not hold a string that a
 * scanner (ours, or a host's push protection) takes for a real key, so every key shape is cut in its prefix.
 */
function healthLines(): string[][] {
  const random = mulberry(20261204);
  const below = (n: number) => Math.floor(random() * n);
  const pick = <T,>(items: readonly T[]): T => items[below(items.length)]!;
  const maybe = (p: number) => random() < p;
  const LOWER = "abcdefghijklmnopqrstuvwxyz";
  const UPPER = "ABCDEFGHIJKLMNOPQRSTUVWXYZ";
  const DIGIT = "0123456789";
  const chars = (alphabet: string, n: number) => {
    const all = [...alphabet];
    return Array.from({ length: n }, () => pick(all)).join("");
  };
  const ALNUM = LOWER + UPPER + DIGIT;
  const SPACES = ["", "", " ", " ", "  ", "\t", "\u00a0", "\u2003", "\ufeff", "\u0085", "\u2028", "\r", "\u3000 "];
  const QUOTES = ['"', '"', "'", "`", ""];
  const NAMES = [
    "password", "passwd", "db_password", "dbPassword", "API_KEY", "apiKey", "api-key", "secret", "client.secret",
    "clientSecret", "token", "auth_token", "tokenizer", "name", "user", "x", "$scope.token", "my-pwd",
    "a.b.privateKey", "_token", "SECRET_KEY", "accessKey", "authkey", "auth-key.", "token.", "password-",
    "NEXT_PUBLIC_API_SECRET", "VITE_TOKEN", "REACT_APP_PRIVATE_KEY", "PUBLIC_URL", "XNEXT_PUBLIC_SECRET",
    "next_public_secret", "PUBLIC_SERVICE_ROLE", "VITE_", "NEXT_PUBLIC_PASSWD9", "tokenπ", "πtoken", "İpassword",
    "DATABASE_URL", "DSN", "port", "Pwd", "PASS", "secret$", "to-ken", "access_key_id", "private-key",
  ];
  const OPS = [
    "=", " = ", ":", ": ", " := ", ":=", "=>", " => ", "==", " === ", "!=", " <= ", ">=", "=>=", " =\t", "\u00a0=\u2003",
    " = \ufeff", "::", " : ", "=\u0085", " =\u2028", ":\t", " ", "", "=:", ":=>", " =  ", "\t:\t", "= =",
  ];
  /** A value with the given number of each of its characters, in a random order. */
  const profile = (counts: number[]): string => {
    const pool = [...(pick([ALNUM, ALNUM + "!%&*+?^|~", LOWER + UPPER, LOWER + DIGIT, ALNUM + "éßΩ😀🙂"]))];
    const picked: string[] = [];
    for (const count of counts) {
      const at = below(pool.length);
      const ch = pool.splice(at, 1)[0]!;
      for (let n = 0; n < count; n++) picked.push(ch);
    }
    for (let i = picked.length - 1; i > 0; i--) {
      const j = below(i + 1);
      [picked[i], picked[j]] = [picked[j]!, picked[i]!];
    }
    return picked.join("");
  };
  const ones = (n: number) => Array.from({ length: n }, () => 1);
  /** Counts whose entropy is 3 bits, or near it. */
  const PROFILES: (() => number[])[] = [
    () => [9, 3, 3, ...ones(9)],
    () => [18, 6, 6, ...Array.from({ length: 9 }, () => 2)],
    () => ones(8),
    () => Array.from({ length: 8 }, () => 3),
    () => Array.from({ length: 8 }, () => 5),
    () => [2, 2, 2, 2, 1, 1, 1, 1, 1, 1, 1, 1],
    () => [4, 4, 2, 2, 2, 2, 1, 1, 1, 1, 1, 1, 1, 1],
    () => [3, 2, 2, 1, 1, 1, 1, 1],
    () => [2, ...ones(7)],
    () => [2, ...ones(8)],
    () => [3, ...ones(7)],
    () => [3, 3, 2, ...ones(6)],
    () => [6, 2, 2, ...ones(6)],
    () => [5, 3, 2, 2, ...ones(5)],
    () => Array.from({ length: 7 + below(4) }, () => 1 + below(4)),
    () => Array.from({ length: 6 + below(6) }, () => 1 + below(3)),
  ];
  const password = () => ["Wq9", "zR4tLp2x!"];
  /** A value as pieces. */
  const value = (): string[] => {
    const kind = below(16);
    if (kind === 0) return password();
    if (kind <= 5) return [profile(pick(PROFILES)())];
    if (kind === 6) return [chars(pick([LOWER, ALNUM, ALNUM + "!@#$%^&*", ALNUM + "._:/-", LOWER + "._:/-"]), pick([5, 6, 7, 8, 9, 12, 24, 199, 200, 201]))];
    if (kind === 7)
      return [pick([
        "changeme", "<your key>", "${TOKEN}", "{{ token }}", "process.env.API_TOKEN", "PASSWORD", "Secret", "aaaaaaaa",
        "😀😀😀😀😀😀😀😀", "$ecret123Zq", "http://x.y/zQ9", "password", "ROOT", "İİİİİİİİİ", "ΑΣΑΣΑΣΑΣ", "Xxx9zR4tLp2q",
        'os.environ["DB_PASSWORD"]', "getenv(X)", "app.session.token.v2", "refresh-token-v2", "a1:b2/c3", "abc_def-9",
        "Zq8…Lm3Np7Rt", "Zq8***Lm3Np7", "YOURzR4tLp2x", "hunter2", "Please enter 1", "Zq8Lm3Np7R%(t)", "\n\n\n", "--------",
        "ÄÄÄÄÄÄÄÄ", "Zq8.Lm3.Np7", "zq8.lm3.np7", "DUMMYzq8Lm3Np7", "Re-Dacted99x", "to-do-Zq8Lm3", "Aa1Aa1Aa1", "\u2028\u2028",
      ])];
    if (kind === 8) return [`${chars(ALNUM, 5)} ${chars(ALNUM, 6)}`];
    if (kind === 9) return [chars(ALNUM + "é😀", pick([8, 9, 13, 16]))];
    if (kind === 10) return keyShape();
    if (kind === 11) return jwt();
    if (kind === 12) return url();
    if (kind === 13) return [""];
    if (kind === 14) return [chars(UPPER + DIGIT + "_", pick([7, 8, 12]))];
    return [chars(ALNUM + "+/=", pick([8, 16, 40]))];
  };
  const b64 = (n: number) => chars(ALNUM + "_-", n);
  const jwt = (): string[] => [
    pick(["eyJ", "eyJ", "eyJ", "eyJ", "eyj", "EYJ"]),
    b64(pick([9, 10, 10, 20])),
    pick([".", ".", ".", ".", ". ", ""]),
    pick(["eyJ", "eyJ", "eyJ", "ey"]),
    b64(pick([9, 10, 10, 30])),
    ".",
    b64(pick([9, 10, 10, 43])),
  ];
  const keyShape = (): string[] => {
    const before = pick(["", "", "", "x", "_", "-", "9", "é", "/"]);
    const after = pick(["", "", "", "x", "_", "-", "=", " ", "é"]);
    const kind = below(15) % 12;
    const body: string[] =
      kind === 0 ? [pick(["AKIA", "AKIA", "ASIA", "ASIA", "AKIB", "akia"]), chars(UPPER + DIGIT, pick([15, 16, 16, 16, 17]))]
      : kind === 1 ? [pick(["sk", "rk", "pk"]), "_", pick(["live", "live", "test", "Live"]), "_", chars(ALNUM, pick([9, 10, 24]))]
      : kind === 2 ? [pick(["ghp", "gho", "ghu", "ghs", "ghr", "ghx"]), "_", chars(ALNUM, pick([35, 36, 40]))]
      : kind === 3 ? ["github", "_pat_", chars(ALNUM + "_", pick([21, 22, 30]))]
      : kind === 4 ? ["xox", pick([..."abposrz"]), "-", chars(ALNUM + "-", pick([9, 10, 20]))]
      : kind === 5 ? ["AIza", chars(ALNUM + "_-", pick([34, 35, 35, 36, 70]))]
      // the first candidate runs into more key characters; a second one starts inside it
      : kind === 6 ? ["AIza", chars(ALNUM, 1 + below(20)), pick(["-", "-", ".", "_"]), "AIza", chars(ALNUM + "_-", pick([35, 35, 36]))]
      : kind === 7 ? ["sk", "-", chars(ALNUM + "_-", pick([19, 20, 30]))]
      : kind === 8 ? ["-----BEGIN ", pick(["", "RSA ", "EC ", "OPENSSH ", "rsa ", "RSA  ", "RSA EC "]), "PRIVATE", pick([" KEY-----", " KEY----", "KEY-----"])]
      : kind === 9 ? ["AKIA", `${chars(UPPER + DIGIT, 9)}EXAMPLE`]
      : kind === 10 ? ["sk", "-", pick(["placeholder-", "your-", "xxx", "Dummy"]), chars(ALNUM, 24)]
      : [pick(["sk", "rk"]), "_", "test", "_", pick(["", "EXAMPLE", "sample"]), chars(ALNUM, 12)];
    return [before, ...body, after];
  };
  const url = (): string[] => {
    const scheme = pick(["postgres", "postgres", "redis", "https", "HTTP", "a", "x+y.z-1", "+.-a", "9a", "_db", "a_b", "é", "", "+", "amqp+ssl", "A9", "mongodb+srv"]);
    const user = pick(["app", "app", "", "", "user", "a:b", "ü", "a b", "Wq9zR4tLp2x", "root"]);
    const secret = pick([
      "Wq9zR4tLp2x", "Wq9zR4tLp2x", "Zq8Lm3", "Zq8;Lm3#x", "", "short", "sixsix", "password", "Wq9:zR4tLp2x", "Wq9/zR4", "Wq9 zR4tLp", "app", "user", "your-pass1",
      "ü😀ü😀ü😀", "xxxxxxxx", "Wq9zR4tLp2x@b", "root",
    ]);
    const host = pick(["db.internal:5432/app", "db.internal:5432/app", "", " ", '"', "h", "@h", "é"]);
    const part = (): string[] => [scheme, pick(["://", "://", "://", "://", "://", ":/", "//", ":///"]), user, pick([":", ":", ":", ":", ":", "", "::"]), secret, pick(["@", "@", "@", "@", "@", "", "@@"]), host];
    // sometimes a URL that does not count before one that may
    return [pick(["", "", " ", "_", "x", "é", "(", "="]), ...(maybe(0.25) ? ["http", "://", "example.com/a:b@c ", pick(["", "x://u:", "://:@", "a://b:c@"])] : []), ...part()];
  };

  const lines: string[][] = [];
  const BEFORE = ["", "", "  ", "\t", "export const ", "let ", "- ", "x; ", "a.b = 1; ", "é", "_", "9", "$", "if (", "{ ", "é ", "\ufeff"];
  const AFTER = ["", "", ";", ",", " # note", " // note", '"', " other: 'Zx9!kq2Lm'", ' password = "Wq9zR4tLp2x!"', ")", " }", "\r"];
  for (let n = 0; n < 2600; n++) {
    const kind = below(10);
    if (kind <= 4) {
      // name, operator, value, with every kind of quote and space around them
      const nameQuote = pick(["", "", "", '"', "'", "`"]);
      const closeName = maybe(0.9) ? nameQuote : pick(QUOTES);
      const valueQuote = pick(QUOTES);
      const closeValue = maybe(0.9) ? valueQuote : pick(QUOTES);
      lines.push([
        pick(BEFORE),
        nameQuote,
        pick(["", "", "", "", "9", ".-", "1.2-", "-"]),
        pick(NAMES),
        closeName,
        pick(SPACES),
        pick(OPS),
        pick(SPACES),
        valueQuote,
        ...value(),
        closeValue,
        pick(AFTER),
      ]);
    } else if (kind === 5) lines.push([pick(BEFORE), ...keyShape(), pick(AFTER)]);
    else if (kind === 6) lines.push([pick(BEFORE), pick(["t", "token", "auth"]), pick([": ", "=", "=> '", " ", "(", ":\u00a0`", "= \t\"", "=>\ufeff"]), ...jwt(), pick(AFTER)]);
    else if (kind <= 8) lines.push([pick(BEFORE), ...url(), pick(AFTER)]);
    else {
      // an .env line
      lines.push([
        pick(["", "", "export ", "export\t", " ", "exports ", "# ", "\u00a0"]),
        pick(NAMES),
        pick(["=", "=", " = ", "=\t", ":", " =\u3000"]),
        pick(QUOTES),
        ...value(),
        pick(QUOTES),
        pick(["", "", " # note", "#note", " \t# a # b", "  "]),
      ]);
    }
  }
  // a file is split at "\n": a piece with one would be two lines
  return lines.map((pieces) => pieces.map((piece) => piece.replaceAll("\n", " ")));
}

/** Where the made-up lines are read: as code, as config with bare values, as JSON, as a sample, as an .env file. */
const HEALTH_FILES: [string, string][] = [
  ["src/gen.ts", "typescript"],
  ["conf/gen.yaml", "yaml"],
  ["conf/gen.json", "json"],
  ["docs/gen.md", "text"],
  ["conf/.env", "text"],
];

function healthCases(): Record<string, unknown[]> {
  const report = (lines: string[][]) => {
    const text = lines.map((pieces) => pieces.join("")).join("\n");
    const world = testHelpers.makeWorld({ files: HEALTH_FILES.map(([path, language]) => ({ path, language, text })) });
    return core.healthCheck(world.model, world.getText);
  };
  // a hint that ends inside a surrogate pair cannot be a Rust string (PORTING.md, Decision 4): such lines are
  // counted and left out
  const made = healthLines();
  const halves = new Set<number>(report(made).findings.filter((f: any) => f.hint !== undefined && !whole(f.hint)).map((f: any) => f.line - 1));
  const lines = made.filter((_, n) => !halves.has(n));
  const whole_report = report(lines);
  const found: unknown[][][] = lines.map(() => HEALTH_FILES.map(() => []));
  for (const f of whole_report.findings) found[f.line - 1]![HEALTH_FILES.findIndex(([path]) => path === f.file)]!.push(briefFinding(f));

  // .env files of a few lines each: the finding of the file
  const random = mulberry(7);
  const envLines = lines.filter((pieces) => /^(?:export|\s|#|\u00a0)*[A-Za-z_]/.test(pieces.join("")) && !pieces.join("").includes("\r"));
  const envs: string[][][] = [];
  for (let n = 0; n < 260; n++)
    envs.push(Array.from({ length: 1 + Math.floor(random() * 3) }, () => envLines[Math.floor(random() * envLines.length)]!));
  const envPath = (n: number) => (n % 9 === 0 ? `e${n}/.env.example` : n % 7 === 0 ? `e${n}/.env.local` : n % 11 === 0 ? `docs/e${n}/.env` : `e${n}/.env`);
  const envWorld = testHelpers.makeWorld({
    files: envs.map((file, n) => ({ path: envPath(n), language: "text", text: file.map((pieces) => pieces.join("")).join("\n") })),
  });
  const envReport = core.healthCheck(envWorld.model, envWorld.getText);

  return {
    files: HEALTH_FILES,
    halves: [halves.size],
    lines: lines.map((pieces, n) => [pieces, found[n]]),
    summary: [{ counts: whole_report.counts, files: whole_report.files, notes: whole_report.notes }],
    envs: envs.map((file, n) => [
      envPath(n),
      file,
      envReport.findings.filter((f: any) => f.file === envPath(n)).map((f: any) => [f.line, ...briefFinding(f)]),
    ]),
    worlds: healthWorlds(),
  };
}

/** Small worlds for the file checks: `[index, texts, report]`. */
function healthWorlds(): unknown[] {
  const code = (path: string, text = "export function run() {}\n// 2\n// 3", language?: string) => ({ path, text, ...(language ? { language } : {}) });
  const symbolsOf = (files: { path: string }[]) => files.map(({ path }) => ({ id: `${path}#run`, start: 2, end: 3 }));
  const worlds: { decl: any; over?: (index: any) => void; drop?: string[] }[] = [];

  // every way to be named by path, and the ways that do not count
  const web = [
    code("web/index.html", '<script type="module" src="/src/entry.ts"></script>\n<a href="../web/src/up.ts">', "text"),
    code("web/package.json", '{ "exports": { ".": "./src/api.ts" }, "scripts": { "seed": "node tools/seed.js", "x": "vite --config=vite.config-dev.js" } }', "json"),
    code("web/src/main.ts", 'new Worker(new URL("./worker.ts", import.meta.url));\nconst stale = 1; // main.ts\nload("../../outside.ts", "../lib/deep/../loader")\r\nrequire("src\\win.ts")'),
    code("web/vite.config.ts", 'export default { ssr: { entry: "/src/render" }, alt: "src/render.server", x: "@scope/pkg/src/scoped.ts" };'),
    code("web/test/serve.ts", 'build({ ssr: "src/server-entry.ts" }); // ünï😀src/after-unicode.ts\u2028web/src/after-ls.ts'),
    code("web/src/entry.ts"),
    code("web/src/api.ts"),
    code("web/tools/seed.js"),
    code("web/vite.config-dev.js"),
    code("web/src/worker.ts"),
    code("web/src/render.ts"),
    code("web/src/render.tsx"),
    code("web/src/render.server.ts"),
    code("web/src/server-entry.ts"),
    code("web/src/up.ts"),
    code("web/src/win.ts"),
    code("web/src/scoped.ts"),
    code("web/src/after-unicode.ts"),
    code("web/src/after-ls.ts"),
    code("outside.ts"),
    code("web/README.md", "See `src/stale.ts` and ./src/orphan.ts.", "text"),
    code("web/notes.txt", "src/stale.ts", "text"),
    code("web/lib/loader.ts", 'load("./src/orphan.ts", "self: lib/loader.ts", "stale", ".hidden/x.ts");\n// 2\n// 3'),
    code("web/src/stale.ts"),
    code("web/src/orphan.ts"),
    code("web/.hidden/x.ts"),
    code("web/src/a.b/c.ts"),
    code("web/src/noext"),
    code("web/conf.yaml", "entry: src/a.b/c\nother: src/noext\nthird: ./src/a.b/c.ts", "yaml"),
  ];
  worlds.push({
    decl: { files: web, refs: [{ from: "web/src/main.ts#", to: "web/lib/loader.ts#run", kind: "import", line: 1 }], symbols: symbolsOf(web.filter((f) => /\.(ts|tsx|js)$|noext$/.test(f.path))) },
  });

  // entry points by name, folder and text, in every language that has one; Go packages; samples
  const entries = [
    code("src/main/java/app/Launch.java", "package app;\nclass Launch {\n  public static void main(String[] args) {}\n}", "java"),
    code("src/main/java/app/Tool.java", "package app;\nclass Tool {\n  static\u00a0public final  void\tmain () {}\n}", "java"),
    code("src/main/java/app/NotMain.java", "package app;\nclass NotMain {\n  nonstatic void main() {}\n  static void mainly() {}\n}", "java"),
    code("jobs/run_jobs.py", 'def run():\n    pass\r\nif  __name__=="__main__" :\n    run()', "python"),
    code("jobs/after_cr.py", "def run():\n    pass\rif __name__ == '__main__':\n    run()", "python"),
    code("jobs/indented.py", 'def run():\n    pass\n  if __name__ == "__main__":\n    run()', "python"),
    code("tools/tool.go", "package main\n\nfunc main() {}", "go"),
    code("tools/sub/helper.go", "package sub\n\nfunc Help() {}", "go"),
    code("lib/plan.go", "package plan\n\nfunc main() {}", "go"),
    code("lib/mainly.go", "package mainly\n\nfunc main(x int) {}", "go"),
    code("pkg/used.go", "package pkg\n\nfunc Run() {}", "go"),
    code("pkg/variant_windows.go", "package pkg\n\nfunc init() {}", "go"),
    code("pkg/pkg_test.go", "package pkg\n\nfunc TestRun() {}", "go"),
    code("dead/dead.go", "package dead\n\nfunc Run() {}", "go"),
    code("dead/extra.go", "package dead\n\nfunc help() {}", "go"),
    code("src/tool.rs", "fn helper() {}\n\n  pub async fn main () {}", "rust"),
    code("src/not_tool.rs", "fn helper() {}\n\nimpl X { pub fn main() {} }", "rust"),
    code("src/plan.ts", "export function main() {}\n// 2\n// 3"),
    code("src/index.ts"),
    code("src/cli.test.ts"),
    code("src/Main.ts"),
    code("src/main.worker.ts"),
    code("scripts/release.ts"),
    code("src/bin/x.ts"),
    code("src/binary/x.ts"),
    code("vite.config.ts"),
    code("vite.config-ssr.js"),
    code("my.configuration.ts"),
    code("src/types.d.ts"),
    code("src/.hidden.ts"),
    code("src/__tests_dts__/plugin.ts"),
    code("src/fixtures/data.ts"),
    code("examples/demo.ts"),
    code("src/reexports.ts"),
    code("app.rb", "def run\nend\n# 3", "ruby"),
    code("lib/tool.rb", "def run\nend\n# 3", "ruby"),
    code("src/Tool.php", "<?php\nfunction run() {}\n// 3", "php"),
    code("conf/tool.yaml", "a: 1\nb: 2\nc: 3", "yaml"),
  ];
  const entryDecl = {
    files: entries,
    refs: [
      { from: "src/plan.ts#run", to: "src/plan.ts#run", kind: "call", line: 1 },
      { from: "tools/tool.go#run", to: "pkg/used.go#run", kind: "call", line: 3 },
      { from: "src/index.ts#", to: "nowhere.ts#run", kind: "import", line: 1 },
      { from: "nowhere.ts#run", to: "lib/tool.rb#run", kind: "call", line: 1 },
    ],
    symbols: symbolsOf(entries.filter((f) => f.path !== "src/reexports.ts")),
  };
  worlds.push({ decl: entryDecl });
  // the same with the index saying which languages have references, what its analysis followed, and what
  // files are loaded as resources
  worlds.push({
    decl: entryDecl,
    over: (index) => {
      index.languages = {
        typescript: { files: 14, symbols: 13, refs: "heuristic" },
        go: { files: 9, symbols: 9, refs: "precise" },
        ruby: { files: 2, symbols: 2, refs: "none" },
        java: { files: 3, symbols: 3, refs: "heuristic" },
      };
      index.analysis = [
        {
          provider: "typescript",
          capabilities: { import: "partial", call: "partial" },
          files: ["src/plan.ts", "src/Main.ts", "src/binary/x.ts"],
          results: [
            { capabilities: ["call", "import"], status: "partial", analyzedFiles: ["src/plan.ts", "src/Main.ts"], limitations: [] },
            { capabilities: ["import"], status: "failed", analyzedFiles: ["src/binary/x.ts"], limitations: ["x"] },
          ],
        },
        {
          provider: "go",
          capabilities: { import: "supported" },
          files: [],
          results: [
            { capabilities: ["import"], status: "unsupported", analyzedFiles: ["dead/dead.go", "lib/plan.go"], limitations: [] },
            { capabilities: ["call"], status: "supported", analyzedFiles: ["dead/extra.go"], limitations: [] },
            { capabilities: ["import", "read"], status: "supported", analyzedFiles: ["lib/mainly.go"], limitations: [] },
          ],
        },
      ];
      index.resources = [
        { from: "src/plan.ts#run", files: ["src/not_tool.rs", "src/plan.ts"], kind: "loads", site: { startLine: 1, endLine: 1 }, resolution: "static" },
        { from: "nowhere.ts#", files: ["src/Tool.php"], kind: "discovers", site: { startLine: 1, endLine: 1 }, pattern: "src/*.php", resolution: "inferred" },
      ];
    },
  });
  worlds.push({ decl: entryDecl, over: (index) => (index.analysis = []) });
  worlds.push({ decl: entryDecl, over: (index) => (index.pruned = { files: 1, symbols: 2, refs: 3 }) });
  worlds.push({ decl: { ...entryDecl, refs: [] } });
  // files that cannot be read
  worlds.push({ decl: entryDecl, drop: ["tools/tool.go", "src/tool.rs", "jobs/run_jobs.py", "src/plan.ts"] });

  // sizes, and the order of the report
  const k = (...parts: string[]) => parts.join("");
  const sized = [
    { path: "src/index.ts", lines: 1001 },
    { path: "src/main.ts", lines: 1000 },
    { path: "src/big.py", lines: 1500, language: "python" },
    { path: "data/big.yaml", lines: 1100, language: "yaml" },
    { path: "src/b.ts", text: testHelpers.textWith(1200, { 7: `const k = "${k("sk_", "test_", "9xT2mQ7vLp4RzW8nK3bJ6hYd")}";`, 3: `const pwd = "${k("Wq9", "zR4tLp2x!")}";` }) },
    { path: "src/a.ts", text: `const k = "${k("AKIA", "Q3EGT5RL7NB2XW4Y")}";\nconst q = "${k("AKIA", "Q3EGT5RL7NB2XW4Z")}";` },
    { path: "src/Z.ts", text: `const k = "${k("AKIA", "Q3EGT5RL7NB2XW4Y")}";` },
    { path: "src/é.ts", text: `const k = "${k("AKIA", "Q3EGT5RL7NB2XW4Y")}";` },
    { path: "src/😀.ts", text: `const k = "${k("AKIA", "Q3EGT5RL7NB2XW4Y")}";` },
    { path: "src/\uffff.ts", text: `const k = "${k("AKIA", "Q3EGT5RL7NB2XW4Y")}";` },
    { path: ".env", language: "text", text: `NEXT_PUBLIC_K=${k("sk_", "live_", "4eC39HqLyjWDarjtT1zdp7dc")}\nDB_PASSWORD=${k("Wq9", "zR4tLp2x!")}` },
  ];
  worlds.push({
    decl: {
      files: sized,
      refs: [{ from: "src/main.ts#", to: "src/a.ts#", kind: "import", line: 1 }],
      symbols: sized.filter((f) => f.path.endsWith(".ts") && f.path !== "src/a.ts").map(({ path }) => ({ id: `${path}#run`, start: 1, end: 1 })),
    },
  });
  worlds.push({ decl: { files: [] } });

  return worlds.map(({ decl, over, drop }) => {
    const world = testHelpers.makeWorld(decl);
    over?.(world.index);
    const texts: Record<string, string> = {};
    for (const file of world.index.files) {
      const text = world.getText(file.path);
      if (text !== undefined && !drop?.includes(file.path)) texts[file.path] = text;
    }
    // the secret lines of these worlds are in pieces in this file, and whole in the texts: cut them again
    const cut = (text: string) => text.split(/(?<=AKIA|sk_|_live|_test|Wq9)/);
    return [world.index, Object.fromEntries(Object.entries(texts).map(([path, text]) => [path, cut(text)])), core.healthCheck(world.index, (file: string) => texts[file])];
  });
}

/** The whole report of a real index, with and without the texts, and of the variants `xpl health` can meet. */
function realHealth(index: any, read: (file: string) => string | undefined): Record<string, unknown> {
  return {
    report: [core.healthCheck(index, read)],
    none: [core.healthCheck(index, () => undefined)],
    pruned: [core.healthCheck({ ...index, pruned: { files: 1, symbols: 2, refs: 3 } }, read)],
    norefs: [core.healthCheck({ ...index, refs: [] }, read)],
    legacy: [core.healthCheck({ ...index, analysis: undefined }, read)],
  };
}

write("health.cases.json", healthCases());

for (const [name, root] of SOURCE_ROOTS) {
  let indexText: string;
  try {
    indexText = readFileSync(join(out, `${name}.index.json`), "utf8");
  } catch {
    continue; // xpl's own index is only there after a full `regenerate.sh`
  }
  const index = JSON.parse(indexText);
  // as `<name>.source.json` reads them: a file's text counts only when it is the text the index was built from
  const real: Record<string, string> = {};
  for (const file of index.files) {
    try {
      const text = readFileSync(join(repo, root, file.path), "utf8");
      if (core.hashText(text) === file.hash) real[file.path] = text;
    } catch {
      // not in this checkout
    }
  }
  write(`${name}.health.json`, realHealth(index, (file) => real[file]));
}

// Other repositories: `regenerate.sh` leaves `outside/<name>.index.json` and, in XPL_OUTSIDE_WORK, the copy
// each was built from. The texts are kept next to the index, so `--cases` and the Rust tests read the same.
{
  const outside = join(out, "outside");
  let names: string[] = [];
  try {
    names = readdirSync(outside).filter((file) => file.endsWith(".index.json")).map((file) => file.slice(0, -".index.json".length));
  } catch {
    // no outside repositories on this machine
  }
  for (const name of names.sort()) {
    const index = JSON.parse(readFileSync(join(outside, `${name}.index.json`), "utf8"));
    const work = process.env.XPL_OUTSIDE_WORK;
    let texts: Record<string, string> = {};
    if (work !== undefined) {
      for (const file of index.files) {
        try {
          texts[file.path] = readFileSync(join(work, name, file.path), "utf8");
        } catch {
          // a file the indexer listed and Node cannot read
        }
      }
      writeFileSync(join(outside, `${name}.texts.json`), `${JSON.stringify(texts)}\n`);
    } else texts = JSON.parse(readFileSync(join(outside, `${name}.texts.json`), "utf8"));
    writeFileSync(join(outside, `${name}.health.json`), `${JSON.stringify(realHealth(index, (file) => texts[file]))}\n`);
  }
}

// live.ts. `live/<fixture>.json` holds live guides of three fixtures, as `xpl live` and `xpl apply` made them
// (`regenerate.sh`), with what live.ts answers about each; `live.cases.json` holds its functions that need no
// guide, and explainers with malformed entries over the small world of live.test.ts.

const textList = (list: unknown): string[] =>
  Array.isArray(list) ? list.filter((id): id is string => typeof id === "string") : [];

/** The findings of lint that are made of nothing but what live.ts answers (`designChecks` in lint.ts). */
const LIVE_LINT =
  /touches \d+ parts but the guide has no design level|changed but tour:live has no step|is in two design boxes|in no design box/;
function liveLint(explainer: any, model: any): unknown[] {
  return core
    .lintExplainer(explainer, model)
    .findings.filter((f: any) => f.rule.startsWith("design-") && LIVE_LINT.test(f.message))
    .map((f: any) => [f.rule, f.elementId, f.message]);
}

/**
 * What live.ts answers about one explainer: every exported function that takes a model. `texts` are the files
 * the index was built from, for the summary that reads them. Rust has no `undefined`, so a guide without a
 * change record is asked with `null`. A guide the CLI wrote (`real`) is also asked for the summary without
 * the tour and without the texts, and for what lint says about its design level.
 */
function liveAnswers(explainer: any, index: any, texts: Record<string, string>, real: boolean): Record<string, unknown> {
  const model = new core.ExplainerModel(explainer, index);
  const change = explainer.change === undefined ? null : explainer.change;
  const tour = model.tour(core.LIVE_TOUR_ID);
  const marks = (ids: string[]) =>
    safe(() => [...core.liftChange(model, change, ids)].map(([id, c]: [string, any]) => [id, c, core.boxChangeWords(c)]));
  const trail = (id: string) => safe(() => core.liveTrail(model, id).map((l: any) => [l.view.id, l.box]));
  // the boxes of every level: the guide's own, every folder and file of the index and of the change, and the
  // symbols of the changed files
  const changed = textList(
    (Array.isArray(change?.files) ? change.files : []).map((f: any) => (f === null ? undefined : f.path)),
  );
  const ids = new Set<string>(["repo", "nope", "grp:nope", "file:nope.ts", "dir:nope", "sym:nope.ts#nope"]);
  const nodeIds = textList((Array.isArray(explainer.nodes) ? explainer.nodes : []).map((n: any) => n?.id));
  for (const id of nodeIds) ids.add(id);
  for (const path of [...index.files.map((f: any) => f.path), ...changed]) {
    ids.add(core.fileId(path));
    for (let dir = core.dirOf(path); dir !== ""; dir = core.dirOf(dir)) ids.add(core.dirId(dir));
  }
  for (const path of changed) for (const s of index.symbolsInFile(path)) ids.add(core.symId(s.file, s.path));
  return {
    views: model.views.map((view: any) => ({
      id: view.id,
      marks: marks(textList(view.include)),
      removed: safe(() => core.removedBoxes(model, change, view)),
      trail: trail(view.id),
    })),
    code: marks([...ids]),
    parts: safe(() => core.partViews(model).map((view: any) => view.id)),
    level: safe(() => {
      const level = core.designLevel(model);
      return level ? [level.view.id, level.of.id] : null;
    }),
    designTrail: trail(core.DESIGN_VIEW_ID),
    designFiles: nodeIds.filter((id) => core.isDesignBox(id)).map((id) => [id, [...core.designFiles(model, id)]]),
    unassigned: safe(() => core.unassignedFiles(model)),
    nowhere: [safe(() => core.removedBoxes(model, change, null)), trail("view:nope")],
    summaries: [
      safe(() => core.liveSummary(model, change, tour, (file: string) => texts[file])),
      ...(real ? [safe(() => core.liveSummary(model, change)), safe(() => core.liveSummary(model, change, tour))] : []),
    ],
    ...(real ? { lint: liveLint(explainer, model) } : {}),
  };
}

/** Guides made of the two the CLI wrote, for the paths of live.ts those two do not take. */
function liveVariants(drafted: any, written: any): [string, any][] {
  const edit = (make: (guide: any) => void): any => {
    const guide = structuredClone(written);
    make(guide);
    return guide;
  };
  const view = (guide: any, id: string) => guide.views.find((v: any) => v.id === id);
  const graphs = (guide: any) => guide.views.filter((v: any) => v.type === "graph");
  const box = (guide: any, id: string) => guide.nodes.find((n: any) => n.id === id);
  const tour = (guide: any) => guide.tours.find((t: any) => t.id === core.LIVE_TOUR_ID);
  return [
    ["as xpl live drafted it", drafted],
    ["with the design level and the tour applied", written],
    [
      "the tour without a design level",
      edit((g) => {
        g.views = g.views.filter((v: any) => v.id !== core.DESIGN_VIEW_ID);
        g.nodes = g.nodes.filter((n: any) => !core.isDesignBox(n.id));
        tour(g).steps = tour(g).steps.filter((s: any) => !s.id.startsWith("design"));
      }),
    ],
    [
      "the parts drawn on the system map",
      edit((g) => {
        view(g, "view:system").include = [...view(g, "view:overview").include];
      }),
    ],
    [
      "no system map",
      edit((g) => {
        g.views = g.views.filter((v: any) => v.id !== "view:system");
      }),
    ],
    [
      "maps that leave files out",
      edit((g) => {
        for (const v of graphs(g)) v.excludeFiles = [...(v.excludeFiles ?? []), "**/metrics*", "**/disk.*", "deadletter.go"];
      }),
    ],
    [
      "a file in two design boxes, and new files in none",
      edit((g) => {
        const storage = box(g, "grp:design-storage");
        box(g, "grp:design-loop").members.push(...storage.members.filter((id: string) => id.startsWith("file:")));
        storage.members = storage.members.filter((id: string) => !id.startsWith("dir:"));
      }),
    ],
    [
      "edits that replace lines",
      edit((g) => {
        for (const file of g.change.files)
          if (file.status === "modified") for (const hunk of file.hunks) hunk.oldLines += 1;
      }),
    ],
    [
      "a change of nothing",
      edit((g) => {
        g.change.files = [];
      }),
    ],
    [
      "the code of the base",
      edit((g) => {
        delete g.change;
      }),
    ],
  ];
}

// The copies `regenerate.sh` made are read once, and what the tests need of them is kept in the golden file,
// so `--cases` and the Rust tests read the same: the index (its `root` is the directory of the copy, which is
// another one on every run), the texts of its files, and the status `xpl live --once --json` printed (the time
// it finished aside).
for (const fixture of readdirSync(join(out, "live")).filter((file) => file.endsWith(".sh")).map((file) => file.slice(0, -3)).sort()) {
  const work = process.env.XPL_LIVE_WORK;
  const kept = join(out, "live", `${fixture}.json`);
  let index: any, texts: Record<string, string>, status: any, drafted: any, written: any;
  if (work !== undefined) {
    const copy = join(work, fixture);
    const read = (path: string) => JSON.parse(readFileSync(path, "utf8"));
    written = read(join(copy, ".explainer/live.explainer.json"));
    drafted = read(join(work, `${fixture}.drafted.json`));
    index = { ...read(join(copy, `.explainer/index-${written.index.commit}.json`)), root: `/live/${fixture}` };
    texts = Object.fromEntries(index.files.map((f: any) => [f.path, readFileSync(join(copy, f.path), "utf8")]));
    status = { ...read(join(work, `${fixture}.status.json`)).live, updatedAt: "2000-01-01T00:00:00.000Z" };
  } else {
    let before: any;
    try {
      before = JSON.parse(readFileSync(kept, "utf8"));
    } catch {
      continue; // a change and a patch that `regenerate.sh` has not run yet
    }
    [index, texts, status] = [before.index[0], before.texts[0], before.status[0]];
    [drafted, written] = [before.guides[0].explainer, before.guides[1].explainer];
  }
  const model = core.asIndexModel(index);
  write(`live/${fixture}.json`, {
    index: [index],
    texts: [texts],
    status: [status],
    guides: liveVariants(drafted, written).map(([name, explainer]) => ({
      name,
      explainer,
      answers: liveAnswers(explainer, model, texts, true),
    })),
  });
}

/** The world of live.test.ts, with a second hunk in `memory.ts` that only removes a line. */
const LIVE_WORLD = testHelpers.makeWorld({
  commit: "wt-1",
  files: [
    { path: "src/main.ts", lines: 10 },
    { path: "src/store/memory.ts", text: testHelpers.textWith(12) },
    { path: "src/store/disk.ts", lines: 5 },
    { path: "src/fresh/a.ts", lines: 3 },
    { path: "test/main.test.ts", lines: 10 },
  ],
  symbols: [
    { id: "src/store/memory.ts#MemoryStore", kind: "class", start: 1, end: 6 },
    { id: "src/store/memory.ts#evict", kind: "function", start: 8, end: 12 },
    { id: "src/store/disk.ts#DiskStore", kind: "class", start: 1, end: 5 },
  ],
});
const liveHunk = (oldStart: number, oldLines: number, newStart: number, newLines: number) => ({ oldStart, oldLines, newStart, newLines });
const LIVE_CHANGE = {
  base: "a".repeat(40),
  head: "wt-1",
  worktree: true,
  files: [
    { path: "src/store/memory.ts", status: "modified", hunks: [liveHunk(3, 1, 2, 0), liveHunk(7, 0, 8, 5)] },
    { path: "src/store/disk.ts", status: "added", hunks: [liveHunk(0, 0, 1, 5)] },
    { path: "src/fresh/a.ts", status: "added", hunks: [liveHunk(0, 0, 1, 3)] },
    { path: "src/store/legacy.ts", status: "deleted", hunks: [liveHunk(1, 4, 0, 0)] },
    { path: "src/old/one.ts", status: "deleted", hunks: [liveHunk(1, 2, 0, 0)] },
    { path: "src/old/two.ts", status: "deleted", hunks: [liveHunk(1, 1, 0, 0)] },
    { path: "src/gone.ts", status: "renamed", oldPath: "src/went.ts", hunks: [] },
    { path: "test/main.test.ts", status: "modified", hunks: [liveHunk(2, 1, 2, 1)] },
  ],
};
const liveDir = (path: string, over: Record<string, unknown> = {}) => ({
  id: `dir:${path}`,
  kind: "dir",
  label: `TODO: 1-3 plain words for this part (now: ${path.split("/").pop()})`,
  parent: "dir:src",
  anchors: [],
  provenance: testHelpers.LLM,
  ...over,
});
const liveBase = (file: string) => ({
  file,
  at: "base",
  role: "definition",
  hash: "sha256-v2:x",
  resolved: { commit: LIVE_CHANGE.base, range: { startLine: 1, endLine: 2 }, status: "ok" },
});
/** The design guide of live.test.ts. */
const liveGuide = (): any =>
  testHelpers.emptyExplainer({
    index: { path: ".explainer/index-wt-1.json", commit: "wt-1" },
    change: structuredClone(LIVE_CHANGE),
    nodes: [
      testHelpers.group("grp:app", ["dir:src/store", "dir:src/fresh", "file:src/main.ts"], { opens: "view:overview", role: "service" }),
      liveDir("src/store", { opens: "view:map-src-store" }),
      liveDir("src/fresh"),
      testHelpers.group("grp:design-store", ["dir:src/store"], { label: "Job storage", anchors: [liveBase("src/old/one.ts")] }),
      testHelpers.group("grp:design-fresh", ["dir:src/fresh"], { label: "Fresh start" }),
      testHelpers.group("grp:design-old", [], { label: "Old path", anchors: [liveBase("src/old/two.ts")] }),
      testHelpers.group("grp:design-idea", [], { label: "Later idea", sketch: true, role: "component" }),
      testHelpers.group("grp:design-main", ["file:src/main.ts"], { label: "Entry" }),
    ],
    views: [
      testHelpers.graphView("view:system", ["grp:app"]),
      testHelpers.graphView("view:overview", ["dir:src/store", "dir:src/fresh", "file:src/main.ts"]),
      testHelpers.graphView("view:map-src-store", ["file:src/store/memory.ts", "file:src/store/disk.ts"]),
      testHelpers.graphView("view:design", ["grp:design-store", "grp:design-fresh", "grp:design-old", "grp:design-idea", "grp:design-main"]),
    ],
    tours: [
      {
        id: "tour:live",
        title: "Jobs survive a restart",
        summary: "A disk store keeps jobs.",
        steps: [
          { id: "part-src-store", view: "view:map-src-store", focus: ["file:src/store/disk.ts"], note: "### Jobs go to disk\n\nBefore: memory only. Now: a disk store." },
          { id: "design-store", view: "view:design", focus: ["grp:design-store"], note: "### Storage moves to disk\n\nBefore: memory. Now: disk." },
        ],
      },
    ],
  });

/** An anchor of a group on `memory.ts` (lines 8-12 are new, a line before line 2 is gone), one box for each. */
const LIVE_ANCHORS: unknown[] = [
  null,
  5,
  "src/store/memory.ts",
  [],
  {},
  { file: 5 },
  { file: "src/store/memory.ts" },
  { file: "src/store/memory.ts", resolved: null },
  { file: "src/store/memory.ts", resolved: 5 },
  { file: "src/store/memory.ts", resolved: "x" },
  { file: "src/store/memory.ts", resolved: [] },
  { file: "src/store/memory.ts", resolved: {} },
  { file: "src/store/memory.ts", resolved: { range: null } },
  { file: "src/store/memory.ts", resolved: { range: 0 } },
  { file: "src/store/memory.ts", resolved: { range: "" } },
  { file: "src/store/memory.ts", resolved: { range: false } },
  { file: "src/store/memory.ts", resolved: { range: true } },
  { file: "src/store/memory.ts", resolved: { range: 7 } },
  { file: "src/store/memory.ts", resolved: { range: [] } },
  { file: "src/store/memory.ts", resolved: { range: {} } },
  ...[
    [8, 12], [8, 9], [9, 12], [1, 12], [3, 7], [1, 1], [2, 3], [2, 2], [1, 2], [13, 20], [100, 200], [12, 8], [0, 0], [-5, 30],
    [8.5, 11.5], [7.5, 12.5], [8, 12.5], [2.5, 2.75], [1.5, 2.5], [null, null], [null, 12], [8, null], [true, 12], [false, 2],
    [true, true], [1e300, 1e300], [-1e300, 1e300], [8, 1e300], [9007199254740993, 9007199254740993],
  ].map(([startLine, endLine]) => ({ file: "src/store/memory.ts", resolved: { range: { startLine, endLine } } })),
  { file: "src/store/memory.ts", resolved: { range: { startLine: 8 } } },
  { file: "src/store/memory.ts", resolved: { range: { endLine: 12 } } },
  { file: "src/store/disk.ts", resolved: { range: { startLine: 100, endLine: 200 } } },
  { file: "src/store/legacy.ts", resolved: { range: { startLine: 1, endLine: 4 } } },
  { file: "src/store/legacy.ts" },
  { file: "src/store/legacy.ts", at: "base" },
  { file: "src/store/memory.ts", at: "base" },
  { file: "src/store/memory.ts", at: "head" },
  { file: "src/store/memory.ts", at: 5, resolved: { range: { startLine: 100, endLine: 200 } } },
  { file: "nope.ts", at: "base" },
  { file: "test/main.test.ts", resolved: { range: { startLine: 2, endLine: 2 } } },
  { file: "test/main.test.ts", resolved: { range: { startLine: 3, endLine: 4 } } },
];

const LIVE_PARENTS_LOOP = [
  testHelpers.group("grp:a", ["file:src/main.ts"], { parent: "grp:b", opens: "view:map-src-store" }),
  testHelpers.group("grp:b", ["dir:src/fresh"], { parent: "grp:a" }),
];

/** Explainers that validation would not accept, each the design guide with one thing wrong. */
function oddLiveGuides(): [string, any][] {
  const edit = (name: string, make: (guide: any) => void): [string, any] => {
    const guide = liveGuide();
    make(guide);
    return [name, guide];
  };
  const view = (guide: any, id: string) => guide.views.find((v: any) => v.id === id);
  const box = (guide: any, id: string) => guide.nodes.find((n: any) => n.id === id);
  const file = (guide: any, path: string) => guide.change.files.find((f: any) => f.path === path);
  const steps = (guide: any) => guide.tours[0].steps;
  const out: [string, any][] = [edit("the design guide as it is", () => {})];
  for (const change of [null, 5, "x", true, [], {}, { files: null }, { files: {} }, { files: "x" }, { files: [] }])
    out.push(edit(`change ${JSON.stringify(change)}`, (g) => (g.change = change)));
  const entries: unknown[][] = [
    [null],
    [5],
    ["src/main.ts"],
    [[]],
    [{}],
    [{ path: 5, status: "added" }],
    [{ path: null, status: "added", hunks: [null] }],
    [{ path: "src/main.ts", status: "modified" }],
    [{ path: "src/main.ts", status: "modified", hunks: null }],
    [{ path: "src/main.ts", status: "modified", hunks: {} }],
    [{ path: "src/main.ts", status: "modified", hunks: "x" }],
    [{ path: "src/main.ts", status: "modified", hunks: [null] }],
    [{ path: "src/main.ts", status: "added", hunks: [null] }],
    [{ path: "src/gone.ts", status: "deleted", hunks: [null] }],
    [{ path: "src/store/memory.ts", status: "modified", hunks: [liveHunk(8, 1, 8, 1), null] }],
    [{ path: "src/store/memory.ts", status: "modified", hunks: [null, liveHunk(8, 1, 8, 1)] }],
    [{ path: "src/store/memory.ts", status: "modified", hunks: [liveHunk(1, 0, 1, 12)] }],
    [{ path: "src/store/memory.ts", status: "modified", hunks: [liveHunk(1, 0, 1, 4), liveHunk(4, 0, 3, 8), liveHunk(9, 0, 8, 5)] }],
    [{ path: "src/main.ts", status: "renamed", oldPath: "src/was.ts", hunks: [] }],
    [{ path: "src/main.ts", status: "renamed", oldPath: "", hunks: [] }],
    [{ path: "src/main.ts", status: "renamed", hunks: [] }],
    [{ path: "src/main.ts", status: "modified", oldPath: "src/was.ts", hunks: [] }],
    [{ path: "src/main.ts", status: "added", hunks: [] }, { path: "src/main.ts", status: "deleted", hunks: [liveHunk(1, 3, 0, 0)] }],
    [{ path: "src/store/legacy.ts", status: "deleted", hunks: [] }, { path: "src/store/legacy.ts", status: "deleted", hunks: [liveHunk(1, 3, 0, 0)] }],
    [{ path: "", status: "deleted", hunks: [] }, { path: "top.ts", status: "deleted", hunks: [] }, { path: "src", status: "deleted", hunks: [] }],
    [{ path: "src/old", status: "deleted", hunks: [] }, { path: "src/old/one.ts", status: "deleted", hunks: [] }, { path: "src/old/deep/er/two.ts", status: "deleted", hunks: [] }],
    [{ path: "src/old/one.ts", status: "deleted", hunks: [] }, { path: "src/old", status: "deleted", hunks: [] }, { path: "src/old/b.ts", status: "deleted", hunks: [] }],
    [{ path: "src/zz/a.ts", status: "deleted", hunks: [] }, { path: "src/aa/a.ts", status: "deleted", hunks: [] }, { path: "src/store/zz.ts", status: "deleted", hunks: [] }, { path: "src/store/aa/b.ts", status: "deleted", hunks: [] }],
    [{ path: "src/fresh/b.ts", status: "deleted", hunks: [] }, { path: "src/fresh/a.ts", status: "added", hunks: [] }],
    [{ path: "src/new/thing.ts", status: "added", hunks: [] }, { path: "src/store/disk.ts", status: "added", hunks: [] }, { path: "test/new.test.ts", status: "added", hunks: [] }, { path: "src/main.ts", status: "added", hunks: [] }],
  ];
  for (const list of entries) {
    out.push(edit(`files ${JSON.stringify(list)}`, (g) => (g.change.files = list)));
    // what is no file entry, or has hunks that are none, is also read after files that are
    if (list.length === 1 && (list[0] as any)?.status !== "renamed")
      out.push(edit(`files after the others ${JSON.stringify(list)}`, (g) => g.change.files.push(...list)));
  }
  out.push(
    edit("one box for each shape of anchor", (g) => {
      LIVE_ANCHORS.forEach((anchor, i) => {
        g.nodes.push(testHelpers.group(`grp:design-a${i}`, [], { anchors: [anchor] }));
        view(g, "view:design").include.push(`grp:design-a${i}`);
      });
    }),
    edit("anchors that are no list", (g) => {
      box(g, "grp:design-store").anchors = "src/old/one.ts";
      box(g, "grp:design-old").anchors = null;
      delete box(g, "grp:design-main").anchors;
    }),
    edit("an anchor on a file with a hunk that is null", (g) => {
      file(g, "src/store/memory.ts").hunks.push(null);
      box(g, "grp:design-main").anchors = [{ file: "src/store/memory.ts", resolved: { range: { startLine: 1, endLine: 1 } } }];
    }),
  );
  // V8 throws at the 16,777,217th line TypeScript adds to a set, after a second or two: so only two guides
  out.push(
    edit("a hunk of more lines than a set holds", (g) => {
      g.change.files = [{ path: "src/store/memory.ts", status: "modified", hunks: [liveHunk(1, 0, 8, 9007199254740000)] }];
    }),
    edit("a hunk of more lines than a set holds, under an anchor on as many", (g) => {
      g.change.files = [
        { path: "src/store/memory.ts", status: "modified", hunks: [liveHunk(1, 0, 3, 16777000), liveHunk(1, 0, 1000, 16777000), liveHunk(1, 2, 8, 1)] },
      ];
      box(g, "grp:design-main").anchors = [{ file: "src/store/memory.ts", resolved: { range: { startLine: 1, endLine: 1e300 } } }];
    }),
  );
  for (const exclude of [null, "x", {}, [], [""], ["**/legacy*"], ["legacy.ts", "one.ts"], ["src/old/**"], ["**/*.ts"], [null], [5], [true], [{}], ["nope", null], ["**/*", null]]) {
    out.push(
      edit(`a folder map that leaves out ${JSON.stringify(exclude)}`, (g) => (view(g, "view:map-src-store").excludeFiles = exclude)),
      edit(`a parts map that leaves out ${JSON.stringify(exclude)}`, (g) => (view(g, "view:overview").excludeFiles = exclude)),
    );
  }
  out.push(
    edit("a pattern that is a number, and a deleted file without a name", (g) => {
      view(g, "view:overview").excludeFiles = [5];
      view(g, "view:overview").include.push("file:top.ts");
      g.change.files = [{ path: "", status: "deleted", hunks: [] }];
    }),
    edit("new files that the parts map leaves out", (g) => (view(g, "view:overview").excludeFiles = ["src/fresh/**", "**/disk.ts"])),
    edit("a design level that holds no files", (g) => {
      for (const node of g.nodes) if (core.isDesignBox(node.id)) node.members = [];
    }),
    edit("include with other things than ids", (g) => {
      view(g, "view:overview").include = [5, null, "dir:src/store", "nope", ["x"], "dir:src/store", "file:src/main.ts", "grp:nope", "sym:src/store/memory.ts#evict", "repo"];
      view(g, "view:design").include = [null, "grp:design-store", 7, "grp:design-store", "dir:src/fresh", "grp:design-nope"];
    }),
    edit("include that is no list", (g) => {
      view(g, "view:overview").include = "dir:src/store";
      view(g, "view:design").include = null;
    }),
    edit("a part twice on its map, and on two maps", (g) => {
      view(g, "view:overview").include = ["dir:src/store", "dir:src/store", "dir:src/fresh"];
      view(g, "view:system").include = ["grp:app", "grp:two"];
      g.nodes.push(testHelpers.group("grp:two", ["dir:src/fresh"], { opens: "view:two", role: "service" }));
      g.views.push(testHelpers.graphView("view:two", ["dir:src/fresh", "dir:src/store", "file:src/main.ts"]));
    }),
    edit("no views", (g) => (g.views = [])),
    edit("only the design view", (g) => (g.views = g.views.filter((v: any) => v.id === "view:design"))),
    edit("a design view that is a sequence", (g) => (view(g, "view:design").type = "sequence")),
    edit("a system view that is a sequence", (g) => (view(g, "view:system").type = "sequence")),
    edit("the design view first, and no system map", (g) => {
      g.views = [view(g, "view:design"), ...g.views.filter((v: any) => v.id !== "view:design" && v.id !== "view:system")];
    }),
    edit("a box that opens the design view", (g) => (box(g, "dir:src/fresh").opens = "view:design")),
    edit("the service opens the design view", (g) => (box(g, "grp:app").opens = "view:design")),
    edit("two views that open each other", (g) => {
      g.nodes.push({ ...liveDir("src"), parent: "repo", opens: "view:overview" });
      view(g, "view:map-src-store").include.push("dir:src");
    }),
    edit("a box that opens its own map", (g) => {
      box(g, "dir:src/store").opens = "view:overview";
    }),
    edit("a file box that opens a map", (g) => {
      g.nodes.push({ id: "file:src/main.ts", kind: "file", label: "Main", parent: "dir:src", anchors: [], provenance: testHelpers.LLM, opens: "view:map-src-store" });
    }),
    edit("a symbol on the parts map", (g) => view(g, "view:overview").include.push("sym:src/store/memory.ts#evict", "sym:src/store/memory.ts#MemoryStore", "sym:nope.ts#x")),
    edit("groups in groups", (g) => {
      g.nodes.push(
        testHelpers.group("grp:outer", ["grp:inner", "grp:design-old", "grp:outer"]),
        testHelpers.group("grp:inner", ["grp:outer", "file:src/store/disk.ts", "grp:nope"]),
      );
      view(g, "view:overview").include.push("grp:outer", "grp:inner");
    }),
    edit("a group of only new members, and one with an old file too", (g) => {
      g.nodes.push(
        testHelpers.group("grp:new", ["file:src/store/disk.ts", "dir:src/fresh"]),
        testHelpers.group("grp:mixed", ["file:src/store/disk.ts", "dir:src/store"]),
        testHelpers.group("grp:new-with-base", ["file:src/store/disk.ts"], { anchors: [liveBase("src/old/two.ts")] }),
        testHelpers.group("grp:empty-dir", ["dir:nope"]),
      );
      view(g, "view:overview").include.push("grp:new", "grp:mixed", "grp:new-with-base", "grp:empty-dir");
    }),
    edit("groups whose parents run in a loop, on no map", (g) => g.nodes.push(...structuredClone(LIVE_PARENTS_LOOP))),
    edit("groups whose parents run in a loop, on the parts map", (g) => {
      g.nodes.push(...structuredClone(LIVE_PARENTS_LOOP));
      view(g, "view:overview").include.push("grp:a");
    }),
    edit("groups whose parents run in a loop, on the folder map", (g) => {
      g.nodes.push(...structuredClone(LIVE_PARENTS_LOOP));
      view(g, "view:map-src-store").include.push("grp:b");
    }),
    edit("groups whose parents run in a loop, in a design box", (g) => {
      g.nodes.push(...structuredClone(LIVE_PARENTS_LOOP));
      box(g, "grp:design-main").members.push("grp:a");
    }),
    edit("groups whose parents run in a loop, on the design map", (g) => {
      g.nodes.push(...structuredClone(LIVE_PARENTS_LOOP));
      view(g, "view:design").include.push("grp:b");
    }),
    edit("a design box whose parents run in a loop", (g) => {
      box(g, "grp:design-store").parent = "grp:design-fresh";
      box(g, "grp:design-fresh").parent = "grp:design-store";
    }),
    edit("a folder box under groups whose parents run in a loop", (g) => {
      g.nodes.push(...structuredClone(LIVE_PARENTS_LOOP));
      box(g, "dir:src/fresh").parent = "grp:a";
    }),
    edit("a group that is its own parent", (g) => (box(g, "grp:design-store").parent = "grp:design-store")),
  );
  const tours: unknown[] = [
    null,
    {},
    { steps: null },
    { steps: "x" },
    { steps: [] },
    { steps: [null] },
    { steps: [5] },
    { steps: ["part-src-store"] },
    { steps: [[]] },
    { steps: [{}] },
    { steps: [{ id: 5 }] },
    { steps: [{ id: null }] },
    { steps: [{ id: true }] },
    { steps: [{ id: [] }] },
    { steps: [{ id: {} }] },
    { steps: [{ id: "part-src-store" }] },
    { steps: [{ id: "part-src-store", note: "" }] },
    { steps: [{ id: "part-src-store", note: "one" }, { id: "part-src-store", note: "two" }] },
    { steps: [{ id: "part-src-store", note: "" }, { id: "part-x", focus: ["dir:src/store"], note: "by focus" }] },
    { steps: [{ id: "part-x", focus: ["dir:src/store", "dir:src/fresh"], note: "by focus" }, { id: "part-y", focus: ["dir:src/fresh"], note: "later" }] },
    { steps: [{ id: "part-x", focus: "dir:src/store", note: "text is no list" }, { id: "x-part-y", focus: ["dir:src/store"], note: "no part step" }] },
    { steps: [{ id: "part-x", focus: [5, null, ["dir:src/store"]], note: "no ids" }, { id: "part-src-old", note: "the folder that is gone" }] },
    { steps: [{ id: "part-y", focus: ["removed:src/old"], note: "a removed box in focus" }, { id: "part-src-fresh", note: "fresh" }] },
    { steps: [{ id: "part-src-store", note: "n" }, {}] },
    { steps: [{ id: "part-src-store", note: "n" }, null] },
    { steps: [{ id: "part-src-store", note: "n" }, { id: "part-src-fresh", note: "f" }, { id: "part-src-old", note: "o" }, null] },
    { steps: [{ id: "design-store", note: "" }, { id: "design-fresh", note: "fresh" }, { id: "design-old", note: "old" }, { id: "design-idea", note: "idea" }] },
    { steps: [{ id: "design-fresh", note: "fresh" }, 5, "x", { id: "design-old" }] },
    { steps: [{ id: "design-fresh", note: "fresh" }, { id: 5 }, { id: "part-src-store", note: "store" }, { id: "part-src-fresh", note: "fresh" }, { id: "part-src-old", note: "old" }] },
  ];
  for (const tour of tours) {
    out.push(
      edit(`the tour ${JSON.stringify(tour)}`, (g) => {
        g.tours = tour === null ? [] : [{ id: "tour:live", title: "T", ...(tour as object) }];
      }),
    );
  }
  for (const nodes of [[null], [5], ["x"], [[]], [{}], [{ id: 5 }], [{ id: null }], [{ id: true }], [{ id: [] }], [{ id: "grp:design-late", kind: "group", label: "Late", members: ["dir:src/fresh"], anchors: [] }]] as unknown[][]) {
    out.push(
      edit(`nodes before the others ${JSON.stringify(nodes)}`, (g) => g.nodes.unshift(...nodes)),
      edit(`nodes after the others ${JSON.stringify(nodes)}`, (g) => g.nodes.push(...nodes)),
    );
  }
  return out;
}

const SLUG_PATHS = [
  ...STRINGS,
  "src/store",
  "src/Store/Disk.TS",
  "src/queue.ts",
  "--a--b--",
  "a__b",
  "/",
  "///",
  "a/",
  "/a",
  "A.B-C_d e\tf",
  "0",
  "v1.2.3",
  "packages/core/src",
  "naïve/café",
  "İstanbul/ΑΣ/K",
  "日本語/src",
  "a😀b/😀",
  "x".repeat(300),
];
const LIVE_IDS = [
  ...STRINGS,
  "grp:design-",
  "grp:design-retry",
  "grp:design-a-b/c d",
  "grp:design",
  "grp:designs",
  "GRP:DESIGN-x",
  " grp:design-x",
  "grp:design-grp:design-x",
  "grp:design-é😀",
  "grp:design😀x",
  "grp:desig😀",
  "0123456789😀",
  "0123456789a😀",
  "file:src/a.ts",
  "removed:src/a.ts",
  "src/old",
];

function liveCases(): Record<string, unknown[]> {
  const changes: any[] = [];
  for (const status of ["new", "changed", "inside", "removed"]) {
    for (const [changed, added, removed] of [[0, 0, 0], [1, 0, 0], [0, 1, 0], [0, 0, 1], [2, 1, 0], [1, 0, 3], [0, 2, 2], [1, 1, 1], [12, 30, 7]]) {
      const paths = (n: number, word: string) => Array.from({ length: n! }, (_, i) => `${word}${i}.ts`);
      changes.push({ status, files: { added: paths(added!, "new"), changed: paths(changed!, "old"), removed: paths(removed!, "gone") }, lines: { added: added! * 3, removed: removed! } });
    }
  }
  return {
    slugs: SLUG_PATHS.map((path) => [path, core.pathSlug(path)]),
    ids: LIVE_IDS.filter((id) => whole(core.designStepId(id))).map((id) => [id, core.isDesignBox(id), core.designStepId(id), core.removedId(id)]),
    halves: [LIVE_IDS.filter((id) => !whole(core.designStepId(id))).length],
    words: changes.map((change) => [change, core.boxChangeWords(change)]),
    index: [LIVE_WORLD.index],
    texts: [LIVE_WORLD.texts],
    guides: oddLiveGuides().map(([name, explainer]) => ({
      name,
      explainer,
      answers: liveAnswers(explainer, LIVE_WORLD.model, LIVE_WORLD.texts, false),
    })),
  };
}

write("live.cases.json", liveCases());

// jobs.ts. `jobs.cases.json` holds the revision packets `xpl revise --json` prints for two requests of a
// guide of ts-jobrunner (select, proposal, decisions), and the ledger entry of a job over that selection as
// it goes through the states, set field by field as packages/cli/src/jobs.ts sets them. Run ids and times
// are replaced by fixed ones, so the file is the same on every run.
{
  const { execFileSync } = await import("node:child_process");
  const { cpSync, mkdtempSync, rmSync } = await import("node:fs");
  const { tmpdir } = await import("node:os");
  const requests = await import(join(repo, "packages/cli/src/requests.ts"));
  const cli = join(repo, "packages/cli/dist/xpl.mjs");
  const root = mkdtempSync(join(tmpdir(), "xpl-golden-jobs-"));
  const at = "2000-01-01T00:00:00.000Z";
  try {
    cpSync(join(repo, "fixtures/ts-jobrunner"), root, {
      recursive: true,
      filter: (source) => !/[\\/](\.explainer|node_modules)([\\/]|$)/.test(source),
    });
    const xpl = (args: string[], input?: unknown): string =>
      execFileSync(process.execPath, [cli, ...args], {
        cwd: root,
        encoding: "utf8",
        input: input === undefined ? undefined : JSON.stringify(input),
      });
    const json = (args: string[]): any => {
      const { warnings: _, ...printed } = JSON.parse(xpl([...args, "--json"]));
      return printed;
    };
    const file = (name: string, value: unknown): string => {
      const path = join(root, "..", `${root.split("/").pop()}-${name}`);
      writeFileSync(path, JSON.stringify(value));
      return path;
    };
    // the guide and the two requests of packages/cli/test/revise.test.ts
    xpl(["index", "--precise", "off"]);
    xpl(["new", "demo", "--title", "Dispatch guide"]);
    xpl(["apply", "demo", "-"], {
      nodes: [
        {
          id: "sym:src/runner.ts#Runner.dispatch",
          summary: "Dispatch runs a queued job.",
          anchors: [{ file: "src/runner.ts", symbol: "Runner.dispatch", role: "definition" }],
        },
        { id: "file:src/queue.ts", summary: "Queue holds pending jobs." },
      ],
      views: [
        {
          id: "view:dispatch",
          type: "graph",
          title: "Dispatch",
          scope: { root: "repo", depth: 1 },
          edgeKinds: [],
          stubs: { mode: "none" },
          include: ["sym:src/runner.ts#Runner.dispatch", "file:src/queue.ts"],
        },
      ],
    });
    xpl(["apply", "demo", "-", "--actor", "user"], { nodes: [{ id: "sym:src/runner.ts#Runner.dispatch", label: "My dispatch label" }] });
    xpl(["ready", "demo"]);
    const explainer = JSON.parse(readFileSync(join(root, ".explainer/demo.explainer.json"), "utf8"));
    const indexName = readdirSync(join(root, ".explainer")).find((name) => /^index-.+\.json$/.test(name))!;
    const context = core.artifactIdentity(explainer, JSON.parse(readFileSync(join(root, ".explainer", indexName), "utf8")));
    for (const [id, elementId, kind] of [["correct-runner", "sym:src/runner.ts#Runner.dispatch", "correct"], ["expand-queue", "file:src/queue.ts", "expand"]])
      await requests.appendRequest(root, {
        id,
        elementId,
        kind,
        explainer: "demo",
        note: "Explain this code.",
        context,
        range: { file: "src/runner.ts", fromLine: 20, toLine: 25, side: "head" },
        at,
      });
    const selected = json(["revise", "demo", "--select", "correct-runner,expand-queue"]);
    const proposal = readFileSync(join(repo, "packages/cli/test/fixtures/revision-proposal.json"), "utf8");
    const proposed = json(["revise", "demo", "--run", selected.runId, "--proposal", file("proposal.json", JSON.parse(proposal))]);
    const decided = json([
      "revise", "demo", "--run", selected.runId, "--decisions",
      file("decisions.json", [
        { id: "correct-runner", status: "addressed", reason: "Checked source." },
        { id: "expand-queue", status: "unresolved", reason: "Needs the queue's owner." },
      ]),
    ]);
    // a job over that selection, as `submit` makes it, then as the worker moves it on
    const job: any = {
      id: "00000000-0000-4000-8000-000000000001",
      scope: { kind: "revision", guide: ".explainer/demo.explainer.json", include: [] },
      selectedRequestIds: ["correct-runner", "expand-queue"],
      input: {
        revisionRunId: selected.runId,
        expected: selected.expected,
        index: selected.index,
        requests: selected.requests.map(({ contextReason: _, ...request }: any) => core.parseFeedbackRequest(request)),
      },
      state: "queued",
      createdAt: at,
      updatedAt: at,
      attempt: 0,
      owner: null,
      progress: [],
      error: null,
      result: null,
    };
    const jobs: unknown[] = [structuredClone(job)];
    job.state = "running";
    job.attempt++;
    job.owner = { instanceId: "instance-1", attemptId: "00000000-0000-4000-8000-000000000002" };
    job.progress.push({ at, message: "proposing" });
    job.owner.process = { groupId: 4321, startTime: "00000000-0000-4000-8000-000000000003:17" };
    jobs.push(structuredClone(job));
    job.state = "completed";
    job.result = { revisionRunId: job.input.revisionRunId };
    job.result.accepted = true;
    jobs.push(structuredClone(job));
    job.cleanup = { groupId: 4321 };
    job.state = "failed";
    job.result = null;
    job.error = "the job process did not stop";
    jobs.push(structuredClone(job));
    const fixed = (value: unknown) =>
      JSON.parse(
        JSON.stringify(value)
          .replaceAll(selected.runId, "golden-run")
          .replace(/\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d\.\d{3}Z/g, at),
      );
    write("jobs.cases.json", {
      reviews: [selected, proposed, decided].map(fixed),
      jobs: jobs.map(fixed),
      actions: [
        { attemptId: "00000000-0000-4000-8000-000000000002" },
        { attemptId: "00000000-0000-4000-8000-000000000002", decisions: decided.decisions, accept: false, reviewToken: "t" },
      ],
    });
  } finally {
    rmSync(root, { recursive: true, force: true });
    for (const name of ["proposal.json", "decisions.json"]) rmSync(`${root}-${name}`, { force: true });
  }
}

// ─── Added with focus.rs, prune.rs, related_files.rs and source_files.rs ────────────────────────
//
// focus.cases.json   code focus, merging, reverse lookup, related files, source files and pruning on small worlds:
//                    the worlds of graph.cases.json, a world with resources and stored edges of the four related
//                    kinds, a change, the explainers validation rejects; and the synthetic repository of
//                    prune.test.ts with what `pruneIndex` keeps of it
// <name>.focus.json  the same on the real indexes and the committed explainers

/**
 * A focus range with the keys of its range in the order of the indexer (`startLine, startCol, endLine, endCol`):
 * TypeScript copies the order of the range it read, the Rust range is a struct.
 */
function canonRange(range: any): unknown {
  if (typeof range !== "object" || range === null) return range;
  const { startLine, startCol, endLine, endCol, ...rest } = range;
  return { startLine, ...(startCol === undefined ? {} : { startCol }), endLine, ...(endCol === undefined ? {} : { endCol }), ...rest };
}
const canonFocus = (ranges: any[]): unknown[] => ranges.map((r) => ({ ...r, range: canonRange(r.range) }));
const canonMerged = (files: any[]): unknown[] =>
  files.map((f) => ({ ...f, ranges: f.ranges.map((m: any) => ({ ...m, sources: canonFocus(m.sources) })) }));

/** `safe(make)` carried: the value or what was thrown. */
const carried = (make: () => unknown): unknown => carry(safe(make));

/** The points of code a reverse index is asked about: the ends and the middle of every range, and line 1 of each file. */
function focusPoints(ranges: any[], files: string[], max: number): [string, number][] {
  const points = new Map<string, [string, number]>();
  const add = (file: unknown, line: unknown) => {
    if (typeof file === "string" && Number.isInteger(line)) points.set(`${file}\0${line}`, [file, line as number]);
  };
  for (const r of ranges) {
    add(r.file, r.range?.startLine);
    add(r.file, r.range?.endLine);
    add(r.file, Math.floor((r.range?.startLine + r.range?.endLine) / 2));
  }
  for (const file of files) add(file, 1);
  return sample([...points.values()], max);
}

/** What focus.ts, related-files.ts and source-files.ts answer about one explainer over one index. */
function focusAnswers(explainer: any, im: any, max: number): Record<string, unknown> {
  const m = new core.ExplainerModel(explainer, im);
  const files: string[] = im.index.files.map((f: any) => f.path);
  const derivedEdges = new Map<string, any>();
  const views = m.views.map((view: any) => {
    const derived = view.type === "graph" ? safe(() => core.deriveGraph(view, m)) : undefined;
    if (derived?.throws !== undefined) return { id: view.id, graph: derived };
    const options = derived ? { derivedEdges: core.derivedEdgeMap(derived) } : {};
    if (derived) derivedEdges.set(view.id, options);
    const candidates = safe(() => core.viewCandidates(view, m, derived));
    if (candidates.throws !== undefined) return { id: view.id, candidates };
    const all = safe(() => core.codeFocus(candidates, m, options));
    const reverse = safe(() => core.buildReverseIndex(candidates, m, options));
    const points = all.throws === undefined ? focusPoints(all, sample(files, 10), max) : [];
    return {
      id: view.id,
      candidates: carry(candidates),
      focus: candidates.map((id: string) => [id, carried(() => canonFocus(core.codeFocus([id], m, options)))]),
      all: carried(() => canonFocus(all)),
      merged: carried(() => canonMerged(core.mergeFocusByFile(all))),
      points,
      lookups: reverse.throws !== undefined ? reverse : carry(points.map(([file, line]) => reverse.lookup(file, line))),
      related: carried(() => core.relatedFiles(candidates, m)),
    };
  });
  const dirs = [...new Set(files.flatMap((path) => path.split("/").slice(0, -1).map((_, i, parts) => `dir:${parts.slice(0, i + 1).join("/")}`)))].sort();
  const stored = (list: unknown): string[] => (Array.isArray(list) ? list : []).map((e: any) => e?.id).filter((id: unknown) => typeof id === "string");
  const drawn: string[] = [];
  for (const options of derivedEdges.values()) drawn.push(...[...options.derivedEdges.keys()].filter((id: string) => id.startsWith("edge:") && id.split(":").length > 3));
  const ids: string[] = [
    ...new Set([
      "repo",
      ...sample(dirs, max / 4),
      ...sample(files.map((f) => `file:${f}`), max / 2),
      ...sample(im.index.symbols.map((s: any) => `sym:${s.id}`), max / 2),
      ...stored(explainer.nodes),
      ...stored(explainer.edges),
      ...stored(explainer.concepts),
      ...sample(drawn, max / 2),
      ...UNKNOWN_ELEMENTS,
    ]),
  ];
  const elements = ids.map((id) => [id, carried(() => canonFocus(core.codeFocus([id], m))), carried(() => core.relatedFiles([id], m))]);
  const tours = m.tours.flatMap((tour: any) =>
    (Array.isArray(tour.steps) ? tour.steps : []).map((step: any) => {
      const focus = Array.isArray(step?.focus) ? step.focus : [];
      return [
        tour.id,
        step?.id ?? null,
        carried(() => canonFocus(core.codeFocus(focus, m, derivedEdges.get(step.view) ?? {}))),
        carried(() => core.relatedFiles(focus, m)),
      ];
    }),
  );
  const everything = safe(() => core.codeFocus(ids, m));
  const extra = everything.throws === undefined ? everything.filter((r: any) => r.role === "config" || r.role === "test") : [];
  const referenced = safe(() => core.referencedFiles(explainer, im));
  const lean = safe(() => core.referencedFiles(explainer, im, { stubs: false }));
  const refAt = new Map<unknown, number>(im.index.refs.map((ref: unknown, i: number) => [ref, i]));
  const fileSets: [string, string[]][] = [
    ["none", []],
    ["first file", files.slice(0, 1)],
    ["all", files],
    ...(referenced.throws === undefined ? ([["referenced", referenced], ["half", referenced.filter((_: string, i: number) => i % 2 === 0)]] as [string, string[]][]) : []),
    ...(lean.throws === undefined ? ([["referenced without stubs", lean]] as [string, string[]][]) : []),
  ];
  const prunes: unknown[] = [];
  for (const [name, set] of fileSets)
    for (const [label, opts] of [
      ["files only", {}],
      ["explainer", { explainer }],
      ...(name === "referenced" ? [["explainer, both ends: none", { explainer, bothEnds: [] }], ["explainer, both ends: read and type-ref", { explainer, bothEnds: ["read", "type-ref"] }]] : []),
    ] as [string, Record<string, unknown>][])
      prunes.push([
        name,
        label,
        safe(() => {
          const result = core.pruneIndex(im, { files: [...set, "nope.ts"], ...opts });
          return {
            pruned: result.pruned,
            symbols: result.symbols,
            refs: result.refs,
            mark: result.index.pruned ?? null,
            kept: digest([result.index.symbols.map((s: any) => s.id), result.index.refs.map((ref: unknown) => refAt.get(ref))]),
            text: digest(result.index),
          };
        }),
      ]);
  return {
    views,
    elements,
    tours,
    extra: [
      carried(() => canonFocus(extra)),
      carried(() => core.relatedFiles([], m, extra)),
      carried(() => core.relatedFiles(ids.slice(0, 5), m, extra)),
    ],
    referenced: [carry(referenced), carry(lean)],
    base: [carried(() => core.baseSourceFiles(explainer, im)), carried(() => canonFocus(core.collectAnchors(explainer).flatMap((site: any) => core.baseAnchorFocus([site.anchor], site.elementId))))],
    prune: prunes,
  };
}

/** The job runner with resources, stored edges of the four related kinds, config and test anchors, and a change. */
function relatedWorld(): { index: any; explainer: any; texts: Record<string, string> } {
  const { jobrunner, emptyExplainer, graphView, group, edge, concept } = helpers;
  const w = jobrunner();
  const site = (line: number, end = line) => ({ startLine: line, startCol: 3, endLine: end, endCol: 40 });
  // the keys of a resource in the order the indexer writes them
  const index = {
    ...w.index,
    resources: [
      { from: "src/runner.ts#Runner.start", files: ["config/default.yaml"], kind: "loads", site: site(22), resolution: "static", pattern: "config/*.yaml" },
      { from: "src/runner.ts#", files: ["config/default.yaml", "nope.yaml"], kind: "configures", site: site(1), resolution: "inferred" },
      { from: "src/worker.ts#Worker.run", files: ["nope.json"], kind: "discovers", site: site(6), resolution: "static" },
      { from: "nowhere.ts#x", files: ["config/default.yaml"], kind: "loads", site: site(2), resolution: "static" },
      { from: "src/queue.ts#Queue.pop", files: ["test/retry.test.ts", "src/metrics.ts"], kind: "overrides", site: site(6, 7), resolution: "inferred", pattern: "" },
      { from: "src/metrics.ts#", files: ["src/util/sleep.ts"], kind: "discovers", site: site(1), resolution: "static" },
    ],
  };
  indexerSites(index);
  const world = { ...w, index, model: new core.IndexModel(index) };
  const a = (input: Record<string, unknown>) => helpers.anchor(w, input);
  const call = a({ file: "src/runner.ts", symbol: "Runner.start", span: { from: 2, to: 2 }, role: "call-site" });
  const config = a({ file: "config/default.yaml", symbol: "retry", role: "config" });
  const test = a({ file: "test/retry.test.ts", span: { from: 3, to: 9 }, role: "test" });
  const missing = { ...call, resolved: { commit: "c0", range: { startLine: 3, endLine: 4 }, status: "missing" } };
  const never = { file: "src/worker.ts", span: { from: 4, to: 6 }, role: "usage", hash: "sha256:x" };
  const base = { file: "src/queue.ts", at: "base", span: { from: 0, to: 2 }, role: "definition", hash: "sha256:x", resolved: { commit: "c0", range: { startLine: 1, endLine: 3 }, status: "ok" } };
  const baseOld = { ...base, file: "src/new.ts", resolved: { commit: "c0", range: { startLine: 5, endLine: 9 }, status: "drifted" } };
  const baseMissing = { ...base, file: "notes.txt", resolved: { commit: "c0", range: { startLine: 5, endLine: 9 }, status: "missing" } };
  const nodes = [
    group("grp:core", ["file:src/runner.ts", "file:src/queue.ts"]),
    group("grp:outer", ["grp:core", "dir:src/util"]),
    group("grp:loop-a", ["grp:loop-b", "file:src/metrics.ts"]),
    group("grp:loop-b", ["grp:loop-a"]),
    { id: "file:src/worker.ts", kind: "file", parent: "dir:src", label: "Worker", anchors: [config, base], provenance: { origin: "llm" } },
  ];
  const edges = [
    edge("edge:loads-config", "sym:src/runner.ts#Runner.start", "file:config/default.yaml", [call, missing, never, base], { kind: "loads", label: "reads the config", summary: "Reads it at start." }),
    edge("edge:discovers", "dir:src", "dir:src/util", [], { kind: "discovers", label: undefined, provenance: { origin: "user" } }),
    edge("edge:configures", "file:config/default.yaml", "grp:core", [config], { kind: "configures", summary: "" }),
    edge("edge:overridden", "file:test/retry.test.ts", "sym:src/queue.ts#Queue.requeue", [test], { kind: "overrides" }),
    edge("edge:overrides-config", "sym:config/default.yaml#retry", "file:src/runner.ts", [], { kind: "overrides", label: "tunes" }),
    edge("edge:group", "grp:outer", "grp:loop-a", [], { kind: "loads", label: "loops" }),
    edge("edge:repo", "repo", "file:src/metrics.ts", [], { kind: "discovers" }),
    edge("edge:calls", "file:src/runner.ts", "file:src/queue.ts", [], { kind: "calls" }),
  ];
  const concepts = [
    concept("concept:retry", [config, test], { related: ["edge:loads-config", "file:src/worker.ts", 5, "grp:core"] }),
    concept("concept:loose", [never, missing, base], { related: "edge:discovers" }),
  ];
  const views = [
    graphView("view:core", ["grp:core", "file:src/worker.ts", "file:config/default.yaml"], { stubs: { mode: "all" } }),
    graphView("view:code", ["sym:src/runner.ts#Runner.start", "sym:src/queue.ts#Queue.requeue", "file:test/retry.test.ts"], { edgeKinds: [...core.EDGE_KINDS] }),
    graphView("view:dirs", ["dir:src", "dir:config", "dir:test"], { excludeFiles: ["test/**"] }),
    helpers.sequenceView("view:seq", ["sym:src/runner.ts#Runner.start", "file:config/default.yaml"], [
      { id: "s:1", from: "sym:src/runner.ts#Runner.start", to: "file:config/default.yaml", label: "load", kind: "call", anchors: [call, config, baseOld] },
    ]),
  ];
  const tours = [
    {
      id: "tour:t",
      title: "T",
      steps: [
        { id: "t1", view: "view:core", focus: ["edge:loads-config", "concept:retry"], editor: { primary: "src/metrics.ts" } },
        { id: "t2", view: "view:code", focus: ["edge:calls:sym:src/runner.ts#Runner.start->sym:src/queue.ts#Queue.requeue"], code: [baseMissing] },
        { id: "t3", view: "view:nope", focus: ["file:src/util/sleep.ts", "edge:calls:file:src/runner.ts->file:src/queue.ts"], editor: { primary: "nope.ts" } },
        { id: "t4", view: "view:seq", focus: "s:1" },
      ],
    },
  ];
  const change = {
    base: "c0",
    head: "c1",
    files: [
      { path: "src/queue.ts", status: "modified", hunks: [] },
      { path: "src/new.ts", oldPath: "src/old.ts", status: "renamed", hunks: [] },
      { path: "src/gone.ts", status: "deleted", hunks: [] },
      { path: "big.min.js", status: "deleted", hunks: [], excluded: "oversized" },
      { path: "src/runner.ts", status: "added", hunks: [] },
      { path: "notes.txt", status: "modified", hunks: [] },
      { path: "src/old-only.ts", oldPath: "src/new.ts", status: "renamed", hunks: [] },
      5,
      null,
    ],
  };
  return { index, explainer: emptyExplainer({ nodes, edges, concepts, views, tours, change }), texts: world.texts };
}

/** One explainer of `relatedWorld` per junk value, each with one stored edge of a related kind and one selection. */
function looseRelated(): [string, Record<string, unknown>, string[]][] {
  const ok = { kind: "loads", from: "file:src/runner.ts", to: "file:config/default.yaml", label: "l", anchors: [], provenance: { origin: "llm" } };
  const cases: [string, Record<string, unknown>, string[]][] = [];
  const add = (what: string, over: Record<string, unknown>, selected = ["file:src/runner.ts"]) =>
    cases.push([what, { id: "edge:x", ...ok, ...over }, selected]);
  for (const end of [5, null, undefined, [], ["file:src/runner.ts"], {}, "", "nope", "grp:nope", "repo", "dir:src"]) {
    add(`from ${JSON.stringify(end)}`, { from: end }, ["file:config/default.yaml"]);
    add(`to ${JSON.stringify(end)}`, { to: end });
    add(`to ${JSON.stringify(end)}, named`, { to: end }, ["edge:x"]);
  }
  for (const anchors of [5, "x", null, undefined, {}, [null], [5], ["x"], [{ file: 5, role: "usage" }], [{ file: "src/runner.ts", resolved: null }], [{ file: "src/runner.ts", resolved: "x" }], [{ file: "src/runner.ts", resolved: { status: "ok" } }], [{ file: "src/runner.ts", resolved: { status: "ok", range: null } }], [{ file: "src/runner.ts", resolved: { status: "ok", range: { startLine: "3" } } }], [{ file: "src/runner.ts", resolved: { status: "ok", range: { startLine: 2.5 } } }], [{ file: "src/runner.ts", resolved: { status: "ok", range: {} } }], [{ file: "src/runner.ts", at: "base" }], [{ file: "src/runner.ts", resolved: { status: "missing" } }], [{ file: "src/runner.ts", resolved: false }]])
    add(`anchors ${JSON.stringify(anchors)}`, { anchors });
  for (const provenance of [undefined, null, 5, "llm", {}, { origin: "llm" }, { origin: "user" }])
    add(`provenance ${JSON.stringify(provenance)}`, { provenance });
  for (const label of [undefined, null, 5, "", {}, ["a"], true]) add(`label ${JSON.stringify(label)}`, { label });
  for (const summary of [undefined, null, 5, "", "s", {}, true, 0]) add(`summary ${JSON.stringify(summary)}`, { summary });
  for (const kind of ["overrides", "configures", "discovers", "calls", 5, null])
    for (const [what, selected] of [["from", ["file:src/runner.ts"]], ["to", ["file:config/default.yaml"]], ["named", ["edge:x"]]] as [string, string[]][])
      add(`kind ${JSON.stringify(kind)}, selected ${what}`, { kind }, selected);
  for (const id of [5, null, "", ["a"], "file:src/runner.ts"]) add(`id ${JSON.stringify(id)}`, { id }, ["", "file:config/default.yaml"]);
  add("overridden, label of a looping group", { kind: "overrides", from: "grp:loop-a" }, ["file:config/default.yaml"]);
  add("a concept relates it", { kind: "loads" }, ["concept:r"]);
  return cases;
}

/** The synthetic repository of prune.test.ts, and what `pruneIndex` keeps of it. */
async function syntheticAnswers(): Promise<Record<string, unknown>> {
  const { syntheticRepo } = await import(join(repo, "packages/core/test/prune-repo.ts"));
  const make = (seed: number) => syntheticRepo({ seed, packages: 6, filesPerPackage: 8, bigFiles: 60 });
  const { world, explainer, anchorFiles } = make(11);
  const refAt = new Map<unknown, number>(world.index.refs.map((ref: unknown, i: number) => [ref, i]));
  const big = world.model.filesUnder("packages/big/src");
  const narrow = helpers.emptyExplainer({ views: [helpers.graphView("view:one", ["file:packages/p1/src/f1.ts"])] });
  const runs: [string, string[], any][] = [
    ["nothing embedded", [], explainer],
    ["the files of the anchors", anchorFiles, explainer],
    ["the first 50 files of the big directory and the anchors", [...anchorFiles, ...big.slice(0, 50)], explainer],
    ["the same without the explainer", [...anchorFiles, ...big.slice(0, 50)], undefined],
    ["a narrow explainer", ["packages/p1/src/f1.ts"], narrow],
  ];
  const shape = (index: any) => ({
    files: digest(index.files.map((f: any) => [f.path, f.language, f.hash, f.lines])),
    symbols: digest(index.symbols.map((s: any) => [s.id, s.kind, s.range.startLine, s.range.endLine, s.hash, s.parent ?? null])),
    refs: digest(index.refs.map((r: any) => [r.from, r.to, r.kind, r.site.startLine, r.resolution])),
    counts: [index.files.length, index.symbols.length, index.refs.length],
  });
  return {
    index: shape(world.index),
    other: shape(make(12).world.index),
    explainer,
    anchorFiles,
    prune: runs.map(([what, files, ex]) => {
      const result = core.pruneIndex(world.model, { files, ...(ex ? { explainer: ex } : {}) });
      return [what, { pruned: result.pruned, symbols: result.symbols, refs: result.refs, kept: digest([result.index.symbols.map((s: any) => s.id), result.index.refs.map((ref: unknown) => refAt.get(ref))]) }];
    }),
  };
}

{
  const graphCases = JSON.parse(readFileSync(join(out, "graph.cases.json"), "utf8"));
  const worlds: unknown[] = [];
  for (const world of graphCases.worlds) {
    const im = new core.IndexModel(world.index);
    worlds.push({ name: world.name, ...focusAnswers(world.explainer, im, 40) });
  }
  const related = relatedWorld();
  const relatedModel = new core.IndexModel(related.index);
  const loose: unknown[] = [];
  const looseModel = new core.IndexModel(LOOSE_INDEX);
  for (const [what, view, parts] of looseGraphs()) {
    const explainer = shell({ ...parts, views: [view, ...(Array.isArray(parts.views) ? parts.views : [])] });
    const m = new core.ExplainerModel(explainer, looseModel);
    const candidates = safe(() => m.views.flatMap((v: any) => core.viewCandidates(v, m)));
    loose.push([
      what,
      carry(candidates),
      candidates.throws === undefined ? carried(() => canonFocus(core.codeFocus(candidates, m))) : null,
      candidates.throws === undefined ? carried(() => core.relatedFiles(candidates, m)) : null,
      carried(() => core.referencedFiles(explainer, looseModel)),
      carried(() => {
        const result = core.pruneIndex(looseModel, { files: ["src/a.ts"], explainer });
        return [result.symbols, result.refs];
      }),
    ]);
  }
  const looseEdges = looseRelated().map(([what, edge, selected]) => {
    const explainer = { ...related.explainer, edges: [edge], concepts: [helpers.concept("concept:r", [], { related: ["edge:x"] })] };
    const m = new core.ExplainerModel(explainer, relatedModel);
    return [what, edge, selected, carried(() => core.relatedFiles(selected, m))];
  });
  // a concept's `related` as TypeScript iterates it: a text is its characters, an entry that is no text is kept
  const looseConcepts: unknown[] = [];
  const relatedJunk = [null, 5, true, {}, "", "edge:x", "fe", [null], [5], [true], [[]], [{}], ["edge:x", 5], [5, "edge:x"], ["edge:x", null], [null, "edge:x"], [[], "edge:x"], [5, 5]];
  for (const junk of relatedJunk)
    for (const [label, edge, selected] of [
      ["an edge from the selection", { from: "file:src/runner.ts" }, ["concept:r"]],
      ["an edge with a number for an end", { from: 5 }, ["concept:r"]],
      ["an edge with null for an end", { to: null }, ["concept:r"]],
      ["an edge with a number for an id", { id: 5 }, ["concept:r", "concept:r"]],
      ["an edge from a file of a group", { from: "file:src/runner.ts" }, ["concept:r", "grp:core"]],
    ] as [string, Record<string, unknown>, string[]][]) {
      const explainer = {
        ...related.explainer,
        edges: [{ id: "edge:x", kind: "loads", from: "file:src/runner.ts", to: "file:config/default.yaml", label: "l", anchors: [], provenance: { origin: "llm" }, ...edge }],
        concepts: [helpers.concept("concept:r", [], { related: junk })],
      };
      const m = new core.ExplainerModel(explainer, relatedModel);
      looseConcepts.push([`related ${JSON.stringify(junk)}, ${label}`, junk, explainer.edges[0], selected, carried(() => core.relatedFiles(selected, m))]);
    }
  write("focus.cases.json", {
    related: [related],
    worlds: [{ name: "related", ...focusAnswers(related.explainer, relatedModel, 40) }, ...worlds],
    loose,
    looseEdges,
    looseConcepts,
    synthetic: [await syntheticAnswers()],
  });
}

for (const [name, , explainerPath] of SOURCE_ROOTS) {
  if (explainerPath === undefined) continue;
  let indexText: string;
  try {
    indexText = readFileSync(join(out, `${name}.index.json`), "utf8");
  } catch {
    continue; // xpl's own index is only there after a full `regenerate.sh`
  }
  const text = readFileSync(join(repo, explainerPath), "utf8");
  const im = new core.IndexModel(JSON.parse(indexText));
  write(`${name}.focus.json`, {
    explainer: [explainerPath, core.hashText(text)],
    ...focusAnswers(JSON.parse(text), im, name === "xpl" ? 120 : 60),
  });
}

// ─── Added with validate.rs ─────────────────────────────────────────────────────────────────────
//
// validate.cases.json   calls     every call of validateExplainer that the unit tests of packages/core make,
//                                 recorded by running them (`apply.test.ts` validates through applyPatch):
//                                 the explainer, the index, the options, the texts it read and the issues
//                       mutations explainers of those calls changed one field at a time, and the issues
// <name>.validate.json  the committed explainers over their index, as they are and changed one field at a time
//
// An explainer is carried as the changes from an earlier one: `["s", path, value]` sets, `["d", path]` deletes
// (a list item is cut out), `["p", path, items]` appends to a list. A path is a list of keys and positions.

type Seg = string | number;
type Op = ["s", Seg[], unknown] | ["d", Seg[]] | ["p", Seg[], unknown[]];

const json = (value: unknown): string => JSON.stringify(value) ?? "undefined";
const isObject = (value: unknown): value is Record<string, unknown> =>
  typeof value === "object" && value !== null && !Array.isArray(value);

/** The changes that make `b` of `a`, keeping the order of the keys of `b`. */
function changes(a: unknown, b: unknown, path: Seg[] = [], ops: Op[] = []): Op[] {
  if (json(a) === json(b)) return ops;
  if (isObject(a) && isObject(b)) {
    const kept = Object.keys(b).filter((k) => k in a);
    const added = Object.keys(b).filter((k) => !(k in a));
    const inOrder = json(Object.keys(a).filter((k) => k in b)) === json(kept) && json(Object.keys(b)) === json([...kept, ...added]);
    if (inOrder) {
      for (const k of Object.keys(a)) if (!(k in b)) ops.push(["d", [...path, k]]);
      for (const k of kept) changes(a[k], b[k], [...path, k], ops);
      for (const k of added) ops.push(["s", [...path, k], b[k]]);
      return ops;
    }
  } else if (Array.isArray(a) && Array.isArray(b)) {
    if (a.length === b.length) {
      a.forEach((item, n) => changes(item, b[n], [...path, n], ops));
      return ops;
    }
    if (b.length > a.length && a.every((item, n) => json(item) === json(b[n]))) {
      ops.push(["p", path, b.slice(a.length)]);
      return ops;
    }
  }
  ops.push(["s", path, b]);
  return ops;
}

/** `value` with the changes made, as a new value. */
function changed(value: unknown, ops: Op[]): any {
  let root: any = structuredClone(value);
  for (const op of ops) {
    const path = op[1];
    if (path.length === 0) {
      root = structuredClone(op[2]);
      continue;
    }
    const parent = path.slice(0, -1).reduce((at: any, seg) => at[seg], root);
    const last = path[path.length - 1]!;
    if (op[0] === "s") parent[last] = structuredClone(op[2]);
    else if (op[0] === "d") Array.isArray(parent) ? parent.splice(last as number, 1) : delete parent[last];
    else parent[last].push(...structuredClone(op[2]));
  }
  return root;
}

/** Runs the unit tests of core with validateExplainer wrapped, and returns every call in a stable order. */
async function recordValidateCalls(): Promise<any[]> {
  const { execFileSync } = await import("node:child_process");
  const { mkdtempSync, rmSync } = await import("node:fs");
  const { tmpdir } = await import("node:os");
  const dir = mkdtempSync(join(tmpdir(), "xpl-validate-"));
  try {
    writeFileSync(
      join(dir, "setup.ts"),
      `import { vi, expect } from "vitest";
import { appendFileSync } from "node:fs";
const { repo } = vi.hoisted(() => ({ repo: process.env.XPL_REPO! }));
vi.mock(process.env.XPL_REPO + "/packages/core/src/validate.ts", async (importOriginal) => {
  const orig: any = await importOriginal();
  const anchors: any = await import(repo + "/packages/core/src/anchors.ts");
  const im: any = await import(repo + "/packages/core/src/index-model.ts");
  return {
    ...orig,
    validateExplainer(explainer: any, index: any, getText: any, opts?: any) {
      const cache = anchors.toTextCache(getText);
      const texts: Record<string, string | null> = {};
      const at: Record<string, string | null> = {};
      const read = cache.getText, readAt = cache.getTextAt;
      const recorded = new anchors.TextCache(
        (file: string) => { const text = read(file); texts[file] = text ?? null; return text; },
        readAt === undefined ? undefined : (commit: string, file: string) => { const text = readAt(commit, file); at[commit + "\\0" + file] = text ?? null; return text; },
      );
      const before = JSON.stringify(explainer);
      const result = orig.validateExplainer(explainer, index, recorded, opts);
      const state = expect.getState();
      appendFileSync(process.env.XPL_VALIDATE_CALLS!, JSON.stringify({
        file: state.testPath!.slice(repo.length + 1), test: state.currentTestName,
        explainer: before === undefined ? null : JSON.parse(before), index: im.asIndexModel(index).index,
        opts: opts === undefined ? null : { ...opts, ...(opts.assumeIds === undefined ? {} : { assumeIds: [...opts.assumeIds] }) }, texts, at: readAt === undefined ? null : at, result,
      }) + "\\n");
      return result;
    },
  };
});
`,
    );
    writeFileSync(
      join(dir, "vitest.config.mjs"),
      `export default { test: { root: process.env.XPL_REPO, include: ["packages/core/test/**/*.test.ts"], setupFiles: [${json(join(dir, "setup.ts"))}], environment: "node", testTimeout: 90000 } };\n`,
    );
    const calls = join(dir, "calls.jsonl");
    writeFileSync(calls, "");
    execFileSync("npx", ["vitest", "run", "--config", join(dir, "vitest.config.mjs")], {
      cwd: repo,
      env: { ...process.env, XPL_REPO: repo, XPL_VALIDATE_CALLS: calls },
      stdio: ["ignore", "ignore", "inherit"],
    });
    const lines = readFileSync(calls, "utf8").split("\n").filter((line) => line !== "");
    const byFile = new Map<string, any[]>();
    // the test files run side by side: each file's calls are in order, the files are not
    for (const line of lines) {
      const call = JSON.parse(line);
      byFile.set(call.file, [...(byFile.get(call.file) ?? []), call]);
    }
    return [...byFile.keys()].sort().flatMap((file) => byFile.get(file)!);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

/**
 * The issues of a mutation are carried as their hash, all but an empty list (`XPL_GOLDEN_WHOLE=1000000` keeps them
 * whole, to read a difference).
 */
const ISSUES_WHOLE = Number(process.env.XPL_GOLDEN_WHOLE ?? 2);

/** A reader over the texts a recorded call read: any other file has no text. */
function recordedReader(texts: Record<string, string | null>, at: Record<string, string | null> | null) {
  return new core.TextCache(
    (file: string) => texts[file] ?? undefined,
    at === null ? undefined : (commit: string, file: string) => at[`${commit}\0${file}`] ?? undefined,
  );
}

/**
 * The changes a mutation run tries on an explainer: every field removed, null, of the wrong type, empty, an
 * unknown id, a dangling or drifted anchor; a list emptied, its first item twice or cut out; an unknown field in
 * every object; group parents that loop.
 */
function mutationsOf(ex: any, deep = 0): Op[][] {
  const out: Op[][] = [[["s", ["zzUnknown"], 1]]];
  const wrong = (v: unknown): unknown =>
    typeof v === "string" ? 5 : typeof v === "number" ? "1" : typeof v === "boolean" ? "true" : Array.isArray(v) ? {} : v === null ? "x" : [];
  const walk = (value: unknown, path: Seg[]): void => {
    const entries: [Seg, unknown][] = Array.isArray(value) ? value.map((v, n) => [n, v]) : isObject(value) ? Object.entries(value) : [];
    for (const [seg, child] of entries) {
      const at = [...path, seg];
      if (!Array.isArray(value)) out.push([["d", at]]);
      out.push([["s", at, null]], [["s", at, wrong(child)]]);
      if (typeof child === "string") {
        out.push([["s", at, ""]]);
        if (/^[a-z]+:|#/.test(child)) out.push([["s", at, `${child}zz`]]);
        if (seg === "hash") out.push([["s", at, "sha256:000000000000"]]);
        if (seg === "file") out.push([["s", at, "src/nope.ts"]]);
      }
      if (typeof child === "number") out.push([["s", at, -1]], [["s", at, 1.5]]);
      if (Array.isArray(child)) {
        out.push([["s", at, []]]);
        if (child.length > 0) out.push([["p", at, [child[0]]]], [["d", [...at, 0]]]);
      }
      if (isObject(child)) out.push([["s", [...at, "zzUnknown"], 1]]);
      walk(child, at);
    }
  };
  walk(ex, []);
  const groups: number[] = (Array.isArray(ex?.nodes) ? ex.nodes : []).flatMap((n: any, i: number) =>
    typeof n?.id === "string" && n.id.startsWith("grp:") ? [i] : [],
  );
  for (const i of groups) out.push([["s", ["nodes", i, "parent"], ex.nodes[i].id]]);
  if (groups.length >= 2) {
    const [a, b] = groups as [number, number];
    out.push([
      ["s", ["nodes", a, "parent"], ex.nodes[b].id],
      ["s", ["nodes", b, "parent"], ex.nodes[a].id],
    ]);
  }
  // groups whose parents loop, named by a view, a member list and an edge; and a chain of groups `deep` long
  // that each hold the next, with a member that holds the first again
  const box = (id: string, parent: string, members: string[]) => ({ id, kind: "group", parent, label: id, members, provenance: { origin: "llm" } });
  const graph = (Array.isArray(ex?.views) ? ex.views : []).findIndex((v: any) => Array.isArray(v?.include));
  const loop: Op[] = [["p", ["nodes"], [box("grp:zza", "grp:zzb", []), box("grp:zzb", "grp:zza", [])]]];
  out.push(loop);
  if (graph >= 0) out.push([...loop, ["p", ["views", graph, "include"], ["grp:zza"]]]);
  if (groups.length > 0) {
    out.push([...loop, ["p", ["nodes", groups[0]!, "members"], ["grp:zzb"]]]);
    out.push([["p", ["nodes"], [box("grp:zzc", ex.nodes[groups[0]!].id, [])]], ["s", ["nodes", groups[0]!, "parent"], "grp:zzc"]]);
  }
  out.push([...loop, ["p", ["edges"], [{ id: "edge:zz", from: "grp:zza", to: "repo", kind: "calls", label: "x", anchors: [], provenance: { origin: "user" } }]]]);
  if (deep > 0) {
    const chain = Array.from({ length: deep }, (_, n) => box(`grp:d${n}`, n === 0 ? "repo" : `grp:d${n - 1}`, [n + 1 < deep ? `grp:d${n + 1}` : "grp:d0"]));
    out.push([["p", ["nodes"], chain]]);
  }
  return out;
}

/** Strict issues, and lenient ones (0 when they are the same). */
function bothModes(ex: unknown, index: any, texts: () => any): [unknown, unknown] {
  const strict = safe(() => core.validateExplainer(ex, index, texts(), { mode: "strict" }));
  const lenient = safe(() => core.validateExplainer(ex, index, texts(), { mode: "lenient" }));
  return [carry(strict, ISSUES_WHOLE), json(lenient) === json(strict) ? 0 : carry(lenient, ISSUES_WHOLE)];
}

{
  const recorded = await recordValidateCalls();
  const indexes: string[] = [];
  const texts: string[] = [];
  const textNo = (text: string | null): number | null => {
    if (text === null) return null;
    if (!texts.includes(text)) texts.push(text);
    return texts.indexOf(text);
  };
  const numbered = (read: Record<string, string | null> | null) =>
    read === null ? null : Object.fromEntries(Object.entries(read).map(([file, text]) => [file, textNo(text)]));
  const calls = recorded.map((call, n) => {
    const index = json(call.index);
    if (!indexes.includes(index)) indexes.push(index);
    // the shortest way to write the explainer: whole, or as changes from one of the five calls before it
    let base = -1;
    let explainer: unknown = call.explainer;
    for (let back = Math.max(0, n - 5); back < n; back++) {
      if (recorded[back].file !== call.file) continue;
      const ops = changes(recorded[back].explainer, call.explainer);
      if (json(ops).length < json(explainer).length) [base, explainer] = [back, ops];
    }
    return [call.file, call.test, base, explainer, indexes.indexOf(index), call.opts, numbered(call.texts), numbered(call.at), call.result];
  });

  // mutations of a few of them: the baseline of validate.test.ts, and explainers with a change record, a review
  // and a flow view
  const firstWith = (test: (call: any) => boolean): number => recorded.findIndex(test);
  const bases = [
    firstWith((c) => c.file.endsWith("validate.test.ts")),
    firstWith((c) => isObject(c.explainer?.change) && c.result.length === 0),
    firstWith((c) => isObject(c.explainer?.review) && c.result.length === 0),
    firstWith((c) => (c.explainer?.views ?? []).some((v: any) => v?.type === "flow" && (v.steps ?? []).some((s: any) => s?.next))),
  ].filter((n) => n >= 0);
  const mutations: unknown[] = [];
  for (const n of bases) {
    const call = recorded[n];
    const m = new core.IndexModel(call.index);
    // on the baseline of validate.test.ts: values that are no text where TypeScript calls a method of an id
    const odd = [5, null, true, {}, [], "delete"];
    const methods: Op[][] =
      n !== bases[0]
        ? []
        : odd.flatMap((value): Op[][] => [
            [["s", ["edges", 0, "via"], ["file:src/queue.ts"]], value === "delete" ? ["d", ["edges", 0, "id"]] : ["s", ["edges", 0, "id"], value]],
            [
              ["s", ["views", 1, "type"], "flow"],
              ["s", ["views", 1, "participants"], ["file:src/worker.ts", value, "sym:src/runner.ts#Runner.dispatch", "file:src/queue.ts"]],
              ["s", ["views", 1, "steps", 0, "from"], "file:src/queue.ts"],
            ],
            [value === "delete" ? ["d", ["views", 1, "id"]] : ["s", ["views", 1, "id"], value]],
          ]);
    for (const ops of [...mutationsOf(call.explainer, n === bases[0] ? 300 : 0), ...methods]) {
      const ex = changed(call.explainer, ops);
      mutations.push([n, ops, ...bothModes(ex, m, () => recordedReader(call.texts, call.at))]);
    }
  }
  write("validate.cases.json", {
    indexes: indexes.map((index) => JSON.parse(index)),
    texts,
    // [test file, test name, base call or -1, explainer or its changes from the base, index, options, texts read
    //  (file -> number in texts, or null), texts of other commits read (commit\0file -> number) or null, issues]
    calls,
    // [call, changes, strict issues, lenient issues or 0 when the same]
    mutations,
  });
}

for (const [name, root, explainerPath] of SOURCE_ROOTS) {
  if (explainerPath === undefined) continue;
  let indexText: string;
  try {
    indexText = readFileSync(join(out, `${name}.index.json`), "utf8");
  } catch {
    continue; // xpl's own index is only there after a full `regenerate.sh`
  }
  const text = readFileSync(join(repo, explainerPath), "utf8");
  const explainer = JSON.parse(text);
  const m = new core.IndexModel(JSON.parse(indexText));
  const real: Record<string, string> = {};
  for (const file of m.files as any[]) {
    try {
      const found = readFileSync(join(repo, root, file.path), "utf8");
      if (core.hashText(found) === file.hash) real[file.path] = found;
    } catch {
      // not in this checkout
    }
  }
  const READERS: Record<string, (file: string) => string | undefined> = {
    real: (file) => real[file],
    none: () => undefined,
    shifted: (file) => (real[file] === undefined ? undefined : SHIFT_LINE + real[file]),
  };
  const others = SOURCE_ROOTS.filter(([other]) => other !== name && other !== "xpl").map(([other]) => other);
  const all = mutationsOf(explainer);
  // xpl's explainer is large and its index slow to search: a sample of its mutations
  const tried = name === "xpl" ? sample(all, 400) : all;
  write(`${name}.validate.json`, {
    explainer: [explainerPath, core.hashText(text)],
    root: [root],
    readable: [Object.keys(real).length],
    // [reader, strict issues, lenient issues or 0]
    readers: Object.keys(READERS).map((which) => [which, ...bothModes(explainer, m, () => new core.TextCache(READERS[which]!))]),
    // the explainer over the index of another fixture: [index name, strict issues, lenient issues or 0], read with no texts
    otherIndexes: others.map((other) => {
      const otherIndex = JSON.parse(readFileSync(join(out, `${other}.index.json`), "utf8"));
      return [other, ...bothModes(explainer, new core.IndexModel(otherIndex), () => new core.TextCache(() => undefined))];
    }),
    // [changes, strict issues, lenient issues or 0], read with the real texts
    mutations: tried.map((ops) => [ops, ...bothModes(changed(explainer, ops), m, () => new core.TextCache(READERS.real!))]),
  });
}

// ─── Added with lint.rs ─────────────────────────────────────────────────────────────────────────
//
// `lint.cases.json` holds what lint.ts answers: `lintExplainer` on the committed explainers and the live
// guides (with and without their index), on explainers made from them by seeded edits (`variants`: the base,
// the edits, the answers), on hand-edited explainers (`odd`), and on every call `packages/cli/test/lint.test.ts`
// makes (`captured`, recorded by running that file under vitest); the text functions on the strings of all
// of them (`texts`); and the exported constants. `xpl.lint.json` (git-ignored, like xpl's index) holds the
// answers about xpl's own explainer. A quote JavaScript cut inside a surrogate pair is made well-formed and
// its answer marked `lossy` (PORTING.md, Decision 4: Rust cuts before the pair).

const { mkdtempSync: lintMkdtemp, rmSync: lintRm, symlinkSync: lintSymlink } = await import("node:fs");
const { spawnSync: lintSpawn } = await import("node:child_process");
const { tmpdir: lintTmpdir } = await import("node:os");

/** What `lintExplainer` answers, as JSON can carry it. */
function lintAnswer(explainer: unknown, index?: unknown): Record<string, unknown> {
  return lintJson(() =>
    core.lintExplainer(explainer, index === undefined ? undefined : new core.ExplainerModel(explainer, index)),
  );
}
function lintJson(make: () => unknown): Record<string, unknown> {
  let result: unknown;
  try {
    result = make();
  } catch (error) {
    return { throws: String((error as Error).message) };
  }
  let lossy = false;
  const text = JSON.stringify(result, (_key, value) => {
    if (typeof value === "string" && !value.isWellFormed()) {
      lossy = true;
      return value.toWellFormed();
    }
    return value;
  });
  return lossy ? { result: JSON.parse(text), lossy } : { result: JSON.parse(text) };
}

/**
 * An answer in short, for the many variants: the hash of the result's JSON and its findings per rule (the whole
 * answer when it is lossy or a throw). A difference names the seed; `regenerate.sh` makes the same variant again.
 */
function lintDigest(answer: Record<string, unknown>): Record<string, unknown> {
  if (!("result" in answer) || answer.lossy) return answer;
  const result = answer.result as { findings: { rule: string }[] };
  const rules: Record<string, number> = {};
  for (const finding of result.findings) rules[finding.rule] = (rules[finding.rule] ?? 0) + 1;
  return { hash: core.hashText(JSON.stringify(result)), rules };
}

/** `[set, path, value]` or `[delete, path]` applied to a copy of `base`; the Rust test applies the same. */
type LintEdit = ["set", (string | number)[], unknown] | ["delete", (string | number)[]];
function applyEdits(base: unknown, edits: LintEdit[]): any {
  const out = structuredClone(base);
  for (const edit of edits) {
    const path = edit[1];
    let at: any = out;
    for (const key of path.slice(0, -1)) {
      at = at === null || typeof at !== "object" ? undefined : at[key];
    }
    if (at === null || typeof at !== "object") continue;
    const last = path[path.length - 1]!;
    if (edit[0] === "set") at[last] = structuredClone(edit[2]);
    else if (Array.isArray(at) && typeof last === "number") at.splice(last, 1);
    else delete at[last];
  }
  // a set past the end leaves a hole, which JSON (and so an explainer file) cannot hold: read back as null
  return JSON.parse(JSON.stringify(out));
}

/** Pieces of reader text that trip (or narrowly miss) every text check, in plain and odd characters. */
const LINT_PIECES = [
  "The queue keeps jobs in order.",
  "It calls the worker.",
  "It also returned the job.",
  "This is where jobs wait.",
  "This series of calls ends here.",
  "There are three workers.",
  "There's one queue per worker.",
  "They check the port.",
  "These are the retries.",
  "Those files hold the jobs.",
  "It's the main loop.",
  "Graph derivation combines the edges.",
  "Discovery uses git to list files.",
  "Rate limiting applies per user.",
  "Job scheduling picks the next job.",
  "Configuration holds the defaults.",
  "Jobs are retried by the runner and were not shown before.",
  "The file is being written, then it is quickly loaded and gets re-sent.",
  "The window keeps from being resized.",
  "Jobs that are retried get started.",
  "The job is based on a timer, and the value is undefined.",
  "We retry the job; our queue keeps it, and let's see what happens to us.",
  "The US region and 1000 us of delay.",
  "We’ve seen it, we’d say.",
  "This robust, seamless, cutting-edge solution leverages a powerful framework in order to delve into it.",
  "In order to a fresh copy, note that it works.",
  "Note that the queue is a first-class citizen of the harness.",
  "Harness the queue and terminate the processes.",
  "Keep in mind that this is basically simply a very easy utilize.",
  "The stub box and the ghost arrows sit on the map.",
  "The node and its edges hold the anchor, and the edge case passes the leading edge.",
  "The tests use a stub, and the stubs show code outside this map.",
  "The authored overlay and the source evidence of an LLM upsert with provenance at a call-site.",
  "All jobs always run, and every worker never stops.",
  "Only the router calls it, and the only caller is called only by tests.",
  "Only when the port is valid does it run; compares only the host part.",
  "All 22 new cases pass, and only 4 of the 22 fail; every one of them.",
  "Not all jobs run, if every worker is busy; almost always.",
  "It does not match at all. After all. All along. Above all.",
  "URL, `TrustedHostMiddleware` and `Host.matches` all call `parse_host_header`.",
  "each route and each endpoint all have one.",
  "It wraps outside everything and guarantees consistent results everywhere for everyone, anything.",
  "A job that fails every attempt goes to the dead letters.",
  "The change only touches download progress, which changes nothing else.",
  "The pool \"manages\" its connections, and it prints \"done\" when the mode \"robust\" or \"eu\" ends.",
  "The list holds \"a\", \"b\" and “we always”.",
  "One — two — three — four.",
  "A step -- then another -- and more.",
  "The function `assembleSymbols` assigns ids with `retryPolicy`, `run_job`, `Queue.push` and `503`.",
  "Values `-1`, `0x1f`, `10_000`, `30s`, `5%`, `null`, `\"utf-8\"`, `/admin/*`, `users/{id}`, `lots/of/:fun`.",
  "Two helper files, `is.ts` and `types.ts`, are left off the map.",
  "Look at `a`, `b`, `c`, `d`, `e` and `f`.",
  "**Bold** text and __bold words__ here, `**kwargs` and 2**8 and __init__.",
  "# A heading in a summary",
  "See [the docs](https://example.com/docs) and [x](./a.ts), not xs[0](y).",
  "TODO: write this part (now: worker)",
  "Where to go next: TODO: where a newcomer starts",
  "TODO_LIST stays, and `TODO` in code.",
  "Read next: the store map, and where to go next.",
  "Read the store code next.",
  "So the map needs an index first.",
  "And then it stops.",
  "e.g. the queue, i.e. the list, etc. vs. the rest.",
  "Ünïcödé façade naïve café — 日本語 text.",
  "Emoji 😀 and 👨‍👩 and 𝐀 in the text 😀😀😀.",
  "The ſtatus and the Kelvin of it is ſhown.",
  "A non-breaking space and a﻿zero width and \u0085next.",
  "Line separator and paragraph separator.",
  "- one item\n- two items\n- [x] done item",
  "1. first\n2) second",
  "> a quote line",
  "| a | b |\n| --- | :-: |\n| one cell | two cells |",
  "```\ncode block\n```",
  "~~~\nother code\n~~~",
  "Step 3",
  "Fix 1: the parser",
  "Note: nothing",
  "parseAccept",
  "ServerErrorMiddleware",
  "WebSocket",
  "f(x) returns",
  "a.b is dotted",
  "Node.js and e.g. this",
  "return x",
  "x == y && z",
  "PR #3472 and a#b",
  "true",
  "",
  "   ",
];

/** Words that tie a sentence to the guide or make it long. */
const LINT_WORDS = [
  ...Object.keys(core.FILLER_WORDS),
  ...Object.keys(core.TOOL_WORDS),
  ...core.ABSOLUTE_WORDS,
  ...core.ABSOLUTE_IDIOMS.map((idiom: { phrase: string }) => idiom.phrase),
  "the",
  "queue",
  "worker",
  "job",
  "runs",
  "is",
  "written",
  "by",
  "It",
  "We",
  "`code`",
  "😀",
  "—",
  ".",
  "\n\n",
];

function lintText(random: () => number): string {
  const pick = <T,>(list: readonly T[]): T => list[Math.floor(random() * list.length)]!;
  const parts: string[] = [];
  const count = 1 + Math.floor(random() * 4);
  for (let i = 0; i < count; i++) {
    const kind = random();
    if (kind < 0.55) parts.push(pick(LINT_PIECES));
    else if (kind < 0.8) {
      const words = Array.from({ length: 3 + Math.floor(random() * 30) }, () => pick(LINT_WORDS));
      parts.push(`${words.join(" ")}.`);
    } else if (kind < 0.9) parts.push(`### ${pick(LINT_PIECES).slice(0, 40)}`);
    else parts.push(pick(LINT_PIECES).repeat(1 + Math.floor(random() * 3)));
  }
  return parts.join(pick([" ", "\n\n", "\n", " ", ". "]));
}

/** Paths of the strings of a value, but not of ids and other structure. */
function textPaths(value: unknown, path: (string | number)[] = [], out: (string | number)[][] = []) {
  if (typeof value === "string") {
    const key = path[path.length - 1];
    if (!["id", "kind", "type", "file", "hash", "schema", "commit", "path", "from", "to", "view", "opens"].includes(String(key)))
      out.push(path);
  } else if (Array.isArray(value)) value.forEach((item, i) => textPaths(item, [...path, i], out));
  else if (value && typeof value === "object")
    for (const [key, item] of Object.entries(value)) textPaths(item, [...path, key], out);
  return out;
}
function allPaths(value: unknown, path: (string | number)[] = [], out: (string | number)[][] = []) {
  if (path.length > 0) out.push(path);
  if (Array.isArray(value)) value.forEach((item, i) => allPaths(item, [...path, i], out));
  else if (value && typeof value === "object")
    for (const [key, item] of Object.entries(value)) allPaths(item, [...path, key], out);
  return out;
}

/** Seeded edits of `base`: text, odd values, and the shapes the structure checks look at. */
function lintEdits(base: any, index: any, random: () => number): LintEdit[] {
  const pick = <T,>(list: readonly T[]): T => list[Math.floor(random() * list.length)]!;
  const edits: LintEdit[] = [];
  const texts = textPaths(base);
  const list = (value: unknown): any[] => (Array.isArray(value) ? value : []);
  const tours = list(base.tours);
  const views = list(base.views);
  const nodes = list(base.nodes);
  const ids = [
    ...nodes.map((n) => n?.id),
    ...list(base.edges).map((e) => e?.id),
    ...list(base.concepts).map((c) => c?.id),
    ...views.flatMap((v) => list(v?.steps).map((s) => s?.id)),
    ...list(index?.files).slice(0, 30).map((f: any) => `file:${f.path}`),
    ...list(index?.symbols).slice(0, 30).map((s: any) => `sym:${s.id}`),
    "dir:src",
    "repo",
    "file:test/queue.test.ts",
    "edge:calls:file:src/a.ts->file:src/b.ts",
    "concept:nothing",
  ].filter((id) => typeof id === "string");
  const files = list(index?.files).map((f: any) => f.path);
  const count = 1 + Math.floor(random() * 6);
  for (let n = 0; n < count; n++) {
    const kind = Math.floor(random() * 28);
    const tourAt = tours.length > 0 ? Math.floor(random() * tours.length) : 0;
    const steps = list(tours[tourAt]?.steps);
    const stepAt = steps.length > 0 ? Math.floor(random() * steps.length) : 0;
    switch (kind) {
      case 0:
      case 1:
      case 2:
      case 3:
        if (texts.length > 0) edits.push(["set", pick(texts), lintText(random)]);
        break;
      case 4:
        if (texts.length > 0) {
          const path = pick(texts);
          edits.push(["set", path, `${String(path.reduce((a: any, k) => a?.[k], base))} ${lintText(random)}`]);
        }
        break;
      case 5: {
        const paths = allPaths(base);
        if (paths.length > 0) edits.push(["set", pick(paths), pick([null, 5, true, [], {}, "x", "", -1.5])]);
        break;
      }
      case 6: {
        const paths = allPaths(base);
        if (paths.length > 0) edits.push(["delete", pick(paths)]);
        break;
      }
      case 7: // a copy of a tour: duplicate-step
        if (tours[tourAt]) edits.push(["set", ["tours", tours.length], { ...tours[tourAt], id: `tour:copy${n}` }]);
        break;
      case 8: // many steps
        if (steps.length > 0)
          edits.push(["set", ["tours", tourAt, "steps"], Array.from({ length: 14 }, (_, i) => ({ ...steps[i % steps.length], id: `s${i}` }))]);
        break;
      case 9: // many concepts
        edits.push([
          "set",
          ["concepts"],
          Array.from({ length: 7 }, (_, i) => ({ id: `concept:c${i}`, label: `Idea ${i}`, summary: lintText(random), related: [pick(ids)] })),
        ]);
        break;
      case 10: // a view nobody shows, a long sequence and a long flow on a tour
        edits.push(["set", ["views", views.length], { id: `view:unused${n}`, type: "graph", title: "Unused", include: ids.slice(0, 3) }]);
        edits.push([
          "set",
          ["views", views.length + 1],
          {
            id: `view:seq${n}`,
            type: "sequence",
            title: "Calls",
            participants: ids.slice(0, 8),
            steps: Array.from({ length: 3 }, (_, i) => ({ id: `view:seq${n}:${i + 1}`, from: ids[0], to: ids[1], label: pick(LINT_PIECES), summary: lintText(random) })),
          },
        ]);
        edits.push([
          "set",
          ["views", views.length + 2],
          {
            id: `view:flow${n}`,
            type: "flow",
            title: "Decision",
            scope: { entryPoints: [pick(ids)] },
            steps: Array.from({ length: 10 }, (_, i) => ({ id: `view:flow${n}:${i + 1}`, label: pick(LINT_PIECES), summary: lintText(random), anchors: [] })),
          },
        ]);
        if (steps.length > 0) {
          edits.push(["set", ["tours", tourAt, "steps", stepAt, "view"], `view:seq${n}`]);
          edits.push(["set", ["tours", tourAt, "steps", (stepAt + 1) % steps.length, "view"], `view:flow${n}`]);
        }
        break;
      case 11: // a map that draws summaries
        if (views.length > 0) {
          const v = Math.floor(random() * views.length);
          edits.push(["set", ["views", v, "boxText"], "summary"]);
          edits.push(["set", ["views", v, "type"], "graph"]);
          nodes.forEach((node, i) => {
            if (random() < 0.5) edits.push(["set", ["nodes", i, "summary"], pick(["Keeps jobs.", "Contains the jobs.", "Running the jobs.", "The queue.", "queue keeps.", "`x` runs.", "Class holds.", lintText(random)])]);
            if (random() < 0.3) edits.push(["set", ["nodes", i, "label"], pick(["queue.ts", "`queue`", "Job queue", "One two three four five six words", "worker"])]);
          });
          edits.push(["set", ["views", v, "include"], nodes.map((node) => node?.id)]);
        }
        break;
      case 12: // a change
        edits.push([
          "set",
          ["change"],
          {
            base: "b".repeat(40),
            head: "c",
            files: [
              ...files.slice(0, 3).map((path: string) => ({ path, status: "modified", hunks: [{ oldStart: 1, oldLines: 1, newStart: 1, newLines: 2 }] })),
              { path: "README.md", status: "modified", hunks: [] },
              { path: "docs/guide.txt", status: "added", hunks: [] },
              { path: "test/x.test.ts", status: "modified", hunks: [] },
              { path: "package-lock.json", status: "modified", hunks: [] },
              { path: "src/moved.ts", status: "renamed", hunks: [] },
              { path: "a/same.ts", status: "added", hunks: [] },
              { path: "b/same.ts", status: "added", hunks: [] },
              { path: pick(["src/new.ts", "readme", "CHANGELOG"]), status: pick(["added", "deleted"]) },
            ],
          },
        ]);
        break;
      case 13: // far ranges
        if (steps.length > 0) {
          const file = files.length > 0 ? pick(files) : "src/a.ts";
          edits.push([
            "set",
            ["tours", tourAt, "steps", stepAt, "code"],
            [1, 60, 130, 200, 290, 2.5].map((line, i) => ({
              file: i === 5 ? "other.ts" : file,
              hash: "h",
              ...(i === 4 ? { at: "base" } : {}),
              resolved: { status: i === 3 ? pick(["ok", "missing"]) : "ok", range: { startLine: line, endLine: line + 3 } },
            })),
          ]);
        }
        break;
      case 14: // focus of every kind
        if (steps.length > 0)
          edits.push(["set", ["tours", tourAt, "steps", stepAt, "focus"], Array.from({ length: 1 + Math.floor(random() * 4) }, () => pick(ids))]);
        break;
      case 15: // an architecture map
        if (views.length > 0) {
          const v = Math.floor(random() * views.length);
          edits.push(["set", ["views", v, "scope"], { root: "repo", depth: 1 }]);
          nodes.forEach((node, i) => {
            if (random() < 0.5) edits.push(["set", ["nodes", i, "role"], pick(["service", "component", "database", null, 5])]);
          });
        }
        break;
      case 16: // a talk
        if (tours[tourAt]) edits.push(["set", ["tours", tourAt, "title"], pick(["Demo talk", "The slides", "presentation: jobs"])]);
        if (steps.length > 0) edits.push(["set", ["tours", tourAt, "steps", stepAt, "note"], `### A step\n\n${LINT_PIECES[24]!.repeat(4)}`]);
        break;
      case 17: // the first and the last step
        if (steps.length > 0) {
          edits.push(["set", ["tours", tourAt, "steps", 0, "note"], pick(["### Edge cases\n\nThe queue.", "### Gotchas first\n\nText.", "### Open questions\n\nWhy."])]);
          edits.push(["set", ["tours", tourAt, "steps", steps.length - 1, "note"], pick(["### Where to go next\n\nRead the store.", "### The end\n\nRead the store map next.", "### Done\n\nThe next job waits.", "Read next: the bus."])]);
        }
        break;
      case 18: // the design level of a live guide
        edits.push(["set", ["tours", tours.length], { id: "tour:live", title: pick(["Jobs in disk.ts", "Jobs survive"]), summary: lintText(random), steps: [
          { id: "design", view: pick(["view:design", "view:x"]), focus: [], note: pick(["### Design\n\nBefore: a. Now: b.\n\nRisk: low.", "### Design\n\nNo risk named.", "**Risk:** none"]) },
        ] }]);
        edits.push(["set", ["views", views.length], { id: "view:design", type: "graph", title: "Design", include: ["grp:design-a", "grp:design-b", pick(ids), "grp:outside"] }]);
        edits.push(["set", ["nodes", nodes.length], { id: "grp:design-a", kind: "group", label: "Store `box`", summary: pick(["Moves `MemoryStore` to disk.", "Starts in src/fresh/ now.", "Calls runJob first.", "Keeps it true, or null."]), members: [pick(ids), 5, "dir:src"] }]);
        edits.push(["set", ["nodes", nodes.length + 1], { id: "grp:design-b", kind: "group", label: "B", members: files.slice(0, 2).map((p: string) => `file:${p}`) }]);
        edits.push(["set", ["nodes", nodes.length + 2], { id: "grp:outside", kind: "group", label: "Out", role: "external", members: [] }]);
        break;
      case 19: // notes without a heading
        if (steps.length > 0)
          edits.push(["set", ["tours", tourAt, "steps", stepAt, "note"], pick(["Fix 1: the parser reads it.", "The parser reads the header.", "A very long first sentence that goes on and on past the limit of eighty characters for a title, really.", "- a list first", "", "### \n\nNo title.", "Note: e.g. this. And more."])]);
        break;
      case 20: // a step summary that repeats its focus
        if (steps.length > 0 && nodes.length > 0) {
          const node = pick(nodes);
          if (typeof node?.summary === "string") {
            edits.push(["set", ["tours", tourAt, "steps", stepAt, "focus"], [node.id]]);
            edits.push(["set", ["tours", tourAt, "steps", stepAt, "note"], `### Why it matters\n\n${node.summary}`]);
          }
        }
        break;
      case 21: // a system map with no arrows: two services that hold nothing
        edits.push(["set", ["views", views.length], { id: `view:sys${n}`, type: "graph", title: "The system", scope: { root: "repo", depth: 1 }, include: ["grp:sys-a", "grp:sys-b"] }]);
        edits.push(["set", ["nodes", nodes.length], { id: "grp:sys-a", kind: "group", label: "Web app", role: pick(["service", "database", null]), members: [] }]);
        edits.push(["set", ["nodes", nodes.length + 1], { id: "grp:sys-b", kind: "group", label: "Worker", role: pick(["service", "component"]), members: [] }]);
        if (steps.length > 0) edits.push(["set", ["tours", tourAt, "steps", stepAt, "view"], `view:sys${n}`]);
        break;
      case 22: // a tour that follows a path over two flows and two maps
        edits.push(["set", ["tours", tours.length], {
          id: `tour:path${n}`,
          title: "How a job runs",
          summary: "A job runs. It ends.",
          steps: [
            { id: "a", view: `view:pa${n}`, focus: [], note: "### The map\n\nThe queue keeps jobs." },
            { id: "b", view: `view:pb${n}`, focus: [], note: "### A flow\n\nThe worker takes one." },
            { id: "c", view: `view:pc${n}`, focus: [], note: "### Another flow\n\nThe worker ends." },
            { id: "d", view: `view:pd${n}`, focus: [], note: "### Another map\n\nThe end." },
          ],
        }]);
        edits.push(["set", ["views", views.length], { id: `view:pa${n}`, type: "graph", title: "Map", include: ["dir:src"] }]);
        edits.push(["set", ["views", views.length + 1], { id: `view:pb${n}`, type: "flow", title: "Flow", steps: [] }]);
        edits.push(["set", ["views", views.length + 2], { id: `view:pc${n}`, type: pick(["flow", "sequence"]), title: "Flow 2", steps: [], participants: [] }]);
        edits.push(["set", ["views", views.length + 3], { id: `view:pd${n}`, type: "graph", title: "Map 2", include: [] }]);
        break;
      case 23: // code names in a note and a summary
        if (steps.length > 0)
          edits.push(["set", ["tours", tourAt, "steps", stepAt, "note"], `### The code\n\n${pick([LINT_PIECES[47], LINT_PIECES[48], LINT_PIECES[49], LINT_PIECES[50]])} ${pick(LINT_PIECES)}`]);
        if (tours[tourAt]) edits.push(["set", ["tours", tourAt, "summary"], `${LINT_PIECES[47]} ${pick(LINT_PIECES)}`]);
        break;
      case 24: // a note that leans on its heading
        if (steps.length > 0)
          edits.push(["set", ["tours", tourAt, "steps", stepAt, "note"], `### The queue\n\n${pick(["So", "But", "And", "Also", "Then", "\"So", "Thence"])}${pick([" ", ", "])}${pick(LINT_PIECES)}`]);
        break;
      case 25: // a long detail
        if (nodes.length > 0)
          edits.push(["set", ["nodes", Math.floor(random() * nodes.length), "detail"], Array.from({ length: 2 + Math.floor(random() * 3) }, () => Array.from({ length: 6 + Math.floor(random() * 14) }, () => pick(LINT_PIECES)).join(" ")).join(pick(["\n\n", "\n- ", " "]))]);
        break;
      case 26: { // a map of a few boxes and many arrows between them
        const boxes = nodes.map((node) => node?.id).filter((id) => typeof id === "string").slice(0, 2 + Math.floor(random() * 3));
        if (boxes.length < 2) break;
        edits.push(["set", ["views", views.length], { id: `view:crowd${n}`, type: "graph", title: "Crowded", include: boxes }]);
        const edges = list(base.edges);
        for (let e = 0; e < 3 * boxes.length; e++)
          edits.push(["set", ["edges", edges.length + e], { id: `edge:crowd${n}-${e}`, from: boxes[e % boxes.length], to: boxes[(e + 1 + Math.floor(e / boxes.length)) % boxes.length], label: `Step ${e}`, anchors: [] }]);
        break;
      }
      default: // a title
        if (tours[tourAt]) edits.push(["set", ["tours", tourAt, "title"], pick(["parseAccept", "Step 2", "How a failed job is retried", "The patch is parsed", "**Bold** title", "A title of many many words that goes on far beyond the limit of twelve words", lintText(random)])]);
    }
  }
  return edits;
}

/** The capture of `packages/cli/test/lint.test.ts`: that file, run with its lint functions recorded. */
function captureCliLintTest(): unknown {
  const work = lintMkdtemp(join(lintTmpdir(), "xpl-lint-capture-"));
  try {
    const recorder = join(work, "recorder.ts");
    writeFileSync(
      recorder,
      `import { writeFileSync } from "node:fs";
import * as real from ${JSON.stringify(join(repo, "packages/cli/src/lint.ts"))};
import { ExplainerModel } from ${JSON.stringify(join(repo, "packages/core/src/index.ts"))};
export * from ${JSON.stringify(join(repo, "packages/cli/src/lint.ts"))};
const calls: unknown[] = [];
const indexes: unknown[] = [];
const indexKeys = new Map<string, number>();
let current = "";
export const setTest = (name: string) => (current = name);
const json = (v: unknown) => JSON.parse(JSON.stringify(v));
export function lintExplainer(explainer: any, model?: any) {
  const ex = json(explainer);
  let modelPart: unknown = null;
  let rebuilt: any;
  if (model) {
    const raw = JSON.stringify(model.index.index);
    let at = indexKeys.get(raw);
    if (at === undefined) {
      at = indexes.length;
      indexes.push(JSON.parse(raw));
      indexKeys.set(raw, at);
    }
    const same = model.explainer === explainer;
    modelPart = { index: at, explainer: same ? null : json(model.explainer) };
    rebuilt = new ExplainerModel(same ? ex : json(model.explainer), JSON.parse(raw));
  }
  let answer: unknown;
  try {
    answer = { result: json(real.lintExplainer(ex, rebuilt)) };
  } catch (error) {
    answer = { throws: String((error as Error).message) };
  }
  calls.push({ fn: "lintExplainer", test: current, explainer: ex, model: modelPart, ...(answer as object) });
  return real.lintExplainer(explainer, model);
}
export function codeLike(text: any) {
  const result = real.codeLike(text);
  calls.push({ fn: "codeLike", test: current, text, result: result ?? null });
  return result;
}
export function isLiteral(text: any) {
  const result = real.isLiteral(text);
  calls.push({ fn: "isLiteral", test: current, text, result });
  return result;
}
export function flush(path: string) {
  writeFileSync(path, JSON.stringify({ indexes, calls }));
}
`,
    );
    const calls = join(work, "calls.json");
    const test = readFileSync(join(repo, "packages/cli/test/lint.test.ts"), "utf8")
      .replace('from "../src/lint.js";', `from ${JSON.stringify(recorder)};`)
      .replace('"./helpers.js"', JSON.stringify(join(repo, "packages/cli/test/helpers.ts")))
      .replace(
        'new URL("../../../skill/code-explainer/reference/cli.md", import.meta.url)',
        JSON.stringify(join(repo, "skill/code-explainer/reference/cli.md")),
      )
      .replace(
        'import { beforeAll, describe, expect, it } from "vitest";',
        `import { afterAll, beforeAll, beforeEach, describe, expect, it } from "vitest";
import { flush, setTest } from ${JSON.stringify(recorder)};
beforeEach((context) => { setTest(context.task.name); });
afterAll(() => flush(${JSON.stringify(calls)}));`,
      );
    writeFileSync(join(work, "lint.capture.test.ts"), test);
    writeFileSync(
      join(work, "vitest.config.mts"),
      `export default { test: { include: ["lint.capture.test.ts"], environment: "node", testTimeout: 180000, hookTimeout: 180000 } };\n`,
    );
    lintSymlink(join(repo, "node_modules"), join(work, "node_modules"));
    const run = lintSpawn(join(repo, "node_modules/.bin/vitest"), ["run", "--config", "vitest.config.mts"], {
      cwd: work,
      encoding: "utf8",
    });
    if (run.status !== 0) throw new Error(`the capture of lint.test.ts failed:\n${run.stdout}\n${run.stderr}`);
    return JSON.parse(readFileSync(calls, "utf8"));
  } finally {
    lintRm(work, { recursive: true, force: true });
  }
}

{
  type Base = { name: string; explainer: any; index: any; ref: Record<string, unknown> };
  const bases: Base[] = [];
  for (const [name, path] of EXPLAINERS) {
    if (name === "xpl") continue;
    const text = readFileSync(join(repo, path), "utf8");
    const index = JSON.parse(readFileSync(join(out, `${name}.index.json`), "utf8"));
    bases.push({ name, explainer: JSON.parse(text), index, ref: { file: path, hash: core.hashText(text), index: `${name}.index.json` } });
  }
  for (const file of readdirSync(join(out, "live")).filter((f) => /^[\w-]+\.json$/.test(f) && !f.endsWith(".patch.json")).sort()) {
    const live = JSON.parse(readFileSync(join(out, "live", file), "utf8"));
    live.guides.forEach((guide: any, i: number) =>
      bases.push({ name: `live/${file}#${guide.name}`, explainer: guide.explainer, index: live.index[0], ref: { live: file, guide: i } }),
    );
  }

  const strings = new Set<string>([...LINT_PIECES, ...STRINGS.filter(whole)]);
  const collect = (value: unknown) => {
    for (const path of textPaths(value)) strings.add(path.reduce((a: any, k) => a?.[k], value) as string);
  };

  const explainers = bases.flatMap((base) => {
    collect(base.explainer);
    return [{ base: base.ref, model: false, ...lintAnswer(base.explainer) }, { base: base.ref, model: true, ...lintAnswer(base.explainer, base.index) }];
  });

  const variants: unknown[] = [];
  bases.forEach((base, b) => {
    const runs = base.ref.live ? 8 : 120;
    for (let run = 0; run < runs; run++) {
      const seed = 1000 * b + run;
      const random = mulberry(seed);
      const edits = lintEdits(base.explainer, base.index, random);
      const edited = applyEdits(base.explainer, edits);
      for (const path of textPaths(edited)) {
        const value = path.reduce((a: any, k) => a?.[k], edited);
        if (typeof value === "string" && random() < 0.2) strings.add(value);
      }
      const plain = lintAnswer(edited);
      const withModel = lintAnswer(edited, base.index);
      variants.push({
        base: base.ref,
        seed,
        edits,
        answer: lintDigest(plain),
        // the answer with the index, when it is another
        model: JSON.stringify(withModel) === JSON.stringify(plain) ? "same" : lintDigest(withModel),
      });
    }
  });

  // the explainers golden.mts made for other modules: inline, and the malformed live guides of
  // `live.cases.json` by their place there
  const odd = [
    ...ODD_EXPLAINERS.map(([name, explainer]) => ({ name, explainer })),
    ...JSON.parse(readFileSync(join(out, "live.cases.json"), "utf8")).guides.map((guide: any, i: number) => ({ name: guide.name, liveCase: i, explainer: guide.explainer })),
  ].map(({ explainer, ...rest }) => {
    const answer = lintAnswer(explainer);
    const withSmall = lintAnswer(explainer, SMALL_INDEX);
    return { ...rest, ...("liveCase" in rest ? {} : { explainer }), answer, model: JSON.stringify(withSmall) === JSON.stringify(answer) ? "same" : withSmall };
  });

  const texts = [...strings].filter(whole).map((text) => ({
    text,
    codeLike: orNull(core.codeLike(text)),
    codeLikeTitle: orNull(core.codeLikeTitle(text)),
    isLiteral: core.isLiteral(text),
    shortText: core.shortText(text),
    quietText: core.quietText(text),
  }));

  write("lint.cases.json", {
    constants: [
      {
        rules: core.LINT_RULES,
        limits: core.LINT_LIMITS,
        filler: core.FILLER_WORDS,
        tool: core.TOOL_WORDS,
        absolute: core.ABSOLUTE_WORDS,
        idioms: core.ABSOLUTE_IDIOMS,
      },
    ],
    explainers,
    variants,
    odd,
    texts,
    captured: [captureCliLintTest()],
  });

  // xpl's own explainer, over its own index when `regenerate.sh` built it
  try {
    const index = JSON.parse(readFileSync(join(out, "xpl.index.json"), "utf8"));
    const path = ".explainer/xpl.explainer.json";
    const text = readFileSync(join(repo, path), "utf8");
    const explainer = JSON.parse(text);
    // the best of five runs, as the Rust test times it
    const timed = (make: () => unknown) => {
      let answer: unknown;
      let ms = Infinity;
      for (let run = 0; run < 5; run++) {
        const start = performance.now();
        answer = make();
        ms = Math.min(ms, performance.now() - start);
      }
      return { answer, ms };
    };
    const plain = timed(() => lintAnswer(explainer));
    // the model is built first: the time is lint's own
    const model = new core.ExplainerModel(explainer, index);
    const withModel = timed(() => lintJson(() => core.lintExplainer(explainer, model)));
    write("xpl.lint.json", {
      explainer: [path, core.hashText(text)],
      answers: [plain.answer, withModel.answer],
      // how long TypeScript took, for the Rust test to print next to its own time
      ms: [plain.ms, withModel.ms],
    });
  } catch (error) {
    if ((error as NodeJS.ErrnoException).code !== "ENOENT") throw error;
  }
}

// ─── Added with apply.rs and user_edits.rs ──────────────────────────────────────────────────────
//
// apply.cases.json   calls      every call of applyPatch that the unit tests of the packages make (core, cli,
//                               viewer), recorded by running them with the function wrapped: the explainer,
//                               the patch, the index, the actor, the texts it read, and the result
//                    userEdits  every call of applyUserEdits, the same way
// <name>.apply.json  the committed explainers over their index: patches of every kind, by both actors, on the
//                    explainer as it is and on explainers changed one field at a time
// user-edits.cases.json  makeUserEdit, makeGraphEdits and applyUserEdits on the committed explainers of the
//                    fixtures: edits of every collection, edits forged at the trust boundary, graph actions
//
// An explainer is carried as the changes from an earlier one (`changes()` above), and a result's explainer as the
// changes from the explainer it was given. A result is `{ ok, ex: changes, issues, changed }` or `{ throws }`.

/** Every call the unit tests of the packages make to applyPatch and applyUserEdits, in a stable order. */
async function recordApplyCalls(): Promise<{ apply: any[]; edits: any[] }> {
  const { execFileSync } = await import("node:child_process");
  const { mkdtempSync, rmSync } = await import("node:fs");
  const { tmpdir } = await import("node:os");
  const dir = mkdtempSync(join(tmpdir(), "xpl-apply-"));
  try {
    writeFileSync(
      join(dir, "setup.ts"),
      `import { vi, expect } from "vitest";
import { appendFileSync } from "node:fs";
const { repo } = vi.hoisted(() => ({ repo: process.env.XPL_REPO! }));
async function tools() {
  const anchors: any = await import(repo + "/packages/core/src/anchors.ts");
  const im: any = await import(repo + "/packages/core/src/index-model.ts");
  return { anchors, im };
}
function recorder(anchors: any, getText: any) {
  const cache = anchors.toTextCache(getText);
  const texts: Record<string, string | null> = {};
  const at: Record<string, string | null> = {};
  const read = cache.getText, readAt = cache.getTextAt;
  const recorded = new anchors.TextCache(
    (file: string) => { const text = read(file); texts[file] = text ?? null; return text; },
    readAt === undefined ? undefined : (commit: string, file: string) => { const text = readAt(commit, file); at[commit + "\\0" + file] = text ?? null; return text; },
  );
  return { recorded, texts, at: () => (readAt === undefined ? null : at) };
}
function where() {
  const state = expect.getState();
  return { file: (state.testPath ?? "").slice(repo.length + 1), test: state.currentTestName ?? null };
}
const plain = (value: any) => { const text = JSON.stringify(value); return text === undefined ? null : JSON.parse(text); };
function indexOf(im: any, index: any) {
  const raw = im.asIndexModel(index).index;
  return { ...raw, root: "" };
}
vi.mock(process.env.XPL_REPO + "/packages/core/src/apply.ts", async (importOriginal) => {
  const orig: any = await importOriginal();
  const { anchors, im } = await tools();
  return {
    ...orig,
    applyPatch(explainer: any, patch: any, index: any, getText: any, opts: any) {
      const r = recorder(anchors, getText);
      const call: any = { ...where(), explainer: plain(explainer), patch: patch === undefined ? { undefined: true } : plain(patch), index: indexOf(im, index), actor: opts?.actor ?? null };
      let result: any;
      try {
        result = orig.applyPatch(explainer, patch, index, r.recorded, opts);
      } catch (error) {
        appendFileSync(process.env.XPL_APPLY_CALLS!, JSON.stringify({ kind: "apply", ...call, texts: r.texts, at: r.at(), result: { throws: (error as Error).message } }) + "\\n");
        throw error;
      }
      appendFileSync(process.env.XPL_APPLY_CALLS!, JSON.stringify({ kind: "apply", ...call, texts: r.texts, at: r.at(), result: { ok: result.ok, explainer: plain(result.explainer), issues: result.issues, changed: result.changed } }) + "\\n");
      return result;
    },
  };
});
vi.mock(process.env.XPL_REPO + "/packages/core/src/user-edits.ts", async (importOriginal) => {
  const orig: any = await importOriginal();
  const { anchors, im } = await tools();
  return {
    ...orig,
    applyUserEdits(explainer: any, input: any, index: any, getText: any) {
      const r = recorder(anchors, getText);
      const call: any = { ...where(), explainer: plain(explainer), input: input === undefined ? { undefined: true } : plain(input), index: indexOf(im, index) };
      let result: any;
      try {
        result = orig.applyUserEdits(explainer, input, index, r.recorded);
      } catch (error) {
        appendFileSync(process.env.XPL_APPLY_CALLS!, JSON.stringify({ kind: "edits", ...call, texts: r.texts, at: r.at(), result: { throws: (error as Error).message, conflict: (error as any).conflict ?? null } }) + "\\n");
        throw error;
      }
      appendFileSync(process.env.XPL_APPLY_CALLS!, JSON.stringify({ kind: "edits", ...call, texts: r.texts, at: r.at(), result: { explainer: plain(result.explainer), inverse: plain(result.inverse) } }) + "\\n");
      return result;
    },
  };
});
`,
    );
    writeFileSync(
      join(dir, "vitest.config.mjs"),
      `export default { test: { root: process.env.XPL_REPO, include: ["packages/{core,cli,viewer}/test/**/*.test.{ts,tsx}"], exclude: ["**/node_modules/**", "**/dist/**", "**/e2e/**"], setupFiles: [${json(join(dir, "setup.ts"))}], environment: "node", testTimeout: 180000, hookTimeout: 180000 } };\n`,
    );
    const calls = join(dir, "calls.jsonl");
    writeFileSync(calls, "");
    try {
      execFileSync("npx", ["vitest", "run", "--config", join(dir, "vitest.config.mjs")], {
        cwd: repo,
        env: { ...process.env, XPL_REPO: repo, XPL_APPLY_CALLS: calls },
        stdio: ["ignore", "ignore", "inherit"],
        maxBuffer: 1 << 30,
      });
    } catch {
      // a test that fails here (a slow machine, a missing tool) only takes its own calls away
      console.error("apply.cases.json: some unit tests failed while recording; their calls are kept as recorded");
    }
    const lines = readFileSync(calls, "utf8").split("\n").filter((line) => line !== "");
    const byFile = new Map<string, any[]>();
    // the test files run side by side: each file's calls are in order, the files are not
    for (const line of lines) {
      const call = JSON.parse(line);
      byFile.set(call.file, [...(byFile.get(call.file) ?? []), call]);
    }
    const all = [...byFile.keys()].sort().flatMap((file) => byFile.get(file)!);
    return { apply: all.filter((c) => c.kind === "apply"), edits: all.filter((c) => c.kind === "edits") };
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

/**
 * A result of applyPatch as a golden file carries it: the explainer as changes from the one given, long values as
 * their hash (`carry()`).
 */
function applyResult(given: unknown, result: any, issuesWhole = CARRY_WHOLE): unknown {
  if (result.throws !== undefined) return { throws: result.throws };
  const after = plain(result.explainer);
  const ops = changes(given, after);
  return {
    ok: result.ok,
    // a long list of changes is carried as the hash of the whole explainer
    ex: json(ops).length <= CARRY_WHOLE ? ops : { digest: [1, digest(after)] },
    issues: carry(result.issues, issuesWhole),
    changed: result.changed,
  };
}

const plain = (value: unknown): any => {
  const text = JSON.stringify(value);
  return text === undefined ? null : JSON.parse(text);
};

/** Writes recorded calls: the explainers as changes from an earlier call, indexes and texts numbered. */
function writeApplyCalls(name: string, applies: any[], edits: any[]): void {
  // an index larger than this (xpl's own) is left out with its calls
  const MAX_INDEX = 2_000_000;
  const indexes: string[] = [];
  const texts: string[] = [];
  const textNo = (text: string | null): number | null => {
    if (text === null) return null;
    let n = texts.indexOf(text);
    if (n === -1) n = texts.push(text) - 1;
    return n;
  };
  const numbered = (read: Record<string, string | null> | null) =>
    read === null ? null : Object.fromEntries(Object.entries(read).map(([file, text]) => [file, textNo(text)]));
  const pack = (all: any[]) => {
    const list = all.filter((call) => json(call.index).length <= MAX_INDEX);
    return list.map((call, n) => {
      const index = json(call.index);
      if (!indexes.includes(index)) indexes.push(index);
      // the shortest way to write the explainer: whole, or as changes from one of the five calls before it
      let base = -1;
      let explainer: unknown = call.explainer;
      for (let back = Math.max(0, n - 5); back < n; back++) {
        if (list[back].file !== call.file) continue;
        const ops = changes(list[back].explainer, call.explainer);
        if (json(ops).length < json(explainer).length) [base, explainer] = [back, ops];
      }
      return { call, base, explainer, index: indexes.indexOf(index) };
    });
  };
  const calls = pack(applies);
  const userEdits = pack(edits);
  write(name, {
    indexes: indexes.map((index) => JSON.parse(index)),
    texts,
    // [test file, test name, base call or -1, explainer or its changes from the base, patch, index, actor, texts
    //  read (file -> number in texts, or null), texts of other commits read (commit\0file -> number) or null,
    //  result]
    calls: calls.map(({ call, base, explainer, index }) => [
      call.file,
      call.test,
      base,
      explainer,
      call.patch,
      index,
      call.actor,
      numbered(call.texts),
      numbered(call.at),
      applyResult(call.explainer, call.result),
    ]),
    // [test file, test name, base call or -1, explainer or its changes, edits, index, texts, texts at, result:
    //  { ex: changes, inverse } or { throws, conflict }]
    userEdits: userEdits.map(({ call, base, explainer, index }) => [
      call.file,
      call.test,
      base,
      explainer,
      call.input,
      index,
      numbered(call.texts),
      numbered(call.at),
      call.result.throws !== undefined
        ? call.result
        : { ex: changes(call.explainer, call.result.explainer), inverse: call.result.inverse },
    ]),
  });
}

{
  const recorded = await recordApplyCalls();
  // apply.all.json: every call (git ignores it); apply.cases.json: every call of core's tests, and twelve of
  // each other test file
  writeApplyCalls("apply.all.json", recorded.apply, recorded.edits);
  const files = [...new Set(recorded.apply.map((call) => call.file))];
  const some = files.flatMap((file) => {
    const own = recorded.apply.filter((call) => call.file === file);
    return file.startsWith("packages/core/") ? own : sample(own, 12);
  });
  writeApplyCalls("apply.cases.json", some, recorded.edits);
}

/**
 * The patches tried on a committed explainer: every element sent back as it is, with a field changed, cleared,
 * of the wrong type or unknown, removed; new elements of every kind; user-locked fields; ids twice; anchors that
 * cannot be built; step and include edits; a review. `[patch, actor]` pairs.
 */
function applyPatchesOf(ex: any, m: any, readers: Record<string, (file: string) => string | undefined>, perList: number): [unknown, string][] {
  const out: [unknown, string][] = [[{}, "llm"], [{}, "user"]];
  const both = (patch: unknown) => out.push([patch, "llm"], [patch, "user"]);
  const lists = ["nodes", "edges", "concepts", "views", "tours"] as const;
  const wrong = (v: unknown): unknown =>
    typeof v === "string" ? 5 : typeof v === "number" ? "1" : typeof v === "boolean" ? "true" : Array.isArray(v) ? {} : v === null ? "x" : [];
  for (const list of lists) {
    const items: any[] = sample((ex[list] ?? []).filter((e: any) => typeof e?.id === "string"), perList);
    for (const e of items) {
      both({ [list]: [e] });
      both({ [list]: [{ id: e.id, ...(list === "views" || list === "tours" ? { title: "Changed" } : { summary: "Changed." }) }] });
      both({ remove: [e.id] });
      out.push([{ [list]: [{ id: e.id, zzUnknown: 1 }] }, "llm"]);
      for (const [key, value] of Object.entries(e)) {
        if (key === "id") continue;
        out.push([{ [list]: [{ id: e.id, [key]: null }] }, "llm"]);
        out.push([{ [list]: [{ id: e.id, [key]: wrong(value) }] }, "user"]);
      }
      if (Array.isArray(e.anchors) && e.anchors.length > 0) {
        // stored anchors sent back as inputs (with their hash), and with a stale hash
        both({ [list]: [{ id: e.id, anchors: e.anchors.map(({ resolved, ...rest }: any) => rest) }] });
        const { resolved, ...first } = e.anchors[0];
        out.push([{ [list]: [{ id: e.id, anchors: [{ ...first, hash: "sha256-v2:000000000000" }] }] }, "llm"]);
      }
      if (list === "views" && Array.isArray(e.steps) && e.steps.length > 0) {
        const step = e.steps[0];
        both({ views: [{ id: e.id, stepsUpdate: [{ id: step.id, summary: "One step." }] }] });
        out.push([{ views: [{ id: e.id, stepsUpdate: [{ id: `${step.id}zz`, label: "x" }] }] }, "llm"]);
        out.push([{ views: [{ id: e.id, stepsUpdate: [{ id: step.id, summary: null, edge: null }, { id: step.id, label: "twice" }] }] }, "llm"]);
        out.push([{ views: [{ id: e.id, steps: e.steps.slice(1) }] }, "llm"]);
        out.push([{ remove: [step.id] }, "llm"]);
        out.push([{ views: [{ id: e.id, stepsUpdate: [{ id: step.id, label: "x" }] }], remove: [step.id] }, "llm"]);
      }
      if (list === "views" && Array.isArray(e.include)) {
        const fresh = (m.files ?? []).map((f: any) => `file:${f.path}`).find((id: string) => !e.include.includes(id));
        both({ views: [{ id: e.id, includeAdd: [fresh ?? "file:zz.ts"], includeRemove: e.include.slice(0, 1) }] });
        out.push([{ views: [{ id: e.id, includeRemove: ["file:zz-not-there.ts"] }] }, "llm"]);
        out.push([{ views: [{ id: e.id, includeAdd: ["file:zz-not-there.ts"] }] }, "llm"]);
        out.push([{ views: [{ id: e.id, includeAdd: e.include.slice(0, 1), includeRemove: e.include.slice(0, 1) }] }, "llm"]);
      }
      if (list === "tours" && Array.isArray(e.steps) && e.steps.length > 0) {
        both({ tours: [{ id: e.id, stepsUpdate: [{ id: e.steps[0].id, note: "A note.", code: null }] }] });
        out.push([{ tours: [{ id: e.id, stepsUpdate: [{ id: "zz-step", note: "x" }] }] }, "llm"]);
      }
    }
  }
  const files: any[] = m.files ?? [];
  const symbols: any[] = (m.symbols ?? []).filter((s: any) => s.kind !== "module");
  const file = files.find((f: any) => symbols.some((s) => s.file === f.path))?.path ?? files[0]?.path ?? "src/a.ts";
  const symbol = symbols.find((s: any) => s.file === file);
  const view = (ex.views ?? []).find((v: any) => typeof v?.id === "string")?.id ?? "view:zz";
  // new elements of every kind
  both({
    nodes: [
      { id: "grp:zz-new", label: "New", members: [`file:${file}`] },
      { id: `file:${file}`, summary: "A file." },
      ...(symbol ? [{ id: `sym:${file}#${symbol.path}`, summary: "A symbol.", anchors: [{ file, symbol: symbol.path, role: "definition" }] }] : []),
    ],
    edges: [{ id: `edge:calls:file:${file}->grp:zz-new`, summary: "x" }, { id: "edge:zz-new", from: `file:${file}`, to: "grp:zz-new", kind: "uses", label: "uses" }],
    concepts: [{ id: "concept:zz-new", label: "New", related: ["grp:zz-new"] }],
    views: [
      { id: "view:zz-graph", type: "graph", title: "G", includeAdd: ["grp:zz-new", `file:${file}`] },
      ...(symbol
        ? [{ id: "view:zz-seq", type: "sequence", title: "S", participants: [`file:${file}`, "grp:zz-new"], steps: [{ id: "zz-seq:1", from: `file:${file}`, to: "grp:zz-new", label: "go", kind: "call", anchors: [{ file, symbol: symbol.path, role: "call-site" }] }] }]
        : []),
    ],
    tours: [{ id: "tour:zz-new", title: "T", steps: [{ id: "s1", view: "view:zz-graph", focus: ["grp:zz-new"], note: "N" }] }],
  });
  // a failed element is assumed to exist where it is referenced; ids twice; upserted and removed
  out.push([{ concepts: [{ id: "concept:zz-broken" }], tours: [{ id: "tour:zz", title: "x", steps: [{ id: "s1", view, focus: ["concept:zz-broken"] }] }] }, "llm"]);
  out.push([{ concepts: [{ id: "concept:zz", label: "a" }, { id: "concept:zz", label: "b" }] }, "llm"]);
  out.push([{ concepts: [{ id: "concept:zz", label: "a" }], remove: ["concept:zz", "concept:zz-missing"] }, "llm"]);
  // anchors that cannot be built
  out.push([
    {
      concepts: [
        {
          id: "concept:zz-anchors",
          label: "x",
          anchors: [
            { file, symbol: "ZzNope", role: "definition" },
            { file: "src/zz-nope.ts", role: "usage" },
            ...(symbol ? [{ file, symbol: symbol.path, find: "zz-not-there", role: "usage" }, { file, symbol: symbol.path, span: { from: 0, to: 9999 }, role: "definition" }] : []),
            { file, span: { from: 0, to: 0 }, role: "definition" },
          ],
        },
      ],
      edges: [{ id: "edge:zz-evidence", from: `file:${file}`, to: "repo", kind: "calls", label: "x", anchors: [{ file, symbol: "ZzNope", role: "call-site" }] }],
    },
    "llm",
  ]);
  // fields named like members of Object.prototype (`__proto__` is an own key only when JSON.parse makes it)
  for (const key of ["constructor", "toString", "__proto__", "hasOwnProperty", "valueOf"]) {
    for (const value of ['"boom"', "5", "null", "{}"]) {
      const concept = (ex.concepts ?? []).find((c: any) => typeof c?.id === "string")?.id ?? "concept:zz";
      out.push([JSON.parse(`{"concepts":[{"id":"${concept}",${JSON.stringify(key)}:${value}}]}`), "llm"]);
    }
    out.push([JSON.parse(`{"views":[{"id":"view:zz-proto","type":"graph","title":"T","include":["repo"],${JSON.stringify(key)}:"x"}]}`), "user"]);
    out.push([JSON.parse(`{"scope":{${JSON.stringify(key)}:"x"}}`), "llm"]);
  }
  // the top of the patch
  both({ title: "A new title", scope: { audience: "Everyone" } });
  out.push([{ title: "", scope: { level: 1 }, node: [], change: {} }, "llm"]);
  out.push([{ review: null }, "user"], [{ review: null }, "llm"]);
  try {
    const scope = { content: "all", source: "anchored" };
    const fingerprint = core.reviewFingerprint(ex, m, new core.TextCache(readers.real!), scope);
    const review = { reviewer: "golden", reviewedAt: "2026-01-01T00:00:00.000Z", scope, omissions: [], fingerprint };
    out.push([{ review }, "user"], [{ review }, "llm"], [{ review: { ...review, fingerprint: { ...fingerprint, contentHash: "sha256-v2:000000000000" } } }, "user"]);
  } catch {
    // an explainer whose content cannot be fingerprinted gets no review patch
  }
  return out;
}

/** The stored explainer with its first element of each list owned by the user: by origin, or by userFields. */
function lockedOf(ex: any): any[] {
  const out: any[] = [];
  for (const list of ["nodes", "edges", "concepts", "views", "tours"]) {
    if (!Array.isArray(ex[list]) || ex[list].length === 0) continue;
    for (const provenance of [
      { origin: "user" },
      { origin: "llm", commit: "c0", userFields: ["summary", "label", "title", "include", "steps", "anchors", "members"] },
    ]) {
      const copy = structuredClone(ex);
      copy[list][0].provenance = provenance;
      out.push(copy);
    }
  }
  // what a hand-edited file can hold in place of a provenance and its userFields
  for (const list of ["nodes", "concepts", "views", "tours"]) {
    if (!Array.isArray(ex[list]) || ex[list].length === 0) continue;
    const junk: unknown[] = [null, "x", 5, true, [], { origin: "llm", userFields: "summary" }, { origin: "static", userFields: 5 }, { origin: "llm", userFields: {} }, { origin: "llm", userFields: true }, { origin: "llm", userFields: null }, { origin: "llm", userFields: ["summary", 5, null, "summary"] }];
    for (const provenance of junk) {
      const copy = structuredClone(ex);
      copy[list][0].provenance = provenance;
      out.push(copy);
    }
  }
  return out;
}

for (const [name, root, explainerPath] of SOURCE_ROOTS) {
  if (explainerPath === undefined) continue;
  let indexText: string;
  try {
    indexText = readFileSync(join(out, `${name}.index.json`), "utf8");
  } catch {
    continue; // xpl's own index is only there after a full `regenerate.sh`
  }
  const text = readFileSync(join(repo, explainerPath), "utf8");
  const explainer = JSON.parse(text);
  const index = JSON.parse(indexText);
  const m = new core.IndexModel(index);
  const real: Record<string, string> = {};
  for (const file of m.files as any[]) {
    try {
      const found = readFileSync(join(repo, root, file.path), "utf8");
      if (core.hashText(found) === file.hash) real[file.path] = found;
    } catch {
      // not in this checkout
    }
  }
  const READERS: Record<string, (file: string) => string | undefined> = {
    real: (file) => real[file],
    shifted: (file) => (real[file] === undefined ? undefined : SHIFT_LINE + real[file]),
  };
  const xpl = name === "xpl";
  const run = (ex: any, patch: unknown, actor: string, reader: string) =>
    applyResult(ex, safe(() => core.applyPatch(ex, patch, m, new core.TextCache(READERS[reader]!), { actor })), ISSUES_WHOLE);
  const patches = applyPatchesOf(explainer, index, READERS, xpl ? 6 : 1000);
  // the same patches on the explainer with its anchors drifted, a sample of them
  const shifted = sample(patches, xpl ? 20 : 200);
  const locked = lockedOf(explainer);
  const lockPatches = (ex: any): [unknown, string][] =>
    ["nodes", "edges", "concepts", "views", "tours"].flatMap((list) => {
      const e = ex[list]?.[0];
      if (!e) return [];
      const touch = list === "views" || list === "tours" ? { title: "Changed" } : { summary: "Changed.", label: "Changed" };
      return [
        [{ [list]: [{ id: e.id, ...touch }] }, "llm"],
        [{ [list]: [{ id: e.id, ...touch }] }, "user"],
        [{ remove: [e.id] }, "llm"],
        ...(Array.isArray(e.anchors) && e.anchors.length > 0 ? [[{ [list]: [{ id: e.id, anchors: e.anchors }] }, "llm"]] : []),
        ...(Array.isArray(e.include) ? [[{ [list]: [{ id: e.id, include: e.include.slice(1), includeAdd: ["repo"] }] }, "llm"]] : []),
      ] as [unknown, string][];
    });
  // the explainer changed one field at a time (junk a hand-edited file can hold), with a few patches each
  const mutationPatches = (ex: any): [unknown, string][] => {
    const firstOf = (list: string) => (Array.isArray(ex[list]) ? ex[list].find((e: any) => typeof e?.id === "string") : undefined);
    const touch: any = {};
    for (const list of ["nodes", "edges", "concepts"]) {
      const e = firstOf(list);
      if (e) touch[list] = [{ id: e.id, summary: "Touched." }];
    }
    const v = firstOf("views");
    if (v) touch.views = [{ id: v.id, title: "Touched", ...(Array.isArray(v.steps) && typeof v.steps[0]?.id === "string" ? { stepsUpdate: [{ id: v.steps[0].id, summary: "x" }] } : {}) }];
    const t = firstOf("tours");
    if (t) touch.tours = [{ id: t.id, title: "Touched" }];
    const c = firstOf("concepts");
    return [
      [touch, "llm"],
      [touch, "user"],
      [{ remove: c ? [c.id, "concept:zz-missing"] : ["concept:zz-missing"] }, "llm"],
    ];
  };
  const mutations = sample(mutationsOf(explainer), xpl ? 60 : 400);
  write(`${name}.apply.json`, {
    explainer: [explainerPath, core.hashText(text)],
    root: [root],
    readable: [Object.keys(real).length],
    // [patch, actor, reader, result]
    patches: [
      ...patches.map(([patch, actor]) => [patch, actor, "real", run(explainer, patch, actor, "real")]),
      ...shifted.map(([patch, actor]) => [patch, actor, "shifted", run(explainer, patch, actor, "shifted")]),
    ],
    // [changes, patch, actor, result]: patches on the explainer with an element owned by the user, read with the
    //  real texts
    locked: locked.flatMap((ex) => {
      const ops = changes(explainer, ex);
      return lockPatches(ex).map(([patch, actor]) => [ops, patch, actor, run(ex, patch, actor, "real")]);
    }),
    // [changes, patch, actor, result]: patches on the explainer changed, read with the real texts
    mutations: mutations.flatMap((ops) => {
      const ex = changed(explainer, ops);
      return mutationPatches(ex).map(([patch, actor]) => [ops, patch, actor, run(ex, patch, actor, "real")]);
    }),
  });
}

// user-edits.cases.json: applyUserEdits and makeGraphEdits on the committed explainers of the fixtures, with edits
// made by makeUserEdit, forged at the trust boundary, and graph actions on every graph view, also on views whose
// include, hidden or layout is not what its type says.
{
  const answer = (make: () => unknown): unknown => {
    try {
      return { ok: JSON.parse(JSON.stringify(make())) };
    } catch (error) {
      return { throws: (error as Error).message, conflict: (error as any).conflict ?? null };
    }
  };
  const fixtures: unknown[] = [];
  for (const [name, root, explainerPath] of SOURCE_ROOTS) {
    if (explainerPath === undefined || name === "xpl") continue;
    const ex = JSON.parse(readFileSync(join(repo, explainerPath), "utf8"));
    const m = new core.IndexModel(JSON.parse(readFileSync(join(out, `${name}.index.json`), "utf8")));
    const real: Record<string, string> = {};
    for (const file of m.files as any[]) {
      try {
        const found = readFileSync(join(repo, root, file.path), "utf8");
        if (core.hashText(found) === file.hash) real[file.path] = found;
      } catch {
        // not in this checkout
      }
    }
    const texts = () => new core.TextCache((file: string) => real[file]);
    const first = (list: string) => (ex[list] ?? []).find((e: any) => typeof e?.id === "string");
    const graphs = (ex.views ?? []).filter((v: any) => v?.type === "graph");
    const fileIds = (m.files as any[]).map((f) => `file:${f.path}`);
    // [collection, id, after]: makeUserEdit, then applyUserEdits of what it made
    const made: [string, string, unknown][] = [
      ["nodes", fileIds[0]!, { summary: "Mine." }],
      ["nodes", fileIds[0]!, { label: "L", detail: null }],
      ["nodes", first("nodes")?.id ?? "grp:zz", { summary: null, anchors: [] }],
      ["nodes", first("nodes")?.id ?? "grp:zz", { members: fileIds.slice(0, 2) }],
      ["nodes", "file:zz-missing.ts", { summary: "x" }],
      ["edges", first("edges")?.id ?? "edge:zz", { label: "Renamed", summary: "S." }],
      ["edges", "edge:zz-missing", { label: "x" }],
      ["concepts", first("concepts")?.id ?? "concept:zz", { related: [fileIds[0]!], detail: "D." }],
      ["concepts", first("concepts")?.id ?? "concept:zz", { related: ["concept:zz-missing"] }],
      ...graphs.slice(0, 3).flatMap((v: any): [string, string, unknown][] => [
        ["views", v.id, { include: [...(v.include ?? [])].reverse() }],
        ["views", v.id, { hidden: null, layout: { [fileIds[0]!]: { x: 1.5, y: -2 } } }],
        ["views", v.id, { layout: { [fileIds[0]!]: { x: 1, y: 2, z: 3 } } }],
        ["views", v.id, { title: "No." }],
      ]),
      ["views", (ex.views ?? []).find((v: any) => v?.type !== "graph")?.id ?? "view:zz", { include: [] }],
      ["groups", "grp:zz-new", { node: { label: "New", parent: "repo", members: fileIds.slice(0, 1), anchors: [] } }],
      ["groups", first("nodes")?.id ?? "grp:zz", { node: null }],
      ["groups", fileIds[0]!, { node: null }],
    ];
    const edits = made.map(([collection, id, after]) => {
      const made_ = answer(() => core.makeUserEdit(ex, m, collection, id, after));
      const applied = "ok" in (made_ as any) ? answer(() => core.applyUserEdits(ex, [(made_ as any).ok], m, texts())) : null;
      return [collection, id, after, made_, applied === null ? null : withChanges(applied)];
    });
    const valid = edits.filter((e) => "ok" in (e[3] as any)).map((e) => (e[3] as any).ok);
    const someEdit = valid[0] ?? { collection: "nodes", id: fileIds[0], before: { summary: null }, after: { summary: "x" } };
    // inputs forged at the trust boundary
    const forged: unknown[] = [
      null, 5, "x", {}, [], Array.from({ length: 33 }, () => someEdit), [null], [5],
      [{ ...someEdit, extra: 1 }], [{ ...someEdit, collection: ["nodes"] }], [{ ...someEdit, collection: [someEdit.collection] }],
      [{ ...someEdit, collection: "tours" }], [{ ...someEdit, id: "x".repeat(201) }], [{ ...someEdit, id: 5 }],
      [someEdit, someEdit], [{ ...someEdit, before: {} }], [{ ...someEdit, after: { summary: 5 } }],
      [{ ...someEdit, before: { zz: null } }], [{ ...someEdit, before: { ...someEdit.before, summary: "stale" } }],
      [{ collection: "groups", id: "grp:zz-new", before: { node: null }, after: { node: null } }],
      [{ collection: "groups", id: "grp:zz-new", before: { node: null }, after: { node: { label: "N", parent: "repo", members: [], anchors: [], zz: 1 } } }],
      [{ collection: "views", id: graphs[0]?.id ?? "view:zz", before: { layout: null }, after: { layout: { a: { x: "1", y: 2 } } } }],
      [{ collection: "views", id: graphs[0]?.id ?? "view:zz", before: { include: null }, after: { include: [1] } }],
      valid.slice(0, 32),
    ];
    const boundary = forged.map((input) => [input, withChanges(answer(() => core.applyUserEdits(ex, input, m, texts())))]);
    // graph actions on each graph view, as it is and with loose include, hidden and layout
    const loose = (v: any, over: Record<string, unknown>) => ({ ...ex, views: ex.views.map((x: any) => (x === v ? { ...x, ...over } : x)) });
    const graph: unknown[] = [];
    for (const v of graphs.slice(0, 4)) {
      const inc: string[] = (v.include ?? []).filter((id: unknown) => typeof id === "string");
      const group = inc.find((id) => id.startsWith("grp:"));
      const actions: unknown[] = [
        { type: "group", id: "grp:zz-made", label: " Made ", members: inc.slice(0, 2) },
        { type: "group", id: "grp:zz-made", label: "Made", members: inc.slice(0, 3) },
        { type: "group", id: "grp:zz-made", label: "  ", members: inc.slice(0, 2) },
        { type: "group", id: inc[0] ?? "grp:zz", label: "Taken", members: inc.slice(0, 2) },
        { type: "ungroup", id: group ?? "grp:zz" },
        { type: "ungroup", id: inc[0] ?? "grp:zz" },
        { type: "hide", ids: inc.slice(0, 2) },
        { type: "hide", ids: [] },
        { type: "restore", ids: inc.slice(0, 1) },
        { type: "pin", id: inc[0] ?? "repo", position: { x: 3, y: 4 } },
        { type: "pin", id: "file:zz-missing.ts", position: { x: 3, y: 4 } },
        { type: "reset" },
        { type: "reset", ids: inc.slice(0, 1) },
      ];
      const variants: [string, any][] = [
        ["as is", ex],
        ["include text", loose(v, { include: inc.join(" ") })],
        ["hidden text", loose(v, { hidden: inc[0] ?? "x" })],
        ["hidden number", loose(v, { hidden: 5 })],
        ["layout text", loose(v, { layout: "ab" })],
        ["layout list", loose(v, { layout: [{ x: 1, y: 1 }] })],
      ];
      for (const [variant, e] of variants)
        for (const action of actions) {
          const made_ = answer(() => core.makeGraphEdits(e, m, v.id, action));
          const applied = "ok" in (made_ as any) ? withChanges(answer(() => core.applyUserEdits(e, (made_ as any).ok, m, texts())), e) : null;
          graph.push([v.id, variant, changes(ex, e), action, made_, applied]);
        }
    }
    graph.push(["view:zz-missing", "as is", [], { type: "reset" }, answer(() => core.makeGraphEdits(ex, m, "view:zz-missing", { type: "reset" })), null]);
    fixtures.push([name, { edits, boundary, graph }]);

    // a result's explainer as the changes from the explainer it was given
    function withChanges(result: any, given: any = ex): unknown {
      return "ok" in result ? { ok: { ex: changes(given, result.ok.explainer), inverse: result.ok.inverse } } : result;
    }
  }
  write("user-edits.cases.json", { fixtures });
}

// ─── Added with readiness.rs and bundle.rs ──────────────────────────────────────────────────────
//
// readiness.cases.json  values    long values (over 300 characters of JSON) the other sections share, once each:
//                                 a value `{"$v": n}` anywhere below stands for `values[n]`
//                       calls     the calls of checkReadiness, artifactIdentity, viewContentStatuses,
//                                 serializeBundle, injectBundle and parseBundle that the unit tests of packages/core
//                                 (all of them) and packages/cli (the first three of each function in each file)
//                                 make, recorded by running them, with what each read and answered
//                       live      checkReadiness of the live guides of `live/<fixture>.json` (they carry a change)
//                       parse     parseBundle of pages a hand can make, and Date.parse of `createdAt` texts
// <name>.readiness.json the committed explainers: identity, view statuses, readiness with three readers, before
//                       and after their anchors are re-resolved (as `xpl ready` does), of explainers changed one
//                       field at a time, and the bundle written plain and packed and read back
//
// `XPL_READINESS_RECORDED=<file>` replays calls recorded by an earlier run instead of running the tests again.

const READY_LONG = 300;

/** The JSON of `value` with every long part put in `table` (`{"$v": n}`); equal parts share one entry. */
function readyShare(table: { index: Map<string, number>; values: unknown[] }) {
  const share = (value: unknown): unknown => {
    let out = value;
    if (Array.isArray(value)) out = value.map(share);
    else if (isObject(value)) out = Object.fromEntries(Object.entries(value).map(([k, v]) => [k, share(v)]));
    const text = JSON.stringify(out);
    if (text === undefined || text.length <= READY_LONG) return out;
    let at = table.index.get(text);
    if (at === undefined) {
      at = table.values.length;
      table.values.push(out);
      table.index.set(text, at);
    }
    return { $v: at };
  };
  return share;
}

/** Runs the unit tests of core and cli with the functions of readiness.ts and bundle.ts wrapped; one call a line. */
async function recordReadinessCalls(): Promise<any[]> {
  const { execFileSync } = await import("node:child_process");
  const { mkdtempSync, rmSync } = await import("node:fs");
  const { tmpdir } = await import("node:os");
  let text: string;
  if (process.env.XPL_READINESS_RECORDED) text = readFileSync(process.env.XPL_READINESS_RECORDED, "utf8");
  else {
    const dir = mkdtempSync(join(tmpdir(), "xpl-readiness-"));
    try {
      writeFileSync(
        join(dir, "setup.ts"),
        `import { vi, expect } from "vitest";
import { appendFileSync } from "node:fs";
const { repo } = vi.hoisted(() => ({ repo: process.env.XPL_REPO! }));
const record = (fn: string, data: Record<string, unknown>) => {
  const state = expect.getState();
  const file = state.testPath ? state.testPath.slice(repo.length + 1) : "(outside a test)";
  appendFileSync(process.env.XPL_READINESS_CALLS!, JSON.stringify({ fn, file, test: state.currentTestName ?? null, ...data }) + "\\n");
};
const outcome = (run: () => unknown): [unknown, Record<string, unknown>] => {
  try { const r = run(); return [r, { result: JSON.parse(JSON.stringify(r) ?? "null") }]; } catch (e) { return [e, { throws: String((e as Error)?.message) }]; }
};
const pass = (value: unknown, answer: Record<string, unknown>) => { if (answer.throws !== undefined) throw value; return value; };
const copy = (value: unknown) => JSON.parse(JSON.stringify(value) ?? "null");
vi.mock(process.env.XPL_REPO + "/packages/core/src/readiness.ts", async (importOriginal) => {
  const orig: any = await importOriginal();
  const anchors: any = await import(repo + "/packages/core/src/anchors.ts");
  const im: any = await import(repo + "/packages/core/src/index-model.ts");
  return {
    ...orig,
    checkReadiness(explainer: any, index: any, source: any, options: any) {
      const cache = anchors.toTextCache(source);
      const texts: Record<string, string | null> = {};
      const at: Record<string, string | null> = {};
      const read = cache.getText, readAt = cache.getTextAt;
      const recorded = new anchors.TextCache(
        (file: string) => { const text = read(file); texts[file] = text ?? null; return text; },
        readAt === undefined ? undefined : (commit: string, file: string) => { const text = readAt(commit, file); at[commit + "\\0" + file] = text ?? null; return text; },
      );
      const before = copy(explainer);
      const [value, answer] = outcome(() => orig.checkReadiness(explainer, index, recorded, options));
      record("checkReadiness", { explainer: before, index: im.asIndexModel(index).index, options: options ?? null, texts, at: readAt === undefined ? null : at, ...answer });
      return pass(value, answer);
    },
    artifactIdentity(explainer: any, index: any) {
      const [value, answer] = outcome(() => orig.artifactIdentity(explainer, index));
      record("artifactIdentity", { explainer: copy(explainer), index: copy(index), ...answer });
      return pass(value, answer);
    },
    viewContentStatuses(model: any) {
      const [value, answer] = outcome(() => orig.viewContentStatuses(model));
      record("viewContentStatuses", { explainer: copy(model.explainer), index: model.index.index, ...answer });
      return pass(value, answer);
    },
  };
});
vi.mock(process.env.XPL_REPO + "/packages/core/src/bundle.ts", async (importOriginal) => {
  const orig: any = await importOriginal();
  return {
    ...orig,
    serializeBundle(bundle: any, options?: any) {
      const input = copy(bundle);
      const [value, answer] = outcome(() => orig.serializeBundle(bundle, options));
      record("serializeBundle", { bundle: input, options: options ?? null, ...answer });
      return pass(value, answer);
    },
    injectBundle(html: string, bundle: any, options?: any) {
      const input = copy(bundle);
      const [value, answer] = outcome(() => orig.injectBundle(html, bundle, options));
      record("injectBundle", { html, bundle: input, options: options ?? null, ...answer });
      return pass(value, answer);
    },
    parseBundle(text: string) {
      const [value, answer] = outcome(() => orig.parseBundle(text));
      record("parseBundle", { text, ...answer });
      return pass(value, answer);
    },
  };
});
`,
      );
      writeFileSync(
        join(dir, "vitest.config.mjs"),
        `export default { test: { root: process.env.XPL_REPO, include: ["packages/core/test/**/*.test.ts", "packages/cli/test/**/*.test.ts"], setupFiles: [${json(join(dir, "setup.ts"))}], environment: "node", testTimeout: 180000, hookTimeout: 180000 } };\n`,
      );
      const calls = join(dir, "calls.jsonl");
      writeFileSync(calls, "");
      try {
        execFileSync("npx", ["vitest", "run", "--config", join(dir, "vitest.config.mjs")], {
          cwd: repo,
          env: { ...process.env, XPL_REPO: repo, XPL_READINESS_CALLS: calls },
          stdio: ["ignore", "ignore", "inherit"],
        });
      } catch {
        // a failing test still made its calls; the calls are what is kept
      }
      text = readFileSync(calls, "utf8");
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  }
  const byFile = new Map<string, any[]>();
  // the test files run side by side: each file's calls are in order, the files are not
  for (const line of text.split("\n")) {
    if (line === "") continue;
    const call = JSON.parse(line);
    const key = `${call.file}\0${call.fn}`;
    byFile.set(key, [...(byFile.get(key) ?? []), call]);
  }
  return [...byFile.keys()].sort().flatMap((key) => {
    const calls = byFile.get(key)!;
    return key.startsWith("packages/cli/") ? calls.slice(0, 3) : calls;
  });
}

/** `/<script id="xpl-data"[^>]*>([\s\S]*?)<\/script>/` of a page. */
const readyScript = (html: string): string | undefined =>
  /<script id="xpl-data"[^>]*>([\s\S]*?)<\/script>/.exec(html)?.[1];

/** Longer answers are carried as their hash (`XPL_GOLDEN_WHOLE=1000000` keeps them whole, to read a difference). */
const READY_WHOLE = Number(process.env.XPL_GOLDEN_WHOLE ?? CARRY_WHOLE);
/** What a call answers as a golden file carries it: the value or `{ throws }`, long ones as their hash. */
const readyAnswer = (make: () => unknown, limit = READY_WHOLE): unknown =>
  carry(safe(make), process.env.XPL_GOLDEN_WHOLE ? READY_WHOLE : limit);

/** The options of `checkReadiness` the real explainers are checked with. */
const READY_OPTIONS: Record<string, unknown>[] = [
  { scope: "workspace" },
  { scope: "embedded-snapshot", decisionNote: "  The empty box is intentional.  ", requireReview: true },
  { scope: "workspace", sourceWarning: "the index is older than the working tree" },
];

{
  const table = { index: new Map<string, number>(), values: [] as unknown[] };
  const share = readyShare(table);
  const recorded = await recordReadinessCalls();
  // a page read back: by the call that wrote it, when that call is kept
  const scripts = new Map<string, number>();
  const calls: unknown[] = [];
  let skipped = 0;
  for (const call of recorded) {
    const texts = Object.values(call.texts ?? {}) as (string | null)[];
    // a test of oversized files reads a text of megabytes: such a call is left out
    if (texts.some((text) => text !== null && text.length > 200_000)) {
      skipped++;
      continue;
    }
    const { fn, file, test, result, throws, ...args } = call;
    const answer = throws !== undefined ? { throws } : carry(result, READY_WHOLE);
    if (fn === "injectBundle" && throws === undefined) {
      const script = readyScript(result);
      if (script !== undefined && !scripts.has(script)) scripts.set(script, calls.length);
    }
    if (fn === "parseBundle" && scripts.has(args.text)) args.text = { fromInject: scripts.get(args.text) };
    calls.push(share({ fn, file, test, ...args, answer }));
  }

  // the live guides of three fixtures: the code at head, and the code of the base read as none or as the head's
  const live: unknown[] = [];
  for (const name of readdirSync(join(out, "live")).filter((f) => /^[\w-]+\.json$/.test(f) && !f.endsWith(".patch.json")).sort()) {
    const kept = JSON.parse(readFileSync(join(out, "live", name), "utf8"));
    const [index, texts] = [kept.index[0], kept.texts[0]];
    const m = new core.IndexModel(index);
    kept.guides.forEach((guide: any, g: number) => {
      for (const base of ["none", "head"]) {
        const reader = new core.TextCache(
          (file: string) => texts[file],
          (commit: string, file: string) => (base === "head" && commit === guide.explainer.change?.base ? texts[file] : undefined),
        );
        live.push({
          live: name,
          guide: g,
          base,
          answer: readyAnswer(() => core.checkReadiness(guide.explainer, m.index, reader, { scope: "workspace", requireReview: true })),
          statuses: readyAnswer(() => core.viewContentStatuses(new core.ExplainerModel(guide.explainer, m))),
        });
      }
    });
  }

  // pages a hand can make
  const page = { schema: core.BUNDLE_SCHEMA, explainer: { title: "x" }, index: {}, files: {} };
  const version = (over: Record<string, unknown>) => ({
    version: "version-a",
    createdAt: "2026-10-05T00:00:00.000Z",
    commits: { index: "commit" },
    identity: { explainerHash: "hash", sourceHash: "source" },
    includedSource: { head: ["a.ts"], base: [] },
    ...over,
  });
  const published = (current: unknown, previous: unknown[] = [], over: Record<string, unknown> = {}) => ({ ...page, publication: { current, previous }, ...over });
  const snapshot = (over: Record<string, unknown>) => ({ guideId: "other", explainer: { title: "y" }, index: { a: 1 }, files: {}, ...over });
  const feedback = { schema: core.FEEDBACK_SCHEMA, requests: [] };
  const odd: unknown[] = [
    "[]", "null", "5", '"x"', "{}", '{"schema":5}', '{"schema":[1,2]}', '{"schema":{}}', '{"schema":null}',
    page, { ...page, extra: [1, { b: 2 }], "1": "first" },
    { ...page, launch: "?mode=present" }, { ...page, launch: 5 }, { ...page, launch: null },
    { ...page, feedback }, { ...page, feedback: { schema: "nope", requests: [] } }, { ...page, feedback: null },
    { ...page, feedback: { ...feedback, requests: [{ id: "r1" }] } },
    published(version({})), published(version({}), [version({ version: "version-b" })]),
    published(version({}), [version({})]), published(version({}), "x" as any), published(null), published(5),
    { ...page, publication: null }, { ...page, publication: "x" },
    published(version({}), [], { server: { api: "/api" } }), published(version({}), [], { server: null }), published(version({}), [], { server: "" }),
    ...["unchecked", "current", "out-of-date", "reviewed", 5].map((status) => published(version({ review: { status, required: false } }))),
    published(version({ review: null })), published(version({ review: "x" })), published(version({ review: {} })),
    ...[{ version: 5 }, { version: "version-" }, { version: "Version-a" }, { version: "version-a_b-C9" }, { createdAt: 5 }, { createdAt: "yesterday" },
      { commits: null }, { commits: { index: 5 } }, { commits: "x" }, { identity: null }, { identity: { explainerHash: "h" } },
      { identity: { explainerHash: "h", sourceHash: 1 } }, { includedSource: { head: [], base: [5] } }, { includedSource: { head: "a" , base: [] } },
      { includedSource: null }].map((over) => published(version(over))),
    published(0), published(""), published([]),
    { ...page, guides: "x" }, { ...page, guides: {} }, { ...page, guides: [] }, { ...page, guides: [null] }, { ...page, guides: [5] },
    { ...page, guides: [snapshot({})] }, { ...page, guides: [snapshot({}), snapshot({})] }, { ...page, guides: [snapshot({ guideId: "current" })] },
    { ...page, guideId: "x", guides: [snapshot({ guideId: "current" })] }, { ...page, guideId: 5, guides: [snapshot({ guideId: "5" })] },
    { ...page, guideId: null, guides: [snapshot({ guideId: "current" })] }, { ...page, guides: [snapshot({ guideId: "" })] },
    { ...page, guides: [snapshot({ guideId: 5 })] }, { ...page, guides: [snapshot({ files: [] })] }, { ...page, guides: [snapshot({ files: null })] },
    { ...page, guides: [snapshot({ files: "x" })] }, { ...page, guides: [snapshot({ index: 0 })] }, { ...page, guides: [snapshot({ explainer: "" })] },
    { ...page, guides: [snapshot({ server: null })] }, { ...page, guides: [snapshot({ guides: null })] },
    { ...page, guides: [snapshot({ feedback })] }, { ...page, guides: [snapshot({ feedback: 5 })] },
    { ...page, guides: [snapshot({ index: core.packIndex(JSON.parse(readFileSync(join(out, "ts-jobrunner.index.json"), "utf8"))) })] },
  ];
  const parse = odd.map((input) => {
    const text = typeof input === "string" ? input : JSON.stringify(input);
    return { text, answer: readyAnswer(() => core.parseBundle(text)) };
  });
  const dates = [
    "2026", "2026-10", "2026-10-04", "2026-10-04T12:00", "2026-10-04T12:00:00", "2026-10-04T12:00:00Z", "2026-10-04T12:00:00.5Z",
    "2026-10-04T12:00:00.123456789Z", "2026-10-04t12:00:00z", "2026-10-04T12:00:00+02:00", "2026-10-04T12:00:00-23:59",
    "2026-10-04T12:00:00+24:00", "2026-10-04T12:00:00+23:60", "2026-02-30", "2026-02-31T00:00:00Z", "2026-02-32", "2026-13-01",
    "2026-00-10", "2026-10-00", "2026-10-04T24:00:00Z", "2026-10-04T24:00:00.000Z", "2026-10-04T24:00:00.001Z", "2026-10-04T24:01Z",
    "2026-10-04T23:60Z", "2026-10-04T12:00:60Z", "2026-10-04T12Z", "2026-10-04T12:00:00.Z", "2026-10-04Z", "2026Z",
    "+275760-09-13T00:00:00Z", "+275760-09-13T00:00:00.001Z", "-271821-04-20T00:00:00Z", "-271821-04-19T23:59:59.999Z",
    "+002026-10-04", "-002026-10-04T00:00:00Z", "2026-10-04T12:00:00Zjunk", "2026-10-04T12:00:00 ", "x", "", "version",
    "2026-10-05T00:00:00.000Z", "\t2026-10-04", "2026-10-4", "20261004",
  ];
  write("readiness.cases.json", {
    values: table.values,
    // { fn, file, test, ...arguments, answer }: an answer is the result or { throws }, a long one { digest }
    calls,
    // { live, guide, base, answer, statuses }
    live,
    // [text, answer]
    parse: parse.map(({ text, answer }) => [text, answer]),
    // [text, Number.isFinite(Date.parse(text))]
    dates: dates.map((text) => [text, Number.isFinite(Date.parse(text))]),
    skipped: [skipped],
  });

  for (const [name, root, explainerPath] of SOURCE_ROOTS) {
    if (explainerPath === undefined) continue;
    let indexText: string;
    try {
      indexText = readFileSync(join(out, `${name}.index.json`), "utf8");
    } catch {
      continue; // xpl's own index is only there after a full `regenerate.sh`
    }
    const text = readFileSync(join(repo, explainerPath), "utf8");
    const explainer = JSON.parse(text);
    const index = JSON.parse(indexText);
    const m = new core.IndexModel(index);
    const real: Record<string, string> = {};
    for (const file of m.files as any[]) {
      try {
        const found = readFileSync(join(repo, root, file.path), "utf8");
        if (core.hashText(found) === file.hash) real[file.path] = found;
      } catch {
        // not in this checkout
      }
    }
    const READERS: Record<string, (file: string) => string | undefined> = {
      real: (file) => real[file],
      none: () => undefined,
      shifted: (file) => (real[file] === undefined ? undefined : SHIFT_LINE + real[file]),
    };
    const big = name === "xpl";
    const readiness: unknown[] = [];
    let ms = Infinity;
    for (const reader of big ? ["real", "shifted"] : Object.keys(READERS)) {
      // as `xpl ready` checks it: the anchors re-resolved against the code first (`freshAnchors`)
      for (const fresh of [false, true]) {
        const texts = new core.TextCache(READERS[reader]!);
        const checked = fresh
          ? core.reresolveExplainer(explainer, m, texts, explainer.index?.path ? { indexPath: explainer.index.path } : {}).explainer
          : explainer;
        (big ? READY_OPTIONS.slice(0, 1) : READY_OPTIONS).forEach((options, o) => {
          const start = performance.now();
          const answer = readyAnswer(() => core.checkReadiness(checked, index, new core.TextCache(READERS[reader]!), options));
          if (reader === "real" && !fresh && o === 0) ms = Math.min(ms, performance.now() - start);
          readiness.push([reader, fresh, o, fresh ? readyAnswer(() => checked) : 0, answer]);
        });
      }
    }
    if (big) {
      // the best of three, as the Rust test times it
      for (let run = 0; run < 2; run++) {
        const start = performance.now();
        core.checkReadiness(explainer, index, new core.TextCache(READERS.real!), READY_OPTIONS[0]);
        ms = Math.min(ms, performance.now() - start);
      }
    }
    const mutated = sample(mutationsOf(explainer), big ? 20 : 120).map((ops) => [
      ops,
      readyAnswer(() => core.checkReadiness(changed(explainer, ops), index, new core.TextCache(READERS.real!), READY_OPTIONS[0])),
    ]);
    // the bundle `xpl bundle --embed-index full` writes, without the parts the CLI adds
    const files = core.referencedFiles(explainer, m).filter((path: string) => real[path] !== undefined);
    const bundle = { schema: core.BUNDLE_SCHEMA, explainer, index, files: Object.fromEntries(files.map((path: string) => [path, real[path]])) };
    const packed = core.serializeBundle(bundle, { packIndex: true });
    const html = "<html><head><title>x</title></head><body></body></html>";
    write(`${name}.readiness.json`, {
      explainer: [explainerPath, core.hashText(text)],
      root: [root],
      readable: [Object.keys(real).length],
      identity: [core.artifactIdentity(explainer, index)],
      statuses: [readyAnswer(() => core.viewContentStatuses(new core.ExplainerModel(explainer, m)), 0)],
      // [reader, re-resolved, options (a position in the list of golden.mts), the re-resolved explainer or 0, answer]
      readiness,
      options: READY_OPTIONS,
      // [changes, answer], with the real texts and the first options
      mutations: mutated,
      // the bundle's files, and the bundle written plain, packed, read back, and in a page
      bundle: [
        files,
        readyAnswer(() => core.serializeBundle(bundle), 0),
        readyAnswer(() => packed, 0),
        readyAnswer(() => core.parseBundle(packed), 0),
        readyAnswer(() => core.injectBundle(html, bundle, { packIndex: true }), 0),
      ],
      // how long TypeScript took to check it, for the Rust test to print next to its own time
      ms: [ms],
    });
  }
}
