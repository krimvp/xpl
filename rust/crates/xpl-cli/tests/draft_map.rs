//! Port of `packages/cli/test/draft-map.test.ts`. `xpl draft map`: the quick map of a whole project. Every code file
//! outside tests gets a box with a name and a one-sentence summary to write, and the TODO carries what the index
//! knows about the file; every folder is a box that opens the map of its own files. Run again after the code
//! changed, it drafts only what is new and drops what is gone, keeping the text already written. With a change
//! recorded, it adds a tour of the changed files.
//!
//! `index`, `new`, `change`, `resolve`, `apply`, `validate`, `lint` and `status` are not ported yet: they run in the
//! TypeScript CLI.

mod common;
mod draft_common;

use common::{
    copy_fixture, git, index_dir, make_temp_dir_named, read_file, write_file, xpl, xpl_json, xpl_ts,
};
use draft_common::*;
use serde_json::{json, Value};
use xpl_cli::draft_map::header_comment;

fn shop() -> String {
    let dir = make_temp_dir_named("xpl-map-");
    write_file(&dir, "README.md", "# shop\n\nSells things.\n");
    write_file(&dir, "package.json", "{ \"name\": \"shop\" }\n");
    // a file off the map (docs) that is not code: the note on files with no box leaves it out
    write_file(&dir, "docs/notes.txt", "Notes.\n");
    write_file(
        &dir,
        "src/main.ts",
        "// Starts the shop.\nimport { placeOrder } from \"./orders/place\";\n\nexport function main(): void {\n  placeOrder();\n}\n",
    );
    write_file(
        &dir,
        "src/orders/place.ts",
        "import { charge } from \"../payments/stripe\";\n\nexport function placeOrder(): number {\n  return charge(10);\n}\n",
    );
    write_file(
        &dir,
        "src/orders/cancel.ts",
        "export function cancelOrder(): void {}\n",
    );
    write_file(
        &dir,
        "src/payments/stripe.ts",
        "/** Charges a card. */\n\nexport function charge(amount: number): number {\n  return amount;\n}\n",
    );
    write_file(
        &dir,
        "src/orders/place.test.ts",
        "import { placeOrder } from \"./place\";\n\nexport function check(): void {\n  placeOrder();\n}\n",
    );
    dir
}

/// Drafts into a file, applies it and validates; the patch and the notes.
fn draft(dir: &str, guide: &str) -> (Value, Vec<String>) {
    let out = out_file("xpl-map-out-");
    let r = xpl(dir, &["draft", "map", guide, "-o", &out]);
    assert_eq!(r.code, 0, "{}{}", r.err, r.out);
    let json = xpl_json(dir, &["draft", "map", guide]);
    let applied = xpl_ts(dir, &["apply", guide, &out]);
    assert_eq!(applied.code, 0, "{}", applied.out);
    assert!(
        !applied.out.contains("warning"),
        "no warnings from apply: {}",
        applied.out
    );
    let validated = xpl_ts(dir, &["validate", guide]);
    assert!(
        validated.out.ends_with("no errors, no warnings"),
        "{}",
        validated.out
    );
    (read_patch(&out), notes_of(&json.json))
}

fn find_view<'a>(patch: &'a Value, id: &str) -> Option<&'a Value> {
    list(&patch["views"]).iter().find(|v| v["id"] == id)
}

fn find_node<'a>(patch: &'a Value, id: &str) -> Option<&'a Value> {
    list(&patch["nodes"]).iter().find(|n| n["id"] == id)
}

