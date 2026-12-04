//! Port of `packages/cli/test/anchors.test.ts`.
//!
//! `xpl new`, `xpl apply` and `xpl index` are not ported yet: the starting state of each test (the guide and
//! the patches it gets, the index) is made by the TypeScript CLI (`xpl_ts`, `build_index`). What each test
//! checks runs in Rust: `xpl anchors`, and `xpl resolve --write` where the TypeScript runs it.

mod common;

use std::sync::LazyLock;

use common::{
    build_index, clone_dir, edit_file, indexed_copy, is_match, lines, patch_path, xpl, xpl_json,
    xpl_ts, xpl_ts_with, Invocation,
};
use serde_json::{json, Value};

const DISPATCH: &str = "sym:src/runner.ts#Runner.dispatch";

static INDEXED: LazyLock<String> = LazyLock::new(|| indexed_copy("ts-jobrunner"));

static DEMO: LazyLock<String> = LazyLock::new(|| {
    let demo = clone_dir(&INDEXED);
    assert_eq!(
        xpl_ts(&demo, &["new", "demo", "--title", "Job runner"]).code,
        0
    );
    assert_eq!(xpl_ts(&demo, &["apply", "demo", &patch_path()]).code, 0);
    demo
});

/// `applyStdin(dir, patch, ...flags)`, by the TypeScript CLI until `xpl apply` is ported.
fn apply_stdin(dir: &str, patch: &Value, flags: &[&str]) -> Invocation {
    let mut argv = vec!["apply", "demo", "-"];
    argv.extend_from_slice(flags);
    xpl_ts_with(dir, &argv, Some(&patch.to_string()))
}

/// `xpl index --precise off`, which must succeed.
fn reindex(dir: &str) {
    let result = build_index(dir, &[]);
    assert_eq!(result.code, 0, "{}", result.err);
}

/// The code rows of the text output: `     <line> <offset>│ ...`.
fn code(out: &str) -> Vec<&str> {
    lines(out)
        .into_iter()
        .filter(|l| is_match(l, r"^ {5}\d+ +\d+│"))
        .collect()
}

/// The line numbers of the code rows.
fn shown(out: &str) -> Vec<i64> {
    code(out)
        .iter()
        .map(|l| {
            l.trim_start()
                .split(' ')
                .next()
                .and_then(|n| n.parse().ok())
                .expect("a line number")
        })
        .collect()
}

// ─── xpl anchors ────────────────────────────────────────────────────────────────────────────────

#[test]
fn prints_each_anchor_of_a_step_with_role_symbol_span_status_lines_and_the_code_with_offsets() {
    let result = xpl(&DEMO, &["anchors", "demo", "dispatch:3"]);
    assert_eq!(result.code, 0);
    assert_eq!(
        lines(&result.out),
        [
            "dispatch:3  (step in view:dispatch, llm)  2 anchors",
            "  1. call-site  src/runner.ts#Runner.dispatch +34..36  ok  lines 76-78",
            "     76 34│         await this.queue.requeue(",
            "     77 35│           job,",
            "     78 36│           backoff);",
            "  2. definition  src/queue.ts#Queue.requeue  ok  lines 87-90",
            "     87 0│   async requeue(job: Job, delayMs: number): Promise<void> {",
            "     88 1│     this.inflight.delete(job.id);",
            "     89 2│     this.ready.push({ ...job, attempts: job.attempts + 1, availableAt: Date.now() + delayMs });",
            "     90 3│   }",
            "",
            "2 anchors of 1 element: ok 2, moved 0, drifted 0, missing 0",
        ]
    );
}

#[test]
fn without_ids_lists_every_element_that_has_anchors_overlays_edges_concepts_steps() {
    let out = xpl(&DEMO, &["anchors", "demo"]).out;
    let headers: Vec<&str> = lines(&out)
        .into_iter()
        .filter(|l| is_match(l, r"^\S") && l.contains("anchor"))
        .collect();
    assert_eq!(headers.len(), 7);
    assert_eq!(
        headers[..6],
        [
            format!("{DISPATCH}  (node, llm)  1 anchor").as_str(),
            "edge:job-completed  (edge, llm)  2 anchors",
            "concept:retry-policy  (concept, llm)  3 anchors",
            "dispatch:1  (step in view:dispatch, llm)  2 anchors",
            "dispatch:2  (step in view:dispatch, llm)  2 anchors",
            "dispatch:3  (step in view:dispatch, llm)  2 anchors",
        ]
    );
    assert!(is_match(
        headers[6],
        r"^12 anchors of 6 elements: ok 12, moved 0, drifted 0, missing 0$"
    ));
    // the retry concept: a span in the dispatch loop, a config block, a whole test file
    assert!(out.contains("  1. definition  src/runner.ts#Runner.dispatch +30..41  ok  lines 72-83"));
    assert!(out.contains("  2. config  config/default.yaml +12..15  ok  lines 13-16"));
    assert!(out.contains("  3. test  test/retry.test.ts  ok  lines 1-"));
}

