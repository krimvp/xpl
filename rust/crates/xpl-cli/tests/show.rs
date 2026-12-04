//! Port of `packages/cli/test/show.test.ts`.
//!
//! The indexes are built by the TypeScript CLI until `xpl index` is ported (`common::build_index`).

mod common;

use std::sync::LazyLock;

use common::{
    clone_dir, edit_file, index_dir, index_files, indexed_copy, is_match, lines, read_json,
    write_file, xpl, xpl_json,
};
use serde_json::json;

static DIR: LazyLock<String> = LazyLock::new(|| indexed_copy("ts-jobrunner"));

fn dir() -> &'static str {
    DIR.as_str()
}

const DISPATCH: &str = "sym:src/runner.ts#Runner.dispatch";

#[test]
fn an_id_the_index_does_not_know_with_nothing_close_to_it_says_how_to_find_one() {
    let result = xpl(dir(), &["show", "nope"]);
    assert_eq!(result.code, 1);
    assert!(result
        .err
        .contains("\"nope\" is not a file, directory or symbol in the index."));
    assert!(result
        .err
        .contains("Find ids with `xpl search nope` or `xpl outline`."));
    // a file path: the search word is its name, not its extension
    let file = xpl(dir(), &["show", "file:src/nope.ts"]);
    assert!(file
        .err
        .contains("Find ids with `xpl search nope` or `xpl outline`."));
}

#[test]
fn prints_the_header_and_every_line_with_its_absolute_line_and_0_based_offset() {
    let result = xpl(dir(), &["show", DISPATCH]);
    assert_eq!(result.err, "");
    assert_eq!(result.code, 0);
    let out = &result.out;
    let shown = lines(out);
    assert!(is_match(
        shown[0],
        r"^sym:src/runner\.ts#Runner\.dispatch \(method\) src/runner\.ts:42-88 sha256-v2:[0-9a-f]{12}$"
    ));
    // 47 lines, 42..88
    assert_eq!(shown.len(), 1 + 47);
    assert!(is_match(
        shown[1],
        r"^42 {2}0│ {3}async dispatch\(\): Promise<void> \{$"
    ));
    // offset 4 = the pop() call, 18-19 = run(job), 34-36 = requeue(...)
    assert!(is_match(
        out,
        r"(?m)^46 {2}4│ +const job = await this\.queue\.pop\(\);$"
    ));
    assert!(is_match(out, r"(?m)^60 18│ +result = await worker\.run\($"));
    assert!(is_match(
        out,
        r"(?m)^61 19│ +job, \{ timeoutMs: this\.config\.timeoutMs \}\);$"
    ));
    assert!(is_match(out, r"(?m)^76 34│ +await this\.queue\.requeue\($"));
    assert!(is_match(out, r"(?m)^78 36│ +backoff\);$"));
    assert!(is_match(shown.last().expect("a line"), r"^88 46│ {3}\}$"));
}

#[test]
fn the_header_hash_is_the_symbol_hash_in_the_index() {
    let result = xpl_json(dir(), &["show", DISPATCH]);
    let index_file = index_files(dir()).remove(0);
    let index = read_json(dir(), &format!(".explainer/{index_file}"));
    let symbol = index["symbols"]
        .as_array()
        .expect("symbols")
        .iter()
        .find(|s| s["id"] == "src/runner.ts#Runner.dispatch")
        .expect("the symbol");
    assert_eq!(result.json["hash"], symbol["hash"]);
    assert_eq!(
        result.json["range"],
        json!({ "startLine": 42, "endLine": 88 })
    );
}