#[test]
fn maps_every_code_file_outside_tests_one_map_per_folder_with_what_the_index_knows_in_each_todo() {
    let dir = shop();
    index_dir(&dir);
    ts_ok(&dir, &["new", "shop"]);
    let (patch, notes) = draft(&dir, "shop");

    // the top level is below src (it holds all the code); a folder of one file is that file
    assert_eq!(
        view(&patch, "view:map")["include"],
        json!([
            "dir:src/orders",
            "file:src/main.ts",
            "file:src/payments/stripe.ts"
        ])
    );
    assert_eq!(view(&patch, "view:map")["boxText"], "summary");
    assert_eq!(
        view(&patch, "view:map-src-orders")["include"],
        json!(["file:src/orders/cancel.ts", "file:src/orders/place.ts"])
    );
    assert_eq!(
        *node(&patch, "dir:src/orders"),
        json!({
            "id": "dir:src/orders",
            "label": "TODO: 1-3 plain words for this part (now: orders)",
            "summary": "TODO: one plain sentence: what this part does for the project (2 files: `cancel.ts` and `place.ts`).",
            "opens": "view:map-src-orders",
        })
    );
    assert_eq!(
        *node(&patch, "file:src/orders/place.ts"),
        json!({
            "id": "file:src/orders/place.ts",
            "label": "TODO: 2-5 plain words for this file (now: place.ts)",
            "summary": "TODO: one plain sentence: what this file does for the project (defines `placeOrder`; used by `main.ts`; uses `stripe.ts`).",
        })
    );
    assert_eq!(
        node(&patch, "file:src/payments/stripe.ts")["summary"],
        "TODO: one plain sentence: what this file does for the project (header: \"Charges a card.\"; defines `charge`; used by `place.ts`)."
    );
    assert!(find_node(&patch, "file:src/orders/place.test.ts").is_none());
    // the start tour: the top map with the README's description, then each top folder at its most used file
    let tours: Vec<Value> = list(&patch["tours"])
        .iter()
        .map(|t| {
            json!([
                t["id"],
                list(&t["steps"])
                    .iter()
                    .map(|s| json!([s["view"], s["focus"], s["code"]]))
                    .collect::<Vec<_>>()
            ])
        })
        .collect();
    assert_eq!(
        json!(tours),
        json!([[
            "tour:map",
            [
                [
                    "view:map",
                    ["dir:src/orders", "file:src/main.ts", "file:src/payments/stripe.ts"],
                    [{ "file": "README.md", "span": { "from": 2, "to": 2 }, "role": "usage" }],
                ],
                [
                    "view:map",
                    ["dir:src/orders"],
                    [{ "file": "src/orders/place.ts", "symbol": "placeOrder", "role": "definition" }],
                ],
                // the last step: where a newcomer starts reading, at the entry file's `main`
                [
                    "view:map",
                    ["file:src/main.ts"],
                    [{ "file": "src/main.ts", "symbol": "main", "role": "definition" }],
                ],
            ],
        ]])
    );
    assert_eq!(
        tour_steps(&patch).last().expect("a step")["note"],
        "### Where to go next: TODO: where a newcomer starts reading, as a plain statement\n\nTODO: why to start at `src/main.ts`: what runs first and which parts it calls."
    );
    assert_eq!(
        notes,
        ["4 code files on 2 maps; 1 file left off (tests, examples, fixtures, docs, benchmarks, playgrounds, templates, demos and sandboxes); 2 files that are not code have no box: `README.md` and `package.json`"]
    );
    let lint = xpl_ts_json(&dir, &["lint", "shop"]);
    let rules: Vec<&String> = lint.json["counts"]
        .as_object()
        .expect("counts")
        .keys()
        .collect();
    assert_eq!(rules, ["todo-left"]);
}

#[test]
fn starts_a_newcomer_at_the_shallowest_file_with_a_main_function_else_at_the_shallowest_entry_name()
{
    let last_code = |entry: &str| -> Value {
        let dir = repo_with(
            "xpl-map-entry-",
            &[
                (
                    "src/index.ts",
                    "import { run } from \"../tools/run/start\";\n\nexport function boot(): void {\n  run();\n}\n",
                ),
                (
                    "tools/run/start.ts",
                    &format!("export function run(): void {{}}\n\nexport function {entry}(): void {{\n  run();\n}}\n"),
                ),
                (
                    "src/cli/sub/main.ts",
                    &format!("import {{ boot }} from \"../../index\";\n\nexport function {entry}(): void {{\n  boot();\n}}\n"),
                ),
            ],
            "m",
        );
        let json = xpl_json(&dir, &["draft", "map", "m"]);
        assert_eq!(json.code, 0, "{}", json.out);
        tour_steps(&json.json["patch"]).last().expect("a step")["code"].clone()
    };
    // a `main` beats an entry name, and the shallower `main` beats the deeper one
    assert_eq!(
        last_code("main"),
        json!([{ "file": "tools/run/start.ts", "symbol": "main", "role": "definition" }])
    );
    // no `main` anywhere: the shallowest entry name, at its first definition
    assert_eq!(
        last_code("go"),
        json!([{ "file": "src/index.ts", "symbol": "boot", "role": "definition" }])
    );
}

