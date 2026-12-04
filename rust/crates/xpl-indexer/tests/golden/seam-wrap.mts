/**
 * Stands where `resolve/heuristic.ts`, `http.ts` and `resources.ts` stand while a dump runs (seam-hooks.mts):
 * the same five functions, which also note their arguments and their answers in the recording that is open.
 *
 * A recording, as JSON:
 *
 *   tables     values that several notes share (the entries, the facts), each written once; a note holds
 *              the position
 *   resolver   one per `resolveHeuristic` call:
 *                packs        id -> { packageScope, importsReexport, has: [optional methods the pack has] }
 *                files        (table) ResolverFile[] with `pack` as the pack id and without `data`
 *                entries      (table) SymbolEntry[]; the lookup is `new SymbolLookup(entries)`
 *                resolveFiles the paths, when given
 *                answers      pack id -> what the pack answered: resolveModule["<from>\0<spec>"],
 *                             packageName[file], offByDefault[file], submoduleSpec["<module>\0<name>"].
 *                             Holds every question the resolver asked, and every module a file names
 *                refs         (table) the answer, in order
 *                nameMatches  what `onNameMatch` was told, in order (`target` is the symbol id)
 *                error        the message, when it threw (then there are no refs)
 *   files      one per file the collectors were called on: path, language, `source` (for the languages the
 *              collectors read), `http` (HttpSites or null) and `resources` (ResourceSite[])
 *   requests   one per `resolveRequests` call: sites, entries and refs (tables; null when no site has a
 *              request, where the function returns before it reads them), out
 *   resources  one per `resolveResources` call: sites, files (table), entries (table), out
 */
import { join } from "node:path";

const repo = process.env.XPL_REPO ?? process.cwd();
const src = (path: string) => import(join(repo, "packages/indexer/src", path));
const heuristic = await src("resolve/heuristic.ts");
const http = await src("http.ts");
const resources = await src("resources.ts");

interface Recording {
  tables: string[];
  positions: Map<string, number>;
  resolver: unknown[];
  files: Map<string, Record<string, unknown>>;
  requests: unknown[];
  resources: unknown[];
}
const state: { recording?: Recording; askWith?: unknown } = ((globalThis as any).__xplSeam ??= {});

/**
 * The repository view `resolveHeuristic` asks every module of a file with (below), in place of the one it
 * was given. seam-experiment.mts sets it: the view the experiment hands to the resolver notes what is read
 * through it, and the questions of a recorder must not add to that.
 */
export function askEveryModuleWith(view: unknown): void {
  state.askWith = view;
}

export function startRecording(): void {
  state.recording = {
    tables: [],
    positions: new Map(),
    resolver: [],
    files: new Map(),
    requests: [],
    resources: [],
  };
}

/** The recording as one line of JSON; `extra` is added to it. */
export function finishRecording(extra: Record<string, unknown> = {}): string {
  const rec = state.recording!;
  state.recording = undefined;
  const rest = JSON.stringify({
    resolver: rec.resolver,
    files: [...rec.files.values()],
    requests: rec.requests,
    resources: rec.resources,
    ...extra,
  });
  return `{"tables":[${rec.tables.join(",")}],${rest.slice(1)}`;
}

const clone = <T>(value: T): T => JSON.parse(JSON.stringify(value));

function table(rec: Recording, value: unknown): number {
  const text = JSON.stringify(value);
  let at = rec.positions.get(text);
  if (at === undefined) {
    at = rec.tables.length;
    rec.tables.push(text);
    rec.positions.set(text, at);
  }
  return at;
}

const OPTIONAL = ["packageName", "offByDefault", "submoduleSpec"] as const;
const COLLECTED = new Set(["typescript", "tsx", "javascript", "python", "go"]);

