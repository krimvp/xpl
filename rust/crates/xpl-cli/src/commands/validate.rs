//! Port of `packages/cli/src/commands/validate.ts`. Only the spec is ported: `run` is still to do.

use crate::args::{Args, OptionDef, PositionalSpec};
use crate::command::{not_ported, CommandSpec};
use crate::context::Ctx;
use crate::errors::CliResult;

pub fn validate_command() -> CommandSpec {
    CommandSpec::new(
        "validate",
        "xpl validate [explainer] [--lenient]",
        "Check a guide against the index",
        run,
    )
    .details([
        "Checks the guide's ids, references and code links against the index and the files. A code link must",
        "still resolve (ok or moved), and an arrow your agent added must have one. The index must match the",
        "working tree: run `xpl index` and `xpl resolve <explainer> --write` after you change code. --lenient",
        "makes drifted or missing code links and a stale index warnings. With one guide in the repository,",
        "leave out its name.",
        "Exit codes: 0 no errors (warnings allowed), 1 errors, 2 usage error.",
    ])
    .option(OptionDef::boolean("lenient", "Drifted and missing code links, and gone ids, are warnings, not errors"))
    .positional(PositionalSpec::optional("explainer"))
}

pub fn run(_ctx: &Ctx, _args: &Args) -> CliResult {
    not_ported("validate")
}