#[test]
fn starts_a_java_newcomer_at_the_class_with_static_void_main() {
    let dir = copy_fixture("java-jobrunner");
    index_dir(&dir);
    ts_ok(&dir, &["new", "m"]);
    let json = xpl_json(&dir, &["draft", "map", "m"]);
    assert_eq!(json.code, 0, "{}", json.out);
    assert_eq!(
        tour_steps(&json.json["patch"]).last().expect("a step")["code"],
        json!([{ "file": "src/main/java/jobrunner/Main.java", "symbol": "Main.main", "role": "definition" }])
    );
    assert!(!notes_of(&json.json)
        .join("\n")
        .contains("no entry file found"));
}

#[test]
fn shows_the_requests_of_the_screen_code_to_the_server_routes_as_an_arrow_between_their_folders() {
    let dir = repo_with(
        "xpl-map-",
        &[
            (
                "web/orders.ts",
                "export function loadOrders() {\n  return fetch(\"/api/orders\");\n}\n",
            ),
            (
                "web/main.ts",
                "import { loadOrders } from \"./orders\";\nloadOrders();\n",
            ),
            (
                "server/orders.ts",
                "export function listOrders(req, res) {\n  res.json([]);\n}\n",
            ),
            (
                "server/app.ts",
                "import express from \"express\";\nimport { listOrders } from \"./orders\";\nconst app = express();\napp.get(\"/api/orders\", listOrders);\n",
            ),
        ],
        "shop",
    );
    let (patch, _) = draft(&dir, "shop");
    assert_eq!(
        view(&patch, "view:map")["include"],
        json!(["dir:server", "dir:web"])
    );
    let status = xpl_ts_json(&dir, &["status", "shop"]);
    let map = by(&status.json["views"], "id", "view:map");
    let unexplained: Vec<&Value> = list(&map["edges"]["unexplained"])
        .iter()
        .map(|e| &e["id"])
        .collect();
    assert_eq!(
        json!(unexplained),
        json!(["edge:requests:dir:web->dir:server"])
    );
}

#[test]
fn leaves_off_files_that_define_and_use_nothing_such_as_a_package_s_docstring_only_init_py() {
    let dir = repo_with(
        "xpl-map-",
        &[
            ("app/__init__.py", "\"\"\"The app package.\"\"\"\n"),
            (
                "app/routes/__init__.py",
                "\"\"\"API routes package.\"\"\"\n",
            ),
            (
                "app/routes/orders.py",
                "def list_orders():\n    return []\n",
            ),
            ("app/routes/users.py", "def list_users():\n    return []\n"),
            (
                "app/main.py",
                "from app.routes.orders import list_orders\n\nlist_orders()\n",
            ),
        ],
        "shop",
    );
    let (patch, notes) = draft(&dir, "shop");
    assert_eq!(
        view(&patch, "view:map")["include"],
        json!(["dir:app/routes", "file:app/main.py"])
    );
    assert_eq!(
        view(&patch, "view:map-app-routes")["include"],
        json!(["file:app/routes/orders.py", "file:app/routes/users.py"])
    );
    assert_eq!(
        notes,
        ["3 code files on 2 maps; 0 files left off (tests, examples, fixtures, docs, benchmarks, playgrounds, templates, demos and sandboxes); 2 empty files left off (they define and use nothing)"]
    );
}

#[test]
fn run_again_drafts_only_new_files_and_drops_the_boxes_of_files_that_are_gone() {
    let dir = shop();
    index_dir(&dir);
    ts_ok(&dir, &["new", "shop"]);
    draft(&dir, "shop");

    std::fs::remove_file(format!("{dir}/src/orders/cancel.ts")).expect("removed");
    write_file(
        &dir,
        "src/orders/refund.ts",
        "export function refund(): void {}\n",
    );
    index_dir(&dir);
    ts_ok(&dir, &["resolve", "shop", "--write"]);
    let (patch, _) = draft(&dir, "shop");

    assert_eq!(
        patch["views"],
        json!([{
            "id": "view:map-src-orders",
            "type": "graph",
            "includeAdd": ["file:src/orders/refund.ts"],
            "includeRemove": ["file:src/orders/cancel.ts"],
        }])
    );
    assert_eq!(
        patch["nodes"],
        json!([{
            "id": "file:src/orders/refund.ts",
            "label": "TODO: 2-5 plain words for this file (now: refund.ts)",
            "summary": "TODO: one plain sentence: what this file does for the project (defines `refund`).",
        }])
    );
    assert_eq!(patch["remove"], json!(["file:src/orders/cancel.ts"]));
    assert!(patch.get("tours").is_none());
}

