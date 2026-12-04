//! Port of `packages/indexer/test/snapshot.test.ts`: `capture_index_inputs`, `index_inputs_changed`, and
//! `build_index` from a captured snapshot.

mod common;

use std::cell::RefCell;
use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use common::scip::{encode_index, DocumentSpec, IndexSpec};
use common::{git, make_dir, make_repo, to_json, write_files};
use serde_json::json;
use xpl_core::{Error, SymbolIndex};
use xpl_indexer::build::{build_index, BuildIndexOptions, BuildIndexResult};
use xpl_indexer::providers::IndexProvider;
use xpl_indexer::repo::SourceRepoView;
use xpl_indexer::scip::resolvers::{
    scip_go_provider, scip_python_provider, scip_typescript_provider, ScipOptions,
};
use xpl_indexer::scip::run::{run_command, CommandResult, Env};
use xpl_indexer::snapshot::{
    capture_index_inputs, index_inputs_changed, CaptureOptions, IndexInputs,
};

type Providers = Option<Vec<Arc<dyn IndexProvider>>>;

fn capture(root: &str, precise: Option<&str>, providers: &Providers) -> IndexInputs {
    capture_index_inputs(CaptureOptions {
        root,
        precise,
        providers: providers.clone(),
        ..CaptureOptions::default()
    })
    .unwrap_or_else(|error| panic!("capture: {}", error.message))
}

/// `buildIndex({ root, precise, providers, snapshot })`.
fn build(
    root: &str,
    precise: &str,
    providers: &Providers,
    snapshot: Option<&IndexInputs>,
) -> BuildIndexResult {
    build_index(BuildIndexOptions {
        precise: Some(precise),
        providers: providers.clone(),
        snapshot,
        ..BuildIndexOptions::new(root)
    })
    .unwrap_or_else(|error| panic!("build: {}", error.message))
}

fn changed(snapshot: &IndexInputs) -> bool {
    index_inputs_changed(snapshot).unwrap_or_else(|error| panic!("{}", error.message))
}

fn text(index: &SymbolIndex) -> String {
    serde_json::to_string(index).unwrap()
}

fn import_targets(index: &SymbolIndex) -> Vec<String> {
    index
        .refs
        .iter()
        .filter(|r| r.kind.as_str() == "import")
        .map(|r| r.to.clone())
        .collect()
}

/// What `read_configuration` of `provider` asks a repository of `files`, for `file`, with `configuration` as
/// the texts there are.
fn reads(
    provider: &dyn IndexProvider,
    file: &str,
    files: &[&str],
    configuration: &HashMap<&str, &str>,
) -> Vec<String> {
    let reads = RefCell::new(Vec::new());
    let paths: Vec<String> = files.iter().map(|f| f.to_string()).collect();
    let repo = SourceRepoView::new(
        "/repo",
        &paths,
        Some(Box::new(|path: &str| {
            reads.borrow_mut().push(path.to_string());
            configuration.get(path).map(|t| t.to_string())
        })),
    );
    provider.read_configuration(file, &repo);
    drop(repo);
    reads.into_inner()
}

// ─── captured index inputs ───

#[test]
fn reuses_file_local_extraction_during_capture_and_keeps_the_edited_index_identical_to_a_clean_build(
) {
    let dir = make_repo(
        &[
            (
                "a.ts",
                "import { target } from \"./b\"; export function call() { target(); }\n",
            ),
            ("b.ts", "export function target() { return 1; }\n"),
        ],
        true,
    );
    let root = dir.path();
    let first = capture(root, None, &None);
    let initial = build(root, "off", &None, Some(&first));
    assert_eq!(
        (
            initial.extraction.enabled,
            initial.extraction.hits,
            initial.extraction.misses
        ),
        (true, 2, 0)
    );

    write_files(
        root,
        &[("b.ts", "export function target() { return 2; }\n")],
    );
    let edited = capture(root, None, &None);
    let reused = build(root, "off", &None, Some(&edited));
    let clean = build_index(BuildIndexOptions {
        precise: Some("off"),
        cache: false,
        ..BuildIndexOptions::new(root)
    })
    .unwrap();
    assert_eq!(
        (
            reused.extraction.enabled,
            reused.extraction.hits,
            reused.extraction.misses
        ),
        (true, 2, 0)
    );
    assert_eq!(text(&reused.index), text(&clean.index));
    assert_eq!(reused.warnings, clean.warnings);
    assert_ne!(reused.index.commit, initial.index.commit);
}

