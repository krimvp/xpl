// Writes the golden files of this directory from the TypeScript CLI: what `parseCommandArgs`, `parseJson`
// (Node's `JSON.parse` messages), `node:path` and the other small functions answer for the inputs listed
// here. The Rust tests (tests/args.rs, tests/fsutil.rs, tests/node_path.rs, tests/repo_name.rs) read the
// files and must get the same answers.
//
// Run it from the root of a checkout that has `node_modules` (Node 22), then commit what changed:
//
//   npx tsx rust/crates/xpl-cli/tests/golden/generate.mts
//
// The TypeScript sources are those of the directory it is run from. A new case goes in a list below.
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import * as path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));
const source = (file: string) => pathToFileURL(path.join(process.cwd(), "packages/cli/src", file)).href;
const { COMMANDS } = await import(source("cli.ts"));
const { Args, GLOBAL_OPTIONS, parseCommandArgs, editDistance } = await import(source("args.ts"));
const { parseJson, readTextFile, displayPath, toPosix, jsonFile } = await import(source("fsutil.ts"));
const { detectRepoName, remoteBaseName } = await import(source("repo-name.ts"));

function write(name: string, value: unknown): void {
  writeFileSync(path.join(here, name), JSON.stringify(value, null, 1) + "\n");
}
const message = (error: unknown) => (error instanceof Error ? error.message : String(error));
const attempt = (job: () => unknown) => {
  try {
    return { value: job() ?? null };
  } catch (error) {
    return { error: message(error) };
  }
};

// ─── args.json ──────────────────────────────────────────────────────────────────────────────────

const ARGV: Record<string, string[][]> = {
  outline: [
    [],
    ["--depth", "2"],
    ["--depth=2", "--json"],
    ["--depth", "1", "--depth", "2"],
    ["--kind", "class", "--kind", "function,method", "--kind= type , ,enum "],
    ["--kind", ""],
    ["--kind="],
    ["--kind"],
    ["--kind", "--json"],
    ["--kind", "-x"],
    ["--kind", "-1"],
    ["--limit", "-1"],
    ["--limit=-1"],
    ["--limit", "-1", "--limit", "5"],
    ["--limit", "5", "--limit", "-7"],
    ["--depth", "-x"],
    ["--depth", "--"],
    ["--depth", "-"],
    ["--depth"],
    ["--root"],
    ["--root", "--json"],
    ["--root", "-x"],
    ["--root=-x"],
    ["--root="],
    ["--json=1"],
    ["--json=true", "x"],
    ["--help=1"],
    ["-h=1"],
    ["-h"],
    ["-hv"],
    ["-vh", "-h"],
    ["-hx"],
    ["-x"],
    ["-1"],
    ["--frobnicate"],
    ["--depht", "3"],
    ["--dept"],
    ["--jsno"],
    ["--audience", "x"],
    ["--Depth", "1"],
    ["--no-json"],
    ["--it's"],
    ["--it's=1"],
    ["--=x"],
    ["---depth"],
    ["--"],
    ["--", "--depth", "x"],
    ["a"],
    ["-"],
    [""],
    ["--depth", ""],
    ["--json", "--json"],
    ["--héllo"],
    ["--depth", "é😀"],
    ["--index", "a", "--index=b"],
  ],
  search: [
    ["x"],
    [],
    ["x", "y"],
    ["-i", "x"],
    ["x", "-i"],
    ["-ii", "x"],
    ["-ih", "x"],
    ["-ix", "x"],
    ["x", "--ignore-case"],
    ["x", "--ignore-case=1"],
    ["--under", "a", "x", "--under", "b,c"],
    ["--", "-x"],
    ["-x"],
    ["x", "--limit", "0"],
    ["x", "--limit", "-0"],
    ["x", "--", "--json"],
    ["--json", "--", "x", "--", "y"],
  ],
  update: [
    ["g"],
    ["g", "-o", "out.json"],
    ["g", "-oout.json"],
    ["g", "-o=out.json"],
    ["g", "-o"],
    ["g", "-o", "-x"],
    ["g", "-o", "-"],
    ["g", "-o", "--json"],
    ["g", "-ho"],
    ["g", "-ho", "x"],
    ["g", "-oh"],
    ["g", "-hox"],
    ["g", "--out", "a", "-o", "b"],
    ["g", "--out", "-x"],
    ["g", "--out=-x"],
    ["-o", "-1", "g"],
    ["g", "--out", "-1"],
  ],
  anchors: [
    [],
    ["g"],
    ["g", "a", "b", "c"],
    ["g", "--lines", "3", "a", "--", "-b", "--c"],
    ["--lines", "-3"],
    ["--lines=x"],
  ],
  apply: [[], ["g"], ["g", "p.json"], ["g", "-"], ["g", "p.json", "x"], ["g", "-", "--dry-run", "--actor", "user"]],
  view: [["--port", "0"], ["--port", "-1"], ["--port=-1"], ["--port", "x"], ["--host", "-h"], ["--host=-h"], ["a", "b"]],
  live: [["--quiet", "-5"], ["--quiet", "5"]],
  new: [
    ["demo", "--title", "-x"],
    ["demo", "--title=-x"],
    ["demo", "--title", "A title"],
    ["demo", "--title", "-9"],
    ["--title", "x", "--title", "-y", "demo"],
  ],
  draft: [["path"], ["path", "g", "a", "b"], [], ["-o", "-x", "path"]],
};

