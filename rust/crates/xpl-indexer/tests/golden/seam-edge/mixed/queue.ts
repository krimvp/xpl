export class Queue {
  private items: number[] = [];
  push(x: number): void {
    this.items.push(x);
  }
  pop(): number {
    return this.items.pop() ?? 0;
  }
  static create(): Queue {
    return new Queue();
  }
}

export function drain(queue) {
  queue.pop();
  queue.push(1);
  return helper();
}

export function helper(): number {
  return Queue.create().pop();
}
