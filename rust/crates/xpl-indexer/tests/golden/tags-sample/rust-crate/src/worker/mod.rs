pub mod pool;
mod helpers;

use crate::queue::{Job, Stats};
use crate::queue::Queue;
use super::queue::JobKind;
use self::pool::Pool;
use pool::sizes::SMALL;

#[derive(Default)]
pub struct Worker {
    stats: Stats,
    queue: Option<Queue>,
    id: u32,
}

impl Worker {
    pub fn start(&mut self) {
        self.stats.bump();
        self.stats().bump();
        let stats: Stats = Stats::default();
        stats.bump();
        stats.reset();
        let queue: Queue = todo();
        queue.push(todo());
        queue.len();
        let job: Job = todo();
        job.fmt(todo());
    }

    pub fn stats(&self) -> Stats {
        Stats::default()
    }

    pub fn pool(&self) -> Pool {
        Pool::new()
    }
}

pub trait Named {
    fn name(&self) -> String;
}

impl Named for Worker {
    fn name(&self) -> String {
        self.start();
        String::new()
    }
}
