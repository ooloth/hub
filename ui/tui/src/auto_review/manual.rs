//! A review session started with `v`, recorded when its row can be written (decision 037).

use chrono::Utc;
use domain::{Disposition, LaunchOutcome};

use super::executor::{launch_within_give_up, outcome_of};
use crate::investigations;
use crate::state::{App, PrReview, PrReviewTarget};
use crate::terminal;

/// How a `v` press on a request records its session.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum HandStart {
    /// A session for it is starting, here or in another hub process, so the press opens nothing.
    AlreadyStarting,
    /// The record has another shape, so the session opens unrecorded.
    Unrecorded,
    /// The press claims the row, replacing it when its launch failed or its `launching` row is
    /// older than the launch deadline.
    Record(store::agent_sessions::Replace),
}

/// What a `v` press does once its claim on the row has answered.
#[derive(Debug, Eq, PartialEq)]
pub(crate) enum AfterClaim {
    /// The session opens, recorded under `claimed` when the press wrote the row, and otherwise
    /// unrecorded, with `unrecorded` saying why when the status bar should.
    Open {
        claimed: Option<store::agent_sessions::ClaimedSession>,
        unrecorded: Option<String>,
    },
    /// Another start holds the row and its launch may still be running, so nothing opens.
    AlreadyStarting,
}

/// What the status bar says when a press opens nothing because a start is already running.
fn already_starting(signal: &domain::pr_id::PrId) -> String {
    format!("hub is already starting a review session on {signal}")
}

/// What a `v` press does given what its claim on the row found.
pub(crate) fn after_claim(claim: anyhow::Result<store::agent_sessions::Claim>) -> AfterClaim {
    match claim {
        Ok(store::agent_sessions::Claim::Claimed(claimed)) => AfterClaim::Open {
            claimed: Some(claimed),
            unrecorded: None,
        },
        Ok(store::agent_sessions::Claim::AlreadyStarting) => AfterClaim::AlreadyStarting,
        Ok(store::agent_sessions::Claim::AlreadyRecorded) => AfterClaim::Open {
            claimed: None,
            unrecorded: None,
        },
        Err(err) => AfterClaim::Open {
            claimed: None,
            unrecorded: Some(format!("this session is not recorded: {err:#}")),
        },
    }
}

/// How a `v` press records its session, from what automatic reviews last said about its request
/// (`disposition`), whether this TUI is launching it and the table's shape.
pub(crate) fn hand_start(
    disposition: Option<&Disposition>,
    in_flight: bool,
    table: store::agent_sessions::TableShape,
) -> HandStart {
    if in_flight || disposition == Some(&Disposition::Starting) {
        return HandStart::AlreadyStarting;
    }
    match table {
        store::agent_sessions::TableShape::Other => HandStart::Unrecorded,
        store::agent_sessions::TableShape::Ready => {
            HandStart::Record(store::agent_sessions::Replace::FailedOrInterrupted)
        }
    }
}