#[test]
fn declares_python_config_priority_and_records_a_missing_higher_priority_choice() {
    let mut configuration = HashMap::from([
        ("pyproject.toml", "[project]\nname = \"demo\"\n"),
        ("scip-pyrightconfig.json", "{\"include\":[\"one\"]}"),
        ("pyrightconfig.json", "{\"include\":[\"two\"]}"),
    ]);
    let provider = scip_python_provider(ScipOptions::default());
    assert_eq!(
        reads(&*provider, "a.py", &["a.py"], &configuration),
        ["pyproject.toml", "scip-pyrightconfig.json"]
    );
    configuration.remove("scip-pyrightconfig.json");
    assert_eq!(
        reads(&*provider, "a.py", &["a.py"], &configuration),
        [
            "pyproject.toml",
            "scip-pyrightconfig.json",
            "pyrightconfig.json"
        ]
    );
}

#[test]
fn declares_ts_exact_file_extends_before_json_and_directory_references_without_a_json_sibling() {
    let configuration = HashMap::from([
        (
            "tsconfig.json",
            "{\"extends\":\"./base\",\"references\":[{\"path\":\"./child\"}]}",
        ),
        ("base.json", "{\"compilerOptions\":{\"strict\":true}}"),
        ("child.json", "{\"extends\":\"./wrong\"}"),
        ("child/tsconfig.json", "{}"),
        ("package.json", "{\"name\":\"demo\"}"),
    ]);
    let provider = scip_typescript_provider(ScipOptions::default());
    assert_eq!(
        reads(
            &*provider,
            "child/a.ts",
            &["tsconfig.json", "child/a.ts"],
            &configuration
        ),
        [
            "tsconfig.json",
            "base",
            "base.json",
            "child/tsconfig.json",
            "child/package.json",
            "package.json",
        ]
    );
}

fn env(pairs: &[(&str, &str)]) -> Option<Env> {
    Some(
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect(),
    )
}

#[test]
fn declares_go_workspace_priority_workspace_vendor_metadata_and_ignored_member_modules() {
    let configuration = HashMap::from([
        ("app/go.mod", "module example.com/app\ngo 1.25\n"),
        ("go.work", "go 1.25\nuse (\n ./app\n ./ignored\n)\n"),
        ("vendor/modules.txt", "## workspace\n"),
        ("ignored/go.mod", "module example.com/ignored\ngo 1.25\n"),
    ]);
    let provider = scip_go_provider(ScipOptions {
        env: env(&[]),
        ..ScipOptions::default()
    });
    assert_eq!(
        reads(
            &*provider,
            "app/a.go",
            &["app/a.go", "app/go.mod"],
            &configuration
        ),
        [
            "app/go.mod",
            "app/go.work",
            "go.work",
            "go.work.sum",
            "vendor/modules.txt",
            "app/go.sum",
            "ignored/go.mod",
            "ignored/go.sum",
        ]
    );
}

#[test]
fn declares_go_persisted_flags_below_process_overrides_alternate_sums_and_overlay_backing_files() {
    let configuration = HashMap::from([
        (
            "config/go.env",
            "GOWORK=ignored/go.work\nGOFLAGS='-modfile=local config.mod' -overlay=overlay.json\n",
        ),
        (
            "app/go.mod",
            "module example.com/app\ngo 1.25\nreplace example.com/local => ../local\nreplace example.com/root => \"..\"\n",
        ),
        ("app/local config.mod", "module example.com/alternate\ngo 1.25\n"),
        ("app/overlay.json", "{\"Replace\":{\"a.go\":\"../backing/a.go\"}}"),
    ]);
    let provider = scip_go_provider(ScipOptions {
        env: env(&[("GOENV", "/repo/config/go.env"), ("GOWORK", "off")]),
        ..ScipOptions::default()
    });
    assert_eq!(
        reads(
            &*provider,
            "app/a.go",
            &["app/a.go", "app/go.mod"],
            &configuration
        ),
        [
            "config/go.env",
            "app/go.mod",
            "app/go.sum",
            "local/go.mod",
            "local/go.sum",
            "go.mod",
            "go.sum",
            "app/vendor/modules.txt",
            "app/local config.mod",
            "app/local config.sum",
            "app/overlay.json",
            "backing/a.go",
        ]
    );
}

