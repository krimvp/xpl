mod cli;
use sample_crate::run;
use crate::cli::Args;
use sample_crate::queue::Queue;
use sample_crate::worker::pool::sizes::pick;

fn main() {
    run();
    parse();
    let args: Args = Args::parse();
    args.check();
}

fn parse() {}
