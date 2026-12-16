//! A review session started with `v`, recorded when its row can be written (decision 037).

use chrono::{DateTime, Utc};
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
    /// The press claims the row, replacing it when its launch failed or is older than the launch
    /// deadline.
    Record(store::agent_sessions::Replace),
}

/// How a `v` press records its session, from what automatic reviews last said about its request
/// (`disposition`), whether this TUI is launching it, the table's shape and the time.
pub(crate) fn hand_start(
    disposition: Option<&Disposition>,
    in_flight: bool,
    table: store::agent_sessions::TableShape,
    now: DateTime<Utc>,
) -> HandStart {
    if in_flight || disposition == Some(&Disposition::Starting) {
        return HandStart::AlreadyStarting;
    }
    match table {
        store::agent_sessions::TableShape::Other => HandStart::Unrecorded,
        store::agent_sessions::TableShape::Ready => {
            HandStart::Record(store::agent_sessions::Replace::FailedOrInterrupted {
                older_than: now - domain::LAUNCH_DEADLINE,
            })
        }
    }
}

/// Starts a review session on `target` because I pressed `v`.
///
/// It runs on the loop, since I chose that wait by pressing the key. A `review-code` session on a
/// pending request is recorded before it opens, so it stands for that request and hub starts no
/// second session on it. The session id goes to Claude Code only when this press wrote the row, so
/// every id a session starts under is one the record holds. A row whose launch failed, or whose
/// `launching` row is past the launch deadline, is written over, so `v` retries it. A request whose
/// session is starting, here or in another hub process, opens nothing, so one request never gets
/// two sessions.
#[allow(clippy::future_not_send)] // conn holds rusqlite internals that are not Sync
pub(crate) async fn start_by_hand(
    app: &mut App,
    conn: &rusqlite::Connection,
    config: &config::Config,
    target: &PrReviewTarget,
    review: PrReview,
) {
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
    let (claimed, mut unrecorded) = match &record {
        None => (None, None),
        Some(record) => match hand_start(
            app.data.auto_review.dispositions.get(&record.key.signal),
            app.data.launches_in_flight().contains(&record.key),
            app.data.agent_sessions_table,
            Utc::now(),
        ) {
            HandStart::AlreadyStarting => {
                app.ui.flash = Some(format!(
                    "hub is already starting a review session on {}",
                    record.key.signal
                ));
                return;
            }
            HandStart::Unrecorded => (
                None,
                Some(format!(
                    "this session is not recorded: {}",
                    store::agent_sessions::OTHER_SHAPE
                )),
            ),
            HandStart::Record(replace) => {
                match store::agent_sessions::claim(conn, record, Utc::now(), replace) {
                    Ok(store::agent_sessions::Claim::Claimed(claimed)) => (Some(claimed), None),
                    Ok(store::agent_sessions::Claim::AlreadyClaimed) => (None, None),
                    Err(err) => (None, Some(format!("this session is not recorded: {err:#}"))),
                }
            }
        },
    };
    let recorded_as = claimed
        .as_ref()
        .map(store::agent_sessions::ClaimedSession::session);
    let result = launch_within_give_up(
        investigations::pr::review_config(target, review),
        investigations::LaunchedBy::Keypress(claimed),
        &window,
        investigations::WorktreeSpec::PullRequest {
            project,
            number: target.number,
            head_branch: target.head_branch.clone(),
        },
        config,
    )
    .await;
    if let (Some(session), Some(record)) = (recorded_as, &record) {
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
    let notice = terminal::launch_notice(result);
    app.ui.flash = match (notice, unrecorded) {
        (Some(notice), Some(unrecorded)) => Some(format!("{notice} · {unrecorded}")),
        (Some(notice), None) | (None, Some(notice)) => Some(notice),
        (None, None) => app.ui.flash.take(),
    };
}

#[cfg(test)]
mod tests {
    use chrono::{TimeZone, Utc};
    use domain::{AgentStatus, Disposition, ManualReason, StartedBy};
    use rstest::rstest;
    use store::agent_sessions::{Replace, TableShape};

    use super::{hand_start, HandStart};

    fn now() -> chrono::DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 12, 16, 12, 0, 0).unwrap()
    }

    fn retry() -> HandStart {
        HandStart::Record(Replace::FailedOrInterrupted {
            older_than: Utc.with_ymd_and_hms(2026, 12, 16, 11, 54, 0).unwrap(),
        })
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
    #[case::a_closed_session_claims_and_is_refused_by_the_store(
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
        assert_eq!(
            hand_start(disposition.as_ref(), in_flight, table, now()),
            expected
        );
    }
}