#[test]
fn observes_creation_of_ancestor_python_json_config_ahead_of_root_toml() {
    let parent = make_dir(&[
        ("nested/a.py", "def value():\n    return 1\n"),
        (
            "nested/pyproject.toml",
            "[project]\nname = \"demo\"\n[tool.scip]\ninclude = [\".\"]\n",
        ),
    ]);
    let root = parent.join("nested");
    git(&root, &["init", "-q", "-b", "main"]);
    git(&root, &["add", "."]);
    git(&root, &["commit", "-qm", "initial"]);
    let providers = Some(vec![scip_python_provider(ScipOptions::default())]);
    let first = capture(&root, Some("auto"), &providers);
    write_files(
        parent.path(),
        &[("scip-pyrightconfig.json", "{\"include\":[\"nested\"]}\n")],
    );
    assert!(changed(&first));
    let again = capture(&root, Some("auto"), &providers);
    assert_ne!(again.fingerprint, first.fingerprint);
    assert_eq!(
        again
            .texts
            .get("../scip-pyrightconfig.json")
            .map(String::as_str),
        Some("{\"include\":[\"nested\"]}\n")
    );
}

#[test]
fn observes_a_directory_replaced_by_a_higher_priority_exact_ts_config_file() {
    let dir = make_repo(
        &[
            (".gitignore", "base\nbase.json\n"),
            ("a.ts", "export const value = 1;\n"),
            ("tsconfig.json", "{\"extends\":\"./base\"}"),
        ],
        true,
    );
    let root = dir.path();
    write_files(
        root,
        &[("base.json", "{\"compilerOptions\":{\"strict\":true}}")],
    );
    let providers = Some(vec![scip_typescript_provider(ScipOptions::default())]);
    let missing = capture(root, Some("auto"), &providers);
    fs::create_dir(Path::new(root).join("base")).unwrap();
    let first = capture(root, Some("auto"), &providers);
    assert!(changed(&missing));
    assert_ne!(first.fingerprint, missing.fingerprint);
    fs::remove_dir_all(Path::new(root).join("base")).unwrap();
    write_files(
        root,
        &[("base", "{\"compilerOptions\":{\"strict\":false}}")],
    );
    assert!(changed(&first));
    assert_ne!(
        capture(root, Some("auto"), &providers).fingerprint,
        first.fingerprint
    );
}

/// Runs only with `XPL_TEST_SCIP_PYTHON` set to a scip-python 0.6.6 executable, as in TypeScript.
#[test]
fn observes_ignored_scip_pyrightconfig_priority_with_the_real_pinned_python_tool() {
    let Ok(executable) = std::env::var("XPL_TEST_SCIP_PYTHON") else {
        eprintln!("skipped: XPL_TEST_SCIP_PYTHON is not set");
        return;
    };
    let process_env = xpl_indexer::scip::run::process_env();
    let cwd = std::env::current_dir().unwrap();
    let version = run_command(
        &executable,
        &["--version".to_string()],
        &xpl_indexer::scip::run::CommandOptions {
            signal: None,
            cwd: cwd.to_str().unwrap(),
            env: &process_env,
            timeout_ms: 30_000.0,
        },
    )
    .unwrap();
    assert_eq!(version.code, Some(0));
    assert_eq!(version.stdout.trim(), "0.6.6");
    let dir = make_repo(
        &[
            (
                ".gitignore",
                "scip-pyrightconfig.json\npyrightconfig.json\n",
            ),
            ("pyproject.toml", "[project]\nname = \"demo\"\n"),
            ("one/dep.py", "def helper():\n    return 1\n\nhelper()\n"),
            ("two/dep.py", "def helper():\n    return 2\n\nhelper()\n"),
        ],
        true,
    );
    let root = dir.path();
    write_files(
        root,
        &[
            ("scip-pyrightconfig.json", "{\"include\":[\"one\"]}\n"),
            ("pyrightconfig.json", "{\"include\":[\"two\"]}\n"),
        ],
    );
    let providers = Some(vec![scip_python_provider(ScipOptions {
        run: Some(Arc::new(move |_command, args, options| {
            run_command(&executable, &args[2..], options)
        })),
        ..ScipOptions::default()
    })]);
    let calls = |index: &SymbolIndex| -> Vec<(String, String)> {
        index
            .refs
            .iter()
            .filter(|r| r.kind.as_str() == "call")
            .map(|r| (r.to.clone(), r.resolution.as_str().to_string()))
            .collect()
    };
    let pair = |to: &str, resolution: &str| (to.to_string(), resolution.to_string());
    let first = capture(root, Some("require"), &providers);
    let initial = build(root, "require", &providers, None);
    assert_eq!(
        calls(&initial.index),
        [
            pair("one/dep.py#helper", "precise"),
            pair("two/dep.py#helper", "heuristic")
        ]
    );
    write_files(
        root,
        &[("scip-pyrightconfig.json", "{\"include\":[\"two\"]}\n")],
    );
    let clean = build(root, "require", &providers, None);
    assert_eq!(
        calls(&clean.index),
        [
            pair("one/dep.py#helper", "heuristic"),
            pair("two/dep.py#helper", "precise")
        ]
    );
    assert!(changed(&first));
    let again = capture(root, Some("require"), &providers);
    assert_ne!(again.fingerprint, first.fingerprint);
    assert_eq!(
        to_json(&build(root, "require", &providers, Some(&again)).index),
        to_json(&clean.index)
    );
    fs::remove_file(Path::new(root).join("scip-pyrightconfig.json")).unwrap();
    let fallback = capture(root, Some("require"), &providers);
    write_files(
        root,
        &[("scip-pyrightconfig.json", "{\"include\":[\"one\"]}\n")],
    );
    assert!(changed(&fallback));
}

