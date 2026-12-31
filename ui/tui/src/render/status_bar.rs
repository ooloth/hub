use crate::display::FlatRow;
use crate::state::goals_view::{
    goals_launch, goals_url, GoalsAction, GoalsKey, GoalsLaunch, GOALS_KEYS,
};
use crate::state::{
    selected_launch, App, DetailMode, NumberedScreen, RefreshState, Screen, SubmenuState,
};
use chrono::Utc;
use domain::daemon_health::{DaemonRecord, DaemonStatus};
use domain::profile::Profile;

/// One key the status bar offers, and what pressing it does.
///
/// The key and the label stay apart until `hint_spans` draws them, so the key
/// can take the list title's style while the label stays dim.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct KeyHint {
    pub(crate) key: String,
    pub(crate) label: String,
}

impl KeyHint {
    pub(crate) fn new(key: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            key: key.into(),
            label: label.into(),
        }
    }
}

/// What the left side of the status bar shows.
///
/// An open submenu or the merge question wins over a flash message, and a flash
/// message wins over the keys the screen itself offers.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum StatusLeft {
    Flash(String),
    /// Keys to offer, after a prompt saying what they act on when a submenu
    /// or the merge question is open.
    Hints {
        prompt: Option<String>,
        hints: Vec<KeyHint>,
    },
}

/// Offered only when the selected row has a launch, saying what that launch does.
fn launch_hint(launch: &crate::state::Launch) -> KeyHint {
    KeyHint::new("i", launch.hint())
}

/// Returns the number of wrapped lines the body text produces at the given width.
/// Used to clamp scroll in the issue reader.
pub(crate) fn issue_body_line_count(body: Option<&str>, width: usize) -> usize {
    let text = body.unwrap_or("");
    if text.is_empty() {
        return 1; // placeholder "(no description)" is one line
    }
    text.lines()
        .map(|line| {
            if line.is_empty() {
                1
            } else {
                super::unified::wrap_text(line, width).len()
            }
        })
        .sum()
}

pub(crate) fn status_bar_left(app: &App) -> StatusLeft {
    if let Some((prompt, hints)) = prompt_hints(app) {
        return StatusLeft::Hints {
            prompt: Some(prompt),
            hints,
        };
    }
    if let Some(flash) = &app.ui.flash {
        return StatusLeft::Flash(flash.clone());
    }
    StatusLeft::Hints {
        prompt: None,
        hints: screen_hints(app),
    }
}

/// The prompt and keys of an open submenu or of the merge question.
fn prompt_hints(app: &App) -> Option<(String, Vec<KeyHint>)> {
    let screen = match app.ui.shown {
        NumberedScreen::Goals => return None,
        NumberedScreen::Signals => &app.ui.screen,
    };
    if app.ui.submenu == SubmenuState::PrActions {
        let prompt = match app.current_screen().selected_status_item() {
            Some(workflows::status::StatusItem::Pr(pr)) => format!("PR #{} · diff", pr.number),
            _ => "diff".to_string(),
        };
        let hints = vec![
            KeyHint::new("d", "delta"),
            KeyHint::new("l", "lazygit"),
            KeyHint::new("o", "octo"),
            KeyHint::new("Esc", "cancel"),
        ];
        return Some((prompt, hints));
    }
    if let SubmenuState::ReviewPicker(target) = &app.ui.submenu {
        // Options come from the same table the key handler resolves against, so
        // the bar cannot advertise a key that does nothing.
        let hints = target
            .ownership
            .review_options()
            .iter()
            .map(|option| KeyHint::new(option.key, option.label))
            .chain([KeyHint::new("Esc", "cancel")])
            .collect();
        return Some((format!("Review #{}", target.number), hints));
    }
    if let Screen::MergingPr { pr, .. } = screen {
        let question = format!("Squash and merge #{} into {}?", pr.number, pr.base_branch);
        let hints = vec![KeyHint::new("↩", "confirm"), KeyHint::new("Esc", "cancel")];
        return Some((question, hints));
    }
    None
}

/// The keys the screen that is showing offers.
fn screen_hints(app: &App) -> Vec<KeyHint> {
    match app.ui.shown {
        NumberedScreen::Goals => GOALS_KEYS
            .iter()
            .filter(|row| row.works_in(&app.ui.goals))
            .filter_map(|row| goals_hint(app, row))
            .chain([KeyHint::new("r", "refresh"), KeyHint::new("?", "keys")])
            .collect(),
        NumberedScreen::Signals => signals_hints(app, &app.ui.screen),
    }
}