#[test]
fn a_file_offsets_are_line_minus_1_the_trailing_newline_is_not_a_line() {
    let result = xpl(dir(), &["show", "src/queue.ts"]);
    assert_eq!(result.code, 0);
    // right after `xpl index` the file is unchanged: no "changed since it was indexed" warning (the hash covers
    // the empty line after the final newline, as the index's does, though the display leaves it out)
    assert_eq!(result.err, "");
    let out = &result.out;
    let shown = lines(out);
    assert!(is_match(
        shown[0],
        r"^file:src/queue\.ts \(typescript\) src/queue\.ts:1-103 sha256-v2:"
    ));
    assert!(is_match(shown[1], r"^ {2}1 {3}0│ export interface Job \{$"));
    assert!(is_match(
        out,
        r"(?m)^ 87 {2}86│ {3}async requeue\(job: Job, delayMs: number\): Promise<void> \{$"
    ));
    assert!(is_match(shown.last().expect("a line"), r"^103 102│ \}$"));
    // `refs` and `outline` count the file's lines the same way (`wc -l` says 103)
    assert_eq!(
        lines(&xpl(dir(), &["refs", "file:src/queue.ts"]).out)[0],
        "file:src/queue.ts (typescript) src/queue.ts:1-103"
    );
}

#[test]
fn context_adds_surrounding_lines_without_offsets() {
    let result = xpl(
        dir(),
        &["show", "sym:src/queue.ts#Queue.requeue", "--context", "2"],
    );
    let shown = lines(&result.out);
    assert!(shown[0].contains("src/queue.ts:87-90"));
    // two lines before (85, 86) and two after (91, 92), marked with ┆ and no offset
    assert!(is_match(shown[1], r"^85 {2}┆ "));
    assert!(is_match(shown[2], r"^86 {2}┆ "));
    assert!(is_match(shown[3], r"^87 0│ {3}async requeue"));
    assert!(is_match(shown[6], r"^90 3│ {3}\}$"));
    assert!(is_match(shown[7], r"^91 {2}┆$"));
    assert!(result
        .out
        .contains("┆ marks context lines outside the symbol"));
}

#[test]
fn lines_selects_part_of_a_symbol_max_lines_cuts_long_ones_and_says_how_to_continue() {
    let part = xpl(dir(), &["show", DISPATCH, "--lines", "74-78"]);
    assert_eq!(lines(&part.out).len(), 1 + 5);
    assert!(is_match(&part.out, r"(?m)^74 32│ "));
    assert!(!part.out.contains("more lines"));

    let cut = xpl(dir(), &["show", DISPATCH, "--max-lines", "10"]);
    let shown = lines(&cut.out);
    assert_eq!(shown.len(), 1 + 10 + 1);
    assert!(shown
        .last()
        .expect("a line")
        .contains("... 37 more lines (52-88); use --lines 52-61"));
    let rest = xpl(dir(), &["show", DISPATCH, "--lines", "52-53"]);
    assert!(is_match(&rest.out, r"(?m)^52 10│ "));

    let outside = xpl(dir(), &["show", DISPATCH, "--lines", "1-10"]);
    assert_eq!(outside.code, 1);
    assert!(outside.err.contains("outside"));
    assert_eq!(xpl(dir(), &["show", DISPATCH, "--lines", "abc"]).code, 2);
}

#[test]
fn refs_appends_outgoing_and_incoming_references_grouped_by_kind_with_anchor_ready_offsets() {
    let result = xpl(dir(), &["show", DISPATCH, "--refs"]);
    let out = &result.out;
    // (the counts follow the heuristic resolver, which learns to see more: what matters is the kinds)
    assert!(is_match(
        out,
        r"(?m)^outgoing refs: \d+ \(call \d+, (?:read \d+, )?type-ref \d+(?:, read \d+)?, write \d+\)$"
    ));
    // the requeue call: lines 76-78, offsets 34..36 from the start of Runner.dispatch
    assert!(is_match(
        out,
        r"(?m)^ {2}call {2}sym:src/queue\.ts#Queue\.requeue {2}\(src/runner\.ts:76-78, heuristic\) {2}\+34\.\.36$"
    ));
    assert!(is_match(
        out,
        r"(?m)^ {2}call {2}sym:src/queue\.ts#Queue\.pop {2}\(src/runner\.ts:46, heuristic\) {2}\+4$"
    ));
    assert!(is_match(
        out,
        r"(?m)^ {2}type-ref {2}sym:src/worker\.ts#RunResult "
    ));
    assert!(is_match(out, r"(?m)^incoming refs: 1 \(call 1\)$"));
    assert!(is_match(
        out,
        r"(?m)^ {2}call {2}sym:src/runner\.ts#Runner\.start {2}\(src/runner\.ts:32, heuristic\) {2}\+2$"
    ));
    // grouped by kind: every call before the type-ref before the write
    assert!(out.find("  call ") < out.find("  type-ref"));
    assert!(out.find("  type-ref") < out.find("  write "));
}

