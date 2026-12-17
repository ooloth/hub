//! Carrying out what `domain::decide` concluded: each start in a fixed order, and each launch's
//! outcome once it reports back.

use std::sync::Arc;

use chrono::Utc;
use domain::pr_id::PrId;
use domain::{
    AgentSessionId, AutoReviewConfig, AutoReviewSnapshot, AutoStart, LaunchOutcome, NewSession,
    PullRequest, RecordState, ReviewCandidate, SessionKey, StartTrouble, StartedBy,
};
use tokio::sync::mpsc;

use super::snapshot::{listed_prs, record_state, review_window, statuses};
use crate::investigations;
use crate::state::{App, PrReview, PrReviewTarget};
use crate::terminal::{self, QuietClaim, WindowPlace};

/// What an automatic start running off the loop reports back.
#[derive(Debug)]
pub(crate) struct LaunchReport {
    /// The session's recorded key.
    pub(crate) key: SessionKey,
    /// The id the start would record, which its outcome is written against.
    pub(crate) session: AgentSessionId,
    /// What became of the start.
    pub(crate) result: StartResult,
}

/// What became of an automatic start.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum StartResult {
    /// Its row was written and its launch ran, opening its window or failing to.
    Launched(LaunchOutcome),
    /// It wrote no row, so nothing launched.
    Refused(StartRefused),
}

/// Why an automatic start wrote no row.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum StartRefused {
    /// The window was already open, so the next listing shows it.
    WindowOpen,
    /// Another start had written the row, such as another TUI's.
    RowHeld,
    /// The window could not be checked or the row could not be written, with when and why, which
    /// pauses automatic reviews for a minute.
    Error(StartTrouble),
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
        in_flight: app.data.in_flight.clone(),
        now: Utc::now(),
        start_trouble: app.data.start_trouble.clone(),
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
        start_one(app, config, &prs, &start, finished);
    }
}

/// Starts one session. On the loop it builds the row and marks the start in flight, so the next
/// decision hands it out no second time; everything that waits on another program runs off the
/// loop, in a fixed order: the window is checked vacant without changing what I see, the row is
/// written `launching`, and the launch runs, giving up at `domain::LAUNCH_GIVE_UP`. The start
/// reports back however it ends.
fn start_one(
    app: &mut App,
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
    let target = PrReviewTarget::from_pr(pr);
    let Some(session) = investigations::pr::review_record(
        &target,
        PrReview::ReviewPeer,
        StartedBy::Auto,
        AgentSessionId::from_uuid(uuid::Uuid::new_v4()),
        &start.window_label,
    ) else {
        unreachable!("decide starts only a pull request whose request for my review it read");
    };
    assert_eq!(
        session.key,
        start.key(),
        "the row an automatic start writes is the request decide chose"
    );
    let _ = app.data.in_flight.insert(
        session.key.clone(),
        domain::SessionLaunchInFlight {
            window_label: start.window_label.clone(),
            phase: domain::LaunchPhase::Running,
        },
    );

    let launch_config = investigations::pr::review_config(&target, PrReview::ReviewPeer);
    let spec = investigations::WorktreeSpec::PullRequest {
        project: project.clone(),
        number: pr.number,
        head_branch: pr.head_branch.clone(),
    };
    let config = Arc::clone(config);
    let finished = finished.clone();
    let profile = app.profile;
    let key = session.key.clone();
    let id = session.session;
    drop(tokio::spawn(async move {
        let starting = tokio::spawn(async move {
            start_off_loop(session, window, launch_config, spec, profile, &config).await
        });
        // A start that panics still reports back, so its key leaves flight.
        let result = match starting.await {
            Ok(result) => result,
            Err(err) => {
                StartResult::Launched(LaunchOutcome::Failed(format!("the launch stopped: {err}")))
            }
        };
        let _ = finished
            .send(LaunchReport {
                key,
                session: id,
                result,
            })
            .await;
    }));
}

