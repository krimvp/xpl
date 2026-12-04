//! The validation and patch halves of the tests of other TypeScript test files that were left for the ports
//! of validate.ts and apply.ts (the headers of `architecture.rs`, `box_text.rs`, `change.rs`, `levels.rs`,
//! `recursion_via.rs`, `review.rs`, `sketch.rs` and `suggestions.rs` name them), one test per TypeScript test.
//!
//! Most of them build their explainer with `applyPatch`, which validates it, and assert on the issues and
//! on what the patch returned. Each test here gives `validate_explainer` every explainer that the TypeScript
//! test validated, as `tests/golden/validate.cases.json` recorded it with the index, options and texts, and
//! gives `apply_patch` every patch the test applied, as `tests/golden/apply.cases.json` recorded it with the
//! explainer, the actor and the texts. The issues, `ok`, `changed` and the explainer must be the ones
//! TypeScript returned: what the test asserts about them holds then too.

mod common;

use std::sync::OnceLock;

use common::{
    apply_answer, recorded_applies, same_apply, validate_answer, validate_calls, Differences,
    RecordedApplies, ValidateCalls,
};

/// Read once: every test here reads the same file.
fn golden() -> &'static ValidateCalls {
    static GOLDEN: OnceLock<ValidateCalls> = OnceLock::new();
    GOLDEN.get_or_init(validate_calls)
}

/// The recorded `applyPatch` calls, read once.
fn applies() -> &'static RecordedApplies {
    static APPLIES: OnceLock<RecordedApplies> = OnceLock::new();
    APPLIES.get_or_init(|| {
        recorded_applies("apply.cases.json").expect("apply.cases.json is committed")
    })
}

/// Every recorded call of one TypeScript test gives the issues it gave there.
#[track_caller]
fn replay(file: &str, test: &str) {
    let golden = golden();
    let mut found = Differences::default();
    let path = format!("packages/core/test/{file}");
    for (n, call) in golden.calls.iter().enumerate() {
        if call.file != path || call.test != test {
            continue;
        }
        let issues = validate_answer(
            &call.explainer,
            &golden.indexes[call.index],
            &call.texts(),
            call.opts.mode,
            &call.opts.assume_ids,
        );
        found.same_text(|| format!("call {n}"), &issues, &call.issues);
    }
    let applies = applies();
    for (n, call) in applies.calls.iter().enumerate() {
        if call.file != path || call.test != test {
            continue;
        }
        let actor = call
            .actor
            .as_str()
            .and_then(xpl_core::Actor::parse)
            .expect("llm or user");
        let index = &applies.indexes[call.index];
        let answer = apply_answer(&call.explainer, &call.input, index, &call.texts(), actor);
        same_apply(
            &mut found,
            &|| format!("applyPatch call {n}"),
            &call.explainer,
            &answer,
            &call.result,
        );
    }
    assert!(found.seen() > 0, "{path} > {test} made no recorded call");
    found.finish();
}

/// `packages/core/test/architecture.test.ts`.
mod architecture {
    use super::replay;

    #[test]
    fn are_stored_and_a_box_with_a_role_needs_no_members() {
        replay(
            "architecture.test.ts",
            "role, tech and opens > are stored, and a box with a role needs no members",
        );
    }

    #[test]
    fn go_on_a_box_of_code_too_and_null_clears_them() {
        replay(
            "architecture.test.ts",
            "role, tech and opens > go on a box of code too, and null clears them",
        );
    }

    #[test]
    fn reject_an_unknown_role_and_an_opens_that_names_no_view() {
        replay(
            "architecture.test.ts",
            "role, tech and opens > reject an unknown role and an opens that names no view",
        );
    }

    #[test]
    fn still_ask_a_plain_group_for_members_and_warn_about_a_box_that_points_at_no_code() {
        replay("architecture.test.ts", "role, tech and opens > still ask a plain group for members, and warn about a box that points at no code");
    }

