//! `repo_name.rs` against the TypeScript `repo-name.ts`: the `remoteBaseName` cases of
//! `packages/cli/test/new-repo.test.ts`, and the repositories of `tests/golden/generate.mts` with the name
//! TypeScript found for each in `tests/golden/repo_name.json`.

mod common;

use std::fs;
use std::process::Command;

use common::{golden, make_temp_dir};
use serde_json::Value;
use xpl_cli::node_path::join;
use xpl_cli::repo_name::{detect_repo_name, remote_base_name};

#[test]
fn remote_base_name_takes_the_last_path_element_without_git() {
    let name = |url: &str| remote_base_name(url);
    let widgets = Some("widgets".to_string());
    assert_eq!(name("https://github.com/acme/widgets.git"), widgets);
    assert_eq!(name("https://github.com/acme/widgets"), widgets);
    assert_eq!(name("https://github.com/acme/widgets/"), widgets);
    assert_eq!(name("ssh://git@host:2222/srv/git/widgets.git"), widgets);
    assert_eq!(name("git@github.com:acme/widgets.git"), widgets);
    assert_eq!(name("/srv/git/widgets.git"), widgets);
    assert_eq!(name("C:\\repos\\widgets"), widgets);
    assert_eq!(name(""), None);
    assert_eq!(name("/"), None);
}

#[test]
fn remote_base_name_answers_like_typescript() {
    for case in golden("repo_name.json")["remoteBaseName"]
        .as_array()
        .expect("the cases")
    {
        let url = case["url"].as_str().expect("a url");
        assert_eq!(case["name"], Value::from(remote_base_name(url)), "{url:?}");
    }
}

#[test]
fn detect_repo_name_finds_the_name_typescript_finds() {
    let temp = make_temp_dir();
    let cases = golden("repo_name.json");
    for (i, case) in cases["detect"]
        .as_array()
        .expect("the cases")
        .iter()
        .enumerate()
    {
        let root = join(&[&temp, &format!("repo-{i}"), "dir-name"]);
        fs::create_dir_all(&root).expect("a repository directory");
        for (file, text) in case["files"].as_object().expect("the files") {
            fs::write(join(&[&root, file]), text.as_str().expect("a text")).expect("a file");
        }
        if let Some(remotes) = case["remotes"].as_array() {
            let git = |args: &[&str]| {
                let status = Command::new("git").args(args).current_dir(&root).output();
                assert!(
                    status.is_ok_and(|output| output.status.success()),
                    "git {args:?}"
                );
            };
            git(&["init", "-q"]);
            for remote in remotes {
                git(&[
                    "remote",
                    "add",
                    remote[0].as_str().expect("a name"),
                    remote[1].as_str().expect("a url"),
                ]);
            }
        }
        let found = detect_repo_name(&root);
        assert_eq!(case["result"]["name"], found.name, "{case}");
        assert_eq!(case["result"]["source"], found.source, "{case}");
    }
}
