/**
 * The specs drive the real xpl CLI (the Rust binary, see scripts/xpl-bin.ts) as a process: `xpl` runs one
 * command, `serve` starts `xpl view`, `xpl live` or `xpl service start` and waits for its address, and
 * `stubClaude` puts a stand-in for Claude Code (e2e/bin/claude) on the PATH of a service with `--backend claude`.
 */
import { spawn } from "node:child_process";
import { existsSync, mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { delimiter, join } from "node:path";
import { fileURLToPath } from "node:url";
import { xplBin } from "../scripts/xpl-bin.js";

/** The page every server here serves: the viewer this run built. */
const VIEWER_HTML = fileURLToPath(new URL("../dist/index.html", import.meta.url));
/** The TS fixture's explainer: views, overlays, a concept and a tour. */
export const EXAMPLE_PATCH = fileURLToPath(
  new URL("./data/ts-example.patch.json", import.meta.url),
);

export interface Run {
  code: number;
  out: string;
  err: string;
}

/** Runs `xpl <args>` in `cwd`; `stdin` is sent as JSON (for `apply <name> -`). */
export function xpl(
  cwd: string,
  args: string[],
  opts: { stdin?: unknown; env?: NodeJS.ProcessEnv } = {},
): Promise<Run> {
  return new Promise((resolve, reject) => {
    const child = spawn(xplBin(), args, {
      cwd,
      env: { ...process.env, XPL_VIEWER_HTML: VIEWER_HTML, ...opts.env },
    });
    let out = "";
    let err = "";
    child.stdout.on("data", (chunk: Buffer) => (out += chunk));
    child.stderr.on("data", (chunk: Buffer) => (err += chunk));
    child.on("error", reject);
    child.on("close", (code) => resolve({ code: code ?? 1, out, err }));
    child.stdin.end(opts.stdin === undefined ? "" : JSON.stringify(opts.stdin));
  });
}

export interface Served {
  /** `http://127.0.0.1:<port>/`. */
  url: string;
  port: number;
  /** Stops the server (SIGTERM) and waits until it exited. */
  close(): Promise<void>;
}

/** Starts a serving command (`view`, `live`, `service start`) in `cwd` and resolves once it prints its address. */
export function serve(cwd: string, args: string[], env: NodeJS.ProcessEnv = {}): Promise<Served> {
  const child = spawn(xplBin(), args, {
    cwd,
    env: { ...process.env, XPL_VIEWER_HTML: VIEWER_HTML, ...env },
  });
  const exited = new Promise<void>((resolve) => child.once("exit", () => resolve()));
  const close = async () => {
    if (child.exitCode === null && child.signalCode === null) child.kill("SIGTERM");
    await exited;
  };
  return new Promise((resolve, reject) => {
    let out = "";
    let err = "";
    child.stdout.on("data", (chunk: Buffer) => {
      out += chunk;
      const match = /http:\/\/127\.0\.0\.1:(\d+)\//.exec(out);
      if (match) resolve({ url: match[0], port: Number(match[1]), close });
    });
    child.stderr.on("data", (chunk: Buffer) => (err += chunk));
    child.once("error", reject);
    child.once("exit", (code) => reject(new Error(`xpl ${args.join(" ")} exited ${code}: ${err}`)));
  });
}

/** `xpl feedback <guide> --json`: the guide's stored feedback requests. */
export async function requestsOf(
  root: string,
  guide: string,
): Promise<{ id: string; outcome: { status: string; revision: number }; [key: string]: any }[]> {
  const run = await xpl(root, ["feedback", guide, "--json"]);
  if (run.code !== 0) throw new Error(run.err);
  return JSON.parse(run.out).requests;
}

/**
 * A stand-in for Claude Code, run by a service started with `env` and `--backend claude`. Run n (from 1) does
 * what `plan(n, step)` said: `fail <message>` exits 1 with that message, `wait <name>` waits until `release(name)`
 * (`wait never` until the job is cancelled); otherwise it writes `reply` as its output at once.
 */
export function stubClaude(reply: unknown) {
  const dir = mkdtempSync(join(tmpdir(), "xpl-claude-stub-"));
  writeFileSync(join(dir, "reply.json"), JSON.stringify(reply));
  const bin = fileURLToPath(new URL("./bin", import.meta.url));
  return {
    dir,
    env: { XPL_E2E_CLAUDE: dir, PATH: `${bin}${delimiter}${process.env.PATH ?? ""}` },
    plan: (run: number, step: string) => writeFileSync(join(dir, `run-${run}`), step),
    release: (name: string) => writeFileSync(join(dir, name), ""),
    calls: () =>
      existsSync(join(dir, "calls")) ? Number(readFileSync(join(dir, "calls"), "utf8")) : 0,
  };
}