    #[test]
    fn let_an_llm_arrow_end_at_an_outside_system_its_anchors_are_the_evidence_at_that_end() {
        replay("architecture.test.ts", "role, tech and opens > let an llm arrow end at an outside system: its anchors are the evidence at that end");
    }

    #[test]
    fn shows_the_service_as_one_box_with_one_arrow_for_the_arrows_of_its_parts() {
        replay("architecture.test.ts", "the system map > shows the service as one box, with one arrow for the arrows of its parts");
    }

    #[test]
    fn shows_each_part_s_own_arrow_on_the_map_of_the_inside() {
        replay(
            "architecture.test.ts",
            "the system map > shows each part's own arrow on the map of the inside",
        );
    }

    #[test]
    fn lead_from_a_box_down_to_its_view_and_back_up() {
        replay(
            "architecture.test.ts",
            "zoom levels > lead from a box down to its view, and back up",
        );
    }

    #[test]
    fn stop_at_a_cycle() {
        replay("architecture.test.ts", "zoom levels > stop at a cycle");
    }

    #[test]
    fn adds_the_boxes_of_the_view_it_opens_to_this_one_without_changing_the_view() {
        replay("architecture.test.ts", "opening a box in place > adds the boxes of the view it opens to this one, without changing the view");
    }

    #[test]
    fn ignores_a_box_the_view_does_not_show() {
        replay(
            "architecture.test.ts",
            "opening a box in place > ignores a box the view does not show",
        );
    }
}

/// `packages/core/test/change.test.ts`.
mod change {
    use super::replay;

    #[test]
    fn go_through_applypatch_and_validate_and_re_resolve_with_the_base_commit() {
        replay("change.test.ts", "base anchors > go through applyPatch and validate, and re-resolve with the base commit");
    }

    #[test]
    fn a_head_that_is_not_the_index_commit_is_a_warning_with_a_plain_fix() {
        replay(
            "change.test.ts",
            "validate: change > a head that is not the index commit is a warning with a plain fix",
        );
    }

    #[test]
    fn a_working_tree_record_matches_only_the_index_it_was_recorded_against() {
        replay("change.test.ts", "validate: change > a working-tree record matches only the index it was recorded against");
    }

    #[test]
    fn a_malformed_record_is_an_error_patches_cannot_carry_one() {
        replay(
            "change.test.ts",
            "validate: change > a malformed record is an error; patches cannot carry one",
        );
    }
}

/// `packages/core/test/recursion-via.test.ts`.
mod recursion_via {
    use super::replay;

    #[test]
    fn validates_and_a_terminal_may_return_to_its_caller() {
        replay(
            "recursion-via.test.ts",
            "flow: recurse and return links > validates, and a terminal may return to its caller",
        );
    }

    #[test]
    fn rejects_an_unknown_kind_and_other_links_out_of_a_terminal() {
        replay("recursion-via.test.ts", "flow: recurse and return links > rejects an unknown kind and other links out of a terminal");
    }

    #[test]
    fn rejects_a_link_to_a_step_that_is_not_in_the_view() {
        replay(
            "recursion-via.test.ts",
            "flow: recurse and return links > rejects a link to a step that is not in the view",
        );
    }

    #[test]
    fn a_return_may_leave_out_its_step_back_to_the_caller_no_other_link_may() {
        replay("recursion-via.test.ts", "flow: recurse and return links > a return may leave out its step (back to the caller); no other link may");
    }

    #[test]
    fn warns_when_a_recurse_link_points_forward() {
        replay(
            "recursion-via.test.ts",
            "flow: recurse and return links > warns when a recurse link points forward",
        );
    }

    #[test]
    fn are_accepted_by_a_patch_also_in_stepsupdate() {
        replay(
            "recursion-via.test.ts",
            "flow: recurse and return links > are accepted by a patch, also in stepsUpdate",
        );
    }

    #[test]
    fn takes_code_first_or_diagram() {
        replay(
            "recursion-via.test.ts",
            "flow: layout setting > takes code-first or diagram",
        );
    }

