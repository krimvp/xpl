use crate::worker::pool::Pool;
use crate::worker::Worker;
use super::LIMIT;
use super::worker::pool::sizes;
use self::Job as SelfJob;

/// A queue of jobs.
#[derive(Debug)]
pub struct Queue {
    jobs: Vec<Job>,
    pool: Pool,
    worker: Worker,
    stats: Stats,
    pub(crate) name: String,
}

pub struct Job {
    pub id: u64,
    kind: JobKind,
}

pub enum JobKind {
    Fast,
    Slow { seconds: u64 },
    Batch(Vec<Job>),
}

#[derive(Default)]
pub struct Stats {
    done: u64,
}

pub trait Runner {
    const RETRIES: u32;
    type Output;
    fn run(&self, job: &Job) -> Self::Output;
    fn name(&self) -> String {
        String::new()
    }
}

impl Queue {
    pub fn new(pool: Pool) -> Queue {
        Queue { jobs: Vec::new(), pool, worker: Worker::default(), stats: Stats::default(), name: String::new() }
    }

    pub fn push(&mut self, job: Job) {
        self.jobs.push(job);
        self.len();
        self.stats.bump();
        self.pool.size();
        self.worker.start();
    }

    pub fn len(&self) -> usize {
        self.jobs.len()
    }

    fn typed_locals(&self) {
        let stats: Stats = Stats::default();
        stats.bump();
        let pool: &Pool = &self.pool;
        pool.size();
        let worker: &mut Worker = todo();
        worker.start();
        let unknown = make();
        unknown.bump();
        let mut tainted: Stats = Stats::default();
        tainted = other();
        tainted.bump();
        let generic: Vec<Stats> = Vec::new();
        generic.len();
        {
            let stats: Worker = Worker::default();
            stats.start();
        }
        stats.bump();
    }

    fn inferred(&self) {
        let made = self.pool.spawn();
        made.start();
        let again = self.worker.stats();
        again.bump();
        let nothing = self.pool.size();
        nothing.bump();
        let chained = self.pool.spawn().stats();
        chained.bump();
    }

    fn scopes(&self) {
        let stats: Stats = Stats::default();
        let closure = || {
            stats.bump();
        };
        fn nested() {
            let s: Stats = Stats::default();
            s.bump();
        }
        vec![stats.bump()];
        if let Some(stats) = maybe() {
            stats.bump();
        }
        for worker in workers() {
            worker.start();
        }
        match thing() {
            pool => pool.size(),
        };
        stats.bump();
    }

    fn reassigned(&self) {
        let pool: Pool = Pool::new();
        pool.size();
        let pool = 1;
        pool.size();
    }
}

impl Runner for Queue {
    const RETRIES: u32 = 3;
    type Output = usize;
    fn run(&self, job: &Job) -> usize {
        self.len();
        job.id as usize
    }
}

impl<T: Runner> Runner for Vec<T> {
    const RETRIES: u32 = 1;
    type Output = ();
    fn run(&self, job: &Job) {}
}

pub struct Wrapper<R> {
    inner: R,
}

impl<R: Runner> Wrapper<R> {
    fn go(&self, runner: R, job: &Job) {
        let typed: R = make();
        typed.run(job);
        typed.name();
        self.inner.run(job);
    }
}

impl<R: Runner + Clone, S> Wrapper<(R, S)> {
    fn both(&self) {
        let typed: R = make();
        typed.run(todo());
    }
}

impl<'a, R> Wrapper<&'a R>
where
    R: Runner,
{
    fn by_ref(&self) {
        let typed: R = make();
        typed.run(todo());
    }
}

impl Stats {
    pub fn bump(&mut self) {
        self.done += 1;
    }
}

impl Stats {
    pub fn reset(&mut self) {
        self.bump();
        self.reset();
    }
}

impl Drop
    for Queue
{
    fn drop(&mut self) {}
}

impl std::fmt::Display for Job {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        Ok(())
    }
}

impl<T> From<T>   for   Job where T: Into<u64> {
    fn from(id: T) -> Job {
        Job { id: id.into(), kind: JobKind::Fast }
    }
}

impl dyn Runner<Output = usize> {
    fn boxed(&self) {}
}

impl [Job] {}
impl &Job {}
impl crate::queue::Stats {
    fn scoped(&self) {}
}

pub fn missing_item() {}
