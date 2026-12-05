//! `validate_explainer` compared with TypeScript (`tests/golden/validate.cases.json` and
//! `<name>.validate.json`, written by the TypeScript recorder): every call the unit tests of core make, the committed
//! explainers read in three ways and over the other fixtures' indexes, and all of them changed one field at a
//! time.

mod common;

use common::{changed, golden_validations, validate_answer, validate_calls, Differences};
use serde_json::Value;
use xpl_core::{TextCache, ValidateMode};

/// Strict and lenient issues against what the TypeScript recorder carries: `0` for lenient means the same as strict.
fn both_modes<'a>(
    found: &mut Differences,
    what: &dyn Fn() -> String,
    explainer: &Value,
    index: &xpl_core::IndexModel,
    texts: &dyn Fn() -> TextCache<'a>,
    expected: (&Value, &Value),
) {
    let strict = validate_answer(explainer, index, &texts(), Some(ValidateMode::Strict), &[]);
    found.carried(|| format!("{} (strict)", what()), &strict, expected.0);
    let lenient = validate_answer(explainer, index, &texts(), Some(ValidateMode::Lenient), &[]);
    let lenient_expected = if expected.1 == &Value::from(0) {
        expected.0
    } else {
        expected.1
    };
    found.carried(
        || format!("{} (lenient)", what()),
        &lenient,
        lenient_expected,
    );
}

#[test]
fn every_call_of_the_typescript_tests_gives_the_same_issues() {
    let golden = validate_calls();
    let mut found = Differences::default();
    for (n, call) in golden.calls.iter().enumerate() {
        let issues = validate_answer(
            &call.explainer,
            &golden.indexes[call.index],
            &call.texts(),
            call.opts.mode,
            &call.opts.assume_ids,
        );
        found.same_text(
            || format!("call {n} of {} > {}", call.file, call.test),
            &issues,
            &call.issues,
        );
    }
    assert!(found.seen() > 1000, "{} calls", found.seen());
    found.finish();
}

#[test]
fn the_tests_explainers_changed_one_field_at_a_time_give_the_same_issues() {
    let golden = validate_calls();
    let mut found = Differences::default();
    for case in &golden.mutations {
        let call = &golden.calls[case[0].as_u64().expect("a call") as usize];
        let explainer = changed(&call.explainer, &case[1]);
        let what = || format!("{} changed by {}", call.test, case[1]);
        both_modes(
            &mut found,
            &what,
            &explainer,
            &golden.indexes[call.index],
            &|| call.texts(),
            (&case[2], &case[3]),
        );
    }
    assert!(found.seen() > 4000, "{} answers", found.seen());
    found.finish();
}

#[test]
fn the_committed_explainers_give_the_same_issues_read_in_three_ways_and_over_other_indexes() {
    let golden = golden_validations();
    let mut found = Differences::default();
    for source in &golden {
        for entry in source.answers["readers"].as_array().expect("readers") {
            let reader = entry[0].as_str().expect("a reader");
            let what = || format!("{} read {reader}", source.name);
            both_modes(
                &mut found,
                &what,
                &source.explainer,
                &source.index,
                &|| source.texts(reader),
                (&entry[1], &entry[2]),
            );
        }
        for entry in source.answers["otherIndexes"]
            .as_array()
            .expect("other indexes")
        {
            let other = entry[0].as_str().expect("an index name");
            let (_, text) = common::golden_indexes()
                .into_iter()
                .find(|(name, _)| name == other)
                .expect("the other index is committed");
            let index = xpl_core::IndexModel::new(common::read_index(&text));
            let what = || format!("{} over the index of {other}", source.name);
            both_modes(
                &mut found,
                &what,
                &source.explainer,
                &index,
                &|| TextCache::new(|_| None),
                (&entry[1], &entry[2]),
            );
        }
    }
    found.finish();
}

#[test]
fn the_committed_explainers_changed_one_field_at_a_time_give_the_same_issues() {
    let golden = golden_validations();
    let mut found = Differences::default();
    for source in &golden {
        for case in source.answers["mutations"].as_array().expect("mutations") {
            let explainer = changed(&source.explainer, &case[0]);
            let what = || format!("{} changed by {}", source.name, case[0]);
            both_modes(
                &mut found,
                &what,
                &explainer,
                &source.index,
                &|| source.texts("real"),
                (&case[1], &case[2]),
            );
        }
    }
    assert!(found.seen() > 6000, "{} answers", found.seen());
    found.finish();
}
