//! Port of `packages/core/test/review.test.ts`, and the comparison with TypeScript on
//! `tests/golden/source.cases.json` and on the real indexes (`tests/golden/<name>.source.json`).
//!
//! The TypeScript tests record every review through `applyPatch`, which is not ported yet. Here the record is
//! stored by hand, as `applyPatch` stores it ([`recorded`]), and so are the edits the tests make with a
//! patch. What is left for the porters of apply.rs, validate.rs and bundle.rs:
//!
//! - "rejects LLM review %s atomically" (create, overwrite, remove) and "rejects a stale reviewed
//!   fingerprint, including edits in the same patch": not ported, they test `applyPatch` alone.
//! - "rejects malformed user review field %s at the patch boundary": ported through `review_shape_issues`,
//!   which finds the issue; that `applyPatch` reports it and changes nothing is left.
//! - In the other tests, the assertions on what `applyPatch` returns (`ok`, `changed`, the stored record,
//!   removal with `review: null`) and on `validateExplainer`. (The assertions on `artifactIdentity` and on
//!   the bundle that is written and read back are ported.)

mod common;

use common::*;
use serde_json::{json, Value};
use xpl_core::util::set_field;
use xpl_core::{
    check_review, make_anchor, reresolve_explainer, review_fingerprint, review_shape_issues,
    review_source_files, Concept, Explainer, MakeAnchorOptions, ResolveOptions, ReviewStatus,
    TextCache,
};

struct Example {
    world: World,
    explainer: Explainer,
    scope: Value,
    review: Value,
}

fn example() -> Example {
    let world = make_world(WorldDecl {
        files: vec![
            file("a.ts").text("const a = 1;\nconst other = 2;"),
            file("b.ts").text("const b = 3;"),
        ],
        ..Default::default()
    });
    let value = anchor(
        &world,
        json!({ "file": "a.ts", "role": "definition", "span": { "from": 0, "to": 0 } }),
    );
    let explainer = explainer_with(json!({
        "concepts": [
            stored(&Concept {
                summary: Some("Stores the starting value.".to_string()),
                ..concept("concept:value", vec![value])
            }),
            stored(&Concept { summary: Some("Stores another value.".to_string()), ..concept("concept:other", vec![]) }),
        ],
    }));
    let scope = json!({ "content": ["concept:value"], "source": "anchored" });
    let review = json!({
        "reviewer": "Alex (self-reported)",
        "reviewedAt": "2026-10-04T12:00:00.000Z",
        "scope": scope,
        "omissions": ["Runtime initialization is outside this review."],
        "fingerprint": fingerprint(&explainer, &world, &scope),
    });
    Example {
        world,
        explainer,
        scope,
        review,
    }
}

fn fingerprint(explainer: &Explainer, world: &World, scope: &Value) -> Value {
    json!(
        review_fingerprint(explainer, &world.model, &world_texts(world), scope)
            .expect("a fingerprint")
    )
}

/// The explainer after a user's patch `{ review }`: `applyPatch` stores the record with the commit of the
/// index it was checked against.
fn recorded(explainer: &Explainer, review: &Value) -> Explainer {
    let mut record = review.clone();
    record["sourceCommit"] = json!("c1");
    let mut out = explainer.clone();
    set_field(&mut out.0, "review", record);
    out
}

fn status(explainer: &Explainer, world: &World) -> ReviewStatus {
    check_review(explainer, &world.model, &world_texts(world)).status
}

/// The first concept of an explainer, to change.
fn value_concept(explainer: &mut Explainer) -> &mut Value {
    &mut explainer.0.get_mut("concepts").expect("concepts")[0]
}

// ─── scoped author reviews ──────────────────────────────────────────────────────────────────────

#[test]
fn records_a_user_reviewed_snapshot_defaults_legacy_guides_to_unchecked_and_permits_explicit_user_removal(
) {
    let Example {
        world,
        explainer,
        review,
        ..
    } = example();
    assert_eq!(status(&explainer, &world), ReviewStatus::Unchecked);
    let result = recorded(&explainer, &review);
    assert_eq!(status(&result, &world), ReviewStatus::Reviewed);
    assert!(explainer.get("review").is_none());
}