const args = [];
for (const [name, argvs] of Object.entries(ARGV)) {
  const command = COMMANDS.find((c: { name: string }) => c.name === name);
  if (!command) throw new Error(`no command ${name}`);
  const names = Object.keys({ ...GLOBAL_OPTIONS, ...command.options });
  for (const argv of argvs) {
    let result: unknown;
    try {
      const parsed = parseCommandArgs(argv, command.options, command.positionals);
      const each = (read: (name: string) => unknown) =>
        Object.fromEntries(names.map((n) => [n, read(n)]));
      result = {
        positionals: parsed.positionals,
        flag: each((n) => parsed.flag(n)),
        str: each((n) => parsed.str(n) ?? null),
        list: each((n) => parsed.list(n)),
        int: each((n) => attempt(() => parsed.int(n))),
      };
    } catch (error) {
      result = { error: message(error) };
    }
    args.push({ command: name, argv, result });
  }
}

const INTS: [string, { min?: number; max?: number }][] = [
  ["0", {}],
  ["7", {}],
  [" 7 ", {}],
  ["07", {}],
  ["-7", {}],
  ["+7", {}],
  ["7.0", {}],
  ["7e2", {}],
  ["", {}],
  [" ", {}],
  ["x", {}],
  ["٣", {}],
  ["9007199254740991", {}],
  ["9007199254740992", {}],
  ["99999999999999999999999999", {}],
  ["0", { min: 1 }],
  ["1", { min: 1 }],
  ["65535", { min: 0, max: 65535 }],
  ["65536", { min: 0, max: 65535 }],
  ["5", { min: 10, max: 20 }],
  ["15", { max: 20 }],
  ["25", { max: 20 }],
];
const ints = INTS.map(([raw, bounds]) => ({
  raw,
  min: bounds.min ?? null,
  max: bounds.max ?? null,
  result: attempt(() => new Args({ n: raw }, []).int("n", bounds)),
}));

const CHOICES = ["auto", "off", "require"];
const choices = ["auto", "require", "", "Auto", "on"].map((raw) => ({
  raw,
  allowed: CHOICES,
  result: attempt(() => new Args({ precise: raw }, []).choice("precise", CHOICES)),
}));

const DISTANCES: [string, string][] = [
  ["", ""],
  ["", "abc"],
  ["abc", ""],
  ["index", "indx"],
  ["index", "index"],
  ["kitten", "sitting"],
  ["depth", "depht"],
  ["a", "b"],
  ["é", "e"],
  ["😀", "x"],
  ["😀", "😁"],
  ["flaw", "lawn"],
];
const distances = DISTANCES.map(([a, b]) => ({ a, b, distance: editDistance(a, b) }));

write("args.json", { args, ints, choices, distances });

// ─── json_parse.json ────────────────────────────────────────────────────────────────────────────

