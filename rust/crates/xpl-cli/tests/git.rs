//! Port of the `git parsing` tests of `packages/cli/test/change.test.ts` that are about `git.ts`. The third
//! one ("parses ranges and prints line lists") is about `commands/change.ts` and comes with that command.

use xpl_cli::git::{parse_name_status, parse_patch, unquote_path, NameStatus, PatchSection};
use xpl_core::{ChangeHunk, ChangeStatus};

fn entry(status: ChangeStatus, path: &str, old_path: Option<&str>) -> NameStatus {
    NameStatus {
        status,
        path: path.to_string(),
        old_path: old_path.map(str::to_string),
    }
}

#[test]
fn reads_name_status_entries_renames_and_copies_included() {
    assert_eq!(
        parse_name_status("M\0a.py\0R091\0old.py\0new.py\0D\0x.py\0A\0y.py\0C075\0s.py\0t.py\0"),
        [
            entry(ChangeStatus::Modified, "a.py", None),
            entry(ChangeStatus::Renamed, "new.py", Some("old.py")),
            entry(ChangeStatus::Deleted, "x.py", None),
            entry(ChangeStatus::Added, "y.py", None),
            entry(ChangeStatus::Added, "t.py", None),
        ]
    );
}

#[test]
fn reads_u0_hunks_with_the_one_line_short_form_and_does_not_take_a_removed_line_for_a_header() {
    let patch = [
        "diff --git a/a.py b/a.py",
        "index 1..2 100644",
        "--- a/a.py",
        "+++ b/a.py",
        "@@ -3 +3,2 @@ def f():",
        "-x",
        "--- not a header",
        "+y",
        "+z",
        "@@ -10,2 +11,0 @@",
        "-\"a\"",
        "-b",
    ]
    .join("\n");
    assert_eq!(
        parse_patch(&patch),
        [PatchSection {
            old_path: Some("a.py".to_string()),
            new_path: Some("a.py".to_string()),
            hunks: vec![
                ChangeHunk {
                    old_start: 3,
                    old_lines: 1,
                    new_start: 3,
                    new_lines: 2
                },
                ChangeHunk {
                    old_start: 10,
                    old_lines: 2,
                    new_start: 11,
                    new_lines: 0
                },
            ],
        }]
    );
    assert_eq!(
        unquote_path("\"a/sp\\303\\251cial \\\"q\\\".py\""),
        "a/spécial \"q\".py"
    );
}
