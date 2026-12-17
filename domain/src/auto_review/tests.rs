//! One named case for each rule `decide` follows: how a disposition derives from its inputs, and
//! the mode.

use std::collections::{BTreeSet, HashMap};

use chrono::{TimeZone, Utc};
use rstest::rstest;

use super::{decide, AutoReviewSnapshot, ReviewCandidate, StartTrouble, INTERRUPTED};
use crate::pr_id::PrId;
use crate::{
    AgentSessionId, AgentStatus, AgentStep, AuthorTrust, AutoReviewConfig, AutoReviewMaxSessions,
    AutoReviewMode, AutoReviewRules, AutoReviewSwitch, Disposition, GitHubAssociation,
    LaunchOutcome, LaunchPhase, ManualReason, OffReason, OpenTabs, PauseReason, PrKind,
    RecordState, RepoSlug, ReviewRequest, ReviewRequestId, SessionKey, SessionLaunchInFlight,
    SessionRecord, SessionTrigger, StartedBy, TerminalProblem, TerminalView, TrustedAuthor,
};

fn hub() -> RepoSlug {
    RepoSlug::new("ooloth", "hub")
}

fn pr(number: u64) -> PrId {
    PrId {
        repo: hub(),
        number,
    }
}

fn label(number: u64) -> String {
    format!("hub#{number} (alice): review-code")
}

fn request(number: u64, minute: u32) -> ReviewRequest {
    ReviewRequest {
        id: ReviewRequestId::parse(&format!("RRE_{number}")).unwrap(),
        requested_at: Utc.with_ymd_and_hms(2026, 12, 15, 12, minute, 0).unwrap(),
    }
}

/// A trusted member's pull request `number`, asking me by name, requested at `minute`.
fn asked(number: u64, minute: u32) -> ReviewCandidate {
    ReviewCandidate {
        pr: pr(number),
        author: "alice".to_string(),
        kind: PrKind::ToReview,
        draft: false,
        trust: AuthorTrust::Trusted(TrustedAuthor::Member),
        request: Some(request(number, minute)),
        asked_by_name: true,
        asked_through_team: false,
        window_label: Some(label(number)),
    }
}

fn key(number: u64) -> SessionKey {
    SessionKey {
        signal: pr(number),
        step: AgentStep::Review,
        trigger: SessionTrigger::ReviewRequest(request(number, 0).id),
    }
}

/// When each snapshot's `decide` runs.
fn now() -> chrono::DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 12, 15, 13, 0, 0).unwrap()
}

/// A row written `minutes` before [`now`].
fn record_aged(number: u64, by: StartedBy, outcome: LaunchOutcome, minutes: i64) -> SessionRecord {
    SessionRecord {
        key: key(number),
        by,
        session: AgentSessionId::parse("6f1c1f6e-3b1e-4c6a-9a51-2f8a3c1d9e70").unwrap(),
        window_label: label(number),
        outcome,
        started_at: now() - chrono::Duration::minutes(minutes),
    }
}

/// A row written long enough ago that a `launching` one is past the launch deadline.
fn record(number: u64, by: StartedBy, outcome: LaunchOutcome) -> SessionRecord {
    record_aged(number, by, outcome, 60)
}

fn config(max: u64) -> AutoReviewConfig {
    AutoReviewConfig {
        switch: AutoReviewSwitch::Enabled,
        rules: AutoReviewRules::new(
            BTreeSet::from([hub()]),
            AutoReviewMaxSessions::parse(max).unwrap(),
        ),
    }
}

fn tabs(open: &[(u64, Option<AgentStatus>)]) -> TerminalView {
    TerminalView::Known(OpenTabs::new(
        open.iter()
            .map(|(number, status)| (label(*number), *status))
            .chain([("tui".to_string(), None)]),
    ))
}

