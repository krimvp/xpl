//! Where the viewer page comes from (`viewer_html.rs`). TypeScript tests the override inside
//! `packages/cli/test/bundle.test.ts`; its search of three files next to the script has no port, because the
//! page is inside the binary (PORTING.md, "What the binary carries").

mod common;

use common::{write_viewer_stub, STUB_VIEWER_HTML};
use xpl_cli::context::Env;
use xpl_cli::embedded;
use xpl_cli::viewer_html::read_viewer_html;

fn env(viewer: Option<&str>) -> Env {
    viewer
        .map(|path| ("XPL_VIEWER_HTML".to_string(), path.to_string()))
        .into_iter()
        .collect()
}

#[test]
fn xpl_viewer_html_names_the_page_and_must_exist() {
    let stub = write_viewer_stub();
    let page = read_viewer_html(&env(Some(&stub))).expect("the stub page");
    assert_eq!(page, STUB_VIEWER_HTML);
    let missing = read_viewer_html(&env(Some("/no/such/viewer.html"))).expect_err("an error");
    assert!(missing.is_cli());
    assert_eq!(
        missing.message,
        "XPL_VIEWER_HTML points to /no/such/viewer.html, which does not exist"
    );
}

#[test]
fn without_the_variable_the_page_is_the_one_inside_the_binary_or_an_error_that_says_what_to_do() {
    // an empty value counts as not set, as in TypeScript
    for env in [env(None), env(Some(""))] {
        match (read_viewer_html(&env), embedded::viewer_html()) {
            (Ok(page), Some(inside)) => assert_eq!(page, inside),
            (Err(error), None) => {
                assert!(error.message.starts_with("the viewer is unavailable: "));
                assert!(error.message.contains("XPL_VIEWER_HTML=<file>"));
                assert!(error.message.contains("npm run build"));
            }
            (page, inside) => panic!("page {:?}, inside {:?}", page.is_ok(), inside.is_some()),
        }
    }
}
