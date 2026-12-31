use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::display::{Category, SelectedItemKind};
use crate::state::goals_view::{goals_key, GoalsKeyPress};
use crate::state::{Action, App, NumberedScreen, PrOwnership, Screen, SubmenuState};

/// Proof that a key the user pressed asked for what follows. Only [`key_to_action`] makes one, so
/// a launch that needs one cannot be made by a path no key started
/// (`docs/invariants/an-agent-session-hub-starts-on-its-own-is-recorded-before-it-opens.md`).
#[derive(Debug)]
pub(crate) struct KeyPress(());

impl KeyPress {
    /// A key press for a test, which has no terminal to press one in.
    #[cfg(test)]
    pub(crate) const fn for_test() -> Self {
        Self(())
    }
}

/// The action `key` asks for, if any, with the proof that a key asked for it.
pub(crate) fn key_to_action(app: &App, key: KeyEvent) -> Option<(Action, KeyPress)> {
    action_for_key(app, key).map(|action| (action, KeyPress(())))
}

fn action_for_key(app: &App, key: KeyEvent) -> Option<Action> {
    match app.ui.shown {
        NumberedScreen::Goals => goals_screen_key(app, key),
        NumberedScreen::Signals => signals_screen_key(app, &app.ui.screen, key),
    }
}

/// The action of a key every screen shares, if `key` is one.
fn shared_key(app: &App, key: KeyEvent) -> Option<Action> {
    match (key.code, key.modifiers) {
        (KeyCode::Char('q'), _) | (KeyCode::Char('c'), KeyModifiers::CONTROL) => Some(Action::Quit),
        (KeyCode::Char('?'), _) => Some(Action::ToggleHelp),
        (KeyCode::Char('r'), _) => Some(Action::Refresh),
        (KeyCode::Esc, _) if app.ui.show_help => Some(Action::CloseHelp),
        (KeyCode::Char(c), _) if !app.ui.show_help => {
            NumberedScreen::for_key(c).map(Action::ShowScreen)
        }
        _ => None,
    }
}

fn goals_screen_key(app: &App, key: KeyEvent) -> Option<Action> {
    if let Some(action) = shared_key(app, key) {
        return Some(action);
    }
    if app.ui.show_help {
        return None;
    }
    match goals_key(key, &app.ui.goals, app.ui.pending_g) {
        GoalsKeyPress::Action(action) => Some(Action::Goals(action)),
        GoalsKeyPress::FirstOfTwo => Some(Action::PendingG),
        GoalsKeyPress::Unknown => None,
    }
}

fn signals_screen_key(app: &App, screen: &Screen, key: KeyEvent) -> Option<Action> {
    match &app.ui.submenu {
        SubmenuState::ReviewPicker(target) => {
            return Some(review_picker_submenu_key(key, target.ownership))
        }
        SubmenuState::PrActions => return Some(pr_action_submenu_key(key)),
        SubmenuState::None => {}
    }

    // Query mode intercepts all keys (Ctrl-C still quits).
    if app.ui.query_input.is_some() {
        return query_mode_key(key);
    }

    // Merge confirmation intercepts all keys (Ctrl-C still quits).
    if matches!(screen, Screen::MergingPr { .. }) {
        return merge_confirm_key(key);
    }

    let can_go_back = matches!(
        screen,
        Screen::UnifiedList {
            detail_mode: crate::state::DetailMode::Visible { .. },
            ..
        }
    );
    let has_filter = match screen {
        Screen::UnifiedList { filter, .. } => !filter.is_empty(),
        Screen::MergingPr { .. } => false,
    };

    if let Some(action) = shared_key(app, key) {
        return Some(action);
    }
    match (key.code, key.modifiers) {
        (KeyCode::Esc, _) if can_go_back => return Some(Action::Back),
        (KeyCode::Esc, _) if has_filter => return Some(Action::ClearFilter),
        _ => {}
    }

    if app.ui.show_help {
        return None;
    }

    // gg: second g completes the sequence.
    if app.ui.pending_g && key.code == KeyCode::Char('g') {
        return Some(Action::MoveToTop);
    }

    match screen {
        Screen::UnifiedList { detail_mode, .. } => {
            let item_kind = screen.selected_item_kind();
            unified_list_keys(key, detail_mode, item_kind)
        }
        Screen::MergingPr { .. } => unreachable!("handled above"),
    }
}

