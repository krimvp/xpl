//! Port of `packages/cli/test/completion.test.ts`.

mod common;

use std::io::Write;
use std::process::Command;

use common::{invoke, make_temp_dir, write_file, InvokeOptions};
use xpl_cli::args::global_options;
use xpl_cli::cli::commands;
use xpl_cli::node_path::join;

fn completion(shell: &str) -> common::Invocation {
    invoke(&["completion", shell], InvokeOptions::default())
}

fn command_names() -> Vec<String> {
    commands().iter().map(|c| c.name.to_string()).collect()
}

/// Is the shell on this machine? zsh and fish are not on every one (a minimal container): their checks run
/// where they are installed, bash's everywhere.
fn has_shell(shell: &str, args: &[&str]) -> bool {
    let found = Command::new(shell)
        .args(args)
        .output()
        .is_ok_and(|output| output.status.success());
    if !found {
        // on the real stderr: the test harness shows it also when the test passes
        let _ = writeln!(std::io::stderr(), "skipped: {shell} is not installed");
    }
    found
}

fn has_zsh() -> bool {
    has_shell("zsh", &["-f", "-c", "true"])
}

fn has_fish() -> bool {
    has_shell("fish", &["--version"])
}

/// The lines a shell printed, without empty ones.
fn candidates(shell: &str, cwd: &str, args: &[&str]) -> Vec<String> {
    let output = Command::new(shell)
        .args(args)
        .current_dir(cwd)
        .output()
        .unwrap_or_else(|error| panic!("{shell} does not run: {error}"));
    assert!(
        output.status.success(),
        "{shell} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout)
        .trim()
        .split('\n')
        .filter(|line| !line.is_empty())
        .map(str::to_string)
        .collect()
}

fn bash_complete(script: &str, cwd: &str, words: &[&str]) -> Vec<String> {
    let file = write_file(cwd, "completion.bash", script);
    let code = [
        "source \"$1\"",
        "shift",
        "COMP_WORDS=( \"$@\" )",
        "COMP_CWORD=$(( ${#COMP_WORDS[@]} - 1 ))",
        "_xpl_completion",
        "printf \"%s\\n\" \"${COMPREPLY[@]}\"",
    ]
    .join("\n");
    let mut args = vec!["-c", &code, "bash", &file];
    args.extend_from_slice(words);
    candidates("bash", cwd, &args)
}

fn zsh_complete(script: &str, cwd: &str, words: &[&str]) -> Vec<String> {
    let file = write_file(cwd, "completion.zsh", script);
    let code = [
        "function compdef { :; }",
        "function compadd { shift; print -rl -- \"$@\"; }",
        "source \"$1\"",
        "shift",
        "words=( \"$@\" )",
        "CURRENT=$#words",
        "_xpl_completion",
    ]
    .join("\n");
    let mut args = vec!["-f", "-c", &code, "zsh", &file];
    args.extend_from_slice(words);
    candidates("zsh", cwd, &args)
}

fn fish_complete(script: &str, cwd: &str, line: &str) -> Vec<String> {
    let file = write_file(cwd, "completion.fish", script);
    let args = [
        "-c",
        "source $argv[1]; complete -C \"$argv[2]\"",
        "--",
        &file,
        line,
    ];
    candidates("fish", cwd, &args)
        .iter()
        .map(|candidate| candidate.split('\t').next().unwrap_or("").to_string())
        .collect()
}

#[test]
fn uses_the_cli_command_and_option_tables() {
    let result = completion("bash");
    assert_eq!(result.code, 0);
    let out = result.out;
    let dir = make_temp_dir();
    assert_eq!(bash_complete(&out, &dir, &["xpl", ""]), command_names());
    for command in commands() {
        let mut expected: Vec<String> = global_options()
            .iter()
            .chain(&command.options)
            .map(|def| format!("--{}", def.name))
            .collect();
        expected.sort();
        let mut offered = bash_complete(&out, &dir, &["xpl", command.name, "--"]);
        offered.sort();
        assert_eq!(offered, expected, "xpl {}", command.name);
    }
}

#[test]
fn completes_guide_names_from_the_current_repository_and_rejects_an_unknown_shell() {
    let out = completion("bash").out;
    let dir = make_temp_dir();
    write_file(&dir, ".explainer/alpha.explainer.json", "{}");
    write_file(&dir, ".explainer/beta.explainer.json", "{}");
    write_file(&dir, ".explainer/index-test.json", "{}");
    assert_eq!(
        bash_complete(&out, &dir, &["xpl", "view", ""]),
        ["alpha", "beta"]
    );
    assert_eq!(bash_complete(&out, &dir, &["xpl", "view", "a"]), ["alpha"]);
    assert_eq!(completion("powershell").code, 2);
}

#[test]
fn zsh_offers_guide_names_after_value_options_and_only_at_guide_positions() {
    if !has_zsh() {
        return;
    }
    let out = completion("zsh").out;
    let dir = make_temp_dir();
    write_file(&dir, ".explainer/alpha.explainer.json", "{}");
    write_file(&dir, ".explainer/my guide.explainer.json", "{}");
    assert_eq!(
        zsh_complete(&out, &dir, &["xpl", "view", "--port", "4747", ""]),
        ["alpha", "my guide"]
    );
    assert_eq!(
        zsh_complete(&out, &dir, &["xpl", "service", "start", ""]),
        ["alpha", "my guide"]
    );
    assert!(zsh_complete(&out, &dir, &["xpl", "apply", "alpha", ""]).is_empty());
}

#[test]
fn bash_and_zsh_find_commands_and_guides_after_global_options() {
    let cwd = make_temp_dir();
    let root = join(&[&make_temp_dir(), "repo with space"]);
    write_file(&root, ".explainer/my guide.explainer.json", "{}");
    let shells: &[&str] = if has_zsh() {
        &["bash", "zsh"]
    } else {
        &["bash"]
    };
    for shell in shells {
        let out = completion(shell).out;
        let complete = |words: &[&str]| match *shell {
            "bash" => bash_complete(&out, &cwd, words),
            _ => zsh_complete(&out, &cwd, words),
        };
        assert_eq!(complete(&["xpl", "--root", &root, ""]), command_names());
        assert_eq!(
            complete(&["xpl", "--root", &root, "view", ""]),
            ["my guide"]
        );
        assert_eq!(
            complete(&["xpl", "view", "--root", &root, ""]),
            ["my guide"]
        );
        let root_equals = format!("--root={root}");
        assert_eq!(
            complete(&[
                "xpl",
                "--index",
                "/tmp/index.json",
                &root_equals,
                "view",
                ""
            ]),
            ["my guide"]
        );
        assert!(complete(&["xpl", "--root", &root, "view", "--"]).contains(&"--port".to_string()));
    }
}

#[test]
fn fish_offers_guide_names_only_at_guide_positions() {
    if !has_fish() {
        return;
    }
    let out = completion("fish").out;
    let dir = make_temp_dir();
    write_file(&dir, ".explainer/alpha.explainer.json", "{}");
    write_file(&dir, ".explainer/my guide.explainer.json", "{}");
    assert_eq!(
        fish_complete(&out, &dir, "xpl view --port 4747 "),
        ["alpha", "my guide"]
    );
    assert_eq!(
        fish_complete(&out, &dir, "xpl service start "),
        ["alpha", "my guide"]
    );
    assert!(fish_complete(&out, &dir, "xpl apply alpha ").is_empty());
}

#[test]
fn fish_finds_commands_and_guides_after_global_options() {
    if !has_fish() {
        return;
    }
    let out = completion("fish").out;
    let cwd = make_temp_dir();
    let root = join(&[&make_temp_dir(), "repo with space"]);
    write_file(&root, ".explainer/my guide.explainer.json", "{}");
    let mut offered = fish_complete(&out, &cwd, &format!("xpl --root \"{root}\" "));
    offered.sort();
    let mut names = command_names();
    names.sort();
    assert_eq!(offered, names);
    assert_eq!(
        fish_complete(&out, &cwd, &format!("xpl --root \"{root}\" view ")),
        ["my guide"]
    );
    assert_eq!(
        fish_complete(&out, &cwd, &format!("xpl view --root \"{root}\" ")),
        ["my guide"]
    );
    assert_eq!(
        fish_complete(
            &out,
            &cwd,
            &format!("xpl --index /tmp/index.json --root=\"{root}\" view ")
        ),
        ["my guide"]
    );
    assert!(
        fish_complete(&out, &cwd, &format!("xpl --root \"{root}\" view --"))
            .contains(&"--port".to_string())
    );
}