    #[test]
    fn warns_when_the_first_anchor_is_not_in_the_step_s_from_naming_the_participant_that_holds_it()
    {
        replay("recursion-via.test.ts", "flow: a step's owner and its code > warns when the first anchor is not in the step's from, naming the participant that holds it");
    }

    #[test]
    fn is_quiet_for_an_answer_that_comes_back_to_the_part_whose_code_it_is() {
        replay("recursion-via.test.ts", "flow: a step's owner and its code > is quiet for an answer that comes back to the part whose code it is");
    }

    #[test]
    fn is_quiet_when_the_code_is_in_from_and_in_a_sequence_view() {
        replay("recursion-via.test.ts", "flow: a step's owner and its code > is quiet when the code is in from, and in a sequence view");
    }

    #[test]
    fn needs_no_anchors_when_the_index_shows_every_hop() {
        replay(
            "recursion-via.test.ts",
            "edges: via > needs no anchors when the index shows every hop",
        );
    }

    #[test]
    fn needs_anchors_at_both_ends_of_a_hop_the_index_does_not_show() {
        replay(
            "recursion-via.test.ts",
            "edges: via > needs anchors at both ends of a hop the index does not show",
        );
    }

    #[test]
    fn must_name_nodes_that_exist_other_than_the_ends() {
        replay(
            "recursion-via.test.ts",
            "edges: via > must name nodes that exist, other than the ends",
        );
    }

    #[test]
    fn is_accepted_by_a_patch_and_cleared_by_null() {
        replay(
            "recursion-via.test.ts",
            "edges: via > is accepted by a patch, and cleared by null",
        );
    }
}

/// `packages/core/test/review.test.ts`.
mod review {
    use super::replay;

    #[test]
    fn records_a_user_reviewed_snapshot_defaults_legacy_guides_to_unchecked_and_permits_explicit_user_removal(
    ) {
        replay("review.test.ts", "scoped author reviews > records a user-reviewed snapshot, defaults legacy guides to unchecked, and permits explicit user removal");
    }

    #[test]
    fn rejects_llm_review_create_atomically() {
        replay(
            "review.test.ts",
            "scoped author reviews > rejects LLM review create atomically",
        );
    }

    #[test]
    fn rejects_llm_review_overwrite_atomically() {
        replay(
            "review.test.ts",
            "scoped author reviews > rejects LLM review overwrite atomically",
        );
    }

    #[test]
    fn rejects_llm_review_remove_atomically() {
        replay(
            "review.test.ts",
            "scoped author reviews > rejects LLM review remove atomically",
        );
    }

    #[test]
    fn preserves_the_record_through_ordinary_generated_patches_and_invalidates_selected_prose_and_anchor_changes(
    ) {
        replay("review.test.ts", "scoped author reviews > preserves the record through ordinary generated patches and invalidates selected prose and anchor changes");
    }

    #[test]
    fn ignores_unrelated_source_provenance_and_moved_locations_but_detects_changed_or_unavailable_anchored_evidence(
    ) {
        replay("review.test.ts", "scoped author reviews > ignores unrelated source, provenance and moved locations but detects changed or unavailable anchored evidence");
    }

    #[test]
    fn invalidates_explicitly_widened_files_source_scope() {
        replay(
            "review.test.ts",
            "scoped author reviews > invalidates explicitly widened files source scope",
        );
    }

    #[test]
    fn invalidates_explicitly_widened_repository_source_scope() {
        replay(
            "review.test.ts",
            "scoped author reviews > invalidates explicitly widened repository source scope",
        );
    }

    #[test]
    fn rejects_a_stale_reviewed_fingerprint_including_edits_in_the_same_patch() {
        replay("review.test.ts", "scoped author reviews > rejects a stale reviewed fingerprint, including edits in the same patch");
    }

    #[test]
    fn excludes_the_review_record_from_its_fingerprint_while_keeping_ordinary_artifact_identity_unchanged(
    ) {
        replay("review.test.ts", "scoped author reviews > excludes the review record from its fingerprint while keeping ordinary artifact identity unchanged");
    }

