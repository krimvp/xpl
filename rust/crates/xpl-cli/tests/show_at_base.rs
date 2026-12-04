//! Port of the tests of `packages/cli/test/change.test.ts` ("base anchors through the CLI") that are about
//! `show --at base`. The rest of that file comes with `xpl change`, `apply`, `anchors` and `validate`.
//!
//! The index, the guide and its change record are made by the TypeScript CLI until `xpl index`, `new` and
//! `change` are ported (`common::build_index`, `common::xpl_ts`).

mod common;

use std::sync::LazyLock;

use common::{clone_dir, git, index_dir, lines, make_temp_dir_named, write_file, xpl, xpl_ts};

const APP_V1: &str = r#"class App:
    def __init__(self, name):
        self.name = name

    def __call__(self, scope):
        return self.handle(scope)

    def handle(self, scope):
        return "old"


def make_app():
    return App("demo")
"#;

const APP_V2: &str = r#"import os


class App:
    def __init__(self, name):
        self.name = name

    def __call__(self, scope):
        return self.handle(scope)

    def handle(self, scope):
        if scope:
            return helper(scope)
        return "new"


def helper(scope):
    return os.fspath(scope)


def make_app():
    return App("demo")
"#;

const SERVER: &str = r#"from app import App, make_app


def serve():
    app = make_app()
    return app({})


def build():
    return App("x")
"#;

const TEST_V1: &str = r#"from app import App


def test_app():
    assert App("t")({}) == "old"
"#;

const TEST_V2: &str = r#"from app import App, helper


def test_app():
    assert App("t")({}) == "new"


def test_helper():
    assert helper("p") == "p"
"#;

/// `xpl <argv>` by the TypeScript CLI, which must succeed.
fn ts_ok(dir: &str, argv: &[&str]) {
    let result = xpl_ts(dir, argv);
    assert_eq!(result.code, 0, "xpl {argv:?}: {}", result.err);
}

/// A git repo: commit 1 (base), commit 2 (head: app.py edited, old.py deleted, util.py renamed to tools.py,
/// new.py added).
fn make_repo() -> String {
    let dir = make_temp_dir_named("xpl-change-");
    write_file(&dir, "app.py", APP_V1);
    write_file(&dir, "server.py", SERVER);
    write_file(&dir, "old.py", "def gone():\n    return 1\n");
    write_file(
        &dir,
        "util.py",
        "def tool():\n    return 'tool'\n\n\ndef other():\n    return 2\n",
    );
    write_file(&dir, "tests/test_app.py", TEST_V1);
    git(&dir, &["init", "-q", "-b", "main"]);
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "-m", "base"]);
    write_file(&dir, "app.py", APP_V2);
    write_file(&dir, "tests/test_app.py", TEST_V2);
    std::fs::remove_file(format!("{dir}/old.py")).expect("the file goes");
    std::fs::rename(format!("{dir}/util.py"), format!("{dir}/tools.py")).expect("a rename");
    write_file(&dir, "new.py", "def fresh():\n    return 3\n");
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "-m", "head"]);
    index_dir(&dir);
    ts_ok(&dir, &["new", "demo"]);
    dir
}

static REPO: LazyLock<String> = LazyLock::new(make_repo);

/// `beforeAll` of "base anchors through the CLI": a copy with the change recorded.
static DIR: LazyLock<String> = LazyLock::new(|| {
    let dir = clone_dir(&REPO);
    ts_ok(&dir, &["change", "demo", "HEAD~1..HEAD"]);
    dir
});

fn short(commit: &str) -> &str {
    &commit[..7]
}

fn header(repo: &str) -> String {
    let base = git(repo, &["rev-parse", "HEAD~1"]);
    let head = git(repo, &["rev-parse", "HEAD"]);
    format!(
        "app.py before the change {}..{} (modified, base {}): lines 1-13; spans count from line 1",
        short(&base),
        short(&head),
        short(&base)
    )
}

#[test]
fn xpl_show_at_base_prints_the_base_file_with_offsets_and_the_lines_the_change_rewrites() {
    let dir = DIR.as_str();
    let r = xpl(dir, &["show", "--at", "base", "app.py", "--lines", "8-9"]);
    assert_eq!(r.code, 0);
    assert_eq!(
        lines(&r.out),
        [
            header(&REPO).as_str(),
            "8 7│     def handle(self, scope):",
            "9 8│-        return \"old\"",
            "(- marks lines the change removes or rewrites)",
        ]
    );
    let renamed = xpl(dir, &["show", "--at", "base", "util.py", "--lines", "1-1"]);
    assert!(renamed
        .out
        .contains("tools.py (was util.py) before the change"));
    let added = xpl(dir, &["show", "--at", "base", "new.py"]);
    assert_eq!(added.code, 1);
    assert!(added.err.contains("was added by the change"));
}

#[test]
fn xpl_show_at_base_selects_the_discovered_change_guide_despite_a_colliding_root_json_file() {
    let copy = clone_dir(&REPO);
    ts_ok(&copy, &["new", "retry.json", "--title", "Retry change"]);
    ts_ok(&copy, &["change", "retry.json", "HEAD~1..HEAD"]);
    ts_ok(&copy, &["new", "decoy", "--title", "Root JSON decoy"]);
    std::fs::copy(
        format!("{copy}/.explainer/decoy.explainer.json"),
        format!("{copy}/retry.json"),
    )
    .expect("a copy");
    std::fs::remove_file(format!("{copy}/.explainer/decoy.explainer.json")).expect("the file goes");

    let shown = xpl(&copy, &["show", "--at", "base", "app.py", "--lines", "8-9"]);
    assert_eq!(shown.code, 0, "{}", shown.err);
    assert_eq!(
        lines(&shown.out),
        [
            header(&REPO).as_str(),
            "8 7│     def handle(self, scope):",
            "9 8│-        return \"old\"",
            "(- marks lines the change removes or rewrites)",
        ]
    );
}
