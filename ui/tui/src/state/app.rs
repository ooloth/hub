use chrono::{DateTime, Utc};
use workflows::status::StatusItem;

use crate::state::types::{Screen, SubmenuState};

#[derive(Debug, Default)]
pub(crate) struct UiState {
    pub(crate) screen: Screen,
    pub(crate) show_help: bool,
    pub(crate) flash: Option<String>,
    pub(crate) query_input: Option<String>,
    pub(crate) pending_g: bool,
    /// Which two-key submenu is currently intercepting keypresses, if any.
    pub(crate) submenu: SubmenuState,
}

#[derive(Debug, Default)]
pub(crate) struct DataState {
    pub(crate) raw_items: Vec<StatusItem>,
    pub(crate) refresh_state: crate::state::types::RefreshState,
    pub(crate) last_updated: Option<DateTime<Utc>>,
    /// The daemon's last record, as of the last read of the database.
    pub(crate) daemon: domain::daemon_health::DaemonRecord,
    /// Why the last read of the database failed, until a read succeeds.
    pub(crate) database_error: Option<String>,
    /// Authors `hub.toml`'s author lists name that GitHub has no account for, as of the last
    /// refresh shown. A refresh whose author check got no answer from GitHub names none here, and
    /// the check's failure shows among the failed sources instead.
    pub(crate) unknown_authors: Vec<domain::AuthorLogin>,
    /// What each listed pull request's `review-code` session is doing, as the terminal last
    /// reported it. A pull request with no such tab, or whose request has a disposition, which its
    /// row shows instead, is absent.
    pub(crate) agent_statuses: std::collections::HashMap<domain::pr_id::PrId, domain::AgentStatus>,
    /// What the terminal last said about the tabs open in every session of it.
    pub(crate) terminal: domain::TerminalView,
    /// What automatic reviews last decided: the mode and each request's disposition.
    pub(crate) auto_review: domain::AutoReviewView,
    /// The sessions this TUI is launching whose launch has not reported back.
    pub(crate) in_flight: std::collections::HashSet<domain::SessionKey>,
    /// Sessions whose launch reported its window open, each with the number of the first listing
    /// of the terminal that started after the report. Until that listing answers, the tab may not
    /// be in the view yet, so the session still counts as in flight.
    pub(crate) awaiting_listing: std::collections::HashMap<domain::SessionKey, u64>,
    /// How many listings of the terminal have started.
    pub(crate) polls_started: u64,
    /// The last automatic start that could not check its window or write its row, which pauses
    /// automatic reviews for `domain::START_TROUBLE_PAUSE`.
    pub(crate) start_trouble: Option<domain::StartTrouble>,
    /// The window label of every recorded session, as the record was last read, so the terminal
    /// poll asks after a session whose pull request left the list.
    pub(crate) recorded_labels: Vec<String>,
    /// Whether the record of agent sessions can be written. Another shape leaves sessions
    /// unrecorded rather than dropping the history (decision 037).
    pub(crate) agent_sessions_table: store::agent_sessions::TableShape,
}

impl DataState {
    /// The sessions `domain::decide` treats as in flight: launches that have not reported back,
    /// and windows reported open that no listing since has had the chance to show.
    pub(crate) fn launches_in_flight(&self) -> std::collections::HashSet<domain::SessionKey> {
        self.in_flight
            .iter()
            .chain(self.awaiting_listing.keys())
            .cloned()
            .collect()
    }
}

#[derive(Debug, Default)]
pub(crate) struct App {
    pub(crate) ui: UiState,
    pub(crate) data: DataState,
    /// Which set of hub's state this process reads and writes. Fixed at startup,
    /// so it sits beside `ui` and `data` rather than inside either: `UiState`
    /// changes with input and `DataState` is what the cache produced.
    pub(crate) profile: domain::profile::Profile,
    /// Whether this process starts review sessions on its own, from the profile and
    /// `HUB_AUTO_REVIEW`. Fixed at startup, like `profile`.
    pub(crate) auto_review_switch: domain::AutoReviewSwitch,
}

impl App {
    pub(crate) const fn current_screen(&self) -> &Screen {
        &self.ui.screen
    }

    pub(crate) const fn active_list_len(&self) -> usize {
        match &self.ui.screen {
            Screen::UnifiedList { flat_rows, .. } => flat_rows.len(),
            Screen::MergingPr { .. } => 0,
        }
    }

