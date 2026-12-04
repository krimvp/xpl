/**
 * Runs a real SCIP tool on a copy of the tracked files of any repository, through the TypeScript provider, and
 * writes the record to `<out>/<name>.json`. For repositories whose record stays out of git (a private project);
 * `tests/scip_replay.rs` replays it with `XPL_SCIP_RECORDS=<out>/<name>.json`.
 *
 *   npx tsx repo.mts <repository> <out> [scip-typescript|scip-python|scip-go]
 *
 * Run from a checkout with `node_modules` (XPL_REPO). Needs the tool's `npx` or `go` and the network.
 */
import { execFileSync } from "node:child_process";
import { cpSync, mkdirSync, mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

const repo = process.env.XPL_REPO ?? process.cwd();
const [source, out, kind = "scip-typescript"] = process.argv.slice(2) as [string, string, string?];
const src = (file: string) => import(path.join(repo, "packages/indexer/src", file));
const resolvers = await src("scip/resolvers.ts");
const run = await src("scip/run.ts");
const indexer = await src("index.ts");
const record = await import(path.join(path.dirname(fileURLToPath(import.meta.url)), "record.ts"));

const factories: Record<string, (options: any) => any> = {
  "scip-typescript": resolvers.scipTypescriptProvider,
  "scip-python": resolvers.scipPythonProvider,
  "scip-go": resolvers.scipGoProvider,
};
const factory = factories[kind];
if (!factory) throw new Error(`unknown tool ${kind}`);
const name = path.basename(path.resolve(source));
process.env.XPL_SCIP_RECORD = out;

const work = mkdtempSync(path.join(tmpdir(), "xpl-scip-real-"));
// a root with a name no file mentions: the record writes that name `$NAME`
const root = mkdtempSync(path.join(work, "repo-"));
const tracked = execFileSync("git", ["ls-files"], { cwd: source, encoding: "utf8" }).split("\n").filter(Boolean);
for (const file of tracked) {
  mkdirSync(path.dirname(path.join(root, file)), { recursive: true });
  cpSync(path.join(source, file), path.join(root, file), { recursive: true, verbatimSymlinks: true });
}
try {
  const provider = record.recordProvider(
    kind,
    factory,
    { run: run.runCommand, tempRoot: work },
    { testPath: name, currentTestName: name },
  );
  const built = await indexer.buildIndex({ root, precise: "require", providers: [provider] });
  console.error(`${name}: ${built.index.refs.length} references, warnings: ${JSON.stringify(built.warnings)}`);
} finally {
  rmSync(work, { recursive: true, force: true });
}