#[test]
fn run_again_carries_the_written_name_and_sentence_of_a_moved_file_to_its_new_path() {
    let dir = shop();
    git(&dir, &["init", "-q", "-b", "main"]);
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "-m", "base"]);
    index_dir(&dir);
    ts_ok(&dir, &["new", "shop"]);
    draft(&dir, "shop");
    let written = out_file("xpl-map-text-");
    std::fs::write(
        &written,
        json!({
            "nodes": [{
                "id": "file:src/orders/place.ts",
                "label": "Place an order",
                "summary": "Charges the card for a new order.",
            }],
        })
        .to_string(),
    )
    .expect("written");
    ts_ok(&dir, &["apply", "shop", &written]);

    git(
        &dir,
        &["mv", "src/orders/place.ts", "src/orders/checkout.ts"],
    );
    let main = read_file(&dir, "src/main.ts").replacen("./orders/place", "./orders/checkout", 1);
    write_file(&dir, "src/main.ts", &main);
    git(&dir, &["commit", "-q", "-am", "rename"]);
    index_dir(&dir);
    ts_ok(&dir, &["resolve", "shop", "--write"]);
    let (patch, notes) = draft(&dir, "shop");

    assert_eq!(
        patch["nodes"],
        json!([{
            "id": "file:src/orders/checkout.ts",
            "label": "Place an order",
            "summary": "Charges the card for a new order.",
        }])
    );
    assert_eq!(patch["remove"], json!(["file:src/orders/place.ts"]));
    // the start tour's step for the folder shows its code at the new path
    let tours: Vec<Value> = list(&patch["tours"])
        .iter()
        .map(|t| {
            json!([
                t["id"],
                list(&t["steps"])
                    .iter()
                    .map(|s| json!([s["id"], s["code"]]))
                    .collect::<Vec<_>>()
            ])
        })
        .collect();
    assert_eq!(
        json!(tours),
        json!([[
            "tour:map",
            [
                ["t1", [{ "file": "README.md", "span": { "from": 2, "to": 2 }, "role": "usage" }]],
                ["t2", [{ "file": "src/orders/checkout.ts", "symbol": "placeOrder", "role": "definition" }]],
                ["t3", [{ "file": "src/main.ts", "symbol": "main", "role": "definition" }]],
            ],
        ]])
    );
    assert_eq!(
        notes,
        [
            "4 code files on 2 maps; 1 file left off (tests, examples, fixtures, docs, benchmarks, playgrounds, templates, demos and sandboxes); 2 files that are not code have no box: `README.md` and `package.json`",
            "1 moved file keeps its text: src/orders/place.ts -> src/orders/checkout.ts",
        ]
    );
}

#[test]
fn with_a_change_recorded_adds_a_tour_of_the_changed_files_on_their_folder_s_map() {
    let dir = shop();
    git(&dir, &["init", "-q", "-b", "main"]);
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "-m", "base"]);
    write_file(
        &dir,
        "src/orders/place.ts",
        "import { charge } from \"../payments/stripe\";\n\nexport function placeOrder(): number {\n  return charge(20);\n}\n",
    );
    write_file(
        &dir,
        "src/orders/refund.ts",
        "export function refund(): void {}\n",
    );
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "-m", "head"]);
    let head = git(&dir, &["rev-parse", "--short=7", "HEAD"]);
    index_dir(&dir);
    ts_ok(&dir, &["new", "shop"]);
    ts_ok(&dir, &["change", "shop", "HEAD~1..HEAD"]);
    let (patch, _) = draft(&dir, "shop");

    let tour = by(&patch["tours"], "id", &format!("tour:changes-{head}"));
    assert_eq!(
        tour["summary"],
        "TODO: what was asked for, in the words of whoever asked. TODO: what was done and where it stands; name anything deleted."
    );
    assert_eq!(
        tour["steps"],
        json!([
            {
                "id": "t1",
                "view": "view:map-src-orders",
                "focus": ["file:src/orders/place.ts"],
                "note": "### TODO: what changed in this file, as a plain statement\n\nTODO: what changed here and how it serves what was asked, in one or two plain sentences (changed: `placeOrder`).",
                "code": [{
                    "file": "src/orders/place.ts",
                    "symbol": "placeOrder",
                    "span": { "from": 1, "to": 1 },
                    "role": "definition",
                }],
                "editor": { "primary": "src/orders/place.ts" },
            },
            {
                "id": "t2",
                "view": "view:map-src-orders",
                "focus": ["file:src/orders/refund.ts"],
                "note": "### TODO: what this new file is for, as a plain statement\n\nTODO: what it does and how it serves what was asked, in one or two plain sentences (new: `refund`).",
                "code": [{ "file": "src/orders/refund.ts", "symbol": "refund", "role": "definition" }],
                "editor": { "primary": "src/orders/refund.ts" },
            },
        ])
    );
}

