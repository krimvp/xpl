/**
 * What a test file of packages/indexer/test gets for `./helpers.js` under seam-cases.mts (seam-hooks.mts): the
 * real helpers, with an `indexFiles` that keeps a recording of the seam (seam-wrap.mts) for each call.
 *
 * A case is the recording plus `indexRefs` and `indexResources`: `refs` and `resources` of the index
 * TypeScript built. Its key is the first 16 hex characters of the SHA-256 of `<path>\0<text>\0` for every
 * file, in the order the test gives them: `common::seam_case` in tests/common/mod.rs computes the same from
 * the files a ported test names.
 */
import { createHash } from "node:crypto";
import { join } from "node:path";
import { finishRecording, startRecording } from "./seam-wrap.mts";

const repo = process.env.XPL_REPO ?? process.cwd();
const real = await import(join(repo, "packages/indexer/test/helpers.ts"));
export const {
  makeDir,
  writeFiles,
  git,
  makeRepo,
  extract,
  refTriples,
  hasRef,
  symbolLines,
  symbol,
  describeFixtureInvariants,
  providerFacts,
} = real;

export const cases: Map<string, string> = ((globalThis as any).__xplSeamCases ??= new Map());

export async function indexFiles(files: Record<string, string>, options: object = {}) {
  if (Object.keys(options).length > 0) return real.indexFiles(files, options);
  const hash = createHash("sha256");
  for (const [path, text] of Object.entries(files)) hash.update(`${path}\0${text}\0`);
  const key = hash.digest("hex").slice(0, 16);
  startRecording();
  const result = await real.indexFiles(files, options);
  const line = finishRecording({
    indexRefs: result.index.refs,
    indexResources: result.index.resources ?? null,
  });
  if (!cases.has(key)) cases.set(key, line);
  return result;
}