/// What the status bar offers `row`'s key for now, or nothing when it would only say why it can't.
fn goals_hint(app: &App, row: &GoalsKey) -> Option<KeyHint> {
    let goals = match &app.data.goals {
        Some(Ok(goals)) => goals.as_slice(),
        Some(Err(_)) | None => &[],
    };
    let label = match row.action {
        GoalsAction::Investigate => match goals_launch(&app.ui.goals, goals) {
            GoalsLaunch::Start(launch) => launch.hint(),
            GoalsLaunch::Refused(_) => return None,
        },
        GoalsAction::OpenUrl => {
            let _page = goals_url(&app.ui.goals, goals).ok()?;
            "open"
        }
        GoalsAction::Move(_) | GoalsAction::Open | GoalsAction::Back => row.hint?,
    };
    Some(KeyHint::new(row.keys, label))
}

/// The keys the list or the open detail pane offers.
fn signals_hints(app: &App, screen: &Screen) -> Vec<KeyHint> {
    let Screen::UnifiedList {
        flat_rows,
        selected,
        detail_mode,
        ..
    } = screen
    else {
        return vec![];
    };
    let launch = selected_launch(app);
    match detail_mode {
        DetailMode::Hidden => {
            // `h` on a collapsed group nested in another collapses the one above it.
            let (expand_hint, collapse_hint) = match flat_rows.get(*selected) {
                Some(FlatRow::GroupHeader {
                    expanded: false,
                    parent_key: Some(_),
                    ..
                }) => (
                    Some(KeyHint::new("l", "expand")),
                    Some(KeyHint::new("h", "collapse")),
                ),
                Some(FlatRow::GroupHeader {
                    expanded: false,
                    parent_key: None,
                    ..
                }) => (Some(KeyHint::new("l", "expand")), None),
                Some(FlatRow::GroupHeader { expanded: true, .. } | FlatRow::GroupChild { .. }) => {
                    (None, Some(KeyHint::new("h", "collapse")))
                }
                _ => (None, None),
            };
            [
                Some(KeyHint::new("↩", "details")),
                Some(KeyHint::new("p", "prs")),
                Some(KeyHint::new("O", "issues")),
                Some(KeyHint::new("e", "errors")),
                Some(KeyHint::new("/", "search")),
                launch.as_ref().map(launch_hint),
                (app.current_screen().selected_item_kind() == crate::display::SelectedItemKind::Pr)
                    .then(|| KeyHint::new("v", "review")),
                (app.current_screen().selected_item_kind() == crate::display::SelectedItemKind::Pr)
                    .then(|| KeyHint::new("s", "session")),
                expand_hint,
                collapse_hint,
            ]
            .into_iter()
            .flatten()
            .collect()
        }
        DetailMode::Visible { .. } => match app.current_screen().selected_item_kind() {
            crate::display::SelectedItemKind::Pr => [
                Some(KeyHint::new("o", "open")),
                Some(KeyHint::new("d", "diff")),
                Some(KeyHint::new("v", "review")),
                Some(KeyHint::new("m", "merge")),
                launch.as_ref().map(launch_hint),
                Some(KeyHint::new("s", "session")),
                Some(KeyHint::new("Esc", "back")),
            ]
            .into_iter()
            .flatten()
            .collect(),
            crate::display::SelectedItemKind::Issue => [
                Some(KeyHint::new("o", "open")),
                Some(KeyHint::new("a", "approve")),
                launch.as_ref().map(launch_hint),
                Some(KeyHint::new("Esc", "back")),
            ]
            .into_iter()
            .flatten()
            .collect(),
            crate::display::SelectedItemKind::Other => [
                Some(KeyHint::new("o", "open")),
                launch.as_ref().map(launch_hint),
                Some(KeyHint::new("Esc", "back")),
            ]
            .into_iter()
            .flatten()
            .collect(),
        },
    }
}

/// The right-hand status text, led by the profile when it is not the default
/// one.
///
/// The default profile is left unnamed: it is what every installed run uses, so
/// naming it would grow this block on every run without telling anyone
/// anything. `mod.rs` sizes the right-hand area from `right_text`, which holds
/// this string, and gives the
/// left side `Constraint::Min(0)`, so every character here costs a character of
/// keybinding hints on a narrow terminal.
pub(crate) fn right_status_text(
    profile: Profile,
    state: &RefreshState,
    last_updated: Option<chrono::DateTime<Utc>>,
    now: chrono::DateTime<Utc>,
) -> String {
    let status = refresh_status_text(state, last_updated, now);
    if profile == Profile::Default {
        return status;
    }
    if status.is_empty() {
        return profile.to_string();
    }
    format!("{profile} · {status}")
}