#[test]
fn preserves_the_record_through_ordinary_generated_patches_and_invalidates_selected_prose_and_anchor_changes(
) {
    let Example {
        world,
        explainer,
        review,
        ..
    } = example();
    let reviewed = recorded(&explainer, &review);

    let mut unrelated = reviewed.clone();
    unrelated.0.get_mut("concepts").expect("concepts")[1]["summary"] =
        json!("Describes an unrelated value.");
    assert_eq!(status(&unrelated, &world), ReviewStatus::Reviewed);

    let mut edited = reviewed.clone();
    value_concept(&mut edited)["summary"] = json!("Stores a revised value.");
    assert_eq!(status(&edited, &world), ReviewStatus::OutOfDate);

    let mut retargeted = reviewed.clone();
    value_concept(&mut retargeted)["anchors"] = json!([anchor(
        &world,
        json!({ "file": "b.ts", "role": "definition" })
    )]);
    assert_eq!(status(&retargeted, &world), ReviewStatus::OutOfDate);

    let mut removed = reviewed.clone();
    removed
        .0
        .get_mut("concepts")
        .and_then(Value::as_array_mut)
        .expect("concepts")
        .remove(0);
    assert_eq!(status(&removed, &world), ReviewStatus::OutOfDate);
}

#[test]
fn ignores_unrelated_source_provenance_and_moved_locations_but_detects_changed_or_unavailable_anchored_evidence(
) {
    let Example {
        mut world,
        explainer,
        review,
        ..
    } = example();
    let reviewed = recorded(&explainer, &review);
    world
        .texts
        .insert("b.ts".to_string(), "const b = 4;".to_string());
    world.texts.insert(
        "a.ts".to_string(),
        "// moved\nconst a = 1;\nconst other = 9;".to_string(),
    );
    let mut moved_world = make_world(WorldDecl {
        commit: Some("c2".to_string()),
        files: world
            .texts
            .iter()
            .map(|(path, text)| file(path).text(text))
            .collect(),
        ..Default::default()
    });
    let (mut moved, _) = reresolve_explainer(
        &reviewed,
        &moved_world.model,
        &world_texts(&moved_world),
        &ResolveOptions::default(),
    )
    .expect("no TypeError");
    assert_eq!(
        value_concept(&mut moved)["anchors"][0]["span"],
        json!({ "from": 1, "to": 1 })
    );
    assert_eq!(status(&moved, &moved_world), ReviewStatus::Reviewed);
    value_concept(&mut moved)["provenance"] = json!({ "origin": "user", "commit": "c2" });
    assert_eq!(status(&moved, &moved_world), ReviewStatus::Reviewed);
    moved_world.texts.insert(
        "a.ts".to_string(),
        "// moved\nconst a = 8;\nconst other = 9;".to_string(),
    );
    assert_eq!(status(&moved, &moved_world), ReviewStatus::OutOfDate);
    let unread = TextCache::new(|_| None);
    assert_eq!(
        check_review(&reviewed, &world.model, &unread).status,
        ReviewStatus::OutOfDate
    );
}

#[test]
fn invalidates_explicitly_widened_source_scope() {
    for kind in ["files", "repository"] {
        let Example {
            mut world,
            explainer,
            mut review,
            ..
        } = example();
        if kind == "files" {
            review["scope"]["files"] = json!(["b.ts"]);
        } else {
            review["scope"]["source"] = json!("repository");
        }
        review["fingerprint"] = fingerprint(&explainer, &world, &review["scope"]);
        let result = recorded(&explainer, &review);
        assert_eq!(status(&result, &world), ReviewStatus::Reviewed, "{kind}");
        world
            .texts
            .insert("b.ts".to_string(), "const b = 99;".to_string());
        assert_eq!(status(&result, &world), ReviewStatus::OutOfDate, "{kind}");
    }
}

#[test]
fn excludes_the_review_record_from_its_fingerprint_while_keeping_ordinary_artifact_identity_unchanged(
) {
    let Example {
        world,
        explainer,
        scope,
        review,
    } = example();
    let before = xpl_core::artifact_identity(&explainer, &world.index);
    let mut reviewed = recorded(&explainer, &review);
    assert_eq!(
        fingerprint(&reviewed, &world, &scope),
        review["fingerprint"]
    );
    assert_ne!(
        xpl_core::artifact_identity(&reviewed, &world.index).explainer_hash,
        before.explainer_hash
    );
    let record = reviewed.0.get_mut("review").expect("a review");
    record["reviewer"] = json!("Another self-reported name");
    record["omissions"]
        .as_array_mut()
        .expect("omissions")
        .push(json!("No authentication is claimed."));
    assert_eq!(status(&reviewed, &world), ReviewStatus::Reviewed);
}

