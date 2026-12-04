//! Port of `packages/cli/test/stage.test.ts`. `xpl new` and `xpl apply` are not ported yet: the guide is made
//! and edited with the TypeScript CLI (`xpl_ts`). `run` with an `out` hook is `run_on_big_stack` with an `Io` whose
//! `out` does the same.

mod common;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::sync::{Arc, Mutex};

use common::{
    bundle_of, invoke, make_temp_dir, read_json, write_file, write_viewer_stub, xpl, xpl_ts,
    xpl_ts_with, Invocation, InvokeOptions,
};
use serde_json::{json, Value};
use xpl_cli::cli::run_on_big_stack;
use xpl_cli::context::{process_env, Io};

struct Guide {
    root: String,
    dir: String,
    viewer: String,
}

/// `afterEach`: the version folders are read-only; make them removable again.
impl Drop for Guide {
    fn drop(&mut self) {
        if let Ok(entries) = fs::read_dir(&self.dir) {
            for entry in entries.flatten() {
                if entry.file_name().to_string_lossy().starts_with("version-") {
                    let _ = fs::set_permissions(entry.path(), fs::Permissions::from_mode(0o700));
                }
            }
        }
    }
}

fn apply_ts(root: &str, patch: &Value) -> Invocation {
    xpl_ts_with(root, &["apply", "demo", "-"], Some(&patch.to_string()))
}

fn guide() -> Guide {
    let root = make_temp_dir();
    write_file(&root, "app.ts", "export function app() { return 1; }\n");
    write_file(&root, "other.ts", "export const other = 2;\n");
    assert_eq!(xpl(&root, &["index", "--precise", "off"]).code, 0);
    assert_eq!(
        xpl_ts(&root, &["new", "demo", "--title", "Application"]).code,
        0
    );
    let applied = apply_ts(
        &root,
        &json!({
            "nodes": [{
                "id": "file:app.ts",
                "summary": "Exports a function that returns one.",
                "anchors": [{ "file": "app.ts", "symbol": "app", "role": "definition" }],
            }],
            "views": [{
                "id": "view:app",
                "type": "graph",
                "title": "Application",
                "include": ["file:app.ts"],
                "stubs": { "mode": "none" },
            }],
        }),
    );
    assert_eq!(applied.code, 0, "{}", applied.err);
    let dir = format!("{}/staged", make_temp_dir());
    Guide {
        root,
        dir,
        viewer: write_viewer_stub(),
    }
}

impl Guide {
    fn stage(&self, more: &[&str]) -> Invocation {
        self.stage_with(more, &[("XPL_VIEWER_HTML", &self.viewer)])
    }

    fn stage_with(&self, more: &[&str], env: &[(&str, &str)]) -> Invocation {
        let argv = [&["stage", "demo", "--dir", &self.dir][..], more].concat();
        invoke(
            &argv,
            InvokeOptions {
                cwd: Some(self.root.clone()),
                env: env
                    .iter()
                    .map(|(name, value)| (name.to_string(), Some(value.to_string())))
                    .collect(),
                ..InvokeOptions::default()
            },
        )
    }

    /// `run(["stage", "demo", "--dir", dir], { out })`: `out` sees every printed text; the errors are returned.
    fn run_hooked(
        &self,
        extra: &[(&str, &str)],
        out: impl Fn(&str) + Send + Sync + 'static,
    ) -> (i32, String) {
        let errors = Arc::new(Mutex::new(Vec::<String>::new()));
        let sink = Arc::clone(&errors);
        let mut io = Io::new(out, move |text: &str| {
            sink.lock().expect("errors").push(text.to_string())
        });
        io.cwd = Some(self.root.clone());
        let mut env = process_env();
        env.insert("XPL_VIEWER_HTML".to_string(), self.viewer.clone());
        for (name, value) in extra {
            env.insert(name.to_string(), value.to_string());
        }
        io.env = Some(env);
        let argv = ["stage", "demo", "--dir", &self.dir]
            .map(str::to_string)
            .to_vec();
        let code =
            run_on_big_stack(argv, io).unwrap_or_else(|panic| std::panic::resume_unwind(panic));
        let errors = errors.lock().expect("errors").join("\n");
        (code, errors)
    }
}

fn link(path: &str) -> String {
    fs::read_link(path)
        .expect("a link")
        .to_string_lossy()
        .into_owned()
}

