# The change of the live guide of ts-jobrunner. `regenerate.sh` runs this in a committed copy of the fixture,
# with its helpers `insert <file> <line> <text>` and `replace <file> <line> <text>`.
insert src/runner.ts 43 '    this.log("dispatch loop started");' # inside Runner.dispatch
cat >>src/queue.ts <<'TS'

/** A new function: every line of it is added. */
export function isEmpty(queue: Queue): boolean {
  return queue.size === 0;
}
TS
mkdir src/store # a new folder: a new part
cat >src/store/disk.ts <<'TS'
import type { Job } from "../queue.ts";

/** Keeps jobs on disk so that they survive a restart. */
export class DiskStore {
  private readonly jobs: Job[] = [];

  save(job: Job): void {
    this.jobs.push(job);
  }
}
TS
git rm -q src/metrics.ts
git mv src/bus.ts src/events.ts
echo '// checked by hand' >>test/retry.test.ts
cat >test/disk.test.ts <<'TS'
import { DiskStore } from "../src/store/disk.ts";

export function testSave(): void {
  new DiskStore().save({ id: "1" } as never);
}
TS
