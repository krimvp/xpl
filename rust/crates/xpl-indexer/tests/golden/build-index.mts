/**
 * Writes what TypeScript's `buildIndex` gives for whole directories, for `tests/build_golden.rs`.
 *
 *   npx tsx build-index.mts <out directory> <name>=<directory>...
 *
 * Per directory: `<name>.index.json`, the index as `writeIndex` writes it (`JSON.stringify(index)` and a newline),
 * built with `precise: "off"` and without the extraction cache; and `<name>.meta.json`: the root, the warnings, the
 * exclusions, and the extraction reports of a cold and a warm build with the cache (their indexes must equal the
 * first; this script fails otherwise). The cache is removed again afterwards.
 *
 * Run by `regenerate.sh --build`, from a checkout with `node_modules` (XPL_REPO).
 */
import { rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";

const repo = process.env.XPL_REPO ?? process.cwd();
const [outDir, ...corpora] = process.argv.slice(2) as [string, ...string[]];
const { buildIndex } = await import(join(repo, "packages/indexer/src/index.ts"));

const report = (extraction: Record<string, unknown>) => {
  const { wallMs: _, ...rest } = extraction;
  return rest;
};

for (const corpus of corpora) {
  const at = corpus.indexOf("=");
  const name = corpus.slice(0, at);
  const root = corpus.slice(at + 1);
  const started = performance.now();
  const plain = await buildIndex({ root, precise: "off", cache: false });
  const text = `${JSON.stringify(plain.index)}\n`;
  const runs = [];
  rmSync(join(root, ".explainer", "cache"), { recursive: true, force: true });
  for (const run of ["cold", "warm"]) {
    const cached = await buildIndex({ root, precise: "off" });
    if (`${JSON.stringify(cached.index)}\n` !== text)
      throw new Error(`${name}: the ${run} build with the cache differs from the build without it`);
    runs.push(report(cached.extraction));
  }
  rmSync(join(root, ".explainer", "cache"), { recursive: true, force: true });
  writeFileSync(join(outDir, `${name}.index.json`), text);
  const meta = {
    root: plain.index.root,
    warnings: plain.warnings,
    exclusions: plain.exclusions,
    extraction: report(plain.extraction),
    cache: runs,
  };
  writeFileSync(join(outDir, `${name}.meta.json`), `${JSON.stringify(meta, null, 2)}\n`);
  console.log(
    `${name}: ${plain.index.files.length} files, ${plain.index.symbols.length} symbols, ${plain.index.refs.length} refs (${Math.round(performance.now() - started)} ms)`,
  );
}
