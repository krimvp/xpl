// Writes what the TypeScript draft engine answers (`control-blocks.ts`, `outside.ts`, `draft.ts`) on real code, for
// `tests/draft_golden.rs` to compare with. Run by `draft.sh`, from a checkout with `node_modules`:
//
//   npx tsx rust/crates/xpl-cli/tests/golden/draft.mts <out.json> <name> <root> <index.json> [<change-repo> <head>]
//
// `<root>` holds the files the index was built from; the texts are read from there, as `xpl draft` reads them.
// With a `<change-repo>` (a git checkout whose `<head>` holds the same files), the changes of its last commits up
// to `<head>` are drafted too; the test reads their base texts from that repository with `git show`.
//
// Every entry carries its arguments, so the Rust side does not rebuild the inputs.
import { execFileSync } from "node:child_process";
import { existsSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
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
const git = await import(join(repo, "packages/cli/src/git.ts"));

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

// ─── draft.ts ───────────────────────────────────────────────────────────────────────────────────

type Sym = { id: string; file: string; path: string; kind: string; range: { startLine: number; endLine: number } };
const symbols: Sym[] = model.symbols;
/** A small deterministic generator, so the same cases come out of every run. */
let seed = 20261204;
const rand = (n: number): number => {
  seed = (seed * 1103515245 + 12345) % 2 ** 31;
  return seed % Math.max(1, n);
};
// the explainers a draft starts from: none, and the one the repository commits (when there is one)
const explainers: Record<string, string | null> = { empty: null };
const guideDir = join(root, ".explainer");
if (existsSync(guideDir)) {
  const guide = readdirSync(guideDir)
    .filter((f) => f.endsWith(".explainer.json"))
    .sort()[0];
  if (guide) explainers.committed = `.explainer/${guide}`;
}
const explainerOf = (key: string) =>
  explainers[key] ? JSON.parse(readText(explainers[key]!)!) : {};
const drafted = (key: string, job: () => { patch: unknown; notes: string[]; entry?: unknown }) => {
  const explainer = explainerOf(key);
  try {
    const result = job();
    const continued = structuredClone(result.patch);
    draft.continueStepIds(continued, explainer);
    return {
      explainer: key,
      value: result,
      problems: draft.draftProblems(result, explainer, model),
      continued,
    };
  } catch (error) {
    return { explainer: key, error: message(error) };
  }
};

// changes: made up ones on every corpus (base text = head text; `gone/<file>` is a file the change deleted), and the
// last commits of the repository when there is one (the base text is `git show` in that repository)
const SYNTH = "0".repeat(40);
const showReader = changeRepo ? git.gitShowReader(changeRepo) : undefined;
const readAt = (commit: string, path: string): string | undefined =>
  commit === SYNTH ? readText(path.replace(/^gone\//, "")) : showReader?.(commit, path);
const changeTexts = new core.TextCache(readText, readAt);
const indexed = files.filter((f) => texts.lines(f) !== undefined);
const synthetic = (): unknown => {
  const picked = new Set<string>();
  const count = 1 + rand(big ? 8 : 5);
  for (let i = 0; i < count && indexed.length > 0; i++) picked.add(indexed[rand(indexed.length)]!);
  const out: unknown[] = [];
  for (const path of [...picked].sort()) {
    const length = texts.lines(path)!.length;
    const kind = rand(12);
    if (kind === 0) {
      out.push({ path, status: "added", hunks: [{ oldStart: 0, oldLines: 0, newStart: 1, newLines: length }] });
      continue;
    }
    if (kind === 1 || kind === 2) {
      out.push({
        path: `gone/${path}`,
        status: "deleted",
        hunks: [{ oldStart: 1, oldLines: length, newStart: 0, newLines: 0 }],
        ...(kind === 2 ? { excluded: "lockfile" } : {}),
      });
      continue;
    }
    const hunks: unknown[] = [];
    let line = 1;
    let shift = 0;
    for (let n = 1 + rand(3); n > 0 && line <= length; n--) {
      const start = line + rand(Math.max(1, Math.floor(length / 3)));
      if (start > length) break;
      const newLines = rand(6);
      const oldLines = rand(5);
      hunks.push({ oldStart: start - shift, oldLines, newStart: start, newLines });
      shift += newLines - oldLines;
      line = start + newLines + 1;
    }
    out.push({
      path,
      status: kind === 3 ? "renamed" : "modified",
      ...(kind === 3 ? { oldPath: `gone/${path}` } : {}),
      hunks,
    });
  }
  return { base: SYNTH, head: "1".repeat(40), files: out };
};
const changes: unknown[] = [];
for (let i = 0; i < (big ? 15 : 12); i++) changes.push(synthetic());
if (changeRepo && changeHead) {
  const head = await git.resolveCommit(changeRepo, changeHead);
  for (let k = 1; head && k <= 8; k++) {
    const base = await git.resolveCommit(changeRepo, `${head}~${k}`);
    if (!base) break;
    changes.push(await git.computeChange(changeRepo, base, head));
  }
}
const changeCases = changes.flatMap((change) =>
  Object.keys(explainers).map((key) => ({
    change,
    ...drafted(key, () =>
      draft.draftChange({ explainer: explainerOf(key), model, texts: changeTexts }, change),
    ),
  })),
);

const repoCases = Object.keys(explainers).map((key) =>
  drafted(key, () => draft.draftRepo({ explainer: explainerOf(key), model, texts })),
);

// paths: from callables outside tests, alone, in pairs, and methods a class inherits
const blocksOf = async ({ file, range }: Sym) => {
  const language = model.file(file)?.language;
  const lines = texts.lines(file);
  if (!language || !lines) return undefined;
  try {
    return await blocksMod.controlBlocksOf(pool, file, language, lines.join("\n"), {
      start: range.startLine,
      end: range.endLine,
    });
  } catch {
    return undefined;
  }
};
const starts = sample(
  symbols.filter((s) => (s.kind === "function" || s.kind === "method") && !core.isTestFile(s.file)),
  big ? 80 : 200,
);
const specs: { symbol: string; via?: string }[][] = starts.map((s) => [{ symbol: s.id }]);
for (let i = 0; i + 1 < starts.length && i < 10; i += 2) {
  specs.push([{ symbol: starts[i]!.id }, { symbol: starts[i + 1]!.id }]);
}
let inherited = 0;
for (const cls of symbols.filter((s) => s.kind === "class")) {
  for (const base of draft.methodOrder(model, cls).slice(1) as Sym[]) {
    for (const method of model.childSymbols(base.id) as Sym[]) {
      if (method.kind !== "method" || inherited >= 20) continue;
      const name = method.path.slice(method.path.lastIndexOf(".") + 1);
      const entry = draft.inheritedEntry(model, cls.file, `${cls.path}.${name}`);
      if (!entry || !entry.via) continue;
      specs.push([{ symbol: entry.symbol.id, via: entry.via.id }]);
      inherited++;
    }
  }
}
const pathCases: unknown[] = [];
for (const spec of specs) {
  const entries = [];
  for (const { symbol, via } of spec) {
    const entry = { symbol: model.symbol(symbol), ...(via ? { via: model.symbol(via) } : {}) };
    const blocks = await blocksOf(entry.symbol);
    entries.push(
      await draft.followForwards(
        { explainer: {}, model, texts },
        { ...entry, ...(blocks ? { blocks } : {}) },
        blocksOf,
      ),
    );
  }
  for (const key of Object.keys(explainers)) {
    pathCases.push({
      entries: spec,
      ...drafted(key, () => draft.draftPath({ explainer: explainerOf(key), model, texts }, entries)),
    });
  }
}

const draftCases = {
  explainers,
  notProduct: files.filter((f) => draft.notProduct(f)),
  isMainSymbol: symbols.filter((s) => draft.isMainSymbol(model, s)).map((s) => s.id),
  signature: sample(symbols, 400).map((s) => ({ id: s.id, value: draft.signature(texts, s) ?? null })),
  symbolLines: sample(symbols, 200).map((s, i) => {
    const start = s.range.startLine + (i % 3) - 1;
    const end = start + (i % 5);
    return { id: s.id, start, end, value: draft.symbolLines(texts, s, start, end, "usage") ?? null };
  }),
  aboutAnchor: draft.aboutAnchor(model, texts) ?? null,
  methodOrder: sample(
    symbols.filter((s) => s.kind === "class"),
    300,
  ).map((s) => ({ id: s.id, order: draft.methodOrder(model, s).map((c: Sym) => c.id) })),
  changeRepo: changeRepo ?? null,
  repo: repoCases,
  change: changeCases,
  path: pathCases,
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
  draft: draftCases,
});
await pool.dispose();
void isCode;
void execFileSync;
