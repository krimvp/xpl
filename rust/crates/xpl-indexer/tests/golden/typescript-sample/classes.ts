import { Injectable, Input, Log } from "./decorators";
import type { Pool } from "./pool";

function sealed(target: unknown): void {}

@sealed
@Injectable({ scope: "root" })
export class Service extends Base<string> implements Runnable, ns.Closeable {
  static #count = 0;
  static instances: Service[] = [];
  static {
    Service.#count = 1;
    Service.instances.push(new Service(undefined as never, 1));
  }
  [key: string]: unknown;
  declare readonly brand: "service";
  @Input() name: string = "x";
  @Input()
  @Log("pool")
  private pool?: Pool;
  readonly handler = (event: Event): void => {
    this.name = event.type;
  };
  listener = function named(this: Service) {
    return this.name;
  };
  queue = new Queue<Job>();
  retries = 3;
  label = `x${this.retries}`;
  pattern = /x/g;
  flags = [1, 2];
  ready = false;
  callback: () => void = () => {};
  "quoted name" = 1;
  "m~2" = 2;
  "a.b"() {
    return this["m~2"];
  }
  42 = "number";
  1e3() {}
  [Symbol.iterator]() {
    return this.flags[Symbol.iterator]();
  }
  [Symbol.asyncIterator] = async function* () {};
  [computed]() {}
  ["literal"]() {}
  #secret = 1;
  #hidden(): number {
    return this.#secret;
  }
  static of(): Service;
  static of(n: number): Service;
  static of(n?: number): Service {
    return new Service(null as never, n ?? 0);
  }
  run(): void;
  run(times: number): void;
  @Log()
  run(times?: number): void {
    this.#hidden();
    super.run(times);
  }
  stop(): void;
  constructor(
    private readonly client: Client,
    public count: number,
    protected override logger: Logger = new ConsoleLogger(),
    readonly label2?: string,
    plain: Pool = makePool(),
    tagged = client.tags,
  ) {
    super(client);
    this.pool = plain;
    this.assigned = new Map<string, number>();
    this.fromParam = plain;
    this.fromCall = makePool();
    this.fromChain = client.inner.pool;
    this.fromTagged = tagged;
    this.count = 2;
    this.literal = "x";
    (this as any).cast = 1;
    this["index"] = 2;
    other.field = 3;
  }
  get value(): number {
    return this.count;
  }
  set value(v: number) {
    this.count = v;
  }
  static get shared() {
    return Service.instances[0];
  }
  async *stream(): AsyncGenerator<Job> {
    yield* this.queue;
  }
  async load(): Promise<Pool> {
    return this.pool!;
  }
  maybe(): Pool | undefined {
    return this.pool;
  }
  self(): this {
    return this;
  }
  list(): Job[] {
    return [];
  }
  pair(): [Job, Pool] {
    return null as never;
  }
  nothing(): void {}
  anything(): any {
    return 1;
  }
  inferredNew() {
    return new Queue<Job>();
  }
  inferredField() {
    return this.pool;
  }
  inferredCall() {
    if (this.ready) return makePool();
    return undefined;
  }
  inferredNested() {
    const inner = () => {
      return new Inner();
    };
    function decl() {
      return new Decl();
    }
    return inner;
  }
  arrowBody = () => new Queue<Job>();
  arrowCall = async () => await makePool();
}

export abstract class Shape<T extends object = {}> {
  abstract area(): number;
  abstract get name(): string;
  protected abstract scale<U>(factor: U): Shape<T>;
  describe(): string {
    return `${this.name}: ${this.area()}`;
  }
  abstract readonly sides: number;
}

export default class extends Shape {
  area() {
    return 0;
  }
}

const Anon = class Self<T> {
  make(): Self<T> {
    return new Self();
  }
  static create = () => new Self();
};
const Mixed = class extends Shape implements Runnable {};
let Later = class {};
var Legacy = (class Named {} as unknown) as typeof Shape;
export const Wrapped = (class {
  m() {}
});

class Dup {}
class Dup {
  m() {}
  m() {}
  get x() {
    return 1;
  }
  set x(v) {}
  x = 1;
}
interface Dup {
  merged: string;
}
function Dup() {}
namespace Dup {
  export const inner = 1;
}
