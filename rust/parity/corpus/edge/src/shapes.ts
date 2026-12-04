// A small type hierarchy: an interface, an abstract class and two subclasses.
export interface Shape {
  area(): number;
}

export interface Named {
  readonly name: string;
}

export abstract class Base implements Shape, Named {
  constructor(readonly name: string) {}
  abstract area(): number;
  describe(): string {
    return this.name + " " + this.area();
  }
}

export class Circle extends Base {
  constructor(private radius: number) {
    super("circle");
  }
  area(): number {
    return Math.PI * this.radius ** 2;
  }
}

export class Square extends Base {
  constructor(private side: number) {
    super("square");
  }
  area(): number {
    return this.side ** 2;
  }
  describe(): string {
    return "□ " + super.describe();
  }
}

export class Unit extends Square {
  constructor() {
    super(1);
  }
}

export function totalArea(shapes: Shape[]): number {
  return shapes.reduce((sum, shape) => sum + shape.area(), 0);
}
