//! Port of `packages/cli/src/commands/ready.ts`.

use serde_json::Value;
use xpl_core::util::set_field;

use crate::args::{Args, OptionDef, PositionalSpec};
use crate::command::CommandSpec;
use crate::context::Ctx;
use crate::errors::CliResult;
use crate::readiness::{describe_readiness, workspace_readiness};
use crate::repo::load_read_explainer;

pub fn ready_command() -> CommandSpec {
    CommandSpec::new(
        "ready",
        "xpl ready [explainer] [--note <reason>] [--require-review]",
        "Check code links, required text and lint findings before export",
        run,
    )
    .details([
        "Checks a guide before you export it: the code links, the index, the text it needs, and lint.",
        "Errors block ready HTML. Warnings ask for your judgment.",
        "--note records why you keep a warning or leave something out. It does not override an error.",
        "--require-review also asks for a current author review of everything stored.",
        "It checks where the code is, not whether the text is true. Nothing is written.",
        "Exit codes: 0 ready (warnings allowed), 1 errors or failure, 2 usage error.",
    ])
    .option(OptionDef::boolean("require-review", "Fail unless a person reviewed the current text"))
    .option(OptionDef::string("note", "<reason>", "Write why you keep a warning or leave something out"))
    .positional(PositionalSpec::optional("explainer"))
}

pub fn run(ctx: &Ctx, args: &Args) -> CliResult {
    let loaded = load_read_explainer(ctx, args.positional(0), "ready")?;
    let report =
        workspace_readiness(ctx, &loaded, args.str("note"), args.flag("require-review"))?.report;
    if ctx.json {
        // `{ ok: report.ready, ...report }`
        let mut data = xpl_core::util::JsonMap::new();
        data.insert("ok".to_string(), Value::Bool(report.ready));
        if let Ok(Value::Object(fields)) = serde_json::to_value(&report) {
            for (key, value) in fields {
                set_field(&mut data, &key, value);
            }
        }
        ctx.emit(Value::Object(data));
    } else {
        ctx.out(&describe_readiness(&report));
    }
    Ok(if report.ready { 0 } else { 1 })
}