fn sorted_names(dir: &str) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .expect("a folder")
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

fn parsed(result: &Invocation) -> Value {
    serde_json::from_str(&result.out)
        .unwrap_or_else(|error| panic!("not JSON ({error}): {}\n{}", result.out, result.err))
}

fn page(path: &str) -> serde_json::Map<String, Value> {
    bundle_of(&fs::read_to_string(path).expect("a page"))
}

#[test]
fn previews_the_included_source_without_creating_storage_then_stages_an_immutable_ready_version() {
    let f = guide();
    let preview = f.stage(&["--preview", "--json"]);
    assert_eq!(preview.code, 0, "{}", preview.out);
    assert_eq!(
        parsed(&preview)["includedSource"],
        json!({ "head": ["app.ts"], "base": [] })
    );
    assert!(!std::path::Path::new(&f.dir).exists());
    let staged = f.stage(&["--json"]);
    assert_eq!(staged.code, 0, "{}", staged.out);
    let output = parsed(&staged);
    assert_eq!(
        link(&format!("{}/current", f.dir)),
        output["version"].as_str().unwrap()
    );
    let manifest = read_json(&f.dir, "current/manifest.json");
    let bundle = page(&format!("{}/current/index.html", f.dir));
    assert_eq!(manifest["readiness"]["ready"], json!(true));
    assert_eq!(
        manifest["identity"],
        bundle["exportInfo"]["report"]["identity"]
    );
    assert_eq!(
        manifest["includedSource"],
        json!({ "head": ["app.ts"], "base": [] })
    );
    assert_eq!(manifest["review"]["status"], json!("unchecked"));
    assert!(bundle.get("server").is_none());
    assert_eq!(
        bundle["publication"]["current"]["version"],
        output["version"]
    );
    assert_eq!(
        bundle["publication"]["current"]["identity"],
        manifest["identity"]
    );
    assert_eq!(bundle["publication"]["previous"], json!([]));
    assert_eq!(
        bundle["files"],
        json!({ "app.ts": "export function app() { return 1; }\n" })
    );
    let version = output["version"].as_str().unwrap();
    let mode = fs::metadata(format!("{}/{version}/manifest.json", f.dir))
        .expect("a manifest")
        .permissions()
        .mode();
    assert_eq!(mode & 0o222, 0);
}

#[test]
fn retains_prior_version_bytes_when_promoting_another_ready_version() {
    let f = guide();
    let first = f.stage(&["--json"]);
    assert_eq!(first.code, 0, "{}", first.out);
    let old = parsed(&first);
    let old_dir = old["directory"].as_str().unwrap();
    let html = fs::read(format!("{old_dir}/index.html")).expect("a page");
    let manifest = fs::read(format!("{old_dir}/manifest.json")).expect("a manifest");
    assert_eq!(
        apply_ts(&f.root, &json!({ "title": "A revised application" })).code,
        0
    );
    let next = f.stage(&["--files", "all", "--json"]);
    assert_eq!(next.code, 0, "{}", next.out);
    let output = parsed(&next);
    assert_ne!(output["version"], old["version"]);
    let published = page(&format!("{}/current/index.html", f.dir))["publication"].clone();
    let previous: Vec<&Value> = published["previous"].as_array().unwrap().iter().collect();
    assert_eq!(
        previous
            .iter()
            .map(|entry| &entry["version"])
            .collect::<Vec<_>>(),
        [&old["version"]]
    );
    assert_eq!(
        previous[0]["includedSource"],
        json!({ "head": ["app.ts"], "base": [] })
    );
    assert_eq!(previous[0]["review"]["status"], json!("unchecked"));
    assert_eq!(
        link(&format!("{}/current", f.dir)),
        output["version"].as_str().unwrap()
    );
    assert_eq!(
        output["includedSource"],
        json!({ "head": ["app.ts", "other.ts"], "base": [] })
    );
    assert_eq!(
        page(&format!("{}/current/index.html", f.dir))["explainer"]["title"],
        json!("A revised application")
    );
    assert_eq!(fs::read(format!("{old_dir}/index.html")).unwrap(), html);
    assert_eq!(
        fs::read(format!("{old_dir}/manifest.json")).unwrap(),
        manifest
    );
}