    pub(crate) const fn move_up(&mut self) {
        if let Screen::UnifiedList { selected, .. } = &mut self.ui.screen {
            *selected = selected.saturating_sub(1);
        }
    }

    pub(crate) const fn move_down(&mut self) {
        let len = self.active_list_len();
        if let Screen::UnifiedList { selected, .. } = &mut self.ui.screen {
            if len > 0 && *selected < len - 1 {
                *selected += 1;
            }
        }
    }

    pub(crate) const fn move_to_top(&mut self) {
        if let Screen::UnifiedList { selected, .. } = &mut self.ui.screen {
            *selected = 0;
        }
    }

    pub(crate) const fn move_to_bottom(&mut self) {
        let len = self.active_list_len();
        if len == 0 {
            return;
        }
        if let Screen::UnifiedList { selected, .. } = &mut self.ui.screen {
            *selected = len - 1;
        }
    }

    pub(crate) const fn move_page_up(&mut self) {
        const PAGE: usize = 10;
        if let Screen::UnifiedList { selected, .. } = &mut self.ui.screen {
            *selected = selected.saturating_sub(PAGE);
        }
    }

    pub(crate) fn move_page_down(&mut self) {
        const PAGE: usize = 10;
        let len = self.active_list_len();
        if len == 0 {
            return;
        }
        if let Screen::UnifiedList { selected, .. } = &mut self.ui.screen {
            *selected = (*selected + PAGE).min(len - 1);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use rstest::rstest;
    use workflows::status::StatusItem;

    use super::{App, UiState};
    use crate::display::{flatten, Filter};
    use crate::state::types::{DetailMode, Screen};

    fn stub_item() -> StatusItem {
        StatusItem::Ci(domain::CiFailure {
            repo: domain::RepoSlug::new("ooloth", "hub"),
            workflow_name: "CI".to_string(),
            job_name: None,
            step_name: None,
            error: None,
            age: chrono::Duration::zero(),
            urgency: domain::Urgency::High,
            url: "https://example.com".to_string(),
        })
    }

    fn list_app(item_count: usize, selected: usize) -> App {
        let items: Vec<_> = (0..item_count)
            .map(|_| crate::display::DisplayItem::Single(stub_item()))
            .collect();
        let expanded = HashSet::new();
        let flat_rows = flatten(&items, &expanded);
        App {
            ui: UiState {
                screen: Screen::UnifiedList {
                    items,
                    flat_rows,
                    selected,
                    filter: Filter::default(),
                    expanded_groups: expanded,
                    detail_mode: DetailMode::Hidden,
                },
                ..UiState::default()
            },
            ..App::default()
        }
    }

    fn list_selected(app: &App) -> usize {
        match &app.ui.screen {
            Screen::UnifiedList { selected, .. } => *selected,
            Screen::MergingPr { .. } => panic!("not in list screen"),
        }
    }

    #[rstest]
    #[case(3, 1, 0)]
    #[case(3, 0, 0)]
    fn list_move_up(#[case] n: usize, #[case] start: usize, #[case] end: usize) {
        let mut app = list_app(n, start);
        app.move_up();
        assert_eq!(list_selected(&app), end);
    }

    #[rstest]
    #[case(3, 1, 2)]
    #[case(3, 2, 2)]
    fn list_move_down(#[case] n: usize, #[case] start: usize, #[case] end: usize) {
        let mut app = list_app(n, start);
        app.move_down();
        assert_eq!(list_selected(&app), end);
    }

    #[rstest]
    #[case(20, 15, 5)]
    #[case(20, 5, 0)]
    fn list_move_page_up(#[case] n: usize, #[case] start: usize, #[case] end: usize) {
        let mut app = list_app(n, start);
        app.move_page_up();
        assert_eq!(list_selected(&app), end);
    }

    #[rstest]
    #[case(25, 5, 15)]
    #[case(25, 18, 24)]
    fn list_move_page_down(#[case] n: usize, #[case] start: usize, #[case] end: usize) {
        let mut app = list_app(n, start);
        app.move_page_down();
        assert_eq!(list_selected(&app), end);
    }

    #[test]
    fn active_list_len_returns_flat_rows_count() {
        let app = list_app(5, 0);
        assert_eq!(app.active_list_len(), 5);
    }
}
