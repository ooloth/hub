//! The Goals screen: each goal `hub.toml` lists, and what has landed in it.

use domain::goals::{ActiveGoal, Epic, GoalListProblem, GoalsFound, IssueRef, TicketStatus};
use ratatui::{
    layout::Rect,
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, List, ListItem, Paragraph, Wrap},
};

use super::dim;
use super::unified::title_style;
use crate::display::{columns, truncate_to_width, Filter};

/// How to list goals, as the screen shows it.
const EXAMPLE: &str = "[goals]\nactive = [\"owner/repo#123\"]";

pub(crate) fn render_goals(frame: &mut ratatui::Frame, goals: Option<&GoalsFound>, area: Rect) {
    match goals {
        Some(Ok(goals)) if !goals.is_empty() => render_rows(frame, goals, area),
        Some(Ok(_)) => render_message(
            frame,
            &format!(
                "The last refresh found no goals in hub.toml. Add the epics you're working \
                 towards under [goals], then press r:\n\n{EXAMPLE}"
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
            format!("The last refresh couldn't read hub.toml: {reason}. Fix it, then press r.")
        }
        GoalListProblem::InvalidToml { line } => format!(
            "The last refresh found that hub.toml stops being valid TOML at line {line}. Hub \
             can't start with the file like that. Fix it, then press r."
        ),
        GoalListProblem::WrongShape => format!(
            "The last refresh found no list called active under [goals] in hub.toml. Write it \
             like this, then press r:\n\n{EXAMPLE}"
        ),
    }
}

/// One goal as the screen shows it.
enum Row {
    /// An epic that was read: its title, which issue it is, and how far it has got.
    Counted {
        title: String,
        issue: IssueRef,
        note: String,
    },
    /// What `hub.toml` says and why there are no counts, run together.
    Uncounted(String),
}

fn goal_row(goal: &ActiveGoal) -> Row {
    let uncounted = |why: &str| Row::Uncounted(format!("{} · {why}", goal.listed()));
    match goal {
        ActiveGoal::Read(epic) => Row::Counted {
            title: epic.title.clone(),
            issue: epic.issue.clone(),
            note: epic_note(epic),
        },
        ActiveGoal::NotFound(_) => {
            uncounted("GitHub finds no such issue, or hub's token can't see it")
        }
        ActiveGoal::ReadFailed { reason, .. } => uncounted(&format!("couldn't be read: {reason}")),
        ActiveGoal::JiraUnsupported(_) => uncounted("hub can't read Jira goals yet"),
        ActiveGoal::Unrecognized(_) => uncounted("isn't written as owner/repo#123"),
    }
}

/// How far an epic has got. What has landed comes beside what is open, never as a share of the
/// whole, because a goal gains tickets as it goes and a share would fall as work got done.
fn epic_note(epic: &Epic) -> String {
    let tickets = epic.tickets;
    let landed = format!("{} landed", tickets.landed);
    let ended = |word: &str| match tickets.open {
        0 => format!("{word} · {landed}"),
        open => format!("{word} · {landed} · {open} open"),
    };
    match epic.status {
        TicketStatus::Landed => ended("closed"),
        TicketStatus::ClosedWithoutLanding => ended("dropped"),
        TicketStatus::Open => {
            match (tickets.open, tickets.landed, tickets.closed_without_landing) {
                (0, 0, 0) => "no tickets yet".to_string(),
                (0, 0, dropped) => format!("{dropped} dropped · none open"),
                (open, _, _) => format!("{landed} · {open} open"),
            }
        }
    }
}

fn render_rows(frame: &mut ratatui::Frame, goals: &[ActiveGoal], area: Rect) {
    let block = bordered().title(title());
    let inner = block.inner(area);
    let (width, height) = (usize::from(inner.width), usize::from(inner.height));
    let rows = goals.iter().map(goal_row).collect();
    let items = fitted(row_items(rows, width), height);
    frame.render_widget(List::new(items).block(block), area);
}

/// `items` in `height` lines, the last saying how many more there are when they don't all fit.
fn fitted(items: Vec<ListItem<'static>>, height: usize) -> Vec<ListItem<'static>> {
    if items.len() <= height {
        return items;
    }
    let shown = height.saturating_sub(1);
    let more = format!(" {} more don't fit", items.len() - shown);
    items
        .into_iter()
        .take(shown)
        .chain([ListItem::new(Span::styled(more, dim()))])
        .collect()
}

/// How rows name their issue: the repository and the number, or less when that would leave the
/// titles less than about half the row.
fn issue_style(rows: &[Row], width: usize) -> fn(&IssueRef) -> String {
    let styles: [fn(&IssueRef) -> String; 2] = [
        |IssueRef::GitHub { repo, number }| format!("  {}#{number}", repo.repo_name()),
        |IssueRef::GitHub { number, .. }| format!("  #{number}"),
    ];
    let fits = |style: &fn(&IssueRef) -> String| {
        widest(rows, |issue, _| columns(&style(issue))) + widest(rows, |_, note| columns(note)) + 2
            <= width / 2
    };
    styles.into_iter().find(fits).unwrap_or(|_| String::new())
}

/// The widest `part` of any row with counts.
fn widest(rows: &[Row], part: impl Fn(&IssueRef, &str) -> usize) -> usize {
    rows.iter()
        .filter_map(|row| match row {
            Row::Counted { issue, note, .. } => Some(part(issue, note)),
            Row::Uncounted(_) => None,
        })
        .max()
        .unwrap_or(0)
}

/// `rows` in columns `width` wide. A title gives way before a count does.
fn row_items(rows: Vec<Row>, width: usize) -> Vec<ListItem<'static>> {
    let name = issue_style(&rows, width);
    let issues = widest(&rows, |issue, _| columns(&name(issue)));
    let notes = widest(&rows, |_, note| columns(note));
    rows.into_iter()
        .map(|row| match row {
            Row::Uncounted(text) => ListItem::new(Span::styled(
                truncate_to_width(&format!(" {text}"), width),
                dim(),
            )),
            Row::Counted { title, issue, note } => {
                let end = format!("{:<issues$}  {note:>notes$} ", name(&issue));
                let room = width.saturating_sub(columns(&end) + 1);
                let title = truncate_to_width(&title, room);
                let gap = " ".repeat(room.saturating_sub(columns(&title)));
                ListItem::new(Line::from(vec![
                    Span::raw(format!(" {title}{gap}")),
                    Span::styled(end, dim()),
                ]))
            }
        })
        .collect()
}

fn title() -> Span<'static> {
    Span::styled(" Goals ", title_style(&Filter::default(), None))
}