/// The part of a start that waits on other programs: tmux or Rex, the database and git.
async fn start_off_loop(
    session: NewSession,
    window: domain::InvestigationWindow,
    launch_config: investigations::LaunchConfig,
    spec: investigations::WorktreeSpec,
    profile: domain::profile::Profile,
    config: &config::Config,
) -> StartResult {
    let trouble = |err: anyhow::Error| {
        StartResult::Refused(StartRefused::Error(StartTrouble {
            at: Utc::now(),
            reason: format!("{err:#}"),
        }))
    };
    let checked = {
        let window = window.clone();
        tokio::task::spawn_blocking(move || {
            terminal::claim_quietly(&window, "start an automatic review").map(|claim| match claim {
                QuietClaim::Vacant(vacant) => Some(vacant.name()),
                QuietClaim::Occupied => None,
            })
        })
        .await
    };
    match checked {
        Ok(Ok(Some(name))) => assert_eq!(
            name, session.window_label,
            "the label a row records is the window that opens"
        ),
        Ok(Ok(None)) => return StartResult::Refused(StartRefused::WindowOpen),
        Ok(Err(err)) => return trouble(err),
        Err(err) => return trouble(anyhow::Error::new(err)),
    }
    let claimed = tokio::task::spawn_blocking(move || {
        let conn = store::status_cache::connect(profile)?;
        store::agent_sessions::claim(
            &conn,
            &session,
            Utc::now(),
            store::agent_sessions::Replace::Nothing,
        )
    })
    .await;
    let claimed = match claimed {
        Ok(Ok(store::agent_sessions::Claim::Claimed(claimed))) => claimed,
        Ok(Ok(
            store::agent_sessions::Claim::AlreadyRecorded
            | store::agent_sessions::Claim::AlreadyStarting,
        )) => {
            return StartResult::Refused(StartRefused::RowHeld);
        }
        Ok(Err(err)) => return trouble(err),
        Err(err) => return trouble(anyhow::Error::new(err)),
    };
    let result = launch_within_give_up(
        launch_config,
        investigations::LaunchedBy::Unattended(claimed),
        &window,
        spec,
        config,
    )
    .await;
    StartResult::Launched(outcome_of(&result))
}

/// Runs a recorded launch, giving up at `domain::LAUNCH_GIVE_UP` so no launch is still running
/// when another hub process stops counting its row as starting.
pub(super) async fn launch_within_give_up(
    launch_config: investigations::LaunchConfig,
    by: investigations::LaunchedBy,
    window: &domain::InvestigationWindow,
    spec: investigations::WorktreeSpec,
    config: &config::Config,
) -> anyhow::Result<WindowPlace> {
    given_up_at(
        domain::LAUNCH_GIVE_UP,
        investigations::launch(launch_config, by, window, spec, config),
    )
    .await
}

/// Runs `launch`, failing with how long it was given once `limit` has passed. Dropping the launch
/// there kills the git it started, whose runner kills git's whole process group. A terminal call
/// already running on a blocking thread is not stopped, so a window can still open after the
/// launch was recorded as timed out.
async fn given_up_at(
    limit: std::time::Duration,
    launch: impl std::future::Future<Output = anyhow::Result<WindowPlace>>,
) -> anyhow::Result<WindowPlace> {
    tokio::time::timeout(limit, launch)
        .await
        .unwrap_or_else(|_| {
            Err(anyhow::anyhow!(
                "timed out after {} minutes",
                limit.as_secs() / 60
            ))
        })
}

/// What the status bar says when a launch's report found its row replaced by another start, such
/// as a `v` press in another TUI after this launch outlived the launch deadline.
pub(crate) fn superseded_notice(
    conn: &rusqlite::Connection,
    key: &SessionKey,
    reported: AgentSessionId,
) -> String {
    let holder = match store::agent_sessions::sessions(conn)
        .ok()
        .and_then(|records| records.into_iter().find(|record| &record.key == key))
    {
        Some(record) => format!("session {}", record.session),
        None => "another start".to_string(),
    };
    format!(
        "session {reported} on {} reported back after {holder} replaced its record, so its outcome is not recorded",
        key.signal
    )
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
    use super::{given_up_at, outcome_of};
    use crate::terminal::WindowPlace;
    use domain::LaunchOutcome;

    /// A launch that is still running when its time is up is given up and recorded as failed,
    /// so no launch runs on after other hub processes stop counting it as starting.
    #[tokio::test(start_paused = true)]
    async fn a_launch_that_outlives_the_give_up_is_recorded_failed() {
        let started = tokio::time::Instant::now();
        let result = given_up_at(domain::LAUNCH_GIVE_UP, std::future::pending()).await;
        assert_eq!(started.elapsed(), domain::LAUNCH_GIVE_UP);
        assert_eq!(
            outcome_of(&result),
            LaunchOutcome::Failed("timed out after 5 minutes".to_string())
        );
    }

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
