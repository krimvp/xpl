import main from "./plain.js";
import { crlfFunction } from "./crlf.ts";
import { bomFunction } from "./bom.ts";
import { tabbedCall } from "./tabs.ts";
import { total } from "./duplicates.ts";

export enum Status {
  Queued = "queued",
  Running = "running",
  Done = "done",
}

export type Mode = "fast" | "slow" | "off";

export interface Task {
  id: string;
  status: Status;
  mode: Mode;
}

export function advance(task: Task): void {
  if (task.status === Status.Queued) {
    task.status = Status.Running;
  } else if (task.status === Status.Running) {
    task.status = Status.Done;
  }
}

export function slowDown(task: Task): void {
  if (task.mode === "fast") task.mode = "slow";
}

export function run(argv: string[]): number {
  const text = crlfFunction({ drive: "C:", path: argv.join("\\") });
  const task: Task = { id: text, status: Status.Queued, mode: "fast" };
  advance(task);
  slowDown(task);
  return main() + bomFunction() + tabbedCall() + total + text.length;
}

run(process.argv.slice(2));
