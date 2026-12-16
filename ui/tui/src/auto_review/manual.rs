//! A review session started with `v`, recorded when its row can be written (decision 037).

use chrono::Utc;
use domain::LaunchOutcome;

use super::executor::outcome_of;
use crate::investigations;
use crate::state::{App, PrReview, PrReviewTarget};
use crate::terminal;

/// Starts a review session on `target` because I pressed `v`.
///
/// It always opens a window, recorded or not, and runs on the loop, since I chose that wait by
/// pressing the key. A `review-code` session is recorded before it opens, so it stands for its
/// request and hub starts no second session on it. The session id goes to Claude Code only when
/// this press wrote the row, so every id a session starts under is one the record holds. A row
/// whose launch failed or was interrupted is written over, so `v` retries it; one whose
/// launch this TUI still has in flight is not.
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
    let (claimed, mut unrecorded) = match (&record, app.data.agent_sessions_table) {
        (None, _) => (None, None),
        (Some(_), store::agent_sessions::TableShape::Other) => (
            None,
            Some(format!(
                "this session is not recorded: {}",
                store::agent_sessions::OTHER_SHAPE
            )),
        ),
        (Some(record), store::agent_sessions::TableShape::Ready) => {
            let replace = if app.data.in_flight.contains(&record.key) {
                store::agent_sessions::Replace::Nothing
            } else {
                store::agent_sessions::Replace::FailedOrInterrupted
            };
            match store::agent_sessions::claim(conn, record, Utc::now(), replace) {
                Ok(store::agent_sessions::Claim::Claimed(claimed)) => (Some(claimed), None),
                Ok(store::agent_sessions::Claim::AlreadyClaimed) => (None, None),
                Err(err) => (None, Some(format!("this session is not recorded: {err:#}"))),
            }
        }
    };
    let result = investigations::launch(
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
    if let (Some(_), Some(record)) = (claimed, &record) {
        let outcome: LaunchOutcome = outcome_of(&result);
        if let Err(err) = store::agent_sessions::record_outcome(conn, &record.key, &outcome) {
            unrecorded = Some(format!("couldn't record how this session started: {err:#}"));
        }
    }
    let notice = terminal::launch_notice(result);
    app.ui.flash = match (notice, unrecorded) {
        (Some(notice), Some(unrecorded)) => Some(format!("{notice} · {unrecorded}")),
        (Some(notice), None) | (None, Some(notice)) => Some(notice),
        (None, None) => app.ui.flash.take(),
    };
}
