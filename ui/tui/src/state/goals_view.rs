//! Where the user is on the Goals screen, and what its keys do there.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use domain::goals::{
    ActiveGoal, GoalListProblem, IssueRef, IssueState, ListedGoal, Ticket, TicketStatus,
};

use super::Launch;

/// The goals a refresh found, or why the list of them can't be read.
pub(crate) type Goals = Result<Vec<ActiveGoal>, GoalListProblem>;

/// What is selected on the Goals screen.
///
/// It names the goal or ticket itself, not its row, so a refresh that moves rows can't leave a key
/// acting on another one. Nothing is selected only while there are no rows.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum GoalsView {
    /// The list of goals.
    EveryGoal { selected_goal: Option<ListedGoal> },
    /// One goal, opened to show its tickets.
    OneGoal {
        goal: ListedGoal,
        selected_ticket: Option<IssueRef>,
    },
}

impl Default for GoalsView {
    fn default() -> Self {
        Self::EveryGoal {
            selected_goal: None,
        }
    }
}

/// Where a key moves the selection.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Move {
    Up,
    Down,
    Top,
    Bottom,
    PageUp,
    PageDown,
}

impl Move {
    /// The row this leads to from row `from`, in a list whose last row is `last`.
    fn row(self, from: usize, last: usize) -> usize {
        const PAGE: usize = 10;
        match self {
            Self::Up => from.saturating_sub(1),
            Self::Down => (from + 1).min(last),
            Self::Top => 0,
            Self::Bottom => last,
            Self::PageUp => from.saturating_sub(PAGE),
            Self::PageDown => (from + PAGE).min(last),
        }
    }
}

/// What a key asks of the Goals screen.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum GoalsAction {
    Move(Move),
    /// Open the selected goal.
    Open,
    /// Go back from an opened goal to the list.
    Back,
    /// Start a session on the selected goal or ticket.
    Investigate,
    /// Open the selected goal's or ticket's page.
    OpenUrl,
}

/// One row of the keys that act on goals.
#[derive(Debug)]
pub(crate) struct GoalsKey {
    pressed: &'static [Pressed],
    works: Works,
    /// What the status bar offers it for, if it does.
    pub(crate) hint: Option<&'static str>,
    pub(crate) action: GoalsAction,
    /// The keys as the help writes them.
    pub(crate) keys: &'static str,
    /// What they do, as the help says it.
    pub(crate) help: &'static str,
}

/// Where on the Goals screen a key does something.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Works {
    Everywhere,
    InTheList,
    InAnOpenedGoal,
}

impl GoalsKey {
    /// Whether it does something in `view`.
    pub(crate) const fn works_in(&self, view: &GoalsView) -> bool {
        match (self.works, view) {
            (Works::Everywhere, _)
            | (
                Works::InTheList,
                GoalsView::EveryGoal {
                    selected_goal: Some(_),
                },
            )
            | (Works::InAnOpenedGoal, GoalsView::OneGoal { .. }) => true,
            (Works::InTheList, _) | (Works::InAnOpenedGoal, GoalsView::EveryGoal { .. }) => false,
        }
    }
}

/// A key press the Goals screen knows.
#[derive(Clone, Copy, Debug)]
enum Pressed {
    Key(KeyCode),
    Ctrl(char),
    /// The key twice.
    Twice(char),
}