#[test]
fn reviews_all_stored_content_when_requested_and_retains_the_record_in_a_packed_portable_snapshot()
{
    let Example {
        world,
        explainer,
        mut review,
        ..
    } = example();
    let scope = json!({ "content": "all", "source": "anchored" });
    review["fingerprint"] = fingerprint(&explainer, &world, &scope);
    review["scope"] = scope;
    let result = recorded(&explainer, &review);
    assert_eq!(status(&result, &world), ReviewStatus::Reviewed);
    let mut snapshot = xpl_core::util::JsonMap::new();
    snapshot.insert("schema".to_string(), json!(xpl_core::BUNDLE_SCHEMA));
    snapshot.insert("explainer".to_string(), result.to_value());
    snapshot.insert("index".to_string(), json!(world.index));
    snapshot.insert("files".to_string(), json!(world.texts));
    let reopened = xpl_core::parse_bundle(
        &xpl_core::serialize_bundle(&snapshot, &xpl_core::SerializeOptions { pack_index: true })
            .expect("serializes"),
    )
    .expect("parses");
    assert_eq!(reopened["explainer"]["review"], result.0["review"]);
    let reopened_explainer =
        Explainer::from_value(reopened["explainer"].clone()).expect("an object");
    let reopened_index: xpl_core::SymbolIndex =
        serde_json::from_value(reopened["index"].clone()).expect("an index");
    let reopened_texts = TextCache::new(|path| {
        reopened["files"]
            .get(path)
            .and_then(Value::as_str)
            .map(str::to_string)
    });
    assert_eq!(
        check_review(
            &reopened_explainer,
            &xpl_core::IndexModel::new(reopened_index),
            &reopened_texts
        )
        .status,
        ReviewStatus::Reviewed
    );
    let mut renamed = result.clone();
    set_field(&mut renamed.0, "title", json!("Another explanation"));
    assert_eq!(status(&renamed, &world), ReviewStatus::OutOfDate);
}

#[test]
fn rejects_malformed_user_review_field_at_the_patch_boundary() {
    let cases = [
        ("reviewer", json!({ "reviewer": " " })),
        (
            "reviewedAt",
            json!({ "reviewedAt": "2026-02-30T12:00:00Z" }),
        ),
        ("omissions", json!({ "omissions": [""] })),
        (
            "scope.content",
            json!({ "scope": { "content": [], "source": "anchored" } }),
        ),
        (
            "scope.content",
            json!({ "scope": { "content": ["concept:value", "concept:value"], "source": "anchored" } }),
        ),
        (
            "scope.source",
            json!({ "scope": { "content": "all", "source": "unknown" } }),
        ),
        (
            "scope.files",
            json!({ "scope": { "content": "all", "source": "anchored", "files": ["../a.ts"] } }),
        ),
        (
            "scope.files",
            json!({ "scope": { "content": "all", "source": "anchored", "files": ["/a.ts"] } }),
        ),
        (
            "fingerprint",
            json!({ "fingerprint": { "version": "unknown", "contentHash": "fake", "evidenceHash": "fake" } }),
        ),
        ("sourceCommit", json!({ "sourceCommit": "forged" })),
        ("origin", json!({ "origin": "user" })),
    ];
    let Example { review, .. } = example();
    assert_eq!(review_shape_issues(&review, false), vec![]);
    for (field, overrides) in cases {
        let mut record = review.clone();
        for (key, value) in overrides.as_object().expect("an object") {
            record[key] = value.clone();
        }
        let paths: Vec<String> = review_shape_issues(&record, false)
            .into_iter()
            .map(|issue| issue.path)
            .collect();
        assert_eq!(paths, vec![format!("review.{field}")], "{overrides}");
    }
}

#[test]
fn reports_malformed_stored_reviews_while_retaining_historical_scopes_whose_content_was_removed() {
    let Example {
        world,
        explainer,
        review,
        ..
    } = example();
    let mut reviewed = recorded(&explainer, &review);
    reviewed.0.get_mut("review").expect("a review")["sourceCommit"] = json!("");
    let paths: Vec<String> = review_shape_issues(reviewed.get("review").expect("a review"), true)
        .into_iter()
        .map(|issue| issue.path)
        .collect();
    assert_eq!(paths, vec!["review.sourceCommit"]);
    assert_eq!(status(&reviewed, &world), ReviewStatus::OutOfDate);
}

