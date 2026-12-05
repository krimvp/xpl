// What the npm packages are made of. Cargo holds the one version: the version of the xpl-cli crate, which the
// binary prints and every package carries.
import { readFileSync } from "node:fs";

// (a Windows checkout may have CRLF line ends)
const read = (path) =>
  readFileSync(new URL(path, import.meta.url), "utf8").replaceAll("\r\n", "\n");
// `version = "x"` in a table, or undefined (`version.workspace = true` has no quoted value)
const versionIn = (toml, table) =>
  new RegExp(`^\\[${table}\\]\\n(?:[^[\\n].*\\n|\\n)*?version\\s*=\\s*"([^"]+)"`, "m").exec(
    toml,
  )?.[1];

export const version =
  versionIn(read("../rust/crates/xpl-cli/Cargo.toml"), "package") ??
  versionIn(read("../rust/Cargo.toml"), "workspace\\.package");
if (!version) throw new Error("no version in rust/crates/xpl-cli/Cargo.toml or rust/Cargo.toml");

// Rust target -> the platform package @krimvp/xpl-<os>-<cpu>. os and cpu are Node's process.platform and
// process.arch, which npm matches when it installs optional dependencies.
export const targets = {
  "x86_64-unknown-linux-gnu": { os: "linux", cpu: "x64", libc: "glibc" },
  "aarch64-unknown-linux-gnu": { os: "linux", cpu: "arm64", libc: "glibc" },
  "x86_64-apple-darwin": { os: "darwin", cpu: "x64" },
  "aarch64-apple-darwin": { os: "darwin", cpu: "arm64" },
  "x86_64-pc-windows-msvc": { os: "win32", cpu: "x64" },
};