#[test]
fn caps_the_code_of_an_anchor_to_its_head_and_its_tail_and_full_max_lines_lift_or_move_the_cap() {
    let capped = xpl(&DEMO, &["anchors", "demo", DISPATCH]);
    let all = lines(&capped.out);
    assert_eq!(
        all[1],
        "  1. definition  src/runner.ts#Runner.dispatch  ok  lines 42-88"
    );
    assert_eq!(code(&capped.out).len(), 12); // 8 from the start, 4 from the end
    assert!(capped.out.contains(
        "     ... 35 lines elided (50-84); --full shows all, or `xpl show src/runner.ts#Runner.dispatch --lines 50-84`"
    ));
    // the end of the span is checkable: the last lines follow the elision, in order
    assert_eq!(
        shown(&capped.out),
        [42, 43, 44, 45, 46, 47, 48, 49, 85, 86, 87, 88]
    );
    let at = all
        .iter()
        .position(|l| l.contains("lines elided"))
        .expect("an elision");
    assert!(is_match(all[at - 1], r"^ {5}49 +7│"));
    assert!(is_match(all[at + 1], r"^ {5}85 +43│"));
    assert!(is_match(all[at + 4], r"^ {5}88 +46│ {3}\}$"));
    let full = xpl(&DEMO, &["anchors", "demo", DISPATCH, "--full"]);
    assert_eq!(code(&full.out).len(), 47);
    assert!(!full.out.contains("elided"));
    let three = xpl(&DEMO, &["anchors", "demo", DISPATCH, "--max-lines", "3"]);
    assert_eq!(shown(&three.out), [42, 43, 88]);
    let none = xpl(&DEMO, &["anchors", "demo", DISPATCH, "--max-lines", "0"]);
    assert_eq!(code(&none.out).len(), 47);
    let bad = xpl(&DEMO, &["anchors", "demo", "--max-lines", "many"]);
    assert_eq!(bad.code, 2);
    // --json keeps the head and the tail, and says which lines were cut
    let json = xpl_json(&DEMO, &["anchors", "demo", DISPATCH]).json;
    let anchor = &json["elements"][0]["anchors"][0];
    let numbers: Vec<&Value> = anchor["lines"]
        .as_array()
        .expect("lines")
        .iter()
        .map(|l| &l["line"])
        .collect();
    assert_eq!(
        numbers,
        [42, 43, 44, 45, 46, 47, 48, 49, 85, 86, 87, 88]
            .iter()
            .map(|n| json!(n))
            .collect::<Vec<Value>>()
            .iter()
            .collect::<Vec<&Value>>()
    );
    assert_eq!(anchor["moreLines"], json!(35));
    assert_eq!(anchor["elided"], json!({ "startLine": 50, "endLine": 84 }));
}

#[test]
fn takes_a_view_its_steps_a_tour_its_steps_code_and_the_loose_id_forms() {
    let view = xpl(&DEMO, &["anchors", "demo", "view:dispatch"]);
    let steps: Vec<&str> = lines(&view.out)
        .into_iter()
        .filter(|l| is_match(l, r"^dispatch:\d  "))
        .map(|l| &l[..12])
        .collect();
    assert_eq!(steps, ["dispatch:1  ", "dispatch:2  ", "dispatch:3  "]);
    let loose = xpl(&DEMO, &["anchors", "demo", "src/runner.ts#Runner.dispatch"]);
    assert_eq!(
        lines(&loose.out)[0],
        format!("{DISPATCH}  (node, llm)  1 anchor")
    );

    let dir = clone_dir(&DEMO);
    let patch = json!({
        "tours": [
            {
                "id": "tour:intro",
                "steps": [
                    {
                        "id": "t1",
                        "view": "view:overview",
                        "focus": ["grp:scheduling"],
                        "code": [
                            {
                                "file": "src/runner.ts",
                                "symbol": "Runner.dispatch",
                                "find": "await this.queue.pop()",
                                "role": "call-site",
                            },
                        ],
                    },
                    { "id": "t2", "view": "view:dispatch", "focus": ["dispatch:3"] },
                ],
            },
        ],
    });
    assert_eq!(apply_stdin(&dir, &patch, &[]).code, 0);
    let tour = xpl(&dir, &["anchors", "demo", "tour:intro"]);
    assert_eq!(
        lines(&tour.out)[..3],
        [
            "tour:intro/t1  (tour-step, llm)  1 anchor",
            "  1. call-site  src/runner.ts#Runner.dispatch +4..4  ok  lines 46-46",
            "     46 4│       const job = await this.queue.pop();",
        ]
    );
    let step = xpl(&dir, &["anchors", "demo", "tour:intro/t1"]);
    assert!(step.out.contains("tour:intro/t1  (tour-step, llm)"));
}

