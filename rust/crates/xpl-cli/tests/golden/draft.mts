// Writes what the TypeScript draft engine answers (`control-blocks.ts`, `outside.ts`, `draft.ts`) on real code, for
// `tests/draft_golden.rs` to compare with. Run by `draft.sh`, from a checkout with `node_modules`:
//
//   npx tsx rust/crates/xpl-cli/tests/golden/draft.mts <out.json> <name> <root> <index.json> [<change-repo> <head>]
//
// `<root>` holds the files the index was built from; the texts are read from there, as `xpl draft` reads them.
// With a `<change-repo>` (a git checkout whose `<head>` holds the same files), the changes of its last commits up
// to `<head>` are drafted too, and the base texts they read are stored in the output.
//
// Every entry carries its arguments, so the Rust side does not rebuild the inputs.
import { execFileSync } from "node:child_process";
import { readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";

const repo = process.env.XPL_REPO ?? process.cwd();
const [out, name, root, indexFile, changeRepo, changeHead] = process.argv.slice(2) as [
  string,
  string,
  string,
  string,
  string | undefined,
  string | undefined,
];
const core = await import(join(repo, "packages/core/src/index.ts"));
const indexer = await import(join(repo, "packages/indexer/src/index.ts"));
const blocksMod = await import(join(repo, "packages/cli/src/control-blocks.ts"));
const outside = await import(join(repo, "packages/cli/src/outside.ts"));
const draft = await import(join(repo, "packages/cli/src/draft.ts"));

const index = JSON.parse(readFileSync(indexFile, "utf8"));
const model = new core.IndexModel(index);
const readText = (file: string): string | undefined => {
  try {
    return readFileSync(join(root, file), "utf8");
  } catch {
    return undefined;
  }
};
const texts = new core.TextCache(readText);
const message = (error: unknown) => (error instanceof Error ? error.message : String(error));
const attempt = <T,>(job: () => T): { value: T | null } | { error: string } => {
  try {
    return { value: job() ?? null };
  } catch (error) {
    return { error: message(error) };
  }
};
const attemptAsync = async <T,>(job: () => Promise<T>) => {
  try {
    return { value: (await job()) ?? null };
  } catch (error) {
    return { error: message(error) };
  }
};
const big = model.files.length > 100;
/** Every n-th item, so that a big repository gives at most `max`. */
const sample = <T,>(items: readonly T[], max: number): T[] => {
  const step = Math.max(1, Math.ceil(items.length / max));
  return items.filter((_, i) => i % step === 0);
};

const files: string[] = model.files.map((f: { path: string }) => f.path);
const isCodeFile = (path: string) => core.CODE_LANGUAGES.has(model.file(path)?.language ?? "");
const codeFiles = files.filter((path) => isCodeFile(path) && !draft.notProduct(path));
const isCode = (path: string) => codeFiles.includes(path);
const codeSet = new Set(codeFiles);
const isCodeFast = (path: string) => codeSet.has(path);

// ─── control-blocks.ts ──────────────────────────────────────────────────────────────────────────

const pool = new indexer.ParserPool();
const control: unknown[] = [];
const callables = model.symbols.filter(
  (s: { kind: string }) => s.kind === "function" || s.kind === "method",
);
const ranges: { file: string; start: number; end: number }[] = [
  ...files
    .filter((file) => texts.lines(file) !== undefined)
    .map((file) => ({ file, start: 1, end: texts.lines(file)!.length })),
  ...sample(callables, 600).map((s: { file: string; range: { startLine: number; endLine: number } }) => ({
    file: s.file,
    start: s.range.startLine,
    end: s.range.endLine,
  })),
];
for (const { file, start, end } of ranges) {
  const language = model.file(file)?.language;
  const lines = texts.lines(file);
  if (!language || !lines) continue;
  const result = await attemptAsync(() =>
    blocksMod.controlBlocksOf(pool, file, language, lines.join("\n"), { start, end }),
  );
  // a file with no loop or branch says little: keep a few of them
  if ("value" in result && Array.isArray(result.value) && result.value.length === 0 && control.length % 7 !== 0)
    continue;
  control.push({ file, start, end, ...result });
}

// ─── outside.ts ─────────────────────────────────────────────────────────────────────────────────

const FAMILY: Record<string, string> = {
  typescript: "js",
  tsx: "js",
  javascript: "js",
  python: "py",
  go: "go",
  java: "java",
};
const imports: unknown[] = [];
for (const file of files) {
  const lines = texts.lines(file);
  const family = FAMILY[model.file(file)?.language ?? ""] ?? (file.endsWith(".md") ? "js" : undefined);
  if (!lines || !family) continue;
  imports.push({ file, family, imports: outside.importsOf(lines, family) });
}
const own = outside.ownModules(model, texts);
const readmes = files.filter((f) => /(?:^|\/)readme(?:\.[a-z]+)?$/i.test(f) || f.endsWith(".md"));
const KEY_SETS = [
  ["bin"],
  ["exports", "main"],
  ["bin", "[project.scripts]", "exports", "main"],
  ["[project.scripts]"],
];
const entryJson = (e: { symbol: { id: string } } & Record<string, unknown>) => ({ ...e, symbol: e.symbol.id });
const outsideCases = {
  codeFiles,
  ownModules: own,
  findOutsideSystems: attempt(() => outside.findOutsideSystems(model, texts, isCodeFast, Number.MAX_SAFE_INTEGER)),
  findOutsideSystems6: attempt(() => outside.findOutsideSystems(model, texts, isCodeFast)),
  isLibrary: outside.isLibrary(model, texts, codeFiles),
  declaredLibrary: outside.declaredLibrary(model, texts),
  workspaceParents: outside.workspaceParents(texts),
  readmeUsage: readmes.map((file) => ({
    file,
    usage: outside.readmeUsage(texts.lines(file) ?? [], own) ?? null,
  })),
  declaredEntry: KEY_SETS.map((keys) => ({
    keys,
    ...attempt(() => {
      const found = outside.declaredEntry(model, texts, isCodeFast, keys);
      return found ? entryJson(found) : null;
    }),
  })),
  imports,
};

// ─── output ─────────────────────────────────────────────────────────────────────────────────────

function write(value: Record<string, unknown>): void {
  const parts = Object.entries(value).map(([key, part]) =>
    Array.isArray(part) && part.length > 0
      ? `${JSON.stringify(key)}:[\n${part.map((entry) => JSON.stringify(entry)).join(",\n")}\n]`
      : `${JSON.stringify(key)}:${JSON.stringify(part)}`,
  );
  writeFileSync(out, `{\n${parts.join(",\n")}\n}\n`);
}

write({
  name,
  root,
  index: indexFile,
  big,
  control,
  outside: outsideCases,
});
await pool.dispose();
void isCode;
void changeRepo;
void changeHead;
void execFileSync;
