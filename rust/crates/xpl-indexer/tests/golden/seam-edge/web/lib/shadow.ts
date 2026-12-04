import { fa } from "./a";
import { nsFn } from "./ns";

export function fact(n: number): number {
  return n <= 1 ? 1 : n * fact(n - 1);
}

export function useCallbacks(items: number[]): number[] {
  const fa = (x: number) => x + 1;
  function nsFn(): number {
    return inner();
  }
  function inner(): number {
    return 1;
  }
  nsFn();
  return items.map((fact) => fact + fa(fact));
}

export function outer(): void {
  fa();
  nsFn();
  const callback = fact;
  callback(3);
  [1, 2].forEach(function fact(value) {
    fact(value);
  });
}

export const registry = {
  start(): void {
    registry.stop();
  },
  stop(): void {},
};

export function later(): typeof fact {
  return fact;
}