// Not here, because Rust answers differently (PORTING.md, "What the binary carries"): a lone surrogate escape ("\ud800"),
// a number beyond a double (1e999), and more than 128 levels of nesting.
const JSON_TEXTS: string[] = [
  "",
  " ",
  "\n",
  "{",
  "[",
  "}",
  "]",
  ":",
  ",",
  '"',
  "\\",
  "{}",
  "[]",
  "null",
  " true ",
  "false",
  '"text"',
  "{}x",
  "{} x",
  "[] []",
  "1 2",
  "nul",
  "nulll",
  "null x",
  "tru",
  "truex",
  "trux",
  "falsy",
  "fals",
  "t",
  "n",
  "f",
  "NaN",
  "Infinity",
  "-Infinity",
  "undefined",
  "-",
  "-x",
  "--1",
  "+1",
  "01",
  "00",
  "-01",
  "0",
  "-0",
  "0.0",
  "1.",
  "1.x",
  "1.e3",
  ".5",
  "1e",
  "1e+",
  "1e-x",
  "1E5",
  "1e5x",
  "1.5e3",
  "0x10",
  "1_000",
  "12a",
  "1.0",
  "100",
  "1e21",
  "1e-7",
  "123456789012345678901234567890",
  "0.1",
  "1.5e300",
  "-1.25",
  "9007199254740993",
  "4.35",
  "5e-324",
  '"abc',
  '"abc\\',
  '"a\\qb"',
  '"a\\',
  '"\\u12"',
  '"\\u12G4"',
  '"\\u"',
  '"\\uD83D\\uDE00"',
  '"\\u00e9\\n\\t\\"\\\\\\/\\b\\f\\r"',
  '"a\nb"',
  '"tab\there"',
  '"nul\u0000x"',
  '"del\u007f ok"',
  '"\\x41"',
  '"\\é"',
  '"\\😀"',
  "'a'",
  "{a:1}",
  "{'a':1}",
  '{"a"',
  '{"a":',
  '{"a":1',
  '{"a":1,',
  '{"a":1,}',
  '{"a":1,,}',
  '{"a" 1}',
  '{"a":1 "b":2}',
  '{"a":1;"b":2}',
  '{"a"::1}',
  "{,}",
  "{1:2}",
  '{"a":}',
  '{"a":1}}',
  '{"a":{"b":[1,2,{"c":null}]}}',
  '{"b":1,"2":1,"a":1,"1":1,"-1":1,"01":1}',
  '{"a":1,"a":2,"b":3}',
  '{"__proto__":1}',
  "[1,]",
  "[,]",
  "[,1]",
  "[1 2]",
  "[1,2",
  "[1,,2]",
  '["a" "b"]',
  "[1}",
  '{"a":[1}',
  "[[[[1]]]",
  "// comment\n1",
  "/* c */ 1",
  "\ufeff{}",
  "\u00a0{}",
  "\u2028{}",
  '{\n  "a": 1,\n  "b": [\n    1,\n    2,\n  ]\n}',
  '{\r\n  "a": 1,\r\n  "b": x\r\n}',
  '{\n\r"a": x}',
  '{\r"a": x}',
  '{"é😀": x}',
  '{"é😀": "😀" x}',
  '["😀😀😀😀😀😀😀😀😀😀😀😀", x]',
  '{"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa": 1, "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb": oops, "cccccccccccccccccccccccc": 3}',
  '{"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa": 1, "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb": 2, "c": 3',
  '{"k": 1, x',
  "x" + " ".repeat(30),
  " ".repeat(30) + "x",
  " ".repeat(30) + "x" + " ".repeat(30),
  "[" + "1,".repeat(12) + "]",
  '{"a": "\u00e9\u00e9\u00e9\u00e9\u00e9\u00e9\u00e9\u00e9\u00e9\u00e9\u00e9\u00e9" x}',
  '{"a": \u00e9}',
  '{"a": \u0100}',
  '{"a": 😀}',
  '"\\u00e9" \u00e9',
  "[1,\u0001]",
  "[1,\t\u007f]",
  "tr\u00e9",
  "[tr",
  "[nul]",
  "[-]",
  "[-,1]",
  "[1.]",
  "[1e]",
  '["\\',
  '["\\u1',
  '["a\\u12',
  '{"a":"b"',
  '{"a":"b" ',
  '{"a":"b"\n',
];
write(
  "json_parse.json",
  JSON_TEXTS.map((text) => {
    try {
      return { text, value: JSON.stringify(parseJson(text, "patch"), null, 2) };
    } catch (error) {
      // V8 cuts the text it quotes between UTF-16 units, so half of "😀" can end up in the message. A Rust
      // string cannot hold half a pair: it prints U+FFFD there, which is what `toWellFormed` writes.
      return { text, error: message(error).toWellFormed() };
    }
  }),
);

// ─── node_path.json ─────────────────────────────────────────────────────────────────────────────

