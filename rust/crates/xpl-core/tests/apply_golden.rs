//! `apply_patch` and the user edits against TypeScript's `applyPatch` and user-edits.ts on recorded and generated
//! inputs.
//!
//! - `tests/golden/apply.cases.json`: calls of `applyPatch` that the unit tests of core, cli and the viewer make
//!   (all of core's, a sample of the others), with the explainer, the patch, the index, the actor and the texts
//!   each read. `apply.all.json` holds every call; `regenerate.sh` writes it and git ignores it (it is about
//!   12 MB), and the test that reads it passes without it.
//! - `tests/golden/<name>.apply.json`: patches of every kind on the committed explainers of the ts, py and go
//!   fixtures (and xpl's own, when it was built on this machine), by both actors; the same with the code moved
//!   (drifted anchors), with an element owned by the user, and on the explainer changed one field at a time.
//!
//! - `tests/golden/user-edits.cases.json`: `makeUserEdit`, `makeGraphEdits` and `applyUserEdits` on the committed
//!   explainers of the fixtures; the `applyUserEdits` calls of the unit tests are in `apply.cases.json`.
//!
//! Each answer must be the same text as TypeScript's: `ok`, `changed`, the issues and the whole explainer; for
//! user edits the edits made, the explainer and the inverse edits, or the message thrown.

mod common;

use common::*;
use serde_json::Value;
use xpl_core::Actor;

/// Replays every recorded call of one file; returns how many were compared.
fn replay_calls(name: &str) -> Option<usize> {
    let golden = recorded_applies(name)?;
    let mut found = Differences::default();
    let mut skipped = 0;
    for (n, call) in golden.calls.iter().enumerate() {
        let actor = call.actor.as_str().and_then(Actor::parse);
        let Some(actor) = actor.filter(|_| call.input != serde_json::json!({ "undefined": true }))
        else {
            // an actor that is neither llm nor user, or a patch that is `undefined`: TypeScript's types rule
            // them out, and Rust's cannot carry them
            skipped += 1;
            continue;
        };
        let answer = apply_answer(
            &call.explainer,
            &call.input,
            &golden.indexes[call.index],
            &call.texts(),
            actor,
        );
        let what = || format!("{name} call {n} ({} > {})", call.file, call.test);
        same_apply(&mut found, &what, &call.explainer, &answer, &call.result);
    }
    let seen = found.seen();
    found.finish();
    eprintln!(
        "{name}: {} calls compared, {skipped} skipped",
        golden.calls.len() - skipped
    );
    Some(seen)
}

#[test]
fn every_recorded_call_of_the_unit_tests_answers_as_in_typescript() {
    assert!(
        replay_calls("apply.cases.json").is_some(),
        "apply.cases.json is committed"
    );
}

#[test]
fn every_call_of_the_full_recording_answers_as_in_typescript() {
    if replay_calls("apply.all.json").is_none() {
        eprintln!("apply.all.json is not here: run tests/golden/regenerate.sh --cases to write it");
    }
}

fn actor_of(value: &Value) -> Actor {
    Actor::parse(value.as_str().expect("an actor")).expect("llm or user")
}

#[test]
fn patches_on_the_committed_explainers_answer_as_in_typescript() {
    for golden in golden_applies() {
        let mut found = Differences::default();
        let name = &golden.name;
        for (n, entry) in golden.answers["patches"]
            .as_array()
            .expect("patches")
            .iter()
            .enumerate()
        {
            let (patch, actor, reader) = (
                &entry[0],
                actor_of(&entry[1]),
                entry[2].as_str().expect("a reader"),
            );
            let answer = apply_answer(
                &golden.explainer,
                patch,
                &golden.index,
                &golden.texts(reader),
                actor,
            );
            let what = || format!("{name} patch {n} ({reader}, {}): {patch}", actor.as_str());
            same_apply(&mut found, &what, &golden.explainer, &answer, &entry[3]);
        }
        for section in ["locked", "mutations"] {
            for (n, entry) in golden.answers[section]
                .as_array()
                .expect("a list")
                .iter()
                .enumerate()
            {
                let ex = changed(&golden.explainer, &entry[0]);
                let (patch, actor) = (&entry[1], actor_of(&entry[2]));
                let answer = apply_answer(&ex, patch, &golden.index, &golden.texts("real"), actor);
                let what = || {
                    format!(
                        "{name} {section} {n} ({}): {} then {patch}",
                        actor.as_str(),
                        entry[0]
                    )
                };
                same_apply(&mut found, &what, &ex, &answer, &entry[3]);
            }
        }
        eprintln!("{name}: {} answers compared", found.seen());
        found.finish();
    }
}

