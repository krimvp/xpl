import { callAll, größe } from "./unicode.ts";

/** A file whose name has accents and a space. */
export function fromOddName(): string {
  return callAll() + größe();
}