/// `it.each(...)("observes ignored $name inputs declared by the enabled provider")`.
fn observes_ignored_inputs(
    files: &[(&str, &str)],
    configuration: &[(&str, &str)],
    edit: &str,
    provider: fn(ScipOptions) -> Arc<dyn IndexProvider>,
) {
    let ignore = configuration
        .iter()
        .map(|(path, _)| *path)
        .collect::<Vec<_>>()
        .join("\n")
        + "\n";
    let mut all: Vec<(&str, &str)> = files.to_vec();
    all.push((".gitignore", &ignore));
    let dir = make_repo(&all, true);
    let root = dir.path();
    write_files(root, configuration);
    let runs = Arc::new(AtomicUsize::new(0));
    let counted = runs.clone();
    let providers = Some(vec![provider(ScipOptions {
        run: Some(Arc::new(move |_, _, _| {
            counted.fetch_add(1, Ordering::SeqCst);
            Err(Error::new("capture ran a semantic tool"))
        })),
        ..ScipOptions::default()
    })]);
    let first = capture(root, Some("auto"), &providers);
    write_files(root, &[(edit, "changed\n")]);
    assert!(changed(&first));
    assert_ne!(
        capture(root, Some("auto"), &providers).fingerprint,
        first.fingerprint
    );
    assert_eq!(runs.load(Ordering::SeqCst), 0);
}

#[test]
fn observes_ignored_typescript_referenced_config_chain_inputs_declared_by_the_enabled_provider() {
    observes_ignored_inputs(
        &[
            ("a.ts", "export const value = 1;\n"),
            (
                "tsconfig.json",
                "{\"references\":[{\"path\":\"./project\"}]}",
            ),
        ],
        &[
            (
                "project/tsconfig.json",
                "{\"extends\":\"../semantic.settings\"}",
            ),
            (
                "semantic.settings",
                "{\"compilerOptions\":{\"strict\":true}}",
            ),
        ],
        "semantic.settings",
        scip_typescript_provider,
    );
}

#[test]
fn observes_ignored_go_module_sums_inputs_declared_by_the_enabled_provider() {
    observes_ignored_inputs(
        &[
            ("a.go", "package demo\n"),
            ("go.mod", "module example.com/demo\ngo 1.25\n"),
        ],
        &[("go.sum", "example.com/dependency v1.0.0 h1:first\n")],
        "go.sum",
        scip_go_provider,
    );
}

