use std::collections::{BTreeSet, HashSet};

use chrono::Duration;
use proptest::prelude::*;
use rstest::rstest;

use super::{
    open_auto_sessions, pending_reviews, plan, without_open_tabs, AutoReview,
    AutoReviewMaxSessions, AutoReviewPlan, PendingReview, RecordedOrigin,
};
use crate::pr_activity::{PrActivity, Requested};
use crate::pr_id::PrId;
use crate::{MergeReadiness, PrKind, PullRequest, RepoSlug, ReviewRequestId, Urgency};

fn hub() -> RepoSlug {
    RepoSlug::new("ooloth", "hub")
}

fn pr(number: u64, kind: PrKind, requests: Vec<Requested>, request: &str) -> PullRequest {
    PullRequest {
        number,
        title: "a change".to_string(),
        repo: hub(),
        url: format!("https://github.com/ooloth/hub/pull/{number}"),
        age: Duration::zero(),
        urgency: Urgency::High,
        kind,
        draft: false,
        author: "alice".to_string(),
        review_decision: None,
        comment_count: 0,
        head_branch: "change".to_string(),
        base_branch: "main".to_string(),
        body: None,
        ci_status: None,
        changed_files: vec![],
        total_changed_files: 0,
        review_threads: vec![],
        pr_comments: vec![],
        merge_readiness: MergeReadiness::Ready,
        activity: PrActivity {
            requests,
            my_latest_request: ReviewRequestId::parse(request),
            ..PrActivity::default()
        },
    }
}

fn asked_by_name(number: u64) -> PullRequest {
    pr(
        number,
        PrKind::ToReview,
        vec![Requested::Me],
        &format!("RRE_{number}"),
    )
}

fn auto_in_hub() -> AutoReview {
    AutoReview::new(BTreeSet::from([hub()]), AutoReviewMaxSessions::default())
}

fn pending(number: u64) -> PendingReview {
    PendingReview {
        pr: PrId {
            repo: hub(),
            number,
        },
        request: ReviewRequestId::parse(&format!("RRE_{number}")).unwrap(),
    }
}

fn three() -> AutoReviewMaxSessions {
    AutoReviewMaxSessions::default()
}

// ── pending_reviews ──────────────────────────────────────────────────────────

#[test]
fn a_request_for_me_by_name_in_an_opted_in_repo_is_pending() {
    assert_eq!(
        pending_reviews(&[asked_by_name(12)], &auto_in_hub()),
        vec![pending(12)]
    );
}

#[rstest]
#[case::through_a_team(pr(12, PrKind::ToReview, vec![Requested::Team("Team".to_string())], "RRE_12"))]
#[case::a_draft(PullRequest { draft: true, ..asked_by_name(12) })]
#[case::mine(pr(12, PrKind::Mine, vec![Requested::Me], "RRE_12"))]
#[case::no_request_id_read(pr(12, PrKind::ToReview, vec![Requested::Me], ""))]
fn a_request_hub_does_not_start_a_session_for_is_not_pending(#[case] pull_request: PullRequest) {
    assert_eq!(
        pending_reviews(&[pull_request], &auto_in_hub()),
        Vec::<PendingReview>::new()
    );
}

#[test]
fn a_request_in_a_repo_without_automatic_reviews_is_not_pending() {
    assert_eq!(
        pending_reviews(&[asked_by_name(12)], &AutoReview::default()),
        Vec::<PendingReview>::new()
    );
}

// ── plan ─────────────────────────────────────────────────────────────────────

#[test]
fn the_first_run_skips_every_request_already_waiting() {
    assert_eq!(
        plan(&[pending(12), pending(13)], &[], 0, three()),
        AutoReviewPlan::FirstRun {
            skip: vec![pending(12), pending(13)]
        }
    );
}

#[test]
fn a_session_started_by_hand_does_not_count_as_a_first_run() {
    let recorded = [(pending(12).key(), RecordedOrigin::Manual)];
    assert_eq!(
        plan(&[pending(13)], &recorded, 0, three()),
        AutoReviewPlan::FirstRun {
            skip: vec![pending(13)]
        }
    );
}