/// Starts a review session on `target` because I pressed `v`.
///
/// What needs no other program is decided on the loop: whether a start for the request is already
/// running here or in another hub process, in which case nothing opens. The claim on the row, the
/// launch and writing its outcome run off the loop (#446), and the press's report says what became
/// of it. A `review-code` session on a pending request is recorded before it opens when its row
/// can be written, and its session id goes to Claude Code only when this press wrote the row. A row
/// whose launch failed, or whose `launching` row is past the launch deadline, is written over, so
/// `v` retries it. A claim that finds another start running opens nothing and says so.
pub(crate) fn start_by_hand(
    app: &mut App,
    keys: &crate::key_launch::Keys,
    target: &PrReviewTarget,
    review: PrReview,
    key: crate::input::KeyPress,
) {
    let config: &config::Config = &keys.config;
    let Some(authorship) = crate::authorship(
        app,
        config,
        &target.author,
        &format!("PR #{}", target.number),
    ) else {
        return;
    };
    let Some(project) = crate::tracked_project(app, config, &crate::signal_repo(&target.repo))
    else {
        return;
    };
    let window = domain::InvestigationWindow::pr(
        &project.window_project(),
        target.number,
        &authorship,
        domain::PrWindowActivity::Review(review.skill()),
    );
    let label =
        terminal::window_name(&window).unwrap_or_else(|| window.label().as_str().to_string());
    let session = domain::AgentSessionId::from_uuid(uuid::Uuid::new_v4());
    let record = investigations::pr::review_record(
        target,
        review,
        domain::StartedBy::Manual,
        session,
        &label,
    );
    let recording = match record {
        None => PressRecording::NotRecorded,
        Some(record) => match hand_start(
            app.data.auto_review.dispositions.get(&record.key.signal),
            app.data.in_flight.contains_key(&record.key),
            app.data.agent_sessions_table,
        ) {
            HandStart::AlreadyStarting => {
                app.ui.flash = Some(already_starting(&record.key.signal));
                return;
            }
            HandStart::Unrecorded => PressRecording::Unrecordable,
            HandStart::Record(replace) => PressRecording::Claim { record, replace },
        },
    };
    let profile = app.profile;
    let config = std::sync::Arc::clone(&keys.config);
    let target = target.clone();
    let shown_label = window.label().as_str().to_string();
    crate::key_launch::spawn(
        app,
        &keys.launched,
        shown_label,
        press(
            recording, profile, config, target, review, project, window, key,
        ),
    );
}

/// Whether a `v` press records its session, once the loop has ruled out a start already running.
enum PressRecording {
    /// The press is not for a pending request, or not for `review-code`, so nothing is recorded.
    NotRecorded,
    /// The record has another shape, so the session opens unrecorded.
    Unrecordable,
    /// The press claims this row, replacing it as `replace` allows.
    Claim {
        record: domain::NewSession,
        replace: store::agent_sessions::Replace,
    },
}

/// The part of a `v` press that waits on other programs: the claim on the row, the launch and
/// writing its outcome. Returns what the status bar says.
#[allow(
    clippy::too_many_arguments,
    reason = "each argument is one part of the launch it opens, and the key press that asked for it"
)]
async fn press(
    recording: PressRecording,
    profile: domain::profile::Profile,
    config: std::sync::Arc<config::Config>,
    target: PrReviewTarget,
    review: PrReview,
    project: config::Project,
    window: domain::InvestigationWindow,
    key: crate::input::KeyPress,
) -> Option<String> {
    let (conn, claimed, mut unrecorded) = match recording {
        PressRecording::NotRecorded => (None, None, None),
        PressRecording::Unrecordable => (
            None,
            None,
            Some(format!(
                "this session is not recorded: {}",
                store::agent_sessions::OTHER_SHAPE
            )),
        ),
        PressRecording::Claim { record, replace } => {
            let claimed = tokio::task::spawn_blocking(move || {
                let conn = store::status_cache::connect(profile)?;
                let claim = store::agent_sessions::claim(&conn, &record, Utc::now(), replace);
                anyhow::Ok((conn, record, claim))
            })
            .await;
            match claimed {
                Ok(Ok((conn, record, claim))) => match after_claim(claim) {
                    AfterClaim::AlreadyStarting => {
                        return Some(already_starting(&record.key.signal));
                    }
                    AfterClaim::Open {
                        claimed,
                        unrecorded,
                    } => (Some((conn, record)), claimed, unrecorded),
                },
                Ok(Err(err)) => (
                    None,
                    None,
                    Some(format!("this session is not recorded: {err:#}")),
                ),
                Err(err) => (
                    None,
                    None,
                    Some(format!("this session is not recorded: {err}")),
                ),
            }
        }
    };
    let recorded_as = claimed
        .as_ref()
        .map(store::agent_sessions::ClaimedSession::session);
    let result = launch_within_give_up(
        investigations::pr::review_config(&target, review),
        investigations::LaunchedBy::Keypress(key, claimed),
        &window,
        investigations::WorktreeSpec::PullRequest {
            project,
            number: target.number,
            head_branch: target.head_branch.clone(),
        },
        &config,
    )
    .await;
    if let (Some(session), Some((conn, record))) = (recorded_as, &conn) {
        let outcome: LaunchOutcome = outcome_of(&result);
        match store::agent_sessions::record_outcome(conn, &record.key, session, &outcome) {
            Ok(store::agent_sessions::Recorded::Written) => {}
            Ok(store::agent_sessions::Recorded::Superseded) => {
                unrecorded = Some(super::executor::superseded_notice(
                    conn,
                    &record.key,
                    session,
                ));
            }
            Err(err) => {
                unrecorded = Some(format!("couldn't record how this session started: {err:#}"));
            }
        }
    }
    match (terminal::launch_notice(result), unrecorded) {
        (Some(notice), Some(unrecorded)) => Some(format!("{notice} · {unrecorded}")),
        (Some(notice), None) | (None, Some(notice)) => Some(notice),
        (None, None) => None,
    }
}