#[test]
fn a_tour_step_without_a_code_override_shows_the_derived_focus_marked_as_derived() {
    let dir = clone_dir(&DEMO);
    let steps = json!([
        { "id": "t1", "view": "view:dispatch", "focus": ["dispatch:3"] },
        { "id": "t2", "view": "view:overview", "focus": ["grp:scheduling"], "note": "whole files" },
        { "id": "t3", "view": "view:dispatch", "focus": ["concept:retry-policy", "concept:bare"] },
        { "id": "t4", "view": "view:overview", "focus": [] },
        {
            "id": "t5",
            "view": "view:dispatch",
            "focus": ["dispatch:1"],
            "code": [
                {
                    "file": "src/runner.ts",
                    "symbol": "Runner.dispatch",
                    "find": "await this.queue.pop()",
                    "role": "call-site",
                },
            ],
        },
    ]);
    let patch = json!({
        "concepts": [{ "id": "concept:bare", "label": "Bare" }],
        "tours": [{ "id": "tour:talk", "title": "Talk", "steps": steps }],
    });
    assert_eq!(apply_stdin(&dir, &patch, &[]).code, 0);

    // one step: what dispatch:3 focuses is its call site and the definition it calls
    let one = xpl(&dir, &["anchors", "demo", "tour:talk/t1"]);
    assert_eq!(one.code, 0);
    assert_eq!(
        lines(&one.out),
        [
            "tour:talk/t1  (tour step in view:dispatch, no code override: what its focus shows, derived)  2 ranges",
            "  1. call-site  src/runner.ts#Runner.dispatch +34..36  ok  lines 76-78  [derived from dispatch:3]",
            "     76 34│         await this.queue.requeue(",
            "     77 35│           job,",
            "     78 36│           backoff);",
            "  2. definition  src/queue.ts#Queue.requeue  ok  lines 87-90  [derived from dispatch:3]",
            "     87 0│   async requeue(job: Job, delayMs: number): Promise<void> {",
            "     88 1│     this.inflight.delete(job.id);",
            "     89 2│     this.ready.push({ ...job, attempts: job.attempts + 1, availableAt: Date.now() + delayMs });",
            "     90 3│   }",
            "",
            "2 derived ranges of 1 tour step without a code override (not stored anchors)",
        ]
    );

    // the whole tour: derived steps and the step with a code override, in the tour's order
    let tour = xpl(&dir, &["anchors", "demo", "tour:talk"]);
    let headers: Vec<&str> = lines(&tour.out)
        .into_iter()
        .filter(|l| l.starts_with("tour:"))
        .collect();
    assert_eq!(
        headers,
        [
            "tour:talk/t1  (tour step in view:dispatch, no code override: what its focus shows, derived)  2 ranges",
            "tour:talk/t2  (tour step in view:overview, no code override: what its focus shows, derived)  2 ranges",
            "tour:talk/t3  (tour step in view:dispatch, no code override: what its focus shows, derived)  3 ranges",
            "tour:talk/t4  (tour step in view:overview, no code override: what its focus shows, derived)  0 ranges",
            "tour:talk/t5  (tour-step, llm)  1 anchor",
        ]
    );
    // a group focuses the whole files of its members: capped like every anchor
    assert!(tour.out.contains(
        "  1. definition  src/runner.ts  ok  lines 1-111  [derived from grp:scheduling]"
    ));
    assert!(is_match(
        &tour.out,
        r"lines elided \(9-107\); --full shows all, or `xpl show src/runner\.ts --lines 9-107`"
    ));
    // a focus without code says so; an empty focus too
    assert!(tour
        .out
        .contains("  no code for concept:bare: it has no anchors, or none that resolves"));
    assert!(tour
        .out
        .contains("  the focus is empty: this step shows no code"));
    // stored and derived are counted apart
    assert!(is_match(
        &tour.out,
        r"(?m)^1 anchor of 1 element: ok 1, moved 0, drifted 0, missing 0; 7 derived ranges of 4 tour steps without a code override \(not stored anchors\)$"
    ));

    // --json marks them too, and leaves them out of the anchor counts
    let json = xpl_json(&dir, &["anchors", "demo", "tour:talk/t1"]).json;
    assert_eq!(
        json["anchors"],
        json!({ "total": 0, "counts": { "ok": 0, "moved": 0, "drifted": 0, "missing": 0 } })
    );
    let element = &json["elements"][0];
    assert_eq!(element["id"], "tour:talk/t1");
    assert_eq!(element["type"], "tour-step");
    assert_eq!(element["view"], "view:dispatch");
    assert_eq!(element["derived"], true);
    assert_eq!(element["focus"], json!(["dispatch:3"]));
    let anchor = &element["anchors"][0];
    assert_eq!(anchor["derived"], true);
    assert_eq!(anchor["from"], "dispatch:3");
    assert_eq!(anchor["role"], "call-site");
    assert_eq!(anchor["where"], "src/runner.ts#Runner.dispatch +34..36");
    assert_eq!(anchor["range"], json!({ "startLine": 76, "endLine": 78 }));
    let no_code = xpl_json(&dir, &["anchors", "demo", "tour:talk/t3"]).json;
    assert_eq!(no_code["elements"][0]["noCode"], json!(["concept:bare"]));
    // a step with a code override is the stored anchors, as before
    let stored = xpl(&dir, &["anchors", "demo", "tour:talk/t5"]);
    assert!(stored
        .out
        .contains("tour:talk/t5  (tour-step, llm)  1 anchor"));
    assert!(!stored.out.contains("derived"));
    // a tour that does not exist gets the closest one
    let unknown = xpl(&dir, &["anchors", "demo", "tour:tal"]);
    assert_eq!(unknown.code, 1);
    assert!(unknown.err.contains("Did you mean: tour:talk"));
}