    #[test]
    fn reviews_all_stored_content_when_requested_and_retains_the_record_in_a_packed_portable_snapshot(
    ) {
        replay("review.test.ts", "scoped author reviews > reviews all stored content when requested and retains the record in a packed portable snapshot");
    }

    #[test]
    fn rejects_malformed_user_review_field_reviewer_at_the_patch_boundary() {
        replay("review.test.ts", "scoped author reviews > rejects malformed user review field reviewer at the patch boundary");
    }

    #[test]
    fn rejects_malformed_user_review_field_reviewedat_at_the_patch_boundary() {
        replay("review.test.ts", "scoped author reviews > rejects malformed user review field reviewedAt at the patch boundary");
    }

    #[test]
    fn rejects_malformed_user_review_field_omissions_at_the_patch_boundary() {
        replay("review.test.ts", "scoped author reviews > rejects malformed user review field omissions at the patch boundary");
    }

    #[test]
    fn rejects_malformed_user_review_field_scope_content_at_the_patch_boundary() {
        replay("review.test.ts", "scoped author reviews > rejects malformed user review field scope.content at the patch boundary");
    }

    #[test]
    fn rejects_malformed_user_review_field_scope_source_at_the_patch_boundary() {
        replay("review.test.ts", "scoped author reviews > rejects malformed user review field scope.source at the patch boundary");
    }

    #[test]
    fn rejects_malformed_user_review_field_scope_files_at_the_patch_boundary() {
        replay("review.test.ts", "scoped author reviews > rejects malformed user review field scope.files at the patch boundary");
    }

    #[test]
    fn rejects_malformed_user_review_field_fingerprint_at_the_patch_boundary() {
        replay("review.test.ts", "scoped author reviews > rejects malformed user review field fingerprint at the patch boundary");
    }

    #[test]
    fn rejects_malformed_user_review_field_sourcecommit_at_the_patch_boundary() {
        replay("review.test.ts", "scoped author reviews > rejects malformed user review field sourceCommit at the patch boundary");
    }

    #[test]
    fn rejects_malformed_user_review_field_origin_at_the_patch_boundary() {
        replay("review.test.ts", "scoped author reviews > rejects malformed user review field origin at the patch boundary");
    }

    #[test]
    fn reports_malformed_stored_reviews_while_retaining_historical_scopes_whose_content_was_removed(
    ) {
        replay("review.test.ts", "scoped author reviews > reports malformed stored reviews while retaining historical scopes whose content was removed");
    }

    #[test]
    fn binds_base_evidence_through_the_supplied_before_source_reader_and_detects_its_absence() {
        replay("review.test.ts", "scoped author reviews > binds base evidence through the supplied before-source reader and detects its absence");
    }
}

/// `packages/core/test/sketch.test.ts`.
mod sketch {
    use super::replay;

    #[test]
    fn need_no_code_and_neither_does_an_arrow_between_two_of_them_the_map_marks_them() {
        replay("sketch.test.ts", "sketch boxes > need no code, and neither does an arrow between two of them; the map marks them");
    }

    #[test]
    fn hold_no_members_or_anchors_a_box_that_is_code_is_not_a_sketch() {
        replay(
            "sketch.test.ts",
            "sketch boxes > hold no members or anchors: a box that is code is not a sketch",
        );
    }

    #[test]
    fn are_groups_only() {
        replay("sketch.test.ts", "sketch boxes > are groups only");
    }

    #[test]
    fn an_arrow_from_a_sketch_box_to_code_still_needs_evidence_at_the_code_end() {
        replay("sketch.test.ts", "sketch boxes > an arrow from a sketch box to code still needs evidence at the code end");
    }
}

/// `packages/core/test/suggestions.test.ts`.
mod suggestions {
    use super::replay;

    #[test]
    fn validate_and_reresolve_carry_the_message_and_the_view_of_a_missing_or_drifted_step() {
        replay("suggestions.test.ts", "a stored anchor whose symbol was renamed > validate and reresolve carry the message, and the view of a missing or drifted step");
    }

