//! What `domain::decide` reads, gathered from the TUI's state, the record and the configuration.

use std::collections::HashMap;

use domain::pr_id::PrId;
use domain::{AgentStatus, InvestigationWindow, PullRequest, RecordState, TerminalView};
use workflows::status::StatusItem;

use crate::state::App;

/// The pull requests on screen.
pub(super) fn listed_prs(app: &App) -> Vec<PullRequest> {
    app.data
        .raw_items
        .iter()
        .filter_map(|item| match item {
            StatusItem::Pr(pr) => Some(pr.clone()),
            _ => None,
        })
        .collect()
}

/// The window `pr`'s `review-code` session opens in, or `None` when hub opens none for it: its
/// repository is not a tracked project, or its author is not a GitHub login a label may hold.
pub(super) fn review_window(
    config: &config::Config,
    pr: &PullRequest,
) -> Option<InvestigationWindow> {
    let author = domain::GitHubLogin::parse(&pr.author).ok()?;
    let project = config.projects.tracked(&pr.repo).ok()?;
    Some(InvestigationWindow::pr(
        &project.window_project(),
        pr.number,
        &domain::Authorship::of(author, &config.github_username),
        domain::PrWindowActivity::Review(domain::ReviewSkill::ReviewCode),
    ))
}

/// What the record holds: every row, or why it cannot be read. A table of another shape is
/// unreadable, so automatic reviews pause and say so rather than writing to it.
pub(super) fn record_state(
    conn: &rusqlite::Connection,
    shape: store::agent_sessions::TableShape,
) -> RecordState {
    match shape {
        store::agent_sessions::TableShape::Other => {
            RecordState::Unreadable(store::agent_sessions::OTHER_SHAPE.to_string())
        }
        store::agent_sessions::TableShape::Ready => match store::agent_sessions::sessions(conn) {
            Ok(records) => RecordState::Readable(records),
            Err(err) => RecordState::Unreadable(format!("{err:#}")),
        },
    }
}

/// What each listed pull request's `review-code` session is doing, for those whose tab the
/// terminal last listed, in a repository with automatic reviews or not. A row whose request has a
/// disposition shows that instead (`executor::run`).
pub(super) fn statuses(
    prs: &[PullRequest],
    config: &config::Config,
    terminal: &TerminalView,
) -> HashMap<PrId, AgentStatus> {
    let TerminalView::Known(tabs) = terminal else {
        return HashMap::new();
    };
    prs.iter()
        .filter_map(|pr| {
            let name = crate::terminal::window_name(&review_window(config, pr)?)?;
            Some((PrId::of(pr), tabs.status(&name)?))
        })
        .collect()
}
