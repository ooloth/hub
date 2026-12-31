//! What `i` and `o` do with the selected goal or ticket.

use domain::goals::{ActiveGoal, IssueRef, IssueState, Ticket, TicketStatus};

use super::view::{named, tickets_of, GoalsView};
use crate::state::Launch;

/// Why `goal` has no tickets to show, when its epic couldn't be had.
pub(crate) const fn why_unread(goal: &ActiveGoal) -> Option<&'static str> {
    match goal {
        ActiveGoal::Read(_) => None,
        ActiveGoal::NotFound(_) => Some("GitHub finds no such issue, or hub's token can't see it"),
        ActiveGoal::ReadFailed(_) => Some("couldn't be read; press r to try again"),
        ActiveGoal::JiraUnsupported(_) => Some("hub can't read Jira goals yet"),
        ActiveGoal::Unrecognized(_) => Some("isn't written as owner/repo#123"),
    }
}

/// What `i` does on the Goals screen.
#[derive(Debug, Eq, PartialEq)]
pub(crate) enum GoalsLaunch {
    /// It opens this session.
    Start(Launch),
    /// It opens nothing, for this reason.
    Refused(String),
}

/// What the selection is on.
enum Selected {
    Goal(ActiveGoal),
    Ticket(Ticket),
    /// No row is selected, for this reason.
    Nothing(String),
}

fn selected(view: &GoalsView, goals: &[ActiveGoal]) -> Selected {
    let row = view.selected_row(goals);
    match view {
        GoalsView::EveryGoal { .. } => match row.and_then(|row| goals.get(row)) {
            Some(goal) => Selected::Goal(goal.clone()),
            None => Selected::Nothing("No goal is selected".to_string()),
        },
        GoalsView::OneGoal { goal: listed, .. } => {
            let goal = goals.iter().find(named(listed));
            let ticket = row.and_then(|row| tickets_of(goal?).get(row));
            match (ticket, goal.and_then(why_unread)) {
                (Some(ticket), _) => Selected::Ticket(ticket.clone()),
                (None, Some(why)) => Selected::Nothing(format!("{listed}: {why}")),
                (None, None) => Selected::Nothing(format!("{listed} has no tickets to show")),
            }
        }
    }
}

/// What `i` does in `view`: the session that ranks a goal's steps on an open goal, the issue's own
/// session on a ticket still open, and a reason on anything else.
///
/// Whether hub can work in the issue's repository is decided when the session opens, by the check
/// Signals uses.
pub(crate) fn goals_launch(view: &GoalsView, goals: &[ActiveGoal]) -> GoalsLaunch {
    match selected(view, goals) {
        Selected::Goal(ActiveGoal::Read(epic)) => match epic.state {
            IssueState::Open => GoalsLaunch::Start(Launch::Goal {
                epic: epic.issue,
                author: epic.author,
            }),
            IssueState::Closed => {
                GoalsLaunch::Refused(format!("{} is closed, so it has no next step", epic.issue))
            }
        },
        Selected::Goal(goal) => GoalsLaunch::Refused(unread_notice(&goal)),
        Selected::Ticket(ticket) => match ticket.status {
            TicketStatus::Open { .. } => {
                let IssueRef::GitHub { repo, number } = ticket.issue;
                GoalsLaunch::Start(Launch::Issue {
                    repo: repo.to_string(),
                    number,
                    author: ticket.author,
                })
            }
            TicketStatus::Landed => GoalsLaunch::Refused(format!("{} has landed", ticket.issue)),
            TicketStatus::ClosedWithoutLanding => {
                GoalsLaunch::Refused(format!("{} was closed without landing", ticket.issue))
            }
        },
        Selected::Nothing(why) => GoalsLaunch::Refused(why),
    }
}

/// The page `o` opens in `view`, or why there is none.
///
/// # Errors
/// Returns what the status bar says when nothing selected has a page.
pub(crate) fn goals_url(view: &GoalsView, goals: &[ActiveGoal]) -> Result<String, String> {
    match selected(view, goals) {
        Selected::Goal(ActiveGoal::Read(epic)) => Ok(epic.url),
        Selected::Goal(goal) => Err(unread_notice(&goal)),
        Selected::Ticket(ticket) => Ok(ticket.url),
        Selected::Nothing(why) => Err(why),
    }
}

