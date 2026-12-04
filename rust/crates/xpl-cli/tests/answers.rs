//! Port of `packages/cli/test/answers.test.ts`. Every test there drives `answers.ts` through the answer jobs
//! (`openJobs` of `jobs.ts`), and some through the view server: both are ported later, so each test is ignored
//! with what it needs. Take the attribute off and write the body when `jobs.rs` and `server.rs` are in.

#[test]
#[ignore = "needs jobs.rs (openJobs)"]
fn concurrent_submissions_share_one_answer_job_per_non_uuid_request_including_after_restart() {}

#[test]
#[ignore = "needs jobs.rs (openJobs)"]
fn rejects_an_overflowing_history_import_without_changing_the_readable_store() {}

#[test]
#[ignore = "needs jobs.rs (openJobs)"]
fn rejects_answer_completion_on_overflow_without_publishing_history_or_a_result_receipt() {}

#[test]
#[ignore = "needs jobs.rs (openJobs)"]
fn rejects_answer_completion_on_cross_request_id_collision_without_publishing_history_or_a_result_receipt(
) {
}

#[test]
#[ignore = "needs jobs.rs (openJobs)"]
fn answers_frozen_context_after_a_mid_run_source_change_and_ports_history_without_editing_guide_outcomes(
) {
}

#[test]
#[ignore = "needs jobs.rs (openJobs)"]
fn answers_frozen_context_after_a_mid_run_guide_change_and_ports_history_without_editing_guide_outcomes(
) {
}

#[test]
#[ignore = "needs jobs.rs (openJobs)"]
fn fails_bad_evidence_then_retries_once_against_the_same_input_without_duplicating_an_answer() {}

#[test]
#[ignore = "needs jobs.rs (openJobs)"]
fn fences_a_late_cancelled_answer_and_serializes_the_next_invocation() {}

#[test]
#[ignore = "needs jobs.rs (openJobs)"]
fn fences_a_late_superseded_answer_and_serializes_the_next_invocation() {}

#[test]
#[ignore = "needs jobs.rs (openJobs)"]
fn replays_a_completed_publication_after_restart_and_preserves_newer_outcomes_and_new_requests() {}

#[test]
#[ignore = "needs jobs.rs (openJobs)"]
fn retains_a_pending_offline_question_when_no_answer_runner_is_configured() {}

#[test]
#[ignore = "needs jobs.rs (openJobs)"]
fn validates_renamed_base_evidence_against_the_recorded_git_commit_including_selected_base_ranges()
{
}

#[test]
#[ignore = "needs jobs.rs (openJobs) and server.rs (startViewServer)"]
fn submits_and_reads_a_same_session_answer_through_loopback_routes_and_exports_its_portable_feedback(
) {
}

#[test]
#[ignore = "needs jobs.rs (openJobs)"]
fn refuses_a_completed_receipt_whose_portable_evidence_differs_from_the_jobs_recorded_source() {}

#[test]
#[ignore = "needs jobs.rs (openJobs) and server.rs (startViewServer)"]
fn answers_the_viewers_re_resolved_snapshot_after_reindexing_without_rewriting_the_stored_guide() {}
