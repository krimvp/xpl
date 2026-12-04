/**
 * Dumps what web-tree-sitter says about every node of every source file below a directory, for the Rust
 * syntax layer (`src/syntax.rs`) to be compared with (`tests/syntax.rs`, PORTING.md Decisions 9).
 *
 *   npx tsx syntax-dump.mts <directory> <out.json>              one line of JSON per file: node count and hash
 *   npx tsx syntax-dump.mts <directory> --full <relative path>  the whole dump of one file, to find a difference
 *
 * Run from a checkout with `node_modules` (XPL_REPO, default the current directory). The dump of a file is
 * text, one line per node in source order, and `dumpFile` below is its definition: `tests/common/mod.rs`
 * (`syntax_dump`) writes the same text with the Rust layer, and the two are compared by their SHA-256.
 *
 * A line holds what the indexer reads from a node: type, offsets, points, flags, a hash of the text, the
 * parent, child counts, siblings, and the answers of `childForFieldName`, `childrenForFieldName`,
 * `descendantForPosition` and `descendantsOfType` for a rotating sample of arguments. Rust, Ruby and PHP
 * files also list the matches of their tags query.
 */
import { createHash } from "node:crypto";
import { readdirSync, readFileSync, statSync, writeFileSync } from "node:fs";
import { join } from "node:path";

const repo = process.env.XPL_REPO ?? process.cwd();
const wasm = await import(join(repo, "packages/indexer/src/wasm.ts"));
const files = await import(join(repo, "packages/indexer/src/files.ts"));
const { Query } = await import(join(repo, "node_modules/web-tree-sitter/web-tree-sitter.js"));

type Node = any;

/** The grammar a file is parsed with here: its language, and tsx for JavaScript. */
function grammarFor(path: string): string | undefined {
  const language: string = files.languageForPath(path);
  if (language === "text") return undefined;
  return language === "javascript" ? "tsx" : language;
}

function fnv(text: string): string {
  let h = 0x811c9dc5;
  for (let i = 0; i < text.length; i++) {
    h ^= text.charCodeAt(i);
    h = Math.imul(h, 16777619) >>> 0;
  }
  return h.toString(16);
}

const id = (node: Node | null | undefined): string =>
  node ? `${node.startIndex}-${node.endIndex}:${JSON.stringify(node.type)}` : "-";
const point = (p: { row: number; column: number }): string => `${p.row}:${p.column}`;

const queries = new Map<string, any>();
async function tagsQuery(grammar: string): Promise<any | undefined> {
  if (!["rust", "ruby", "php"].includes(grammar)) return undefined;
  if (!queries.has(grammar)) {
    const text = readFileSync(join(repo, `packages/indexer/src/tags/${grammar}.scm`), "utf8");
    queries.set(grammar, new Query(await wasm.loadLanguage(grammar), text));
  }
  return queries.get(grammar);
}

const parsers = new Map<string, any>();