fn snapshot(
    candidates: Vec<ReviewCandidate>,
    records: Vec<SessionRecord>,
    terminal: TerminalView,
) -> AutoReviewSnapshot {
    AutoReviewSnapshot {
        candidates,
        config: config(3),
        terminal,
        record: RecordState::Readable(records),
        in_flight: HashMap::new(),
        now: now(),
        start_trouble: None,
    }
}

/// Marks the automatic launch for pull request `number`'s request as in flight in this TUI.
fn fly(snapshot: &mut AutoReviewSnapshot, number: u64) {
    let _ = snapshot.in_flight.insert(
        key(number),
        SessionLaunchInFlight {
            window_label: label(number),
            phase: LaunchPhase::Running,
        },
    );
}

fn disposition_of(snapshot: &AutoReviewSnapshot, number: u64) -> Option<Disposition> {
    decide(snapshot).dispositions.get(&pr(number)).cloned()
}

// ── how a disposition derives from its inputs ────────────────────────────────

#[rstest]
#[case::opened_with_no_tab_reads_closed(
    LaunchOutcome::Opened,
    false,
    &[],
    Disposition::Closed { by: StartedBy::Auto }
)]
#[case::launching_not_in_flight_reads_interrupted(
    LaunchOutcome::Launching,
    false,
    &[],
    Disposition::Failed { by: StartedBy::Auto, reason: INTERRUPTED.to_string() }
)]
#[case::launching_in_flight_reads_starting(
    LaunchOutcome::Launching,
    true,
    &[],
    Disposition::Starting
)]
#[case::failed_keeps_its_reason(
    LaunchOutcome::Failed("rex window new failed".to_string()),
    false,
    &[],
    Disposition::Failed { by: StartedBy::Auto, reason: "rex window new failed".to_string() }
)]
#[case::a_tab_open_reads_open_whatever_the_outcome_says(
    LaunchOutcome::Failed("rex window new failed".to_string()),
    false,
    &[(12, Some(AgentStatus::Reviewing))],
    Disposition::Open { status: AgentStatus::Reviewing, by: Some(StartedBy::Auto) }
)]
#[case::a_tab_open_while_launching_reads_open(
    LaunchOutcome::Launching,
    true,
    &[(12, Some(AgentStatus::ReviewReady))],
    Disposition::Open { status: AgentStatus::ReviewReady, by: Some(StartedBy::Auto) }
)]
#[case::a_tab_with_no_status_reads_as_a_session_open(
    LaunchOutcome::Opened,
    false,
    &[(12, None)],
    Disposition::Open { status: AgentStatus::Open, by: Some(StartedBy::Auto) }
)]
fn a_recorded_requests_disposition_derives_from_its_outcome_its_tab_and_its_launch(
    #[case] outcome: LaunchOutcome,
    #[case] in_flight: bool,
    #[case] open: &[(u64, Option<AgentStatus>)],
    #[case] expected: Disposition,
) {
    let mut snapshot = snapshot(
        vec![asked(12, 0)],
        vec![record(12, StartedBy::Auto, outcome)],
        tabs(open),
    );
    if in_flight {
        fly(&mut snapshot, 12);
    }
    assert_eq!(disposition_of(&snapshot, 12), Some(expected));
}

/// A launch that reported its window open before the terminal's next listing saw the tab reads as
/// starting, not closed, and keeps its place under the limit, until a listing taken after the
/// report says whether the tab is there.
#[test]
fn an_opened_launch_the_terminal_has_not_listed_yet_reads_starting_and_holds_its_place() {
    let mut snapshot = snapshot(
        vec![asked(12, 0), asked(20, 5)],
        vec![record(12, StartedBy::Auto, LaunchOutcome::Opened)],
        tabs(&[]),
    );
    snapshot.config = config(1);
    fly(&mut snapshot, 12);
    let view = decide(&snapshot);
    assert_eq!(view.dispositions.get(&pr(12)), Some(&Disposition::Starting));
    assert_eq!(view.starts, vec![]);
}