export function resolveHeuristic(input: any): unknown {
  const rec = state.recording;
  if (!rec) return heuristic.resolveHeuristic(input);
  const answers: Record<string, Record<string, Record<string, unknown>>> = {};
  const packs: Record<string, unknown> = {};
  const proxies = new Map<object, object>();
  const recorded = (pack: any) => {
    let proxy = proxies.get(pack);
    if (proxy) return proxy;
    const mine = (answers[pack.id] = {
      resolveModule: {},
      packageName: {},
      offByDefault: {},
      submoduleSpec: {},
    });
    packs[pack.id] = {
      packageScope: pack.packageScope,
      importsReexport: pack.importsReexport === true,
      has: OPTIONAL.filter((name) => typeof pack[name] === "function"),
    };
    proxy = new Proxy(pack, {
      get(target, key) {
        const value = Reflect.get(target, key);
        if (typeof value !== "function") return value;
        const call = (...args: unknown[]) => value.apply(target, args);
        if (key === "resolveModule")
          return (spec: string, from: string, view: unknown) =>
            (mine.resolveModule![`${from}\0${spec}`] = call(spec, from, view));
        if (key === "packageName")
          return (file: string, view: unknown) => (mine.packageName![file] = call(file, view));
        if (key === "offByDefault")
          return (file: string, view: unknown) => (mine.offByDefault![file] = call(file, view));
        if (key === "submoduleSpec")
          return (module: string, name: string) => {
            const spec = call(module, name);
            mine.submoduleSpec![`${module}\0${name}`] = spec ?? null;
            return spec;
          };
        return call;
      },
    });
    proxies.set(pack, proxy);
    return proxy;
  };
  const files = input.files.map((f: any) => ({ ...f, pack: recorded(f.pack) }));
  const nameMatches: unknown[] = [];
  const note: Record<string, unknown> = {
    packs,
    files: table(
      rec,
      input.files.map((f: any) => ({
        path: f.path,
        language: f.language,
        pack: f.pack.id,
        sites: f.sites,
        imports: f.imports,
        typeFacts: f.typeFacts,
        exports: f.exports,
      })),
    ),
    entries: table(rec, input.entries),
    ...(input.resolveFiles ? { resolveFiles: [...input.resolveFiles] } : {}),
    answers,
  };
  rec.resolver.push(note);
  let refs;
  try {
    refs = heuristic.resolveHeuristic({
      ...input,
      files,
      onNameMatch: (event: any) => {
        nameMatches.push({ ...event, target: event.target.id });
        input.onNameMatch?.(event);
      },
    });
  } catch (error) {
    note.error = (error as Error).message;
    throw error;
  }
  note.refs = table(rec, refs);
  note.nameMatches = nameMatches;
  // Every module a file names, also where the resolver had no reason to ask: the port may ask in another
  // order (it resolves all the imports of a file once, to rank a name match).
  for (const file of files) {
    const ask = (spec: string) =>
      file.pack.resolveModule(spec, file.path, state.askWith ?? input.repo);
    for (const binding of file.imports) {
      ask(binding.module);
      if (binding.importedName === undefined) continue;
      const spec = file.pack.submoduleSpec?.(binding.module, binding.importedName);
      if (spec !== undefined) ask(spec);
    }
    for (const fact of file.exports) if (fact.module !== undefined) ask(fact.module);
    for (const site of file.sites) if (site.kind === "import") ask(site.name);
  }
  return refs;
}

function fileNote(rec: Recording, ctx: any): Record<string, unknown> {
  let note = rec.files.get(ctx.file);
  if (!note) {
    note = { path: ctx.file, language: ctx.language };
    if (COLLECTED.has(ctx.language)) note.source = ctx.source;
    rec.files.set(ctx.file, note);
  }
  return note;
}

export function collectHttpSites(ctx: any): unknown {
  const out = http.collectHttpSites(ctx);
  const rec = state.recording;
  if (rec) fileNote(rec, ctx).http = clone(out ?? null);
  return out;
}

export function collectResourceSites(ctx: any): unknown {
  const out = resources.collectResourceSites(ctx);
  const rec = state.recording;
  if (rec) fileNote(rec, ctx).resources = clone(out);
  return out;
}

export function resolveRequests(sites: any[], entries: unknown, refs: unknown): unknown {
  const rec = state.recording;
  if (!rec) return http.resolveRequests(sites, entries, refs);
  const reads = sites.some((s) => s.requests.length > 0);
  const note: Record<string, unknown> = {
    sites: clone(sites),
    entries: reads ? table(rec, entries) : null,
    refs: reads ? table(rec, refs) : null,
  };
  rec.requests.push(note);
  try {
    const out = http.resolveRequests(sites, entries, refs);
    note.out = clone(out);
    return out;
  } catch (error) {
    note.error = (error as Error).message;
    throw error;
  }
}

export function resolveResources(sites: unknown, files: unknown, symbols: unknown): unknown {
  const out = resources.resolveResources(sites, files, symbols);
  const rec = state.recording;
  if (rec)
    rec.resources.push({
      sites: clone(sites),
      files: table(rec, files),
      entries: table(rec, symbols),
      out: clone(out),
    });
  return out;
}