/// Every key that acts on goals. The handler, the status bar and the help all read it.
pub(crate) const GOALS_KEYS: &[GoalsKey] = &[
    GoalsKey {
        pressed: &[Pressed::Key(KeyCode::Up), Pressed::Key(KeyCode::Char('k'))],
        works: Works::Everywhere,
        hint: None,
        action: GoalsAction::Move(Move::Up),
        keys: "k / ↑",
        help: "up",
    },
    GoalsKey {
        pressed: &[
            Pressed::Key(KeyCode::Down),
            Pressed::Key(KeyCode::Char('j')),
        ],
        works: Works::Everywhere,
        hint: None,
        action: GoalsAction::Move(Move::Down),
        keys: "j / ↓",
        help: "down",
    },
    GoalsKey {
        pressed: &[Pressed::Twice('g')],
        works: Works::Everywhere,
        hint: None,
        action: GoalsAction::Move(Move::Top),
        keys: "gg",
        help: "go to top",
    },
    GoalsKey {
        pressed: &[Pressed::Key(KeyCode::Char('G'))],
        works: Works::Everywhere,
        hint: None,
        action: GoalsAction::Move(Move::Bottom),
        keys: "G",
        help: "go to bottom",
    },
    GoalsKey {
        pressed: &[Pressed::Ctrl('u')],
        works: Works::Everywhere,
        hint: None,
        action: GoalsAction::Move(Move::PageUp),
        keys: "Ctrl-u",
        help: "page up",
    },
    GoalsKey {
        pressed: &[Pressed::Ctrl('d')],
        works: Works::Everywhere,
        hint: None,
        action: GoalsAction::Move(Move::PageDown),
        keys: "Ctrl-d",
        help: "page down",
    },
    GoalsKey {
        pressed: &[Pressed::Key(KeyCode::Enter)],
        works: Works::InTheList,
        hint: Some("tickets"),
        action: GoalsAction::Open,
        keys: "↩",
        help: "open a goal to see its tickets",
    },
    GoalsKey {
        pressed: &[Pressed::Key(KeyCode::Esc)],
        works: Works::InAnOpenedGoal,
        hint: Some("back"),
        action: GoalsAction::Back,
        keys: "Esc",
        help: "back to the list of goals",
    },
    GoalsKey {
        pressed: &[Pressed::Key(KeyCode::Char('i'))],
        works: Works::Everywhere,
        // What it starts depends on the row, so the status bar asks `goals_launch`.
        hint: None,
        action: GoalsAction::Investigate,
        keys: "i",
        help: "recommend a goal's next step; investigate a ticket",
    },
    GoalsKey {
        pressed: &[Pressed::Key(KeyCode::Char('o'))],
        works: Works::Everywhere,
        hint: None,
        action: GoalsAction::OpenUrl,
        keys: "o",
        help: "open in browser",
    },
];

/// What a key press means on the Goals screen.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum GoalsKeyPress {
    Action(GoalsAction),
    /// The first press of a key that acts when pressed twice.
    FirstOfTwo,
    Unknown,
}

/// What `key` means in `view`, given whether the key before it was a first `g`.
pub(crate) fn goals_key(key: KeyEvent, view: &GoalsView, after_g: bool) -> GoalsKeyPress {
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    for row in GOALS_KEYS.iter().filter(|row| row.works_in(view)) {
        for pressed in row.pressed {
            match *pressed {
                Pressed::Key(code) if code == key.code && !ctrl => {
                    return GoalsKeyPress::Action(row.action)
                }
                Pressed::Ctrl(c) if key.code == KeyCode::Char(c) && ctrl => {
                    return GoalsKeyPress::Action(row.action)
                }
                Pressed::Twice(c) if key.code == KeyCode::Char(c) && !ctrl => {
                    return if after_g {
                        GoalsKeyPress::Action(row.action)
                    } else {
                        GoalsKeyPress::FirstOfTwo
                    }
                }
                Pressed::Key(_) | Pressed::Ctrl(_) | Pressed::Twice(_) => {}
            }
        }
    }
    GoalsKeyPress::Unknown
}

/// The tickets `goal` has to show.
pub(crate) fn tickets_of(goal: &ActiveGoal) -> &[Ticket] {
    match goal {
        ActiveGoal::Read(epic) => &epic.tickets,
        ActiveGoal::NotFound(_)
        | ActiveGoal::ReadFailed(_)
        | ActiveGoal::JiraUnsupported(_)
        | ActiveGoal::Unrecognized(_) => &[],
    }
}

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