/// `it.each(["changed", "added", "deleted", "guide"])`.
fn refuses_inputs_at_the_final_readiness_check(change: &'static str) {
    let f = guide();
    let first = f.stage(&[]);
    assert_eq!(first.code, 0, "{}", first.err);
    let old = link(&format!("{}/current", f.dir));
    let html = fs::read(format!("{}/current/index.html", f.dir)).expect("a page");
    let saw_staged = Arc::new(Mutex::new(false));
    let held_lock = Arc::new(Mutex::new(false));
    let (seen, held) = (Arc::clone(&saw_staged), Arc::clone(&held_lock));
    let (root, dir) = (f.root.clone(), f.dir.clone());
    let (code, errors) = f.run_hooked(&[("XPL_SKIP_STALE_CHECK", "1")], move |text| {
        if !text.starts_with("Staged ") {
            return;
        }
        *seen.lock().unwrap() = true;
        *held.lock().unwrap() = std::path::Path::new(&format!("{dir}/current.lock")).exists();
        let directory = text.split(' ').nth(1).unwrap().replacen(';', "", 1);
        assert!(std::path::Path::new(&format!("{dir}/{directory}/index.html")).exists());
        match change {
            "changed" => {
                write_file(&root, "app.ts", "export function app() { return 99; }\n");
            }
            "added" => {
                write_file(&root, "added.ts", "export const added = 3;\n");
            }
            "deleted" => fs::remove_file(format!("{root}/other.ts")).unwrap(),
            _ => {
                let mut guide = read_json(&root, ".explainer/demo.explainer.json");
                guide["title"] = json!("A concurrent author save");
                write_file(&root, ".explainer/demo.explainer.json", &guide.to_string());
            }
        }
    });
    assert!(*saw_staged.lock().unwrap());
    assert!(*held_lock.lock().unwrap());
    assert_eq!(code, 1, "{errors}");
    assert!(
        errors.contains("previous current version retained"),
        "{errors}"
    );
    let reason = if change == "guide" {
        "changed during staging"
    } else {
        "stale-index"
    };
    assert!(errors.contains(reason), "{errors}");
    assert_eq!(link(&format!("{}/current", f.dir)), old);
    assert_eq!(
        fs::read(format!("{}/current/index.html", f.dir)).unwrap(),
        html
    );
    let mut expected = vec!["current".to_string(), old];
    expected.sort();
    assert_eq!(sorted_names(&f.dir), expected);
}

#[test]
fn refuses_changed_inputs_at_the_final_readiness_check_and_keeps_current_untouched() {
    refuses_inputs_at_the_final_readiness_check("changed");
}

#[test]
fn refuses_added_inputs_at_the_final_readiness_check_and_keeps_current_untouched() {
    refuses_inputs_at_the_final_readiness_check("added");
}

#[test]
fn refuses_deleted_inputs_at_the_final_readiness_check_and_keeps_current_untouched() {
    refuses_inputs_at_the_final_readiness_check("deleted");
}

#[test]
fn refuses_guide_inputs_at_the_final_readiness_check_and_keeps_current_untouched() {
    refuses_inputs_at_the_final_readiness_check("guide");
}

fn finding_codes(result: &Invocation) -> Vec<String> {
    parsed(result)["readiness"]["findings"]
        .as_array()
        .expect("findings")
        .iter()
        .map(|finding| finding["code"].as_str().unwrap_or_default().to_string())
        .collect()
}

#[test]
fn refuses_unfinished_content_and_optional_review_policy_before_creating_storage() {
    let f = guide();
    let review = f.stage(&["--require-review", "--json"]);
    assert_eq!(review.code, 1, "{}", review.out);
    assert!(finding_codes(&review).contains(&"review-required".to_string()));
    assert!(!std::path::Path::new(&f.dir).exists());
    let applied = apply_ts(
        &f.root,
        &json!({ "nodes": [{ "id": "file:app.ts", "summary": "TODO: explain this function" }] }),
    );
    assert_eq!(applied.code, 0, "{}", applied.err);
    let unfinished = f.stage(&["--json"]);
    assert_eq!(unfinished.code, 1, "{}", unfinished.out);
    assert!(finding_codes(&unfinished).contains(&"todo-left".to_string()));
    assert!(!std::path::Path::new(&f.dir).exists());
}