const PATHS = [
  "",
  ".",
  "..",
  "/",
  "//",
  "///a",
  "a",
  "a/",
  "a//b",
  "a/./b",
  "a/../b",
  "a/b/..",
  "a/b/../..",
  "a/b/../../..",
  "../a",
  "../../a/..",
  "./a",
  "./",
  "../",
  "/a",
  "/a/",
  "/a/b",
  "/a/b/",
  "/a/b//",
  "/a/../..",
  "/..",
  "/./a/./",
  "a b/c d",
  "/a/.b/c.d.e",
  "é/😀",
  "a\\b",
  ".hidden",
  "...",
  "a/.../b",
];
const PAIRS: [string, string][] = [
  ["/a/b", "c"],
  ["/a/b", "../c"],
  ["/a/b", "/c"],
  ["/a/b", ""],
  ["/a/b", "."],
  ["/a/b/", "./c/"],
  ["/", ".."],
  ["/", "a"],
  ["/a", "../../b"],
  ["/a/b", "c/../.."],
  ["/a b", "c d"],
  ["/a/b/c", "/a/b/c"],
  ["/a/b/c", "/a/b"],
  ["/a/b", "/a/b/c/d"],
  ["/a/b/c", "/a/x/y"],
  ["/a/b", "/c/d"],
  ["/", "/a"],
  ["/a", "/"],
  ["/a/b/", "/a/b"],
  ["/a/bc", "/a/b"],
  ["/a/b", "/a/bc"],
  ["/a//b", "/a/b/../c"],
];
write("node_path.json", {
  one: PATHS.map((p) => ({
    path: p,
    normalize: path.normalize(p),
    dirname: path.dirname(p),
    basename: path.basename(p),
    isAbsolute: path.isAbsolute(p),
  })),
  two: PAIRS.map(([a, b]) => ({
    a,
    b,
    join: path.join(a, b),
    resolve: path.resolve(a, b),
    // of two absolute paths only: a relative one is taken from the working directory
    relative: path.isAbsolute(b) ? path.relative(a, b) : null,
  })),
  join: [[], [""], ["", ""], ["a", "", "b"], ["/a", "..", "..", "b"], ["a", "b", "c/"], ["", "/a"], [".", "a"]].map(
    (parts) => ({ parts, join: path.join(...parts) }),
  ),
});

// ─── fsutil.json, repo_name.json ────────────────────────────────────────────────────────────────

