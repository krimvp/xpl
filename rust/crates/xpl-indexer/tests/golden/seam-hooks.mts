/**
 * Puts recorders where TypeScript's resolver, HTTP pass and resource pass are, for seam-dump.mts and
 * seam-experiment.mts. Import it before anything of @xpl/indexer.
 *
 * A resolve hook of Node sends every import of `resolve/heuristic.ts`, `http.ts` and `resources.ts` to
 * seam-wrap.mts, which calls the real functions and notes what they were given and what they answered. So
 * the notes are taken where `tree-sitter.ts` and `build.ts` call these functions, with their arguments.
 */
import { registerHooks } from "node:module";
import { join } from "node:path";
import { pathToFileURL } from "node:url";

const repo = process.env.XPL_REPO ?? process.cwd();
const here = import.meta.dirname;
const url = (path: string) => pathToFileURL(path).href;
const wrap = url(join(here, "seam-wrap.mts"));
const real = new Set(
  ["resolve/heuristic.ts", "http.ts", "resources.ts"].map((file) =>
    url(join(repo, "packages/indexer/src", file)),
  ),
);

registerHooks({
  resolve(specifier, context, next) {
    const result = next(specifier, context);
    if (real.has(result.url) && context.parentURL !== wrap) return { ...result, url: wrap };
    return result;
  },
});