#[test]
fn lists_the_children_of_a_directory_and_of_the_repo() {
    let src = xpl(dir(), &["show", "dir:src"]);
    assert_eq!(src.code, 0);
    assert_eq!(lines(&src.out)[0], "dir:src (dir) 7 files");
    assert!(is_match(
        &src.out,
        r"(?m)^ {2}file:src/runner\.ts {2}typescript {2}1-111 "
    ));
    let repo = xpl(dir(), &["show", "repo"]);
    assert!(is_match(
        lines(&repo.out)[0],
        r"^repo \(repo\) 12 files, \d+ symbols$"
    ));
    assert!(repo.out.contains("  dir:src  dir  7 files"));
    let with_refs = xpl(dir(), &["show", "dir:test", "--refs"]);
    assert!(is_match(&with_refs.out, r"(?m)^outgoing refs: \d+ \("));
    assert!(with_refs.out.contains("sym:src/runner.ts#backoffDelay"));
}

#[test]
fn a_config_key_shows_its_lines_a_single_line_symbol_works() {
    let retry = xpl(dir(), &["show", "config/default.yaml#retry"]);
    assert!(is_match(
        lines(&retry.out)[0],
        r"^sym:config/default\.yaml#retry \(key\) config/default\.yaml:13-16 "
    ));
    assert!(is_match(&retry.out, r"(?m)^14 1│ {3}maxRetries: 3$"));
    let one = xpl(dir(), &["show", "sym:src/runner.ts#Logger"]);
    assert_eq!(lines(&one.out).len(), 2);
    assert!(is_match(&one.out, r"(?m)^6 0│ export type Logger = "));
}

#[test]
fn handles_crlf_files_a_bom_empty_files_and_a_missing_final_newline() {
    let dir = clone_dir(dir());
    write_file(
        &dir,
        "src/crlf.ts",
        "export function a() {\r\n  return 1;\r\n}\r\n\r\nexport function b() {\r\n  return \"\u{e9}\";\r\n}\r\n",
    );
    write_file(&dir, "src/bom.ts", "\u{feff}export const bom = 1;\n");
    write_file(&dir, "src/empty.ts", "");
    write_file(&dir, "notes.txt", "no trailing newline");
    index_dir(&dir);

    let crlf = xpl(&dir, &["show", "src/crlf.ts#b"]);
    assert!(!crlf.out.contains('\r'));
    let shown = lines(&crlf.out);
    assert!(is_match(
        shown[0],
        r"^sym:src/crlf\.ts#b \(function\) src/crlf\.ts:5-7 sha256-v2:"
    ));
    assert_eq!(
        shown[1..],
        [
            "5 0│ export function b() {",
            "6 1│   return \"\u{e9}\";",
            "7 2│ }",
        ]
    );
    let bom = xpl(&dir, &["show", "file:src/bom.ts"]);
    assert_eq!(lines(&bom.out)[1], "1 0│ \u{feff}export const bom = 1;");
    let empty = xpl(&dir, &["show", "file:src/empty.ts"]);
    assert_eq!(empty.code, 0);
    assert_eq!(lines(&empty.out).len(), 2);
    let no_newline = xpl(&dir, &["show", "file:notes.txt"]);
    assert_eq!(lines(&no_newline.out)[1], "1 0│ no trailing newline");
    // none of these files changed since `xpl index`: no warning for any of them, whole or by symbol
    for result in [&crlf, &bom, &empty, &no_newline] {
        assert_eq!(result.err, "");
    }
    assert_eq!(xpl(&dir, &["show", "file:src/crlf.ts"]).err, "");
    // and the text is searchable with the same offsets
    let search = xpl(&dir, &["search", "return"]);
    assert!(search.out.contains("src/crlf.ts:6  sym:src/crlf.ts#b +1  "));
}