#[test]
fn binds_base_evidence_through_the_supplied_before_source_reader_and_detects_its_absence() {
    let Example {
        world,
        mut explainer,
        mut review,
        ..
    } = example();
    let change = json!({
        "base": "a".repeat(40),
        "head": "b".repeat(40),
        "files": [{ "path": "a.ts", "status": "modified", "hunks": [] }],
    });
    set_field(&mut explainer.0, "change", change.clone());
    let with_base = |base: &'static str| {
        TextCache::with_text_at(
            |file| world.texts.get(file).cloned(),
            move |_, _| Some(base.to_string()),
        )
    };
    let texts = with_base("const a = 0;");
    let options = MakeAnchorOptions {
        change: Some(&change),
        ..Default::default()
    };
    let before = make_anchor(
        &json!({ "file": "a.ts", "at": "base", "role": "definition" }),
        &world.model,
        &texts,
        &options,
    )
    .expect("an anchor in the base");
    value_concept(&mut explainer)["anchors"] = json!([before]);
    review["fingerprint"] =
        json!(
            review_fingerprint(&explainer, &world.model, &texts, &review["scope"])
                .expect("a fingerprint")
        );
    let recorded = recorded(&explainer, &review);
    assert_eq!(
        check_review(&recorded, &world.model, &texts).status,
        ReviewStatus::Reviewed
    );
    assert_eq!(status(&recorded, &world), ReviewStatus::OutOfDate);
    assert_eq!(
        check_review(&recorded, &world.model, &with_base("const a = 9;")).status,
        ReviewStatus::OutOfDate
    );
}

// ─── Compared with TypeScript: tests/golden/source.cases.json ───────────────────────────────────

const CASES: &str = "source.cases.json";

fn one(section: &str) -> Value {
    golden_list(CASES, section).remove(0)
}

/// What `safe(() => reviewFingerprint(...))` of the TypeScript recorder holds: the fingerprint, or `{ "throws": message }`.
fn fingerprint_json(
    explainer: &Explainer,
    index: &xpl_core::IndexModel,
    texts: &TextCache<'_>,
    scope: &Value,
) -> Value {
    match review_fingerprint(explainer, index, texts, scope) {
        Ok(fingerprint) => json!(fingerprint),
        Err(error) => json!({ "throws": error.message }),
    }
}

/// `reviewSourceFiles` of TypeScript as Rust types it: the paths, and none where TypeScript throws.
fn typed_files(answer: &Value) -> Value {
    match answer.as_array() {
        Some(files) => json!(files
            .iter()
            .filter(|file| file.is_string())
            .collect::<Vec<_>>()),
        None => json!([]),
    }
}

#[test]
fn golden_review_shape_issues_answers_as_typescript_does() {
    let mut differences = Differences::default();
    for case in golden_list(CASES, "review.shapes") {
        let stored = case[1].as_bool().expect("a flag");
        differences.same_text(
            || format!("reviewShapeIssues({}, {stored})", case[0]),
            &json!(review_shape_issues(&case[0], stored)),
            &case[2],
        );
    }
    differences.finish();
}

#[test]
fn golden_review_source_files_and_fingerprints_answer_as_typescript_does() {
    let index = model_of(&one("review.index"));
    let (texts, base_texts) = (one("review.texts"), one("review.baseTexts"));
    let base = "a".repeat(40);
    let mut differences = Differences::default();
    for case in golden_list(CASES, "review.sourceFiles") {
        differences.same_text(
            || format!("reviewSourceFiles({})", case[0]),
            &json!(review_source_files(&case[0], &index)),
            &typed_files(&case[1]),
        );
    }
    let subjects = golden_list(CASES, "review.subjects");
    for case in golden_list(CASES, "review.fingerprints") {
        let subject = &subjects
            .iter()
            .find(|subject| subject[0] == case[0])
            .expect("a subject")[1];
        let explainer = Explainer::from_value(subject.clone()).expect("an object");
        let with_base = TextCache::with_text_at(
            |file| text_in(&texts, file),
            |commit, path| {
                if commit == base {
                    text_in(&base_texts, path)
                } else {
                    None
                }
            },
        );
        differences.same_text(
            || format!("reviewFingerprint of {} with {}", case[0], case[1]),
            &fingerprint_json(&explainer, &index, &with_base, &case[1]),
            &case[2],
        );
        let without_base = TextCache::new(|file| text_in(&texts, file));
        differences.same_text(
            || {
                format!(
                    "reviewFingerprint of {} with {}, no reader of the base",
                    case[0], case[1]
                )
            },
            &fingerprint_json(&explainer, &index, &without_base, &case[1]),
            &case[3],
        );
    }
    differences.finish();
}

