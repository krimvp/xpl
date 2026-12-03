//! Port of `packages/cli/src/commands/health.ts`. Only the spec is ported: `run` is still to do.

use crate::args::Args;
use crate::command::{not_ported, CommandSpec};
use crate::context::Ctx;
use crate::errors::CliResult;

pub fn health_command() -> CommandSpec {
    CommandSpec::new(
        "health",
        "xpl health",
        "Check quickly for committed secrets, files over 1,000 lines and files that may be unused",
        run,
    )
    .details([
        "Lists common problems, each with its file and line, a severity, why it matters and a fix.",
        "It finds keys and passwords in the code (masked), secrets sent to the browser and committed .env files.",
        // TypeScript builds this text from constants or a helper of the file: do the same once they are ported.
        "It also finds code files over 1,000 lines and code files nothing else uses: a guess from the index's references and the file paths other files name (an HTML script tag, package.json); a Go file counts with its package.",
        "Run `xpl index` first. Tests, fixtures, docs and examples get a lower severity for key shapes.",
        "It is a quick check, not a security audit. Exit codes: 0 a report, 1 no index, 2 usage error.",
    ])
}

pub fn run(_ctx: &Ctx, _args: &Args) -> CliResult {
    not_ported("health")
}