#[cfg(test)]
mod tests {
    use domain::{AgentStatus, Disposition, ManualReason, StartedBy};
    use rstest::rstest;
    use store::agent_sessions::{Replace, TableShape};

    use super::{after_claim, hand_start, AfterClaim, HandStart};

    fn retry() -> HandStart {
        HandStart::Record(Replace::FailedOrInterrupted)
    }

    #[rstest]
    #[case::starting_opens_nothing(
        Some(Disposition::Starting),
        false,
        TableShape::Ready,
        HandStart::AlreadyStarting
    )]
    #[case::in_flight_here_opens_nothing(None, true, TableShape::Ready, HandStart::AlreadyStarting)]
    #[case::a_failed_start_is_retried(
        Some(Disposition::Failed { by: StartedBy::Auto, reason: "no clone".to_string() }),
        false,
        TableShape::Ready,
        retry()
    )]
    #[case::a_closed_session_claims_and_the_store_keeps_its_row(
        Some(Disposition::Closed { by: StartedBy::Auto }),
        false,
        TableShape::Ready,
        retry()
    )]
    #[case::a_repository_without_automatic_reviews_records(None, false, TableShape::Ready, retry())]
    #[case::another_shape_opens_unrecorded(
        Some(Disposition::manual(ManualReason::Draft)),
        false,
        TableShape::Other,
        HandStart::Unrecorded
    )]
    #[case::an_open_tab_still_claims(
        Some(Disposition::Open { status: AgentStatus::Reviewing, by: None }),
        false,
        TableShape::Ready,
        retry()
    )]
    fn a_v_press_records_by_what_automatic_reviews_last_said(
        #[case] disposition: Option<Disposition>,
        #[case] in_flight: bool,
        #[case] table: TableShape,
        #[case] expected: HandStart,
    ) {
        assert_eq!(hand_start(disposition.as_ref(), in_flight, table), expected);
    }

    /// A press whose row another start holds opens nothing and says so; one whose row holds a
    /// session that opened, or whose claim failed, opens a session that is not recorded.
    #[rstest]
    #[case::a_launch_that_may_still_be_running_holds_the_row(
        Ok(store::agent_sessions::Claim::AlreadyStarting),
        AfterClaim::AlreadyStarting
    )]
    #[case::a_session_already_opened(
        Ok(store::agent_sessions::Claim::AlreadyRecorded),
        AfterClaim::Open { claimed: None, unrecorded: None }
    )]
    #[case::the_claim_failed(
        Err(anyhow::anyhow!("disk full")),
        AfterClaim::Open { claimed: None, unrecorded: Some("this session is not recorded: disk full".to_string()) }
    )]
    fn a_press_acts_on_what_its_claim_found(
        #[case] claim: anyhow::Result<store::agent_sessions::Claim>,
        #[case] expected: AfterClaim,
    ) {
        assert_eq!(after_claim(claim), expected);
    }

    #[test]
    fn a_press_that_wrote_the_row_opens_its_session_recorded() {
        let claimed = crate::test_support::claimed_session("6f1c1f6e-3b1e-4c6a-9a51-2f8a3c1d9e70");
        let session = claimed.session();
        let AfterClaim::Open {
            claimed: Some(opened),
            unrecorded: None,
        } = after_claim(Ok(store::agent_sessions::Claim::Claimed(claimed)))
        else {
            panic!("a press that wrote the row opens recorded");
        };
        assert_eq!(opened.session(), session);
    }
}
