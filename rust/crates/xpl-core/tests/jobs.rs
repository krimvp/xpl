//! jobs.rs holds types only, and `packages/core/test` has no test of jobs.ts. What is checked here is what
//! the CLI needs of them: that the revision packets `xpl revise --json` printed, and the ledger entry of a job
//! in each state, read into the types and write back as the same text (`tests/golden/jobs.cases.json`,
//! made by the TypeScript recorder).

mod common;

use common::{golden_list, stored, Differences};
use serde::de::DeserializeOwned;
use serde_json::Value;
use xpl_core::jobs::{
    Job, JobReviewAction, RevisionChange, RevisionDecision, RevisionProposal, RevisionRequest,
    RevisionReview, RevisionReviewState, RevisionSource,
};
use xpl_core::{ArtifactIdentity, Issue, ReadinessReport, ResolveReport, StatusCounts};

/// `value` read into `T` and written back.
fn again<T: DeserializeOwned + serde::Serialize>(value: &Value) -> Value {
    let typed: T =
        serde_json::from_value(value.clone()).unwrap_or_else(|error| panic!("{error}: {value}"));
    stored(&typed)
}

fn read<T: DeserializeOwned>(value: &Value) -> T {
    serde_json::from_value(value.clone()).unwrap_or_else(|error| panic!("{error}: {value}"))
}

/// The resolve report of a packet. It has no reader, and every packet here resolves without a drifted or
/// missing anchor, so the counts make all of it.
fn resolve_report(value: &Value) -> ResolveReport {
    for list in ["drifted", "driftedOther", "missing"] {
        assert_eq!(value[list], serde_json::json!([]), "{list}");
    }
    let count = |key: &str| value["counts"][key].as_u64().expect("a count") as usize;
    ResolveReport {
        commit: value["commit"].as_str().expect("a commit").to_string(),
        total: value["total"].as_u64().expect("a total") as usize,
        counts: StatusCounts {
            ok: count("ok"),
            moved: count("moved"),
            drifted: count("drifted"),
            missing: count("missing"),
        },
        moved: value["moved"].as_u64().expect("moved") as usize,
        drifted: Vec::new(),
        drifted_other: Vec::new(),
        missing: Vec::new(),
    }
}

#[test]
fn writes_the_revision_packets_xpl_revise_prints() {
    let mut differ = Differences::default();
    let reviews = golden_list("jobs.cases.json", "reviews");
    let states: Vec<&str> = reviews
        .iter()
        .map(|review| review["state"].as_str().expect("a state"))
        .collect();
    assert_eq!(states, ["selected", "proposed", "reviewed"]);
    for (review, state) in reviews.iter().zip(&states) {
        let packet = RevisionReview {
            ok: read(&review["ok"]),
            run_id: read(&review["runId"]),
            state: read::<RevisionReviewState>(&review["state"]),
            expected: read::<ArtifactIdentity>(&review["expected"]),
            index: read(&review["index"]),
            previous_artifact: read(&review["previousArtifact"]),
            requests: read::<Vec<RevisionRequest>>(&review["requests"]),
            include: read(&review["include"]),
            resolve: resolve_report(&review["resolve"]),
            decisions: read::<Vec<RevisionDecision>>(&review["decisions"]),
            review_token: review.get("reviewToken").map(read),
            changes: read::<Vec<RevisionChange>>(&review["changes"]),
            proposals: read::<Vec<RevisionProposal>>(&review["proposals"]),
            source_before: read::<Vec<RevisionSource>>(&review["sourceBefore"]),
            source: read::<Vec<RevisionSource>>(&review["source"]),
            issues: read::<Vec<Issue>>(&review["issues"]),
            readiness: review.get("readiness").map(read::<ReadinessReport>),
        };
        differ.same_text(|| format!("the {state} packet"), &stored(&packet), review);
    }
    // the last packet has issues, findings and changes, so that the comparison above is not one of empty lists
    let last = &reviews[2];
    assert!(!last["issues"].as_array().expect("issues").is_empty());
    assert!(!last["readiness"]["findings"]
        .as_array()
        .expect("findings")
        .is_empty());
    assert!(!last["changes"].as_array().expect("changes").is_empty());
    differ.finish();
}

#[test]
fn keeps_a_job_and_a_review_action_as_the_cli_writes_them() {
    let mut differ = Differences::default();
    for job in golden_list("jobs.cases.json", "jobs") {
        let state = job["state"].clone();
        differ.same_text(|| format!("a {state} job"), &again::<Job>(&job), &job);
    }
    for action in golden_list("jobs.cases.json", "actions") {
        differ.same_text(
            || "a review action".to_string(),
            &again::<JobReviewAction>(&action),
            &action,
        );
    }
    differ.finish();
}
