/**
 * Runs the SCIP test files of the TypeScript indexer with `mapScip` and the provider factories wrapped by
 * `record.ts`, so every call the tests make is recorded for `tests/scip_replay.rs`. Used by
 * `regenerate.sh` of this directory from a checkout with `node_modules` (XPL_REPO).
 */
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const repo = process.env.XPL_REPO ?? process.cwd();
const recorder = JSON.stringify(join(here, "record.ts"));

/** `export function name(` becomes `function name__original(`, and `name` a wrapper that records. */
function wrap(code: string, name: string, wrapper: string): string {
  const declaration = new RegExp(`export (async )?function ${name}\\(`);
  if (!declaration.test(code)) throw new Error(`no export function ${name}`);
  return (
    code.replace(declaration, (_, isAsync) => `${isAsync ?? ""}function ${name}__original(`) +
    `\nexport function ${name}(...args) { return ${wrapper}; }\n`
  );
}

const providers = {
  "scip/artifact.ts": [["scipArtifactProvider", "artifact"]],
  "scip/resolvers.ts": [
    ["scipTypescriptProvider", "scip-typescript"],
    ["scipPythonProvider", "scip-python"],
    ["scipGoProvider", "scip-go"],
  ],
};

// A plain object: this file is outside the checkout that has `vitest`, so it cannot import `defineConfig`.
export default {
  root: repo,
  plugins: [
    {
      name: "scip-record",
      enforce: "pre",
      transform(code, id) {
        const file = id.split("?")[0]!;
        const header = `import * as __record from ${recorder};\nimport { expect as __expect } from "vitest";\n`;
        if (file.endsWith("packages/indexer/src/scip/map.ts"))
          return (
            header +
            wrap(code, "mapScip", "__record.recordMap(mapScip__original, args[0], __expect.getState())")
          );
        for (const [path, names] of Object.entries(providers)) {
          if (!file.endsWith(`packages/indexer/src/${path}`)) continue;
          let wrapped = code;
          for (const [name, kind] of names)
            wrapped = wrap(
              wrapped,
              name,
              `__record.recordProvider(${JSON.stringify(kind)}, ${name}__original, args[0], __expect.getState())`,
            );
          return header + wrapped;
        }
        return undefined;
      },
    },
  ],
  test: {
    include: [
      "packages/indexer/test/scip-map.test.ts",
      "packages/indexer/test/scip-artifact.test.ts",
      "packages/indexer/test/java-scip.test.ts",
      "packages/indexer/test/scip-run.test.ts",
    ],
    environment: "node",
    testTimeout: 90_000,
    hookTimeout: 90_000,
  },
};
