use crate::queue::Queue;
use sample_crate::queue::Stats;
mod extra;

fn main() {
    let stats: Stats = Stats::default();
}

struct Local;
impl Local {
    fn a(&self) {
        self.b();
        let q: Queue = todo();
        q.len();
    }
    fn b(&self) {}
}