/// What the status bar says about a goal whose epic couldn't be had.
fn unread_notice(goal: &ActiveGoal) -> String {
    let entry = goal.listed();
    match why_unread(goal) {
        Some(why) => format!("{entry}: {why}"),
        None => entry.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use domain::goals::ListedGoal;
    use rstest::rstest;

    use super::*;
    use crate::test_support::hub_ref;

    fn opened(number: u64, ticket: Option<u64>) -> GoalsView {
        GoalsView::OneGoal {
            goal: ListedGoal::GitHub(hub_ref(number)),
            selected_ticket: ticket.map(hub_ref),
        }
    }

    /// `every_kind_of_goal`, with the row at `row` selected.
    fn list_on(row: usize) -> (GoalsView, Vec<ActiveGoal>) {
        let goals = crate::test_support::every_kind_of_goal();
        let view = GoalsView::EveryGoal {
            selected_goal: Some(goals[row].listed()),
        };
        (view, goals)
    }

    #[test]
    fn i_on_an_open_goal_starts_the_session_that_ranks_its_steps() {
        for row in [0, 2] {
            let (view, goals) = list_on(row);
            let ActiveGoal::Read(epic) = &goals[row] else {
                panic!("row {row} was read");
            };
            assert_eq!(
                goals_launch(&view, &goals),
                GoalsLaunch::Start(Launch::Goal {
                    epic: epic.issue.clone(),
                    author: "ooloth".to_string(),
                })
            );
        }
    }

    #[rstest]
    #[case::closed(1, "ooloth/hub#327 is closed, so it has no next step")]
    #[case::not_found(
        3,
        "ooloth/hub#9999: GitHub finds no such issue, or hub's token can't see it"
    )]
    #[case::read_failed(4, "ooloth/hub#525: couldn't be read; press r to try again")]
    #[case::jira(5, "PROJ-12: hub can't read Jira goals yet")]
    #[case::unrecognized(6, "hub 557: isn't written as owner/repo#123")]
    fn i_on_a_goal_with_nothing_to_rank_says_why(#[case] row: usize, #[case] why: &str) {
        let (view, goals) = list_on(row);
        assert_eq!(
            goals_launch(&view, &goals),
            GoalsLaunch::Refused(why.to_string())
        );
    }

    fn issue_session(number: u64) -> GoalsLaunch {
        GoalsLaunch::Start(Launch::Issue {
            repo: "ooloth/hub".to_string(),
            number,
            author: "ooloth".to_string(),
        })
    }

    /// The first goal's tickets are open, blocked, landed and closed without landing.
    #[rstest]
    #[case::open(558, issue_session(558))]
    #[case::blocked(559, issue_session(559))]
    #[case::landed(560, GoalsLaunch::Refused("ooloth/hub#560 has landed".to_string()))]
    #[case::dropped(561, GoalsLaunch::Refused("ooloth/hub#561 was closed without landing".to_string()))]
    fn i_on_a_ticket_starts_its_session_while_it_is_open(
        #[case] ticket: u64,
        #[case] launch: GoalsLaunch,
    ) {
        let (_, goals) = list_on(0);
        assert_eq!(goals_launch(&opened(557, Some(ticket)), &goals), launch);
    }

    #[test]
    fn i_with_no_row_to_act_on_says_why() {
        let (_, goals) = list_on(0);
        for (view, why) in [
            (GoalsView::default(), "No goal is selected"),
            (opened(600, None), "ooloth/hub#600 has no tickets to show"),
            (
                opened(525, Some(526)),
                "ooloth/hub#525: couldn't be read; press r to try again",
            ),
        ] {
            assert_eq!(
                goals_launch(&view, &goals),
                GoalsLaunch::Refused(why.to_string())
            );
            assert_eq!(goals_url(&view, &goals), Err(why.to_string()));
        }
    }

    #[test]
    fn o_opens_the_page_of_what_is_selected_open_or_closed() {
        let page = |number| Ok(format!("https://github.com/ooloth/hub/issues/{number}"));
        let (closed_goal, goals) = list_on(1);
        assert_eq!(goals_url(&closed_goal, &goals), page(327));
        assert_eq!(goals_url(&opened(557, Some(560)), &goals), page(560));
    }
}
