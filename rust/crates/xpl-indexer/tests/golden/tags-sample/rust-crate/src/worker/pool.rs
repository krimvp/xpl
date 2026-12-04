use crate::worker::Worker;
use crate::queue::{Stats, Queue, };
use crate::queue::{Stats as S};
use super::Named;
use super::super::queue::Job;

pub mod sizes {
    pub const SMALL: usize = 1;
    pub const LARGE: usize = 100;
    pub fn pick() -> usize { SMALL }
}

pub struct Pool {
    workers: Vec<Worker>,
    first: Worker,
    stats: Stats,
    queue: Queue,
}

impl Pool {
    pub fn new() -> Pool {
        todo()
    }

    pub fn size(&self) -> usize {
        self.workers.len()
    }

    pub fn spawn(&self) -> Worker {
        self.first.start();
        self.stats.bump();
        self.queue.len();
        let w: Worker = Worker::default();
        w.start();
        w.name();
        w
    }
}

pub struct Pool2 {
    a: u8,
}
pub struct Pool2 {
    b: Worker,
}
impl Pool2 {
    fn ambiguous(&self) {
        self.b.start();
    }
}
