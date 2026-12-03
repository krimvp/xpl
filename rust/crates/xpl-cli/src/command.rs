//! Port of `packages/cli/src/command.ts`.
//!
//! A command file holds its spec first (`pub fn <name>_command() -> CommandSpec`, everything `--help` and
//! `completion` print) and its `pub fn run` below. `cli::commands()` is the table of all of them.

use crate::args::{Args, OptionDef, OptionDefs, PositionalSpec};
use crate::context::Ctx;
use crate::errors::CliResult;

/// The `run` of a command: the exit code (0 ok, 1 rejected or failed), or the error to report. Usage errors
/// are returned as `Err(CliError::usage(..))`. Commands are synchronous.
pub type RunFn = fn(&Ctx, &Args) -> CliResult;

/// One row of the command table in ARCHITECTURE.md §5, plus how to run it.
#[derive(Clone, Debug)]
pub struct CommandSpec {
    pub name: &'static str,
    /// The usage line, e.g. `xpl show <id> [--refs] [--context n]`.
    pub usage: &'static str,
    /// One line for the command list.
    pub summary: &'static str,
    /// Paragraphs for `xpl <command> --help`. Empty is `undefined` in TypeScript.
    pub details: Vec<String>,
    /// Command-specific options (the global ones are added).
    pub options: OptionDefs,
    pub positionals: Vec<PositionalSpec>,
    pub run: RunFn,
}

impl CommandSpec {
    /// `{ name, usage, summary, run }`; add the rest with [`details`](Self::details),
    /// [`option`](Self::option) and [`positional`](Self::positional), in the order of the TypeScript object.
    pub fn new(
        name: &'static str,
        usage: &'static str,
        summary: &'static str,
        run: RunFn,
    ) -> CommandSpec {
        CommandSpec {
            name,
            usage,
            summary,
            details: Vec::new(),
            options: Vec::new(),
            positionals: Vec::new(),
            run,
        }
    }

    /// `details: [...]`. A line built with `format!` goes in by reference: `&line`.
    pub fn details<S: AsRef<str>>(mut self, lines: impl IntoIterator<Item = S>) -> CommandSpec {
        self.details = lines
            .into_iter()
            .map(|line| line.as_ref().to_string())
            .collect();
        self
    }

    /// One entry of `options: {...}`.
    pub fn option(mut self, def: OptionDef) -> CommandSpec {
        self.options.push(def);
        self
    }

    /// One entry of `positionals: [...]`.
    pub fn positional(mut self, spec: PositionalSpec) -> CommandSpec {
        self.positionals.push(spec);
        self
    }
}

/// The body of a command that is not ported yet: an error that is not a `CliError`, so it prints
/// `error: xpl <name> is not ported to Rust yet` and exits 1. Whoever ports the command replaces the call.
pub fn not_ported(name: &str) -> CliResult {
    Err(crate::errors::CliError::other(format!(
        "xpl {name} is not ported to Rust yet"
    )))
}