const fn pr_action_submenu_key(key: KeyEvent) -> Action {
    if matches!(
        (key.code, key.modifiers),
        (KeyCode::Char('c'), KeyModifiers::CONTROL)
    ) {
        return Action::Quit;
    }
    match key.code {
        KeyCode::Char('d') => Action::OpenPrDiffInDelta,
        KeyCode::Char('l') => Action::OpenInLazygit,
        KeyCode::Char('o') => Action::OpenInOcto,
        // Esc and any unrecognized key dismiss the submenu without closing the split view.
        _ => Action::CancelPrSubmenu,
    }
}

const fn query_mode_key(key: KeyEvent) -> Option<Action> {
    if matches!(
        (key.code, key.modifiers),
        (KeyCode::Char('c'), KeyModifiers::CONTROL)
    ) {
        return Some(Action::Quit);
    }
    match key.code {
        KeyCode::Esc => Some(Action::CancelQuery),
        KeyCode::Enter => Some(Action::CommitQuery),
        KeyCode::Backspace => Some(Action::BackspaceQuery),
        KeyCode::Char(c) => Some(Action::AppendQuery(c)),
        _ => None,
    }
}

fn unified_list_keys(
    key: KeyEvent,
    detail_mode: &crate::state::DetailMode,
    item_kind: SelectedItemKind,
) -> Option<Action> {
    let split_active = matches!(detail_mode, crate::state::DetailMode::Visible { .. });
    match (key.code, key.modifiers) {
        (KeyCode::Up | KeyCode::Char('k'), _) => Some(Action::MoveUp),
        (KeyCode::Down | KeyCode::Char('j'), _) => Some(Action::MoveDown),
        (KeyCode::Char('J'), _) if split_active => Some(Action::ScrollDetailDown),
        (KeyCode::Char('K'), _) if split_active => Some(Action::ScrollDetailUp),
        // The review picker needs only the selected PR, so it opens from the list as well.
        (KeyCode::Char('v'), _) if item_kind == SelectedItemKind::Pr => {
            Some(Action::OpenReviewPicker)
        }
        // PR-specific actions available when split view is showing a PR.
        (KeyCode::Char('m'), _) if split_active && item_kind == SelectedItemKind::Pr => {
            Some(Action::MergePr)
        }
        // d arms the PR actions submenu (delta diff, lazygit, Octo) when split view shows a PR.
        (KeyCode::Char('d'), _) if split_active && item_kind == SelectedItemKind::Pr => {
            Some(Action::PrActionSubmenu)
        }
        // Issue-specific actions available when split view is showing an issue.
        (KeyCode::Char('a'), _) if split_active && item_kind == SelectedItemKind::Issue => {
            Some(Action::ApproveForAgent)
        }
        (KeyCode::Char('h'), _) => Some(Action::CollapseGroup),
        (KeyCode::Char('l'), _) => Some(Action::ExpandGroup),
        (KeyCode::Char('g'), _) => Some(Action::PendingG),
        (KeyCode::Char('G'), _) => Some(Action::MoveToBottom),
        (KeyCode::Char('u'), KeyModifiers::CONTROL) => Some(Action::MovePageUp),
        (KeyCode::Char('d'), KeyModifiers::CONTROL) => Some(Action::MovePageDown),
        (KeyCode::Enter, _) => Some(Action::Enter),
        (KeyCode::Char('i'), _) => Some(Action::Investigate),
        (KeyCode::Char('s'), _) if item_kind == SelectedItemKind::Pr => Some(Action::ShowSession),
        (KeyCode::Char('p'), _) => Some(Action::FilterCategory(Category::Prs)),
        (KeyCode::Char('e'), _) => Some(Action::FilterCategory(Category::Errors)),
        (KeyCode::Char('o'), _) => Some(Action::OpenUrl),
        (KeyCode::Char('O'), _) => Some(Action::FilterCategory(Category::Issues)),
        (KeyCode::Char('a'), _) => Some(Action::ClearFilter),
        (KeyCode::Char('/'), _) => Some(Action::StartQuery),
        _ => None,
    }
}