#[test]
fn after_the_first_run_a_new_request_starts_a_session() {
    let recorded = [(pending(12).key(), RecordedOrigin::Baseline)];
    assert_eq!(
        plan(&[pending(12), pending(13)], &recorded, 0, three()),
        AutoReviewPlan::Start {
            start: vec![pending(13)],
            held_back: 0
        }
    );
}

#[test]
fn a_request_made_again_starts_a_new_session() {
    let recorded = [(pending(12).key(), RecordedOrigin::Auto)];
    let again = PendingReview {
        request: ReviewRequestId::parse("RRE_12_again").unwrap(),
        ..pending(12)
    };
    assert_eq!(
        plan(std::slice::from_ref(&again), &recorded, 0, three()),
        AutoReviewPlan::Start {
            start: vec![again],
            held_back: 0
        }
    );
}

#[test]
fn requests_beyond_the_limit_are_held_back() {
    let recorded = [(pending(1).key(), RecordedOrigin::Auto)];
    assert_eq!(
        plan(
            &[pending(12), pending(13), pending(14)],
            &recorded,
            2,
            three()
        ),
        AutoReviewPlan::Start {
            start: vec![pending(12)],
            held_back: 2
        }
    );
}

fn requests() -> impl Strategy<Value = Vec<PendingReview>> {
    prop::collection::vec(1..30_u64, 0..12).prop_map(|numbers| {
        let unique: BTreeSet<u64> = numbers.into_iter().collect();
        unique.into_iter().map(pending).collect()
    })
}

proptest! {
    #[test]
    fn a_plan_never_passes_the_limit_or_starts_a_recorded_request(
        pending_now in requests(),
        recorded_numbers in prop::collection::btree_set(1..30_u64, 1..12),
        open_auto in 0..6_usize,
        max in 1..5_u64,
    ) {
        let max = AutoReviewMaxSessions::parse(max).unwrap();
        let recorded: Vec<_> = recorded_numbers
            .iter()
            .map(|&number| (pending(number).key(), RecordedOrigin::Auto))
            .collect();
        match plan(&pending_now, &recorded, open_auto, max) {
            AutoReviewPlan::FirstRun { .. } => prop_assert!(false, "auto rows exist, so this is no first run"),
            AutoReviewPlan::Start { start, held_back } => {
                prop_assert!(start.len() <= max.get().saturating_sub(open_auto));
                prop_assert!(start.iter().all(|request| !recorded_numbers.contains(&request.pr.number)));
                let unrecorded = pending_now
                    .iter()
                    .filter(|request| !recorded_numbers.contains(&request.pr.number))
                    .count();
                prop_assert_eq!(start.len() + held_back, unrecorded);
            }
        }
    }
}

// ── open_auto_sessions ───────────────────────────────────────────────────────

#[test]
fn only_open_tabs_of_sessions_hub_started_count_toward_the_limit() {
    let recorded = [
        (pending(12).key(), RecordedOrigin::Auto),
        (pending(13).key(), RecordedOrigin::Manual),
        (pending(14).key(), RecordedOrigin::Auto),
    ];
    let open = HashSet::from([pending(12).pr, pending(13).pr]);
    assert_eq!(open_auto_sessions(&recorded, &open), 1);
}

// ── AutoReviewMaxSessions ────────────────────────────────────────────────────

#[rstest]
#[case(0)]
#[case(256)]
fn a_limit_outside_1_to_255_is_refused(#[case] raw: u64) {
    assert!(AutoReviewMaxSessions::parse(raw).is_err());
}

#[test]
fn the_limit_defaults_to_3() {
    assert_eq!(AutoReviewMaxSessions::default().get(), 3);
}

// ── without_open_tabs ────────────────────────────────────────────────────────

#[test]
fn a_request_on_a_pull_request_with_its_review_tab_open_waits_for_it_to_close() {
    let open = HashSet::from([pending(12).pr]);
    assert_eq!(
        without_open_tabs(vec![pending(12), pending(13)], &open),
        vec![pending(13)]
    );
}