fn python_configuration_without_running_tools(precise: &str) {
    let dir = make_repo(
        &[
            (".gitignore", "pyproject.toml\nsetup.cfg\n"),
            ("a.py", "def value():\n    return 1\n"),
        ],
        true,
    );
    let root = dir.path();
    write_files(
        root,
        &[("pyproject.toml", "[project]\nname = \"correct-project\"\n")],
    );
    let names = Arc::new(Mutex::new(Vec::<String>::new()));
    let seen = names.clone();
    let providers = Some(vec![scip_python_provider(ScipOptions {
        run: Some(Arc::new(move |_command, args, _options| {
            let at = |flag: &str| &args[args.iter().position(|a| a == flag).unwrap() + 1];
            seen.lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(at("--project-name").clone());
            fs::write(
                at("--output"),
                encode_index(&IndexSpec {
                    tool: Some(("scip-python".to_string(), "0.6.6".to_string())),
                    documents: vec![DocumentSpec {
                        path: "a.py".to_string(),
                        ..DocumentSpec::default()
                    }],
                    ..IndexSpec::default()
                }),
            )
            .unwrap();
            Ok(CommandResult {
                code: Some(0),
                stdout: String::new(),
                stderr: String::new(),
                timed_out: false,
            })
        })),
        ..ScipOptions::default()
    })]);
    let names = || names.lock().unwrap_or_else(PoisonError::into_inner).clone();
    let off = capture(root, Some("off"), &providers);
    let first = capture(root, Some(precise), &providers);
    assert!(names().is_empty());
    let clean = build(root, precise, &providers, None);
    let captured = build(root, precise, &providers, Some(&first));
    assert_eq!(names(), ["correct-project", "correct-project"]);
    assert_eq!(to_json(&captured.index), to_json(&clean.index));
    write_files(
        root,
        &[("pyproject.toml", "[project]\nname = \"changed-project\"\n")],
    );
    assert!(changed(&first));
    assert!(!changed(&off));
    let edited = capture(root, Some(precise), &providers);
    assert_ne!(edited.fingerprint, first.fingerprint);
    build(root, precise, &providers, Some(&edited));
    build(root, precise, &providers, Some(&first));
    assert_eq!(
        names(),
        [
            "correct-project",
            "correct-project",
            "changed-project",
            "correct-project"
        ]
    );
    assert_eq!(
        capture(root, Some("off"), &providers).fingerprint,
        off.fingerprint
    );
    fs::remove_file(Path::new(root).join("pyproject.toml")).unwrap();
    write_files(
        root,
        &[("setup.cfg", "[metadata]\nname = fallback-project\n")],
    );
    let fallback = capture(root, Some(precise), &providers);
    build(root, precise, &providers, Some(&fallback));
    assert_eq!(names().last().map(String::as_str), Some("fallback-project"));
    write_files(
        root,
        &[("pyproject.toml", "[project]\nname = \"restored-project\"\n")],
    );
    assert!(changed(&fallback));
}

#[test]
fn captures_ignored_python_semantic_configuration_without_running_tools_in_auto_mode() {
    python_configuration_without_running_tools("auto");
}

#[test]
fn captures_ignored_python_semantic_configuration_without_running_tools_in_require_mode() {
    python_configuration_without_running_tools("require");
}

#[test]
fn observes_staging_cleanliness_when_source_contents_and_head_stay_unchanged() {
    let dir = make_repo(&[("a.ts", "export const a = 1;\n")], true);
    let root = dir.path();
    write_files(root, &[("a.ts", "export const a = 2;\n")]);
    git(root, &["add", "a.ts"]);
    write_files(root, &[("a.ts", "export const a = 1;\n")]);
    let staged = capture(root, None, &None);
    let staged_index = build(root, "off", &None, Some(&staged)).index;
    assert!(
        staged_index.commit.starts_with("wt-"),
        "{}",
        staged_index.commit
    );
    git(root, &["reset", "-q", "HEAD", "--", "a.ts"]);
    let clean = capture(root, None, &None);
    assert_ne!(clean.fingerprint, staged.fingerprint);
    assert_eq!(
        build(root, "off", &None, Some(&staged)).index.commit,
        staged_index.commit
    );
    assert_eq!(
        to_json(&build(root, "off", &None, Some(&clean)).index),
        to_json(&build(root, "off", &None, None).index)
    );
    assert_eq!(
        build(root, "off", &None, Some(&clean)).index.commit,
        git(root, &["rev-parse", "HEAD"])[..7]
    );
}

fn resolver_reads_of_ignored_extended_config(base: &str) {
    let ignore = format!("tsconfig.json\n{base}\n");
    let dir = make_repo(
        &[
            (".gitignore", ignore.as_str()),
            (
                "run.ts",
                "import { value } from 'chosen'; export const run = value;\n",
            ),
            ("one.ts", "export const value = 1;\n"),
            ("two.ts", "export const value = 2;\n"),
        ],
        true,
    );
    let root = dir.path();
    let tsconfig = json!({ "extends": format!("./{base}") }).to_string();
    write_files(
        root,
        &[
            ("tsconfig.json", tsconfig.as_str()),
            (
                base,
                "{\"compilerOptions\":{\"baseUrl\":\".\",\"paths\":{\"chosen\":[\"one.ts\"]}}}",
            ),
        ],
    );
    let first = capture(root, None, &None);
    let captured = build(root, "off", &None, Some(&first));
    assert_eq!(
        import_targets(&build(root, "off", &None, None).index),
        ["one.ts#value"]
    );
    assert_eq!(import_targets(&captured.index), ["one.ts#value"]);
    write_files(
        root,
        &[(
            base,
            "{\"compilerOptions\":{\"baseUrl\":\".\",\"paths\":{\"chosen\":[\"two.ts\"]}}}",
        )],
    );
    let edited = capture(root, None, &None);
    assert_ne!(edited.fingerprint, first.fingerprint);
    assert_eq!(
        import_targets(&build(root, "off", &None, Some(&edited)).index),
        ["two.ts#value"]
    );
    assert_eq!(
        import_targets(&build(root, "off", &None, Some(&first)).index),
        ["one.ts#value"]
    );
}

