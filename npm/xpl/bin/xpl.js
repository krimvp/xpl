#!/usr/bin/env node
// Runs the xpl binary of this machine's platform package, @krimvp/xpl-<platform>-<arch>, which npm installs
// next to this package as an optional dependency.
"use strict";
const { spawn } = require("node:child_process");

const platform = `${process.platform}-${process.arch}`;
const name = `@krimvp/xpl-${platform}`;
let binary;
try {
  binary = require.resolve(`${name}/bin/xpl${process.platform === "win32" ? ".exe" : ""}`);
} catch {
  console.error(
    `xpl: the binary for ${platform} is missing: ${name} is not installed.\n` +
      "Reinstall @krimvp/xpl with optional dependencies (no --omit=optional). If it is still missing,\n" +
      `xpl has no binary for ${platform}: see https://github.com/krimvp/xpl/releases for the platforms it has.`,
  );
  process.exit(1);
}

const child = spawn(binary, process.argv.slice(2), { stdio: "inherit" });
// Ctrl-C reaches the binary from the terminal already. A signal sent to this process alone is passed on.
process.on("SIGINT", () => {});
for (const signal of ["SIGTERM", "SIGHUP"]) process.on(signal, () => child.kill(signal));
child.on("error", (error) => {
  console.error(`xpl: cannot run ${binary}: ${error.message}`);
  process.exit(1);
});
child.on("exit", (code, signal) => {
  if (signal) {
    // end the same way, so a shell sees the signal
    process.removeAllListeners(signal);
    process.kill(process.pid, signal);
  } else {
    process.exit(code);
  }
});