mod header_comment {
    use super::header_comment;

    fn header(text: &str) -> Option<String> {
        let lines: Vec<&str> = text.split('\n').collect();
        header_comment(Some(&lines))
    }

    #[test]
    fn reads_the_first_sentence_of_a_comment_that_opens_the_file() {
        assert_eq!(
            header("// Starts the shop. Reads the config first.\nimport x from 'y';").as_deref(),
            Some("Starts the shop.")
        );
        assert_eq!(
            header("// Package queue holds the jobs.\npackage queue").as_deref(),
            Some("Package queue holds the jobs.")
        );
        assert_eq!(
            header("#!/usr/bin/env python\n\"\"\"Command line of the runner.\"\"\"\n\nimport sys")
                .as_deref(),
            Some("Command line of the runner.")
        );
        assert_eq!(
            header("/**\n * Text helpers.\n * @module text\n */\n\nexport const a = 1;").as_deref(),
            Some("Text helpers.")
        );
    }

    #[test]
    fn skips_a_license_or_banner_comment_and_reads_the_comment_after_it() {
        // ky's source/index.ts opens with a preserved banner, then an import
        assert_eq!(
            header("/*! MIT License © Sindre Sorhus */\n\nimport {Ky} from './core/Ky.js';"),
            None
        );
        // a `/*!` banner without a license word is a banner too
        assert_eq!(
            header("/*! Tiny HTTP client based on fetch. */\n\nimport {Ky} from './core/Ky.js';"),
            None
        );
        assert_eq!(
            header(
                "// Copyright 2024 The Authors.\n// SPDX-License-Identifier: Apache-2.0\n\n// Package queue holds the jobs.\npackage queue"
            )
            .as_deref(),
            Some("Package queue holds the jobs.")
        );
        assert_eq!(
            header(
                "# Licensed under the MIT license.\n\n\"\"\"Retries failed jobs.\"\"\"\nimport x"
            )
            .as_deref(),
            Some("Retries failed jobs.")
        );
        // the word alone is no banner
        assert_eq!(
            header("// Checks the license field of a package.\nimport x from 'y';").as_deref(),
            Some("Checks the license field of a package.")
        );
    }

    #[test]
    fn is_not_the_doc_of_the_first_declaration_nor_code() {
        assert_eq!(
            header("/** Payload of a job. */\nexport interface Job {}"),
            None
        );
        assert_eq!(header("export function a() {}\n// later"), None);
    }
}

/// Two chains of 16 files each in one folder: a1 -> a2 -> ... -> a16 and b1 -> ... -> b16.
fn crowded() -> String {
    let dir = make_temp_dir_named("xpl-map-crowded-");
    write_file(&dir, "package.json", "{ \"name\": \"big\" }\n");
    for team in ["a", "b"] {
        for i in 1..=16 {
            let next = if i < 16 {
                format!(
                    "import {{ {team}{} }} from \"./{team}{}\";\n\n",
                    i + 1,
                    i + 1
                )
            } else {
                String::new()
            };
            let body = if i < 16 {
                format!("  return {team}{}() + 1;", i + 1)
            } else {
                "  return 1;".to_string()
            };
            write_file(
                &dir,
                &format!("src/{team}{i}.ts"),
                &format!("{next}export function {team}{i}(): number {{\n{body}\n}}\n"),
            );
        }
    }
    dir
}