#[test]
fn a_request_started_with_v_reads_as_started_by_hand() {
    let snapshot = snapshot(
        vec![asked(12, 0)],
        vec![record(12, StartedBy::Manual, LaunchOutcome::Opened)],
        tabs(&[]),
    );
    assert_eq!(
        disposition_of(&snapshot, 12),
        Some(Disposition::Closed {
            by: StartedBy::Manual
        })
    );
}

/// An earlier request's session is still open on the pull request, so the new request waits for
/// it to close rather than opening a second session on top of it.
#[test]
fn a_new_request_waits_while_an_earlier_session_is_open_on_its_pull_request() {
    let snapshot = snapshot(
        vec![asked(12, 0)],
        vec![],
        tabs(&[(12, Some(AgentStatus::NeedsYou))]),
    );
    let view = decide(&snapshot);
    assert_eq!(view.starts, vec![]);
    assert_eq!(
        view.dispositions.get(&pr(12)),
        Some(&Disposition::Open {
            status: AgentStatus::NeedsYou,
            by: None
        })
    );
}

/// A request hub will never start on its own says why, even with a `review-code` tab open on its
/// pull request, and the row still shows what that tab's agent is doing.
#[rstest]
#[case::a_draft(ReviewCandidate { draft: true, ..asked(12, 0) }, ManualReason::Draft)]
#[case::a_team_request(
    ReviewCandidate { request: None, asked_by_name: false, asked_through_team: true, ..asked(12, 0) },
    ManualReason::Team
)]
#[case::a_contributor(
    ReviewCandidate {
        trust: AuthorTrust::Untrusted(GitHubAssociation::Reported("CONTRIBUTOR".to_string())),
        ..asked(12, 0)
    },
    ManualReason::Author("alice".to_string(), GitHubAssociation::Reported("CONTRIBUTOR".to_string()))
)]
fn an_ineligible_request_with_a_tab_open_says_why_it_is_manual(
    #[case] candidate: ReviewCandidate,
    #[case] reason: ManualReason,
) {
    let view = decide(&snapshot(
        vec![candidate],
        vec![],
        tabs(&[(12, Some(AgentStatus::Reviewing))]),
    ));
    assert_eq!(
        view.dispositions.get(&pr(12)),
        Some(&Disposition::Manual {
            reason,
            session: Some(AgentStatus::Reviewing)
        })
    );
}

#[test]
fn while_paused_an_opened_launch_awaiting_a_listing_reads_starting() {
    let mut snapshot = snapshot(
        vec![asked(12, 0)],
        vec![record(12, StartedBy::Auto, LaunchOutcome::Opened)],
        TerminalView::Unavailable(TerminalProblem::no_terminal()),
    );
    fly(&mut snapshot, 12);
    assert_eq!(disposition_of(&snapshot, 12), Some(Disposition::Starting));
}

/// A record made under another window name, such as in tmux before the TUI moved to Rex, does not
/// make a tab open under the pull request's name its session.
#[test]
fn a_tab_under_another_name_than_the_record_holds_is_not_the_records_session() {
    let mut recorded = record(12, StartedBy::Auto, LaunchOutcome::Opened);
    recorded.window_label = "hub:pr:12".to_string();
    let snapshot = snapshot(
        vec![asked(12, 0)],
        vec![recorded],
        tabs(&[(12, Some(AgentStatus::Reviewing))]),
    );
    assert_eq!(
        disposition_of(&snapshot, 12),
        Some(Disposition::Open {
            status: AgentStatus::Reviewing,
            by: None
        })
    );
}

