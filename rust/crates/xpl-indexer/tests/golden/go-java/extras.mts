/**
 * Writes what the TypeScript Go and Java packs answer outside `extract`, for tests/go_java_facts.rs to
 * compare with: build constraints, module resolution, package names, and the implicit `implements` pass.
 *
 *   npx tsx extras.mts <directory> <out.json>
 *
 * Run through `corpus.sh` (or by hand from a checkout with `node_modules`, XPL_REPO). The file is one JSON
 * object:
 *
 *   "repo":    every file discovery found below <directory>: the files of the `RepoView` the packs read
 *   "built":   the files of the index `buildIndex` made (the same list, unless the build left some out)
 *   "files":   per Go or Java file of <directory>:
 *                "offByDefault"  goPack.offByDefault(path, repo)                      (Go)
 *                "packageName"   javaPack.packageName(path, repo)                     (Java)
 *                "modules"       [spec, pack.resolveModule(spec, path, repo)] for each import of the file
 *   "entries": the symbols `buildIndex` assembled for the Go and Java files (ids, `~2`, hashes): the
 *              entries `inferRefs` is given, without those of other languages, which the Go pass skips
 *   "infer":   what `goPack.inferRefs` was given and what it returned in that build: the paths of its
 *              files, the resolver's refs, and the output. null without Go files.
 *
 * `buildIndex` asks git for the files of a checkout, so it runs on a copy of <directory> outside any
 * repository: it then walks, like facts.mts.
 */
import { cpSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const repo = process.env.XPL_REPO ?? process.cwd();
const src = (path: string) => import(join(repo, "packages/indexer/src", path));
const files = await src("files.ts");
const parse = await src("parse.ts");
const repoView = await src("repo.ts");
const packs = await src("languages/index.ts");
const build = await src("build.ts");

const [directory, outFile] = process.argv.slice(2) as [string, string];
const discovery = await files.discoverFiles(directory, { git: undefined });
const view = new repoView.SourceRepoView(
  directory,
  discovery.files.map((f: { path: string }) => f.path),
);
const pool = new parse.ParserPool();
const rows: string[] = [];
for (const file of discovery.files) {
  const text = readFileSync(file.abs).toString("utf8");
  const row = await parse.withParsedFile(
    pool,
    file.path,
    file.language,
    text,
    (ctx: any, pack: any) => {
      if (pack.id !== "go" && pack.id !== "java") return undefined;
      const specs: string[] = [];
      for (const binding of pack.extract(ctx).imports ?? [])
        if (!specs.includes(binding.module)) specs.push(binding.module);
      return {
        offByDefault: pack.offByDefault?.(file.path, view),
        packageName: pack.packageName?.(file.path, view),
        modules: specs.map((spec) => [spec, pack.resolveModule(spec, file.path, view)]),
      };
    },
  );
  if (row) rows.push(`${JSON.stringify(file.path)}:${JSON.stringify(row)}`);
}
await pool.dispose();

let infer: unknown = null;
let entries: any[] = [];
let built: string[] = [];
const goInfer = packs.goPack.inferRefs;
packs.goPack.inferRefs = (input: any) => {
  const output = goInfer(input);
  entries = input.entries;
  infer = { files: input.files.map((f: any) => f.path), refs: input.refs, output };
  return output;
};
// The Java pack has no such pass; one that infers nothing shows the entries of a build without Go files.
packs.javaPack.inferRefs = (input: any) => {
  entries = input.entries;
  return [];
};
const copy = mkdtempSync(join(tmpdir(), "xpl-go-java-extras."));
try {
  cpSync(directory, copy, { recursive: true });
  const result = await build.buildIndex({ root: copy, precise: "off", cache: false });
  built = result.index.files.map((f: { path: string }) => f.path);
} finally {
  rmSync(copy, { recursive: true, force: true });
}
const ours = new Set(
  discovery.files
    .filter((f: { language: string }) => f.language === "go" || f.language === "java")
    .map((f: { path: string }) => f.path),
);
const line = (value: unknown) => JSON.stringify(value);
writeFileSync(
  outFile,
  `{\n"repo":${line(discovery.files.map((f: { path: string }) => f.path))},\n` +
    `"built":${line(built)},\n` +
    `"files":{\n${rows.join(",\n")}\n},\n` +
    `"entries":[\n${entries
      .filter((e) => ours.has(e.symbol.file))
      .map(line)
      .join(",\n")}\n],\n` +
    `"infer":${line(infer)}\n}\n`,
);
console.error(`${rows.length} files, ${infer ? (infer as any).output.length : "no"} inferred refs`);
