/**
 * Writes the SCIP golden files that no vitest file gives:
 *
 *   extra.json   decoder answers for damaged and odd protobuf (`hostile`), what Node answers where the port
 *                has its own code for a Node function (`node`), and the files each SCIP provider reads in
 *                `readConfiguration` for made-up repositories (`configuration`)
 *   real.json    with `--tools`: the three real indexers run on copies of the jobrunner fixtures, through
 *                the TypeScript providers. The record holds every command, the bytes each tool wrote and the
 *                provider output TypeScript mapped them to. It needs `npx`, `go` and the network.
 *
 *   npx tsx extra.mts <golden directory>/scip [--tools]
 *
 * Run by `regenerate.sh`, from a checkout with `node_modules` (XPL_REPO).
 */
import { createHash } from "node:crypto";
import { cpSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

const repo = process.env.XPL_REPO ?? process.cwd();
const [outDir, ...flags] = process.argv.slice(2) as [string, ...string[]];
const src = (file: string) => import(path.join(repo, "packages/indexer/src", file));
const proto = await src("scip/proto.ts");
const resolvers = await src("scip/resolvers.ts");
const run = await src("scip/run.ts");
const repoView = await src("repo.ts");
const indexer = await src("index.ts");
const record = await import(path.join(outDir, "record.ts"));

const message = (error: unknown) => (error instanceof Error ? error.message : String(error));

/** JSON with the keys of every object sorted. */
function canonical(value: unknown): string {
  if (Array.isArray(value)) return `[${value.map(canonical).join(",")}]`;
  if (value && typeof value === "object")
    return `{${Object.keys(value)
      .sort()
      .map((k) => `${JSON.stringify(k)}:${canonical((value as any)[k])}`)
      .join(",")}}`;
  return JSON.stringify(value);
}
const sha = (text: string | Uint8Array) => createHash("sha256").update(text).digest("hex");

// ─── Damaged and odd protobuf ─────────────────────────────────────────────────────────────────────

function varint(value: bigint): number[] {
  const bytes: number[] = [];
  let v = BigInt.asUintN(64, value);
  while (v >= 0x80n) {
    bytes.push(Number(v & 0x7fn) | 0x80);
    v >>= 7n;
  }
  bytes.push(Number(v));
  return bytes;
}
const tag = (field: number, wire: number) => varint(BigInt(field * 8 + wire));
const bytesField = (field: number, payload: number[]) => [
  ...tag(field, 2),
  ...varint(BigInt(payload.length)),
  ...payload,
];
const text = (field: number, value: string) => bytesField(field, [...new TextEncoder().encode(value)]);
const int = (field: number, value: bigint) => [...tag(field, 0), ...varint(value)];
const packed = (field: number, values: bigint[]) => bytesField(field, values.flatMap(varint));
const repeat = (bytes: number[], times: number) => Array.from({ length: times }, () => bytes).flat();

/** A document `a.ts` with one occurrence, up to where the `count` bytes of its packed range start. */
function rangeHead(count: number): number[] {
  const range = [...tag(1, 2), ...varint(BigInt(count))];
  const occurrence = [...tag(2, 2), ...varint(BigInt(range.length + count)), ...range];
  const path = text(1, "a.ts");
  return [...tag(2, 2), ...varint(BigInt(path.length + occurrence.length + count)), ...path, ...occurrence];
}

function hostileCases() {
  const doc = (...fields: number[][]) => bytesField(2, fields.flat());
  const occ = (...fields: number[][]) => bytesField(2, fields.flat());
  const cases: Record<string, number[]> = {
    empty: [],
    "truncated varint": [0x08, 0x80],
    "varint of eleven bytes": [0x08, ...repeat([0xff], 11)],
    "varint of ten bytes, all bits": [0x08, ...repeat([0xff], 9), 0x01],
    "varint of ten bytes, too large": [0x08, ...repeat([0xff], 9), 0x7f],
    "length past the end": [0x0a, 0x05, 0x01],
    "length 2^63": [0x0a, ...varint(1n << 63n)],
    "length 2^53 + 1": [0x0a, ...varint((1n << 53n) + 1n)],
    "length 2^32": [0x12, ...varint(1n << 32n), 0x00],
    "tag with wire type 6": [0x0e],
    "tag with wire type 7": [0x0f, 0x00],
    "field 0": [0x00, 0x00],
    "a huge field number": [...varint((1n << 60n) + 2n), 0x00],
    "fixed64 cut short": [0x09, 0x01, 0x02],
    "fixed32 cut short": [0x0d, 0x01],
    "fixed64 and fixed32 skipped": [0x09, ...repeat([1], 8), 0x0d, ...repeat([2], 4), ...doc(text(1, "a.ts"))],
    "a group skipped": [0x0b, 0x08, 0x01, 0x0c, ...doc(text(1, "a.ts"))],
    "groups 64 deep": [...repeat([0x0b], 64), ...repeat([0x0c], 64)],
    "groups 65 deep": [...repeat([0x0b], 65), ...repeat([0x0c], 65)],
    "a group that never ends": [0x0b, 0x08, 0x01],
    "an end group alone": [0x0c],
    "an end group of another field": [0x0b, 0x14],
    "a document cut inside an occurrence": doc(text(1, "a.ts"), occ(packed(1, [0n, 1n, 2n]))).slice(0, -2),
    "a negative range": doc(text(1, "a.ts"), occ(packed(1, [-1n, 0n, 5n]), text(2, "s"))),
    "range numbers above 2^31": doc(text(1, "a.ts"), occ(packed(1, [1n << 31n, (1n << 32n) + 7n, (1n << 35n) + 1n]))),
    "range numbers above 2^53": doc(text(1, "a.ts"), occ(packed(1, [(1n << 53n) + 1n, (1n << 63n) + 5n, (1n << 64n) - 1n]))),
    "a range that is not packed": doc(text(1, "a.ts"), occ(int(1, 3n), int(1, 4n), int(1, 9n))),
    "a packed range cut inside a number": doc(text(1, "a.ts"), occ(bytesField(1, [0x01, 0x80]))),
    "roles above 2^32": doc(text(1, "a.ts"), occ(packed(1, [0n, 0n, 1n]), int(3, (1n << 35n) + 9n))),
    "negative roles": doc(text(1, "a.ts"), occ(packed(1, [0n, 0n, 1n]), int(3, -2n))),
    "position encoding above 2^53": doc(text(1, "a.ts"), int(6, (1n << 63n) + 3n)),
    "a symbol kind of -1": doc(text(1, "a.ts"), bytesField(3, [...text(1, "s"), ...int(5, -1n)])),
    "text that is not UTF-8": doc(bytesField(1, [0x61, 0xff, 0xfe, 0xc3, 0x28, 0xed, 0xa0, 0x80, 0xf0, 0x9f])),
    "text with a byte order mark and a NUL": doc(text(1, "\uFEFFa\u0000b"), text(5, "\uFEFFx")),
    "a string field sent as a number": doc(int(1, 7n), int(4, 9n)),
    "a number field sent as bytes": [...bytesField(1, bytesField(4, [1, 2, 3])), ...doc(bytesField(6, [1]))],
    "metadata twice": [
      ...bytesField(1, [...bytesField(2, [...text(1, "one"), ...text(2, "1")]), ...text(3, "file:///a")]),
      ...bytesField(1, [...bytesField(2, text(1, "two")), ...int(4, 2n)]),
    ],
    "unknown fields of every wire type": [
      ...int(90, 5n),
      ...tag(91, 1), ...repeat([7], 8),
      ...bytesField(92, [1, 2, 3]),
      ...tag(93, 5), ...repeat([7], 4),
      ...doc(text(1, "a.ts"), int(99, 1n), bytesField(98, [])),
      ...bytesField(3, text(1, "external")),
    ],
    "an empty text": doc(text(1, "a.ts"), text(5, "")),
    "relationships and enclosing ranges": doc(
      text(1, "a.ts"),
      occ(packed(1, [1n, 2n, 3n, 4n]), text(2, "s"), int(3, 1n), packed(7, [0n, 0n, 9n, 1n])),
      bytesField(3, [
        ...text(1, "s"),
        ...bytesField(4, [...text(1, "t"), ...int(2, 1n), ...int(3, 1n), ...int(4, 2n), ...int(5, 0n)]),
        ...int(5, 7n),
        ...text(6, "name"),
        ...text(8, "owner"),
      ]),
    ),
  };
  // Long inputs are one short piece many times over: `[piece, times]`, so the golden file stays small.
  const long: Record<string, [piece: number[], times: number][]> = {
    "groups 100000 deep": [[[0x0b], 100000]],
    "100000 empty documents": [[[0x12, 0x00], 100000]],
    "a range of 200000 numbers": [[rangeHead(200000), 1], [[0x01], 200000]],
  };
  const base64 = (bytes: number[]) => Buffer.from(Uint8Array.from(bytes)).toString("base64");
  const rows: [string, number[], unknown][] = [
    ...Object.entries(cases).map(([name, bytes]): [string, number[], unknown] => [name, bytes, [[base64(bytes), 1]]]),
    ...Object.entries(long).map(([name, parts]): [string, number[], unknown] => [
      name,
      parts.flatMap(([piece, times]) => repeat(piece, times)),
      parts.map(([piece, times]) => [base64(piece), times]),
    ]),
  ];
  return rows.map(([name, bytes, parts]) => {
    const buffer = Uint8Array.from(bytes);
    const row: any = { name, parts };
    try {
      const index = proto.decodeIndex(buffer);
      const json = canonical(index);
      // a large answer is kept as its hash
      if (json.length > 4000) row.sha = sha(json);
      else row.index = JSON.parse(json);
    } catch (error) {
      row.error = message(error);
      row.isProtoError = error instanceof proto.ProtoError;
    }
    return row;
  });
}

// ─── Node ─────────────────────────────────────────────────────────────────────────────────────────

function nodeCases() {
  const attempt = (f: () => unknown) => {
    try {
      const value = f();
      return typeof value === "number" ? { number: String(value) } : { value };
    } catch (error) {
      return { error: message(error) };
    }
  };
  const urls = [
    "file:///a/b", "file:/a/b", "file:a/b", "file://localhost/a", "file://LOCALHOST/a", "file://host/a",
    "file:///a%20b/%C3%A9", "file:///a/../b/./c", "file:///a/%2e%2e/b", "file:///a/b/", "file:///", "file:",
    "file://", "file:///a?b#c", "file:///%zz", "file:///%E0%A4%A", "file:///%ff", "file:///a%", "file:///a%2",
    "file:///%ed%a0%80", "file:///%c0%af", "file://C:/x", "file:///C:/x/../../y", "file:///c|/x",
    "file:\\\\\\a\\b", "file:///a\tb\nc", "file:///a  ", "  file:///a", "file://[::1]/a", "file://1.2.3.4/a",
    "file://[::g]/a", "file://1.2.3.999/a", "file://a b/c", "file://%00/a", "file://x:80/a", "file://u@h/a",
    "file:///a%25b", "file:///a/..", "file:///..", "file:///a/.", "file:///a//b", "file:////a",
    "file:///a%5Cb\\c", "file:///a%2fb", "file:///a%2Fb", "http://a/b", "/a/b", "a/b", "", "FILE:///A/b",
    "file:///é/😀", "file:///a%F0%9F%98%80", "file:///a;b=c/d", "file:///a/%2E/b", "file:///a/.%2e/b",
    "file:///tmp/x y", "file:///tmp/x%0Ay", "file:///a#frag", "file:///a?query",
  ];
  const tokens = [
    '"a"', '""', '"a b"', '"a\\nb"', '"a\\tb\\r\\b\\f\\/\\\\\\""', '"\\u00e9\\u4e2d"', '"\\ud83d\\ude00"',
    '"\\ud800"', '"\\udc00x"', '"\\q"', '"\\x41"', '"\\u12"', '"\\u12g4"', '"\\u"', '"a\nb"', '"a\tb"',
    '"a\u0000b"', '"a', '"a\\', '"a\\"', '"a"b', '"a" ', ' "a"', '"a" b', '"é😀"', '"\u2028\u2029"',
    '"\\u0041\\U0041"', '"\u007f"', '"a\\ b"', '"../x y"', '"./local dir"', '"\\uD83D"', '"😀\\q"',
    '"a\\\n"', '"ab\\u00zz"', '"' + "x".repeat(300) + '\\q"',
  ];
  const numbers = [
    "", " ", " 12 ", "0x10", "-0x10", "+0x10", "1.", ".5", "5.e3", "Infinity", "-Infinity", "+Infinity",
    "infinity", "inf", "nan", "NaN", "1_000", "1e", "e5", ".", "0x", "12px", "0b11", "0o17", "1e400", "-1e400",
    "600000", "0.5", "-5", "+7", "1e3", "1E3", "0012", "\t42\n", "\uFEFF7", "\u00a09", "1 2", "0B11", "0O17",
    "0X1f", "00x1", "1e-400", "9007199254740993", "0.1e1", "--1", "1.5.2", "0b", "0b12", "0o8", ".e1", "1.e",
  ];
  const paths = [
    "", ".", "..", "/", "//", "a", "a/", "/a", "/a/", "a/b", "/a/b/c.ts", "a//b", "a/./b", "a/../b", "../a",
    "../../a/b", "/..", "/../a", "a/..", "a/../..", "./a", "a/b/../../c", "a\\b", "/a/b/.", "/a/b/..", ".a",
    "a.b.c", "/a.b/c", "///a///b///", "é/😀", "a/b/", "./", "../", "/a/../../b",
  ];
  const pairs: [string, string][] = [
    ["/a/b", "/a/b/c"], ["/a/b", "/a"], ["/a/b", "/a/c/d"], ["/a/b", "/a/b"], ["/a/b", "/x"], ["/", "/a"],
    ["/a", "/"], ["/a/b/", "/a/b/c/"], ["/a/b", "/a/bc"], ["/a/bc", "/a/b"], ["/a/b", "/a/b/../c"],
    ["/repo", "/repo/../other/x"], ["/repo", "/"], ["/repo/a", "/repo/a b/c"], ["/a//b", "/a/b/c"],
  ];
  const lists: string[][] = [
    ["/a", "b"], ["/a", "../b"], ["/a", "/b"], ["/a/b", "..", "c"], ["/a", ""], ["/a", "b", "/c", "d"],
    ["/a", "./b/", "."], ["/", ".."], ["/a/b/", "../../.."], ["/a", "b c", "é"], ["/a", "b\\c"],
  ];
  return {
    // the port calls its own function only for a string that starts with `file:` (artifact.ts checks first)
    fileURLToPath: urls
      .filter((url) => url.startsWith("file:"))
      .map((url) => [url, attempt(() => fileURLToPath(url))]),
    // a parsed string as its UTF-16 code units: it may hold half of a surrogate pair, which JSON cannot carry
    jsonParse: tokens
      // a token of a go.mod that starts with a quote is all the port parses
      .filter((token) => token.startsWith('"'))
      .map((token) => {
        const result: any = attempt(() => JSON.parse(token));
        if (typeof result.value !== "string") return [token, result];
        const value: string = result.value;
        return [token, { units: Array.from({ length: value.length }, (_, i) => value.charCodeAt(i)) }];
      }),
    number: numbers.map((value) => [value, String(Number(value))]),
    normalize: paths.map((p) => [p, path.normalize(p)]),
    dirname: paths.map((p) => [p, path.dirname(p)]),
    basename: paths.map((p) => [p, path.basename(p)]),
    isAbsolute: paths.map((p) => [p, path.isAbsolute(p)]),
    relative: pairs.map(([from, to]) => [from, to, path.relative(from, to)]),
    resolve: lists.map((parts) => [parts, path.resolve(...parts)]),
    join: [...lists, ["", ""], ["", "a"], ["a", ""], [".", "a"], ["a", "..", ".."], ["", "go.work"]].map(
      (parts) => [parts, path.join(...parts)],
    ),
  };
}

// ─── readConfiguration ────────────────────────────────────────────────────────────────────────────

interface Scenario {
  name: string;
  provider: "scip-typescript" | "scip-python" | "scip-go";
  root: string;
  /** Indexed paths. */
  paths: string[];
  /** Texts by the path the view is asked for (relative to the root; `../x` for what lies above it). */
  texts: Record<string, string>;
  env?: Record<string, string>;
  /** The files `readConfiguration` is called for, in order, on one view. */
  calls: string[];
}

function configurationScenarios(): Scenario[] {
  const goMod = "module example.com/app\n\ngo 1.22\n";
  return [
    {
      name: "typescript: projects, extends, references, package.json",
      provider: "scip-typescript",
      root: "/repo",
      paths: [
        "tsconfig.json", "base.json", "packages/a/tsconfig.json", "packages/a/package.json",
        "packages/a/src/x.ts", "packages/b/tsconfig.build.json", "packages/b/src/y.ts", "tools/jsconfig.json",
        "tools/z.js", "node_modules/x/tsconfig.json", "vendor/v/tsconfig.json", "src/y.ts", "cycle/tsconfig.json",
        "cycle/other.json", "broken/tsconfig.json", "list/tsconfig.json", "both/tsconfig.json", "both/jsconfig.json",
      ],
      texts: {
        "tsconfig.json": `{
  // comments and trailing commas
  "extends": "./base",
  "compilerOptions": { "strict": true, },
  "references": [
    { "path": "./packages/a" },
    { "path": "packages/b/tsconfig.build.json" },
    { "path": "/repo/shared" },
    { "path": "/elsewhere/project" },
    "not an object", { "path": 5 }, null,
  ],
}`,
        "base.json": '{ "extends": ["@tsconfig/node20/tsconfig.json", "./missing", "../outside/base.json", "/repo/shared/abs.json", "/elsewhere/abs"] }',
        "shared/abs.json": '{ /* block */ "compilerOptions": {} }',
        "shared/tsconfig.json": "{}",
        "packages/a/tsconfig.json": '{ "extends": "../../base.json", "references": [{ "path": "../b/tsconfig.build.json" }] }',
        "packages/a/package.json": '{ "name": "a" }',
        "packages/b/tsconfig.build.json": '{ "extends": "./tsconfig.base" }',
        "packages/b/tsconfig.base.json": "{}",
        "tools/jsconfig.json": '{ "extends": "../base.json" }',
        "cycle/tsconfig.json": '{ "extends": "./other.json" }',
        "cycle/other.json": '{ "extends": "./tsconfig.json", "references": [{ "path": "." }] }',
        "broken/tsconfig.json": '{ "extends": "./nowhere" ',
        "list/tsconfig.json": '["./base.json"]',
        "both/tsconfig.json": '\uFEFF{ "extends": "./a,}b.json" }',
        "both/jsconfig.json": "{}",
        "package.json": "{}",
      },
      calls: ["packages/a/src/x.ts", "src/y.ts", "tools/z.js", "packages/b/src/y.ts", "deep/er/still/f.ts"],
    },
    {
      name: "typescript: no project, no package.json up to the top",
      provider: "scip-typescript",
      root: "/work/repo",
      paths: ["src/a.ts"],
      texts: {},
      calls: ["src/a.ts", "src/a.ts"],
    },
    {
      name: "python: pyproject at the root",
      provider: "scip-python",
      root: "/repo",
      paths: ["pyproject.toml", "pkg/__init__.py"],
      texts: { "pyproject.toml": '[project]\nname = "demo"\n' },
      calls: ["pkg/__init__.py"],
    },
    {
      name: "python: a pyright config above the root",
      provider: "scip-python",
      root: "/work/repo",
      paths: ["setup.cfg", "a.py"],
      texts: { "setup.cfg": "[metadata]\nname = demo\n", "../pyrightconfig.json": "{}", "pyproject.toml": "" },
      calls: ["a.py", "a.py"],
    },
    {
      name: "python: nothing anywhere",
      provider: "scip-python",
      root: "/a/b/c",
      paths: ["a.py"],
      texts: {},
      calls: ["a.py"],
    },
    {
      name: "go: one module with local replacements",
      provider: "scip-go",
      root: "/repo",
      paths: ["go.mod", "main.go", "local/go.mod", "vendor/x/go.mod", "testdata/go.mod"],
      texts: {
        "go.mod": `${goMod}
replace example.com/x => ../x // a comment => ./not
replace example.com/l => ./local
replace example.com/q => "./quoted dir"
replace example.com/b => \`./ticked\`
replace example.com/y => example.com/z v1.2.3
replace (
\texample.com/c => ./local
\texample.com/d => /abs/d
\texample.com/e => ..
\texample.com/f => .hidden
)
replace example.com/g =>
`,
        "local/go.mod": "module example.com/l\nreplace example.com/n => ../nested\nreplace example.com/back => ../\n",
        "nested/go.mod": "module example.com/n\n",
        "go.sum": "",
        "../x/go.mod": "module example.com/x\nreplace example.com/far => ../far\n",
        "vendor/modules.txt": "",
      },
      env: {},
      calls: ["main.go", "main.go"],
    },
    {
      name: "go: a workspace",
      provider: "scip-go",
      root: "/repo",
      paths: ["go.work", "svc/a/go.mod", "svc/a/sub/go.mod", "svc/b/go.mod", "tools/go.mod", "svc/a/main.go"],
      texts: {
        "go.work": 'go 1.22\n\nuse (\n\t./svc/a\n\t"./svc/b" // quoted\n)\nuse ./tools\nreplace example.com/x => ./fork\nuse `./ticked`\nuse',
        "go.work.sum": "",
        "svc/a/go.mod": "module a\nreplace b => ../b\n",
        "svc/a/sub/go.mod": "module sub\n",
        "svc/b/go.mod": "module b\n",
        "tools/go.mod": "module tools\n",
        "fork/go.mod": "module x\n",
      },
      env: { HOME: "/home/someone" },
      calls: ["svc/a/main.go"],
    },
    {
      name: "go: a workspace block that never closes, and a use of a parenthesis",
      provider: "scip-go",
      root: "/repo",
      paths: ["go.work", "a/go.mod"],
      texts: { "go.work": "use )\nuse (\n./a\n./b", "a/go.mod": "module a\n" },
      env: {},
      calls: ["a/x.go"],
    },
    {
      name: "go: GOWORK=off",
      provider: "scip-go",
      root: "/repo",
      paths: ["go.work", "a/go.mod", "b/go.mod"],
      texts: { "go.work": "use ./a\n", "a/go.mod": "module a\n", "b/go.mod": "module b\n", "a/vendor/modules.txt": "" },
      env: { GOWORK: "off" },
      calls: ["a/x.go"],
    },
    {
      name: "go: GOWORK names a file",
      provider: "scip-go",
      root: "/repo",
      paths: ["a/go.mod"],
      texts: { "alt/go.work": "use ../a\nuse ../../outside\n", "a/go.mod": "module a\n" },
      env: { GOWORK: "alt/go.work" },
      calls: ["a/x.go"],
    },
    {
      name: "go: GOWORK=auto and an absolute GOWORK",
      provider: "scip-go",
      root: "/repo",
      paths: ["a/go.mod", "a/b/go.mod"],
      texts: { "a/go.work": "use .\n", "a/go.mod": "module a\n", "a/b/go.mod": "module b\n" },
      env: { GOWORK: "auto" },
      calls: ["a/x.go"],
    },
    {
      name: "go: an absolute GOWORK outside the root",
      provider: "scip-go",
      root: "/repo",
      paths: ["a/go.mod"],
      texts: { "../shared/go.work": "use /repo/a\n", "a/go.mod": "module a\n" },
      env: { GOWORK: "/shared/go.work" },
      calls: ["a/x.go"],
    },
    {
      name: "go: GOFLAGS with -modfile and -overlay",
      provider: "scip-go",
      root: "/repo",
      paths: ["go.mod", "svc/go.mod"],
      texts: {
        "go.mod": goMod,
        "svc/go.mod": "module svc\n",
        "alt.mod": "module alt\nreplace x => ./local\n",
        "svc/alt.mod": "module svcalt\n",
        "local/go.mod": "module local\n",
        "overlay.json": '{ "Replace": { "b.go": "backing/b.go", "10": "ten.go", "2": "two.go", "x.go": "", "n.go": 5, "abs.go": "/abs/backing.go", }, }',
        "svc/overlay.json": '{ "Replace": ["zero.go", 1, "two.go"] }',
        "x y.mod": "module spaced\n",
      },
      env: {
        GOFLAGS: `-modfile=alt.mod  "-overlay=overlay.json" -mod=mod '--modfile=x y.mod' -overlay= "unclosed -modfile=no.mod --overlay`,
      },
      calls: ["main.go"],
    },
    {
      name: "go: overlays that are not objects",
      provider: "scip-go",
      root: "/repo",
      paths: ["a/go.mod", "b/go.mod", "c/go.mod", "d/go.mod", "e/go.mod"],
      texts: {
        "a/go.mod": "module a\n", "b/go.mod": "module b\n", "c/go.mod": "module c\n", "d/go.mod": "module d\n",
        "e/go.mod": "module e\n",
        "a/o.json": '{ "Replace": "xy" }',
        "b/o.json": '{ "Replace": null }',
        "c/o.json": "not json",
        "d/o.json": "[1]",
        "e/o.json": '{ "Replace": { "k": "é😀.go" } }',
      },
      env: { GOFLAGS: "-overlay=o.json" },
      calls: ["a/x.go"],
    },
    {
      name: "go: GOENV and GOROOT files",
      provider: "scip-go",
      root: "/repo",
      paths: ["go.mod"],
      texts: {
        "go.mod": goMod,
        "goenv": "GOFLAGS=-modfile=alt.mod\nlower=x\nGOWORK=off\r\nGOROOT=/repo/goroot\nNOEQUALS\n=empty\nGOPROXY=a=b\n",
        "goroot/go.env": "GOFLAGS=-modfile=root.mod\nGOWORK=off\nGOTOOLCHAIN=local\n",
        "go.work": "use .\n",
      },
      env: { GOENV: "goenv" },
      calls: ["main.go"],
    },
    {
      name: "go: the go/env of the user, and the process wins",
      provider: "scip-go",
      root: "/repo",
      paths: ["go.mod"],
      texts: {
        "go.mod": goMod,
        "../home/u/.config/go/env": "GOFLAGS=-modfile=user.mod\nGOWORK=off\n",
        "../opt/go/go.env": "GOFLAGS=-modfile=root.mod\n",
      },
      env: { HOME: "/home/u", GOROOT: "/opt/go", GOWORK: "", GOFLAGS: "" },
      calls: ["main.go"],
    },
    {
      name: "go: XDG_CONFIG_HOME and GOENV=off",
      provider: "scip-go",
      root: "/repo",
      paths: ["go.mod"],
      texts: { "go.mod": goMod, "../xdg/go/env": "GOWORK=off\n" },
      env: { HOME: "/home/u", XDG_CONFIG_HOME: "/xdg", GOENV: "off" },
      calls: ["main.go"],
    },
    {
      name: "go: XDG_CONFIG_HOME",
      provider: "scip-go",
      root: "/repo",
      paths: ["go.mod"],
      texts: { "go.mod": goMod, "../xdg/go/env": "GOWORK=off\n", "go.work": "use .\n" },
      env: { HOME: "/home/u", XDG_CONFIG_HOME: "/xdg" },
      calls: ["main.go"],
    },
    {
      name: "go: a quoted path JSON.parse rejects",
      provider: "scip-go",
      root: "/repo",
      paths: ["go.mod", "b/go.mod"],
      texts: { "go.mod": 'module a\nreplace x => ./ok\nreplace y => "./bad\\q"\nreplace z => ./never\n', "b/go.mod": "module b\n" },
      env: {},
      calls: ["main.go", "main.go"],
    },
    {
      name: "go: a quoted path that never closes",
      provider: "scip-go",
      root: "/repo",
      paths: ["go.work", "a/go.mod"],
      texts: { "go.work": 'use "./a\n', "a/go.mod": "module a\n" },
      env: {},
      calls: ["a/x.go"],
    },
  ];
}

function configurationCases() {
  const factories: Record<string, (options: any) => any> = {
    "scip-typescript": resolvers.scipTypescriptProvider,
    "scip-python": resolvers.scipPythonProvider,
    "scip-go": resolvers.scipGoProvider,
  };
  return configurationScenarios().map((scenario) => {
    const provider = factories[scenario.provider]!({ env: scenario.env });
    const reads: [string, boolean][] = [];
    const view = new repoView.SourceRepoView(scenario.root, scenario.paths, (file: string) => {
      const found = Object.hasOwn(scenario.texts, file) ? scenario.texts[file] : undefined;
      reads.push([file, found !== undefined]);
      return found;
    });
    const calls = scenario.calls.map((file) => {
      const before = reads.length;
      let error: string | undefined;
      try {
        provider.readConfiguration(file, view);
      } catch (thrown) {
        error = message(thrown);
      }
      return { file, reads: reads.slice(before), ...(error === undefined ? {} : { error }) };
    });
    return { ...scenario, calls };
  });
}

// ─── The real tools ───────────────────────────────────────────────────────────────────────────────

async function realCases() {
  const state = { testPath: "real" };
  const fixtures: [fixture: string, kind: string, factory: (options: any) => any][] = [
    ["ts-jobrunner", "scip-typescript", resolvers.scipTypescriptProvider],
    ["py-jobrunner", "scip-python", resolvers.scipPythonProvider],
    ["go-jobrunner", "scip-go", resolvers.scipGoProvider],
  ];
  for (const [fixture, kind, factory] of fixtures) {
    const work = mkdtempSync(path.join(tmpdir(), "xpl-scip-real-"));
    // a root with a name no file mentions: the record writes that name `$NAME`
    const root = mkdtempSync(path.join(work, "repo-"));
    cpSync(path.join(repo, "fixtures", fixture), root, { recursive: true });
    rmSync(path.join(root, ".explainer"), { recursive: true, force: true });
    try {
      const provider = record.recordProvider(
        kind,
        factory,
        { run: run.runCommand, tempRoot: work },
        { ...state, currentTestName: fixture },
      );
      const built = await indexer.buildIndex({ root, precise: "require", providers: [provider] });
      console.error(`${fixture}: ${built.index.refs.length} references, warnings: ${JSON.stringify(built.warnings)}`);
    } finally {
      rmSync(work, { recursive: true, force: true });
    }
  }
}

/** What the decoder makes of every index a real tool wrote (`real.json`), as a hash of its sorted JSON. */
function decodeCases() {
  let records: any[];
  try {
    records = JSON.parse(readFileSync(path.join(outDir, "real.json"), "utf8"));
  } catch {
    return [];
  }
  const rows = [];
  for (const one of records) {
    for (const [i, toolRun] of (one.runs as any[]).entries()) {
      if (!toolRun.output) continue;
      const bytes = Buffer.from(toolRun.output, "base64");
      const index = proto.decodeIndex(bytes);
      rows.push({
        test: one.test,
        run: i,
        bytes: bytes.length,
        documents: index.documents.length,
        occurrences: index.documents.reduce((n: number, d: any) => n + d.occurrences.length, 0),
        symbols: index.documents.reduce((n: number, d: any) => n + d.symbols.length, 0),
        externalSymbols: index.externalSymbols.length,
        tool: `${index.metadata.toolName}@${index.metadata.toolVersion}`,
        sha: sha(canonical(index)),
      });
    }
  }
  return rows;
}

if (flags.includes("--tools")) {
  process.env.XPL_SCIP_RECORD = outDir;
  await realCases();
}
writeFileSync(
  path.join(outDir, "extra.json"),
  JSON.stringify(
    {
      hostile: hostileCases(),
      node: nodeCases(),
      configuration: configurationCases(),
      decode: decodeCases(),
    },
    null,
    1,
  ) + "\n",
);
