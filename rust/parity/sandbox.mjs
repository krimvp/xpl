/**
 * The surroundings that every xpl command of the harness and the benchmark runs in: the programs it can
 * find and the environment variables it sees. Both are the same on every machine and for every
 * implementation.
 */
import { spawnSync } from "node:child_process";
import { mkdirSync, symlinkSync } from "node:fs";
import { join } from "node:path";

/**
 * Makes the only PATH folder a command gets: node, git and sh. So gh, go, npx, claude and python are
 * "not installed" everywhere, and the commands that look for them answer the same on every machine.
 */
export function makeBin(dir) {
  mkdirSync(dir, { recursive: true });
  for (const tool of ["node", "git", "sh"]) {
    const found =
      tool === "node"
        ? process.execPath
        : spawnSync("which", [tool], { encoding: "utf8" }).stdout.trim();
    if (!found) throw new Error(`${tool} is not on PATH`);
    symlinkSync(found, join(dir, tool));
  }
  return dir;
}

/** Every environment variable that the CLI reads, pinned (packages/cli/src and packages/indexer/src). */
export function environment(root, bin) {
  return {
    PATH: bin,
    HOME: join(root, "home"),
    TMPDIR: join(root, "tmp"),
    XDG_CONFIG_HOME: join(root, "home", ".config"), // git's global ignore file (snapshot.ts)
    XDG_CACHE_HOME: join(root, "home", ".cache"), // the `xpl pr` cache (pr-checkout.ts)
    NO_COLOR: "1",
    TERM: "dumb",
    TZ: "UTC",
    LC_ALL: "C",
    LANG: "C",
    GIT_CONFIG_GLOBAL: "/dev/null",
    GIT_CONFIG_SYSTEM: "/dev/null",
    XPL_NO_UPDATE_CHECK: "1", // doctor asks the npm registry otherwise
    // Left unset on purpose: CI, XPL_DEBUG, XPL_SKIP_STALE_CHECK, XPL_VIEWER_HTML, XPL_WASM_DIR,
    // XPL_SCIP_TIMEOUT_MS, XPL_CLI, NODE_OPTIONS, GOFLAGS, GOWORK, PYTHONPATH, GIT_CONFIG_PARAMETERS.
    // A parity case sets one of them for a step with `env`.
  };
}

/** Splits a command prefix like `node "/my path/xpl.mjs"` into its words. */
export function words(command) {
  const out = [];
  for (const match of command.matchAll(/"([^"]*)"|'([^']*)'|(\S+)/g))
    out.push(match[1] ?? match[2] ?? match[3]);
  return out;
}
