export enum Color {
  Red,
  Green,
}

export type Paint = Color.Green;

export function isRed(c: Color): c is Color.Red {
  return c === Color.Red;
}
