//! The Goals screen: each goal `hub.toml` lists, and what has landed in it.

use domain::goals::{ActiveGoal, Epic, GoalListProblem, IssueRef, IssueState, TicketStatus};
use ratatui::{
    layout::Rect,
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, List, ListItem, ListState, Paragraph, Wrap},
};

use super::unified::{list_position_title, position_title_fits, title_style};
use super::{dim, list_highlight};
use crate::display::{truncate_to_width, Filter};
use crate::state::goals_view::{GoalsFound, GoalsView};

/// How to list goals, as the screen shows it when there are none.
const EXAMPLE: &str = "[goals]\nactive = [\"owner/repo#123\"]";

pub(crate) fn render_goals(
    frame: &mut ratatui::Frame,
    goals: Option<&GoalsFound>,
    view: &GoalsView,
    area: Rect,
) {
    match goals {
        Some(Ok(goals)) if !goals.is_empty() => {
            render_rows(frame, goals, view.selected_row(goals), area);
        }
        Some(Ok(_)) => render_message(
            frame,
            &format!(
                "hub.toml lists no goals. Add the epics you're working towards under [goals], \
                 then press r:\n\n{EXAMPLE}"
            ),
            area,
        ),
        Some(Err(problem)) => render_message(frame, &problem_text(problem), area),
        None => render_message(
            frame,
            "Your goals haven't been read yet. They show when a refresh finishes.",
            area,
        ),
    }
}

/// What the screen says about a list hub can't read. It says what the last refresh found, so it
/// is still true when it is shown from the cache.
fn problem_text(problem: &GoalListProblem) -> String {
    match problem {
        GoalListProblem::FileUnreadable { reason } => {
            format!("The last refresh couldn't open hub.toml: {reason}. Fix it, then press r.")
        }
        GoalListProblem::InvalidToml { line } => format!(
            "The last refresh found that hub.toml isn't valid TOML at line {line}. Hub can't \
             start with the file like that. Fix it, then press r."
        ),
        GoalListProblem::WrongShape => format!(
            "The last refresh found no list called active under [goals] in hub.toml. Write it \
             like this, then press r:\n\n{EXAMPLE}"
        ),
    }
}

/// One row: what it is, which issue it is, and what the screen says about it.
struct Row {
    title: String,
    issue: Option<String>,
    note: String,
}

fn goal_row(goal: &ActiveGoal) -> Row {
    let without_tickets = |note: &str| Row {
        title: goal.listed().to_string(),
        issue: None,
        note: note.to_string(),
    };
    match goal {
        ActiveGoal::Read(epic) => Row {
            title: epic.title.clone(),
            issue: Some(short_ref(&epic.issue)),
            note: epic_note(epic),
        },
        ActiveGoal::NotFound(_) => {
            without_tickets("GitHub finds no such issue, or hub's token can't see it")
        }
        ActiveGoal::ReadFailed(_) => without_tickets("couldn't be read; press r to try again"),
        ActiveGoal::JiraUnsupported(_) => without_tickets("hub can't read Jira goals yet"),
        ActiveGoal::Unrecognized(_) => without_tickets("isn't written as owner/repo#123"),
    }
}

/// `issue` by its repository's name alone, such as `hub#557`.
fn short_ref(issue: &IssueRef) -> String {
    let full = issue.to_string();
    match full.split_once('/') {
        Some((_owner, short)) => short.to_string(),
        None => full,
    }
}

/// How far an epic has got. What has landed comes beside what is open, never as a share of the
/// whole, because a goal gains tickets as it goes and a share would fall as work got done.
fn epic_note(epic: &Epic) -> String {
    let landed = epic.count(TicketStatus::Landed);
    let open = epic.count(TicketStatus::Open);
    match (epic.state, open, epic.tickets.is_empty()) {
        (IssueState::Closed, 0, _) => format!("closed · {landed} landed"),
        (IssueState::Closed, open, _) => format!("closed · {landed} landed · {open} open"),
        (IssueState::Open, _, true) => "no tickets yet".to_string(),
        (IssueState::Open, open, false) => format!("{landed} landed · {open} open"),
    }
}

fn render_rows(
    frame: &mut ratatui::Frame,
    goals: &[ActiveGoal],
    selected: Option<usize>,
    area: Rect,
) {
    let rows: Vec<Row> = goals.iter().map(goal_row).collect();
    let style = title_style(&Filter::default(), None);
    let left = Line::from(Span::styled(" Goals ", style));
    let position = selected
        .and_then(|row| list_position_title(row, rows.len()))
        .map(|text| Line::from(Span::styled(text, style)).right_aligned())
        .filter(|position| position_title_fits(&left, position, area.width));
    let mut block = bordered().title(left);
    if let Some(position) = position {
        block = block.title(position);
    }
    let width = usize::from(block.inner(area).width);
    let list = List::new(row_items(rows, width))
        .block(block)
        .highlight_style(list_highlight());
    let mut state = ListState::default();
    state.select(selected);
    frame.render_stateful_widget(list, area, &mut state);
}

