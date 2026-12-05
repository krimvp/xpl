//! `args.rs` against the recorded answers of xpl's Node implementation (`node:util` `parseArgs` under it):
//! the cases, with what was parsed or the error raised, in `tests/golden/args.json`.

mod common;

use common::{golden, strings};
use serde_json::{json, Value};
use xpl_cli::args::{edit_distance, parse_command_args, with_global_options, ArgValue, Args};
use xpl_cli::cli::commands;
use xpl_cli::errors::CliResult;

/// `{ value }` or `{ error }`, as the generator writes the result of a call that may throw.
fn attempt<T: Into<Value>>(result: CliResult<Option<T>>) -> Value {
    match result {
        Ok(value) => json!({ "value": value.map(Into::into) }),
        Err(error) => {
            assert!(error.is_usage(), "{}", error.message);
            json!({ "error": error.message })
        }
    }
}

#[test]
fn parse_command_args_gives_the_recorded_answers() {
    let cases = golden("args.json");
    let mut failures = Vec::new();
    for case in cases["args"].as_array().expect("the cases") {
        let name = case["command"].as_str().expect("a command");
        let argv: Vec<String> = strings(&case["argv"])
            .iter()
            .map(|a| a.to_string())
            .collect();
        let command = commands()
            .iter()
            .find(|c| c.name == name)
            .expect("a known command");
        let got = match parse_command_args(&argv, &command.options, &command.positionals) {
            Err(error) => {
                assert!(error.is_usage() && error.exit_code == 2);
                json!({ "error": error.message })
            }
            Ok(args) => {
                let names: Vec<String> = with_global_options(&command.options)
                    .iter()
                    .map(|def| def.name.clone())
                    .collect();
                let each = |read: &dyn Fn(&str) -> Value| -> Value {
                    names
                        .iter()
                        .map(|n| (n.clone(), read(n)))
                        .collect::<serde_json::Map<_, _>>()
                        .into()
                };
                json!({
                    "positionals": args.positionals,
                    "flag": each(&|n| args.flag(n).into()),
                    "str": each(&|n| args.str(n).into()),
                    "list": each(&|n| args.list(n).into()),
                    "int": each(&|n| attempt(args.int(n))),
                })
            }
        };
        if got != case["result"] {
            failures.push(format!(
                "xpl {name} {argv:?}\n  got:      {got}\n  recorded: {}",
                case["result"]
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn int_and_choice_give_the_recorded_answers() {
    let cases = golden("args.json");
    for case in cases["ints"].as_array().expect("the cases") {
        let raw = case["raw"].as_str().expect("a value");
        let args = Args::new([("n", ArgValue::from(raw))], Vec::<String>::new());
        let got = attempt(args.int_bounds("n", case["min"].as_i64(), case["max"].as_i64()));
        assert_eq!(got, case["result"], "{case}");
    }
    for case in cases["choices"].as_array().expect("the cases") {
        let raw = case["raw"].as_str().expect("a value");
        let args = Args::new([("precise", ArgValue::from(raw))], Vec::<String>::new());
        let got = attempt(args.choice("precise", &strings(&case["allowed"])));
        assert_eq!(got, case["result"], "{case}");
    }
}

#[test]
fn edit_distance_gives_the_recorded_distances() {
    for case in golden("args.json")["distances"]
        .as_array()
        .expect("the cases")
    {
        let (a, b) = (
            case["a"].as_str().unwrap_or(""),
            case["b"].as_str().unwrap_or(""),
        );
        assert_eq!(case["distance"], edit_distance(a, b), "{a:?} {b:?}");
    }
}
