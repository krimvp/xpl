/**
 * Writes what the TypeScript tags providers (`rust-tags`, `ruby-tags`, `php-tags`) return for the projects
 * below a directory, for the tests of the ported providers to compare with.
 *
 *   npx tsx provider-facts.mts <directory> <out.json> [provider id...]
 *
 * Run through `config-tags.sh`, from a checkout with `node_modules` (XPL_REPO). Each directory directly below
 * <directory> is one project: its files are discovered without git, as `facts.mts` does, and every provider
 * that has a file of its language there is run once on all of them, with the input `buildIndex` gives it (no
 * extraction cache). With provider ids only those providers run.
 *
 * The file is one JSON object, a line per project, keyed by the name of its directory:
 *
 *   "rs-jobrunner": { "files": [["src/main.rs", "rust", "<sha of the bytes>"], ...],
 *                     "providers": { "rust-tags": { "output": <ProviderOutput>, "warnings": [...] } } }
 *
 * `files` are the sources the providers were given, in that order. `output` is what `provider.analyze(input)`
 * resolved to, `warnings` what it passed to `input.warn`. A provider that threw has `"error": "<message>"` in
 * place of `output`. `tests/tags_golden.rs` runs the Rust providers on the same sources and compares.
 */
import { createHash } from "node:crypto";
import { closeSync, openSync, readdirSync, readFileSync, writeSync } from "node:fs";
import { join } from "node:path";

const repo = process.env.XPL_REPO ?? process.cwd();
const src = (path: string) => import(join(repo, "packages/indexer/src", path));
const files = await src("files.ts");
const providers = await src("providers.ts");
const symbols = await src("symbols.ts");
await src("tags/rust.ts");
await src("tags/ruby.ts");
await src("tags/php.ts");

const [directory, outFile, ...only] = process.argv.slice(2) as [string, string, ...string[]];
// written a project at a time: the whole text can be longer than a JavaScript string
const out = openSync(outFile, "w");
let first = true;
let count = 0;
const projects = readdirSync(directory, { withFileTypes: true })
  .filter((entry) => entry.isDirectory())
  .map((entry) => entry.name)
  .sort();
for (const project of projects) {
  const root = join(directory, project);
  const discovery = await files.discoverFiles(root, { git: undefined });
  const shas: [string, string, string][] = [];
  const sources = discovery.files.map((file: { path: string; abs: string; language: string }) => {
    const bytes = readFileSync(file.abs);
    shas.push([
      file.path,
      file.language,
      createHash("sha256").update(bytes).digest("hex").slice(0, 16),
    ]);
    return { path: file.path, language: file.language, text: bytes.toString("utf8") };
  });
  const row: Record<string, unknown> = {};
  for (const provider of providers.indexProviders()) {
    if (provider.mode !== "syntax" || (only.length > 0 && !only.includes(provider.id))) continue;
    const languages = provider.languages.filter((l: string) =>
      sources.some((s: { language: string }) => s.language === l),
    );
    if (languages.length === 0) continue;
    const warnings: string[] = [];
    const input = {
      root,
      sources,
      files: [],
      languages,
      symbols: [],
      lookup: new symbols.SymbolLookup([]),
      warn: (message: string) => warnings.push(message),
      readText: () => undefined,
    };
    try {
      row[provider.id] = { output: await provider.analyze(input), warnings };
    } catch (error) {
      row[provider.id] = {
        error: error instanceof Error ? error.message : String(error),
        warnings,
      };
    }
    count++;
  }
  writeSync(
    out,
    `${first ? "{\n" : ",\n"}${JSON.stringify(project)}:${JSON.stringify({ files: shas, providers: row })}`,
  );
  first = false;
}
writeSync(out, `${first ? "{" : ""}\n}\n`);
closeSync(out);
console.error(`${projects.length} projects, ${count} provider runs`);