const temp = mkdtempSync(path.join(tmpdir(), "xpl-golden-"));
try {
  mkdirSync(path.join(temp, "dir"));
  writeFileSync(path.join(temp, "file.txt"), "text\n");
  writeFileSync(path.join(temp, "bom.txt"), "\ufeffbom");
  writeFileSync(path.join(temp, "latin1.txt"), Buffer.from([0x61, 0xe9, 0x62, 0xff, 0xc3]));
  // `<temp>` stands for the directory the files are in
  const shown = (text: string) => text.split(temp).join("<temp>");
  write("fsutil.json", {
    files: {
      "file.txt": "text\n",
      "bom.txt": "\ufeffbom",
      "latin1.txt": { bytes: [0x61, 0xe9, 0x62, 0xff, 0xc3] },
      "dir/": null,
    },
    readTextFile: ["file.txt", "bom.txt", "latin1.txt", "dir", "missing.txt", "file.txt/x", "dir/missing"].map(
      (file) => {
        try {
          return { file, text: readTextFile(path.join(temp, file), "patch") };
        } catch (error) {
          return { file, error: shown(message(error)) };
        }
      },
    ),
    displayPath: (
      [
        ["/repo", "/repo"],
        ["/repo", "/repo/a/b.ts"],
        ["/repo", "/repo/"],
        ["/repo", "/other/a"],
        ["/repo", "/repo/../x"],
        ["/repo/a", "/repo"],
        ["/repo", "/repo/..a"],
        ["/repo", "/repository"],
        ["/", "/a"],
      ] as const
    ).map(([root, p]) => ({ root, path: p, shown: displayPath(root, p) })),
    toPosix: ["a/b", "a\\b", ""].map((p) => ({ path: p, posix: toPosix(p) })),
    jsonFile: [{}, [], { a: 1, b: [1, { c: null }], "2": "x", "1": 1.5 }, "é😀\u2028", 1e21, [[]], { a: {} }].map(
      (value) => ({ value, text: jsonFile(value) }),
    ),
  });

  const REPOS: { files: Record<string, string>; remotes?: [string, string][] }[] = [
    { files: {} },
    { files: { "package.json": '{"name":"@acme/widget"}' } },
    { files: { "package.json": '{"name":"  spaced  "}', "go.mod": "module example.com/x\n" } },
    { files: { "package.json": '{"name":""}', "go.mod": "module example.com/jobrunner/v2\n" } },
    { files: { "package.json": '{"name":7}', "go.mod": "// c\n\tmodule   \"example.com/quoted\"\n" } },
    { files: { "package.json": "not json", "go.mod": "module `example.com/raw/`\r\ngo 1.22\r\n" } },
    { files: { "package.json": "[1]", "go.mod": "module v2\n" } },
    { files: { "package.json": "null", "go.mod": "module example.com/v3\n" } },
    { files: { "go.mod": "module example.com/a/v10/\n" } },
    { files: { "go.mod": "module example.com/a/v\n" } },
    { files: { "go.mod": "module example.com/a/v1x\n" } },
    { files: { "go.mod": "go 1.22\nmodulex a/b\n", "pyproject.toml": '[project]\nname = "py-thing"\n' } },
    { files: { "pyproject.toml": '[tool.x]\nname = "no"\n[ project ] # c\nversion = "1"\nname = \'single\'\n' } },
    { files: { "pyproject.toml": '[project]\nname = ""\n', "Cargo.toml": '[package]\nname="crate-name"\n' } },
    { files: { "pyproject.toml": '[project]\nname = "  "\n', "Cargo.toml": "[package]\nname = bare\n" } },
    { files: { "pyproject.toml": 'name = "top"\n[[project]]\nname = "array"\n' } },
    { files: { "Cargo.toml": '[workspace]\nmembers = []\n[workspace.package]\nname = "w"\n' } },
    { files: { "Cargo.toml": '[package]\r\n  name   =   "crlf"  # c\r\n' } },
    {
      files: {
        "pom.xml":
          "<project>\n<!-- <artifactId>commented</artifactId> -->\n<parent><artifactId>parent</artifactId></parent>\n" +
          "<dependencies><dependency><artifactId>dep</artifactId></dependency></dependencies>\n" +
          "<artifactId> own-artifact </artifactId>\n</project>\n",
      },
    },
    {
      files: {
        "pom.xml":
          "<project><build><plugins><artifactId>plugin</artifactId></plugins></build>" +
          "<parentx><artifactId>not-parent</artifactId></parentx></project>",
      },
    },
    { files: { "pom.xml": "<project><modules><module>a</module></modules></project>" } },
    { files: {}, remotes: [["origin", "https://example.com/acme/from-origin.git"]] },
    {
      files: {},
      remotes: [
        ["upstream", "git@example.com:acme/from-upstream.git"],
        ["zeta", "https://example.com/acme/zeta"],
      ],
    },
    { files: { "pom.xml": "<project></project>" }, remotes: [["origin", "/srv/git/local-remote/"]] },
  ];
  const repos = REPOS.map((repo, i) => {
    const root = path.join(temp, `repo-${i}`, "dir-name");
    mkdirSync(root, { recursive: true });
    for (const [file, text] of Object.entries(repo.files)) writeFileSync(path.join(root, file), text);
    if (repo.remotes) {
      const git = (...argv: string[]) => execFileSync("git", argv, { cwd: root, stdio: "ignore" });
      git("init", "-q");
      for (const [name, url] of repo.remotes) git("remote", "add", name, url);
    }
    return { ...repo, root };
  });
  const detected = [];
  for (const { root, ...repo } of repos) detected.push({ ...repo, result: await detectRepoName(root) });
  write("repo_name.json", {
    detect: detected,
    remoteBaseName: [
      "https://github.com/acme/widgets.git",
      "https://github.com/acme/widgets",
      "https://github.com/acme/widgets/",
      "ssh://git@host:2222/srv/git/widgets.git",
      "git@github.com:acme/widgets.git",
      "/srv/git/widgets.git",
      "C:\\repos\\widgets",
      "",
      "/",
      "  https://host/a/b.git  \n",
      "widgets",
      ".git",
      "a/.git",
      "a/b.git/",
      "a/b.git.git",
      "host:",
      "\\\\",
    ].map((url) => ({ url, name: remoteBaseName(url) ?? null })),
  });
} finally {
  rmSync(temp, { recursive: true, force: true });
}
