//! Port of the `draftProblems` case of `packages/cli/test/draft.test.ts`. The other cases of that file run
//! `xpl draft`, so they wait for the command; `tests/draft_golden.rs` compares every draft with TypeScript meanwhile.

use serde_json::{json, Map, Value};
use xpl_cli::draft::{draft_problems, Draft, DraftKind};
use xpl_core::{Explainer, IndexModel, SymbolIndex};

#[test]
fn finds_ids_named_nowhere_and_a_focus_off_its_view() {
    let index: SymbolIndex = serde_json::from_value(json!({
        "schema": "code-explainer/index@0",
        "commit": "abc1234",
        // TypeScript casts the index and leaves `tool`, `languages` and the symbol's hash out; Rust needs them
        "tool": "test",
        "languages": {},
        "files": [{ "path": "a.ts", "language": "typescript", "hash": "x", "lines": 3 }],
        "symbols": [
            {
                "id": "a.ts#run",
                "file": "a.ts",
                "path": "run",
                "kind": "function",
                "range": { "startLine": 1, "endLine": 3 },
                "hash": "h",
            },
        ],
        "refs": [],
    }))
    .expect("an index");
    let model = IndexModel::new(index);
    let explainer = Explainer(
        json!({ "nodes": [], "views": [], "tours": [] })
            .as_object()
            .cloned()
            .unwrap_or_else(Map::new),
    );
    let patch: Value = json!({
        "nodes": [{ "id": "grp:real", "label": "Real", "summary": "TODO: x", "members": ["sym:a.ts#run"] }],
        "views": [{ "id": "view:map", "type": "graph", "title": "Map", "include": ["grp:real"] }],
        "tours": [
            {
                "id": "tour:t",
                "title": "T",
                "summary": "S",
                "steps": [
                    { "id": "t1", "view": "view:map", "focus": ["grp:real"], "note": "Uses `sym:a.ts#run`." },
                    { "id": "t2", "view": "view:map", "focus": ["file:a.ts"], "note": "Also grp:gone." },
                ],
            },
        ],
    });
    let mut problems = draft_problems(
        &Draft {
            kind: DraftKind::Change,
            patch,
            notes: vec!["left off: grp:phantom, sym:a.ts#run".to_string()],
            entry: None,
        },
        &explainer,
        &model,
    );
    problems.sort();
    let mut expected = vec![
        "grp:gone is named but exists nowhere",
        "grp:phantom is named but exists nowhere",
        "tour:t step t2: focus file:a.ts is not on view:map",
    ];
    expected.sort();
    assert_eq!(problems, expected);
}
