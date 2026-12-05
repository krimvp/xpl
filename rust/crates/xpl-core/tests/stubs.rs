//! Port of the two tests of `packages/core/test/stubs.test.ts` that need no `deriveGraph`, then `plan_stubs`
//! compared with TypeScript on the graph views of the committed explainers.
//!
//! The other 34 tests of `stubs.test.ts` derive a graph (`deriveGraph`, `expandStub`, `drillIn`): they
//! are in `stubs_derive.rs`.

mod common;

use common::assert_same_json;
use indexmap::IndexSet;
use serde_json::{json, Value};
use xpl_core::{
    is_folded_ghost_key, more_ghost_key, parse_ghost_key, parse_id, plan_stubs,
    resolve_stub_policy, rest_ghost_key, EdgeKind, Explainer, ExplainerModel, GhostKeyInfo,
    GhostKind, IndexModel, ParsedId, ResolvedStubPolicy, StubCandidate, StubDirection, StubMode,
    StubPlanOptions, SymbolIndex, DEFAULT_STUB_MAX, DEFAULT_STUB_MODE, MORE_IN, MORE_OUT,
    STUB_MODES,
};

fn policy(mode: StubMode, max: i64) -> ResolvedStubPolicy {
    ResolvedStubPolicy { mode, max }
}

// ─── stub policy: defaults and ids ──────────────────────────────────────────────────────────────

/// TypeScript also passes `{ max: NaN }`, which JSON cannot hold.
#[test]
fn resolve_stub_policy_fills_in_top_8_and_ignores_what_is_not_a_mode_or_a_count() {
    assert_eq!(resolve_stub_policy(None), policy(StubMode::Top, 8));
    assert_eq!(
        resolve_stub_policy(Some(&json!({}))),
        policy(StubMode::Top, DEFAULT_STUB_MAX)
    );
    assert_eq!(
        resolve_stub_policy(Some(&json!({ "mode": "all" }))),
        policy(StubMode::All, 8)
    );
    assert_eq!(
        resolve_stub_policy(Some(&json!({ "mode": "none", "max": 3 }))),
        policy(StubMode::None, 3)
    );
    assert_eq!(
        resolve_stub_policy(Some(&json!({ "max": 0 }))),
        policy(StubMode::Top, 0)
    );
    assert_eq!(
        resolve_stub_policy(Some(&json!({ "max": 2.9 }))),
        policy(StubMode::Top, 2)
    );
    for bad in [
        json!({ "mode": "some" }),
        json!({ "mode": 1 }),
        json!({ "max": -1 }),
        json!({ "max": "3" }),
        json!(5),
        json!("top"),
        json!(null),
        json!([]),
    ] {
        assert_eq!(
            resolve_stub_policy(Some(&bad)),
            policy(StubMode::Top, 8),
            "{bad}"
        );
    }
}

#[test]
fn names_folded_ghosts_ghost_rest_file_path_and_ghost_more_in_out_and_parses_them_back() {
    assert_eq!(rest_ghost_key("src/a.ts"), "rest:file:src/a.ts");
    assert_eq!(more_ghost_key(StubDirection::In), "more:in");
    assert_eq!(more_ghost_key(StubDirection::Out), "more:out");
    assert_eq!(
        parse_ghost_key("rest:file:src/a.ts"),
        GhostKeyInfo::Rest {
            path: "src/a.ts",
            file: "file:src/a.ts".to_string()
        }
    );
    assert_eq!(
        parse_ghost_key("more:in"),
        GhostKeyInfo::More {
            direction: StubDirection::In
        }
    );
    assert_eq!(
        parse_ghost_key("more:out"),
        GhostKeyInfo::More {
            direction: StubDirection::Out
        }
    );
    assert_eq!(
        parse_ghost_key("file:src/a.ts"),
        GhostKeyInfo::Target {
            target: "file:src/a.ts"
        }
    );
    assert_eq!(
        parse_ghost_key("grp:g"),
        GhostKeyInfo::Target { target: "grp:g" }
    );
    assert_eq!(
        parse_ghost_key("rest:file:"),
        GhostKeyInfo::Target {
            target: "rest:file:"
        }
    );
    assert!(is_folded_ghost_key("rest:file:src/a.ts"));
    assert!(is_folded_ghost_key("more:out"));
    assert!(!is_folded_ghost_key("dir:src"));
    // render ids parse as ghost / stub ids whose target / ghost is the key
    assert_eq!(
        parse_id("ghost:rest:file:src/a.ts"),
        ParsedId::Ghost {
            target: "rest:file:src/a.ts"
        }
    );
    assert_eq!(
        parse_id("stub:out:sym:hub.ts#Hub.run->ghost:more:out"),
        ParsedId::Stub {
            direction: StubDirection::Out,
            inside: "sym:hub.ts#Hub.run",
            ghost: "more:out",
        }
    );
}

// ─── Compared with TypeScript ───────────────────────────────────────────────────────────────────

/// `null` in the golden file stands for `undefined`; any other entry is JSON text.
fn loose(text: &Value) -> Option<Value> {
    text.as_str()
        .map(|text| serde_json::from_str(text).expect("JSON text"))
}

fn key_info(info: &GhostKeyInfo<'_>) -> Value {
    match info {
        GhostKeyInfo::Target { target } => json!({ "kind": "target", "target": target }),
        GhostKeyInfo::Rest { path, file } => json!({ "kind": "rest", "path": path, "file": file }),
        GhostKeyInfo::More { direction } => json!({ "kind": "more", "direction": direction }),
    }
}