#[test]
fn does_not_elide_a_line_or_two_that_would_be_no_saving() {
    // concept:retry-policy's first anchor is 12 lines (72-83)
    let fits = xpl(
        &DEMO,
        &[
            "anchors",
            "demo",
            "concept:retry-policy",
            "--max-lines",
            "10",
        ],
    );
    let first = &fits.out[..fits.out.find("  2. config").expect("a second anchor")];
    assert!(!first.contains("elided"));
    assert_eq!(code(first).len(), 12);
    let cut = xpl(
        &DEMO,
        &[
            "anchors",
            "demo",
            "concept:retry-policy",
            "--max-lines",
            "9",
        ],
    );
    assert!(cut.out.contains("... 3 lines elided (78-80);"));
}

#[test]
fn max_lines_2_keeps_the_start_and_says_how_many_lines_follow() {
    let out = xpl(&DEMO, &["anchors", "demo", DISPATCH, "--max-lines", "2"]).out;
    let all = lines(&out);
    assert!(is_match(all[2], r"^ {5}42 0│"));
    assert!(is_match(all[3], r"^ {5}43 1│"));
    assert_eq!(
        all[4],
        "     ... 45 lines elided (44-88); --full shows all, or `xpl show src/runner.ts#Runner.dispatch --lines 44-88`"
    );
}

#[test]
fn says_so_for_elements_that_exist_but_have_no_stored_anchors_and_fails_for_unknown_ones() {
    let bare = xpl(
        &DEMO,
        &[
            "anchors",
            "demo",
            "sym:src/runner.ts#Runner.start",
            "file:src/bus.ts",
        ],
    );
    assert_eq!(bare.code, 0);
    assert!(bare
        .out
        .contains("sym:src/runner.ts#Runner.start  (node)  no stored anchors"));
    assert!(bare
        .out
        .contains("file:src/bus.ts  (node)  no stored anchors"));
    let graph = xpl(&DEMO, &["anchors", "demo", "view:overview"]);
    assert!(graph
        .out
        .contains("view:overview  (graph view)  no stored anchors: a graph view has no anchors"));

    let unknown = xpl(&DEMO, &["anchors", "demo", "concept:retry"]);
    assert_eq!(unknown.code, 1);
    assert!(unknown.err.contains("no element \"concept:retry\" in demo"));
    assert!(unknown.err.contains("Did you mean: concept:retry-policy?"));
    let nothing = xpl(&DEMO, &["anchors", "demo", "zzz"]);
    assert_eq!(nothing.code, 1);
    assert!(nothing
        .err
        .contains("without ids lists every element with anchors"));
}