/// What `applyUserEdits` answers as golden.mts writes it: `{ ex, inverse }` with the explainer whole, or
/// `{ throws, conflict }` (`conflict` is `null` for what is not a `UserEditError`).
fn user_edits_answer(
    explainer: &Value,
    input: &Value,
    index: &xpl_core::IndexModel,
    texts: &xpl_core::TextCache<'_>,
) -> Value {
    let explainer =
        xpl_core::Explainer::from_value(explainer.clone()).expect("an explainer is an object");
    match xpl_core::apply_user_edits(&explainer, input, index, texts) {
        Ok(result) => {
            serde_json::json!({ "ex": result.explainer.into_value(), "inverse": result.inverse })
        }
        Err(xpl_core::UserEditFailure::Edit(error)) => {
            serde_json::json!({ "throws": error.message, "conflict": error.conflict })
        }
        Err(xpl_core::UserEditFailure::Thrown(error)) => {
            serde_json::json!({ "throws": error.message, "conflict": null })
        }
    }
}

fn replay_user_edits(name: &str) -> Option<usize> {
    let golden = recorded_applies(name)?;
    let mut found = Differences::default();
    for (n, call) in golden.user_edits.iter().enumerate() {
        let answer = user_edits_answer(
            &call.explainer,
            &call.input,
            &golden.indexes[call.index],
            &call.texts(),
        );
        let what = || format!("{name} user edits {n} ({} > {})", call.file, call.test);
        if call.result.get("throws").is_some() {
            found.same_text(what, &answer, &call.result);
            continue;
        }
        let whole = changed(&call.explainer, &call.result["ex"]);
        found.same_text(|| format!("{} (explainer)", what()), &answer["ex"], &whole);
        found.same_text(
            || format!("{} (inverse)", what()),
            &answer["inverse"],
            &call.result["inverse"],
        );
    }
    found.finish();
    eprintln!(
        "{name}: {} calls of applyUserEdits compared",
        golden.user_edits.len()
    );
    Some(golden.user_edits.len())
}

#[test]
fn every_recorded_call_of_apply_user_edits_answers_as_in_typescript() {
    assert!(
        replay_user_edits("apply.cases.json").is_some_and(|n| n > 0),
        "apply.cases.json is committed"
    );
    replay_user_edits("apply.all.json");
}

/// What a user-edit function answers as `user-edits.cases.json` writes it: `{ ok }` or `{ throws, conflict }`.
fn edit_answer<T>(
    result: Result<T, xpl_core::UserEditFailure>,
    ok: impl FnOnce(T) -> Value,
) -> Value {
    match result {
        Ok(value) => serde_json::json!({ "ok": ok(value) }),
        Err(xpl_core::UserEditFailure::Edit(error)) => {
            serde_json::json!({ "throws": error.message, "conflict": error.conflict })
        }
        Err(xpl_core::UserEditFailure::Thrown(error)) => {
            serde_json::json!({ "throws": error.message, "conflict": null })
        }
    }
}

/// Compares what `applyUserEdits` answered on `given` with the golden `{ ok: { ex: changes, inverse } }` or
/// `{ throws, conflict }`.
fn same_user_edits(
    found: &mut Differences,
    what: &dyn Fn() -> String,
    given: &Value,
    actual: Value,
    expected: &Value,
) {
    if expected.get("ok").is_none() || actual.get("ok").is_none() {
        return found.same_text(what, &actual, expected);
    }
    let whole = changed(given, &expected["ok"]["ex"]);
    found.same_text(
        || format!("{} (explainer)", what()),
        &actual["ok"]["ex"],
        &whole,
    );
    found.same_text(
        || format!("{} (inverse)", what()),
        &actual["ok"]["inverse"],
        &expected["ok"]["inverse"],
    );
}

