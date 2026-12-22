mod pr_detail_columns;
mod pr_reviewers;
mod theme;

pub(crate) mod detail;
pub(crate) mod issue;
pub(crate) mod log_kind;
pub(crate) mod pr;
pub(crate) mod shared;
pub(crate) mod status_bar;
pub(crate) mod unified;

pub(crate) use theme::{dim, list_highlight, stance_color, FOCUS_COLOR, LAVENDER, YELLOW};

use crate::render::shared::{KEYBINDS_LIST, KEYBINDS_MERGE_CONFIRM};
use crate::render::status_bar::StatusLeft;

use chrono::Utc;
use ratatui::{
    layout::{Constraint, Layout},
    style::Style,
    text::{Line, Span},
    widgets::{Block, Borders, Clear, Paragraph},
};

use crate::display::{flat_row_urgency, Filter, FlatRow};
use crate::state::{App, DetailMode, Screen};

pub(crate) fn render(frame: &mut ratatui::Frame, app: &mut App) {
    let [content_area, bar_area] =
        Layout::vertical([Constraint::Min(0), Constraint::Length(1)]).areas(frame.area());

    render_content(frame, app, content_area);
    render_status_bar(frame, app, bar_area);

    if app.ui.show_help {
        render_help_popup(frame, app);
    }
}

/// The list pane's height with the detail pane open: a row per list row and urgency divider, a
/// row for "Nothing matches." when the list says it, and two borders, capped at 20% of the
/// viewport. On a small viewport the cap can leave no body row at all.
#[allow(clippy::indexing_slicing)] // windows(2) guarantees exactly 2 elements
fn split_list_height(rows: &[FlatRow], filter: &Filter, viewport_height: u16) -> u16 {
    let cap = viewport_height * 20 / 100;
    let dividers = rows
        .windows(2)
        .filter(|w| flat_row_urgency(&w[0]) != flat_row_urgency(&w[1]))
        .count();
    let empty_line = usize::from(unified::says_nothing_matches(rows, filter));
    let needed = (rows.len() + dividers + empty_line + 2)
        .try_into()
        .unwrap_or(u16::MAX);
    needed.min(cap)
}

fn render_content(frame: &mut ratatui::Frame, app: &mut App, content_area: ratatui::layout::Rect) {
    match &mut app.ui.screen {
        Screen::UnifiedList {
            flat_rows,
            selected,
            filter,
            detail_mode,
            ..
        } => match detail_mode {
            DetailMode::Hidden => {
                unified::render_unified(
                    frame,
                    flat_rows,
                    *selected,
                    filter,
                    app.ui.query_input.as_deref(),
                    &app.data,
                    content_area,
                );
            }
            DetailMode::Visible { detail_scroll } => {
                let [list_area, detail_area] = Layout::vertical([
                    Constraint::Length(split_list_height(flat_rows, filter, content_area.height)),
                    Constraint::Min(0),
                ])
                .areas(content_area);

                unified::render_unified(
                    frame,
                    flat_rows,
                    *selected,
                    filter,
                    app.ui.query_input.as_deref(),
                    &app.data,
                    list_area,
                );

                frame.render_widget(Clear, detail_area);

                let selected_row = flat_rows.get(*selected);

                detail::render_split_detail_pane(
                    frame,
                    detail_area,
                    selected_row,
                    detail_scroll,
                    unified::filter_chrome_style(filter, app.ui.query_input.as_deref()),
                    &app.data.auto_review.dispositions,
                );
            }
        },
        Screen::MergingPr { pr, .. } => {
            pr::render_pr_detail(frame, pr, &mut 0, content_area, dim(), None);
        }
    }
}

fn render_status_bar(frame: &mut ratatui::Frame, app: &App, bar_area: ratatui::layout::Rect) {
    let right_status = status_bar::right_text(app, Utc::now());

    // The left side takes whatever space is left, so a narrow terminal truncates
    // it mid-word right up against this block. A blank column keeps the two from
    // reading as one word — `i investigate` cut to `i in` beside `dev` says
    // `indev`, and `O issues` cut to `O` beside a warning says `O!`. Any
    // right-hand text claims the column.
    let gap = usize::from(!right_status.is_empty());
    let right_width =
        u16::try_from(Span::raw(right_status.as_str()).width() + 1 + gap).unwrap_or(u16::MAX);

    let [bar_left, bar_right] =
        Layout::horizontal([Constraint::Min(0), Constraint::Length(right_width)]).areas(bar_area);

    render_status_bar_left(frame, app, bar_left);

    frame.render_widget(
        Paragraph::new(format!("{:gap$}{right_status} ", "")).style(dim()),
        bar_right,
    );
}

fn render_status_bar_left(frame: &mut ratatui::Frame, app: &App, bar_left: ratatui::layout::Rect) {
    let line = match status_bar::status_bar_left(app) {
        StatusLeft::Flash(text) => Line::from(Span::styled(format!(" {text}"), dim())),
        StatusLeft::Hints { prompt, hints } => {
            let lead = match prompt {
                Some(prompt) => vec![
                    Span::raw(" "),
                    Span::styled(prompt, Style::default().fg(YELLOW)),
                    Span::raw("  "),
                ],
                None => vec![Span::raw(" ")],
            };
            let spans = shared::hint_spans(&hints, status_bar_key_style(app));
            Line::from(lead.into_iter().chain(spans).collect::<Vec<_>>())
        }
    };
    frame.render_widget(Paragraph::new(line), bar_left);
}

/// The style the status bar draws its keys in: the list title's, so the keys
/// change colour with the border when a filter or a query is active. The merge
/// screen has no filter, so its keys take the unfiltered title's style.
fn status_bar_key_style(app: &App) -> Style {
    let filter = match &app.ui.screen {
        Screen::UnifiedList { filter, .. } => filter.clone(),
        Screen::MergingPr { .. } => crate::display::Filter::default(),
    };
    unified::title_style(&filter, app.ui.query_input.as_deref())
}

fn render_help_popup(frame: &mut ratatui::Frame, app: &App) {
    let keybinds = match &app.ui.screen {
        Screen::UnifiedList { .. } => KEYBINDS_LIST,
        Screen::MergingPr { .. } => KEYBINDS_MERGE_CONFIRM,
    };
    let text = crate::render::shared::format_keybinds(keybinds);
    let lines = u16::try_from(keybinds.len()).unwrap_or(u16::MAX);
    let width = u16::try_from(text.lines().map(|l| l.chars().count()).max().unwrap_or(0))
        .unwrap_or(u16::MAX);
    let popup = crate::render::shared::popup_area(frame.area(), lines, width);

    frame.render_widget(Clear, popup);
    frame.render_widget(
        Paragraph::new(text).block(Block::new().title(" Keybinds ").borders(Borders::ALL)),
        popup,
    );
}

#[cfg(test)]
mod tests {
    use super::{
        render,
        shared::{urgency_color, urgency_style},
        split_list_height,
        status_bar::{self, StatusLeft},
        unified, FOCUS_COLOR, YELLOW,
    };
    use crate::display::{flatten, Category, DisplayItem, Filter, FlatRow, GroupKey, ListSnapshot};
    use crate::state::{
        App, DataState, DetailMode, PrOwnership, PrReviewTarget, RefreshState, Screen,
        SubmenuState, UiState,
    };
    use chrono::Utc;
    use domain::daemon_health::{DaemonHealth, DaemonRecord, LastActivity, Schedule};
    use domain::daemon_pass::PassStatus;
    use domain::profile::Profile;
    use proptest::proptest;
    use ratatui::backend::TestBackend;
    use ratatui::style::{Color, Modifier};
    use ratatui::Terminal;
    use rstest::rstest;
    use std::collections::HashSet;
    use workflows::status::StatusItem;

    // ── urgency_color / urgency_style ────────────────────────────────────────

    #[rstest]
    #[case(domain::Urgency::Critical, Color::Red)]
    #[case(domain::Urgency::High, Color::Yellow)]
    #[case(domain::Urgency::Medium, Color::Cyan)]
    #[case(domain::Urgency::Low, Color::Blue)]
    fn urgency_color_maps_each_variant(#[case] urgency: domain::Urgency, #[case] expected: Color) {
        assert_eq!(urgency_color(urgency), expected);
    }

    #[rstest]
    #[case(domain::Urgency::Critical)]
    #[case(domain::Urgency::High)]
    #[case(domain::Urgency::Medium)]
    #[case(domain::Urgency::Low)]
    fn urgency_style_fg_matches_urgency_color(#[case] urgency: domain::Urgency) {
        assert_eq!(urgency_style(urgency).fg, Some(urgency_color(urgency)));
    }

    // ── TestBackend helpers ───────────────────────────────────────────────────

    /// Render `app` into a `width × height` buffer and return it.
    fn draw(app: &mut App, width: u16, height: u16) -> ratatui::buffer::Buffer {
        let backend = TestBackend::new(width, height);
        let mut terminal = Terminal::new(backend).unwrap();
        let _ = terminal.draw(|frame| render(frame, app)).unwrap();
        terminal.backend().buffer().clone()
    }

