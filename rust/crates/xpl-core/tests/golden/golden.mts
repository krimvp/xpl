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
