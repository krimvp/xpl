import { Base, type Runner } from "./index";
import * as everything from "./index";
import type { Shape } from "./b";
import { Color } from "./enum";

export default class Thing extends Base implements Runner, Shape {
  private readonly peer: Base = Base.make();
  colour: Color.Red = Color.Red;
  constructor(private readonly helper: everything.Base) {
    super();
  }
  get first(): Base {
    return this.peer;
  }
  area(): number {
    return this.run();
  }
  run(): number {
    super.run();
    this.peer.run();
    this.first.run();
    this.helper.self().run();
    this.queue.push(1);
    everything.fa();
    everything.ns.nsFn();
    const made = Base.make();
    made.run();
    return everything.renamed.length;
  }
}

export function recurse(n: number): number {
  return n > 0 ? recurse(n - 1) : 0;
}