#[rstest]
#[case::a_team_request(
    ReviewCandidate { request: None, asked_by_name: false, asked_through_team: true, ..asked(12, 0) },
    ManualReason::Team
)]
#[case::asked_by_name_with_no_request_read(
    ReviewCandidate { request: None, asked_through_team: true, ..asked(12, 0) },
    ManualReason::NoRequestRead
)]
#[case::neither_asked_nor_read(
    ReviewCandidate { request: None, asked_by_name: false, ..asked(12, 0) },
    ManualReason::NoRequestRead
)]
#[case::a_draft(ReviewCandidate { draft: true, ..asked(12, 0) }, ManualReason::Draft)]
#[case::a_contributor(
    ReviewCandidate {
        trust: AuthorTrust::Untrusted(GitHubAssociation::Reported("CONTRIBUTOR".to_string())),
        ..asked(12, 0)
    },
    ManualReason::Author("alice".to_string(), GitHubAssociation::Reported("CONTRIBUTOR".to_string()))
)]
#[case::no_window_name(ReviewCandidate { window_label: None, ..asked(12, 0) }, ManualReason::NoWindow)]
fn a_request_hub_leaves_for_me_says_why(
    #[case] candidate: ReviewCandidate,
    #[case] reason: ManualReason,
) {
    let view = decide(&snapshot(vec![candidate], vec![], tabs(&[])));
    assert_eq!(view.starts, vec![]);
    assert_eq!(
        view.dispositions.get(&pr(12)),
        Some(&Disposition::manual(reason))
    );
}

#[test]
fn the_oldest_requests_start_first_and_the_rest_queue_in_order() {
    let mut snapshot = snapshot(
        vec![asked(30, 9), asked(10, 1), asked(20, 5), asked(40, 7)],
        vec![],
        tabs(&[]),
    );
    snapshot.config = config(2);
    let view = decide(&snapshot);
    let started: Vec<u64> = view.starts.iter().map(|start| start.pr.number).collect();
    assert_eq!(started, vec![10, 20]);
    assert_eq!(view.dispositions.get(&pr(10)), Some(&Disposition::Starting));
    assert_eq!(
        view.dispositions.get(&pr(40)),
        Some(&Disposition::Queued { position: 1 })
    );
    assert_eq!(
        view.dispositions.get(&pr(30)),
        Some(&Disposition::Queued { position: 2 })
    );
}

/// A session whose pull request left the list still counts, because the record and the terminal
/// say it is open, not the list.
#[test]
fn a_session_whose_pull_request_left_the_list_still_counts_toward_the_limit() {
    let mut snapshot = snapshot(
        vec![asked(20, 5)],
        vec![record(12, StartedBy::Auto, LaunchOutcome::Opened)],
        tabs(&[(12, Some(AgentStatus::Reviewing))]),
    );
    snapshot.config = config(1);
    let view = decide(&snapshot);
    assert_eq!(view.starts, vec![]);
    assert_eq!(view.mode, AutoReviewMode::On);
    assert_eq!(
        view.dispositions.get(&pr(20)),
        Some(&Disposition::Queued { position: 1 })
    );
}

#[test]
fn a_session_started_with_v_does_not_count_toward_the_limit() {
    let mut snapshot = snapshot(
        vec![asked(20, 5)],
        vec![record(12, StartedBy::Manual, LaunchOutcome::Opened)],
        tabs(&[(12, Some(AgentStatus::Reviewing))]),
    );
    snapshot.config = config(1);
    let started: Vec<u64> = decide(&snapshot)
        .starts
        .iter()
        .map(|start| start.pr.number)
        .collect();
    assert_eq!(started, vec![20]);
}

#[test]
fn a_launch_in_flight_holds_its_place_under_the_limit() {
    let mut snapshot = snapshot(
        vec![asked(20, 5)],
        vec![record(12, StartedBy::Auto, LaunchOutcome::Launching)],
        tabs(&[]),
    );
    snapshot.config = config(1);
    fly(&mut snapshot, 12);
    assert_eq!(decide(&snapshot).starts, vec![]);
}

