// Prints what the TypeScript `draftLiveStructure` (`live-draft.ts`) makes of a guide, for `tests/differential_draft.rs`
// to compare with: two cycles, the second on the guide the first made, as `xpl live` runs them. From a checkout with
// `node_modules` (`XPL_REPO`, default the working directory):
//
//   npx tsx rust/crates/xpl-cli/tests/golden/live-draft.mts <root> <guide name>
//
// The index is the one the guide names; the texts are read from `<root>`; the commits of moved files are resolved
// as `xpl live` resolves them.
import { readFileSync } from "node:fs";
import { join } from "node:path";

const repo = process.env.XPL_REPO ?? process.cwd();
const [root, name] = process.argv.slice(2) as [string, string];
const core = await import(join(repo, "packages/core/src/index.ts"));
const live = await import(join(repo, "packages/cli/src/live-draft.ts"));
const git = await import(join(repo, "packages/cli/src/git.ts"));

const explainer = JSON.parse(readFileSync(join(root, ".explainer", `${name}.explainer.json`), "utf8"));
const model = new core.IndexModel(JSON.parse(readFileSync(join(root, explainer.index.path), "utf8")));
const texts = new core.TextCache((file: string): string | undefined => {
  try {
    return readFileSync(join(root, file), "utf8");
  } catch {
    return undefined;
  }
});
const commits = new Map<string, string>();
for (const node of explainer.nodes) {
  const commit = node.provenance?.commit;
  if (!commit || commits.has(commit) || !/^[0-9a-f]{7,39}$/.test(commit)) continue;
  if (!node.id.startsWith("file:") || model.hasFile(node.id.slice(5))) continue;
  const full = await git.resolveCommit(root, commit);
  if (full) commits.set(commit, full);
}
const cycle = (guide: unknown) => {
  try {
    const { explainer, issues } = live.draftLiveStructure({ explainer: guide, model, texts, commits });
    return { explainer, issues };
  } catch (error) {
    return { error: error instanceof Error ? error.message : String(error) };
  }
};
const first = cycle(explainer);
const second = "explainer" in first ? cycle(first.explainer) : null;
process.stdout.write(JSON.stringify({ first, second }));
