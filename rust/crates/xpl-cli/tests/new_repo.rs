//! Port of the `xpl new` tests of `packages/cli/test/new-repo.test.ts`. Its `remoteBaseName` test is in
//! `repo_name.rs`.

mod common;

use std::path::Path;

use common::{
    git, index_dir, indexed_copy, make_temp_dir_named, read_json, write_file, xpl, xpl_json,
};
use serde_json::{json, Value};

/// `repoWith(files)`: a directory with one source file, indexed, plus whatever `files` adds.
fn repo_with(files: &[(&str, &str)]) -> String {
    let dir = make_temp_dir_named("xpl-repo-");
    write_file(&dir, "src/main.ts", "export const x = 1;\n");
    for (path, text) in files {
        write_file(&dir, path, text);
    }
    index_dir(&dir);
    dir
}

/// `repoOf(dir, ...args)`: `xpl new demo` must succeed; its JSON and the `repo` of the guide it wrote.
fn repo_of(dir: &str, args: &[&str]) -> (Value, Value) {
    let mut argv = vec!["new", "demo"];
    argv.extend_from_slice(args);
    let made = xpl_json(dir, &argv);
    assert_eq!(made.code, 0, "{}{}", made.out, made.err);
    let explainer = read_json(dir, ".explainer/demo.explainer.json")["repo"].clone();
    (made.json, explainer)
}

#[test]
fn refuses_to_overwrite_an_explainer_created_concurrently() {
    let dir = repo_with(&[]);
    let results = std::thread::scope(|scope| {
        let first = scope.spawn(|| xpl(&dir, &["new", "shared", "--title", "First"]));
        let second = scope.spawn(|| xpl(&dir, &["new", "shared", "--title", "Second"]));
        [first.join().unwrap(), second.join().unwrap()]
    });
    let mut codes: Vec<i32> = results.iter().map(|r| r.code).collect();
    codes.sort();
    assert_eq!(codes, [0, 1]);
    let winner = if results[0].code == 0 {
        "First"
    } else {
        "Second"
    };
    assert_eq!(
        read_json(&dir, ".explainer/shared.explainer.json")["title"],
        winner
    );
}

