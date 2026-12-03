//! Port of `packages/cli/src/commands/apply.ts`. Only the spec is ported: `run` is still to do.

use crate::args::{Args, OptionDef, PositionalSpec};
use crate::command::{not_ported, CommandSpec};
use crate::context::Ctx;
use crate::errors::CliResult;

pub fn apply_command() -> CommandSpec {
    CommandSpec::new(
        "apply",
        "xpl apply <explainer> <patch.json|-> [--actor llm|user] [--dry-run]",
        "Validate and apply a patch; print issues; exit 1 on error",
        run,
    )
    .details([
        "Checks a patch (JSON) and merges it into .explainer/<explainer>.explainer.json.",
        "On any error, nothing is written. `-` reads the patch from stdin; --dry-run only checks.",
        "Every error names the path into the patch and says how to fix it. A rejection exits 1.",
        "Elements, views and tours merge by id: fields you send replace, fields you omit stay.",
        "Arrays and objects replace wholesale: send the whole list. null clears an optional field.",
        "--actor llm (the default) never changes what the user wrote; such fields get a `protected` warning.",
        "The patch format, with templates and examples: reference/patch-format.md in the code-explainer skill.",
        "Exit codes: 0 applied or dry run passed; 1 rejected, everything protected, or fatal error; 2 usage error.",
    ])
    .option(OptionDef::string("actor", "llm|user", "Who is writing (default llm): llm never touches user-authored elements"))
    .option(OptionDef::boolean("dry-run", "Check the patch and print what would change; write nothing"))
    .positional(PositionalSpec::new("explainer"))
    .positional(PositionalSpec::new("patch.json|-"))
}

pub fn run(_ctx: &Ctx, _args: &Args) -> CliResult {
    not_ported("apply")
}