#[test]
fn stub_policies_and_ghost_keys_read_as_typescript_reads_them() {
    let cases = common::model_cases("loose").remove(0);
    for case in cases["stubPolicy"].as_array().expect("stubPolicy") {
        let given = loose(&case[0]);
        let resolved = resolve_stub_policy(given.as_ref());
        assert_eq!(json!(resolved.mode), case[1]["mode"], "{case}");
        // a count is an `i64` here: one that is larger (1e300) is the largest `i64`, which is as good as
        // any number above the number of ghosts
        let max = case[1]["max"].as_f64().expect("a number");
        assert_eq!(resolved.max, max as i64, "{case}");
    }
    for case in cases["ghostKeys"].as_array().expect("ghostKeys") {
        let key = case[0].as_str().expect("a key");
        let info = parse_ghost_key(key);
        assert_same_json(&key_info(&info), &case[1], key);
        assert_eq!(json!(info.kind()), case[1]["kind"], "{key}");
        assert_eq!(is_folded_ghost_key(key), case[2], "{key}");
        assert_eq!(rest_ghost_key(key), case[3], "{key}");
    }
    assert_eq!(
        json!([
            more_ghost_key(StubDirection::In),
            more_ghost_key(StubDirection::Out),
            MORE_IN,
            MORE_OUT
        ]),
        cases["moreGhostKey"]
    );
    assert_eq!(
        json!([STUB_MODES, DEFAULT_STUB_MODE, DEFAULT_STUB_MAX]),
        cases["stubConstants"]
    );
}

fn candidate(entry: &Value) -> StubCandidate {
    StubCandidate {
        direction: StubDirection::parse(entry["direction"].as_str().unwrap()).expect("in or out"),
        inside: entry["inside"].as_str().unwrap().to_string(),
        target: entry["target"].as_str().unwrap().to_string(),
        kinds: common::strings(&entry["kinds"])
            .into_iter()
            .map(|kind| EdgeKind::parse(kind).expect("an edge kind"))
            .collect(),
        count: entry["count"].as_i64().expect("a count"),
    }
}

/// Plans every run of the views of one golden entry and compares it. A view holds the candidates
/// `deriveGraph` hands to `planStubs` and the ids it calls covered, and the plan for six policies with five
/// sets of hidden ids. With nothing hidden and the view's own policy, that plan is the stubs and ghosts of
/// the view as `deriveGraph` returns them (the TypeScript recorder checks that). Returns the kinds of the ghosts.
fn check_runs(m: &ExplainerModel<'_>, views: &Value, name: &str) -> Vec<GhostKind> {
    let mut kinds = Vec::new();
    for view in views.as_array().expect("views") {
        let candidates: Vec<StubCandidate> = view["candidates"]
            .as_array()
            .expect("candidates")
            .iter()
            .map(candidate)
            .collect();
        let covered: IndexSet<&str> = common::strings(&view["covered"]).into_iter().collect();
        for run in view["runs"].as_array().expect("runs") {
            let hidden: IndexSet<String> = common::strings(&run["hidden"])
                .into_iter()
                .map(str::to_string)
                .collect();
            let plan = plan_stubs(
                &candidates,
                &StubPlanOptions {
                    model: m,
                    policy: serde_json::from_value(run["policy"].clone()).expect("a policy"),
                    covered: &|id| covered.contains(id),
                    hidden: &hidden,
                },
            );
            assert_same_json(
                &serde_json::to_value(&plan).expect("a plan is JSON"),
                &run["plan"],
                &format!(
                    "{name}: {} with {} hiding {}",
                    view["view"], run["policy"], run["hidden"]
                ),
            );
            kinds.extend(plan.ghosts.iter().map(|ghost| ghost.kind));
        }
    }
    kinds
}

#[test]
fn plan_stubs_plans_the_graph_views_of_the_committed_explainers_as_typescript_does() {
    let mut ghosts = 0;
    for golden in common::golden_models() {
        let m = ExplainerModel::new(&golden.explainer, &golden.index);
        ghosts += check_runs(&m, &golden.answers["stubs"], &golden.name).len();
    }
    // the fixtures alone: three views with 25 runs each
    assert!(ghosts >= 150, "{ghosts} ghosts");
}

/// The worlds of `stubs.test.ts`, where the plan has work to do: a file shown in part (a rest ghost), more
/// ghosts than fit (the overflow ghosts), equal counts, stored edges that leave the view, groups, hidden
/// ghosts and stubs.
#[test]
fn plan_stubs_folds_and_ranks_ghosts_as_typescript_does() {
    let worlds = common::model_cases("stubWorlds");
    assert!(worlds.len() >= 5);
    let mut kinds = Vec::new();
    for world in &worlds {
        let name = world["name"].as_str().expect("a name");
        let index: SymbolIndex = serde_json::from_value(world["index"].clone()).expect("an index");
        let index = IndexModel::new(index);
        let explainer = Explainer::from_value(world["explainer"].clone()).expect("an object");
        let m = ExplainerModel::new(&explainer, &index);
        kinds.extend(check_runs(&m, &world["stubs"], name));
    }
    let count = |kind: GhostKind| kinds.iter().filter(|&&k| k == kind).count();
    assert!(count(GhostKind::Target) > 1000, "plain ghosts");
    assert!(count(GhostKind::Rest) > 40, "rest ghosts");
    assert!(count(GhostKind::More) > 150, "overflow ghosts");
}
