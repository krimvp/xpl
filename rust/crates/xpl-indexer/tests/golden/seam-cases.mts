/**
 * Runs the unit tests of TypeScript's resolver, HTTP pass and resource pass and writes, for every `indexFiles`
 * call they make, what those passes were given and what they answered (seam-helpers.mts says what a case
 * holds). The ported tests in tests/ read their inputs from it: the language packs that make the facts of a
 * snippet are TypeScript's.
 *
 *   npx tsx seam-cases.mts <out.json>
 *
 * Run through `regenerate.sh --seam`. The file is `{ "<key>": <case>, ... }`, a line per case.
 */
import "./seam-hooks.mts";
import { writeFileSync } from "node:fs";
import { join } from "node:path";

const repo = process.env.XPL_REPO ?? process.cwd();
const TESTS = ["heuristic", "resolver-bindings", "http-routes", "resources"];

const [outFile] = process.argv.slice(2) as [string];
const state = ((globalThis as any).__xplSeamTests ??= { tests: [], after: [], path: [] });
for (const name of TESTS) await import(join(repo, "packages/indexer/test", `${name}.test.ts`));
for (const test of state.tests) await test.run();
for (const after of state.after) await after();
const cases: Map<string, string> = (globalThis as any).__xplSeamCases;
writeFileSync(
  outFile,
  `{\n${[...cases].map(([key, line]) => `${JSON.stringify(key)}:${line}`).join(",\n")}\n}\n`,
);
console.error(`${state.tests.length} tests, ${cases.size} cases`);
