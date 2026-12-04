/**
 * Records what the SCIP modules of the TypeScript indexer are given and what they answer, so that
 * `tests/scip_replay.rs` can give the Rust port the same input and compare.
 *
 * Two users:
 *   - `vitest.config.mts` wraps `mapScip` and the provider factories while the real vitest files run;
 *   - `extra.mts` calls the same wrappers on real tool output and on cases of its own.
 *
 * A record goes to `$XPL_SCIP_RECORD/<test file>.json` (rewritten after every record). A function of the
 * input (`classify`, `readText`, a command runner) is recorded as the calls it got and what it answered.
 */
import {
  existsSync,
  lstatSync,
  mkdirSync,
  readFileSync,
  readdirSync,
  readlinkSync,
  writeFileSync,
} from "node:fs";
import { basename, dirname, join } from "node:path";

export interface TestState {
  currentTestName?: string;
  testPath?: string;
}

const records = new Map<string, any[]>();

function push(state: TestState, record: any): void {
  const out = process.env.XPL_SCIP_RECORD;
  if (!out) return;
  const file = basename(state.testPath ?? "extra").replace(/\.test\.ts$/, "");
  const list = records.get(file) ?? [];
  if (!list.includes(record)) list.push(record);
  records.set(file, list);
  mkdirSync(out, { recursive: true });
  writeFileSync(join(out, `${file}.json`), JSON.stringify(list));
}

const clone = (value: unknown) => (value === undefined ? undefined : JSON.parse(JSON.stringify(value)));
const message = (error: unknown) => (error instanceof Error ? error.message : String(error));

/** Every string of `value` with `from` replaced by `to`. */
function renamed(value: any, names: [from: string, to: string][]): any {
  if (typeof value === "string") {
    let text = value;
    for (const [from, to] of names) text = text.split(from).join(to);
    return text;
  }
  if (Array.isArray(value)) return value.map((v) => renamed(v, names));
  if (value && typeof value === "object")
    return Object.fromEntries(Object.entries(value).map(([k, v]) => [renamed(k, names), renamed(v, names)]));
  return value;
}

/** The functions of a provider input, wrapped so that their calls land in `record`. */
function wrapInput(input: any, record: any): any {
  record.classify = [];
  record.readText = [];
  record.warnings = [];
  return {
    ...input,
    classify:
      input.classify &&
      (async (file: string, candidates: unknown) => {
        try {
          const results = await input.classify(file, candidates);
          record.classify.push([file, clone(candidates), clone(results) ?? null]);
          return results;
        } catch (error) {
          record.classify.push([file, clone(candidates), { error: message(error) }]);
          throw error;
        }
      }),
    readText: (path: string) => {
      const text = input.readText(path);
      record.readText.push([path, text ?? null]);
      return text;
    },
    warn: (text: string) => {
      record.warnings.push(text);
      input.warn(text);
    },
  };
}

const entriesOf = (lookup: any) => [...lookup.byIdMap.values()];

/** `mapScip(input)`. */
export async function recordMap(original: (input: any) => Promise<any>, input: any, state: TestState) {
  const record: any = {
    kind: "map",
    test: state.currentTestName ?? "",
    input: clone({
      root: input.root,
      languages: input.languages,
      files: input.files,
      entries: entriesOf(input.lookup),
    }),
    hasClassify: Boolean(input.classify),
    scip: clone(input.sources),
  };
  try {
    const result = await original(wrapInput(input, record));
    record.result = clone(result);
    return result;
  } catch (error) {
    record.error = message(error);
    throw error;
  } finally {
    push(state, record);
  }
}

/** Bytes as `{ text }` when they are UTF-8 text, else as `{ base64 }`. */
function content(bytes: Buffer): { text: string } | { base64: string } {
  const text = bytes.toString("utf8");
  return Buffer.from(text, "utf8").equals(bytes) ? { text } : { base64: bytes.toString("base64") };
}

