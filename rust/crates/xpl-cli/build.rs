//! What `packages/cli/build.ts` copies into `dist/`, compiled into the binary (PORTING.md, "What the binary
//! carries"):
//!
//!   the version         `version` of packages/cli/package.json
//!   the viewer page     packages/viewer/dist/index.html (made by `npm run build`), as `viewer.html`
//!   the product skill   skill/code-explainer/**, as `skill/code-explainer/**`
//!   the inventory       the SHA-256 of each of those files, as `integrity.json` has them
//!
//! It writes `$OUT_DIR/embedded_files.rs`, which `src/embedded.rs` includes.
//!
//! Environment:
//!   XPL_BUILD_VIEWER_HTML=<file>   the viewer page to embed, in place of packages/viewer/dist/index.html
//!   XPL_BUILD_WITHOUT_VIEWER=1     build without a viewer page; `view` and `bundle` then need XPL_VIEWER_HTML
//!
//! A release build fails when the viewer page is missing. A debug build (`cargo build`, `cargo test`) goes
//! on without it and says so, so that the tests run on a clone where Node never ran.

use std::env;
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

fn sha256(bytes: &[u8]) -> String {
    let mut hex = String::new();
    for byte in Sha256::digest(bytes) {
        let _ = write!(hex, "{byte:02x}");
    }
    hex
}

/// Every file under `dir`, as paths relative to it with `/`, sorted.
fn files_under(dir: &Path) -> Vec<String> {
    fn walk(dir: &Path, prefix: &str, out: &mut Vec<String>) {
        let entries = fs::read_dir(dir)
            .unwrap_or_else(|error| panic!("xpl-cli: cannot read {}: {error}", dir.display()));
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let path = entry.path();
            if path.is_dir() {
                walk(&path, &format!("{prefix}{name}/"), out);
            } else {
                out.push(format!("{prefix}{name}"));
            }
        }
    }
    let mut out = Vec::new();
    walk(dir, "", &mut out);
    out.sort();
    out
}

fn main() {
    let manifest = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("cargo sets it"));
    let repo = manifest.join("../../..");
    let repo = repo.canonicalize().unwrap_or(repo);
    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("cargo sets it"));
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=XPL_BUILD_VIEWER_HTML");
    println!("cargo:rerun-if-env-changed=XPL_BUILD_WITHOUT_VIEWER");

    // The version.
    let package_json = repo.join("packages/cli/package.json");
    println!("cargo:rerun-if-changed={}", package_json.display());
    let package: serde_json::Value = fs::read_to_string(&package_json)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_else(|| panic!("xpl-cli: cannot read {}", package_json.display()));
    let version = package["version"]
        .as_str()
        .unwrap_or_else(|| panic!("xpl-cli: {} has no version", package_json.display()));
    println!("cargo:rustc-env=XPL_VERSION={version}");

    // (served path, file on disk), in the order of the inventory
    let mut files: Vec<(String, PathBuf)> = Vec::new();

    // The product skill.
    let skill = repo.join("skill/code-explainer");
    println!("cargo:rerun-if-changed={}", skill.display());
    for file in files_under(&skill) {
        files.push((format!("skill/code-explainer/{file}"), skill.join(&file)));
    }

    // The viewer page.
    let without_viewer = env::var("XPL_BUILD_WITHOUT_VIEWER").is_ok_and(|value| value == "1");
    let built = repo.join("packages/viewer/dist/index.html");
    let viewer = match env::var("XPL_BUILD_VIEWER_HTML") {
        Ok(path) if !path.is_empty() => PathBuf::from(path),
        _ => built,
    };
    if without_viewer {
        // nothing to embed, nothing to watch
    } else if viewer.is_file() {
        println!("cargo:rerun-if-changed={}", viewer.display());
        files.push(("viewer.html".to_string(), viewer));
    } else {
        // Watch the closest folder that exists, so the page is picked up once it is built. (A path that
        // does not exist would make cargo run this script on every build.)
        let mut watched = viewer.as_path();
        while !watched.exists() {
            match watched.parent() {
                Some(parent) => watched = parent,
                None => break,
            }
        }
        if watched.parent().is_some() {
            println!("cargo:rerun-if-changed={}", watched.display());
        }
        let how = "build the viewer first: npm run build (in the repository root). \
                   Or set XPL_BUILD_VIEWER_HTML=<file> to embed a page built elsewhere, \
                   or XPL_BUILD_WITHOUT_VIEWER=1 to build an xpl that needs XPL_VIEWER_HTML at run time";
        if env::var("PROFILE").is_ok_and(|profile| profile == "release") {
            panic!(
                "xpl-cli: the viewer page {} does not exist: {how}.",
                viewer.display()
            );
        }
        println!(
            "cargo:warning=no viewer page at {}: this debug build has none inside (view and bundle need XPL_VIEWER_HTML). To embed it, {how}.",
            viewer.display()
        );
    }
    files.sort_by(|a, b| a.0.cmp(&b.0));

    let mut code = String::from("pub(crate) static FILES: &[EmbeddedFile] = &[\n");
    for (served, path) in &files {
        let bytes = fs::read(path)
            .unwrap_or_else(|error| panic!("xpl-cli: cannot read {}: {error}", path.display()));
        let _ = writeln!(
            code,
            "    EmbeddedFile {{ path: {served:?}, sha256: {:?}, bytes: include_bytes!({:?}) }},",
            sha256(&bytes),
            path.to_string_lossy()
        );
    }
    code.push_str("];\n");
    let generated = out_dir.join("embedded_files.rs");
    // keep the file as it is when nothing changed, so rustc has nothing to do
    if fs::read_to_string(&generated).ok().as_deref() != Some(code.as_str()) {
        fs::write(&generated, code).expect("write to OUT_DIR");
    }
}
