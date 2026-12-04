/**
 * Writes what the TypeScript pack answers beyond `extract`, for every TypeScript / JavaScript file below a
 * directory, for tests/typescript_corpus.rs to compare with: `classifySite` at every word, and `resolveModule`
 * for every module the file names.
 *
 *   npx tsx typescript-answers.mts <directory> <out.json>
 *
 * Run through `typescript-corpus.sh`, from a checkout with `node_modules` (XPL_REPO). `facts.mts` asks
 * `classifySite` only where the pack itself found a site; a SCIP importer asks it at every occurrence, so this
 * asks at the start of every word and every quote, and at a few positions outside the text.
 *
 * The file is one JSON object: `files` is every file of the directory (what the repository view holds),
 * `configs` has, for every `tsconfig*.json`, `jsconfig*.json` and `package.json`, what `parseJsonc` reads from
 * it and what `readProjectConfiguration` does with it (`[path, [<value>] or [], <found>, [<path read>, ...]]`),
 * and `rows` has a line per source file, keyed by the path below the directory:
 *
 *   "src/queue.ts": { "language": "typescript", "sha": "<of the bytes>", "positions": <how many were asked>,
 *                     "classified": [[line, col, <ClassifiedSite>], ...],
 *                     "resolved": [[<module>, [<file>, ...]], ...] }
 *
 * `classified` holds the positions with an answer; every other position asked answered nothing. The positions
 * are the ones `positions_of` in tests/typescript_corpus.rs computes. `resolved` holds every module of the
 * file's imports and exports, and a few specifiers no file names (`MORE_SPECIFIERS`).
 */
import { createHash } from "node:crypto";
import { readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";

const repo = process.env.XPL_REPO ?? process.cwd();
const src = (path: string) => import(join(repo, "packages/indexer/src", path));
const files = await src("files.ts");
const parse = await src("parse.ts");
const repoView = await src("repo.ts");
const tsModules = await src("languages/ts-modules.ts");

const [directory, outFile] = process.argv.slice(2) as [string, string];
const discovery = await files.discoverFiles(directory, { git: undefined });
const paths: string[] = discovery.files.map((f: { path: string }) => f.path);
const view = new repoView.SourceRepoView(directory, paths);
const pool = new parse.ParserPool();
const out: string[] = [];

/** Specifiers asked for in every file: directories, a query, a URL, a subpath import, a bare name. */
const MORE_SPECIFIERS = [".", "./", "..", "../", "./index", "./index.js?raw#x", "node:fs", "#internal", "@", "a/b"];

/** A word starts where an ASCII letter, digit, `_`, `$`, `#` or a character above ASCII follows none of them. */
const word = (code: number) =>
  code > 127 ||
  (code >= 48 && code <= 57) ||
  (code >= 65 && code <= 90) ||
  (code >= 97 && code <= 122) ||
  code === 95 ||
  code === 36 ||
  code === 35;
const quote = (code: number) => code === 34 || code === 39 || code === 96;

function positionsOf(lines: string[]): [number, number][] {
  const positions: [number, number][] = [];
  for (let i = 0; i < lines.length; i++) {
    const line = lines[i]!;
    let inWord = false;
    for (let j = 0; j < line.length; j++) {
      const code = line.charCodeAt(j);
      const isWord = word(code);
      if ((isWord && !inWord) || quote(code)) positions.push([i + 1, j + 1]);
      inWord = isWord;
    }
  }
  const last = lines.length;
  const width = lines[0]?.length ?? 0;
  // outside the text: before the first line and column, after the last ones
  positions.push([0, 0], [0, 1], [1, 0], [1, width + 1], [1, width + 5], [last + 1, 1], [last + 5, 3]);
  return positions;
}

const configs: unknown[] = [];
for (const path of paths) {
  if (!/^(tsconfig.*|jsconfig.*|package)\.json$/.test(path.slice(path.lastIndexOf("/") + 1))) continue;
  const reads: string[] = [];
  const recording = {
    root: view.root,
    files: view.files,
    filesInDir: (dir: string) => view.filesInDir(dir),
    readText: (read: string) => {
      reads.push(read);
      return view.readText(read);
    },
  };
  const found = tsModules.readProjectConfiguration(recording, path);
  const parsed = tsModules.parseJsonc(view.readText(path) ?? "");
  configs.push([path, parsed === undefined ? [] : [parsed], found, reads]);
}

for (const file of discovery.files) {
  const bytes = readFileSync(file.abs);
  const row = await parse.withParsedFile(
    pool,
    file.path,
    file.language,
    bytes.toString("utf8"),
    (ctx: any, pack: any) => {
      if (pack.id !== "typescript") return undefined;
      const positions = positionsOf(ctx.lines);
      const classified: unknown[] = [];
      for (const [line, col] of positions) {
        const site = pack.classifySite(ctx, line, col);
        if (site) classified.push([line, col, site]);
      }
      const facts = pack.extract(ctx);
      const modules = new Set<string>();
      for (const binding of facts.imports) modules.add(binding.module);
      for (const fact of facts.exports ?? []) if (fact.module !== undefined) modules.add(fact.module);
      for (const site of facts.sites) if (site.kind === "import") modules.add(site.name);
      for (const spec of MORE_SPECIFIERS) modules.add(spec);
      const resolved = [...modules].map((spec) => [spec, pack.resolveModule(spec, file.path, view)]);
      return {
        language: file.language,
        sha: createHash("sha256").update(bytes).digest("hex").slice(0, 16),
        positions: positions.length,
        classified,
        resolved,
      };
    },
  );
  if (row) out.push(`${JSON.stringify(file.path)}:${JSON.stringify(row)}`);
}
await pool.dispose();
writeFileSync(outFile, `{"files":${JSON.stringify(paths)},\n"configs":${JSON.stringify(configs)},\n"rows":{\n${out.join(",\n")}\n}}\n`);
console.error(`${out.length} files`);
