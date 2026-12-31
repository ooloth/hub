//! Where the user is on the Goals screen: which goal or ticket is selected, and which is open.

use domain::goals::{ActiveGoal, GoalListProblem, IssueRef, ListedGoal, Ticket};

/// The goals a refresh found, or why the list of them can't be read.
pub(crate) type GoalsFound = Result<Vec<ActiveGoal>, GoalListProblem>;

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
    /// A list or a goal whose read failed moves nothing, so the selection is still there when its
    /// rows come back.
    pub(crate) fn after_refresh(self, goals: &GoalsFound) -> Self {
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

    fn shown(found: &Found) -> GoalsFound {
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
                let shown: GoalsFound = match refresh {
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
