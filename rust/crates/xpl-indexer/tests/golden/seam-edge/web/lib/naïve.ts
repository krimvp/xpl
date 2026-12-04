// Names beyond ASCII, and columns after characters that take two UTF-16 units: 😀
export class Café {
  größe(): number {
    return 1;
  }
  static 作る(): Café {
    return new Café();
  }
}

export function 日本語(café: Café): number {
  const 𝒳 = Café.作る(); /* 😀 */ return café.größe() + 𝒳.größe();
}

export function guess(café): number {
  return café.größe(); // "café" is no ASCII name: nothing is guessed
}
