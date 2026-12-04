// This file ends every line with CR LF.
import { fromOddName } from "./naïve ünïcode.ts";

export interface Windows {
  path: string;
  drive: string;
}

export function crlfFunction(w: Windows): string {
  const joined = w.drive + w.path;
  return joined + fromOddName();
}
