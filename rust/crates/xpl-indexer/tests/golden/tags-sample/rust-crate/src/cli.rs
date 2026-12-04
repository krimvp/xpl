pub struct Args {
    verbose: bool,
}

impl Args {
    pub fn parse() -> Args {
        Args { verbose: false }
    }
    pub fn check(&self) {}
}
