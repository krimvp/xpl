//! `node_path.rs` against `node:path` of Node 22 (POSIX): the recorded paths, with
//! Node's answers in `tests/golden/node_path.json`. Unix only: on Windows the path functions also read `\`
//! and a drive root, so some POSIX answers do not hold there.
#![cfg(unix)]

mod common;

use common::{golden, strings};
use xpl_cli::node_path::{basename, dirname, is_absolute, join, normalize, relative, resolve};

#[test]
fn the_path_functions_answer_like_node() {
    let cases = golden("node_path.json");
    for case in cases["one"].as_array().expect("the cases") {
        let path = case["path"].as_str().expect("a path");
        assert_eq!(case["normalize"], normalize(path), "normalize {path:?}");
        assert_eq!(case["dirname"], dirname(path), "dirname {path:?}");
        assert_eq!(case["basename"], basename(path), "basename {path:?}");
        assert_eq!(case["isAbsolute"], is_absolute(path), "isAbsolute {path:?}");
    }
    for case in cases["two"].as_array().expect("the cases") {
        let (a, b) = (
            case["a"].as_str().expect("a path"),
            case["b"].as_str().expect("a path"),
        );
        assert_eq!(case["join"], join(&[a, b]), "join {a:?} {b:?}");
        assert_eq!(case["resolve"], resolve(a, b), "resolve {a:?} {b:?}");
        if !case["relative"].is_null() {
            assert_eq!(case["relative"], relative(a, b), "relative {a:?} {b:?}");
        }
    }
    for case in cases["join"].as_array().expect("the cases") {
        let parts = strings(&case["parts"]);
        assert_eq!(case["join"], join(&parts), "join {parts:?}");
    }
}
