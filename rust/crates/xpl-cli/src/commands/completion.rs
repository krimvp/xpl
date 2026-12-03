//! Port of `packages/cli/src/commands/completion.ts`.

use serde_json::json;

use crate::args::{
    global_options, with_global_options, Args, OptionDef, OptionType, PositionalSpec,
};
use crate::command::CommandSpec;
use crate::context::Ctx;
use crate::errors::{CliError, CliResult};

/// The command table is that of cli.rs, so completion and help use the same rows.
pub fn completion_command() -> CommandSpec {
    CommandSpec::new(
        "completion",
        "xpl completion <bash|zsh|fish>",
        "Print shell completion for commands, options and local guides",
        run,
    )
    .details([
        "Source the bash or zsh output in your shell startup file. For fish, save it under",
        "~/.config/fish/completions/xpl.fish. Guide names come from .explainer/*.explainer.json",
        "under --root (default: current directory) when you complete an <explainer> argument.",
    ])
    .positional(PositionalSpec::new("shell"))
}

pub fn run(ctx: &Ctx, args: &Args) -> CliResult {
    let commands = crate::cli::commands();
    let shell = args.positional(0);
    let script = match shell {
        Some("bash") => bash(commands)?,
        Some("zsh") => zsh(commands)?,
        Some("fish") => fish(commands)?,
        _ => return Err(CliError::usage("<shell> must be bash, zsh or fish")),
    };
    if ctx.json {
        ctx.emit(json!({ "shell": shell, "script": script }));
    } else {
        ctx.out(&script);
    }
    Ok(0)
}

fn short_flag(def: &OptionDef) -> Option<String> {
    def.short.map(|short| format!("-{short}"))
}

fn flags(options: &[OptionDef]) -> Vec<String> {
    options
        .iter()
        .flat_map(|def| std::iter::once(format!("--{}", def.name)).chain(short_flag(def)))
        .collect()
}

fn value_flags(options: &[OptionDef]) -> Vec<String> {
    options
        .iter()
        .filter(|def| def.kind == OptionType::String)
        .flat_map(|def| std::iter::once(format!("--{}", def.name)).chain(short_flag(def)))
        .collect()
}

/// `/^[a-z0-9][a-z0-9-]*$|^--?[a-z0-9][a-z0-9-]*$/`: a word that is safe inside the quotes of a script.
fn is_safe_word(item: &str) -> bool {
    let plain = |word: &str| {
        let low = |byte: &u8| byte.is_ascii_lowercase() || byte.is_ascii_digit();
        let bytes = word.as_bytes();
        bytes.first().is_some_and(low) && bytes.iter().all(|byte| low(byte) || *byte == b'-')
    };
    plain(item)
        || item.strip_prefix("--").is_some_and(plain)
        || item.strip_prefix('-').is_some_and(plain)
}

fn words<S: AsRef<str>>(items: &[S]) -> CliResult<String> {
    for item in items {
        if !is_safe_word(item.as_ref()) {
            return Err(CliError::other(format!(
                "unsafe completion word: {}",
                item.as_ref()
            )));
        }
    }
    let items: Vec<&str> = items.iter().map(AsRef::as_ref).collect();
    Ok(items.join(" "))
}

/// `findIndex`: the place of the `explainer` argument, or -1.
fn guide_position(command: &CommandSpec) -> i64 {
    command
        .positionals
        .iter()
        .position(|p| p.name == "explainer")
        .map_or(-1, |i| i as i64)
}

fn names(commands: &[CommandSpec]) -> CliResult<String> {
    words(&commands.iter().map(|c| c.name).collect::<Vec<_>>())
}