fn render_message(frame: &mut ratatui::Frame, text: &str, area: Rect) {
    frame.render_widget(
        Paragraph::new(text.to_string())
            .wrap(Wrap { trim: false })
            .block(bordered().title(title())),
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
    use domain::goals::TicketCounts;
    use ratatui::{backend::TestBackend, Terminal};
    use rstest::rstest;

    use super::*;
    use crate::state::{App, NumberedScreen};
    use crate::test_support::{counts, epic, every_kind_of_goal};

    /// The whole screen `width` wide, showing `goals`.
    fn screen(goals: Option<GoalsFound>, width: u16) -> String {
        let mut app = App::default();
        app.ui.shown = NumberedScreen::Goals;
        app.data.goals = goals;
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

    fn many_goals(count: u64) -> Vec<ActiveGoal> {
        (1..=count)
            .map(|n| ActiveGoal::Read(epic(n * 10, &format!("Goal {n}"), counts(0, 0, 0))))
            .collect()
    }

    /// The screen these draw on is 14 rows, 10 of them inside the border.
    #[rstest]
    #[case::all_fit(10, "Goal 10 ")]
    #[case::one_too_many(11, " 2 more don't fit")]
    fn a_list_too_long_for_the_screen_says_how_many_more(#[case] goals: u64, #[case] last: &str) {
        let screen = screen(Some(Ok(many_goals(goals))), 80);
        let row = screen.lines().nth(11).unwrap();
        assert!(row.contains(last), "{screen}");
    }

    #[rstest]
    #[case::no_tickets(TicketStatus::Open, counts(0, 0, 0), "no tickets yet")]
    #[case::some_of_each(TicketStatus::Open, counts(2, 1, 1), "1 landed · 2 open")]
    #[case::none_left(TicketStatus::Open, counts(0, 3, 1), "3 landed · 0 open")]
    #[case::every_ticket_dropped(TicketStatus::Open, counts(0, 0, 3), "3 dropped · none open")]
    #[case::closed(TicketStatus::Landed, counts(0, 3, 0), "closed · 3 landed")]
    #[case::closed_with_work_left(
        TicketStatus::Landed,
        counts(2, 3, 0),
        "closed · 3 landed · 2 open"
    )]
    #[case::closed_with_no_tickets(TicketStatus::Landed, counts(0, 0, 0), "closed · 0 landed")]
    #[case::dropped(
        TicketStatus::ClosedWithoutLanding,
        counts(0, 2, 1),
        "dropped · 2 landed"
    )]
    fn an_epic_says_how_far_it_has_got(
        #[case] status: TicketStatus,
        #[case] tickets: TicketCounts,
        #[case] note: &str,
    ) {
        let epic = Epic {
            status,
            ..epic(1, "a goal", tickets)
        };
        assert_eq!(epic_note(&epic), note);
    }

    /// A row of goals, one of them in a repository whose name is long.
    fn beside_a_long_name(title: &str) -> Vec<ActiveGoal> {
        let long = Epic {
            issue: "org/customer-portal-frontend#305".parse().unwrap(),
            ..epic(1, "Elsewhere", counts(1, 1, 0))
        };
        vec![
            ActiveGoal::Read(epic(557, title, counts(1, 1, 0))),
            ActiveGoal::Read(long),
        ]
    }

    #[rstest]
    #[case::room_for_both(120, "hub#557", "customer-portal-frontend#305")]
    #[case::room_for_the_number(80, "  #557", "  #305")]
    fn every_row_keeps_its_number_beside_a_long_repository_name(
        #[case] width: u16,
        #[case] first: &str,
        #[case] second: &str,
    ) {
        let screen = screen(Some(Ok(beside_a_long_name("Plain"))), width);
        let rows: Vec<&str> = screen.lines().skip(2).take(2).collect();
        assert!(rows[0].contains(first), "{screen}");
        assert!(rows[1].contains(second), "{screen}");
    }

    #[rstest]
    #[case::emoji("🚀🚀🚀🚀🚀🚀 Launch the site")]
    #[case::longer_than_the_row(
        "日本語の長い題名がここに入りますので切り取られるはずです日本語の長い題名"
    )]
    fn a_title_of_wide_characters_leaves_the_counts_whole(#[case] title: &str) {
        let screen = screen(
            Some(Ok(vec![ActiveGoal::Read(epic(1, title, counts(12, 0, 0)))])),
            60,
        );
        let row = screen.lines().nth(2).unwrap();
        assert!(row.ends_with("0 landed · 12 open │"), "{screen}");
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
