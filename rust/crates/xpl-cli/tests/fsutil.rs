//! Port of `packages/cli/test/fsutil.test.ts`, and the answers of the TypeScript `fsutil.ts` for the inputs
//! of `tests/golden/generate.mts` (`parseJson` with Node's `JSON.parse` messages, `readTextFile`,
//! `displayPath`, `toPosix`, `jsonFile`).

mod common;

use std::fs;
use std::process::{Command, Stdio};
use std::time::Duration;

use common::{golden, make_temp_dir, read_json, write_file};
use serde_json::Value;
use xpl_cli::errors::CliError;
use xpl_cli::fsutil::{
    atomic_write, display_path, json_file, parse_json, read_text_file, to_posix, with_file_lock,
};
use xpl_cli::node_path::join;
use xpl_core::util::json_stringify_pretty;

// ─── file transactions ──────────────────────────────────────────────────────────────────────────

const WRITER_PATH: &str = "XPL_TEST_LOCK_WRITER_PATH";

/// Not a test of its own: the body of one writer process of the test below, which starts this test binary
/// twice with the path in the environment. Without the variable it does nothing.
#[test]
fn lock_writer_process() {
    let Ok(path) = std::env::var(WRITER_PATH) else {
        return;
    };
    for _ in 0..3 {
        with_file_lock(&path, || {
            let text = fs::read_to_string(&path).map_err(|e| CliError::other(e.to_string()))?;
            let mut state = parse_json(&text, "state")?;
            std::thread::sleep(Duration::from_millis(50));
            state["count"] = Value::from(state["count"].as_i64().unwrap_or(0) + 1);
            Ok(atomic_write(&path, &state.to_string())?)
        })
        .expect("a transaction");
    }
}

#[test]
fn serializes_read_modify_write_across_separate_processes() {
    let root = make_temp_dir();
    let path = write_file(&root, "shared.json", "{\"count\":0}");
    let writer = || {
        Command::new(std::env::current_exe().expect("the test binary"))
            .args(["--exact", "lock_writer_process", "--nocapture"])
            .env(WRITER_PATH, &path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .expect("a writer process")
    };
    let writers = [writer(), writer()];
    for child in writers {
        let output = child.wait_with_output().expect("a finished writer");
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    assert_eq!(read_json(&root, "shared.json")["count"], 6);
    assert!(!fs::exists(format!("{path}.lock")).expect("a look at the lock"));
}

#[test]
fn releases_the_lock_after_a_failed_transaction() {
    let path = join(&[&make_temp_dir(), "shared.json"]);
    let failed = with_file_lock(&path, || Err::<(), _>(CliError::other("failed")));
    assert_eq!(failed.expect_err("the failure").message, "failed");
    let next = with_file_lock(&path, || Ok("next writer")).expect("the next transaction");
    assert_eq!(next, "next writer");
}

// ─── atomic writes to a target that is not a regular file ───────────────────────────────────────

// `-o /dev/null` once renamed a temp file over the device and left /dev/null a regular file.
#[cfg(unix)]
#[test]
fn writes_through_a_fifo_as_for_dev_null_and_keeps_it_a_fifo() {
    use std::io::Read;
    use std::os::unix::fs::FileTypeExt;

    let fifo = join(&[&make_temp_dir(), "out"]);
    let made = Command::new("mkfifo")
        .arg(&fifo)
        .status()
        .expect("mkfifo runs");
    assert!(made.success());
    // Read-write open of a FIFO does not block (Linux, macOS), so the old code fails at the assertion.
    let mut reader = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&fifo)
        .expect("the FIFO opens");
    atomic_write(&fifo, "data\n").expect("a write into the FIFO");
    assert!(fs::symlink_metadata(&fifo)
        .expect("the FIFO")
        .file_type()
        .is_fifo());
    let mut buf = [0u8; 5];
    reader.read_exact(&mut buf).expect("five bytes");
    assert_eq!(&buf, b"data\n");
}

#[cfg(unix)]
#[test]
fn writes_through_a_symlink_and_keeps_the_link() {
    let dir = make_temp_dir();
    let target = write_file(&dir, "real.json", "old");
    let link = join(&[&dir, "link.json"]);
    std::os::unix::fs::symlink(&target, &link).expect("a link");
    atomic_write(&link, "new").expect("a write through the link");
    assert!(fs::symlink_metadata(&link)
        .expect("the link")
        .file_type()
        .is_symlink());
    assert_eq!(fs::read_to_string(&target).expect("the target"), "new");
}

// ─── the answers of TypeScript ──────────────────────────────────────────────────────────────────

/// Every text of `json_parse.json`: the value prints as Node prints it, or the message is word for word that
/// of `parseJson` under Node 22 (the text V8 quotes, the position, the line and column).
#[test]
fn parse_json_answers_like_json_parse_of_node() {
    let mut failures = Vec::new();
    for case in golden("json_parse.json").as_array().expect("the cases") {
        let text = case["text"].as_str().expect("a text");
        let (got, want) = match parse_json(text, "patch") {
            Ok(value) => (json_stringify_pretty(&value), &case["value"]),
            Err(error) => (error.message.clone(), &case["error"]),
        };
        if want.as_str() != Some(&got) {
            failures.push(format!("{text:?}\n  rust: {got}\n  node: {case}"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn a_json_error_is_a_cli_error_with_exit_code_1() {
    let error = parse_json("{", "patch p.json").expect_err("an error");
    assert!(error.is_cli() && !error.is_usage());
    assert_eq!(error.exit_code, 1);
    assert!(error
        .message
        .starts_with("patch p.json is not valid JSON: "));
}

#[test]
fn read_text_file_display_path_to_posix_and_json_file_answer_like_typescript() {
    let cases = golden("fsutil.json");
    let temp = make_temp_dir();
    for (name, content) in cases["files"].as_object().expect("the files") {
        let path = join(&[&temp, name]);
        match content {
            Value::Null => fs::create_dir_all(&path).expect("a directory"),
            Value::String(text) => fs::write(&path, text).expect("a file"),
            bytes => {
                let bytes: Vec<u8> = serde_json::from_value(bytes["bytes"].clone()).expect("bytes");
                fs::write(&path, bytes).expect("a file");
            }
        }
    }
    for case in cases["readTextFile"].as_array().expect("the cases") {
        let file = case["file"].as_str().expect("a file");
        match read_text_file(&join(&[&temp, file]), "patch") {
            Ok(text) => assert_eq!(case["text"], text, "{file}"),
            Err(error) => {
                assert!(error.is_cli(), "{file}");
                assert_eq!(
                    case["error"],
                    error.message.replace(&temp, "<temp>"),
                    "{file}"
                );
            }
        }
    }
    for case in cases["displayPath"].as_array().expect("the cases") {
        let (root, path) = (
            case["root"].as_str().unwrap_or(""),
            case["path"].as_str().unwrap_or(""),
        );
        assert_eq!(case["shown"], display_path(root, path), "{root} {path}");
    }
    for case in cases["toPosix"].as_array().expect("the cases") {
        assert_eq!(case["posix"], to_posix(case["path"].as_str().unwrap_or("")));
    }
    for case in cases["jsonFile"].as_array().expect("the cases") {
        assert_eq!(case["text"], json_file(&case["value"]), "{}", case["value"]);
    }
}
