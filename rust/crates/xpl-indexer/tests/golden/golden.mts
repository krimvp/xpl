/**
 * Writes `cases.json`: what the TypeScript indexer answers for recorded inputs. `tests/golden.rs` gives the Rust
 * port the same inputs and compares.
 *
 *   npx tsx golden.mts <golden directory> <work directory>
 *
 * Run by `regenerate.sh`, from a checkout with `node_modules` (XPL_REPO). `<work directory>/xpl` holds the
 * files of the pinned commit (`git archive`); XPL_GOLDEN_COMMIT is that commit.
 *
 * Each section of the file is one export of `main` below; the comment above it says what the Rust side does
 * with it. Large answers (file lists of the whole repository) are stored as a count and a SHA-256 of their lines.
 */
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import {
  mkdirSync,
  readFileSync,
  readdirSync,
  readlinkSync,
  renameSync,
  rmSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { dirname, join, posix, relative } from "node:path";

const repo = process.env.XPL_REPO ?? process.cwd();
const [goldenDir, workDir] = process.argv.slice(2) as [string, string];
const src = (path: string) => import(join(repo, "packages/indexer/src", path));
const core = await import(join(repo, "packages/core/src/index.ts"));
const files = await src("files.ts");
const commit = await src("commit.ts");
const hash = await src("hash.ts");
const symbols = await src("symbols.ts");
const ast = await src("ast.ts");
const providers = await src("providers.ts");
const analysis = await src("analysis.ts");
const syntaxErrors = await src("syntax-errors.ts");
const keys = await src("languages/keys.ts");
const repoView = await src("repo.ts");
const wasm = await src("wasm.ts");
const wasmFiles = await src("wasm-files.ts");
const parse = await src("parse.ts");
const languages = await src("languages/index.ts");
const treeSitter = await src("tree-sitter.ts");
const cache = await src("extraction-cache.ts");

const sha = (text: string | Buffer): string =>
  createHash("sha256").update(text).digest("hex").slice(0, 16);
const units = (text: string): number[] =>
  Array.from({ length: text.length }, (_, i) => text.charCodeAt(i));

/** A small seeded generator: the inputs it makes are recorded, so the Rust side needs no copy of it. */
function random(seed: number): (n: number) => number {
  let a = seed >>> 0;
  return (n) => {
    a = (a + 0x6d2b79f5) >>> 0;
    let t = a;
    t = Math.imul(t ^ (t >>> 15), t | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) % n;
  };
}

function git(cwd: string, ...args: string[]): string {
  return execFileSync("git", args, {
    cwd,
    encoding: "utf8",
    env: {
      ...process.env,
      GIT_AUTHOR_NAME: "t",
      GIT_AUTHOR_EMAIL: "t@example.com",
      GIT_COMMITTER_NAME: "t",
      GIT_COMMITTER_EMAIL: "t@example.com",
      GIT_CONFIG_GLOBAL: "/dev/null",
      GIT_CONFIG_SYSTEM: "/dev/null",
    },
  }).trim();
}

const xpl = join(workDir, "xpl");
const fixtureNames = readdirSync(join(xpl, "fixtures")).sort();

// ─── paths ──────────────────────────────────────────────────────────────────────────────────────

/** `language_for_path`, `is_lockfile`, `is_index_input_path` of each path. */
function pathCases() {
  const paths = [
    "src/a.ts", "a.d.ts", "a.mts", "a.cts", "App.tsx", "a.TSX", "a.js", "a.mjs", "a.cjs", "a.jsx",
    "main.py", "stubs.pyi", "main.go", "Main.java", "a.rs", "a.rb", "a.php", "a.yaml", "ci.yml",
    "package.json", "pyproject.toml", "CONFIG.TOML", "UPPER.TS", "README.md", "Dockerfile", ".gitignore",
    "archive.tar.gz", ".ts", "a.", "a..ts", "dir.ts/file", "x.html", "x.HTM", "", "a/", "a b.py",
    "package-lock.json", "sub/dir/package-lock.json", "yarn.lock", "Cargo.lock", "go.sum", "pnpm-lock.yaml",
    "lock.json", "locks.ts", "go.mod", "src/lockfile.ts", "poetry.lock", "Gemfile.lock", "composer.lock",
    "uv.lock", "bun.lockb", "PACKAGE-LOCK.JSON", "flake.lock", "Pipfile.lock", "npm-shrinkwrap.json",
    ".explainer/x.json", "sub/.explainer/y.json", ".explainerx/a.ts", "x.explainer.json",
    "x.EXPLAINER.JSON", "x.patch.json", "explainer.json", "patch.json", "a.patch.jsonl",
    "node_modules/a.js", "a/node_modules/b.js", "node_modules", "node_modulesx/a.js", ".git/config",
    "a/.git/x", ".github/workflows/ci.yml", "日本語/ファイル.ts", "héllo.PY",
  ];
  return paths.map((path) => ({
    path,
    language: files.languageForPath(path),
    lockfile: files.isLockfile(path),
    input: files.isIndexInputPath(path),
  }));
}

/** `text_exclusion(path, text)`, where the text is `head`, then `repeat` copies of `unit`, then `tail`. */
function textExclusionCases() {
  const mark = '<script id="xpl-data" type="application/json">{"schema":"code-explainer/bundle@0"';
  const max: number = files.MAX_FILE_BYTES;
  const cases: [path: string, head: string, unit?: string, repeat?: number, tail?: string][] = [
    ["a.ts", "export {};\n"],
    ["a.ts", "a\0b"],
    ["nul-at-8191.txt", "", "a", 8191, "\0"],
    ["nul-at-8192.txt", "", "a", 8192, "\0"],
    // the NUL is code unit 5000 and byte 10000: the sniff counts code units of the text
    ["wide-nul.txt", "", "é", 5000, "\0"],
    ["page.html", `<html>${mark},"files":{}}</script></html>`],
    ["page.HTM", `<html>${mark}`],
    ["page.ts", `<html>${mark}`],
    ["plain.html", "<html></html>"],
    ["yarn.lock", "x"],
    [".explainer/a.ts", "x"],
    ["node_modules/a.ts", "x"],
    ["x.patch.json", "{}"],
    ["big.txt", "", "x", max + 1],
    ["fits.txt", "", "y", max],
    // 3 bytes each in UTF-8, 1 code unit each in UTF-16: the limit counts bytes
    ["wide.txt", "", "€", Math.floor(max / 3) + 1],
    ["wide-fits.txt", "", "€", Math.floor(max / 3)],
  ];
  return cases.map(([path, head, unit = "", repeat = 0, tail = ""]) => ({
    path,
    head,
    unit,
    repeat,
    tail,
    reason: files.textExclusion(path, head + unit.repeat(repeat) + tail) ?? null,
  }));
}

/** `posix_normalize(path)` and `node_join(base, parts)`: Node's `path.posix.normalize` and `path.join`. */
function nodePathCases() {
  const paths = [
    "", ".", "..", "/", "//", "a", "a/", "a//b", "./a", "a/./b", "a/../b", "a/..", "a/../..", "../a",
    "../../a/..", "/a/../..", "/..", "/a/b/../c/", "./", "../", "a/b/c/../../d", "./../a", ".a/..b",
    "a/.../b", "src/../package.json", "/etc/hostname", "é/../ü",
  ];
  const joins: [string, string[]][] = [
    ["/root", ["a.ts"]],
    ["/root", ["src", "a.ts"]],
    ["/root", [""]],
    ["/root/", ["", "a"]],
    ["/root", ["..", "x"]],
    ["/root", ["a/../b", ".", "c"]],
    ["", ["a"]],
    ["", [""]],
    [".", ["a"]],
    ["rel", ["./x/", "y"]],
    ["/", [".explainer", "cache", "extraction-v1"]],
    ["/root", ["/abs"]],
  ];
  return {
    normalize: paths.map((path) => [path, posix.normalize(path)]),
    join: joins.map(([base, parts]) => [base, parts, join(base, ...parts)]),
  };
}

// ─── bytes to text ──────────────────────────────────────────────────────────────────────────────

/** `read_utf8(bytes)`: the UTF-16 code units Node gives for the bytes. */
function utf8Cases() {
  const hex = [
    "", "61", "c3a9", "e282ac", "f09f9880", "efbbbf61", "ff", "fe", "c3", "c328", "a0a1", "e28261",
    "e282", "f09f98", "f09f", "f0", "f0288cbc", "f0908c28", "c080", "c1bf", "e08080", "e09f80", "eda080",
    "edbfbf", "eda0bdedb880", "f4908080", "f5808080", "f8888080", "fc8480808080", "f0808080", "f48fbfbf",
    "ef bf bd".replace(/ /g, ""), "efbfbe", "efbfbf", "61ff62fe63", "e282e282ac", "f09f98f09f9880",
    "80", "bf", "c2", "e0", "e0a0", "ed", "eda0", "f4", "f490", "f48f", "f48fbf", "0d0a", "00",
    "610d0a620d63", "c3a9c3", "e1808061e180", "f1808080f18080", "f3a08081",
  ];
  const rand = random(7);
  for (let i = 0; i < 60; i++) {
    const length = 1 + rand(9);
    let text = "";
    for (let k = 0; k < length; k++) {
      // lead bytes, continuation bytes and ASCII in the mix that makes broken sequences likely
      const pick = rand(6);
      const byte =
        pick === 0
          ? 0x61 + rand(26)
          : pick < 3
            ? 0x80 + rand(64)
            : pick === 3
              ? 0xc0 + rand(32)
              : pick === 4
                ? 0xe0 + rand(16)
                : 0xf0 + rand(16);
      text += byte.toString(16).padStart(2, "0");
    }
    hex.push(text);
  }
  return hex.map((h) => ({ hex: h, units: units(Buffer.from(h, "hex").toString("utf8")) }));
}

// ─── discovery, hashes, commit ids ──────────────────────────────────────────────────────────────

async function indexedFiles(root: string, options: Record<string, unknown> = {}) {
  const info = await files.detectGit(root);
  const discovery = await files.discoverFiles(root, { git: info, ...options });
  const indexed = [];
  for (const file of discovery.files) {
    const text: string = await files.readSource(file);
    const lines: string[] = core.splitLines(text);
    indexed.push({
      path: file.path,
      language: file.language,
      hash: new hash.FileHasher(lines).hashFile(),
      lines: lines.length,
    });
  }
  const id = await commit.resolveCommitId({ git: info, files: indexed, root });
  return { info, discovery, indexed, id };
}

const listSha = (indexed: { path: string; language: string; hash: string; lines: number }[]) =>
  sha(indexed.map((f) => `${f.path}\t${f.language}\t${f.hash}\t${f.lines}\n`).join(""));

/**
 * Discovery of each fixture and of the whole repository at the pinned commit, by walking and through git.
 * `files` rows are `[path, language, hash, lines]`.
 */
async function discoveryCases() {
  const out: Record<string, unknown> = {};
  // walked: the archive is not a git work tree
  const fixtures: Record<string, unknown> = {};
  for (const name of fixtureNames) {
    const walked = await indexedFiles(join(xpl, "fixtures", name));
    fixtures[name] = {
      files: walked.indexed.map((f) => [f.path, f.language, f.hash, f.lines]),
      exclusions: walked.discovery.exclusions,
      warnings: walked.discovery.warnings,
      commit: walked.id,
    };
  }
  out.fixtures = fixtures;
  const summary = (r: Awaited<ReturnType<typeof indexedFiles>>) => ({
    usedGit: r.discovery.usedGit,
    count: r.indexed.length,
    sha: listSha(r.indexed),
    first: r.indexed.slice(0, 3).map((f) => f.path),
    last: r.indexed.slice(-3).map((f) => f.path),
    exclusions: r.discovery.exclusions,
    warnings: r.discovery.warnings,
  });
  const walked = await indexedFiles(xpl);
  out.walk = { ...summary(walked), commit: walked.id };
  // without reading: every candidate the path rules let through, in the order of `localeCompare`
  const listed = await files.discoverFiles(xpl, { git: undefined, content: false });
  out.walkWithoutContent = {
    count: listed.files.length,
    sha: sha(listed.files.map((f: any) => `${f.path}\t${f.language}\t${f.text === undefined}\n`).join("")),
    exclusions: listed.exclusions,
  };
  const typescript = await indexedFiles(xpl, { languages: ["typescript", "tsx"] });
  out.walkTypescript = { ...summary(typescript), commit: typescript.id };
  // every path of the repository through the path rules
  const all = execFileSync("find", [".", "-type", "f"], { cwd: xpl, encoding: "utf8", maxBuffer: 1 << 28 })
    .split("\n")
    .filter(Boolean)
    .map((p) => p.slice(2))
    .sort();
  out.pathRules = {
    count: all.length,
    sha: sha(
      all
        .map(
          (p) => `${p}\t${files.languageForPath(p)}\t${files.isLockfile(p)}\t${files.isIndexInputPath(p)}\n`,
        )
        .join(""),
    ),
  };
  // the same files as a git repository with one commit, then with changes
  git(xpl, "init", "-q", "-b", "main");
  git(xpl, "add", "-A");
  git(xpl, "commit", "-q", "-m", "init");
  const clean = await indexedFiles(xpl);
  out.git = { ...summary(clean), headCommit: clean.id === git(xpl, "rev-parse", "HEAD").slice(0, 7) };
  const sub = await indexedFiles(join(xpl, "packages", "indexer"));
  out.gitSubtree = { ...summary(sub), commit: sub.id };
  rmSync(join(xpl, ".git"), { recursive: true, force: true });
  return out;
}

// ─── spans ──────────────────────────────────────────────────────────────────────────────────────

const SPAN_TEXT = "const a = 1;\n  café 😀 = [\n\n];\r\nlast";

/** `points_to_span`, `span_line_count`, `span_contains`, `compare_pos` and `SpanIndex` on recorded inputs. */
function spanCases() {
  const lines: string[] = core.splitLines(SPAN_TEXT);
  const rand = random(11);
  const points = [];
  for (let i = 0; i < 80; i++) {
    const startRow = rand(lines.length + 1);
    const endRow = startRow + rand(lines.length + 2 - startRow);
    const startCol = rand(14);
    const endCol = i % 5 === 0 ? 0 : rand(14);
    points.push({
      args: [startRow, startCol, endRow, endCol],
      span: ast.pointsToSpan(startRow, startCol, endRow, endCol, lines),
    });
  }
  const spans = [];
  for (let i = 0; i < 40; i++) {
    const startLine = 1 + rand(8);
    const endLine = startLine + (i % 3 === 0 ? 0 : rand(5));
    const startCol = 1 + rand(10);
    const endCol = endLine === startLine ? startCol + rand(10) : 1 + rand(10);
    spans.push({ startLine, startCol, endLine, endCol });
  }
  // duplicates: the first one given is the one found
  spans.push(spans[3]!, spans[7]!);
  const index = new ast.SpanIndex(spans.map((span: unknown, value: number) => ({ span, value })));
  const queries = [];
  for (let line = 0; line <= 14; line++)
    for (const col of [0, 1, 2, 5, 9, 12, 20, Number.MAX_SAFE_INTEGER])
      queries.push({
        line,
        col,
        innermost: index.innermost(line, col) ?? null,
        containing: index.containing(line, col),
      });
  const compare = [];
  for (let i = 0; i < 30; i++) {
    const args = [rand(3), rand(3), rand(3), rand(3)] as const;
    compare.push({ args, sign: Math.sign(ast.comparePos(...args)) });
  }
  return {
    text: SPAN_TEXT,
    points,
    spans: spans.map((span) => ({
      span,
      lineCount: ast.spanLineCount(span),
      contains: [
        [span.startLine, span.startCol],
        [span.startLine, span.startCol - 1],
        [span.endLine, span.endCol],
        [span.endLine, span.endCol + 1],
        [span.startLine - 1, 5],
        [span.endLine + 1, 1],
      ].map(([line, col]) => ast.spanContains(span, line, col)),
    })),
    size: index.size,
    queries,
    compare,
  };
}

/** `node_span` of every node, and `span_between` of the first and last child, for each sample file. */
async function nodeSpanCases() {
  // regenerate.sh unpacked syntax-sample.tree.json there
  const dir = join(workDir, "syntax-sample");
  const out = [];
  for (const name of readdirSync(dir).sort()) {
    const language: string = files.languageForPath(name);
    const grammar = language === "javascript" ? "tsx" : language;
    if (!wasmFiles.isGrammarId(grammar)) continue;
    const text = readFileSync(join(dir, name)).toString("utf8");
    const lines: string[] = core.splitLines(text);
    const parser = await wasm.createParser(grammar);
    const tree = parser.parse(text);
    const rows: string[] = [];
    const stack = [tree.rootNode];
    while (stack.length > 0) {
      const node = stack.pop();
      const s = ast.nodeSpan(node, lines);
      let row = `${s.startLine}:${s.startCol}-${s.endLine}:${s.endCol}`;
      const children = node.children;
      if (children.length > 1) {
        const b = ast.spanBetween(children[0], children[children.length - 1], lines);
        row += ` ${b.startLine}:${b.startCol}-${b.endLine}:${b.endCol}`;
      }
      rows.push(row);
      for (let i = children.length - 1; i >= 0; i--) stack.push(children[i]);
    }
    const spots = syntaxErrors.findSyntaxErrors(tree.rootNode);
    out.push({
      file: name,
      nodes: rows.length,
      sha: sha(rows.join("\n")),
      errors: spots,
      significant: syntaxErrors.significantSyntaxErrors(name, spots) ?? null,
    });
    tree.delete();
    parser.delete();
  }
  return out;
}

/** `significant_syntax_errors` and `syntax_error_warning` on recorded spots. */
function syntaxErrorCases() {
  const spots = [
    [],
    [{ line: 3, inType: false }],
    [{ line: 3, inType: true }],
    [
      { line: 9, inType: false },
      { line: 3, inType: false },
      { line: 9, inType: false },
      { line: 4, inType: true },
      { line: 12, inType: false },
      { line: 1, inType: false },
    ],
  ];
  const significant = spots.map((s, i) => ({
    file: `f${i}.ts`,
    spots: s,
    result: syntaxErrors.significantSyntaxErrors(`f${i}.ts`, s) ?? null,
  }));
  const file = (i: number, lines: number[]) => ({ file: `src/f${i}.ts`, lines });
  const lists = [
    [file(1, [12])],
    [file(1, [12, 40]), file(2, [7])],
    [file(1, [1, 2, 3]), file(2, [1, 2, 3, 4])],
    [1, 2, 3, 4, 5].map((i) => file(i, [i])),
    [1, 2, 3, 4, 5, 6, 7].map((i) => file(i, [i, i + 1, i + 2, i + 3])),
    [],
  ];
  return {
    significant,
    warnings: lists.map((list) => ({ files: list, warning: syntaxErrors.syntaxErrorWarning(list) })),
  };
}

// ─── symbols ────────────────────────────────────────────────────────────────────────────────────

/** `assemble_symbols` on recorded drafts, then `SymbolLookup` at a grid of positions. */
function symbolCases() {
  const text = [
    "class A {", //                1
    "  m() {}", //                 2
    "  m() {}", //                 3
    "  n() { function m() {} }", // 4
    "}", //                        5
    "function f() {} function f() {}", // 6
    "const é = '😀'; function g() {}", //  7
    "", //                         8
    "class A {", //                9
    "  m() {",
    "  }",
    "}",
    "test('x', () => {});",
  ].join("\n");
  const span = (startLine: number, startCol: number, endLine: number, endCol: number) => ({
    startLine,
    startCol,
    endLine,
    endCol,
  });
  const lines: string[] = core.splitLines(text);
  const cases: { name: string; file: string; drafts: unknown[] }[] = [
    {
      name: "duplicates are numbered in source order, parents are the containing duplicate",
      file: "src/a.ts",
      drafts: [
        { path: "A.m", kind: "method", range: span(10, 3, 11, 3), parentPath: "A" },
        { path: "A", kind: "class", range: span(9, 1, 12, 1) },
        { path: "A.m", kind: "method", range: span(3, 3, 3, 8), parentPath: "A" },
        { path: "A", kind: "class", range: span(1, 1, 5, 1) },
        { path: "A.m", kind: "method", range: span(2, 3, 2, 8), parentPath: "A" },
        { path: "A.n", kind: "method", range: span(4, 3, 4, 26), parentPath: "A" },
        { path: "A.n.m", kind: "function", range: span(4, 9, 4, 24), parentPath: "A.n" },
        { path: "f", kind: "function", range: span(6, 17, 6, 31) },
        { path: "f", kind: "function", range: span(6, 1, 6, 15) },
        {
          path: "é",
          kind: "variable",
          range: span(7, 1, 7, 15),
          identifier: span(7, 7, 7, 7),
        },
        { path: "g", kind: "function", range: span(7, 17, 7, 31) },
        { path: "x", kind: "function", range: span(13, 1, 13, 20), anchorOnly: true },
      ],
    },
    {
      name: "drafts without a path or before line 1 are dropped; an inverted range is one line",
      file: "b.py",
      drafts: [
        { path: "", kind: "function", range: span(1, 1, 1, 5) },
        { path: "zero", kind: "function", range: span(0, 1, 2, 5) },
        { path: "inverted", kind: "function", range: span(4, 5, 2, 1) },
        { path: "past", kind: "function", range: span(12, 1, 40, 1) },
      ],
    },
    {
      name: "the parent is the innermost container, else the closest one before, else any other",
      file: "c.go",
      drafts: [
        { path: "T", kind: "type", range: span(1, 1, 5, 1) },
        { path: "T", kind: "type", range: span(2, 1, 4, 1) },
        { path: "T.inner", kind: "method", range: span(3, 1, 3, 5), parentPath: "T" },
        { path: "T.after", kind: "method", range: span(6, 1, 6, 5), parentPath: "T" },
        { path: "T.late", kind: "method", range: span(13, 1, 13, 5), parentPath: "T" },
        { path: "U.before", kind: "method", range: span(7, 1, 7, 5), parentPath: "U" },
        { path: "U", kind: "type", range: span(9, 1, 12, 1) },
        { path: "V.orphan", kind: "method", range: span(8, 1, 8, 1), parentPath: "V" },
        { path: "S", kind: "type", range: span(10, 1, 11, 3), parentPath: "S" },
        // same start: the larger extent sorts first; same extent: input order
        { path: "same", kind: "variable", range: span(10, 1, 10, 4) },
        { path: "same", kind: "variable", range: span(10, 1, 11, 3) },
        { path: "same", kind: "variable", range: span(10, 1, 10, 4) },
      ],
    },
  ];
  const all: unknown[] = [];
  const out = cases.map((c) => {
    const { entries } = symbols.assembleSymbols(c.file, lines, c.drafts);
    all.push(...entries);
    return { ...c, entries };
  });
  const lookup = new symbols.SymbolLookup(all);
  const queries = [];
  for (const file of ["src/a.ts", "b.py", "c.go", "missing.ts"])
    for (let line = 0; line <= 14; line++)
      for (const col of [undefined, 1, 3, 10, 17, 40]) {
        queries.push({
          file,
          line,
          col: col ?? null,
          innermost: lookup.innermost(file, line, col)?.id ?? null,
          from: lookup.fromId(file, line, col),
        });
      }
  const ids = ["src/a.ts#A", "src/a.ts#A~2", "src/a.ts#A.m~3", "src/a.ts#nope", "c.go#same~3"];
  return {
    text,
    cases: out,
    queries,
    get: ids.map((id) => ({ id, symbol: lookup.get(id) ?? null, entry: lookup.entry(id) ?? null })),
  };
}

/** `KeyCollector`: the drafts and warnings after a recorded sequence of `add`. */
function keyCases() {
  const collector = new keys.KeyCollector();
  const span = { startLine: 1, startCol: 1, endLine: 1, endCol: 4 };
  const added = [
    collector.add("a", span, undefined),
    collector.add("a.b", { ...span, startLine: 2, endLine: 2 }, "a"),
  ];
  const drafts = JSON.parse(JSON.stringify(collector.drafts));
  const quiet = collector.warnings();
  for (let i = 0; i < keys.MAX_KEYS_PER_FILE + 5; i++) collector.add(`k${i}`, span, undefined);
  collector.depthLimited = true;
  collector.nestingLimited = true;
  return {
    added,
    drafts,
    quiet,
    limits: [keys.MAX_KEY_DEPTH, keys.MAX_KEYS_PER_FILE, keys.MAX_NESTING],
    kept: collector.drafts.length,
    skipped: collector.skipped,
    warnings: collector.warnings(),
  };
}

/** `SourceRepoView`: `files_in_dir` of each directory, `read_text` of each path. */
function repoViewCases() {
  const paths = ["b.ts", "a.ts", "src/z.ts", "src/a.ts", "src/deep/x.py", "src/deep/Ä.py", "a/b/c/d.go", "./odd.ts"];
  const view = new repoView.SourceRepoView("/nowhere", paths);
  const dirs = ["", ".", "src", "src/", "src/deep", "a", "a/b/c", "missing", "/"];
  const fixture = join(xpl, "fixtures", "ts-jobrunner");
  const disk = new repoView.SourceRepoView(fixture, ["package.json"]);
  const read = ["package.json", "./package.json", "src/../package.json", "missing.json", "../ts-jobrunner/package.json", "/etc/hostname", "src", ""];
  return {
    paths,
    files: [...view.files],
    dirs: dirs.map((dir) => ({ dir, files: view.filesInDir(dir) })),
    read: read.map((path) => {
      const text = disk.readText(path);
      return { path, sha: text === undefined ? null : sha(text) };
    }),
  };
}

// ─── provider facts ─────────────────────────────────────────────────────────────────────────────

/** `normalize_column`, `normalize_provider_range` and `provider_range` on recorded positions. */
function rangeCases() {
  const text = 'const emoji = "😀"; function f() { return f; }\ncafé = 1\r\n\n€𝄞x\n';
  const lines: string[] = core.splitLines(text);
  const columns = [];
  for (let row = -1; row <= lines.length; row++)
    for (let offset = -1; offset <= 12; offset++)
      for (const encoding of ["utf8", "utf16", "utf32"])
        columns.push([row, offset, encoding, providers.normalizeColumn(lines, row, offset, encoding) ?? null]);
  // rows around the emoji of line 0
  for (let offset = 13; offset <= 24; offset++)
    for (const encoding of ["utf8", "utf16", "utf32"])
      columns.push([0, offset, encoding, providers.normalizeColumn(lines, 0, offset, encoding) ?? null]);
  const rand = random(3);
  const ranges = [];
  for (let i = 0; i < 120; i++) {
    const encoding = ["utf8", "utf16", "utf32"][rand(3)]!;
    const start = [rand(5), rand(10)];
    const end = [i % 4 === 0 ? start[0]! : rand(5), rand(10)];
    const range = { start, end, encoding };
    ranges.push({ range, span: providers.normalizeProviderRange(lines, range) ?? null });
  }
  const back = [];
  const tryRange = (range: unknown) => {
    try {
      return { range, provider: providers.providerRange(range, lines) };
    } catch (error) {
      return { range, error: (error as Error).message };
    }
  };
  for (let i = 0; i < 40; i++) {
    const startLine = 1 + rand(4);
    const endLine = startLine + rand(3);
    const whole = i % 3 === 0;
    back.push(
      tryRange(
        whole
          ? { startLine, endLine }
          : i % 3 === 1
            ? { startLine, startCol: 1 + rand(6), endLine, endCol: 1 + rand(6) }
            : { startLine, startCol: 1 + rand(6), endLine },
      ),
    );
  }
  back.push(tryRange({ startLine: 2, startCol: 1, endLine: 3, endCol: 1 }));
  back.push(tryRange({ startLine: 1, endLine: 9 }));
  back.push(tryRange({ startLine: 1, endLine: 0 }));
  return { text, columns, ranges, back };
}

const mapPairs = (map: Map<string, unknown>) => [...map];

function normalized(input: any, output: any) {
  try {
    const n = providers.normalizeProvider(input, output);
    return {
      value: n,
      json: {
        providers: n.providers,
        entries: n.entries,
        refs: n.refs,
        identities: mapPairs(n.identities),
        identifiers: mapPairs(n.identifiers),
        analysis: n.analysis,
      },
    };
  } catch (error) {
    return { value: undefined, json: { error: (error as Error).message } };
  }
}

const inputJson = (input: any) => ({
  root: input.root,
  languages: input.languages,
  files: input.files,
  sources: input.sources,
  symbols: input.symbols,
});

async function buildInput(root: string) {
  const discovery = await files.discoverFiles(root, { git: undefined });
  const sources = [];
  for (const file of discovery.files)
    sources.push({ path: file.path, language: file.language, text: await files.readSource(file) });
  const indexed = sources.map((s) => {
    const lines: string[] = core.splitLines(s.text);
    return {
      path: s.path,
      language: s.language,
      hash: new hash.FileHasher(lines).hashFile(),
      lines: lines.length,
    };
  });
  const view = new repoView.SourceRepoView(
    root,
    indexed.map((f) => f.path),
  );
  for (const source of sources)
    languages.packForFile(source.path, source.language)?.readConfiguration?.(source.path, view);
  const texts = new Map(sources.map((s) => [s.path, s.text]));
  return {
    root,
    sources,
    files: indexed,
    languages: [...new Set(indexed.map((f) => f.language))],
    symbols: [],
    lookup: new symbols.SymbolLookup([]),
    warn: () => {},
    readText: (path: string) => texts.get(path) ?? view.readText(path),
  };
}

/**
 * What the syntax provider (`TreeSitterProvider`) says about each fixture, and what `normalize_provider` and
 * `merge_provider` make of it. The sources are the fixture's files; `output` is the provider's answer, with
 * each relationship as one row `[from, to, kind, file, startRow, startCol, endRow, endCol, resolution]` (the
 * encoding is always utf16). The results are stored as hashes of their lines (an entry with sorted keys, a
 * reference as it is written); XPL_GOLDEN_LINES names a directory to write the lines themselves to, and the
 * Rust test writes its own lines next to them when a hash differs.
 */
async function fixtureProviderCases() {
  const out: Record<string, unknown> = {};
  for (const name of fixtureNames) {
    const input = await buildInput(join(xpl, "fixtures", name));
    const output = await new treeSitter.TreeSitterProvider().analyze(input);
    const n = normalized(input, output);
    const merged = providers.mergeProvider({ entries: [], refs: [] }, n.value);
    const lists: Record<string, string> = {
      entries: n.value.entries.map((e: unknown) => canonical(e) + "\n").join(""),
      refs: n.value.refs.map((r: unknown) => JSON.stringify(r) + "\n").join(""),
      identities: mapPairs(n.value.identities).map((p) => JSON.stringify(p) + "\n").join(""),
      identifiers: mapPairs(n.value.identifiers).map((p) => JSON.stringify(p) + "\n").join(""),
      mergedEntries: merged.entries.map((e: unknown) => canonical(e) + "\n").join(""),
      mergedRefs: merged.refs.map((r: unknown) => JSON.stringify(r) + "\n").join(""),
    };
    const dir = process.env.XPL_GOLDEN_LINES;
    if (dir) {
      mkdirSync(dir, { recursive: true });
      for (const [list, text] of Object.entries(lists)) writeFileSync(join(dir, `${name}.${list}.ts.txt`), text);
    }
    for (const r of output.relationships)
      if (r.evidence.encoding !== "utf16") throw new Error("a relationship that is not utf16");
    out[name] = {
      languages: input.languages,
      files: input.files.length,
      output: {
        ...output,
        relationships: output.relationships.map((r: any) => [
          r.from,
          r.to,
          r.kind,
          r.file,
          ...r.evidence.start,
          ...r.evidence.end,
          r.resolution,
        ]),
      },
      result: {
        providers: n.json.providers,
        counts: Object.fromEntries(
          Object.entries(lists).map(([list, text]) => [list, text.split("\n").length - 1]),
        ),
        sha: Object.fromEntries(Object.entries(lists).map(([list, text]) => [list, sha(text)])),
        analysis: n.json.analysis,
        mergedProviders: merged.providers,
      },
    };
  }
  return out;
}

/** JSON with the keys of every object sorted: how entries are compared (their key order is not part of the index). */
function canonical(value: unknown): string {
  const sort = (v: unknown): unknown =>
    Array.isArray(v)
      ? v.map(sort)
      : v && typeof v === "object"
        ? Object.fromEntries(
            Object.keys(v as object)
              .sort()
              .map((k) => [k, sort((v as Record<string, unknown>)[k])]),
          )
        : v;
  return JSON.stringify(sort(value));
}

/** `normalize_provider` and `merge_provider` on small recorded facts: every rule the tests of TypeScript name. */
async function providerCases() {
  const text = 'const emoji = "😀"; function f() { return f; }\n';
  const input: any = {
    root: "/repo",
    languages: ["typescript"],
    files: [{ path: "a.ts", language: "typescript", hash: core.hashText(text), lines: 2 }],
    lookup: new symbols.SymbolLookup([]),
    warn: () => {},
    sources: [{ path: "a.ts", language: "typescript", text }],
    symbols: [],
    readText: () => undefined,
  };
  const output = (): any => ({
    provider: "semantic",
    version: "1",
    configuration: "default",
    tool: "semantic@1",
    sourceHashes: { "a.ts": core.hashText(text) },
    declarations: [
      {
        identity: "f",
        file: "a.ts",
        name: "f",
        kind: "function",
        identifier: { start: [0, 31], end: [0, 32], encoding: "utf8" },
        declaration: { start: [0, 22], end: [0, 48], encoding: "utf8" },
      },
    ],
    relationships: [],
    analysis: [
      {
        provider: "semantic",
        capabilities: { symbols: "supported", declarationRanges: "supported" },
        files: ["a.ts"],
        results: [
          {
            capabilities: ["symbols", "declarationRanges"],
            status: "supported",
            analyzedFiles: ["a.ts"],
            limitations: [],
          },
        ],
      },
    ],
  });
  const cases: any[] = [];
  const add = (
    name: string,
    caseInput: any,
    facts: any,
    previous?: any,
    keep?: number[],
  ) => {
    // the facts are recorded before normalization, which may not change them
    const recorded = JSON.parse(JSON.stringify({ input: inputJson(caseInput), output: facts }));
    const n = normalized(caseInput, facts);
    const row: any = { name, ...recorded, normalized: n.json };
    if (previous && n.value) {
      const kept = new Set((keep ?? []).map((i) => previous.refs[i]));
      row.previous = JSON.parse(
        JSON.stringify({
          entries: previous.entries,
          refs: previous.refs,
          providers: previous.providers ?? [],
        }),
      );
      row.keep = keep ?? [];
      row.merged = providers.mergeProvider(previous, n.value, kept);
    }
    cases.push(row);
    return n.value;
  };

  add("a declaration with identifier and range", input, output());
  {
    const facts = output();
    facts.declarations = [{ ...facts.declarations[0], name: "invented" }];
    add("an identifier that does not name the declaration is rejected", input, facts);
  }
  for (const encoding of ["utf8", "utf16", "utf32"]) {
    const facts = output();
    const at = (utf8: number) => (encoding === "utf8" ? utf8 : encoding === "utf16" ? utf8 - 2 : utf8 - 3);
    facts.declarations = [
      {
        ...facts.declarations[0],
        identifier: { start: [0, at(31)], end: [0, at(32)], encoding },
        declaration: { start: [0, at(22)], end: [0, at(48)], encoding },
      },
    ];
    add(`positions in ${encoding}`, input, facts);
  }
  for (const [name, start, end] of [
    ["past the source", [0, 99], [0, 100]],
    ["inside a UTF-8 character", [0, 17], [0, 18]],
    ["empty evidence", [0, 31], [0, 31]],
    ["reversed lines", [1, 0], [0, 32]],
  ] as const) {
    const facts = output();
    facts.declarations = [{ ...facts.declarations[0], identifier: { start, end, encoding: "utf8" } }];
    add(`an identifier ${name} is rejected`, input, facts);
  }
  {
    const facts = output();
    facts.declarations = [{ ...facts.declarations[0], declaration: undefined }];
    add("identifier-only facts give no entry", input, facts);
  }
  const before = normalized(input, await new treeSitter.TreeSitterProvider().analyze(input)).value;
  for (const [status, placed] of [
    ["supported", false],
    ["partial", false],
    ["partial", true],
  ] as const) {
    const facts = output();
    facts.declarations = placed ? facts.declarations : [];
    facts.analysis[0].results[0].status = status;
    add(`syntax symbols stay under ${status} structural coverage, declarations: ${placed}`, input, facts, before);
  }
  {
    const sources = [
      { path: "a.ts", language: "typescript", text: "export function a() { a(); return a; }\n" },
      { path: "b.ts", language: "typescript", text: "export function b() { b(); }\n" },
    ];
    const snapshot = {
      ...input,
      sources,
      files: sources.map((s) => ({ path: s.path, language: s.language, hash: core.hashText(s.text), lines: 2 })),
      readText: (path: string) => sources.find((s) => s.path === path)?.text,
    };
    const prior = normalized(snapshot, await new treeSitter.TreeSitterProvider().analyze(snapshot)).value;
    const facts = (): any => ({
      provider: "semantic",
      version: "2",
      tool: "semantic@2",
      configuration: "calls",
      sourceHashes: Object.fromEntries(snapshot.files.map((f: any) => [f.path, f.hash])),
      declarations: [],
      relationships: [],
      analysis: [
        {
          provider: "semantic",
          files: ["a.ts", "b.ts"],
          capabilities: { call: "supported" },
          results: [
            {
              capabilities: ["call"],
              status: "partial",
              analyzedFiles: ["a.ts"],
              limitations: ["Other files were not analyzed."],
            },
          ],
        },
      ],
    });
    const withSymbols = { ...snapshot, symbols: prior.entries.map((e: any) => e.symbol) };
    add("only covered kinds and files are replaced", withSymbols, facts(), prior);
    add("a kept reference survives its replacement", withSymbols, facts(), prior, [0]);
    for (const status of ["unsupported", "failed", "supported"]) {
      const f = facts();
      f.analysis[0].results[0].status = status;
      add(`a ${status} result against earlier references`, snapshot, f, prior);
    }
    {
      const f = facts();
      f.analysis[0].results[0].status = "supported";
      f.sourceHashes = { "a.ts": "stale", "b.ts": snapshot.files[1].hash };
      add("a stale empty result erases nothing", snapshot, f, prior);
    }
    {
      // a precise call that replaces the heuristic one, with a blind spot and the same provider twice
      const f = facts();
      f.analysis[0].results[0] = {
        capabilities: ["call"],
        status: "supported",
        analyzedFiles: ["a.ts", "b.ts"],
        limitations: [],
        resolution: "precise",
      };
      f.relationships = [
        {
          from: "a.ts#a",
          to: "b.ts#b",
          file: "a.ts",
          kind: "call",
          resolution: "precise",
          evidence: { start: [0, 22], end: [0, 23], encoding: "utf16" },
        },
        {
          from: "b.ts#",
          to: "a.ts#a",
          file: "b.ts",
          kind: "import",
          resolution: "precise",
          evidence: { start: [0, 0], end: [0, 6], encoding: "utf16" },
        },
      ];
      f.blind = [{ file: "b.ts", line: 1, col: 23 }];
      const once = add("precise relationships replace heuristic ones; a blind spot keeps its hint", withSymbols, f, prior);
      const merged = providers.mergeProvider(prior, once);
      add("the same provider again keeps one provenance entry", withSymbols, f, merged);
    }
  }
  {
    const facts = output();
    facts.relationships = [
      {
        from: "f",
        to: "f",
        file: "a.ts",
        kind: "reference",
        resolution: "precise",
        evidence: { start: [0, 29], end: [0, 30], encoding: "utf16" },
      },
    ];
    facts.analysis[0].capabilities.call = "supported";
    facts.analysis[0].results[0].capabilities.push("call");
    add("an unknown relationship kind is diagnosed", input, facts);
  }
  {
    const facts = output();
    const call = (start: number) => ({
      from: "f",
      to: "f",
      file: "a.ts",
      kind: "call",
      resolution: "precise",
      evidence: { start: [0, start], end: [0, 43], encoding: "utf16" },
    });
    facts.relationships = [call(42), call(41), call(42)];
    facts.analysis[0].capabilities.call = "supported";
    facts.analysis[0].results[0].capabilities.push("call");
    add("one reference per from, to, kind and site", input, facts, { entries: [], refs: [] });
  }
  {
    const snapshot = {
      ...input,
      sources: [{ path: "a.ts", language: "typescript", text: "class A {\n m() {}\n m() {}\n}\n" }],
    };
    const facts = output();
    facts.sourceHashes = { "a.ts": core.hashText(snapshot.sources[0].text) };
    const method = (identity: string, row: number) => ({
      identity,
      file: "a.ts",
      name: "m",
      path: "A.m",
      kind: "method",
      parent: "A",
      declaration: { start: [row, 1], end: [row, 7], encoding: "utf16" },
    });
    facts.declarations = [
      method("later", 2),
      {
        identity: "A",
        file: "a.ts",
        name: "A",
        kind: "class",
        declaration: { start: [0, 0], end: [3, 1], encoding: "utf16" },
      },
      method("earlier", 1),
    ];
    add("duplicate identities and explicit parents get source-ordered ids", snapshot, facts);
    const twice = output();
    twice.sourceHashes = facts.sourceHashes;
    twice.declarations = [method("same", 1), method("same", 2)];
    add("a duplicate declaration identity is an error", snapshot, twice);
  }
  {
    const snapshot = {
      ...input,
      sources: [{ path: "a.ts", language: "typescript", text: "class A { m() {} }\n" }],
    };
    const facts = output();
    facts.sourceHashes = { "a.ts": core.hashText(snapshot.sources[0].text) };
    facts.analysis[0].capabilities.nesting = "supported";
    facts.analysis[0].results[0].capabilities.push("nesting");
    facts.declarations = [
      {
        identity: "A",
        file: "a.ts",
        name: "A",
        kind: "class",
        declaration: { start: [0, 0], end: [0, 18], encoding: "utf16" },
      },
      {
        identity: "m",
        file: "a.ts",
        name: "m",
        path: "A.m",
        kind: "method",
        parent: "A",
        declaration: { start: [0, 10], end: [0, 16], encoding: "utf16" },
      },
    ];
    const nested = add("nesting gives a parent", snapshot, facts);
    const flat = JSON.parse(JSON.stringify(facts));
    delete flat.analysis[0].capabilities.nesting;
    flat.analysis[0].results[0].capabilities = ["symbols", "declarationRanges"];
    flat.declarations = flat.declarations.map(({ parent: _, ...d }: any) => d);
    add("a provider without nesting cannot remove a parent", snapshot, flat, nested);
  }
  {
    // reports whose keys come in another order, with every optional key
    const facts = output();
    facts.analysis = [
      {
        files: ["a.ts", "other.py"],
        diagnostics: ["from the provider"],
        results: [
          {
            status: "supported",
            capabilities: ["symbols"],
            limitations: ["l"],
            analyzedFiles: ["a.ts", "other.py", "missing.ts"],
          },
        ],
        snapshot: "from-the-provider",
        capabilities: { symbols: "supported" },
        configuration: "c",
        version: "9",
        provider: "semantic",
      },
      {
        provider: "second",
        capabilities: {},
        files: [],
        results: [],
      },
    ];
    add("report keys keep the provider's order", input, facts);
  }
  {
    const facts = output();
    facts.sourceHashes = {};
    add("a missing source hash analyzes nothing", input, facts);
    const other = output();
    other.declarations = [{ ...other.declarations[0], file: "missing.ts" }];
    add("a declaration in a file that is not a source", input, other);
    const scoped = output();
    add("a source outside the languages of the input", { ...input, languages: ["python"] }, scoped);
  }
  return cases;
}

// ─── analysis reports ───────────────────────────────────────────────────────────────────────────

/** `extraction_reports`, `relationship_report` and `relationship_output` on recorded inputs. */
function analysisCases() {
  const file = (path: string, language: string) => ({ path, language, hash: "sha256-v2:000000000000", lines: 3 });
  const indexed = [
    file("a.ts", "typescript"),
    file("b.ts", "typescript"),
    file("c.ts", "typescript"),
    file("d.tsx", "tsx"),
    file("e.py", "python"),
    file("f.json", "json"),
    file("g.md", "text"),
    file("h.rs", "text"),
  ];
  const packs = [
    {
      id: "typescript",
      capabilities: { ...analysis.STRUCTURE_SUPPORT, ...analysis.HEURISTIC_SUPPORT },
      language: "typescript",
    },
    {
      id: "typescript",
      capabilities: { ...analysis.STRUCTURE_SUPPORT, ...analysis.HEURISTIC_SUPPORT },
      language: "tsx",
    },
    {
      id: "python",
      capabilities: { symbols: "supported", declarationRanges: "partial", nesting: "supported", call: "partial", import: "supported" },
      language: "python",
    },
    { id: "json", capabilities: { symbols: "supported", declarationRanges: "supported" }, language: "json" },
  ];
  const outcomes = {
    "a.ts": { status: "supported", limitations: [] },
    "b.ts": { status: "partial", limitations: ["Syntax errors near line 3.", "shared"], diagnostics: ["b.ts: syntax"] },
    "c.ts": { status: "failed", limitations: ["shared", "Extraction failed."], diagnostics: ["c.ts: boom", "again"] },
    "d.tsx": { status: "partial", limitations: ["shared"] },
    "e.py": { status: "supported", limitations: ["py"] },
  };
  const extraction = [
    { files: indexed, packs, outcomes },
    { files: indexed.slice(0, 1), packs: packs.slice(0, 1), outcomes: {} },
    { files: [], packs: [], outcomes: {} },
    { files: indexed.slice(6), packs: [], outcomes: {} },
  ].map((c) => ({
    ...c,
    reports: analysis.extractionReports(
      c.files,
      c.packs.map((p) => ({ pack: p, language: p.language })),
      new Map(Object.entries(c.outcomes)),
    ),
  }));

  const ref = (from: string, to: string, kind: string, line: number, resolution = "precise") => ({
    from,
    to,
    kind,
    site: { startLine: line, startCol: 3, endLine: line, endCol: 6 },
    resolution,
  });
  const results: any[] = [
    undefined,
    { resolution: "precise", refs: [], tool: "scip-typescript@0.3.1" },
    {
      resolution: "precise",
      refs: [ref("a.ts#f", "b.ts#g", "call", 1), ref("a.ts#", "b.ts#g", "import", 1), ref("x.py#f", "a.ts#f", "call", 2)],
      tool: "tool",
      describedFiles: ["b.ts"],
      blind: [{ file: "a.ts", line: 2, col: 5 }],
    },
    {
      resolution: "heuristic",
      refs: [ref("b.ts#g", "a.ts#f", "read", 2, "heuristic")],
      tool: "xpl@1@2",
      coverage: {
        call: { status: "partial", analyzedFiles: ["a.ts"], limitations: ["Calls only in a.ts."], resolution: "precise" },
        read: { status: "supported", analyzedFiles: ["a.ts", "b.ts"], limitations: [] },
        import: { status: "failed", analyzedFiles: [], limitations: ["no imports"] },
      },
      describedFiles: [],
    },
  ];
  const capabilitySets = [analysis.PRECISE_SUPPORT, { call: "supported", read: "partial" }, {}];
  const scoped = ["a.ts", "b.ts", "c.ts"];
  const reports = [];
  for (const [i, output] of results.entries())
    for (const [k, capabilities] of capabilitySets.entries())
      for (const diagnostics of [[], ["d1", "d2"]]) {
        const args = { id: `p${i}${k}`, capabilities, files: scoped, output: output ?? null, diagnostics };
        reports.push({
          ...JSON.parse(JSON.stringify(args)),
          report: analysis.relationshipReport({ id: args.id, capabilities }, scoped, output, diagnostics),
        });
      }

  const sources = [
    { path: "a.ts", language: "typescript", text: "export function f() {\n  g();\n}\n" },
    { path: "b.ts", language: "typescript", text: "export function g() {\n  f; f();\n}\n\n" },
    { path: "x.py", language: "python", text: "def f(): pass\n" },
  ];
  const input: any = {
    root: "/repo",
    languages: ["typescript"],
    files: sources.map((s) => ({ path: s.path, language: s.language, hash: core.hashText(s.text), lines: core.splitLines(s.text).length })),
    sources,
    symbols: [],
    lookup: new symbols.SymbolLookup([]),
    warn: () => {},
    readText: () => undefined,
  };
  const outputs = [];
  for (const [i, output] of results.entries()) {
    if (!output) continue;
    for (const diagnostics of [[], ["d"]]) {
      let result;
      try {
        result = { output: analysis.relationshipOutput(input, { id: `r${i}`, capabilities: analysis.PRECISE_SUPPORT }, output, diagnostics) };
      } catch (error) {
        result = { error: (error as Error).message };
      }
      outputs.push({ id: `r${i}`, result: JSON.parse(JSON.stringify(output)), diagnostics, ...result });
    }
  }
  // a reference from a file that is no source: TypeScript throws
  const stray = { resolution: "precise", refs: [ref("gone.ts#f", "a.ts#f", "call", 1)], tool: "t" };
  let strayResult;
  try {
    const withGone = { ...input, files: [...input.files, { path: "gone.ts", language: "typescript", hash: "h", lines: 1 }] };
    strayResult = { output: analysis.relationshipOutput(withGone, { id: "stray", capabilities: analysis.PRECISE_SUPPORT }, stray, []) };
  } catch (error) {
    strayResult = { error: (error as Error).message };
  }
  return {
    support: {
      structure: analysis.STRUCTURE_SUPPORT,
      heuristic: analysis.HEURISTIC_SUPPORT,
      precise: analysis.PRECISE_SUPPORT,
    },
    extraction,
    reports,
    relationship: { input: inputJson(input), outputs, stray: { result: stray, ...strayResult } },
  };
}

// ─── versions, cache ────────────────────────────────────────────────────────────────────────────

/** The tables of `wasm_files.rs`, and the entry TypeScript's cache writes for one file. */
async function versionCases() {
  const pkg = JSON.parse(readFileSync(join(repo, "packages/indexer/package.json"), "utf8"));
  return {
    indexer: pkg.version,
    grammars: wasmFiles.GRAMMAR_IDS.map((id: string) => ({
      id,
      ...wasmFiles.GRAMMAR_WASM[id],
      version: pkg.dependencies[wasmFiles.GRAMMAR_WASM[id].pkg],
    })),
    runtime: { ...wasmFiles.RUNTIME_WASM, version: pkg.dependencies[wasmFiles.RUNTIME_WASM.pkg] },
    all: wasmFiles.allWasmSources(),
    unknownGrammar: await wasm.loadLanguage("cobol").then(
      () => null,
      (error: Error) => error.message,
    ),
  };
}

async function cacheCase() {
  const root = join(workDir, "cache-root");
  mkdirSync(root, { recursive: true });
  writeFileSync(join(root, "a.ts"), "const a = 1;");
  // the grammar must be the one this process loaded, or TypeScript does not write
  const parser = await wasm.createParser("typescript");
  parser.delete();
  const source = { path: "a.ts", language: "typescript", text: "const a = 1;" };
  const profile = { provider: "test", version: "1", grammar: "typescript", configuration: "default" };
  const instance = new cache.ExtractionCache(root);
  await instance.extract(source, profile, async () => ({ value: 1 }));
  const dir = join(root, ".explainer", "cache", "extraction-v1");
  const names = readdirSync(dir);
  if (names.length !== 1) throw new Error(`expected one cache entry, found ${names.length}`);
  return {
    source,
    profile,
    name: names[0],
    content: readFileSync(join(dir, names[0]!), "utf8"),
    scope: instance.report.scope,
  };
}

/**
 * The cache in directories that are not plain: each scenario is a list of steps that build a root (a file, a
 * directory, a rename, a symlink to a path below the root or to `OUTSIDE`, a directory next to the root).
 * Two builds follow, each with a new cache and one lookup; recorded are the values they got, their reports,
 * the files there are afterwards (an entry of the cache as `<entry>`) and the repository's directories.
 */
async function cacheScenarioCases() {
  type Op = [kind: "file" | "dir" | "rename" | "symlink", path: string, arg?: string];
  const a: Op = ["file", "a.ts", "export function run() {}"];
  const shared: Op = ["file", "shared-cache/source.ts", "export const source = 1;"];
  const scenarios: { name: string; enabled?: boolean; ops: Op[] }[] = [
    { name: "a plain directory", ops: [a] },
    { name: "a disabled cache", enabled: false, ops: [a] },
    ...[".explainer/cache", ".explainer", ".explainer/cache/extraction-v1"].map((path) => ({
      name: `${path} is a link to a source directory`,
      ops: [a, shared, ["symlink", path, "shared-cache"] as Op],
    })),
    {
      name: "a source directory is a link to the cache directory",
      ops: [
        a,
        shared,
        ["dir", ".explainer"],
        ["rename", "shared-cache", ".explainer/cache"],
        ["symlink", "shared-cache", ".explainer/cache"],
      ],
    },
    { name: "the cache directory is a link out of the repository", ops: [a, ["symlink", ".explainer/cache", "OUTSIDE"]] },
    { name: ".explainer is a link to an empty directory of the repository", ops: [a, ["dir", "empty"], ["symlink", ".explainer", "empty"]] },
    { name: "a file is where the cache directory goes", ops: [a, ["file", ".explainer/cache", "a file blocks mkdir"]] },
    {
      name: "empty, hidden, ignored and linked directories",
      ops: [
        a,
        ["dir", "empty"],
        ["dir", "a/b/c"],
        ["dir", ".git/objects"],
        ["dir", ".hidden/x"],
        ["dir", "node_modules/pkg"],
        ["dir", "sub/.explainer"],
        ["dir", "sub/.git"],
        ["symlink", "loop", "a"],
        ["symlink", "a/b/up", "a"],
        ["symlink", "dangling", "nowhere"],
        ["symlink", "to-file", "a.ts"],
      ],
    },
  ];
  const source = { path: "a.ts", language: "typescript", text: "export function run() {}" };
  const profile = { provider: "test", version: "1", grammar: "typescript", configuration: "default" };
  const out = [];
  for (const [i, scenario] of scenarios.entries()) {
    const base = join(workDir, `cache-${i}`);
    const root = join(base, "root");
    const outside = join(base, "outside");
    mkdirSync(root, { recursive: true });
    mkdirSync(outside, { recursive: true });
    for (const [kind, path, arg] of scenario.ops) {
      const abs = join(root, path);
      mkdirSync(dirname(abs), { recursive: true });
      if (kind === "file") writeFileSync(abs, arg!);
      else if (kind === "dir") mkdirSync(abs, { recursive: true });
      else if (kind === "rename") {
        mkdirSync(dirname(join(root, arg!)), { recursive: true });
        renameSync(abs, join(root, arg!));
      } else symlinkSync(arg === "OUTSIDE" ? outside : relative(dirname(abs), join(root, arg!)), abs);
    }
    const values = [];
    const reports = [];
    for (const value of [1, 2]) {
      const instance = new cache.ExtractionCache(root, scenario.enabled ?? true);
      values.push((await instance.extract(source, profile, async () => ({ value }))).value);
      const { wallMs: _, ...report } = instance.report;
      reports.push(report);
    }
    const listing: string[] = [];
    const walk = (dir: string, shown: string) => {
      for (const entry of readdirSync(dir, { withFileTypes: true })) {
        const abs = join(dir, entry.name);
        const inCache = shown.endsWith("extraction-v1/");
        const name = `${shown}${inCache && entry.name.endsWith(".json") ? "<entry>" : entry.name}`;
        if (entry.isSymbolicLink()) listing.push(`${name} -> ${readlinkSync(abs).replace(outside, "OUTSIDE")}`);
        else if (entry.isDirectory()) {
          listing.push(`${name}/`);
          walk(abs, `${name}/`);
        } else listing.push(name);
      }
    };
    walk(root, "");
    walk(outside, "OUTSIDE/");
    const directories = [...(await cache.repositoryDirectoryIdentities(root)).values()].sort();
    out.push({ ...scenario, enabled: scenario.enabled ?? true, values, reports, listing: listing.sort(), directories });
  }
  return { source, profile, scenarios: out };
}

// ─── main ───────────────────────────────────────────────────────────────────────────────────────

const out = {
  commit: process.env.XPL_GOLDEN_COMMIT ?? "",
  paths: pathCases(),
  textExclusion: textExclusionCases(),
  nodePaths: nodePathCases(),
  utf8: utf8Cases(),
  discovery: await discoveryCases(),
  spans: spanCases(),
  nodeSpans: await nodeSpanCases(),
  syntaxErrors: syntaxErrorCases(),
  symbols: symbolCases(),
  keys: keyCases(),
  repoView: repoViewCases(),
  ranges: rangeCases(),
  providers: await providerCases(),
  fixtureProviders: await fixtureProviderCases(),
  analysis: analysisCases(),
  versions: await versionCases(),
  cache: await cacheCase(),
  cacheScenarios: await cacheScenarioCases(),
};
const lines = Object.entries(out).map(([key, value]) => `${JSON.stringify(key)}:${JSON.stringify(value)}`);
writeFileSync(join(goldenDir, "cases.json"), `{\n${lines.join(",\n")}\n}\n`);
for (const [key, value] of Object.entries(out))
  console.error(`${key}: ${JSON.stringify(value).length} bytes`);