async function dumpFile(grammar: string, source: string): Promise<{ nodes: number; text: string }> {
  if (!parsers.has(grammar)) parsers.set(grammar, await wasm.createParser(grammar));
  const language = await wasm.loadLanguage(grammar);
  const tree = parsers.get(grammar).parse(source);
  const fields: (string | null)[] = language.fields;
  const fieldCount = fields.length - 1;
  const root: Node = tree.rootNode;
  const lines: string[] = [];
  const stack: { node: Node; depth: number }[] = [{ node: root, depth: 0 }];
  let i = 0;
  while (stack.length > 0) {
    const { node, depth } = stack.pop()!;
    const children: Node[] = node.children;
    const named: Node[] = node.namedChildren;
    const parts = [
      String(depth),
      JSON.stringify(node.type),
      `${node.startIndex}-${node.endIndex}`,
      `${point(node.startPosition)}-${point(node.endPosition)}`,
      (node.isNamed ? "n" : "-") + (node.isError ? "e" : "-") + (node.isMissing ? "m" : "-") + (node.hasError ? "h" : "-"),
      fnv(node.text),
      `p=${id(node.parent)}`,
      `c=${children.length}/${named.length}/${node.namedChildCount}`,
      `s=${id(node.nextSibling)}`,
      `l=${id(node.lastNamedChild)}`,
      `c1=${id(node.child(1))}`,
      `n0=${id(node.namedChild(0))}`,
    ];
    const probes: number[] = [];
    if (i % 16 === 0) for (let f = 1; f <= fieldCount; f++) probes.push(f);
    else if (fieldCount > 0) for (let k = 0; k < 6; k++) probes.push(1 + ((i + k) % fieldCount));
    for (const f of new Set(probes)) {
      const name = fields[f]!;
      const one = node.childForFieldName(name);
      const all: Node[] = node.childrenForFieldName(name);
      if (one || all.length > 0) parts.push(`f:${name}=${id(one)}|${all.map(id).join(",")}`);
    }
    if (i % 16 === 0) parts.push(`f?=${id(node.childForFieldName("no_such_field"))}|${node.childrenForFieldName("no_such_field").length}`);
    if (i % 10 === 0) {
      parts.push(`d=${id(root.descendantForPosition(node.startPosition, node.endPosition))}`);
      parts.push(`d1=${id(root.descendantForPosition(node.startPosition))}`);
    }
    if (i % 50 === 0) {
      const types = [...new Set([node.type, "identifier", "ERROR", ...children.map((c) => c.type)])];
      const found: Node[] = node.descendantsOfType(types);
      let starts = 0;
      let ends = 0;
      for (const d of found) {
        starts += d.startIndex;
        ends += d.endIndex;
      }
      parts.push(`t=${found.length}/${starts}/${ends}/${id(found[0])}/${id(found.at(-1))}`);
    }
    lines.push(parts.join(" "));
    for (let c = children.length - 1; c >= 0; c--) stack.push({ node: children[c], depth: depth + 1 });
    i++;
  }
  const query = await tagsQuery(grammar);
  if (query) {
    for (const match of query.matches(root)) {
      const captures = match.captures.map((c: any) => `${c.name}=${id(c.node)}`).join(" ");
      lines.push(`q ${match.patternIndex ?? match.pattern} ${captures}`);
    }
  }
  tree.delete();
  return { nodes: i, text: lines.join("\n") + "\n" };
}

const SKIP = new Set([".git", "node_modules", "target", "dist", "_site"]);

function walk(root: string, rel: string, out: string[]): void {
  for (const entry of readdirSync(join(root, rel), { withFileTypes: true })) {
    const path = rel === "" ? entry.name : `${rel}/${entry.name}`;
    if (entry.isDirectory()) {
      if (!SKIP.has(entry.name)) walk(root, path, out);
    } else if (entry.isFile()) out.push(path);
  }
}

const [root, out, full] = process.argv.slice(2) as [string, string, string | undefined];
if (out === "--full") {
  const grammar = grammarFor(full!)!;
  process.stdout.write((await dumpFile(grammar, readFileSync(join(root, full!), "utf8"))).text);
} else {
  const paths: string[] = [];
  walk(root, "", paths);
  paths.sort();
  const records: string[] = [];
  let nodes = 0;
  for (const path of paths) {
    const grammar = grammarFor(path);
    const abs = join(root, path);
    if (!grammar || statSync(abs).size > files.MAX_FILE_BYTES) continue;
    const bytes = readFileSync(abs);
    if (bytes.subarray(0, files.BINARY_SNIFF_BYTES).includes(0)) continue;
    const dump = await dumpFile(grammar, bytes.toString("utf8"));
    nodes += dump.nodes;
    records.push(
      JSON.stringify({
        path,
        grammar,
        source: createHash("sha256").update(bytes).digest("hex").slice(0, 16),
        nodes: dump.nodes,
        dump: createHash("sha256").update(dump.text, "utf8").digest("hex").slice(0, 16),
      }),
    );
  }
  writeFileSync(out, `[\n${records.join(",\n")}\n]\n`);
  console.error(`${out}: ${records.length} files, ${nodes} nodes`);
}
