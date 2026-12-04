// Plain JavaScript: a class, a prototype method, CommonJS and ESM side by side.
import { table } from "./long-line.js";

export class Counter {
  #count = 0;
  static create() {
    return new Counter();
  }
  add(n = 1) {
    this.#count += n;
    return this;
  }
  get count() {
    return this.#count;
  }
}

function legacy() {}
legacy.prototype.run = function run() {
  return Counter.create().add(table.length).count;
};

export const arrow = async (x) => x * 2;
export function* generator() {
  yield arrow(1);
}
export default function main() {
  return new legacy().run();
}