#[test]
fn an_explainer_without_anchors_says_so() {
    let dir = clone_dir(&INDEXED);
    xpl_ts(&dir, &["new", "empty"]);
    let result = xpl(&dir, &["anchors", "empty"]);
    assert_eq!(result.code, 0);
    assert_eq!(
        result.out,
        ".explainer/empty.explainer.json has no anchors yet"
    );
}

#[test]
fn json_gives_the_elements_their_anchors_and_the_lines_with_offsets() {
    let result = xpl_json(&DEMO, &["anchors", "demo", "dispatch:3"]);
    assert_eq!(result.code, 0);
    let json = result.json;
    assert_eq!(json["path"], ".explainer/demo.explainer.json");
    assert_eq!(json["maxLines"], 12);
    assert_eq!(
        json["anchors"],
        json!({ "total": 2, "counts": { "ok": 2, "moved": 0, "drifted": 0, "missing": 0 } })
    );
    assert_eq!(json["elements"].as_array().map(Vec::len), Some(1));
    let element = &json["elements"][0];
    assert_eq!(element["id"], "dispatch:3");
    assert_eq!(element["type"], "step");
    assert_eq!(element["view"], "view:dispatch");
    assert_eq!(element["origin"], "llm");
    let anchor = &element["anchors"][0];
    for (key, value) in [
        ("path", json!("views[1].steps[2].anchors[0]")),
        ("role", json!("call-site")),
        ("file", json!("src/runner.ts")),
        ("symbol", json!("Runner.dispatch")),
        ("span", json!({ "from": 34, "to": 36 })),
        ("where", json!("src/runner.ts#Runner.dispatch +34..36")),
        ("status", json!("ok")),
        ("range", json!({ "startLine": 76, "endLine": 78 })),
        (
            "lines",
            json!([
                { "line": 76, "offset": 34, "text": "        await this.queue.requeue(" },
                { "line": 77, "offset": 35, "text": "          job," },
                { "line": 78, "offset": 36, "text": "          backoff);" },
            ]),
        ),
    ] {
        assert_eq!(anchor[key], value, "{key}");
    }
    let capped = xpl_json(&DEMO, &["anchors", "demo", DISPATCH, "--max-lines", "2"]).json;
    assert_eq!(capped["elements"][0]["anchors"][0]["moreLines"], 45);
    assert_eq!(
        capped["elements"][0]["anchors"][0]["lines"]
            .as_array()
            .map(Vec::len),
        Some(2)
    );
    let missing = xpl_json(&DEMO, &["anchors", "demo", "zzz"]);
    assert_eq!(missing.code, 1);
    assert_eq!(missing.json["ok"], false);
}

// ─── xpl anchors after the code changed ─────────────────────────────────────────────────────────

/// `editFile(dir, "src/runner.ts", ...)`: three comment lines above `dispatch`.
fn three_lines_above_dispatch(text: &str) -> String {
    text.replace(
        "  async dispatch(): Promise<void> {",
        "  // one\n  // two\n  // three\n  async dispatch(): Promise<void> {",
    )
}

#[test]
fn shows_the_moved_code_at_its_new_lines_once_resolve_write_has_stored_the_move() {
    let dir = clone_dir(&DEMO);
    edit_file(&dir, "src/runner.ts", three_lines_above_dispatch);
    reindex(&dir);
    // the skill's flow: index, resolve --write, then look
    assert_eq!(xpl(&dir, &["resolve", "demo", "--write"]).code, 0);
    let out = xpl(&dir, &["anchors", "demo", "dispatch:3"]).out;
    let all = lines(&out);
    // (`resolve --write` stored the move, so it reads ok: same text, and the lines match the cache)
    assert_eq!(
        all[1],
        "  1. call-site  src/runner.ts#Runner.dispatch +34..36  ok  lines 79-81"
    );
    assert_eq!(all[2], "     79 34│         await this.queue.requeue(");
    assert!(!out.contains("still says"));
}

