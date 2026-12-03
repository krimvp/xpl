// The same name several times in one file.
export function same(a: number): number;
export function same(a: string): string;
export function same(a: number | string): number | string {
  return a;
}

export class Left {
  run(): number {
    return 1;
  }
  get value(): number {
    return 1;
  }
  set value(v: number) {
    void v;
  }
}

export class Right {
  run(): number {
    return 2;
  }
  static run(): number {
    return 3;
  }
}

export namespace Box {
  export function run(): number {
    return new Left().run() + new Right().run();
  }
}

export namespace Box {
  export function run2(): number {
    return run() + Right.run();
  }
}

export interface Shape {
  area(): number;
}
export interface Shape {
  perimeter(): number;
}

function local(): number {
  function helper(): number {
    return 1;
  }
  return helper();
}
function other(): number {
  function helper(): number {
    return 2;
  }
  return helper() + local();
}
export const total = other() + (same(1) as number);