    #[test]
    fn applypatch_takes_the_hint_from_the_explainer_s_own_whole_symbol_anchors() {
        replay("suggestions.test.ts", "makeAnchor and applyPatch suggest with what is known > applyPatch takes the hint from the explainer's own whole-symbol anchors");
    }

    #[test]
    fn validate_finds_it_by_the_size_its_whole_symbol_anchors_remember() {
        replay("suggestions.test.ts", "ids in an explainer that point at a renamed symbol > validate finds it by the size its whole-symbol anchors remember");
    }

    #[test]
    fn is_valid_to_start_with() {
        replay(
            "suggestions.test.ts",
            "an unknown id in an explainer says what was probably meant > is valid to start with",
        );
    }

    #[test]
    fn a_step_apply_4_when_apply_flow_4_exists() {
        replay("suggestions.test.ts", "an unknown id in an explainer says what was probably meant > a step: `apply:4` when `apply-flow:4` exists");
    }

    #[test]
    fn a_step_of_a_view_that_exists_names_the_view_s_steps() {
        replay("suggestions.test.ts", "an unknown id in an explainer says what was probably meant > a step of a view that exists: names the view's steps");
    }

    #[test]
    fn a_concept_a_group_an_edge() {
        replay("suggestions.test.ts", "an unknown id in an explainer says what was probably meant > a concept, a group, an edge");
    }

    #[test]
    fn a_text_that_is_not_an_id_at_all_the_id_it_looks_like() {
        replay("suggestions.test.ts", "an unknown id in an explainer says what was probably meant > a text that is not an id at all: the id it looks like");
    }

    #[test]
    fn a_tour_step_s_view_the_closest_else_the_views_there_are() {
        replay("suggestions.test.ts", "an unknown id in an explainer says what was probably meant > a tour step's view: the closest, else the views there are");
    }

    #[test]
    fn a_tour_step_s_focus_is_checked_the_same_way() {
        replay("suggestions.test.ts", "an unknown id in an explainer says what was probably meant > a tour step's focus is checked the same way");
    }

    #[test]
    fn applypatch_says_the_same_for_a_removal_that_names_nothing_a_warning() {
        replay("suggestions.test.ts", "an unknown id in an explainer says what was probably meant > applyPatch says the same for a removal that names nothing (a warning)");
    }
}

/// `packages/core/test/box-text.test.ts`: the tests that only apply patches.
mod box_text {
    use super::replay;

    #[test]
    fn is_cleared_by_null_and_rejects_any_other_value() {
        replay(
            "box-text.test.ts",
            "boxText > is cleared by null and rejects any other value",
        );
    }

    #[test]
    fn is_stored_as_sent_cleared_by_null_and_rejects_any_other_value() {
        replay(
            "box-text.test.ts",
            "render > is stored as sent, cleared by null, and rejects any other value",
        );
    }
}

/// `packages/core/test/scenario.test.ts`: the step of the scenario that applies a patch.
mod scenario {
    use super::replay;

    #[test]
    fn the_llm_can_then_re_anchor_the_drifted_step_through_a_patch_and_the_user_s_concept_is_left_alone(
    ) {
        replay("scenario.test.ts", "regeneration on a new commit (core logic) > the llm can then re-anchor the drifted step through a patch, and the user's concept is left alone");
    }
}

/// `packages/core/test/stubs-patch.test.ts`: the tests that only apply patches.
mod stubs_patch {
    use super::replay;

    #[test]
    fn accepts_and_clears_stubs() {
        replay(
            "stubs-patch.test.ts",
            "follow-up: stubs in a patch and folded ghost ids in hidden > accepts and clears stubs",
        );
    }

    #[test]
    fn creates_a_view_with_stubs() {
        replay(
            "stubs-patch.test.ts",
            "follow-up: stubs in a patch and folded ghost ids in hidden > creates a view with stubs",
        );
    }

    #[test]
    fn rejects_a_bad_stubs_value() {
        replay(
            "stubs-patch.test.ts",
            "follow-up: stubs in a patch and folded ghost ids in hidden > rejects a bad stubs value",
        );
    }
}