#[test]
fn says_when_the_explainer_file_s_cached_lines_are_out_of_date_another_index_was_given() {
    let dir = clone_dir(&DEMO);
    edit_file(&dir, "src/runner.ts", three_lines_above_dispatch);
    let indexed = build_index(&dir, &["--json"]);
    let path = serde_json::from_str::<Value>(&indexed.out).expect("the index report")["path"]
        .as_str()
        .expect("the path of the index")
        .to_string();
    // the explainer is still bound to the old index; look at the new one without saving anything
    let out = xpl(&dir, &["anchors", "demo", "dispatch:3", "--index", &path]).out;
    let all = lines(&out);
    assert_eq!(
        all[1],
        "  1. call-site  src/runner.ts#Runner.dispatch +34..36  moved  lines 79-81"
    );
    assert_eq!(
        all[2],
        "     (the guide file still says ok, lines 76-78: run `xpl resolve demo --write`)"
    );
    assert_eq!(all[3], "     79 34│         await this.queue.requeue(");
}

#[test]
fn a_drifted_span_shows_the_code_where_it_used_to_sit_marked_approximate_with_the_reason() {
    let dir = clone_dir(&DEMO);
    edit_file(&dir, "src/runner.ts", |text| {
        text.replace(
            "await this.queue.requeue(",
            "await this.queue.requeueLater(",
        )
    });
    reindex(&dir);
    assert_eq!(xpl(&dir, &["resolve", "demo", "--write"]).code, 0);
    let out = xpl(&dir, &["anchors", "demo", "dispatch:3"]).out;
    let all = lines(&out);
    assert_eq!(
        all[1],
        "  1. call-site  src/runner.ts#Runner.dispatch +34..36  drifted  lines 76-78"
    );
    assert!(all[2].contains("(approximate: the text changed"));
    assert!(all[3].contains("text of src/runner.ts#Runner.dispatch +34..36 changed"));
    assert_eq!(all[4], "     76 34│         await this.queue.requeueLater(");
    assert!(out.contains("drifted 1, missing 0"));
}

#[test]
fn a_missing_anchor_has_its_reason_with_where_the_code_went_and_no_code() {
    let dir = clone_dir(&DEMO);
    edit_file(&dir, "src/runner.ts", |text| {
        text.replace("async dispatch(", "async run(")
    });
    reindex(&dir);
    assert_eq!(xpl(&dir, &["resolve", "demo", "--write"]).code, 0);
    let out = xpl(&dir, &["anchors", "demo", "dispatch:3", DISPATCH]).out;
    let overlay_at = out
        .find(&format!("{DISPATCH}  (node"))
        .expect("the overlay");
    let step = &out[..overlay_at];
    let first = &step[step.find("1. call-site").expect("a call site")
        ..step.find("2. definition").expect("a definition")];
    assert!(!is_match(first, r"(?m)^ {5}\d+ +\d+│"));
    assert!(step.contains(
        "1. call-site  src/runner.ts#Runner.dispatch +34..36  missing  last known lines 76-78"
    ));
    // the span's text is found in the renamed method, at the same offsets
    assert!(step.contains(
        "the anchored lines now sit in sym:src/runner.ts#Runner.run (anchor: file: \"src/runner.ts\", symbol: \"Runner.run\", span: {from: 34, to: 36})"
    ));
    // the whole-symbol overlay finds its rename by size
    let overlay = &out[overlay_at..];
    assert!(overlay.contains("missing  last known lines 42-88"));
    assert!(overlay.contains(
        "Did you mean: sym:src/runner.ts#Runner.run (anchor: file: \"src/runner.ts\", symbol: \"Runner.run\")"
    ));
}

#[test]
fn marks_anchors_the_user_owns() {
    let dir = clone_dir(&DEMO);
    let patch = json!({
        "concepts": [
            {
                "id": "concept:retry-policy",
                "anchors": [{ "file": "src/runner.ts", "symbol": "Runner.dispatch", "role": "definition" }],
            },
            {
                "id": "concept:mine",
                "label": "Mine",
                "anchors": [{ "file": "src/bus.ts", "role": "usage" }],
            },
        ],
    });
    assert_eq!(apply_stdin(&dir, &patch, &["--actor", "user"]).code, 0);
    let out = xpl(
        &dir,
        &["anchors", "demo", "concept:retry-policy", "concept:mine"],
    )
    .out;
    assert!(
        out.contains("concept:retry-policy  (concept, llm, anchors owned by the user)  1 anchor")
    );
    assert!(out.contains("concept:mine  (concept, user)  1 anchor"));
}
