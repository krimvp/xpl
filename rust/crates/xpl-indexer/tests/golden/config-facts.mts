/**
 * Writes what the TypeScript config packs (`json`, `yaml`, `toml`) give for the files below a directory, for
 * `tests/config_golden.rs` to compare with the Rust packs.
 *
 *   npx tsx config-facts.mts <directory> <out.json>
 *
 * Run through `config-tags.sh`, from a checkout with `node_modules` (XPL_REPO). It is `facts.mts` for these
 * three packs, with two things more: a pack that throws is recorded instead of ending the run, and the lines
 * of the syntax errors the build would warn about are written too (the JSON pack decides which count).
 *
 * The file is one JSON object, a line per source file, keyed by the path below the directory:
 *
 *   "a/config.yaml": { "language": "yaml", "pack": "yaml", "sha": "<of the bytes>",
 *                      "facts": <FileFacts>, "errorLines": [3, 9] }
 *
 * `facts` is `pack.extract(ctx)` as it is; a pack that threw has `"error": "<message>"` in its place.
 * `errorLines` is `significantSyntaxErrors(path, findSyntaxErrors(root, pack))?.lines ?? null`.
 */
import { createHash } from "node:crypto";
import { closeSync, openSync, readFileSync, writeSync } from "node:fs";
import { join } from "node:path";

const repo = process.env.XPL_REPO ?? process.cwd();
const src = (path: string) => import(join(repo, "packages/indexer/src", path));
const files = await src("files.ts");
const parse = await src("parse.ts");
const syntaxErrors = await src("syntax-errors.ts");

const [directory, outFile] = process.argv.slice(2) as [string, string];
const discovery = await files.discoverFiles(directory, { git: undefined });
const pool = new parse.ParserPool();
const out = openSync(outFile, "w");
let count = 0;
for (const file of discovery.files) {
  if (!["json", "yaml", "toml"].includes(file.language)) continue;
  const bytes = readFileSync(file.abs);
  const row = await parse.withParsedFile(
    pool,
    file.path,
    file.language,
    bytes.toString("utf8"),
    (ctx: any, pack: any) => {
      let result: object;
      try {
        result = { facts: pack.extract(ctx) };
      } catch (error) {
        result = { error: error instanceof Error ? error.message : String(error) };
      }
      return {
        language: file.language,
        pack: pack.id,
        sha: createHash("sha256").update(bytes).digest("hex").slice(0, 16),
        ...result,
        errorLines:
          syntaxErrors.significantSyntaxErrors(
            file.path,
            syntaxErrors.findSyntaxErrors(ctx.tree.rootNode, pack),
          )?.lines ?? null,
      };
    },
  );
  writeSync(
    out,
    `${count === 0 ? "{\n" : ",\n"}${JSON.stringify(file.path)}:${JSON.stringify(row)}`,
  );
  count++;
}
await pool.dispose();
writeSync(out, `${count === 0 ? "{" : ""}\n}\n`);
closeSync(out);
console.error(`${count} files`);