#[test]
fn repo_and_url_are_recorded_and_win_over_detection() {
    let dir = repo_with(&[("package.json", r#"{"name": "from-package"}"#)]);
    let (json, explainer) = repo_of(
        &dir,
        &[
            "--repo",
            "acme/widgets",
            "--url",
            "https://example.com/acme/widgets",
        ],
    );
    assert_eq!(explainer["name"], "acme/widgets");
    assert_eq!(explainer["url"], "https://example.com/acme/widgets");
    assert_eq!(
        json["repo"],
        json!({ "name": "acme/widgets", "source": "--repo", "url": "https://example.com/acme/widgets" })
    );
    let text = xpl(&repo_with(&[]), &["new", "t", "--repo", "r", "--url", "u"]);
    assert!(text.out.contains("repo: r (--repo), u"), "{}", text.out);
}

#[test]
fn without_url_there_is_no_url_empty_values_are_usage_errors() {
    let dir = repo_with(&[]);
    let (_, explainer) = repo_of(&dir, &["--repo", "widgets"]);
    assert!(explainer.get("url").is_none());
    for flags in [["--repo", ""], ["--repo", "  "], ["--url", ""]] {
        let mut argv = vec!["new", "other"];
        argv.extend_from_slice(&flags);
        let bad = xpl(&dir, &argv);
        assert_eq!(bad.code, 2, "{}", flags.join(" "));
    }
}

#[test]
fn package_json_name_comes_first() {
    let dir = repo_with(&[
        (
            "package.json",
            r#"{"name": "from-package", "version": "1.0.0"}"#,
        ),
        ("go.mod", "module example.com/from-go\n\ngo 1.22\n"),
        ("pyproject.toml", "[project]\nname = \"from-py\"\n"),
    ]);
    let (json, explainer) = repo_of(&dir, &[]);
    assert_eq!(explainer["name"], "from-package");
    assert_eq!(json["repo"]["name"], "from-package");
    assert_eq!(json["repo"]["source"], "package.json");
    let text = xpl(&dir, &["new", "again"]);
    assert!(
        text.out.contains("repo: from-package (package.json)"),
        "{}",
        text.out
    );
}

#[test]
fn then_the_last_element_of_the_go_mod_module_without_a_major_version_suffix() {
    let name = |go_mod: &str| repo_of(&repo_with(&[("go.mod", go_mod)]), &[]).1["name"].clone();
    assert_eq!(
        name("module example.com/acme/jobrunner\n\ngo 1.22\n"),
        "jobrunner"
    );
    assert_eq!(
        name("// header\nmodule github.com/acme/tools/v3\n"),
        "tools"
    );
    assert_eq!(name("module \"example.com/quoted\"\n"), "quoted");
    assert_eq!(name("module standalone\n"), "standalone");
}

#[test]
fn then_project_name_of_pyproject_toml_not_other_tables() {
    let dir = repo_with(&[(
        "pyproject.toml",
        &[
            "[build-system]",
            "name = \"not-this\"",
            "",
            "[project.urls]",
            "name = \"nor-this\"",
            "",
            "[project]  # the real one",
            "version = \"0.1.0\"",
            "name = 'py-thing'",
            "",
            "[tool.other]",
            "name = \"nor-that\"",
        ]
        .join("\n"),
    )]);
    let (json, explainer) = repo_of(&dir, &[]);
    assert_eq!(explainer["name"], "py-thing");
    assert_eq!(json["repo"]["source"], "pyproject.toml");
}

#[test]
fn then_package_name_of_cargo_toml_for_a_rust_crate() {
    let dir = repo_with(&[(
        "Cargo.toml",
        "[workspace]\nname = \"not-this\"\n\n[package]\nname = \"rs-jobrunner\"\nversion = \"0.1.0\"\n",
    )]);
    let (json, explainer) = repo_of(&dir, &[]);
    assert_eq!(explainer["name"], "rs-jobrunner");
    assert_eq!(json["repo"]["source"], "Cargo.toml");
}

#[test]
fn then_the_projects_artifact_id_in_pom_xml_for_a_maven_project() {
    let dir = repo_with(&[(
        "pom.xml",
        &[
            "<project>",
            "  <parent><artifactId>not-this</artifactId></parent>",
            "  <groupId>dev.demo</groupId>",
            "  <artifactId>java-jobrunner</artifactId>",
            "  <dependencies><dependency><artifactId>nor-this</artifactId></dependency></dependencies>",
            "</project>",
        ]
        .join("\n"),
    )]);
    let (json, explainer) = repo_of(&dir, &[]);
    assert_eq!(explainer["name"], "java-jobrunner");
    assert_eq!(json["repo"]["source"], "pom.xml");
}

#[test]
fn skips_what_does_not_give_a_name_bad_json_no_name_empty_name() {
    let dir = repo_with(&[
        ("package.json", "{ not json"),
        ("go.mod", "go 1.22\n"),
        ("pyproject.toml", "[project]\nname = \"\"\n"),
    ]);
    let (json, _) = repo_of(&dir, &[]);
    assert_eq!(json["repo"]["source"], "directory name");
    let nameless = repo_with(&[("package.json", r#"{"version": "1"}"#)]);
    assert_eq!(
        repo_of(&nameless, &[]).0["repo"]["source"],
        "directory name"
    );
}

#[test]
fn then_the_base_name_of_the_git_remote_origin_first_never_its_url() {
    let dir = repo_with(&[]);
    git(&dir, &["init", "-q", "-b", "main"]);
    git(
        &dir,
        &[
            "remote",
            "add",
            "backup",
            "https://example.com/somebody/other.git",
        ],
    );
    git(
        &dir,
        &["remote", "add", "origin", "git@github.com:acme/widgets.git"],
    );
    let (json, explainer) = repo_of(&dir, &[]);
    assert_eq!(explainer["name"], "widgets");
    assert!(explainer.get("url").is_none());
    assert_eq!(json["repo"]["name"], "widgets");
    assert_eq!(json["repo"]["source"], "git remote");

    let no_origin = repo_with(&[]);
    git(&no_origin, &["init", "-q", "-b", "main"]);
    git(
        &no_origin,
        &[
            "remote",
            "add",
            "upstream",
            "https://example.com/team/engine",
        ],
    );
    assert_eq!(repo_of(&no_origin, &[]).1["name"], "engine");
}

#[test]
fn finally_the_name_of_the_directory() {
    let dir = repo_with(&[]);
    let (json, explainer) = repo_of(&dir, &[]);
    let base = Path::new(&dir).file_name().unwrap().to_string_lossy();
    assert_eq!(explainer["name"], base.as_ref());
    assert_eq!(json["repo"]["source"], "directory name");
}

#[test]
fn the_fixtures_package_json_go_mod_and_pyproject_toml_of_the_three_languages() {
    let name = |fixture: &str| repo_of(&indexed_copy(fixture), &[]).1["name"].clone();
    assert_eq!(name("ts-jobrunner"), "ts-jobrunner");
    assert_eq!(name("go-jobrunner"), "jobrunner");
    assert_eq!(name("py-jobrunner"), "py-jobrunner");
}