/// Resolves a keypress against the reviews offered for a PR with this ownership.
///
/// The option table is the same one the status bar renders from, so a key the
/// bar advertises always resolves here and a key it does not advertise never
/// does.
fn review_picker_submenu_key(key: KeyEvent, ownership: PrOwnership) -> Action {
    if matches!(
        (key.code, key.modifiers),
        (KeyCode::Char('c'), KeyModifiers::CONTROL)
    ) {
        return Action::Quit;
    }
    if let KeyCode::Char(pressed) = key.code {
        if let Some(option) = ownership
            .review_options()
            .iter()
            .find(|option| option.key == pressed)
        {
            return Action::CommitReview(option.review);
        }
    }
    // Esc, and any key with no review for this ownership, dismiss the submenu
    // and leave the detail pane as it was.
    Action::CancelReview
}

const fn merge_confirm_key(key: KeyEvent) -> Option<Action> {
    if matches!(
        (key.code, key.modifiers),
        (KeyCode::Char('c'), KeyModifiers::CONTROL)
    ) {
        return Some(Action::Quit);
    }
    match key.code {
        KeyCode::Esc => Some(Action::CancelMerge),
        KeyCode::Enter => Some(Action::CommitMerge),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::action_for_key;
    use crate::display::{flatten, Category, DisplayItem, Filter, ListSnapshot};
    use crate::state::goals_view::{GoalsAction, Move};
    use crate::state::{
        Action, App, DetailMode, NumberedScreen, PrOwnership, PrReview, PrReviewTarget, Screen,
        SubmenuState, UiState,
    };
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use rstest::rstest;
    use workflows::status::StatusItem;

    fn k(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn ch(c: char) -> KeyEvent {
        k(KeyCode::Char(c))
    }

    fn ctrl(c: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL)
    }

    fn filtered_app(category: Category) -> App {
        App {
            ui: UiState {
                screen: Screen::UnifiedList {
                    items: vec![],
                    flat_rows: vec![],
                    selected: 0,
                    filter: Filter {
                        category: Some(category),
                        query: None,
                    },
                    expanded_groups: std::collections::HashSet::new(),
                    detail_mode: DetailMode::Hidden,
                },
                ..UiState::default()
            },
            ..App::default()
        }
    }

    fn querying_app() -> App {
        App {
            ui: UiState {
                query_input: Some("hub".to_string()),
                ..UiState::default()
            },
            ..App::default()
        }
    }

    #[rstest]
    #[case(ch('q'), Some(Action::Quit))]
    #[case(ctrl('c'), Some(Action::Quit))]
    #[case(ch('?'), Some(Action::ToggleHelp))]
    #[case(ch('r'), Some(Action::Refresh))]
    fn universal_keys_fire_in_unified_list(
        #[case] key: KeyEvent,
        #[case] expected: Option<Action>,
    ) {
        assert_eq!(action_for_key(&App::default(), key), expected);
    }

    #[test]
    fn esc_closes_help_when_help_is_open() {
        let app = App {
            ui: UiState {
                show_help: true,
                ..UiState::default()
            },
            ..App::default()
        };
        assert_eq!(
            action_for_key(&app, k(KeyCode::Esc)),
            Some(Action::CloseHelp)
        );
    }

    #[test]
    fn esc_clears_filter_when_filter_active() {
        assert_eq!(
            action_for_key(&filtered_app(Category::Prs), k(KeyCode::Esc)),
            Some(Action::ClearFilter)
        );
    }

    #[test]
    fn esc_does_nothing_from_unified_list_without_filter() {
        assert_eq!(action_for_key(&App::default(), k(KeyCode::Esc)), None);
    }

    #[test]
    fn keys_blocked_when_help_is_open() {
        let app = App {
            ui: UiState {
                show_help: true,
                ..UiState::default()
            },
            ..App::default()
        };
        assert_eq!(action_for_key(&app, k(KeyCode::Enter)), None);
        assert_eq!(action_for_key(&app, ch('j')), None);
    }

    fn on_goals() -> App {
        App {
            ui: UiState {
                shown: NumberedScreen::Goals,
                ..UiState::default()
            },
            ..App::default()
        }
    }

    #[rstest]
    #[case::from_signals(App::default())]
    #[case::from_goals(on_goals())]
    #[case::with_the_detail_pane_open(split_view_app_with_pr())]
    fn a_number_key_shows_its_screen(#[case] app: App) {
        assert_eq!(
            action_for_key(&app, ch('2')),
            Some(Action::ShowScreen(NumberedScreen::Goals))
        );
        assert_eq!(
            action_for_key(&app, ch('4')),
            Some(Action::ShowScreen(NumberedScreen::Signals))
        );
        assert_eq!(action_for_key(&app, ch('1')), None);
        assert_eq!(action_for_key(&app, ch('3')), None);
    }

    /// Where a key already means something else, or nothing, a number key does what any other
    /// unused key does.
    #[rstest]
    #[case::typing_a_search(querying_app(), Some(Action::AppendQuery('2')))]
    #[case::in_the_review_menu(picker_app(PrOwnership::Mine), Some(Action::CancelReview))]
    #[case::in_the_merge_question(merging_app(), None)]
    #[case::in_the_help(App { ui: UiState { show_help: true, ..UiState::default() }, ..App::default() }, None)]
    #[case::in_the_help_on_goals(App { ui: UiState { show_help: true, ..on_goals().ui }, ..App::default() }, None)]
    fn a_number_key_is_an_ordinary_key_elsewhere(#[case] app: App, #[case] action: Option<Action>) {
        assert_eq!(action_for_key(&app, ch('2')), action);
    }

    #[rstest]
    #[case(ch('k'), Some(Action::Goals(GoalsAction::Move(Move::Up))))]
    #[case(k(KeyCode::Up), Some(Action::Goals(GoalsAction::Move(Move::Up))))]
    #[case(ch('j'), Some(Action::Goals(GoalsAction::Move(Move::Down))))]
    #[case(k(KeyCode::Down), Some(Action::Goals(GoalsAction::Move(Move::Down))))]
    #[case(ch('g'), Some(Action::PendingG))]
    #[case(
        KeyEvent::new(KeyCode::Char('G'), KeyModifiers::SHIFT),
        Some(Action::Goals(GoalsAction::Move(Move::Bottom)))
    )]
    #[case(ctrl('u'), Some(Action::Goals(GoalsAction::Move(Move::PageUp))))]
    #[case(ctrl('d'), Some(Action::Goals(GoalsAction::Move(Move::PageDown))))]
    #[case(ch('i'), Some(Action::Goals(GoalsAction::Investigate)))]
    #[case(ch('o'), Some(Action::Goals(GoalsAction::OpenUrl)))]
    #[case(ch('r'), Some(Action::Refresh))]
    #[case(ch('?'), Some(Action::ToggleHelp))]
    #[case(ch('q'), Some(Action::Quit))]
    #[case(ctrl('c'), Some(Action::Quit))]
    #[case::esc_on_the_list(k(KeyCode::Esc), None)]
    #[case::enter_with_nothing_selected(k(KeyCode::Enter), None)]
    #[case::a_signals_filter(ch('p'), None)]
    #[case::the_signals_search(ch('/'), None)]
    #[case::the_signals_diff_menu(ch('d'), None)]
    fn goals_keys(#[case] key: KeyEvent, #[case] expected: Option<Action>) {
        assert_eq!(action_for_key(&on_goals(), key), expected);
    }

    /// On the list with a goal selected, then in that goal once opened.
    #[test]
    fn enter_opens_the_selected_goal_and_esc_goes_back() {
        let goals = crate::test_support::every_kind_of_goal();
        let mut app = on_goals();
        let list = app.ui.goals.clone().after_refresh(&Ok(goals.clone()));
        app.ui.goals = list.clone();
        assert_eq!(
            action_for_key(&app, k(KeyCode::Enter)),
            Some(Action::Goals(GoalsAction::Open))
        );
        assert_eq!(action_for_key(&app, k(KeyCode::Esc)), None);
        app.ui.goals = list.open(&goals);
        assert_eq!(action_for_key(&app, k(KeyCode::Enter)), None);
        assert_eq!(
            action_for_key(&app, k(KeyCode::Esc)),
            Some(Action::Goals(GoalsAction::Back))
        );
    }

    #[test]
    fn a_second_g_on_goals_goes_to_the_top() {
        let mut app = on_goals();
        app.ui.pending_g = true;
        assert_eq!(
            action_for_key(&app, ch('g')),
            Some(Action::Goals(GoalsAction::Move(Move::Top)))
        );
    }

    #[rstest]
    #[case(k(KeyCode::Up), Some(Action::MoveUp))]
    #[case(ch('k'), Some(Action::MoveUp))]
    #[case(ch('h'), Some(Action::CollapseGroup))]
    #[case(k(KeyCode::Down), Some(Action::MoveDown))]
    #[case(ch('j'), Some(Action::MoveDown))]
    #[case(ch('l'), Some(Action::ExpandGroup))]
    #[case(ch('g'), Some(Action::PendingG))]
    #[case(ch('G'), Some(Action::MoveToBottom))]
    #[case(ctrl('u'), Some(Action::MovePageUp))]
    #[case(ctrl('d'), Some(Action::MovePageDown))]
    #[case(k(KeyCode::Enter), Some(Action::Enter))]
    #[case(ch('i'), Some(Action::Investigate))]
    #[case(ch('p'), Some(Action::FilterCategory(Category::Prs)))]
    #[case(ch('e'), Some(Action::FilterCategory(Category::Errors)))]
    #[case(ch('o'), Some(Action::OpenUrl))]
    #[case(ch('O'), Some(Action::FilterCategory(Category::Issues)))]
    #[case(ch('a'), Some(Action::ClearFilter))]
    #[case(ch('/'), Some(Action::StartQuery))]
    #[case(ch('x'), None)]
    fn unified_list_keys(#[case] key: KeyEvent, #[case] expected: Option<Action>) {
        assert_eq!(action_for_key(&App::default(), key), expected);
    }

    #[test]
    fn gg_fires_move_to_top_when_pending_g_is_armed() {
        let app = App {
            ui: UiState {
                pending_g: true,
                ..UiState::default()
            },
            ..App::default()
        };
        assert_eq!(action_for_key(&app, ch('g')), Some(Action::MoveToTop));
    }

    #[rstest]
    #[case(ctrl('c'), Some(Action::Quit))]
    #[case(k(KeyCode::Esc), Some(Action::CancelQuery))]
    #[case(k(KeyCode::Enter), Some(Action::CommitQuery))]
    #[case(k(KeyCode::Backspace), Some(Action::BackspaceQuery))]
    #[case(ch('j'), Some(Action::AppendQuery('j')))]
    #[case(ch('q'), Some(Action::AppendQuery('q')))]
    #[case(ch('?'), Some(Action::AppendQuery('?')))]
    fn query_mode_keys(#[case] key: KeyEvent, #[case] expected: Option<Action>) {
        assert_eq!(action_for_key(&querying_app(), key), expected);
    }

    fn merging_app() -> App {
        let parent = ListSnapshot {
            items: vec![],
            selected: 0,
            filter: Filter::default(),
            expanded_groups: std::collections::HashSet::new(),
            detail_mode: DetailMode::Hidden,
        };
        App {
            ui: UiState {
                screen: Screen::MergingPr {
                    parent,
                    pr: crate::test_support::pull_request(),
                },
                ..UiState::default()
            },
            ..App::default()
        }
    }

    #[rstest]
    #[case(ctrl('c'), Some(Action::Quit))]
    #[case(k(KeyCode::Esc), Some(Action::CancelMerge))]
    #[case(k(KeyCode::Enter), Some(Action::CommitMerge))]
    #[case(ch('j'), None)]
    #[case(ch('k'), None)]
    #[case(ch('m'), None)]
    #[case(ch('q'), None)]
    #[case(ch('r'), None)]
    fn merge_confirm_keys(#[case] key: KeyEvent, #[case] expected: Option<Action>) {
        assert_eq!(action_for_key(&merging_app(), key), expected);
    }

    fn picker_app(ownership: PrOwnership) -> App {
        let app = split_view_app_with_pr();
        App {
            ui: UiState {
                submenu: SubmenuState::ReviewPicker(PrReviewTarget {
                    repo: "owner/repo".to_string(),
                    number: 1,
                    head_branch: "feature".to_string(),
                    ownership,
                    author: "alice".to_string(),
                    review_request: None,
                }),
                ..app.ui
            },
            ..app
        }
    }

    #[rstest]
    #[case(PrOwnership::Mine, ch('c'), Action::CommitReview(PrReview::ReviewMine))]
    #[case(PrOwnership::Mine, ch('f'), Action::CommitReview(PrReview::FixMine))]
    #[case(
        PrOwnership::Mine,
        ch('m'),
        Action::CommitReview(PrReview::AnswerReviewers)
    )]
    #[case(PrOwnership::Peer, ch('c'), Action::CommitReview(PrReview::ReviewPeer))]
    // A peer's PR offers no review that edits their branch, so the keys that
    // would launch one on my own PR cancel instead.
    #[case(PrOwnership::Peer, ch('f'), Action::CancelReview)]
    #[case(PrOwnership::Peer, ch('m'), Action::CancelReview)]
    #[case(PrOwnership::Mine, k(KeyCode::Esc), Action::CancelReview)]
    #[case(PrOwnership::Peer, k(KeyCode::Esc), Action::CancelReview)]
    #[case(PrOwnership::Mine, ch('j'), Action::CancelReview)]
    #[case(PrOwnership::Mine, ch('v'), Action::CancelReview)]
    #[case(PrOwnership::Peer, ch('x'), Action::CancelReview)]
    fn review_picker_submenu_keys(
        #[case] ownership: PrOwnership,
        #[case] key: KeyEvent,
        #[case] expected: Action,
    ) {
        assert_eq!(action_for_key(&picker_app(ownership), key), Some(expected));
    }

    /// The status bar renders its options from `review_options`, so every key it
    /// advertises has to launch a review and every other key has to cancel.
    /// This is what stops the bar and the handler drifting apart.
    #[rstest]
    #[case(PrOwnership::Mine)]
    #[case(PrOwnership::Peer)]
    fn the_picker_accepts_exactly_the_keys_it_advertises(#[case] ownership: PrOwnership) {
        let advertised: Vec<char> = ownership.review_options().iter().map(|o| o.key).collect();

        for option in ownership.review_options() {
            assert_eq!(
                action_for_key(&picker_app(ownership), ch(option.key)),
                Some(Action::CommitReview(option.review)),
                "advertised key {} did not launch its review",
                option.key
            );
        }

        for candidate in 'a'..='z' {
            if advertised.contains(&candidate) {
                continue;
            }
            assert_eq!(
                action_for_key(&picker_app(ownership), ch(candidate)),
                Some(Action::CancelReview),
                "unadvertised key {candidate} was not a cancel"
            );
        }
    }

    #[rstest]
    #[case(PrOwnership::Mine)]
    #[case(PrOwnership::Peer)]
    fn ctrl_c_quits_during_review_picker_submenu(#[case] ownership: PrOwnership) {
        assert_eq!(
            action_for_key(&picker_app(ownership), ctrl('c')),
            Some(Action::Quit)
        );
    }

    // --- Split view context dispatch ---

    /// The split view with `item` selected and the detail pane showing.
    fn split_view_app(item: StatusItem) -> App {
        list_view_app(item, DetailMode::Visible { detail_scroll: 0 })
    }

    /// The list with `item` selected and the detail pane as `detail_mode` says.
    fn list_view_app(item: StatusItem, detail_mode: DetailMode) -> App {
        let items = vec![DisplayItem::single(item)];
        let expanded = std::collections::HashSet::new();
        let flat_rows = flatten(&items, &expanded);
        App {
            ui: UiState {
                screen: Screen::UnifiedList {
                    flat_rows,
                    items,
                    selected: 0,
                    filter: Filter::default(),
                    expanded_groups: expanded,
                    detail_mode,
                },
                ..UiState::default()
            },
            ..App::default()
        }
    }

    fn split_view_app_with_pr() -> App {
        split_view_app(StatusItem::Pr(crate::test_support::pull_request()))
    }

    fn issue() -> StatusItem {
        StatusItem::Issue(domain::Issue {
            number: 42,
            title: "Bug".to_string(),
            repo: domain::RepoSlug::new("owner", "repo"),
            url: "https://github.com/owner/repo/issues/42".to_string(),
            author: "agent".to_string(),
            age: chrono::Duration::zero(),
            urgency: domain::Urgency::Low,
            labels: vec![],
            body: None,
            relations: domain::goals::Relations::default(),
        })
    }

    fn split_view_app_with_issue() -> App {
        split_view_app(issue())
    }

    #[test]
    fn s_shows_a_pull_requests_session_with_the_detail_pane_closed() {
        let app = list_view_app(
            StatusItem::Pr(crate::test_support::pull_request()),
            DetailMode::Hidden,
        );
        assert_eq!(action_for_key(&app, ch('s')), Some(Action::ShowSession));
    }

    fn pending_pr_action_app_with_pr() -> App {
        let app = split_view_app_with_pr();
        App {
            ui: UiState {
                submenu: SubmenuState::PrActions,
                ..app.ui
            },
            ..app
        }
    }

    // --- List keys, detail pane closed ---

    /// The list with `item` selected and the detail pane closed.
    fn list_app(item: StatusItem) -> App {
        let items = vec![DisplayItem::single(item)];
        let expanded = std::collections::HashSet::new();
        let flat_rows = flatten(&items, &expanded);
        App {
            ui: UiState {
                screen: Screen::UnifiedList {
                    flat_rows,
                    items,
                    selected: 0,
                    filter: Filter::default(),
                    expanded_groups: expanded,
                    detail_mode: DetailMode::Hidden,
                },
                ..UiState::default()
            },
            ..App::default()
        }
    }

    /// The review picker needs only the selected pull request, so `v` opens it from the list too.
    /// The keys that act on a pull request beyond opening a picker stay with the detail pane.
    #[rstest]
    #[case::v_opens_the_review_picker(ch('v'), Some(Action::OpenReviewPicker))]
    #[case::m_waits_for_the_detail_pane(ch('m'), None)]
    #[case::d_waits_for_the_detail_pane(ch('d'), None)]
    fn list_keys_on_a_pr(#[case] key: KeyEvent, #[case] expected: Option<Action>) {
        let app = list_app(StatusItem::Pr(crate::test_support::pull_request()));
        assert_eq!(action_for_key(&app, key), expected);
    }

    #[test]
    fn v_on_an_issue_in_the_list_does_nothing() {
        assert_eq!(action_for_key(&list_app(issue()), ch('v')), None);
    }

    // --- Split view keys ---

    #[rstest]
    #[case::d_arms_the_pr_submenu(ch('d'), Some(Action::PrActionSubmenu))]
    #[case::v_opens_the_review_picker(ch('v'), Some(Action::OpenReviewPicker))]
    #[case::m_merges(ch('m'), Some(Action::MergePr))]
    #[case::s_shows_the_session(ch('s'), Some(Action::ShowSession))]
    // `a` approves only an issue, so on a PR it keeps its list meaning.
    #[case::a_clears_the_filter(ch('a'), Some(Action::ClearFilter))]
    fn split_view_keys_on_a_pr(#[case] key: KeyEvent, #[case] expected: Option<Action>) {
        assert_eq!(action_for_key(&split_view_app_with_pr(), key), expected);
    }

    #[rstest]
    // The PR submenu needs a PR, so `d` on an issue does nothing.
    #[case::d_does_nothing(ch('d'), None)]
    // Only a pull request has an agent session to show.
    #[case::s_does_nothing(ch('s'), None)]
    #[case::a_approves_for_the_agent(ch('a'), Some(Action::ApproveForAgent))]
    fn split_view_keys_on_an_issue(#[case] key: KeyEvent, #[case] expected: Option<Action>) {
        assert_eq!(action_for_key(&split_view_app_with_issue(), key), expected);
    }

    #[rstest]
    #[case::d_opens_the_diff(ch('d'), Action::OpenPrDiffInDelta)]
    #[case::l_opens_lazygit(ch('l'), Action::OpenInLazygit)]
    #[case::o_opens_octo(ch('o'), Action::OpenInOcto)]
    // Esc dismisses the submenu and keeps the split view.
    #[case::esc_cancels_only_the_submenu(k(KeyCode::Esc), Action::CancelPrSubmenu)]
    fn pr_submenu_keys(#[case] key: KeyEvent, #[case] expected: Action) {
        assert_eq!(
            action_for_key(&pending_pr_action_app_with_pr(), key),
            Some(expected)
        );
    }
}