#[test]
fn keeps_current_when_rendering_fails_after_a_ready_preview() {
    let f = guide();
    let first = f.stage(&[]);
    assert_eq!(first.code, 0, "{}", first.err);
    let old = link(&format!("{}/current", f.dir));
    let html = fs::read(format!("{}/current/index.html", f.dir)).expect("a page");
    let missing = format!("{}/missing-viewer.html", f.root);
    let failed = f.stage_with(&["--json"], &[("XPL_VIEWER_HTML", &missing)]);
    assert_eq!(failed.code, 1, "{}", failed.out);
    let error = parsed(&failed)["error"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    assert!(
        error.contains("previous current version retained"),
        "{error}"
    );
    assert!(error.contains("XPL_VIEWER_HTML"), "{error}");
    assert_eq!(link(&format!("{}/current", f.dir)), old);
    assert_eq!(
        fs::read(format!("{}/current/index.html", f.dir)).unwrap(),
        html
    );
    let mut expected = vec!["current".to_string(), old];
    expected.sort();
    assert_eq!(sorted_names(&f.dir), expected);
}

#[test]
fn reports_a_completed_promotion_with_a_warning_if_releasing_its_lock_fails() {
    let f = guide();
    let first = f.stage(&[]);
    assert_eq!(first.code, 0, "{}", first.err);
    let old = link(&format!("{}/current", f.dir));
    let dir = f.dir.clone();
    let (code, warnings) = f.run_hooked(&[], move |text| {
        if text.starts_with("Staged ") {
            write_file(
                &format!("{dir}/current.lock"),
                "unexpected",
                "blocks directory removal",
            );
        }
    });
    assert_eq!(code, 0, "{warnings}");
    assert_ne!(link(&format!("{}/current", f.dir)), old);
    assert_eq!(
        read_json(&f.dir, "current/manifest.json")["readiness"]["ready"],
        json!(true)
    );
    assert!(
        warnings.contains("promoted, but could not release"),
        "{warnings}"
    );
    fs::remove_dir_all(format!("{}/current.lock", f.dir)).expect("the lock goes");
}

#[test]
fn refuses_direct_and_symlinked_storage_inside_the_source_checkout_before_writing() {
    let f = guide();
    let alias = format!("{}/alias", make_temp_dir());
    std::os::unix::fs::symlink(&f.root, &alias).expect("a link");
    for dir in [format!("{}/staged", f.root), format!("{alias}/staged")] {
        let result = invoke(
            &["stage", "demo", "--dir", &dir, "--json"],
            InvokeOptions {
                cwd: Some(f.root.clone()),
                env: vec![("XPL_VIEWER_HTML".to_string(), Some(f.viewer.clone()))],
                ..InvokeOptions::default()
            },
        );
        assert_eq!(result.code, 1, "{}", result.out);
        let error = parsed(&result)["error"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        assert!(error.contains("inside the developer checkout"), "{error}");
        assert!(!std::path::Path::new(&dir).exists());
    }
}

#[test]
fn serializes_concurrent_staging_and_exposes_complete_retained_versions() {
    let f = guide();
    let results: Vec<Invocation> = std::thread::scope(|scope| {
        let runs: Vec<_> = ["referenced", "all"]
            .map(|files| scope.spawn(|| f.stage(&["--files", files, "--json"])))
            .into_iter()
            .collect();
        runs.into_iter()
            .map(|run| run.join().expect("a run"))
            .collect()
    });
    for result in &results {
        assert_eq!(result.code, 0, "{}", result.out);
    }
    let versions: Vec<String> = results
        .iter()
        .map(|result| parsed(result)["version"].as_str().unwrap().to_string())
        .collect();
    assert_ne!(versions[0], versions[1]);
    assert!(versions.contains(&link(&format!("{}/current", f.dir))));
    let mut expected = vec!["current".to_string()];
    expected.extend(versions.iter().cloned());
    expected.sort();
    assert_eq!(sorted_names(&f.dir), expected);
    for version in &versions {
        let manifest = read_json(&f.dir, &format!("{version}/manifest.json"));
        assert_eq!(manifest["version"], json!(version));
        assert_eq!(manifest["readiness"]["ready"], json!(true));
        let html = page(&format!("{}/{version}/index.html", f.dir));
        let mut files: Vec<&String> = html["files"].as_object().unwrap().keys().collect();
        files.sort();
        let head: Vec<&str> = manifest["includedSource"]["head"]
            .as_array()
            .unwrap()
            .iter()
            .map(|file| file.as_str().unwrap())
            .collect();
        assert_eq!(files, head);
    }
}