#[test]
fn captures_resolver_reads_of_ignored_extended_config_base_jsonc() {
    resolver_reads_of_ignored_extended_config("base.jsonc");
}

#[test]
fn captures_resolver_reads_of_ignored_extended_config_base_resolver_settings() {
    resolver_reads_of_ignored_extended_config("base.resolver-settings");
}

#[test]
fn matches_a_clean_build_after_additions_deletions_renames_and_ignored_resolver_config_edits() {
    let dir = make_repo(
        &[
            (".gitignore", "tsconfig.json\nextra.json\n"),
            (
                "src/run.ts",
                "import { value } from 'chosen';\nexport const run = value;\n",
            ),
            ("src/one.ts", "export const value = 1;\n"),
            ("src/two.ts", "export const value = 2;\n"),
            ("gone.ts", "export const gone = 0;\n"),
        ],
        true,
    );
    let root = dir.path();
    write_files(
        root,
        &[
            ("tsconfig.json", "{\"extends\":\"./extra.json\"}"),
            (
                "extra.json",
                "{\"compilerOptions\":{\"baseUrl\":\".\",\"paths\":{\"chosen\":[\"src/one.ts\"]}}}",
            ),
        ],
    );
    let initial = capture(root, None, &None);
    let frozen = build(root, "off", &None, Some(&initial));
    assert_eq!(import_targets(&frozen.index), ["src/one.ts#value"]);
    write_files(
        root,
        &[
            (
                "extra.json",
                "{\"compilerOptions\":{\"baseUrl\":\".\",\"paths\":{\"chosen\":[\"src/two.ts\"]}}}",
            ),
            ("added.ts", "export const added = 3;\n"),
        ],
    );
    fs::remove_file(Path::new(root).join("gone.ts")).unwrap();
    fs::rename(
        Path::new(root).join("src/one.ts"),
        Path::new(root).join("src/renamed.ts"),
    )
    .unwrap();
    let current = capture(root, None, &None);
    assert_ne!(current.fingerprint, initial.fingerprint);
    // The build reads the captured config, even when the live ignored config changes afterward.
    let old = build(root, "off", &None, Some(&initial));
    assert_eq!(to_json(&old.index.files), to_json(&frozen.index.files));
    assert_eq!(to_json(&old.index.refs), to_json(&frozen.index.refs));
    let captured = build(root, "off", &None, Some(&current));
    let clean = build(root, "off", &None, None);
    assert_eq!(to_json(&captured.index), to_json(&clean.index));
    assert_eq!(
        captured
            .index
            .files
            .iter()
            .map(|f| f.path.as_str())
            .collect::<Vec<_>>(),
        [
            ".gitignore",
            "added.ts",
            "src/renamed.ts",
            "src/run.ts",
            "src/two.ts"
        ]
    );
    assert_eq!(import_targets(&captured.index), ["src/two.ts#value"]);
}

#[test]
fn detects_a_changed_and_restored_input_and_observes_supplied_provider_inputs() {
    let dir = make_repo(
        &[
            ("a.ts", "export const a = 1;\n"),
            (".gitignore", "provider/\n"),
        ],
        true,
    );
    let root = dir.path();
    write_files(root, &[("provider/index.scip", "first")]);
    let input_paths = [dir.join("provider/index.scip")];
    let capture = || {
        capture_index_inputs(CaptureOptions {
            root,
            input_paths: &input_paths,
            ..CaptureOptions::default()
        })
        .unwrap()
    };
    let first = capture();
    write_files(root, &[("a.ts", "export const a = 2;\n")]);
    write_files(root, &[("a.ts", "export const a = 1;\n")]);
    let restored = capture();
    assert_eq!(restored.fingerprint, first.fingerprint);
    assert_ne!(restored.revision, first.revision);
    write_files(root, &[("provider/index.scip", "second")]);
    assert_ne!(capture().fingerprint, first.fingerprint);
}