/** The files below `dir`: `{ path, text }`, `{ path, base64 }`, or `{ path, link }` for a symbolic link. */
function tree(dir: string, prefix = ""): unknown[] {
  const rows: unknown[] = [];
  for (const name of readdirSync(dir).sort()) {
    // what xpl and git keep for themselves at the top of a root is no input of a tool
    if (prefix === "" && (name === ".explainer" || name === ".git")) continue;
    const path = join(dir, name);
    const stat = lstatSync(path);
    if (stat.isSymbolicLink()) rows.push({ path: prefix + name, link: readlinkSync(path) });
    else if (stat.isDirectory()) rows.push(...tree(path, `${prefix}${name}/`));
    else if (stat.isFile()) rows.push({ path: prefix + name, ...content(readFileSync(path)) });
  }
  return rows;
}

/**
 * A provider factory (`scipArtifactProvider`, `scipTypescriptProvider`, ...). The record holds the options,
 * every `analyze` call (input, the files below the root, output or error) and every command the provider ran:
 * arguments, working directory, what the environment adds to the base one, the files the provider wrote for
 * the tool, and the index the tool wrote back. The root is written `$ROOT`, its name `$NAME`, a temp directory
 * `$TMP`.
 */
export function recordProvider(
  kind: string,
  original: (options: any) => any,
  options: any,
  state: TestState,
) {
  const test = state.currentTestName ?? "";
  const record: any = { kind, test, calls: [], runs: [] };
  const names: [string, string][] = [];
  const save = () => push(state, record);
  let wrapped = options;
  if (kind === "artifact") {
    record.options = {
      artifact: Buffer.from(options.artifact).toString("base64"),
      manifest: clone(options.manifest),
      languages: options.languages,
    };
  } else {
    record.options = {
      timeoutMs: options?.timeoutMs,
      env: options?.env,
      tempRoot: options?.tempRoot !== undefined,
      run: Boolean(options?.run),
    };
    if (options?.run) {
      const base = options.env ?? process.env;
      wrapped = {
        ...options,
        run: async (command: string, args: string[], runOptions: any) => {
          const output = args[args.indexOf("--output") + 1];
          const temp = args.includes("--output") && output ? dirname(output) : undefined;
          if (temp && !names.some(([from]) => from === temp)) names.unshift([temp, "$TMP"]);
          const env: Record<string, string | null> = {};
          for (const [name, value] of Object.entries(runOptions.env ?? {}))
            if (base[name] !== value) env[name] = value as string;
          for (const name of Object.keys(base)) if (!(name in (runOptions.env ?? {}))) env[name] = null;
          const run: any = {
            command,
            args: [...args],
            cwd: runOptions.cwd,
            env,
            timeoutMs: runOptions.timeoutMs,
            // what the provider wrote for the tool; of a file that is not text, only that it is there
            given: (temp ? tree(temp) : []).map((row: any) => ("base64" in row ? { ...row, base64: "" } : row)),
          };
          record.runs.push(run);
          try {
            const result = await options.run(command, args, runOptions);
            run.result = clone(result);
            return result;
          } catch (error) {
            run.error = message(error);
            throw error;
          } finally {
            // what the tool left: the index, when it wrote one
            run.output =
              output && existsSync(output) ? readFileSync(output).toString("base64") : null;
            const done = renamed(run, names);
            for (const key of Object.keys(run)) run[key] = done[key];
            save();
          }
        },
      };
    }
  }
  let provider: any;
  try {
    provider = original(wrapped);
  } catch (error) {
    record.error = message(error);
    save();
    throw error;
  }
  // a provider that is made and never asked anything leaves no record
  record.id = provider.id;
  return {
    ...provider,
    readConfiguration: provider.readConfiguration?.bind(provider),
    async analyze(input: any) {
      // the artifact provider compares the root with the one its artifact names, and reads no file
      // the name of the root is a project name (scip-python): `$NAME`
      if (kind !== "artifact") names.push([input.root, "$ROOT"], [basename(input.root), "$NAME"]);
      const call: any = {
        input: clone({
          root: kind === "artifact" ? input.root : "$ROOT",
          languages: input.languages,
          files: input.files,
          sources: input.sources,
          symbols: input.symbols,
          entries: entriesOf(input.lookup),
        }),
        hasClassify: Boolean(input.classify),
        tree: kind === "artifact" ? [] : tree(input.root),
      };
      record.calls.push(call);
      try {
        const output = await provider.analyze(wrapInput(input, call));
        call.output = renamed(clone(output), names);
        return output;
      } catch (error) {
        call.error = renamed(message(error), names);
        throw error;
      } finally {
        call.warnings = renamed(call.warnings, names);
        save();
      }
    },
  };
}
