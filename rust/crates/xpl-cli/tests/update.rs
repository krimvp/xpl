//! Port of `packages/cli/test/update.test.ts`.
//!
//! `xpl update <guide> [--since <rev>]`: one command after work on the code. It builds the index of the code as
//! it is, moves the guide to it, records the change since `<rev>`, and drafts the map again (only what is new or
//! gone, plus a tour of the change). It applies nothing: the new boxes still need their text.
//!
//! `xpl new` and `xpl apply` are not ported yet: the TypeScript CLI makes the guide and applies the patches.

mod common;

use common::{git, make_temp_dir_named, read_json, write_file, xpl, xpl_ts};
use serde_json::Value;
use xpl_cli::node_path::join;

fn shop() -> String {
    let dir = make_temp_dir_named("xpl-update-");
    write_file(&dir, "package.json", "{ \"name\": \"shop\" }\n");
    write_file(
        &dir,
        "src/main.ts",
        "import { placeOrder } from \"./orders/place\";\n\nexport function main(): number {\n  return placeOrder();\n}\n",
    );
    write_file(
        &dir,
        "src/orders/place.ts",
        "export function placeOrder(): number {\n  return 1;\n}\n",
    );
    write_file(
        &dir,
        "src/orders/cancel.ts",
        "export function cancelOrder(): void {}\n",
    );
    git(&dir, &["init", "-q", "-b", "main"]);
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "-m", "base"]);
    dir
}

fn ids(list: Option<&Value>) -> Vec<String> {
    list.and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .map(|item| item["id"].as_str().unwrap_or_default().to_string())
                .collect()
        })
        .unwrap_or_default()
}

fn read_patch(path: &str) -> Value {
    serde_json::from_str(&std::fs::read_to_string(path).expect("the patch")).expect("JSON")
}

#[test]
fn indexes_moves_the_guide_records_the_change_and_drafts_the_map_again_in_one_run() {
    let dir = shop();
    assert_eq!(xpl(&dir, &["index", "--precise", "off"]).code, 0);
    assert_eq!(xpl_ts(&dir, &["new", "shop"]).code, 0);
    let first = join(&[&make_temp_dir_named("xpl-update-out-"), "first.json"]);
    assert_eq!(xpl(&dir, &["draft", "map", "shop", "-o", &first]).code, 0);
    assert_eq!(xpl_ts(&dir, &["apply", "shop", &first]).code, 0);

    write_file(
        &dir,
        "src/orders/refund.ts",
        "export function refund(): void {}\n",
    );
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "-m", "refunds"]);
    let head = git(&dir, &["rev-parse", "HEAD"]);

    let out = join(&[&make_temp_dir_named("xpl-update-out-"), "update.json"]);
    let r = xpl(
        &dir,
        &[
            "update",
            "shop",
            "--since",
            "HEAD~1",
            "--precise",
            "off",
            "-o",
            &out,
        ],
    );
    assert_eq!(r.code, 0, "{}{}", r.err, r.out);
    assert!(r.out.contains(&format!("change: {}", &head[..7])));
    assert!(r.out.contains(&format!("draft: {out}")));

    let guide = read_json(&dir, ".explainer/shop.explainer.json");
    assert_eq!(guide["change"]["head"], Value::from(head.clone()));
    let commit = guide["index"]["commit"].as_str().expect("a commit");
    assert_eq!(commit, &head[..commit.len()]);
    let patch = read_patch(&out);
    assert_eq!(ids(patch.get("nodes")), ["file:src/orders/refund.ts"]);
    assert_eq!(
        ids(patch.get("tours")),
        [format!("tour:changes-{}", &head[..7])]
    );
    assert_eq!(xpl_ts(&dir, &["apply", "shop", &out]).code, 0);
}

#[test]
fn without_since_drafts_the_map_again_and_records_no_change() {
    let dir = shop();
    assert_eq!(xpl(&dir, &["index", "--precise", "off"]).code, 0);
    assert_eq!(xpl_ts(&dir, &["new", "shop"]).code, 0);
    let out = join(&[&make_temp_dir_named("xpl-update-out-"), "update.json"]);
    let r = xpl(&dir, &["update", "shop", "--precise", "off", "-o", &out]);
    assert_eq!(r.code, 0, "{}{}", r.err, r.out);
    assert!(r
        .out
        .contains("change: none recorded (pass --since <rev> to record one)"));
    let guide = read_json(&dir, ".explainer/shop.explainer.json");
    assert!(guide.get("change").is_none());
    let patch = read_patch(&out);
    assert_eq!(ids(patch.get("views")), ["view:map", "view:map-src-orders"]);
}
