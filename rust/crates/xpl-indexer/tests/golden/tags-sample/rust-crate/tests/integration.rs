use sample_crate::queue::{Queue, Job};
use sample_crate::run;
mod common;

#[test]
fn it_runs() {
    run();
    check();
}

fn check() {}
