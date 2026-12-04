import { b } from "./b";
import { Queue } from "../../mixed/queue";

export function fa(): void {
  b();
}

export class Base {
  protected queue: Queue = new Queue();
  run(): number {
    return this.queue.pop();
  }
  static make(): Base {
    return new Base();
  }
  self(): this {
    return this;
  }
}

export interface Runner {
  run(): number;
}