fn bash(commands: &[CommandSpec]) -> CliResult<String> {
    let names = names(commands)?;
    let global_flags = words(&flags(global_options()))?;
    let cases = commands
        .iter()
        .map(|c| {
            let all = with_global_options(&c.options);
            let opts = words(&flags(&all))?;
            let values = words(&value_flags(&all))?;
            Ok(format!(
                "    {}) opts='{opts}'; value_opts='{values}'; guide_at={} ;;",
                c.name,
                guide_position(c)
            ))
        })
        .collect::<CliResult<Vec<String>>>()?
        .join("\n");
    Ok(format!(
        r#"# Source with: source <(xpl completion bash)
_xpl_completion() {{
  local cur="${{COMP_WORDS[COMP_CWORD]}}" cmd='' cmd_index=0 root='.' opts='' value_opts='' guide_at=-1
  local i word skip=0 position=0 file name
  COMPREPLY=()
  for ((i=1; i<COMP_CWORD; i++)); do
    word="${{COMP_WORDS[i]}}"
    if (( skip )); then skip=0; continue; fi
    case "$word" in
      --root=*) root="${{word#--root=}}"; continue ;;
      --root) root="${{COMP_WORDS[i+1]}}"; skip=1; continue ;;
      --index) skip=1; continue ;;
      -*) continue ;;
      *) cmd="$word"; cmd_index=$i; break ;;
    esac
  done
  if [[ -z "$cmd" ]]; then
    (( skip )) && return
    if [[ "$cur" == -* ]]; then opts='{global_flags}'; else opts='{names}'; fi
    COMPREPLY=( $(compgen -W "$opts" -- "$cur") )
    return
  fi
  case "$cmd" in
{cases}
  esac
  if [[ "$cur" == -* ]]; then
    COMPREPLY=( $(compgen -W "$opts" -- "$cur") )
    return
  fi
  for ((i=cmd_index+1; i<COMP_CWORD; i++)); do
    word="${{COMP_WORDS[i]}}"
    if (( skip )); then skip=0; continue; fi
    case "$word" in
      --root=*) root="${{word#--root=}}"; continue ;;
      --root) root="${{COMP_WORDS[i+1]}}"; skip=1; continue ;;
      --*=*) continue ;;
    esac
    case " $value_opts " in
      *" $word "*) skip=1; continue ;;
    esac
    [[ "$word" == -* ]] || ((position+=1))
  done
  (( skip || position != guide_at )) && return
  for file in "$root"/.explainer/*.explainer.json; do
    [[ -f "$file" ]] || continue
    name="${{file##*/}}"
    name="${{name%.explainer.json}}"
    [[ "$name" == "$cur"* ]] && COMPREPLY+=("$name")
  done
}}
complete -F _xpl_completion xpl"#
    ))
}