/// Whether a goal is the one `listed` names.
pub(crate) fn named(listed: &ListedGoal) -> impl Fn(&&ActiveGoal) -> bool {
    let listed = listed.clone();
    move |goal| goal.listed() == listed
}

impl GoalsView {
    /// The selected row among `goals`, or among the opened goal's tickets, if there is one.
    pub(crate) fn selected_row(&self, goals: &[ActiveGoal]) -> Option<usize> {
        match self {
            Self::EveryGoal { selected_goal } => {
                let selected = selected_goal.as_ref()?;
                goals.iter().position(|goal| goal.listed() == *selected)
            }
            Self::OneGoal {
                goal,
                selected_ticket,
            } => {
                let selected = selected_ticket.as_ref()?;
                tickets_of(goals.iter().find(named(goal))?)
                    .iter()
                    .position(|ticket| ticket.issue == *selected)
            }
        }
    }

    /// The list of `goals` with the first selected.
    fn list(goals: &[ActiveGoal]) -> Self {
        Self::EveryGoal {
            selected_goal: goals.first().map(ActiveGoal::listed),
        }
    }

    /// `goal` opened with its first ticket selected.
    fn opened(goal: &ActiveGoal) -> Self {
        Self::OneGoal {
            goal: goal.listed(),
            selected_ticket: tickets_of(goal).first().map(|ticket| ticket.issue.clone()),
        }
    }

    /// This view once `goals` is what the screen shows. The selection stays on its goal or ticket,
    /// and goes to the first when that one is gone. An opened goal that has left the list closes.
    /// A list or a goal that can't be read moves nothing, so the selection is still there when its
    /// rows come back.
    pub(crate) fn after_refresh(self, goals: &Goals) -> Self {
        let Ok(goals) = goals else {
            return self;
        };
        let selected = self.selected_row(goals);
        match &self {
            Self::EveryGoal { .. } => match selected {
                Some(_) => self,
                None => Self::list(goals),
            },
            Self::OneGoal { goal, .. } => match (goals.iter().find(named(goal)), selected) {
                (None, _) => Self::list(goals),
                (Some(ActiveGoal::ReadFailed(_)), _) | (Some(_), Some(_)) => self,
                (Some(goal), None) => Self::opened(goal),
            },
        }
    }

    /// This view after `to`, among `goals`.
    pub(crate) fn moved(self, to: Move, goals: &[ActiveGoal]) -> Self {
        let Some(from) = self.selected_row(goals) else {
            return self;
        };
        match self {
            Self::EveryGoal { .. } => Self::EveryGoal {
                selected_goal: goals
                    .get(to.row(from, goals.len() - 1))
                    .map(ActiveGoal::listed),
            },
            Self::OneGoal { goal, .. } => {
                let tickets = match goals.iter().find(named(&goal)) {
                    Some(goal) => tickets_of(goal),
                    None => &[],
                };
                let ticket = tickets.get(to.row(from, tickets.len().saturating_sub(1)));
                Self::OneGoal {
                    selected_ticket: ticket.map(|ticket| ticket.issue.clone()),
                    goal,
                }
            }
        }
    }

    /// The selected goal among `goals`, opened. Anything else stays as it is.
    pub(crate) fn open(self, goals: &[ActiveGoal]) -> Self {
        let selected = match &self {
            Self::EveryGoal {
                selected_goal: Some(goal),
            } => goals.iter().find(named(goal)),
            Self::EveryGoal {
                selected_goal: None,
            }
            | Self::OneGoal { .. } => None,
        };
        match selected {
            Some(goal) => Self::opened(goal),
            None => self,
        }
    }

