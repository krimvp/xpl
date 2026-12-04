//! Crate root.
mod queue;
pub mod worker;
mod missing;
mod inline {
    pub fn inside() {}
    pub mod deeper {
        pub struct Deep;
        impl Deep {
            pub fn go(&self) {}
        }
    }
}
#[path = "elsewhere.rs"]
mod renamed;

use crate::queue::Queue;
use crate::queue::{Job, JobKind as Kind, missing_item};
use crate::worker::pool::{self, Pool, sizes::*};
use crate::worker::*;
use self::inline::inside;
use self::queue as q;
use super::nothing;
use sample_crate::queue::Queue as Again;
use other_crate::Thing;
use std::collections::HashMap;
use crate::{queue::Stats, worker::{pool::Pool as P2, Worker}};
use crate;
use crate::worker::pool;
pub use crate::queue::Queue as Reexport;
use {crate::queue::Job as J2, std::fmt};
use crate::queue::{
    // a comment in a list
    Queue as Q3,
};

pub const LIMIT: usize = 10;
pub static mut COUNTER: u32 = 0;
pub type Alias<T> = Vec<T>;

pub fn run() {
    helper();
    let n = helper();
    twice(n);
    shadowed();
    inside();
    r#match();
    self::helper();
    crate::run();
}

fn helper() -> usize {
    LIMIT
}

fn twice(n: usize) -> usize {
    helper() + helper() + n
}

fn shadowed() {
    let helper = || 1;
    helper();
    let twice = 2;
    fn run() {}
    run();
    twice;
}

fn with_macro() {
    println!("{}", helper());
    helper();
}

fn with_closure() {
    let f = |x: usize| helper() + x;
    f(1);
    helper();
}

fn with_local_use() {
    use std::mem::swap;
    helper();
}

fn pattern_shadow(helper: usize) {
    if let Some(twice) = Some(1) {
        twice;
    }
    for run in 0..helper {
        run;
    }
    match helper { with_macro => {} }
    with_macro();
    with_closure();
}

fn struct_shadow() {
    struct helper;
    const twice: usize = 1;
    helper();
    twice(1);
    run();
}

pub fn r#match() {}
fn r#type() {
    r#match();
    r#type();
}

fn duplicate() {}
#[cfg(test)]
fn duplicate() {}
fn calls_duplicate() {
    duplicate();
}

macro_rules! make {
    ($name:ident) => {
        fn $name() {}
    };
}
make!(generated);

pub union Bits {
    int: u32,
    float: f32,
}

extern "C" {
    fn external(x: i32) -> i32;
    static EXTERNAL: i32;
}
