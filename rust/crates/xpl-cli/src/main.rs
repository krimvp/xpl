//! Port of `packages/cli/src/main.ts`.
//!
//! TypeScript points the indexer at the bundled grammars here (`setWasmDir`); the Rust grammars are compiled
//! into `xpl-indexer`, so there is nothing to set. A closed stdout pipe (`xpl ... | head`) ends the process
//! with exit code 0 where it is written (`Io::process` in context.rs).

use xpl_cli::cli::run_on_big_stack;
use xpl_cli::context::Io;

fn main() {
    // What TypeScript prints for an error that escapes `run`: one line, and the stack only with XPL_DEBUG.
    std::panic::set_hook(Box::new(|panic| {
        let payload = panic.payload();
        let message = payload
            .downcast_ref::<&str>()
            .map(|text| (*text).to_string())
            .or_else(|| payload.downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "internal error".to_string());
        eprintln!("xpl: {message}");
        if std::env::var_os("XPL_DEBUG").is_some_and(|value| !value.is_empty()) {
            if let Some(location) = panic.location() {
                eprintln!("    at {location}");
            }
            eprintln!("{}", std::backtrace::Backtrace::force_capture());
        }
    }));
    // The command runs on a thread with a large stack (PORTING.md, "The big-stack thread").
    let argv: Vec<String> = std::env::args_os()
        .skip(1)
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect();
    // --- clih: the Claude launcher of claude_runner.rs (TypeScript's `node -e <launcher>`) ---
    if argv.first().map(String::as_str) == Some(xpl_cli::claude_runner::LAUNCHER_FLAG) {
        std::process::exit(xpl_cli::claude_runner::launcher_main(&argv));
    }
    // --- end clih ---
    let code = run_on_big_stack(argv, Io::process()).unwrap_or(1);
    std::process::exit(code);
}
