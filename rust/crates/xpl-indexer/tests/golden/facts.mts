/**
 * Writes what the TypeScript language packs extract from the files below a directory, for the tests of a
 * ported pack to compare with.
 *
 *   npx tsx facts.mts <directory> <out.json> [pack id...]
 *
 * Run through `regenerate.sh --facts`, from a checkout with `node_modules` (XPL_REPO). With pack ids
 * (`typescript`, `python`, `go`, `java`, `yaml`, `json`, `toml`) only the files of those packs are written.
 *
 * The file is one JSON object, a line per source file, keyed by the path below the directory:
 *
 *   "src/queue.ts": { "language": "typescript", "pack": "typescript", "sha": "<of the bytes>",
 *                     "facts": <FileFacts>, "classified": [[line, col, <ClassifiedSite or null>], ...] }
 *
 * `facts` is `pack.extract(ctx)` as it is; `classified` is `pack.classifySite(ctx, line, col)` at the start of
 * each site of the facts. In Rust, `common::ts_facts(facts)` equals `serde_json::to_value(&extract(..))`
 * when the port is faithful (tests/common/mod.rs).
 */
import { createHash } from "node:crypto";
import { readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";

const repo = process.env.XPL_REPO ?? process.cwd();
const src = (path: string) => import(join(repo, "packages/indexer/src", path));
const files = await src("files.ts");
const parse = await src("parse.ts");
const repoView = await src("repo.ts");

const [directory, outFile, ...only] = process.argv.slice(2) as [string, string, ...string[]];
const discovery = await files.discoverFiles(directory, { git: undefined });
const view = new repoView.SourceRepoView(
  directory,
  discovery.files.map((f: { path: string }) => f.path),
);
const pool = new parse.ParserPool();
const lines: string[] = [];
for (const file of discovery.files) {
  const bytes = readFileSync(file.abs);
  const row = await parse.withParsedFile(
    pool,
    file.path,
    file.language,
    bytes.toString("utf8"),
    (ctx: any, pack: any) => {
      if (only.length > 0 && !only.includes(pack.id)) return undefined;
      pack.readConfiguration?.(file.path, view);
      const facts = pack.extract(ctx);
      const classified = (facts.sites ?? []).map((site: any) => [
        site.site.startLine,
        site.site.startCol,
        pack.classifySite(ctx, site.site.startLine, site.site.startCol) ?? null,
      ]);
      return {
        language: file.language,
        pack: pack.id,
        sha: createHash("sha256").update(bytes).digest("hex").slice(0, 16),
        facts,
        classified,
      };
    },
  );
  if (row) lines.push(`${JSON.stringify(file.path)}:${JSON.stringify(row)}`);
}
await pool.dispose();
writeFileSync(outFile, `{\n${lines.join(",\n")}\n}\n`);
console.error(`${lines.length} files`);
