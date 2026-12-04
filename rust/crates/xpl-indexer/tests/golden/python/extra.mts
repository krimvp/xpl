/**
 * Writes what the TypeScript Python pack answers beyond `extract`, for the Python files below a directory:
 * `classifySite` at every position of every line, and `resolveModule` / `submoduleSpec` for the modules each
 * file names. `../facts.mts` writes the facts themselves; `tests/python_golden.rs` compares both with the
 * Rust pack.
 *
 *   npx tsx extra.mts <directory> <out.json> [--hash]
 *
 * Run through `regenerate.sh` of this directory, from a checkout with `node_modules` (XPL_REPO).
 *
 * The file is one JSON object: `files` is every path of the directory's `RepoView`, in its order, and `python`
 * has a line per Python file, keyed by the path below the directory:
 *
 *   "pkg/queue.py": { "sha": "<of the bytes>",
 *                     "classified": [[line, fromCol, toCol, kind, startLine, startCol, endLine, endCol, bare], ...],
 *                     "modules": [[spec, [file, ...]], ...],
 *                     "submodules": [[module, name, spec or null, [file, ...]], ...] }
 *
 * - `classified`: `classifySite(ctx, line, col)` for every column from 1 to one past the end of every line. A
 *   row is a run of columns of one line with the same answer; positions without a site have no row. With
 *   `--hash` (a corpus too big to commit) it is `{ "rows": <count>, "sha": "<of JSON.stringify(rows)>" }`.
 * - `modules`: `resolveModule(spec, file, view)` for every module the file's facts name (bindings, star
 *   exports, import sites), then for one other file of the directory spelled every way: by each dotted suffix of
 *   its path, and as relative, padded and malformed specifiers.
 * - `submodules`: `submoduleSpec(module, importedName)` for every `from module import name` binding, and what
 *   that specifier resolves to.
 */
import { createHash } from "node:crypto";
import { readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";

const repo = process.env.XPL_REPO ?? process.cwd();
const src = (path: string) => import(join(repo, "packages/indexer/src", path));
const files = await src("files.ts");
const parse = await src("parse.ts");
const repoView = await src("repo.ts");
const { pythonPack } = await src("languages/python.ts");

const args = process.argv.slice(2);
const hash = args.includes("--hash");
const [directory, outFile] = args.filter((a) => a !== "--hash") as [string, string];
const sha = (data: string | Buffer) => createHash("sha256").update(data).digest("hex").slice(0, 16);

const discovery = await files.discoverFiles(directory, { git: undefined });
const paths: string[] = discovery.files.map((f: { path: string }) => f.path);
const view = new repoView.SourceRepoView(directory, paths);
const python = discovery.files.filter((f: { language: string }) => f.language === "python");
const pool = new parse.ParserPool();
const lines: string[] = [];
for (const [i, file] of python.entries()) {
  const bytes = readFileSync(file.abs);
  const row = await parse.withParsedFile(
    pool,
    file.path,
    file.language,
    bytes.toString("utf8"),
    (ctx: any, pack: any) => {
      const facts = pack.extract(ctx);

      const rows: unknown[][] = [];
      ctx.lines.forEach((text: string, index: number) => {
        let run: { answer: unknown[] | undefined; key: string; from: number; to: number } | undefined;
        const flush = () => {
          if (run?.answer) rows.push([index + 1, run.from, run.to, ...run.answer]);
        };
        for (let col = 1; col <= text.length + 1; col++) {
          const c = pack.classifySite(ctx, index + 1, col);
          const answer = c
            ? [c.kind, c.site.startLine, c.site.startCol, c.site.endLine, c.site.endCol, c.bare === true]
            : undefined;
          const key = JSON.stringify(answer ?? null);
          if (run && run.key === key) run.to = col;
          else {
            flush();
            run = { answer, key, from: col, to: col };
          }
        }
        flush();
      });

      const specs = new Set<string>();
      for (const binding of facts.imports) specs.add(binding.module);
      for (const fact of facts.exports ?? []) if (fact.module !== undefined) specs.add(fact.module);
      for (const site of facts.sites) if (site.kind === "import") specs.add(site.name);
      const other = python[(i * 7 + 3) % python.length].path
        .replace(/\.pyi?$/, "")
        .replace(/\/__init__$/, "");
      const parts = other.split("/");
      parts.forEach((_: string, k: number) => specs.add(parts.slice(k).join(".")));
      const last = parts[parts.length - 1];
      for (const spec of [".", "..", "...", `.${last}`, `..${last}`, ` ${last} `, `${last}.`, `${last}-x`, ""])
        specs.add(spec);
      const modules = [...specs].map((spec) => [spec, pythonPack.resolveModule(spec, file.path, view)]);

      const submodules = facts.imports
        .filter((binding: any) => binding.importedName !== undefined)
        .map((binding: any) => {
          const spec = pythonPack.submoduleSpec(binding.module, binding.importedName);
          return [
            binding.module,
            binding.importedName,
            spec ?? null,
            spec === undefined ? [] : pythonPack.resolveModule(spec, file.path, view),
          ];
        });

      return {
        sha: sha(bytes),
        classified: hash ? { rows: rows.length, sha: sha(JSON.stringify(rows)) } : rows,
        modules,
        submodules,
      };
    },
  );
  lines.push(`${JSON.stringify(file.path)}:${JSON.stringify(row)}`);
}
await pool.dispose();
writeFileSync(
  outFile,
  `{"files":${JSON.stringify(paths)},\n"python":{\n${lines.join(",\n")}\n}}\n`,
);
console.error(`${lines.length} files`);
