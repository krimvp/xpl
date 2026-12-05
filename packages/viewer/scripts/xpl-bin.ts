import { existsSync } from "node:fs";
import { fileURLToPath } from "node:url";

/** The xpl CLI that the scripts and the e2e specs run: $XPL_BIN, else the release build in rust/, else `xpl`. */
export function xplBin(): string {
  if (process.env.XPL_BIN) return process.env.XPL_BIN;
  const built = fileURLToPath(new URL("../../../rust/target/release/xpl", import.meta.url));
  return existsSync(built) ? built : "xpl";
}