/// `rows` in columns `width` wide. A title gives way so an epic's count always shows. A row with
/// no issue of its own is what `hub.toml` says and what is wrong with it, run together.
fn row_items(rows: Vec<Row>, width: usize) -> Vec<ListItem<'static>> {
    let widest = |text: fn(&Row) -> usize| {
        rows.iter()
            .filter(|row| row.issue.is_some())
            .map(text)
            .max()
            .unwrap_or(0)
    };
    let issues = widest(|row| match &row.issue {
        Some(issue) => issue.chars().count(),
        None => 0,
    });
    let notes = widest(|row| row.note.chars().count());
    // The issue goes when it would leave the title less than half the row.
    let shows_issue = issues + notes + 4 <= width / 2;
    rows.into_iter()
        .map(|row| {
            let Some(issue) = row.issue else {
                let text = format!(" {} · {}", row.title, row.note);
                return ListItem::new(Span::styled(truncate_to_width(&text, width), dim()));
            };
            let issue = if shows_issue {
                format!("  {issue:<issues$}")
            } else {
                String::new()
            };
            let end = format!("{issue}  {:>notes$} ", row.note);
            let room = width.saturating_sub(end.chars().count() + 1);
            let title = truncate_to_width(&row.title, room);
            ListItem::new(Line::from(vec![
                Span::raw(format!(" {title:<room$}")),
                Span::styled(end, dim()),
            ]))
        })
        .collect()
}

fn render_message(frame: &mut ratatui::Frame, text: &str, area: Rect) {
    let title = Span::styled(" Goals ", title_style(&Filter::default(), None));
    frame.render_widget(
        Paragraph::new(text.to_string())
            .wrap(Wrap { trim: false })
            .block(bordered().title(title)),
        area,
    );
}

fn bordered() -> Block<'static> {
    Block::new()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(dim())
}

#[cfg(test)]
mod tests {
    use ratatui::{backend::TestBackend, Terminal};
    use rstest::rstest;

    use super::*;
    use crate::state::{App, NumberedScreen};
    use crate::test_support::{epic, every_kind_of_goal};

    /// The whole screen `width` wide, with `goals` as the last refresh shown found them.
    fn screen(goals: Option<GoalsFound>, width: u16) -> String {
        let mut app = App::default();
        app.ui.shown = NumberedScreen::Goals;
        if let Some(goals) = goals {
            app.ui.goals = app.ui.goals.clone().after_refresh(&goals);
            app.data.goals = Some(goals);
        }
        draw(&mut app, width)
    }

    fn draw(app: &mut App, width: u16) -> String {
        draw_sized(app, width, 14)
    }

    fn draw_sized(app: &mut App, width: u16, height: u16) -> String {
        app.data.daemon = crate::test_support::current_daemon();
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        let _ = terminal
            .draw(|frame| crate::render::render(frame, app))
            .unwrap();
        crate::test_support::screen_text(terminal.backend().buffer())
    }

    /// `goals` on an 80-column screen, and below it on a 40-column one.
    fn wide_and_narrow(goals: Option<&GoalsFound>) -> String {
        [80, 40]
            .map(|width| screen(goals.cloned(), width))
            .join("\n\n")
    }

    #[test]
    fn every_kind_of_goal_says_how_it_stands() {
        insta::assert_snapshot!(wide_and_narrow(Some(&Ok(every_kind_of_goal()))));
    }

    #[rstest]
    #[case::not_read_yet("goals_not_read_yet", None)]
    #[case::none_listed("goals_none_listed", Some(Ok(vec![])))]
    #[case::file_unreadable("goals_file_unreadable", Some(Err(GoalListProblem::FileUnreadable { reason: "Permission denied (os error 13)".to_string() })))]
    #[case::invalid_toml("goals_invalid_toml", Some(Err(GoalListProblem::InvalidToml { line: 5 })))]
    #[case::wrong_shape("goals_wrong_shape", Some(Err(GoalListProblem::WrongShape)))]
    fn a_screen_with_no_goals_says_why(#[case] snapshot: &str, #[case] goals: Option<GoalsFound>) {
        insta::assert_snapshot!(snapshot, wide_and_narrow(goals.as_ref()));
    }

    #[test]
    fn a_long_list_scrolls_to_the_selected_goal() {
        let goals = (1..=20)
            .map(|n| ActiveGoal::Read(epic(n * 10, &format!("Goal {n}"), &[])))
            .collect();
        let mut app = App::default();
        app.ui.shown = NumberedScreen::Goals;
        app.data.goals = Some(Ok(goals));
        app.ui.goals = GoalsView {
            selected: Some(domain::goals::ListedGoal::parse("ooloth/hub#200")),
        };
        insta::assert_snapshot!(draw(&mut app, 80));
    }

    #[test]
    fn the_help_on_goals_lists_its_own_keys() {
        let mut app = App::default();
        app.ui.shown = NumberedScreen::Goals;
        app.ui.show_help = true;
        app.data.goals = Some(Ok(every_kind_of_goal()));
        insta::assert_snapshot!(draw_sized(&mut app, 80, 20));
    }

    /// A filter colours Signals' own border and keys, and Goals has none.
    #[test]
    fn a_filter_on_signals_leaves_goals_as_it_was() {
        let colours = |app: &mut App| {
            let mut terminal = Terminal::new(TestBackend::new(80, 14)).unwrap();
            let _ = terminal
                .draw(|frame| crate::render::render(frame, app))
                .unwrap();
            terminal.backend().buffer().clone()
        };
        let on_goals = || {
            let mut app = App::default();
            app.ui.shown = NumberedScreen::Goals;
            app.data.goals = Some(Ok(every_kind_of_goal()));
            app.data.daemon = crate::test_support::current_daemon();
            app
        };
        let mut filtered = on_goals();
        if let crate::state::Screen::UnifiedList { filter, .. } = &mut filtered.ui.screen {
            filter.query = Some("hub".to_string());
        }
        assert_eq!(colours(&mut filtered), colours(&mut on_goals()));
    }
}
