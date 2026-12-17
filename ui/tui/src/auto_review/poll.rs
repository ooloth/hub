//! Asking the terminal which tabs are open in every session, off the event loop.

use domain::{TerminalProblem, TerminalView};
use tokio::sync::mpsc;

use super::snapshot::{listed_prs, review_window};
use crate::state::App;

/// How often the TUI asks the terminal which tabs are open. One ask in Rex is a listing of every
/// session, a tab listing per session and one status call per tab that belongs to a recorded
/// session or a listed pull request (`rex::every_tab`), each about 30 ms (Rex 1.0.1, 2026-12-15).
pub(crate) const POLL_INTERVAL: std::time::Duration = std::time::Duration::from_secs(3);

/// The Rex labels whose tabs' status the poll asks for: each listed pull request's `review-code`
/// tab, and every recorded session's tab, so a session whose pull request left the list stays
/// tracked. tmux reports no status, so it ignores them.
pub(crate) fn wanted_labels(app: &App, config: &config::Config) -> Vec<String> {
    let mut wanted: Vec<String> = listed_prs(app)
        .iter()
        .filter_map(|pr| review_window(config, pr))
        .map(|window| window.label().as_str().to_string())
        .chain(app.data.recorded_labels.iter().cloned())
        .collect();
    wanted.sort();
    wanted.dedup();
    wanted
}

/// Lists the terminal's tabs on a blocking thread and sends the view to the loop, with `poll`, the
/// listing's number in the order listings started.
///
/// The handle is awaited, so a panic in the listing reaches the loop as an unavailable terminal
/// instead of leaving the poll waiting for an answer that never comes.
pub(crate) fn spawn_poll(
    poll: u64,
    wanted: Vec<String>,
    answer: mpsc::Sender<(u64, TerminalView)>,
) {
    drop(tokio::spawn(async move {
        let listing = tokio::task::spawn_blocking(move || crate::terminal::tabs(&wanted));
        let view = match listing.await {
            Ok(view) => view,
            Err(err) => TerminalView::Unavailable(TerminalProblem::new(format!(
                "the terminal poll stopped: {err}"
            ))),
        };
        let _ = answer.send((poll, view)).await;
    }));
}