/// A start is handed out and marked in flight before its row is written, off the loop. Until the
/// row exists, the start still reads starting, holds its place under the limit, and is not handed
/// out again.
#[test]
fn a_start_in_flight_before_its_row_is_written_reads_starting_and_holds_its_place() {
    let mut snapshot = snapshot(vec![asked(12, 0), asked(20, 5)], vec![], tabs(&[]));
    snapshot.config = config(1);
    fly(&mut snapshot, 12);
    let view = decide(&snapshot);
    assert_eq!(view.starts, vec![]);
    assert_eq!(view.dispositions.get(&pr(12)), Some(&Disposition::Starting));
    assert_eq!(
        view.dispositions.get(&pr(20)),
        Some(&Disposition::Queued { position: 1 })
    );
}

/// A pause stops new starts and nothing else: a session whose tab the terminal lists still shows
/// what it is doing, and only a pause that cannot see the tabs leaves the request for me.
#[rstest]
#[case::paused_by_a_start_that_could_not_be_written(
    tabs(&[(12, Some(AgentStatus::Reviewing))]),
    RecordState::Readable(vec![record(12, StartedBy::Auto, LaunchOutcome::Opened)]),
    true,
    Disposition::Open { status: AgentStatus::Reviewing, by: Some(StartedBy::Auto) }
)]
#[case::paused_by_an_unreadable_record(
    tabs(&[(12, Some(AgentStatus::Reviewing))]),
    RecordState::Unreadable("another shape".to_string()),
    false,
    Disposition::Open { status: AgentStatus::Reviewing, by: None }
)]
#[case::paused_by_a_terminal_that_cannot_be_listed(
    TerminalView::Unavailable(TerminalProblem::no_terminal()),
    RecordState::Readable(vec![record(12, StartedBy::Auto, LaunchOutcome::Opened)]),
    false,
    Disposition::manual(ManualReason::Paused)
)]
fn while_paused_an_open_session_shows_its_status_when_the_tabs_are_known(
    #[case] terminal: TerminalView,
    #[case] record: RecordState,
    #[case] start_trouble: bool,
    #[case] expected: Disposition,
) {
    let mut snapshot = snapshot(vec![asked(12, 0)], vec![], terminal);
    snapshot.record = record;
    if start_trouble {
        snapshot.start_trouble = Some(StartTrouble {
            at: now(),
            reason: "attempt to write a readonly database".to_string(),
        });
    }
    let view = decide(&snapshot);
    assert!(matches!(view.mode, AutoReviewMode::Paused(_)));
    assert_eq!(view.starts, vec![]);
    assert_eq!(view.dispositions.get(&pr(12)), Some(&expected));
}

#[test]
fn a_pull_request_in_a_repository_without_automatic_reviews_has_no_disposition() {
    let elsewhere = ReviewCandidate {
        pr: PrId {
            repo: RepoSlug::new("ooloth", "dotfiles"),
            number: 12,
        },
        ..asked(12, 0)
    };
    let view = decide(&snapshot(vec![elsewhere], vec![], tabs(&[])));
    assert_eq!(view.starts, vec![]);
    assert!(view.dispositions.is_empty(), "{:?}", view.dispositions);
}

#[test]
fn a_pull_request_of_mine_has_no_disposition() {
    let mine = ReviewCandidate {
        kind: PrKind::Mine,
        ..asked(12, 0)
    };
    let view = decide(&snapshot(vec![mine], vec![], tabs(&[])));
    assert!(view.dispositions.is_empty(), "{:?}", view.dispositions);
}

// ── the mode ─────────────────────────────────────────────────────────────────