#[test]
fn groups_files_that_use_each_other_each_group_is_a_box_that_opens_the_map_of_its_files() {
    let dir = crowded();
    index_dir(&dir);
    ts_ok(&dir, &["new", "big"]);
    let (patch, notes) = draft(&dir, "big");
    let groups: Vec<&Value> = list(&patch["nodes"])
        .iter()
        .filter(|n| text(&n["id"]).starts_with("grp:"))
        .collect();
    // every file is in a group of at most 8 files of one chain
    let total: usize = groups.iter().map(|g| list(&g["members"]).len()).sum();
    assert_eq!(total, 32);
    for g in &groups {
        let members = texts(&g["members"]);
        assert!(members.len() <= 8);
        let teams: std::collections::BTreeSet<char> = members
            .iter()
            .map(|m| m["file:src/".len()..].chars().next().expect("a name"))
            .collect();
        assert_eq!(teams.len(), 1);
        assert!(
            text(&g["label"]).starts_with("TODO: 1-3 plain words for what these files do together")
        );
        assert_eq!(view(&patch, text(&g["opens"]))["include"], g["members"]);
    }
    // the folder's map shows the groups, not their files
    let ids: Vec<&Value> = groups.iter().map(|g| &g["id"]).collect();
    assert_eq!(view(&patch, "view:map")["include"], json!(ids));
    assert_eq!(
        notes,
        [
            "32 code files on 5 maps; 0 files left off (tests, examples, fixtures, docs, benchmarks, playgrounds, templates, demos and sandboxes); 1 file that is not code has no box: `package.json`",
            "no entry file found (no `main` function and no file with an entry name such as main, index, app or cli): the start tour has no step on where to start reading; add one if the project has a clear first file",
            "crowded maps get groups of files that use each other (the top: 4 groups of 32 files): name each group, or remove the ones that are not one job",
        ]
    );
}

#[test]
fn run_again_keeps_the_group_maps_and_drops_the_files_that_are_gone_from_them() {
    let dir = crowded();
    index_dir(&dir);
    ts_ok(&dir, &["new", "big"]);
    let (first, _) = draft(&dir, "big");
    let group = list(&first["nodes"])
        .iter()
        .find(|n| texts(&n["members"]).iter().any(|m| m == "file:src/a16.ts"))
        .expect("the group of a16")
        .clone();

    std::fs::remove_file(format!("{dir}/src/a16.ts")).expect("removed");
    write_file(
        &dir,
        "src/a15.ts",
        "export function a15(): number {\n  return 1;\n}\n",
    );
    write_file(
        &dir,
        "src/c1.ts",
        "export function c1(): number {\n  return 1;\n}\n",
    );
    index_dir(&dir);
    ts_ok(&dir, &["resolve", "big", "--write"]);
    let (patch, _) = draft(&dir, "big");

    assert_eq!(
        patch["views"],
        json!([
            { "id": "view:map", "type": "graph", "includeAdd": ["file:src/c1.ts"] },
            { "id": group["opens"], "type": "graph", "includeRemove": ["file:src/a16.ts"] },
        ])
    );
    let members: Vec<String> = texts(&group["members"])
        .into_iter()
        .filter(|m| m != "file:src/a16.ts")
        .collect();
    assert_eq!(
        *node(&patch, text(&group["id"])),
        json!({ "id": group["id"], "members": members })
    );
    assert_eq!(patch["remove"], json!(["file:src/a16.ts"]));
}

#[test]
fn opens_a_map_of_more_than_12_boxes_as_a_dependency_matrix_and_says_so_12_stay_boxes() {
    let dir = make_temp_dir_named("xpl-map-matrix-");
    write_file(&dir, "package.json", "{ \"name\": \"dense\" }\n");
    for i in 1..=13 {
        write_file(
            &dir,
            &format!("src/big/f{i}.ts"),
            &format!("export function f{i}(): number {{\n  return {i};\n}}\n"),
        );
    }
    for i in 1..=12 {
        write_file(
            &dir,
            &format!("src/small/g{i}.ts"),
            &format!("export function g{i}(): number {{\n  return {i};\n}}\n"),
        );
    }
    index_dir(&dir);
    ts_ok(&dir, &["new", "dense"]);
    let (patch, notes) = draft(&dir, "dense");
    let render = |folder: &str| -> Option<Value> {
        list(&patch["views"])
            .iter()
            .find(|v| v["scope"]["root"] == format!("dir:{folder}"))
            .expect("a map of the folder")
            .get("render")
            .cloned()
    };
    assert_eq!(render("src/big"), Some(json!("matrix")));
    assert_eq!(render("src/small"), None);
    assert!(notes
        .join("\n")
        .contains("open as a dependency matrix (`render: \"matrix\"`"));
    let _ = find_view(&patch, "view:map");
}