/// What the refresh is doing, with no profile in it.
fn refresh_status_text(
    state: &RefreshState,
    last_updated: Option<chrono::DateTime<Utc>>,
    now: chrono::DateTime<Utc>,
) -> String {
    let age_str = |t: chrono::DateTime<Utc>| {
        let mins = (now - t).num_minutes();
        if mins == 0 {
            "just now".to_string()
        } else {
            format!("{mins}m ago")
        }
    };
    match state {
        RefreshState::InProgress => "refreshing…".to_string(),
        RefreshState::Partial(failed_sources) => {
            let time_str = match last_updated {
                Some(updated) => age_str(updated),
                None => "unknown".to_string(),
            };
            let sources = failed_sources.join(", ");
            format!("! {sources} failed (updated {time_str})")
        }
        RefreshState::Failed(err) => format!("refresh failed: {err}"),
        RefreshState::Idle => match last_updated {
            Some(t) => format!("updated {}", age_str(t)),
            None => String::new(),
        },
    }
}

/// The whole right-hand status text: the profile and the refresh, a warning when the daemon's
/// refreshes have stopped reaching the signals or the notifications, then any author `hub.toml`
/// names that GitHub has no account for. A narrow terminal cuts the text off at its end, and a
/// stopped daemon leaves every signal going stale where a misspelled author hides only that
/// author's pull requests, so the daemon's warning comes first.
pub(crate) fn right_text(app: &App, now: chrono::DateTime<Utc>) -> String {
    let status = right_status_text(
        app.profile,
        &app.data.refresh_state,
        app.data.last_updated,
        now,
    );
    let warning = daemon_warning(&app.data.daemon, app.data.database_error.as_deref(), now);
    [
        Some(status),
        warning,
        clone_updates_warning(&app.data.clone_updates),
        auto_review_warning(&app.data.auto_review.mode),
        unknown_authors_warning(&app.data.unknown_authors),
    ]
    .into_iter()
    .flatten()
    .filter(|part| !part.is_empty())
    .collect::<Vec<String>>()
    .join(" · ")
}

/// What the status bar says when the last update of the repository clones and their worktrees
/// failed: the first project that failed and how many more, or that none could be tried.
fn clone_updates_warning(updates: &crate::state::app::CloneUpdates) -> Option<String> {
    use crate::state::app::CloneUpdates;
    match updates {
        CloneUpdates::NotRunYet | CloneUpdates::Fine => None,
        CloneUpdates::Failed { first, rest } => match rest.len() {
            0 => Some(format!(
                "! {} repo clones and worktrees not updated: {}",
                first.project, first.reason
            )),
            more => Some(format!(
                "! {} +{more} more repo clones and worktrees not updated: {}",
                first.project, first.reason
            )),
        },
        CloneUpdates::Unavailable(reason) => {
            Some(format!("! repo clones and worktrees not updated: {reason}"))
        }
    }
}

/// What the status bar says while automatic reviews are paused, or off in a repository that opted
/// in, with why, or nothing otherwise, so running adds no permanent text. `HUB_AUTO_REVIEW=0` is
/// marked as a warning; a development TUI being off is expected, so it is not.
fn auto_review_warning(mode: &domain::AutoReviewMode) -> Option<String> {
    match mode {
        domain::AutoReviewMode::Paused(reason) => Some(format!("! auto-review paused: {reason}")),
        domain::AutoReviewMode::Off(domain::OffReason::DevProfile) => {
            Some("auto-review off on dev (HUB_AUTO_REVIEW=1)".to_string())
        }
        domain::AutoReviewMode::Off(domain::OffReason::TurnedOff) => {
            Some("! auto-review off: HUB_AUTO_REVIEW=0".to_string())
        }
        domain::AutoReviewMode::Off(domain::OffReason::NoRepository)
        | domain::AutoReviewMode::StartingUp
        | domain::AutoReviewMode::On => None,
    }
}