    /// The list, on the goal that was open.
    pub(crate) fn back(self) -> Self {
        match self {
            Self::OneGoal { goal, .. } => Self::EveryGoal {
                selected_goal: Some(goal),
            },
            Self::EveryGoal { .. } => self,
        }
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;
    use rstest::rstest;

    use super::*;
    use crate::test_support::hub_ref;

    fn goal(number: u64) -> ActiveGoal {
        ActiveGoal::NotFound(domain::goals::IssueRef::GitHub {
            repo: domain::RepoSlug::new("o", "r"),
            number,
        })
    }

    fn on(number: u64) -> GoalsView {
        GoalsView::EveryGoal {
            selected_goal: Some(goal(number).listed()),
        }
    }

    #[rstest]
    #[case(Move::Up, 1, 1)]
    #[case(Move::Up, 3, 2)]
    #[case(Move::Down, 1, 2)]
    #[case(Move::Down, 15, 15)]
    #[case(Move::Top, 9, 1)]
    #[case(Move::Bottom, 1, 15)]
    #[case(Move::PageUp, 12, 2)]
    #[case(Move::PageUp, 4, 1)]
    #[case(Move::PageDown, 2, 12)]
    #[case(Move::PageDown, 9, 15)]
    fn a_move_selects_the_goal_it_leads_to(
        #[case] to: Move,
        #[case] from: u64,
        #[case] selected: u64,
    ) {
        let goals: Vec<ActiveGoal> = (1..=15).map(goal).collect();
        assert_eq!(on(from).moved(to, &goals), on(selected));
    }

    fn selected_goal(view: &GoalsView) -> Option<ListedGoal> {
        match view {
            GoalsView::EveryGoal { selected_goal } => selected_goal.clone(),
            GoalsView::OneGoal { .. } => panic!("expected the list"),
        }
    }

    #[test]
    fn moving_with_no_goals_selects_nothing() {
        assert_eq!(
            GoalsView::default().moved(Move::Down, &[]),
            GoalsView::default()
        );
    }

    /// Goal `number`, read, with `tickets` under it.
    fn read(number: u64, tickets: u64) -> ActiveGoal {
        let open = domain::goals::TicketStatus::Open { open_blockers: 0 };
        ActiveGoal::Read(crate::test_support::epic(
            number,
            "a goal",
            &vec![open; usize::try_from(tickets).unwrap()],
        ))
    }

    fn opened(number: u64, ticket: Option<u64>) -> GoalsView {
        GoalsView::OneGoal {
            goal: ListedGoal::GitHub(hub_ref(number)),
            selected_ticket: ticket.map(hub_ref),
        }
    }

    #[test]
    fn a_goal_opens_on_its_first_ticket_and_goes_back_to_its_own_row() {
        let goals = [read(100, 2), read(200, 3)];
        let view = GoalsView::EveryGoal {
            selected_goal: Some(goals[1].listed()),
        };
        let inside = view.clone().open(&goals);
        assert_eq!(inside, opened(200, Some(201)));
        let moved = inside.moved(Move::Bottom, &goals);
        assert_eq!(moved, opened(200, Some(203)));
        assert_eq!(moved.back(), view);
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

    #[test]
    fn removing_the_opened_goal_goes_back_to_the_list() {
        let left = vec![read(200, 1), read(300, 1)];
        let on_the_first = GoalsView::EveryGoal {
            selected_goal: Some(left[0].listed()),
        };
        assert_eq!(
            opened(100, Some(101)).after_refresh(&Ok(left)),
            on_the_first
        );
    }

    #[test]
    fn a_ticket_that_left_its_epic_gives_way_to_the_first() {
        let view = opened(100, Some(103)).after_refresh(&Ok(vec![read(100, 2)]));
        assert_eq!(view, opened(100, Some(101)));
    }

    /// What one refresh in a run of them finds.
    #[derive(Clone, Debug)]
    enum Found {
        ListUnreadable,
        /// Each goal listed, by its number, with how many tickets it has, or `None` when its read
        /// failed.
        Listed(Vec<(u64, Option<u64>)>),
    }

    fn runs() -> impl Strategy<Value = Vec<Found>> {
        let goal = |number: u64| {
            prop::option::weighted(0.8, 0u64..4).prop_map(move |tickets| (number * 100, tickets))
        };
        let listed = (goal(1), goal(2), goal(3), 0usize..4).prop_map(|(a, b, c, keep)| {
            let mut goals = vec![c, a, b];
            goals.truncate(keep);
            Found::Listed(goals)
        });
        let found = prop_oneof![1 => Just(Found::ListUnreadable), 5 => listed];
        prop::collection::vec(found, 1..8)
    }

    fn shown(found: &Found) -> Goals {
        match found {
            Found::ListUnreadable => Err(GoalListProblem::WrongShape),
            Found::Listed(goals) => Ok(goals
                .iter()
                .map(|(number, tickets)| match tickets {
                    Some(tickets) => read(*number, *tickets),
                    None => ActiveGoal::ReadFailed(hub_ref(*number)),
                })
                .collect()),
        }
    }

    proptest! {
           /// From any goal opened on any ticket, or none.
           #[test]
           fn the_selection_follows_its_ticket_through_any_refreshes(
               goal in 1u64..4,
               ticket in prop::option::of(1u64..4),
               run in runs(),
           ) {
               let mut view = opened(goal * 100, ticket.map(|ticket| goal * 100 + ticket));
               for found in &run {
                   let before = view.clone();
                   let now = shown(found);
                   view = view.after_refresh(&now);
                   let Ok(goals) = &now else {
                       prop_assert_eq!(&view, &before);
                       continue;
                   };
                   match &view {
                       GoalsView::EveryGoal { .. } => {
                           prop_assert_eq!(view.selected_row(goals).is_some(), !goals.is_empty());
                       }
                       GoalsView::OneGoal { goal, .. } => {
                           let goal = goals.iter().find(named(goal));
                           prop_assert!(goal.is_some(), "the opened goal is on the list");
                           let failed = matches!(goal, Some(ActiveGoal::ReadFailed(_)));
                           if failed || before.selected_row(goals).is_some() {
                               prop_assert_eq!(&view, &before);
                           }
                           let rows = match goal {
    Some(goal) => tickets_of(goal),
    None => &[],
    };
                           prop_assert_eq!(view.selected_row(goals).is_some(), !rows.is_empty());
                       }
                   }
               }
           }
       }

    /// One refresh: the numbers of the goals it lists, or a list that can't be read.
    fn refreshes() -> impl Strategy<Value = Vec<Option<Vec<u64>>>> {
        let list = prop::sample::subsequence((1u64..6).collect::<Vec<_>>(), 0..=5).prop_shuffle();
        prop::collection::vec(prop::option::weighted(0.7, list), 1..8)
    }

    proptest! {
        #[test]
        fn the_selection_follows_its_goal_through_any_refreshes(refreshes in refreshes()) {
            let mut view = GoalsView::default();
            for refresh in refreshes {
                let before = selected_goal(&view);
                let shown: Goals = match refresh {
                    Some(numbers) => Ok(numbers.into_iter().map(goal).collect()),
                    None => Err(GoalListProblem::WrongShape),
                };
                view = view.after_refresh(&shown);
                let after = selected_goal(&view);
                match &shown {
                    Err(_) => prop_assert_eq!(after, before),
                    Ok(goals) => {
                        let listed: Vec<ListedGoal> = goals.iter().map(ActiveGoal::listed).collect();
                        match before {
                            Some(goal) if listed.contains(&goal) => prop_assert_eq!(after, Some(goal)),
                            _ => prop_assert_eq!(after.as_ref(), listed.first()),
                        }
                        prop_assert_eq!(view.selected_row(goals).is_some(), !goals.is_empty());
                    }
                }
            }
        }
    }
}
