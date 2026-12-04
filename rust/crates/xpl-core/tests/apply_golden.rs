//! `apply_patch` against TypeScript's `applyPatch` on recorded and generated inputs.
//!
//! - `tests/golden/apply.cases.json`: calls of `applyPatch` that the unit tests of core, cli and the viewer make
//!   (all of core's, a sample of the others), with the explainer, the patch, the index, the actor and the texts
//!   each read. `apply.all.json` holds every call; `regenerate.sh` writes it and git ignores it (it is about
//!   12 MB), and the test that reads it passes without it.
//! - `tests/golden/<name>.apply.json`: patches of every kind on the committed explainers of the ts, py and go
//!   fixtures (and xpl's own, when it was built on this machine), by both actors; the same with the code moved
//!   (drifted anchors), with an element owned by the user, and on the explainer changed one field at a time.
//!
//! Each answer must be the same text as TypeScript's: `ok`, `changed`, the issues and the whole explainer.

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