fn zsh(commands: &[CommandSpec]) -> CliResult<String> {
    let names = names(commands)?;
    let global_flags = words(&flags(global_options()))?;
    let cases = commands
        .iter()
        .map(|c| {
            let all = with_global_options(&c.options);
            Ok(format!(
                "    {}) opts=({}); value_opts=({}); guide_at={} ;;",
                c.name,
                words(&flags(&all))?,
                words(&value_flags(&all))?,
                guide_position(c)
            ))
        })
        .collect::<CliResult<Vec<String>>>()?
        .join("\n");
    Ok(format!(
        r#"# Source after compinit: source <(xpl completion zsh)
_xpl_completion() {{
  local cur="$words[CURRENT]" cmd='' cmd_index=0 root='.' guide_at=-1 file name
  local i word value skip=0 position=0
  local -a opts value_opts
  for ((i=2; i<CURRENT; i++)); do
    word="$words[i]"
    if (( skip )); then skip=0; continue; fi
    case "$word" in
      --root=*) root="${{word#--root=}}"; continue ;;
      --root) root="$words[i+1]"; skip=1; continue ;;
      --index) skip=1; continue ;;
      -*) continue ;;
      *) cmd="$word"; cmd_index=$i; break ;;
    esac
  done
  if [[ -z "$cmd" ]]; then
    (( skip )) && return
    if [[ "$cur" == -* ]]; then compadd -- {global_flags}; else compadd -- {names}; fi
    return
  fi
  case "$cmd" in
{cases}
  esac
  if [[ "$cur" == -* ]]; then
    compadd -- "${{opts[@]}}"
    return
  fi
  for ((i=cmd_index+1; i<CURRENT; i++)); do
    word="$words[i]"
    if (( skip )); then skip=0; continue; fi
    case "$word" in
      --root=*) root="${{word#--root=}}"; continue ;;
      --root) root="$words[i+1]"; skip=1; continue ;;
      --*=*) continue ;;
    esac
    for value in $value_opts; do
      if [[ "$word" == "$value" ]]; then skip=1; break; fi
    done
    if (( skip )); then continue; fi
    [[ "$word" == -* ]] || ((position+=1))
  done
  (( skip || position != guide_at )) && return
  for file in "$root"/.explainer/*.explainer.json(N); do
    name="${{file:t}}"
    name="${{name%.explainer.json}}"
    compadd -- "$name"
  done
}}
compdef _xpl_completion xpl"#
    ))
}

fn fish(commands: &[CommandSpec]) -> CliResult<String> {
    let mut lines: Vec<String> = [
        "# Save with: xpl completion fish > ~/.config/fish/completions/xpl.fish",
        "function __xpl_before_command",
        "    set -l tokens (commandline -opc)",
        "    set -l skip 0",
        "    for token in $tokens[2..-1]",
        "        if test $skip -eq 1",
        "            set skip 0",
        "            continue",
        "        end",
        r#"        if contains -- "$token" --root --index"#,
        "            set skip 1",
        "            continue",
        "        end",
        r#"        string match -q -- '-*' "$token"; and continue"#,
        "        return 1",
        "    end",
        "    test $skip -eq 0",
        "end",
        "function __xpl_guide_at --argument-names command target",
        "    set -l value_opts $argv[3..-1]",
        "    set -l tokens (commandline -opc)",
        "    set -l skip 0",
        "    set -l seen 0",
        "    set -l position 0",
        "    for token in $tokens[2..-1]",
        "        if test $skip -eq 1",
        "            set skip 0",
        "            continue",
        "        end",
        "        if test $seen -eq 0",
        r#"            if contains -- "$token" --root --index"#,
        "                set skip 1",
        "                continue",
        "            end",
        r#"            string match -q -- '-*' "$token"; and continue"#,
        r#"            test "$token" = "$command"; or return 1"#,
        "            set seen 1",
        "            continue",
        "        end",
        r#"        string match -q -- '--*=*' "$token"; and continue"#,
        r#"        if contains -- "$token" $value_opts"#,
        "            set skip 1",
        "            continue",
        "        end",
        r#"        string match -q -- '-*' "$token"; or set position (math $position + 1)"#,
        "    end",
        "    test $seen -eq 1; and test $skip -eq 0; and test $position -eq $target",
        "end",
        "function __xpl_guide_names",
        "    set -l tokens (commandline -opc)",
        "    set -l root .",
        "    set -l i 2",
        "    while test $i -le (count $tokens)",
        r#"        set -l token "$tokens[$i]""#,
        r#"        if test "$token" = --root"#,
        "            set i (math $i + 1)",
        r#"            set root "$tokens[$i]""#,
        r#"        else if string match -q -- "--root=*" "$token""#,
        r#"            set root (string replace -r '^--root=' '' -- "$token")"#,
        "        end",
        "        set i (math $i + 1)",
        "    end",
        r#"    for file in "$root"/.explainer/*.explainer.json"#,
        r#"        test -f "$file"; or continue"#,
        r#"        string replace -r '\.explainer\.json$' '' -- (string replace -r '^.*/' '' -- "$file")"#,
        "    end",
        "end",
        "complete -c xpl -f",
    ]
    .map(str::to_string)
    .to_vec();
    lines.push(format!(
        "complete -c xpl -n '__xpl_before_command' -a '{}'",
        names(commands)?
    ));
    // ` -s o` and ` -r` of one `complete` line
    let tail = |def: &OptionDef| {
        let short = def
            .short
            .map_or(String::new(), |short| format!(" -s {short}"));
        let value = if def.kind == OptionType::String {
            " -r"
        } else {
            ""
        };
        format!("{short}{value}")
    };
    for def in global_options() {
        lines.push(format!("complete -c xpl -l {}{}", def.name, tail(def)));
    }
    for command in commands {
        for def in &command.options {
            lines.push(format!(
                "complete -c xpl -n '__fish_seen_subcommand_from {}' -l {}{}",
                command.name,
                def.name,
                tail(def)
            ));
        }
        if guide_position(command) >= 0 {
            lines.push(format!(
                "complete -c xpl -n '__xpl_guide_at {} {} {}' -a '(__xpl_guide_names)'",
                command.name,
                guide_position(command),
                words(&value_flags(&with_global_options(&command.options)))?
            ));
        }
    }
    Ok(lines.join("\n"))
}