    /// Render `app1`, then `app2` into the same terminal and return the final buffer.
    /// The second draw sees whatever the first draw left in the buffer — this is
    /// what catches stale-character bugs that only appear after state transitions.
    fn draw_two(
        app1: &mut App,
        app2: &mut App,
        width: u16,
        height: u16,
    ) -> ratatui::buffer::Buffer {
        let backend = TestBackend::new(width, height);
        let mut terminal = Terminal::new(backend).unwrap();
        let _ = terminal.draw(|frame| render(frame, app1)).unwrap();
        let _ = terminal.draw(|frame| render(frame, app2)).unwrap();
        terminal.backend().buffer().clone()
    }

    /// Serialise the entire buffer as a multi-line string (one line per row).
    /// Empty cells become spaces so each line is exactly `buf.area.width` chars wide.
    fn screen_text(buf: &ratatui::buffer::Buffer) -> String {
        let w = buf.area.width as usize;
        let h = buf.area.height as usize;
        (0..h)
            .map(|y| {
                buf.content[y * w..(y + 1) * w]
                    .iter()
                    .map(|cell| {
                        if cell.symbol().is_empty() {
                            " "
                        } else {
                            cell.symbol()
                        }
                    })
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// The last (status bar) row of a buffer, as `screen_text` renders it.
    fn status_row(buf: &ratatui::buffer::Buffer) -> String {
        screen_text(buf)
            .lines()
            .last()
            .expect("a rendered screen has rows")
            .to_string()
    }

    fn ci_item() -> StatusItem {
        StatusItem::Ci(domain::CiFailure {
            repo: domain::RepoSlug::new("ooloth", "hub"),
            workflow_name: "CI".to_string(),
            job_name: Some("check".to_string()),
            step_name: Some("fmt".to_string()),
            error: None,
            age: chrono::Duration::zero(),
            urgency: domain::Urgency::High,
            url: "https://github.com/ooloth/hub/actions/runs/25608685802".to_string(),
        })
    }

    fn partial_app() -> App {
        App {
            data: DataState {
                // Use None for last_updated so the timestamp is deterministic ("unknown").
                refresh_state: RefreshState::Partial(vec!["source-a".to_string()]),
                last_updated: None,
                ..data_with_a_current_daemon()
            },
            ..app_with_a_current_daemon()
        }
    }

    fn idle_app() -> App {
        app_with_a_current_daemon() // RefreshState::Idle, last_updated: None → right status = ""
    }

    /// A daemon whose last pass started just now, so the status bar says nothing about it. The
    /// screens below are about other things, and a warning would crowd out what they show.
    fn current_daemon() -> DaemonRecord {
        DaemonRecord::Recorded(DaemonHealth {
            started_at: Utc::now(),
            schedule: Schedule::every(std::time::Duration::from_mins(15)),
            activity: LastActivity::Pass(PassStatus::Ok),
        })
    }

    fn data_with_a_current_daemon() -> DataState {
        DataState {
            daemon: current_daemon(),
            ..DataState::default()
        }
    }

    fn app_with_a_current_daemon() -> App {
        App {
            data: data_with_a_current_daemon(),
            ..App::default()
        }
    }

    // ── Two-frame status bar snapshot tests ──────────────────────────────────
    //
    // These catch stale-character bugs that only emerge after the right or left
    // status text changes length between frames — the bug pattern in the wild.

    #[test]
    fn status_bar_right_partial_then_idle() {
        // Frame 1: long right text ("! source-a failed (updated unknown)")
        // Frame 2: empty right text (Idle + no timestamp → "")
        // Catches stale characters if the longer text isn't fully overwritten.
        let buf = draw_two(&mut partial_app(), &mut idle_app(), 80, 5);
        insta::assert_snapshot!(status_row(&buf));
    }

    #[test]
    fn status_bar_right_idle_then_partial() {
        // Frame 1: empty right text → Frame 2: long right text.
        // Checks that the longer string doesn't overflow its allocated area.
        let buf = draw_two(&mut idle_app(), &mut partial_app(), 80, 5);
        insta::assert_snapshot!(status_row(&buf));
    }

    #[test]
    fn status_bar_left_group_then_single_item() {
        // Frame 1: group selected → hints ending in "l expand"
        // Frame 2: single CI item selected → longer left text ending in the i hint.
        // Catches stale characters if the longer left text isn't fully overwritten.
        let group = DisplayItem::group(GroupKey::new("errors".to_string()), vec![ci_item()]);
        let single = DisplayItem::single(ci_item());

        let mut app1 = unified_list_app(vec![group]);
        let mut app2 = unified_list_app(vec![single]);
        let buf = draw_two(&mut app1, &mut app2, 120, 5);
        insta::assert_snapshot!(status_row(&buf));
    }

    #[test]
    fn status_bar_left_single_item_then_empty() {
        // Frame 1: CI item selected → long left text with ↩ in it.
        // Frame 2: empty list → left shows the list hints; right is empty.
        // Isolates whether ↩ causes misalignment that persists into the next frame.
        let mut app1 = unified_list_app(vec![DisplayItem::single(ci_item())]);
        let mut app2 = unified_list_app(vec![]);
        let buf = draw_two(&mut app1, &mut app2, 120, 5);
        insta::assert_snapshot!(status_row(&buf));
    }

    // ── Single-frame baseline snapshots ──────────────────────────────────────
    //
    // Capture what the status bar looks like in key states so regressions are
    // visible as snapshot diffs.

    #[test]
    fn status_bar_single_frame_ci_selected() {
        // CI item selected: left shows the list hints and the i hint; right is empty.
        let mut app = unified_list_app(vec![DisplayItem::single(ci_item())]);
        let buf = draw(&mut app, 120, 5);
        insta::assert_snapshot!(status_row(&buf));
    }

    #[test]
    fn status_bar_single_frame_partial_state() {
        // Partial refresh: left shows the list hints (no items); right shows the warning.
        let mut app = partial_app();
        let buf = draw(&mut app, 80, 5);
        insta::assert_snapshot!(status_row(&buf));
    }

    #[test]
    fn status_bar_single_frame_in_progress() {
        let mut app = App {
            data: DataState {
                refresh_state: RefreshState::InProgress,
                ..data_with_a_current_daemon()
            },
            ..app_with_a_current_daemon()
        };
        let buf = draw(&mut app, 80, 5);
        insta::assert_snapshot!(status_row(&buf));
    }

    /// Alice's pull request #1 on `owner/repo`, asking for my review.
    fn review_request() -> domain::PullRequest {
        domain::PullRequest {
            number: 1,
            title: "Fix".to_string(),
            repo: domain::RepoSlug::new("owner", "repo"),
            url: "https://github.com/owner/repo/pull/1".to_string(),
            kind: domain::PrKind::ToReview,
            author: "alice".to_string(),
            head_branch: "feat/fix".to_string(),
            ..crate::test_support::pull_request()
        }
    }

    #[test]
    fn full_screen_unified_list_my_jira_issue_beside_others_collapsed_by_status() {
        // My issue is a row of its own; the rest of the project's Ready issues fold under one
        // header naming the status.
        let mut mine = crate::test_support::jira_issue("PROJ-12");
        mine.assignee = domain::JiraAssignee::Me;
        mine.summary = "Fix the login page".to_string();
        mine.status.name = "In Review".to_string();
        let mut first = crate::test_support::jira_issue("PROJ-3");
        first.summary = "Ranked first".to_string();
        let second = crate::test_support::jira_issue("PROJ-7");
        let mut app = unified_list_app(vec![
            DisplayItem::single(StatusItem::Jira(mine)),
            DisplayItem::group(
                GroupKey::new("jira · PROJ · Ready".to_string()),
                vec![StatusItem::Jira(first), StatusItem::Jira(second)],
            ),
        ]);
        let buf = draw(&mut app, 80, 15);
        insta::assert_snapshot!(screen_text(&buf));
    }

    fn pr() -> StatusItem {
        StatusItem::Pr(review_request())
    }

    /// The unified list showing `items`, with `selected` highlighted.
    fn list_screen(
        items: Vec<DisplayItem>,
        selected: usize,
        filter: Filter,
        expanded_groups: HashSet<GroupKey>,
        detail_mode: DetailMode,
    ) -> Screen {
        let flat_rows = flatten(&items, &expanded_groups);
        Screen::UnifiedList {
            flat_rows,
            items,
            selected,
            filter,
            expanded_groups,
            detail_mode,
        }
    }

    /// The unified list with no group expanded and the detail pane hidden.
    fn make_screen(items: Vec<DisplayItem>, selected: usize, filter: Filter) -> Screen {
        list_screen(items, selected, filter, HashSet::new(), DetailMode::Hidden)
    }

    /// An app showing `screen`, with a daemon that has nothing to warn about.
    fn app_on(screen: Screen) -> App {
        App {
            ui: UiState {
                screen,
                ..UiState::default()
            },
            ..app_with_a_current_daemon()
        }
    }

    fn unified_list_app(items: Vec<DisplayItem>) -> App {
        app_on(make_screen(items, 0, Filter::default()))
    }

    /// The list `goal_and_loose_issues` makes, with the goal, its task #400 and the folded `ooloth/hub`
    /// issues expanded, `selected` selected, and the detail pane as `detail_mode` says.
    fn goal_app(selected: usize, detail_mode: DetailMode) -> App {
        let items = crate::display::build_unified(
            crate::test_support::goal_and_loose_issues(),
            &Filter::default(),
            |_| None,
        );
        let expanded = HashSet::from([
            GroupKey::new("goal · ooloth/hub#327".to_string()),
            GroupKey::new("goal · ooloth/hub#400".to_string()),
            GroupKey::new("Issues · ooloth/hub".to_string()),
        ]);
        app_on(list_screen(
            items,
            selected,
            Filter::default(),
            expanded,
            detail_mode,
        ))
    }

    /// A goal shows as its epic's row with its count, its open sub-issues nested under it (#327's
    /// in the tracker's order, #400's in the order they arrived), the steps that can start marked
    /// ready, an issue ranked above Low on its own row naming its epic, and the Low issues in no
    /// goal folded under their repo.
    #[test]
    fn full_screen_unified_list_goal_with_nested_steps() {
        let mut app = goal_app(0, DetailMode::Hidden);
        let buf = draw(&mut app, 120, 20);
        insta::assert_snapshot!(screen_text(&buf));
    }

    /// The detail pane of a goal's row is its epic's, and says how many steps are left.
    #[test]
    fn full_screen_unified_list_goal_detail_says_steps_left() {
        let mut app = goal_app(5, DetailMode::Visible { detail_scroll: 0 });
        let buf = draw(&mut app, 120, 30);
        insta::assert_snapshot!(screen_text(&buf));
    }

    /// With the goal expanded and its task #400 collapsed and selected, the status bar offers `l`
    /// to open #400 and `h` to close the goal above it.
    #[test]
    fn a_collapsed_group_inside_another_offers_h_beside_l() {
        let items = crate::display::build_unified(
            crate::test_support::goal_and_loose_issues(),
            &Filter::default(),
            |_| None,
        );
        let expanded = HashSet::from([GroupKey::new("goal · ooloth/hub#327".to_string())]);
        let task = crate::display::flatten(&items, &expanded)
            .iter()
            .position(|row| {
                matches!(row, FlatRow::GroupHeader { key, .. } if *key == GroupKey::new("goal · ooloth/hub#400".to_string()))
            })
            .unwrap();
        let mut app = app_on(list_screen(
            items,
            task,
            Filter::default(),
            expanded,
            DetailMode::Hidden,
        ));
        let buf = draw(&mut app, 120, 20);
        let text = screen_text(&buf);
        let status = text.lines().last().unwrap();
        assert!(status.contains("l expand"), "{status}");
        assert!(status.contains("h collapse"), "{status}");
    }

    fn expanded_group_app(group_items: Vec<StatusItem>, selected: usize) -> App {
        let key = GroupKey::new("hub errors".to_string());
        let items = vec![DisplayItem::group(key.clone(), group_items)];
        app_on(list_screen(
            items,
            selected,
            Filter::default(),
            HashSet::from([key]),
            DetailMode::Hidden,
        ))
    }

    fn hint_keys(app: &App) -> Vec<String> {
        match status_bar::status_bar_left(app) {
            status_bar::StatusLeft::Hints { hints, .. } => {
                hints.into_iter().map(|h| h.key).collect()
            }
            status_bar::StatusLeft::Flash(_) => Vec::new(),
        }
    }

    /// The list offers `v` exactly where it opens the review picker: on a pull request's row.
    #[test]
    fn the_list_offers_the_review_key_on_a_pull_request_only() {
        let pr = unified_list_app(vec![DisplayItem::single(StatusItem::Pr(
            crate::test_support::pull_request(),
        ))]);
        let ci = unified_list_app(vec![DisplayItem::single(ci_item())]);
        let group = unified_list_app(vec![DisplayItem::group(
            GroupKey::new("errors".to_string()),
            vec![ci_item()],
        )]);

        assert!(
            hint_keys(&pr).contains(&"v".to_string()),
            "{:?}",
            hint_keys(&pr)
        );
        assert!(
            !hint_keys(&ci).contains(&"v".to_string()),
            "{:?}",
            hint_keys(&ci)
        );
        assert!(
            !hint_keys(&group).contains(&"v".to_string()),
            "{:?}",
            hint_keys(&group)
        );
    }

    #[test]
    fn status_bar_shows_flash_when_set() {
        let app = App {
            ui: UiState {
                flash: Some("something went wrong".to_string()),
                ..UiState::default()
            },
            ..app_with_a_current_daemon()
        };
        assert_eq!(
            status_bar::status_bar_left(&app),
            StatusLeft::Flash("something went wrong".to_string())
        );
    }

    #[test]
    fn an_expanded_groups_last_child_is_the_last_row_of_the_total() {
        // The header and its two children are three rows, so the last child is 3/3.
        let mut app = expanded_group_app(vec![ci_item(), ci_item()], 2);
        let buf = draw(&mut app, 80, 15);
        let top = screen_text(&buf).lines().next().unwrap().to_string();
        assert!(top.contains(" 3/3 "), "{top}");
    }

    // ── Key hint styling ──────────────────────────────────────────────────────

    /// The status-row cell where `needle` starts, offset by `offset` columns.
    /// Every character the status bar draws is one column wide, so a character
    /// index in the row text is its column.
    fn status_cell(
        buf: &ratatui::buffer::Buffer,
        needle: &str,
        offset: u16,
    ) -> ratatui::buffer::Cell {
        let row = status_row(buf);
        let byte = row
            .find(needle)
            .unwrap_or_else(|| panic!("{needle:?} not in status bar: {row:?}"));
        let column = u16::try_from(row[..byte].chars().count()).unwrap() + offset;
        buf[(column, buf.area.height - 1)].clone()
    }

    fn assert_title_styled(cell: &ratatui::buffer::Cell, fg: Color) {
        assert_eq!(cell.fg, fg, "key colour: {cell:?}");
        assert!(
            cell.modifier.contains(Modifier::BOLD),
            "key must be bold: {cell:?}"
        );
        assert!(
            !cell.modifier.contains(Modifier::DIM),
            "key must not be dim: {cell:?}"
        );
    }

    fn assert_dim_label(cell: &ratatui::buffer::Cell) {
        assert!(
            cell.modifier.contains(Modifier::DIM),
            "label must be dim: {cell:?}"
        );
        assert!(
            !cell.modifier.contains(Modifier::BOLD),
            "label must not be bold: {cell:?}"
        );
    }

    #[rstest]
    #[case::no_filter(Filter::default(), None, Color::Reset)]
    #[case::category_filter(
        Filter { category: Some(Category::Errors), query: None },
        None,
        FOCUS_COLOR
    )]
    #[case::typing_a_query(Filter::default(), Some("hub"), Color::Yellow)]
    fn list_hint_keys_take_the_list_titles_style(
        #[case] filter: Filter,
        #[case] query_input: Option<&str>,
        #[case] key_colour: Color,
    ) {
        let mut app = App {
            ui: UiState {
                screen: make_screen(vec![DisplayItem::single(ci_item())], 0, filter),
                query_input: query_input.map(str::to_string),
                ..UiState::default()
            },
            ..app_with_a_current_daemon()
        };
        let buf = draw(&mut app, 120, 5);

        assert_title_styled(&status_cell(&buf, "p prs", 0), key_colour);
        assert_dim_label(&status_cell(&buf, "p prs", 2));
        assert_dim_label(&status_cell(&buf, " · ", 1));
    }

    fn review_picker_app() -> App {
        App {
            ui: UiState {
                submenu: SubmenuState::ReviewPicker(PrReviewTarget {
                    repo: "owner/repo".to_string(),
                    number: 1,
                    head_branch: "feature".to_string(),
                    ownership: PrOwnership::Mine,
                    author: "alice".to_string(),
                    review_request: None,
                }),
                ..unified_list_app(vec![DisplayItem::single(pr())]).ui
            },
            ..unified_list_app(vec![DisplayItem::single(pr())])
        }
    }

    fn pr_actions_app() -> App {
        App {
            ui: UiState {
                submenu: SubmenuState::PrActions,
                ..unified_list_app(vec![DisplayItem::single(pr())]).ui
            },
            ..unified_list_app(vec![DisplayItem::single(pr())])
        }
    }

    #[rstest]
    #[case::pr_actions(pr_actions_app(), "d delta")]
    #[case::review_picker(review_picker_app(), "c code")]
    #[case::merge_confirm(merging_pr_app(stub_pr_with_body()), "↩ confirm")]
    fn submenu_hint_keys_are_bold_beside_a_yellow_prompt(#[case] mut app: App, #[case] hint: &str) {
        let buf = draw(&mut app, 120, 5);

        assert_title_styled(&status_cell(&buf, hint, 0), Color::Reset);
        assert_dim_label(&status_cell(&buf, hint, 2));
        assert_title_styled(&status_cell(&buf, "Esc", 0), Color::Reset);
        assert_eq!(
            buf[(1, buf.area.height - 1)].fg,
            YELLOW,
            "the prompt keeps its colour"
        );
    }

    #[test]
    fn a_flash_message_renders_dim_without_key_styling() {
        let mut app = App {
            ui: UiState {
                flash: Some("o something went wrong".to_string()),
                ..unified_list_app(vec![]).ui
            },
            ..unified_list_app(vec![])
        };
        let buf = draw(&mut app, 120, 5);
        assert_dim_label(&status_cell(&buf, "o something", 0));
    }

    #[rstest]
    #[case::default_profile(Profile::Default, "refreshing…")]
    #[case::dev_profile(Profile::Dev, "dev · refreshing…")]
    fn right_status_names_only_a_non_default_profile(
        #[case] profile: Profile,
        #[case] expected: &str,
    ) {
        let now = Utc::now();
        assert_eq!(
            status_bar::right_status_text(profile, &RefreshState::InProgress, None, now),
            expected
        );
    }

    #[rstest]
    #[case::default_profile(Profile::Default, "updated just now")]
    #[case::dev_profile(Profile::Dev, "dev · updated just now")]
    fn right_status_leads_with_the_profile(#[case] profile: Profile, #[case] expected: &str) {
        let now = Utc::now();
        let last_updated = now - chrono::Duration::seconds(30);
        assert_eq!(
            status_bar::right_status_text(profile, &RefreshState::Idle, Some(last_updated), now),
            expected
        );
    }

    /// A fresh profile sits in this state until its first refresh, which is
    /// exactly when knowing the profile matters. The default profile keeps
    /// rendering nothing, as it does with no profile feature at all.
    #[rstest]
    #[case::default_profile(Profile::Default, "")]
    #[case::dev_profile(Profile::Dev, "dev")]
    fn right_status_with_no_timestamp_still_names_a_non_default_profile(
        #[case] profile: Profile,
        #[case] expected: &str,
    ) {
        let now = Utc::now();
        assert_eq!(
            status_bar::right_status_text(profile, &RefreshState::Idle, None, now),
            expected
        );
    }

    #[rstest]
    #[case::failed(
        RefreshState::Failed("network error".to_string()),
        None,
        "refresh failed: network error"
    )]
    #[case::idle_updated_minutes_ago(
        RefreshState::Idle,
        Some(chrono::Duration::minutes(5)),
        "updated 5m ago"
    )]
    #[case::partial_no_timestamp(
        RefreshState::Partial(vec!["media".to_string()]),
        None,
        "! media failed (updated unknown)"
    )]
    #[case::partial_updated_within_a_minute(
        RefreshState::Partial(vec!["media".to_string()]),
        Some(chrono::Duration::seconds(10)),
        "! media failed (updated just now)"
    )]
    #[case::partial_multiple_sources(
        RefreshState::Partial(vec!["media".to_string(), "linear issues".to_string()]),
        Some(chrono::Duration::minutes(2)),
        "! media, linear issues failed (updated 2m ago)"
    )]
    fn right_status_describes_the_refresh_and_when_it_last_updated(
        #[case] state: RefreshState,
        #[case] updated_ago: Option<chrono::Duration>,
        #[case] expected: &str,
    ) {
        let now = Utc::now();
        assert_eq!(
            status_bar::right_status_text(
                Profile::Default,
                &state,
                updated_ago.map(|ago| now - ago),
                now
            ),
            expected
        );
    }

    /// The moment the daemon status tests read their records at.
    fn reading_at() -> chrono::DateTime<Utc> {
        chrono::DateTime::from_timestamp(1_760_000_000, 0).unwrap()
    }

    /// A record of a pass that started `started_minutes_ago` before `now`.
    fn daemon_record_at(
        now: chrono::DateTime<Utc>,
        started_minutes_ago: i64,
        schedule: Schedule,
        activity: LastActivity,
    ) -> DaemonRecord {
        DaemonRecord::Recorded(DaemonHealth {
            started_at: now - chrono::Duration::minutes(started_minutes_ago),
            schedule,
            activity,
        })
    }

    fn daemon_record(
        started_minutes_ago: i64,
        schedule: Schedule,
        activity: LastActivity,
    ) -> DaemonRecord {
        daemon_record_at(reading_at(), started_minutes_ago, schedule, activity)
    }

    fn every_fifteen_minutes() -> Schedule {
        Schedule::every(std::time::Duration::from_mins(15))
    }

    #[rstest]
    #[case::current(
        daemon_record(4, every_fifteen_minutes(), LastActivity::Pass(PassStatus::Ok)),
        None,
        None
    )]
    #[case::overdue_by_minutes(
        daemon_record(47, every_fifteen_minutes(), LastActivity::Pass(PassStatus::Ok)),
        None,
        Some("! no refresh in 47m, notifications paused")
    )]
    #[case::overdue_by_hours(
        daemon_record(185, every_fifteen_minutes(), LastActivity::Pass(PassStatus::Ok)),
        None,
        Some("! no refresh in 3h, notifications paused")
    )]
    #[case::waiting_for_credentials(
        daemon_record(1, every_fifteen_minutes(), LastActivity::WaitingForCredentials),
        None,
        Some("! refresh waiting for 1Password, notifications paused")
    )]
    #[case::none_recorded(
        DaemonRecord::NoneRecorded,
        None,
        Some("! no background refresh yet, notifications off")
    )]
    #[case::ran_once(
        daemon_record(4, Schedule::Once, LastActivity::Pass(PassStatus::Ok)),
        None,
        Some("! no background refresh scheduled, notifications off")
    )]
    #[case::other_version(
        DaemonRecord::OtherVersion,
        None,
        Some("! can't read refresh status (another hub version)")
    )]
    #[case::database_unreadable(
        daemon_record(4, every_fifteen_minutes(), LastActivity::Pass(PassStatus::Ok)),
        Some("disk I/O error"),
        Some("! can't read hub.db: disk I/O error")
    )]
    fn the_daemon_shows_only_when_refreshes_have_stopped(
        #[case] daemon: DaemonRecord,
        #[case] database_error: Option<&str>,
        #[case] expected: Option<&str>,
    ) {
        assert_eq!(
            status_bar::daemon_warning(&daemon, database_error, reading_at()).as_deref(),
            expected
        );
    }

    #[rstest]
    #[case::default_profile_current(Profile::Default, 4, "updated 4m ago")]
    #[case::dev_profile_current(Profile::Dev, 4, "dev · updated 4m ago")]
    #[case::default_profile_overdue(
        Profile::Default,
        47,
        "updated 4m ago · ! no refresh in 47m, notifications paused"
    )]
    #[case::dev_profile_overdue(
        Profile::Dev,
        47,
        "dev · updated 4m ago · ! no refresh in 47m, notifications paused"
    )]
    fn the_daemon_warning_follows_the_refresh_status(
        #[case] profile: Profile,
        #[case] daemon_started_minutes_ago: i64,
        #[case] expected: &str,
    ) {
        let now = reading_at();
        let app = App {
            profile,
            data: DataState {
                last_updated: Some(now - chrono::Duration::minutes(4)),
                daemon: daemon_record(
                    daemon_started_minutes_ago,
                    every_fifteen_minutes(),
                    LastActivity::Pass(PassStatus::Ok),
                ),
                ..data_with_a_current_daemon()
            },
            ..app_with_a_current_daemon()
        };

        assert_eq!(status_bar::right_text(&app, now), expected);
    }

    #[test]
    fn with_nothing_else_to_say_the_bar_shows_the_warning_alone() {
        assert_eq!(
            status_bar::right_text(&App::default(), reading_at()),
            "! no background refresh yet, notifications off"
        );
    }

    #[rstest]
    #[case::one(&["alcie"], "updated 4m ago · ! hub.toml: unknown author alcie")]
    #[case::two(
        &["alcie", "dependabott[bot]"],
        "updated 4m ago · ! hub.toml: unknown authors alcie +1 more"
    )]
    #[case::three(
        &["alcie", "bobb", "dependabott[bot]"],
        "updated 4m ago · ! hub.toml: unknown authors alcie +2 more"
    )]
    fn an_unknown_author_is_named_as_a_problem_in_hub_toml_after_the_refresh_status(
        #[case] unknown: &[&str],
        #[case] expected: &str,
    ) {
        let now = reading_at();
        let app = App {
            data: DataState {
                last_updated: Some(now - chrono::Duration::minutes(4)),
                unknown_authors: unknown
                    .iter()
                    .map(|raw| domain::AuthorLogin::parse(raw).unwrap())
                    .collect(),
                ..data_with_a_current_daemon()
            },
            ..app_with_a_current_daemon()
        };

        assert_eq!(status_bar::right_text(&app, now), expected);
    }

    /// A stopped daemon leaves every signal going stale, so its warning comes before a misspelled
    /// author's, and is the last to be cut off on a narrow terminal.
    #[test]
    fn the_daemon_warning_comes_before_an_unknown_author() {
        let now = reading_at();
        let app = App {
            data: DataState {
                last_updated: Some(now - chrono::Duration::minutes(4)),
                daemon: daemon_record(
                    47,
                    every_fifteen_minutes(),
                    LastActivity::Pass(PassStatus::Ok),
                ),
                unknown_authors: vec![domain::AuthorLogin::parse("alcie").unwrap()],
                ..data_with_a_current_daemon()
            },
            ..app_with_a_current_daemon()
        };

        assert_eq!(
            status_bar::right_text(&app, now),
            "updated 4m ago · ! no refresh in 47m, notifications paused · ! hub.toml: unknown author alcie"
        );
    }

    /// A misspelled teammate, as the status bar shows it beside the list.
    #[test]
    fn full_screen_unified_list_unknown_author() {
        let mut app = App {
            data: DataState {
                unknown_authors: vec![domain::AuthorLogin::parse("alcie").unwrap()],
                ..data_with_a_current_daemon()
            },
            ..unified_list_app(vec![DisplayItem::single(pr())])
        };
        let buf = draw(&mut app, 120, 15);
        insta::assert_snapshot!(screen_text(&buf));
    }

    /// Refreshes stopped long enough ago that the warning crowds the key hints, at the width the
    /// other snapshots use.
    #[test]
    fn full_screen_unified_list_refreshes_overdue() {
        // `render` reads the clock itself, so the record is placed against it.
        let mut app = App {
            data: DataState {
                daemon: daemon_record_at(
                    Utc::now(),
                    47,
                    every_fifteen_minutes(),
                    LastActivity::Pass(PassStatus::Ok),
                ),
                ..data_with_a_current_daemon()
            },
            ..unified_list_app(vec![DisplayItem::single(pr())])
        };
        let buf = draw(&mut app, 80, 15);
        insta::assert_snapshot!(screen_text(&buf));
    }

    // ── Full-screen unified list snapshots ───────────────────────────────────
    //
    // These capture the entire rendered buffer (not just the status bar row) so
    // that regressions in list layout, borders, urgency dividers, and item
    // rendering are visible as snapshot diffs.

    #[test]
    fn full_screen_unified_list_empty() {
        // U1: No items — the "All" border with no position, an empty body, and the list hints.
        let mut app = unified_list_app(vec![]);
        let buf = draw(&mut app, 80, 15);
        insta::assert_snapshot!(screen_text(&buf));
    }

    /// The only snapshot rendering a non-default profile. Every other one is
    /// built from `App::default()`, so they all render `Profile::Default`,
    /// which by design adds nothing to the bar — leaving this the sole snapshot
    /// guarding the profile's appearance.
    ///
    /// Wide enough that the keybinding hints do not truncate, so the bar reads
    /// as it is meant to and this snapshot only churns when the profile's
    /// appearance actually changes. The narrow case is pinned by
    /// `status_bar_keeps_a_gap_before_the_profile_when_hints_truncate`, which
    /// states the invariant instead of picturing it.
    ///
    /// The refresh state is idle with no timestamp, so the bar shows `dev`
    /// alone. `dev · updated Nm ago` cannot be snapshotted, because `render`
    /// reads `Utc::now()` itself; the parameterised tests above cover it.
    #[test]
    fn full_screen_unified_list_dev_profile() {
        let mut app = App {
            profile: Profile::Dev,
            ..unified_list_app(vec![DisplayItem::single(pr())])
        };
        let buf = draw(&mut app, 120, 15);
        insta::assert_snapshot!(screen_text(&buf));
    }

    /// A narrow terminal truncates the keybinding hints against the right-hand
    /// block. Without a blank column between them the two read as one word:
    /// `i investigate` cut to `i in` beside `dev` says `indev`.
    #[test]
    fn status_bar_keeps_a_gap_before_the_profile_when_hints_truncate() {
        let mut app = App {
            profile: Profile::Dev,
            ..unified_list_app(vec![DisplayItem::single(pr())])
        };
        let bar = status_row(&draw(&mut app, 80, 15));

        assert!(
            bar.contains(" dev"),
            "the profile must keep a blank column before it: {bar:?}"
        );
        assert!(
            !bar.contains("indev"),
            "the hints must not run into the profile: {bar:?}"
        );
    }

    /// The same gap holds before a warning on the default profile, where nothing else claims it.
    #[test]
    fn status_bar_keeps_a_gap_before_a_warning_when_hints_truncate() {
        let mut app = App {
            data: DataState::default(),
            ..unified_list_app(vec![DisplayItem::single(pr())])
        };
        let bar = status_row(&draw(&mut app, 80, 15));

        assert!(
            bar.contains(" ! no background refresh yet"),
            "the warning must keep a blank column before it: {bar:?}"
        );
    }

    #[test]
    fn full_screen_unified_list_mixed_urgency() {
        // U2: High-urgency CI item + Low-urgency PR → urgency divider between them.
        let mut app = unified_list_app(vec![
            DisplayItem::single(ci_item()),
            DisplayItem::single(pr()),
        ]);
        let buf = draw(&mut app, 80, 15);
        insta::assert_snapshot!(screen_text(&buf));
    }

    #[test]
    fn full_screen_unified_list_group_selected() {
        // U3: A collapsed group is selected — the status bar offers `l expand`.
        let mut app = unified_list_app(vec![DisplayItem::group(
            GroupKey::new("hub errors".to_string()),
            vec![ci_item()],
        )]);
        let buf = draw(&mut app, 80, 15);
        insta::assert_snapshot!(screen_text(&buf));
    }

    #[test]
    fn full_screen_unified_list_security_alerts_collapsed_under_their_repo() {
        // A repo's vulnerable packages fold into one row that names the repo, beside a CI row.
        use domain::{AlertSeverity, DependencyScope};
        let repo = domain::RepoSlug::new("owner", "repo");
        let glob = crate::test_support::security(
            &repo,
            vec![crate::test_support::dependabot_alert(
                "glob",
                199,
                AlertSeverity::Medium,
                DependencyScope::Development,
                Some("14.0.6"),
            )],
        );
        let mut app = unified_list_app(vec![
            DisplayItem::single(ci_item()),
            DisplayItem::group(
                GroupKey::new("dependabot · owner/repo".to_string()),
                vec![crate::test_support::cross_spawn_security(), glob],
            ),
        ]);
        let buf = draw(&mut app, 80, 15);
        insta::assert_snapshot!(screen_text(&buf));
    }

    #[test]
    fn full_screen_unified_list_category_filter() {
        // U4: Category filter active — focus-colour border + category label in the title.
        let mut app = app_on(make_screen(
            vec![DisplayItem::single(ci_item())],
            0,
            Filter {
                category: Some(Category::Errors),
                query: None,
            },
        ));
        let buf = draw(&mut app, 80, 15);
        insta::assert_snapshot!(screen_text(&buf));
    }

    #[test]
    fn full_screen_unified_list_query_input() {
        // U5: Search query being typed — yellow border + query text in the title.
        let mut app = App {
            ui: UiState {
                screen: make_screen(vec![DisplayItem::single(ci_item())], 0, Filter::default()),
                query_input: Some("hub".to_string()),
                ..UiState::default()
            },
            ..app_with_a_current_daemon()
        };
        let buf = draw(&mut app, 80, 15);
        insta::assert_snapshot!(screen_text(&buf));
    }

    #[test]
    fn full_screen_unified_list_narrow_terminal() {
        // U6: 40-column terminal — long item text is truncated to the width.
        let mut app = unified_list_app(vec![DisplayItem::single(ci_item())]);
        let buf = draw(&mut app, 40, 10);
        insta::assert_snapshot!(screen_text(&buf));
    }

    /// A pull request in ooloth/hub, opened three hours ago, whose merge nothing blocks.
    fn turn_pr(
        number: u64,
        kind: domain::PrKind,
        approvals: u32,
        title: &str,
    ) -> domain::PullRequest {
        domain::PullRequest {
            number,
            kind,
            title: title.to_string(),
            urgency: domain::Urgency::High,
            repo: domain::RepoSlug::new("ooloth", "hub"),
            age: chrono::Duration::hours(3),
            merge_readiness: domain::MergeReadiness::Ready,
            activity: crate::test_support::verdicts(approvals, 0),
            ..review_request()
        }
    }

    fn turn_rows() -> Vec<DisplayItem> {
        [
            turn_pr(
                344,
                domain::PrKind::ToReview,
                0,
                "Notify when a pull request is my turn, with a card for each one",
            ),
            turn_pr(
                370,
                domain::PrKind::Mine,
                0,
                "The status bar shows when signals were last updated, however",
            ),
            turn_pr(
                371,
                domain::PrKind::Mine,
                1,
                "Investigation worktrees are removed however their session ends",
            ),
            reviewed(turn_pr(
                372,
                domain::PrKind::Mine,
                1,
                "A reply in a review thread I took part in makes it my turn",
            )),
            domain::PullRequest {
                draft: true,
                ..turn_pr(
                    373,
                    domain::PrKind::Mine,
                    0,
                    "My pull request is my turn when someone leaves feedback",
                )
            },
            domain::PullRequest {
                ci_status: Some(domain::CiStatus::Failure),
                ..turn_pr(
                    374,
                    domain::PrKind::Mine,
                    0,
                    "Pull requests that are my turn are listed by age",
                )
            },
            domain::PullRequest {
                merge_readiness: domain::MergeReadiness::Blocked(domain::MergeBlocker::Conflict),
                ..turn_pr(
                    375,
                    domain::PrKind::Mine,
                    1,
                    "An investigation tells the agent why it waits on me",
                )
            },
        ]
        .into_iter()
        .map(|pr| DisplayItem::single(StatusItem::Pr(pr)))
        .collect()
    }

    /// `pr` with a thread whose newest comment is Ada's, waiting on me.
    fn reviewed(pr: domain::PullRequest) -> domain::PullRequest {
        use domain::pr_activity::{OpenThread, Participant};
        let thread = OpenThread::from_comments(&[(
            Participant::Person("ada".to_string()),
            chrono::DateTime::UNIX_EPOCH,
        )])
        .unwrap();
        domain::PullRequest {
            activity: domain::pr_activity::PrActivity {
                open_threads: vec![thread],
                ..pr.activity
            },
            ..pr
        }
    }

    #[rstest]
    #[case::narrow(80, "full_screen_unified_list_turn_reasons_80")]
    #[case::wide(200, "full_screen_unified_list_turn_reasons_200")]
    fn full_screen_unified_list_turn_reasons(#[case] width: u16, #[case] snapshot: &str) {
        let mut app = unified_list_app(turn_rows());
        let buf = draw(&mut app, width, 11);
        insta::assert_snapshot!(snapshot, screen_text(&buf));
    }

    /// The first three pull requests of `turn_rows` with agents reviewing, waiting on me and
    /// finished: each shows its agent's status where its turn reason was, and the rest keep theirs.
    #[test]
    fn full_screen_unified_list_agent_statuses() {
        let mut app = unified_list_app(turn_rows());
        let repo = domain::RepoSlug::new("ooloth", "hub");
        let on = |number| domain::pr_id::PrId {
            repo: repo.clone(),
            number,
        };
        app.data.agent_statuses = std::collections::HashMap::from([
            (on(344), domain::AgentStatus::Reviewing),
            (on(370), domain::AgentStatus::NeedsYou),
            (on(371), domain::AgentStatus::ReviewReady),
        ]);
        let buf = draw(&mut app, 200, 11);
        insta::assert_snapshot!(screen_text(&buf));
    }

    /// One row for each disposition, fed to rows of any kind so each one's row text shows: a
    /// queued one gives its place, a starting, open or failed session says so, one hub leaves for
    /// me says it is manual, and a closed session's row keeps its turn reason.
    #[test]
    fn full_screen_unified_list_review_dispositions() {
        let mut app = unified_list_app(turn_rows());
        let repo = domain::RepoSlug::new("ooloth", "hub");
        let on = |number| domain::pr_id::PrId {
            repo: repo.clone(),
            number,
        };
        app.data.auto_review.dispositions = std::collections::HashMap::from([
            (on(344), domain::Disposition::Queued { position: 2 }),
            (on(370), domain::Disposition::Starting),
            (
                on(371),
                domain::Disposition::Open {
                    status: domain::AgentStatus::Reviewing,
                    by: Some(domain::StartedBy::Auto),
                },
            ),
            (
                on(372),
                domain::Disposition::Failed {
                    by: domain::StartedBy::Auto,
                    reason: "no clone".to_string(),
                },
            ),
            (
                on(373),
                domain::Disposition::manual(domain::ManualReason::Draft),
            ),
            (
                on(374),
                domain::Disposition::Closed {
                    by: domain::StartedBy::Auto,
                },
            ),
        ]);
        let buf = draw(&mut app, 200, 11);
        insta::assert_snapshot!(screen_text(&buf));
    }

    /// The detail pane's `review` field says what hub does about a request in a repository with
    /// automatic reviews.
    #[test]
    fn split_view_pr_queued_for_an_automatic_review() {
        let mut app = split_view_app(vec![DisplayItem::single(pr())], 0, 0);
        app.data.auto_review.dispositions = std::collections::HashMap::from([(
            domain::pr_id::PrId::of(&review_request()),
            domain::Disposition::Queued { position: 2 },
        )]);
        let buf = draw(&mut app, 120, 30);
        insta::assert_snapshot!(screen_text(&buf));
    }

    /// A failed start's reason wraps in the detail pane's `review` field rather than being cut.
    #[test]
    fn split_view_pr_whose_automatic_review_failed() {
        let mut app = split_view_app(vec![DisplayItem::single(pr())], 0, 0);
        app.data.auto_review.dispositions = std::collections::HashMap::from([(
            domain::pr_id::PrId::of(&review_request()),
            domain::Disposition::Failed {
                by: domain::StartedBy::Auto,
                reason: "[investigation] launcher \"/Users/someone/.cache/scratch/launcher.sh\" in hub.toml can't run: it has no execute bit"
                    .to_string(),
            },
        )]);
        let buf = draw(&mut app, 120, 30);
        insta::assert_snapshot!(screen_text(&buf));
    }

    /// A pause shows beside the daemon's warning, and says why.
    #[test]
    fn status_bar_auto_review_paused_beside_the_daemon_warning() {
        let mut app = App::default();
        app.data.auto_review.mode = domain::AutoReviewMode::Paused(domain::PauseReason::Terminal(
            domain::TerminalProblem::no_terminal(),
        ));
        let buf = draw(&mut app, 160, 5);
        insta::assert_snapshot!(status_row(&buf));
    }

    /// A development TUI with a repository opted in says automatic reviews are off there, beside
    /// the daemon's warning and the profile.
    #[test]
    fn status_bar_auto_review_off_on_the_dev_profile_beside_the_daemon_warning() {
        let mut app = App {
            profile: Profile::Dev,
            ..App::default()
        };
        app.data.auto_review.mode = domain::AutoReviewMode::Off(domain::OffReason::DevProfile);
        let buf = draw(&mut app, 160, 5);
        insta::assert_snapshot!(status_row(&buf));
    }

    /// A failed update of the repository clones shows beside the daemon's warning, naming the
    /// project and why.
    #[test]
    fn status_bar_clone_updates_failed_beside_the_daemon_warning() {
        let mut app = App::default();
        app.data.clone_updates = crate::state::app::CloneUpdates::Failed {
            first: workflows::fetch::CloneUpdateFailure {
                project: "hub".to_string(),
                reason: "git fetch timed out after 60s".to_string(),
            },
            rest: vec![],
        };
        let buf = draw(&mut app, 200, 5);
        insta::assert_snapshot!(status_row(&buf));
    }

    /// Automatic reviews running add nothing to the status bar.
    #[rstest]
    #[case::on(domain::AutoReviewMode::On)]
    #[case::starting_up(domain::AutoReviewMode::StartingUp)]
    fn status_bar_says_nothing_while_automatic_reviews_run(#[case] mode: domain::AutoReviewMode) {
        let mut running = app_with_a_current_daemon();
        running.data.auto_review.mode = mode;
        let mut off = app_with_a_current_daemon();
        assert_eq!(
            status_row(&draw(&mut running, 120, 5)),
            status_row(&draw(&mut off, 120, 5))
        );
    }

    #[test]
    fn a_turn_reason_is_drawn_in_the_colour_of_the_pr_label() {
        let mut app = unified_list_app(turn_rows());
        let buf = draw(&mut app, 120, 8);
        // Row 3 is the third pull request, which is not selected, so no highlight restyles it.
        let row = 3;
        let text: String = (0..buf.area.width)
            .map(|x| buf[(x, row)].symbol().to_string())
            .collect();
        let column_of = |needle: &str| {
            let byte = text.find(needle).unwrap();
            u16::try_from(text[..byte].chars().count()).unwrap()
        };
        let label_at = column_of("PR");
        let reason_at = column_of("ready to merge");
        let dot_at = reason_at - 2;

        let label_colour = buf[(label_at, row)].fg;
        assert_eq!(buf[(dot_at, row)].symbol(), "·");
        assert_eq!(buf[(dot_at, row)].fg, label_colour);
        assert_eq!(buf[(reason_at, row)].fg, label_colour);
    }

    #[test]
    fn full_screen_unified_list_help_popup() {
        // U7: Help popup overlaid on the list.
        let mut app = App {
            ui: UiState {
                screen: make_screen(vec![DisplayItem::single(ci_item())], 0, Filter::default()),
                show_help: true,
                ..UiState::default()
            },
            ..app_with_a_current_daemon()
        };
        let buf = draw(&mut app, 80, 20);
        insta::assert_snapshot!(screen_text(&buf));
    }

    // ── More full-screen unified list snapshots ───────────────────────────────

    #[test]
    fn full_screen_unified_list_pr_selected() {
        // U8: PR item (Low urgency) selected as item 2/2.
        // Tests that: (a) the status bar offers `i investigate`, since every PR has a launch;
        // (b) the list border shows "2/2".
        let mut app = app_on(make_screen(
            vec![DisplayItem::single(ci_item()), DisplayItem::single(pr())],
            1,
            Filter::default(),
        ));
        let buf = draw(&mut app, 80, 15);
        insta::assert_snapshot!(screen_text(&buf));
    }

    #[test]
    fn full_screen_unified_list_scrolled() {
        // U9: 15 PR items, last item selected — list must scroll to show it.
        // Tests that the scroll offset logic renders only the visible window
        // and the selected item appears at the bottom of the viewport.
        let items: Vec<DisplayItem> = (0..15).map(|_| DisplayItem::single(pr())).collect();
        let mut app = app_on(make_screen(items, 14, Filter::default()));
        let buf = draw(&mut app, 80, 15);
        insta::assert_snapshot!(screen_text(&buf));
    }

    #[test]
    fn full_screen_unified_list_empty_filter_result() {
        // U10: Category filter active but no items match — focus-colour border with
        // filter title, "Nothing matches." in the body.  Different from U1 (no filter) and U4
        // (items match).
        let mut app = app_on(make_screen(
            vec![],
            0,
            Filter {
                category: Some(Category::Errors),
                query: None,
            },
        ));
        let buf = draw(&mut app, 80, 15);
        insta::assert_snapshot!(screen_text(&buf));
    }

    #[test]
    fn full_screen_unified_list_committed_query() {
        // U11: Query committed (filter.query set, query_input None) — focus-colour
        // border + query in title. Distinct from U5 (query_input set → yellow border).
        let mut app = app_on(make_screen(
            vec![DisplayItem::single(ci_item())],
            0,
            Filter {
                category: None,
                query: Some("hub".to_string()),
            },
        ));
        let buf = draw(&mut app, 80, 15);
        insta::assert_snapshot!(screen_text(&buf));
    }

    fn stub_pr_with_body() -> domain::PullRequest {
        domain::PullRequest {
            number: 102,
            title: "Add PrDetail screen".to_string(),
            url: "https://github.com/ooloth/hub/pull/102".to_string(),
            age: chrono::Duration::days(1),
            urgency: domain::Urgency::Medium,
            comment_count: 2,
            head_branch: "feat/pr-detail".to_string(),
            body: Some(
                "## Summary\n\nAdds a detail screen for PRs.\n\n\
                 ## Why\n\nReadability from terminal without leaving the TUI."
                    .to_string(),
            ),
            ..crate::test_support::pull_request()
        }
    }

    // ── Full-screen MergingPr snapshots ──────────────────────────────────────

    fn merging_pr_app(pr: domain::PullRequest) -> App {
        let snapshot = ListSnapshot {
            items: vec![],
            selected: 0,
            filter: Filter::default(),
            expanded_groups: HashSet::new(),
            detail_mode: crate::state::DetailMode::Hidden,
        };
        App {
            ui: UiState {
                screen: Screen::MergingPr {
                    parent: snapshot,
                    pr,
                },
                ..UiState::default()
            },
            ..app_with_a_current_daemon()
        }
    }

    #[test]
    fn full_screen_merging_pr() {
        // M1: Merge confirmation modal open over PR body.
        let mut app = merging_pr_app(stub_pr_with_body());
        let buf = draw(&mut app, 120, 30);
        insta::assert_snapshot!(screen_text(&buf));
    }

    #[test]
    fn status_bar_in_merging_pr() {
        // M2: Status bar shows "↩ confirm · Esc cancel".
        let mut app = merging_pr_app(stub_pr_with_body());
        let buf = draw(&mut app, 120, 5);
        insta::assert_snapshot!(status_row(&buf));
    }

    // ── Full-screen detail view snapshots ─────────────────────────────────────

    #[test]
    fn full_screen_expanded_group_first_child_selected() {
        // D1: Group expanded inline, first child selected.
        let mut app = expanded_group_app(vec![ci_item(), ci_item()], 1);
        let buf = draw(&mut app, 80, 15);
        insta::assert_snapshot!(screen_text(&buf));
    }

    #[test]
    fn full_screen_expanded_group_last_child_selected() {
        // D2: Group expanded inline, last child selected.
        let mut app = expanded_group_app(vec![ci_item(), ci_item()], 2);
        let buf = draw(&mut app, 80, 15);
        insta::assert_snapshot!(screen_text(&buf));
    }

    // ── Status bar gap snapshots ──────────────────────────────────────────────

    #[test]
    fn status_bar_single_frame_failed() {
        // S1: Failed refresh — right side shows "refresh failed: …".
        let mut app = App {
            data: DataState {
                refresh_state: RefreshState::Failed("connection refused".to_string()),
                ..data_with_a_current_daemon()
            },
            ..app_with_a_current_daemon()
        };
        let buf = draw(&mut app, 80, 5);
        insta::assert_snapshot!(status_row(&buf));
    }

    #[test]
    fn status_bar_single_frame_expanded_group_child_selected() {
        // S2: Group expanded inline, child selected — the status bar offers `h collapse`.
        let mut app = expanded_group_app(vec![ci_item(), ci_item()], 1);
        let buf = draw(&mut app, 120, 5);
        insta::assert_snapshot!(status_row(&buf));
    }

    #[test]
    fn wrap_text_treats_zero_width_as_one_column() {
        assert_eq!(unified::wrap_text("abc", 0), vec!["a", "b", "c"]);
    }

    #[test]
    fn wrap_text_hard_wraps_without_dropping_characters() {
        assert_eq!(unified::wrap_text("abcdef", 3), vec!["abc", "def"]);
    }

    #[test]
    fn wrap_text_prefers_word_boundaries() {
        assert_eq!(
            unified::wrap_text("alpha beta gamma", 10),
            vec!["alpha beta", "gamma"]
        );
    }

    // ── Split view snapshot tests ─────────────────────────────────────────────

    fn split_view_app(items: Vec<DisplayItem>, selected: usize, detail_scroll: u16) -> App {
        app_on(list_screen(
            items,
            selected,
            Filter::default(),
            HashSet::new(),
            DetailMode::Visible { detail_scroll },
        ))
    }

    fn issue_item() -> StatusItem {
        StatusItem::Issue(domain::Issue {
            number: 42,
            title: "Fix logging in production".to_string(),
            repo: domain::RepoSlug::new("ooloth", "hub"),
            url: "https://github.com/ooloth/hub/issues/42".to_string(),
            author: "agent".to_string(),
            age: chrono::Duration::zero(),
            urgency: domain::Urgency::Low,
            labels: vec!["status:needs-human-review".to_string()],
            body: Some("This is the issue body.\n\nIt has multiple paragraphs.".to_string()),
            relations: domain::goals::Relations::default(),
        })
    }

    // SV1: Split view with a PR selected, scroll 0.
    #[test]
    fn split_view_pr_selected() {
        let mut app = split_view_app(vec![DisplayItem::single(pr())], 0, 0);
        let buf = draw(&mut app, 120, 30);
        insta::assert_snapshot!(screen_text(&buf));
    }

    // SV1b: Split view on a PR whose body has a loose task list: one item holds a code block, so
    // blank lines surround it.
    #[test]
    fn split_view_pr_with_loose_task_list() {
        let pr = domain::PullRequest {
            body: Some(
                "# How to validate\n\n\
                 - [ ] Check out the branch\n\
                 - [ ] Run this and expect `same-code` on every line:\n\n  \
                 ```sh\n  ./compare.sh\n  ```\n\n\
                 - [x] Open the plan and expect `No changes`\n"
                    .to_string(),
            ),
            ..review_request()
        };
        let mut app = split_view_app(vec![DisplayItem::single(StatusItem::Pr(pr))], 0, 0);
        let buf = draw(&mut app, 120, 30);
        insta::assert_snapshot!(screen_text(&buf));
    }

    // SV2: Split view with an issue selected.
    #[test]
    fn split_view_issue_selected() {
        let mut app = split_view_app(vec![DisplayItem::single(issue_item())], 0, 0);
        let buf = draw(&mut app, 120, 30);
        insta::assert_snapshot!(screen_text(&buf));
    }

    /// A kind of error from a capped read, written as a traceback: the count is a lower bound,
    /// the pane says how far back hub read, and the newest occurrence reads as it was written.
    fn traceback_kind() -> domain::monitoring::error_kind::LogErrorKind {
        let at = |minutes_before_refresh: i64| {
            "2026-12-17T03:00:00Z"
                .parse::<chrono::DateTime<chrono::Utc>>()
                .unwrap()
                - chrono::Duration::minutes(minutes_before_refresh)
        };
        let run = |minutes: i64| {
            domain::monitoring::logs::occurrences::Occurrence {
            stream: domain::monitoring::logs::entries::StreamKey::new("k8s_container{pod_name=checks-1}stderr"),
            first_at: at(minutes),
            last_at: at(minutes),
            lines: [
                "Exception while exporting Span.",
                "Traceback (most recent call last):\n  File \"/app/export.py\", line 155, in _export\n    self._exporter.export(",
                "           ^^^^^^^^^^^^^^^^^^^^^^",
                "",
                "requests.exceptions.ConnectionError: Max retries exceeded",
            ]
            .iter()
            .map(|l| domain::UntrustedText::new(*l))
            .collect(),
            line_count: 5,
            record_message: None,
            exception_lines: domain::monitoring::logs::exception_lines::ExceptionLines::InRead,
            final_exception_line: Some(domain::UntrustedText::new(
                "requests.exceptions.ConnectionError: Max retries exceeded",
            )),
        }
        };
        let coverage = domain::monitoring::logs::entries::Coverage::Capped {
            oldest_read: at(180),
        };
        let tally =
            domain::monitoring::logs::tally::tally(vec![run(47), run(107), run(167)], coverage)
                .into_iter()
                .next()
                .unwrap();
        domain::monitoring::error_kind::LogErrorKind {
            age: chrono::Duration::minutes(47),
            tally,
            coverage,
            ..crate::test_support::gcp_error_kind()
        }
    }

    // SV2b: Split view with a kind of log error selected.
    #[test]
    fn split_view_log_error_kind_selected() {
        let mut app = split_view_app(
            vec![DisplayItem::single(StatusItem::LogError(traceback_kind()))],
            0,
            0,
        );
        let buf = draw(&mut app, 120, 30);
        insta::assert_snapshot!(screen_text(&buf));
    }

    // SV2c: Split view with a kind whose exception line hub could not fetch, so its example ends
    // without one.
    #[test]
    fn split_view_log_error_kind_missing_its_exception_lines() {
        let mut kind = traceback_kind();
        kind.tally.examples = kind.tally.examples.map(|example| {
            let mut lines = example.lines.clone();
            let _exception_line = lines.pop();
            domain::monitoring::logs::occurrences::Occurrence {
                line_count: lines.len(),
                lines,
                final_exception_line: None,
                exception_lines:
                    domain::monitoring::logs::exception_lines::ExceptionLines::Unavailable {
                        reason:
                            domain::monitoring::logs::exception_lines::MissingReason::ReadFailed,
                    },
                ..example
            }
        });
        let mut app = split_view_app(vec![DisplayItem::single(StatusItem::LogError(kind))], 0, 0);
        let buf = draw(&mut app, 120, 30);
        insta::assert_snapshot!(screen_text(&buf));
    }

    // SV3: Split view with a CI item selected (no detail view → placeholder).
    #[test]
    fn split_view_placeholder_for_ci_item() {
        let mut app = split_view_app(vec![DisplayItem::single(ci_item())], 0, 0);
        let buf = draw(&mut app, 120, 30);
        insta::assert_snapshot!(screen_text(&buf));
    }

    // SV3b: Split view on a category filter that matches nothing: the list pane keeps one body
    // row for "Nothing matches." above the detail placeholder.
    #[test]
    fn split_view_empty_filter_result() {
        let mut app = app_on(list_screen(
            vec![],
            0,
            Filter {
                category: Some(Category::Errors),
                query: None,
            },
            HashSet::new(),
            DetailMode::Visible { detail_scroll: 0 },
        ));
        let buf = draw(&mut app, 120, 30);
        insta::assert_snapshot!(screen_text(&buf));
    }

    // SV4: Split view with detail_scroll > 0.
    #[test]
    fn split_view_pr_scrolled() {
        let mut app = split_view_app(vec![DisplayItem::single(pr())], 0, 5);
        let buf = draw(&mut app, 120, 30);
        insta::assert_snapshot!(screen_text(&buf));
    }

    // SV5: Split view on a narrow terminal (80 cols).
    #[test]
    fn split_view_narrow_terminal() {
        let mut app = split_view_app(vec![DisplayItem::single(pr())], 0, 0);
        let buf = draw(&mut app, 80, 30);
        insta::assert_snapshot!(screen_text(&buf));
    }

    // SV6: Fullscreen list after Esc (regression — Hidden mode unchanged).
    #[test]
    fn fullscreen_list_after_esc_from_split_view() {
        let items = vec![DisplayItem::single(pr()), DisplayItem::single(ci_item())];
        let mut app = unified_list_app(items);
        let buf = draw(&mut app, 120, 20);
        insta::assert_snapshot!(screen_text(&buf));
    }

    // SL5: PrActions submenu shows in status bar.
    #[test]
    fn status_bar_pending_pr_action_shows_submenu() {
        let split = split_view_app(vec![DisplayItem::single(pr())], 0, 0);
        let mut app = App {
            ui: UiState {
                submenu: SubmenuState::PrActions,
                ..split.ui
            },
            ..split
        };
        let buf = draw(&mut app, 120, 5);
        insta::assert_snapshot!(status_row(&buf));
    }

    fn armed_review_picker(ownership: crate::state::PrOwnership) -> App {
        let split = split_view_app(vec![DisplayItem::single(pr())], 0, 0);
        App {
            ui: UiState {
                submenu: SubmenuState::ReviewPicker(crate::state::PrReviewTarget {
                    repo: "owner/repo".to_string(),
                    number: 1,
                    head_branch: "feature".to_string(),
                    ownership,
                    author: "alice".to_string(),
                    review_request: None,
                }),
                ..split.ui
            },
            ..split
        }
    }

    // SL6: review picker on my own PR offers read, fix and reviewer replies.
    #[test]
    fn status_bar_review_picker_on_my_pr_offers_every_review() {
        let mut app = armed_review_picker(crate::state::PrOwnership::Mine);
        let buf = draw(&mut app, 120, 5);
        insta::assert_snapshot!(status_row(&buf));
    }

    // SL7: review picker on a peer's PR offers only the read-only review.
    #[test]
    fn status_bar_review_picker_on_a_peer_pr_offers_only_code() {
        let mut app = armed_review_picker(crate::state::PrOwnership::Peer);
        let buf = draw(&mut app, 120, 5);
        insta::assert_snapshot!(status_row(&buf));
    }

    // ── split_list_height ────────────────────────────────────────────────────

    fn pr_with_urgency(urgency: domain::Urgency) -> StatusItem {
        StatusItem::Pr(domain::PullRequest {
            urgency,
            ..review_request()
        })
    }

    // Viewport height 150 → cap = 150 * 20 / 100 = 30.
    // Viewport height 50  → cap = 50  * 20 / 100 = 10.
    #[rstest]
    #[case(3, 150, 5)] // 3 items + 0 dividers + 2 borders = 5  < cap 30
    #[case(20, 50, 10)] // 20 items + 0 dividers + 2 borders = 22 > cap 10 → capped
    #[case(0, 150, 2)] // 0 items + 0 dividers + 2 borders = 2  < cap 30
    fn split_list_height_homogeneous_rows(
        #[case] item_count: usize,
        #[case] viewport_height: u16,
        #[case] expected: u16,
    ) {
        let rows: Vec<FlatRow> = (0..item_count)
            .map(|_| FlatRow::Single(pr().into()))
            .collect();
        assert_eq!(
            split_list_height(&rows, &Filter::default(), viewport_height),
            expected
        );
    }

    #[test]
    fn split_list_height_keeps_a_body_row_for_an_empty_filtered_list() {
        let filter = Filter {
            category: Some(Category::Errors),
            query: None,
        };
        // 0 items + 1 row for "Nothing matches." + 2 borders = 3; cap(150) = 30
        assert_eq!(split_list_height(&[], &filter, 150), 3);
    }

    #[test]
    fn split_list_height_counts_urgency_dividers() {
        let rows = vec![
            FlatRow::Single(pr_with_urgency(domain::Urgency::High).into()),
            FlatRow::Single(pr().into()),
        ];
        // 2 items + 1 divider (High → Low) + 2 borders = 5; cap(150) = 30
        assert_eq!(split_list_height(&rows, &Filter::default(), 150), 5);
    }

    #[test]
    fn split_list_height_counts_multiple_urgency_dividers() {
        let rows = vec![
            FlatRow::Single(pr_with_urgency(domain::Urgency::Critical).into()),
            FlatRow::Single(pr_with_urgency(domain::Urgency::High).into()),
            FlatRow::Single(pr().into()),
        ];
        // 3 items + 2 dividers (Critical→High, High→Low) + 2 borders = 7; cap(150) = 30
        assert_eq!(split_list_height(&rows, &Filter::default(), 150), 7);
    }

    proptest! {
        #[test]
        fn split_list_height_never_exceeds_20_percent_of_viewport(
            item_count in 0usize..=100,
            viewport_height in 0u16..=200,
        ) {
            let rows: Vec<FlatRow> = (0..item_count).map(|_| FlatRow::Single(pr().into())).collect();
            let result = split_list_height(&rows, &Filter::default(), viewport_height);
            assert!(result <= viewport_height * 20 / 100);
        }
    }

    // SV7: Split view with items spanning two urgency tiers (locks in divider-inclusive sizing).
    #[test]
    fn split_view_multi_urgency_tiers() {
        let items = vec![
            DisplayItem::single(pr_with_urgency(domain::Urgency::High)),
            DisplayItem::single(pr()),
            DisplayItem::single(pr()),
        ];
        let mut app = split_view_app(items, 0, 0);
        let buf = draw(&mut app, 120, 40);
        insta::assert_snapshot!(screen_text(&buf));
    }

    // SV8: Split view with list overflowing the 20% cap (many items, tall terminal).
    // 120×50 terminal: cap = 50 * 20 / 100 = 10 rows; 20 items + 2 borders = 22 > cap.
    #[test]
    fn split_view_list_capped_at_20_percent_of_viewport_height() {
        let items: Vec<DisplayItem> = (0..20).map(|_| DisplayItem::single(pr())).collect();
        let mut app = split_view_app(items, 0, 0);
        let buf = draw(&mut app, 120, 50);
        insta::assert_snapshot!(screen_text(&buf));
    }
}