#[rstest]
#[case::the_dev_profile_is_off(
    AutoReviewSwitch::DevProfile,
    tabs(&[]),
    RecordState::Readable(vec![]),
    AutoReviewMode::Off(OffReason::DevProfile)
)]
#[case::hub_auto_review_0_is_off(
    AutoReviewSwitch::TurnedOff,
    tabs(&[]),
    RecordState::Readable(vec![]),
    AutoReviewMode::Off(OffReason::TurnedOff)
)]
#[case::an_unknown_terminal_is_starting_up(
    AutoReviewSwitch::Enabled,
    TerminalView::Unknown,
    RecordState::Readable(vec![]),
    AutoReviewMode::StartingUp
)]
#[case::an_unavailable_terminal_pauses_with_its_reason(
    AutoReviewSwitch::Enabled,
    TerminalView::Unavailable(TerminalProblem::no_terminal()),
    RecordState::Readable(vec![]),
    AutoReviewMode::Paused(PauseReason::Terminal(TerminalProblem::no_terminal()))
)]
#[case::an_unreadable_record_pauses_with_its_reason(
    AutoReviewSwitch::Enabled,
    tabs(&[]),
    RecordState::Unreadable("agent_sessions has another shape".to_string()),
    AutoReviewMode::Paused(PauseReason::Record("agent_sessions has another shape".to_string()))
)]
#[case::otherwise_on(
    AutoReviewSwitch::Enabled,
    tabs(&[]),
    RecordState::Readable(vec![]),
    AutoReviewMode::On
)]
fn the_mode_follows_the_switch_the_terminal_and_the_record(
    #[case] switch: AutoReviewSwitch,
    #[case] terminal: TerminalView,
    #[case] record: RecordState,
    #[case] expected: AutoReviewMode,
) {
    let snapshot = AutoReviewSnapshot {
        candidates: vec![asked(12, 0)],
        config: AutoReviewConfig {
            switch,
            ..config(3)
        },
        terminal,
        record,
        in_flight: HashMap::new(),
        now: now(),
        start_trouble: None,
    };
    let view = decide(&snapshot);
    assert_eq!(view.mode, expected);
    if !matches!(view.mode, AutoReviewMode::On) {
        assert_eq!(view.starts, vec![]);
    }
}

/// With no repository opted in, the switch changes nothing anyone sees, so there is nothing to say.
#[rstest]
fn no_repository_with_automatic_reviews_is_off_with_nothing_to_say(
    #[values(
        AutoReviewSwitch::Enabled,
        AutoReviewSwitch::DevProfile,
        AutoReviewSwitch::TurnedOff
    )]
    switch: AutoReviewSwitch,
) {
    let snapshot = AutoReviewSnapshot {
        candidates: vec![asked(12, 0)],
        config: AutoReviewConfig {
            switch,
            rules: AutoReviewRules::default(),
        },
        terminal: tabs(&[]),
        ..AutoReviewSnapshot::default()
    };
    assert_eq!(
        decide(&snapshot).mode,
        AutoReviewMode::Off(OffReason::NoRepository)
    );
}

#[test]
fn while_paused_a_waiting_request_says_so() {
    let snapshot = snapshot(
        vec![asked(12, 0)],
        vec![],
        TerminalView::Unavailable(TerminalProblem::no_terminal()),
    );
    assert_eq!(
        disposition_of(&snapshot, 12),
        Some(Disposition::manual(ManualReason::Paused))
    );
}

#[test]
fn while_paused_a_failed_start_keeps_its_reason() {
    let snapshot = snapshot(
        vec![asked(12, 0)],
        vec![record(
            12,
            StartedBy::Auto,
            LaunchOutcome::Failed("no clone".to_string()),
        )],
        TerminalView::Unavailable(TerminalProblem::no_terminal()),
    );
    assert_eq!(
        disposition_of(&snapshot, 12),
        Some(Disposition::Failed {
            by: StartedBy::Auto,
            reason: "no clone".to_string()
        })
    );
}

// ── a launch another hub process runs, and starts that could not be written ──

