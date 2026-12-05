// What the npm packages are made of. rust/Cargo.toml holds the one version: the binary prints it and every
// package carries it.
import { readFileSync } from "node:fs";

const cargo = readFileSync(new URL("../rust/Cargo.toml", import.meta.url), "utf8");
const found = /^\[workspace\.package\]\n(?:[^[].*\n)*?version = "([^"]+)"/m.exec(cargo);
if (!found) throw new Error("rust/Cargo.toml has no version under [workspace.package]");
export const version = found[1];

// Rust target -> the platform package @krimvp/xpl-<os>-<cpu>. os and cpu are Node's process.platform and
// process.arch, which npm matches when it installs optional dependencies.
export const targets = {
  "x86_64-unknown-linux-gnu": { os: "linux", cpu: "x64", libc: "glibc" },
  "aarch64-unknown-linux-gnu": { os: "linux", cpu: "arm64", libc: "glibc" },
  "x86_64-apple-darwin": { os: "darwin", cpu: "x64" },
  "aarch64-apple-darwin": { os: "darwin", cpu: "arm64" },
  "x86_64-pc-windows-msvc": { os: "win32", cpu: "x64" },
};
