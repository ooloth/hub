//! Carrying out what `domain::decide` concluded: each start in a fixed order, and each launch's
//! outcome once it reports back.

use std::sync::Arc;

use chrono::Utc;
use domain::pr_id::PrId;
use domain::{
    AutoReviewConfig, AutoReviewSnapshot, AutoStart, LaunchOutcome, PullRequest, RecordState,
    ReviewCandidate, SessionKey, StartedBy,
};
use tokio::sync::mpsc;

use super::snapshot::{listed_prs, record_state, review_window, statuses};
use crate::investigations;
use crate::state::{App, PrReview, PrReviewTarget};
use crate::terminal::{self, QuietClaim, WindowPlace};

/// What a launch running off the loop reports back.
#[derive(Debug)]
pub(crate) struct LaunchReport {
    /// The session's recorded key.
    pub(crate) key: SessionKey,
    /// What became of its launch.
    pub(crate) outcome: LaunchOutcome,
}

/// Reads the record, decides, keeps the view for the screen, and starts each session `decide`
/// says to. Runs on the loop, after each terminal poll, database read and launch report.
pub(crate) fn run(
    app: &mut App,
    conn: &rusqlite::Connection,
    config: &Arc<config::Config>,
    finished: &mpsc::Sender<LaunchReport>,
) {
    let record = record_state(conn, app.data.agent_sessions_table);
    app.data.recorded_labels = match &record {
        RecordState::Readable(records) => records
            .iter()
            .map(|record| record.window_label.clone())
            .collect(),
        RecordState::Unreadable(_) => Vec::new(),
    };
    let prs = listed_prs(app);
    app.data.agent_statuses = statuses(&prs, config, &app.data.terminal);
    let candidates = prs
        .iter()
        .map(|pr| {
            let label = review_window(config, pr).and_then(|window| terminal::window_name(&window));
            ReviewCandidate::of(pr, label)
        })
        .collect();
    let view = domain::decide(&AutoReviewSnapshot {
        candidates,
        config: AutoReviewConfig {
            switch: app.auto_review_switch,
            rules: config.auto_review.clone(),
        },
        terminal: app.data.terminal.clone(),
        record,
        in_flight: app.data.launches_in_flight(),
    });
    // A pull request with a disposition shows its session through it, so its row reads one
    // source; the statuses cover only the rest, such as a `v` session in a repository without
    // automatic reviews.
    app.data
        .agent_statuses
        .retain(|pr, _| !view.dispositions.contains_key(pr));
    let starts = view.starts.clone();
    app.data.auto_review = view;
    for start in starts {
        start_one(app, conn, config, &prs, &start, finished);
    }
}

/// Starts one session, in a fixed order: the window is checked vacant without
/// changing what I see, the row is written `launching`, and the launch runs off the loop,
/// reporting back once its window opened or failed to, so the start neither changes what I see nor holds up the loop.
///
/// A window found open, or a row that cannot be written, starts nothing: the next poll shows the
/// tab, or the next read pauses with why.
fn start_one(
    app: &mut App,
    conn: &rusqlite::Connection,
    config: &Arc<config::Config>,
    prs: &[PullRequest],
    start: &AutoStart,
    finished: &mpsc::Sender<LaunchReport>,
) {
    let Some(pr) = prs.iter().find(|pr| PrId::of(pr) == start.pr) else {
        unreachable!("decide starts a session for a pull request it was not given");
    };
    let (Some(window), Ok(project)) =
        (review_window(config, pr), config.projects.tracked(&pr.repo))
    else {
        unreachable!("decide starts only a pull request hub names a window for");
    };
    match terminal::claim_quietly(&window, "start an automatic review") {
        Ok(QuietClaim::Vacant(vacant)) => assert_eq!(
            vacant.name(),
            start.window_label,
            "the label a row records is the window that opens"
        ),
        Ok(QuietClaim::Occupied) | Err(_) => return,
    }
    let target = PrReviewTarget::from_pr(pr);
    let Some(session) = investigations::pr::review_record(
        &target,
        PrReview::ReviewPeer,
        StartedBy::Auto,
        domain::AgentSessionId::from_uuid(uuid::Uuid::new_v4()),
        &start.window_label,
    ) else {
        unreachable!("a review-code session on a listed pull request is always recorded");
    };
    assert_eq!(
        session.key,
        start.key(),
        "the row an automatic start writes is the request decide chose"
    );
    let claimed = match store::agent_sessions::claim(
        conn,
        &session,
        Utc::now(),
        store::agent_sessions::Replace::Nothing,
    ) {
        Ok(store::agent_sessions::Claim::Claimed(claimed)) => claimed,
        Ok(store::agent_sessions::Claim::AlreadyClaimed) | Err(_) => return,
    };
    let _ = app.data.in_flight.insert(session.key.clone());

    let launch_config = investigations::pr::review_config(&target, PrReview::ReviewPeer);
    let spec = investigations::WorktreeSpec::PullRequest {
        project: project.clone(),
        number: pr.number,
        head_branch: pr.head_branch.clone(),
    };
    let config = Arc::clone(config);
    let finished = finished.clone();
    let key = session.key;
    drop(tokio::spawn(async move {
        let launching = tokio::spawn(async move {
            investigations::launch(
                launch_config,
                investigations::LaunchedBy::Unattended(claimed),
                &window,
                spec,
                &config,
            )
            .await
        });
        // A launch that panics still reports back, so its row does not read as starting forever.
        let outcome = match launching.await {
            Ok(result) => outcome_of(&result),
            Err(err) => LaunchOutcome::Failed(format!("the launch stopped: {err}")),
        };
        let _ = finished.send(LaunchReport { key, outcome }).await;
    }));
}

/// What a launch's result records: its window opened, or why no session started.
pub(super) fn outcome_of(result: &anyhow::Result<WindowPlace>) -> LaunchOutcome {
    match result {
        Ok(WindowPlace::InView | WindowPlace::Opened(_)) => LaunchOutcome::Opened,
        Ok(WindowPlace::Selected | WindowPlace::AlreadyOpen(_)) => LaunchOutcome::Failed(
            "a window of the same name was already open, so no session started".to_string(),
        ),
        Err(err) => LaunchOutcome::Failed(format!("{err:#}")),
    }
}

#[cfg(test)]
mod tests {
    use super::outcome_of;
    use crate::terminal::WindowPlace;
    use domain::LaunchOutcome;

    #[test]
    fn a_window_that_opened_records_the_session_as_opened() {
        assert_eq!(outcome_of(&Ok(WindowPlace::InView)), LaunchOutcome::Opened);
    }

    /// A window found already open ran no session under the recorded id, so the row says so and
    /// `v` can retry once that window closes.
    #[test]
    fn a_window_already_open_records_that_no_session_started() {
        assert!(matches!(
            outcome_of(&Ok(WindowPlace::Selected)),
            LaunchOutcome::Failed(reason) if reason.contains("already open")
        ));
    }

    #[test]
    fn a_failed_launch_records_its_whole_error_chain() {
        let failure: anyhow::Result<WindowPlace> = Err(anyhow::anyhow!("timed out after 60s"))
            .map_err(|err| err.context("Failed to create PR worktree"));
        assert_eq!(
            outcome_of(&failure),
            LaunchOutcome::Failed("Failed to create PR worktree: timed out after 60s".to_string())
        );
    }
}