/// Another TUI's launch is in no in-flight set here, so its row's age is what says it may still be
/// running: younger than the launch deadline reads starting, older reads interrupted.
#[rstest]
#[case::five_minutes_old_reads_starting(5, Disposition::Starting)]
#[case::seven_minutes_old_reads_interrupted(
    7,
    Disposition::Failed { by: StartedBy::Auto, reason: INTERRUPTED.to_string() }
)]
fn a_launching_row_another_tui_wrote_reads_by_its_age(
    #[case] minutes: i64,
    #[case] expected: Disposition,
) {
    let snapshot = snapshot(
        vec![asked(12, 0)],
        vec![record_aged(
            12,
            StartedBy::Auto,
            LaunchOutcome::Launching,
            minutes,
        )],
        tabs(&[]),
    );
    assert_eq!(disposition_of(&snapshot, 12), Some(expected));
}

/// A young launching row another TUI wrote holds its place under the limit, so this TUI does not
/// start a session in its place.
#[test]
fn another_tuis_launch_holds_its_place_under_the_limit() {
    let mut snapshot = snapshot(
        vec![asked(12, 0), asked(13, 1)],
        vec![record_aged(
            12,
            StartedBy::Auto,
            LaunchOutcome::Launching,
            1,
        )],
        tabs(&[]),
    );
    snapshot.config = config(1);
    let view = decide(&snapshot);
    assert_eq!(view.starts, vec![]);
    assert_eq!(
        view.dispositions.get(&pr(13)),
        Some(&Disposition::Queued { position: 1 })
    );
}

#[test]
fn a_failed_start_from_v_says_it_was_started_with_v() {
    let snapshot = snapshot(
        vec![asked(12, 0)],
        vec![record(
            12,
            StartedBy::Manual,
            LaunchOutcome::Failed("no clone".to_string()),
        )],
        tabs(&[]),
    );
    assert_eq!(
        disposition_of(&snapshot, 12),
        Some(Disposition::Failed {
            by: StartedBy::Manual,
            reason: "no clone".to_string()
        })
    );
}

/// A start that could not check its window or write its row pauses automatic reviews with its
/// reason for a minute, then starts resume.
#[rstest]
#[case::within_the_minute(30, false)]
#[case::after_the_minute(61, true)]
fn a_start_that_could_not_be_written_pauses_for_a_minute(
    #[case] seconds_ago: i64,
    #[case] resumed: bool,
) {
    let mut snapshot = snapshot(vec![asked(12, 0)], vec![], tabs(&[]));
    snapshot.start_trouble = Some(StartTrouble {
        at: now() - chrono::Duration::seconds(seconds_ago),
        reason: "attempt to write a readonly database".to_string(),
    });
    let view = decide(&snapshot);
    if resumed {
        assert_eq!(view.mode, AutoReviewMode::On);
        assert_eq!(view.starts.len(), 1);
    } else {
        assert_eq!(
            view.mode,
            AutoReviewMode::Paused(PauseReason::Start(
                "attempt to write a readonly database".to_string()
            ))
        );
        assert_eq!(view.starts, vec![]);
    }
}

#[test]
fn a_candidate_carries_its_pull_requests_pending_request_and_author_trust() {
    let pull_request = crate::PullRequest {
        number: 12,
        title: "a change".to_string(),
        repo: hub(),
        url: "https://github.com/ooloth/hub/pull/12".to_string(),
        age: chrono::Duration::zero(),
        urgency: crate::Urgency::High,
        kind: PrKind::ToReview,
        draft: false,
        author: "alice".to_string(),
        author_trust: AuthorTrust::Trusted(TrustedAuthor::Owner),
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
        merge_readiness: crate::MergeReadiness::Ready,
        activity: crate::pr_activity::PrActivity {
            requests: vec![crate::pr_activity::Requested::Me],
            my_request: Some(request(12, 0)),
            ..crate::pr_activity::PrActivity::default()
        },
    };
    let candidate = ReviewCandidate::of(&pull_request, Some(label(12)));
    assert_eq!(candidate.request, Some(request(12, 0)));
    assert_eq!(candidate.trust, AuthorTrust::Trusted(TrustedAuthor::Owner));
    assert_eq!(candidate.window_label, Some(label(12)));
}