#[test]
fn cuts_very_long_lines_in_the_text_output_but_not_in_json() {
    let dir = clone_dir(dir());
    write_file(
        &dir,
        "src/minified.ts",
        &format!("export const blob = \"{}\";\n", "x".repeat(1000)),
    );
    index_dir(&dir);
    let result = xpl(&dir, &["show", "file:src/minified.ts"]);
    let line = lines(&result.out)[1];
    assert!(line.encode_utf16().count() < 500);
    assert!(is_match(line, r"…\[\+\d+ chars\]$"));
    let json = xpl_json(&dir, &["show", "file:src/minified.ts"]);
    assert!(json.json["lines"][0]["text"].as_str().expect("text").len() > 1000);
}

#[test]
fn caps_long_directory_listings_with_max_lines() {
    let result = xpl(dir(), &["show", "dir:src", "--max-lines", "2"]);
    let shown = lines(&result.out);
    assert_eq!(shown.len(), 1 + 2 + 1);
    assert_eq!(shown[3], "  ... 5 more; use --max-lines 0");
}

#[test]
fn json_returns_the_lines_as_data() {
    let result = xpl_json(dir(), &["show", DISPATCH, "--refs"]);
    let json = &result.json;
    assert_eq!(json["id"], DISPATCH);
    assert_eq!(json["kind"], "method");
    assert_eq!(json["lines"].as_array().expect("lines").len(), 47);
    assert_eq!(
        json["lines"][34],
        json!({ "line": 76, "offset": 34, "text": "        await this.queue.requeue(" })
    );
    let requeue = json["refs"]["out"]
        .as_array()
        .expect("refs")
        .iter()
        .find(|r| r["id"] == "sym:src/queue.ts#Queue.requeue")
        .expect("the call");
    assert_eq!(requeue["kind"], "call");
    assert_eq!(requeue["file"], "src/runner.ts");
    assert_eq!(requeue["offset"], json!({ "from": 34, "to": 36 }));
}

#[test]
fn unknown_ids_fail_with_cores_suggestions_not_symbol_ids_are_refused() {
    let typo = xpl(dir(), &["show", "src/runner.ts#Runner.dispach"]);
    assert_eq!(typo.code, 1);
    assert!(typo
        .err
        .contains("Did you mean: sym:src/runner.ts#Runner.dispatch?"));
    let dir_as_file = xpl(dir(), &["show", "file:src"]);
    assert!(dir_as_file.err.contains("is a directory; use dir:src"));
    let group = xpl(dir(), &["show", "grp:scheduling"]);
    assert_eq!(group.code, 1);
    assert!(group.err.contains("exist only in a guide"));
}

#[test]
fn warns_when_the_code_changed_since_indexing_and_still_prints() {
    let copy = clone_dir(dir());
    edit_file(&copy, "src/runner.ts", |text| {
        text.replacen("backoffDelay(attempts", "backoffDelay(attempts + 0", 1)
    });
    let result = xpl(&copy, &["show", DISPATCH]);
    assert_eq!(result.code, 0);
    assert!(result.out.contains("backoffDelay(attempts + 0"));
    assert!(result.err.contains("does not match the working tree"));
    assert!(result.err.contains("src/runner.ts"));
    assert!(result
        .err
        .contains("the text of sym:src/runner.ts#Runner.dispatch changed since it was indexed"));
    let json = xpl_json(&copy, &["show", DISPATCH]);
    assert_eq!(json.json["warnings"].as_array().expect("warnings").len(), 2);
    assert_eq!(json.err, "");
    // the whole file warns too, also when only its final newline went away
    let file = xpl(&copy, &["show", "file:src/runner.ts"]);
    assert!(file
        .err
        .contains("the text of file:src/runner.ts changed since it was indexed"));
    let trimmed = clone_dir(dir());
    edit_file(&trimmed, "src/queue.ts", |text| {
        text.strip_suffix('\n').unwrap_or(text).to_string()
    });
    assert!(xpl(&trimmed, &["show", "file:src/queue.ts"])
        .err
        .contains("the text of file:src/queue.ts changed since it was indexed"));
}