fn graph_edit_of(action: &Value) -> xpl_core::GraphEdit {
    use xpl_core::GraphEdit;
    let text = |key: &str| action[key].as_str().expect("text").to_string();
    let ids = |key: &str| -> Vec<String> {
        action[key]
            .as_array()
            .expect("ids")
            .iter()
            .map(|id| id.as_str().expect("an id").to_string())
            .collect()
    };
    match action["type"].as_str().expect("a type") {
        "group" => GraphEdit::Group {
            id: text("id"),
            label: text("label"),
            members: ids("members"),
        },
        "ungroup" => GraphEdit::Ungroup { id: text("id") },
        "hide" => GraphEdit::Hide { ids: ids("ids") },
        "restore" => GraphEdit::Restore { ids: ids("ids") },
        "pin" => GraphEdit::Pin {
            id: text("id"),
            position: action["position"].clone(),
        },
        "reset" => GraphEdit::Reset {
            ids: action.get("ids").map(|_| ids("ids")),
        },
        other => panic!("no action {other}"),
    }
}

#[test]
fn user_edits_on_the_committed_explainers_answer_as_in_typescript() {
    let cases = golden_list("user-edits.cases.json", "fixtures");
    for golden in golden_applies() {
        let name = &golden.name;
        let Some(entry) = cases.iter().find(|entry| entry[0] == *name.as_str()) else {
            assert_eq!(name, "xpl", "user-edits.cases.json has {name}");
            continue;
        };
        let (answers, index, texts) = (&entry[1], &golden.index, golden.texts("real"));
        let ex = xpl_core::Explainer::from_value(golden.explainer.clone()).expect("an object");
        let apply = |ex: &xpl_core::Explainer, input: &Value| {
            edit_answer(
                xpl_core::apply_user_edits(ex, input, index, &texts),
                |r| serde_json::json!({ "ex": r.explainer.into_value(), "inverse": r.inverse }),
            )
        };
        let mut found = Differences::default();
        for (n, case) in answers["edits"]
            .as_array()
            .expect("edits")
            .iter()
            .enumerate()
        {
            let collection =
                xpl_core::EditCollection::parse(case[0].as_str().expect("a collection"))
                    .expect("known");
            let after = case[2].as_object().expect("fields");
            let made = xpl_core::make_user_edit(
                &ex,
                index,
                collection,
                case[1].as_str().expect("an id"),
                after,
            );
            let made = edit_answer(made, |edit| edit.to_value());
            found.same_text(
                || format!("{name} makeUserEdit {n}: {}", case[2]),
                &made,
                &case[3],
            );
            if !case[4].is_null() {
                let input = Value::Array(vec![made["ok"].clone()]);
                let what = || format!("{name} applyUserEdits of edit {n}");
                same_user_edits(
                    &mut found,
                    &what,
                    &golden.explainer,
                    apply(&ex, &input),
                    &case[4],
                );
            }
        }
        for (n, case) in answers["boundary"]
            .as_array()
            .expect("boundary")
            .iter()
            .enumerate()
        {
            let what = || format!("{name} boundary {n}: {}", case[0]);
            same_user_edits(
                &mut found,
                &what,
                &golden.explainer,
                apply(&ex, &case[0]),
                &case[1],
            );
        }
        for (n, case) in answers["graph"]
            .as_array()
            .expect("graph")
            .iter()
            .enumerate()
        {
            let given = changed(&golden.explainer, &case[2]);
            let variant = xpl_core::Explainer::from_value(given.clone()).expect("an object");
            let view = case[0].as_str().expect("a view");
            let made = xpl_core::make_graph_edits(&variant, index, view, &graph_edit_of(&case[3]));
            let made = edit_answer(made, |edits| {
                Value::Array(edits.iter().map(|e| e.to_value()).collect())
            });
            let what = || {
                format!(
                    "{name} makeGraphEdits {n} ({}, {}): {}",
                    case[0], case[1], case[3]
                )
            };
            found.same_text(what, &made, &case[4]);
            if !case[5].is_null() {
                let what = || format!("{name} applyUserEdits of graph edits {n}");
                same_user_edits(
                    &mut found,
                    &what,
                    &given,
                    apply(&variant, &made["ok"]),
                    &case[5],
                );
            }
        }
        eprintln!("{name}: {} user-edit answers compared", found.seen());
        found.finish();
    }
}
