//! Port of `packages/cli/src/commands/view.ts`. Only the spec is ported: `run` is still to do.

use crate::args::{Args, OptionDef, PositionalSpec};
use crate::command::{not_ported, CommandSpec};
use crate::context::Ctx;
use crate::errors::CliResult;

pub fn view_command() -> CommandSpec {
    CommandSpec::new(
        "view",
        "xpl view [explainer] [--port <port>] [--host <host>] [--no-open]",
        "Serve the viewer locally with live repo access",
        run,
    )
    .details([
        "Serves the viewer on http://127.0.0.1:<port>/ (port 4747, else a free one) and opens the browser.",
        "The page loads the guide, the index and the code, and refreshes them when they change.",
        "Edits in the viewer are saved to the guide as your edits. `Explain this` requests go to .explainer/.",
        "Unlike bundle, view shows a guide whose code links drifted, and says which parts may be out of date.",
        "Use --host only when you mean it: any address other than 127.0.0.1 exposes your code. Stop with Ctrl+C.",
        "From source, run npm run build first. XPL_VIEWER_HTML overrides the page.",
    ])
    // TypeScript builds this text from constants or a helper of the file: do the same once they are ported.
    .option(OptionDef::string("port", "<port>", "Port (default 4747, else any free port; 0 = any)"))
    .option(OptionDef::string("host", "<host>", "Address to bind (default 127.0.0.1)"))
    .option(OptionDef::boolean("no-open", "Do not open the browser"))
    .positional(PositionalSpec::optional("explainer"))
}

pub fn run(_ctx: &Ctx, _args: &Args) -> CliResult {
    not_ported("view")
}