#[test]
fn golden_check_review_answers_as_typescript_does() {
    let index = model_of(&one("review.index"));
    let edited_index = model_of(&one("review.editedIndex"));
    let (texts, edited_texts, base_texts) = (
        one("review.texts"),
        one("review.editedTexts"),
        one("review.baseTexts"),
    );
    let clean = one("review.clean");
    let base = "a".repeat(40);
    let text_at = |commit: &str, path: &str| {
        if commit == base {
            text_in(&base_texts, path)
        } else {
            None
        }
    };
    let mut differences = Differences::default();
    for case in golden_list(CASES, "review.checks") {
        // `{ ...clean, review, ...over }`
        let mut subject = Explainer::from_value(clean.clone()).expect("an object");
        if case[0] != json!("(no review)") {
            set_field(&mut subject.0, "review", case[0].clone());
        }
        for (key, value) in case[1].as_object().expect("an object") {
            set_field(&mut subject.0, key, value.clone());
        }
        let answers = [
            (
                "",
                check_review(
                    &subject,
                    &index,
                    &TextCache::with_text_at(|file| text_in(&texts, file), text_at),
                ),
            ),
            (
                "no reader of the base",
                check_review(
                    &subject,
                    &index,
                    &TextCache::new(|file| text_in(&texts, file)),
                ),
            ),
            (
                "edited files",
                check_review(
                    &subject,
                    &edited_index,
                    &TextCache::with_text_at(|file| text_in(&edited_texts, file), text_at),
                ),
            ),
            (
                "no text",
                check_review(&subject, &index, &TextCache::new(|_| None)),
            ),
        ];
        for (n, (what, answer)) in answers.iter().enumerate() {
            differences.same_text(
                || {
                    format!(
                        "checkReview with review {} and {}, {what}",
                        case[0], case[1]
                    )
                },
                &json!(answer),
                &case[2 + n],
            );
        }
    }
    differences.finish();
}

// ─── Compared with TypeScript on the real indexes: tests/golden/<name>.source.json ──────────────

#[test]
fn golden_fingerprints_and_checks_of_the_committed_explainers_answer_as_typescript_does() {
    let mut differences = Differences::default();
    for source in golden_sources() {
        let Some(explainer) = &source.explainer else {
            continue;
        };
        let name = &source.name;
        for case in source.list("fingerprints") {
            let scope = &case[0];
            differences.same_text(
                || format!("reviewSourceFiles({scope}) in {name}"),
                &json!(review_source_files(scope, &source.index)),
                &typed_files(&case[1]),
            );
            for (n, reader) in ["real", "none", "shifted"].iter().enumerate() {
                differences.same_text(
                    || format!("reviewFingerprint({scope}) in {name}, {reader} texts"),
                    &fingerprint_json(explainer, &source.index, &source.texts(reader), scope),
                    &case[2 + n],
                );
            }
        }
        for case in source.list("checks") {
            let reader = case[1].as_str().expect("a reader");
            let mut reviewed = explainer.clone();
            set_field(&mut reviewed.0, "review", case[0].clone());
            differences.same_text(
                || {
                    format!(
                        "checkReview in {name} with {}, {reader} texts",
                        case[0]["scope"]
                    )
                },
                &json!(check_review(
                    &reviewed,
                    &source.index,
                    &source.texts(reader)
                )),
                &case[2],
            );
            let title = format!(
                "{}!",
                reviewed
                    .get("title")
                    .and_then(Value::as_str)
                    .expect("a title")
            );
            set_field(&mut reviewed.0, "title", json!(title));
            differences.same_text(
                || {
                    format!(
                        "checkReview in {name} with {} and another title, {reader} texts",
                        case[0]["scope"]
                    )
                },
                &json!(check_review(
                    &reviewed,
                    &source.index,
                    &source.texts(reader)
                )),
                &case[3],
            );
        }
    }
    differences.finish();
}