/// What the status bar says about authors `hub.toml` names that GitHub has no account for, or
/// nothing when there are none. It names `hub.toml`, not a source, because the fix is a spelling
/// there, not anything GitHub has to do. It names the first author and counts the rest, so the
/// warning stays short however many there are. The daemon's log names every one.
fn unknown_authors_warning(unknown: &[domain::AuthorLogin]) -> Option<String> {
    match unknown {
        [] => None,
        [one] => Some(format!("! hub.toml: unknown author {one}")),
        [first, rest @ ..] => Some(format!(
            "! hub.toml: unknown authors {first} +{} more",
            rest.len()
        )),
    }
}

/// What the status bar says about background refreshes, or nothing while they run on schedule.
///
/// Each warning names what stopped rather than the daemon, which is an implementation detail
/// until it affects the signals or the notifications.
pub(crate) fn daemon_warning(
    daemon: &DaemonRecord,
    database_error: Option<&str>,
    now: chrono::DateTime<Utc>,
) -> Option<String> {
    if let Some(error) = database_error {
        return Some(format!("! can't read hub.db: {error}"));
    }
    match daemon.status(now) {
        DaemonStatus::Current => None,
        DaemonStatus::Overdue { age } => Some(format!(
            "! no refresh in {}, notifications paused",
            whole_minutes_or_hours(age)
        )),
        DaemonStatus::WaitingForCredentials => {
            Some("! refresh waiting for 1Password, notifications paused".to_string())
        }
        DaemonStatus::NoneRecorded => {
            Some("! no background refresh yet, notifications off".to_string())
        }
        DaemonStatus::RanOnce => {
            Some("! no background refresh scheduled, notifications off".to_string())
        }
        DaemonStatus::OtherVersion => {
            Some("! can't read refresh status (another hub version)".to_string())
        }
    }
}

/// `47m` under an hour, and `3h` from an hour on, rounded down.
fn whole_minutes_or_hours(age: std::time::Duration) -> String {
    let minutes = age.as_secs() / 60;
    if minutes < 60 {
        format!("{minutes}m")
    } else {
        format!("{}h", minutes / 60)
    }
}

#[cfg(test)]
mod clone_updates_tests {
    use super::clone_updates_warning;
    use crate::state::app::CloneUpdates;

    fn failure(project: &str, reason: &str) -> workflows::fetch::CloneUpdateFailure {
        workflows::fetch::CloneUpdateFailure {
            project: project.to_string(),
            reason: reason.to_string(),
        }
    }

    #[rstest::rstest]
    #[case::not_run_yet(CloneUpdates::NotRunYet, None)]
    #[case::fine(CloneUpdates::Fine, None)]
    #[case::one_project(
        CloneUpdates::Failed { first: failure("hub", "git fetch timed out after 60s"), rest: vec![] },
        Some("! hub repo clones and worktrees not updated: git fetch timed out after 60s")
    )]
    #[case::several_projects(
        CloneUpdates::Failed {
            first: failure("hub", "git fetch timed out after 60s"),
            rest: vec![failure("web", "git fetch failed"), failure("api", "git fetch failed")],
        },
        Some("! hub +2 more repo clones and worktrees not updated: git fetch timed out after 60s")
    )]
    #[case::none_could_be_tried(
        CloneUpdates::Unavailable("failed to create ~/.hub/repos".to_string()),
        Some("! repo clones and worktrees not updated: failed to create ~/.hub/repos")
    )]
    fn a_failed_clone_update_says_which_project_and_why(
        #[case] updates: CloneUpdates,
        #[case] expected: Option<&str>,
    ) {
        assert_eq!(clone_updates_warning(&updates).as_deref(), expected);
    }
}

#[cfg(test)]
mod auto_review_warning_tests {
    use super::auto_review_warning;
    use domain::{AutoReviewMode, OffReason};
    use rstest::rstest;

    /// The status bar says why automatic reviews are off, marks `HUB_AUTO_REVIEW=0` as unusual,
    /// and says nothing when no repository opted in.
    #[rstest]
    #[case::no_repository(AutoReviewMode::Off(OffReason::NoRepository), None)]
    #[case::the_dev_profile(
        AutoReviewMode::Off(OffReason::DevProfile),
        Some("auto-review off on dev (HUB_AUTO_REVIEW=1)")
    )]
    #[case::turned_off(
        AutoReviewMode::Off(OffReason::TurnedOff),
        Some("! auto-review off: HUB_AUTO_REVIEW=0")
    )]
    #[case::on(AutoReviewMode::On, None)]
    fn the_status_bar_says_why_automatic_reviews_are_off(
        #[case] mode: AutoReviewMode,
        #[case] expected: Option<&str>,
    ) {
        assert_eq!(auto_review_warning(&mode).as_deref(), expected);
    }
}
