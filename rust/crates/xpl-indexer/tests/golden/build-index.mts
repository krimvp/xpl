/**
 * Writes what TypeScript's `buildIndex` gives for whole directories, for `tests/build_golden.rs`.
 *
 *   npx tsx build-index.mts <out directory> [--scip <real.json>] <name>=<directory>...
 *
 * Per directory: `<name>.index.json`, the index as `writeIndex` writes it (`JSON.stringify(index)` and a newline),
 * built with `precise: "off"` and without the extraction cache; and `<name>.meta.json`: the root, the warnings, the
 * exclusions, and the extraction reports of a cold and a warm build with the cache (their indexes must equal the
 * first; this script fails otherwise). The cache is removed again afterwards.
 *
 * With `--scip`, the directories after it are built with `precise: "auto"` and the SCIP providers, whose runner
 * plays back what the real tool did for the fixture of that name (`tests/golden/scip/real.json`, test
 * `<name>` without its `-scip` suffix): it writes the recorded `.scip` file where the tool was told to write
 * and returns the recorded result.
 *
 * Run by `regenerate.sh --build`, from a checkout with `node_modules` (XPL_REPO).
 */
import { readFileSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";

const repo = process.env.XPL_REPO ?? process.cwd();
const [outDir, ...rest] = process.argv.slice(2) as [string, ...string[]];
const { buildIndex, createScipProviders } = await import(
  join(repo, "packages/indexer/src/index.ts")
);

const report = (extraction: Record<string, unknown>) => {
  const { wallMs: _, ...others } = extraction;
  return others;
};

type Run = { args: string[]; result: unknown; output: string | null };
let recorded: { test: string; runs: Run[] }[] | undefined;

/** The SCIP providers, replaying the runs recorded for the fixture `test`. */
function replayed(test: string) {
  const runs = recorded!.find((r) => r.test === test)?.runs;
  if (!runs) throw new Error(`no recorded SCIP runs for ${test}`);
  let next = 0;
  return createScipProviders({
    run: async (_command: string, args: readonly string[]) => {
      const run = runs[next++];
      if (!run) throw new Error(`${test}: more tool runs than were recorded`);
      const at = args.indexOf("--output");
      if (at >= 0 && run.output !== null)
        writeFileSync(args[at + 1]!, Buffer.from(run.output, "base64"));
      return run.result;
    },
  });
}

for (let i = 0; i < rest.length; i++) {
  const corpus = rest[i]!;
  if (corpus === "--scip") {
    recorded = JSON.parse(readFileSync(rest[++i]!, "utf8"));
    continue;
  }
  const at = corpus.indexOf("=");
  const name = corpus.slice(0, at);
  const root = corpus.slice(at + 1);
  const options = () =>
    recorded
      ? { precise: "auto", providers: replayed(name.replace(/-scip$/, "")) }
      : { precise: "off" };
  const started = performance.now();
  const plain = await buildIndex({ root, cache: false, ...options() });
  const text = `${JSON.stringify(plain.index)}\n`;
  const runs = [];
  rmSync(join(root, ".explainer", "cache"), { recursive: true, force: true });
  for (const run of ["cold", "warm"]) {
    const cached = await buildIndex({ root, ...options() });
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
