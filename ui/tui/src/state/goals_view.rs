//! Where the user is on the Goals screen, and what its keys do there.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use domain::goals::{ActiveGoal, GoalListProblem, ListedGoal};

/// The goals a refresh found, or why the list of them can't be read.
pub(crate) type Goals = Result<Vec<ActiveGoal>, GoalListProblem>;

/// What is selected on the Goals screen.
///
/// It names the goal itself, not its row, so a refresh that moves rows can't leave a key acting on
/// another one. Nothing is selected only while there are no rows.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum GoalsView {
    /// The list of goals.
    EveryGoal { selected_goal: Option<ListedGoal> },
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
}

/// One row of the keys that act on goals.
#[derive(Debug)]
pub(crate) struct GoalsKey {
    pressed: &'static [Pressed],
    pub(crate) action: GoalsAction,
    /// The keys as the help writes them.
    pub(crate) keys: &'static str,
    /// What they do, as the help says it.
    pub(crate) help: &'static str,
}

/// A key press the Goals screen knows.
#[derive(Clone, Copy, Debug)]
enum Pressed {
    Key(KeyCode),
    Ctrl(char),
    /// The key twice.
    Twice(char),
}

/// Every key that acts on goals. The handler and the help both read it.
pub(crate) const GOALS_KEYS: &[GoalsKey] = &[
    GoalsKey {
        pressed: &[Pressed::Key(KeyCode::Up), Pressed::Key(KeyCode::Char('k'))],
        action: GoalsAction::Move(Move::Up),
        keys: "k / ↑",
        help: "up",
    },
    GoalsKey {
        pressed: &[
            Pressed::Key(KeyCode::Down),
            Pressed::Key(KeyCode::Char('j')),
        ],
        action: GoalsAction::Move(Move::Down),
        keys: "j / ↓",
        help: "down",
    },
    GoalsKey {
        pressed: &[Pressed::Twice('g')],
        action: GoalsAction::Move(Move::Top),
        keys: "gg",
        help: "go to top",
    },
    GoalsKey {
        pressed: &[Pressed::Key(KeyCode::Char('G'))],
        action: GoalsAction::Move(Move::Bottom),
        keys: "G",
        help: "go to bottom",
    },
    GoalsKey {
        pressed: &[Pressed::Ctrl('u')],
        action: GoalsAction::Move(Move::PageUp),
        keys: "Ctrl-u",
        help: "page up",
    },
    GoalsKey {
        pressed: &[Pressed::Ctrl('d')],
        action: GoalsAction::Move(Move::PageDown),
        keys: "Ctrl-d",
        help: "page down",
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

/// What `key` means, given whether the key before it was a first `g`.
pub(crate) fn goals_key(key: KeyEvent, after_g: bool) -> GoalsKeyPress {
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    for row in GOALS_KEYS {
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

impl GoalsView {
    /// The selected row among `goals`, if there is one.
    pub(crate) fn selected_row(&self, goals: &[ActiveGoal]) -> Option<usize> {
        let Self::EveryGoal { selected_goal } = self;
        let selected = selected_goal.as_ref()?;
        goals.iter().position(|goal| goal.listed() == *selected)
    }

    /// This view once `goals` is what the screen shows. The selection stays on its goal, and goes
    /// to the first when that goal has left the list. A list that can't be read moves nothing, so
    /// the selection is still there when its rows come back.
    pub(crate) fn after_refresh(self, goals: &Goals) -> Self {
        let Ok(goals) = goals else {
            return self;
        };
        match self.selected_row(goals) {
            Some(_) => self,
            None => Self::EveryGoal {
                selected_goal: goals.first().map(ActiveGoal::listed),
            },
        }
    }

    /// This view after `to`, among `goals`.
    pub(crate) fn moved(self, to: Move, goals: &[ActiveGoal]) -> Self {
        let Some(from) = self.selected_row(goals) else {
            return self;
        };
        Self::EveryGoal {
            selected_goal: goals
                .get(to.row(from, goals.len() - 1))
                .map(ActiveGoal::listed),
        }
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;
    use rstest::rstest;

    use super::*;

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

    #[test]
    fn moving_with_no_goals_selects_nothing() {
        assert_eq!(
            GoalsView::default().moved(Move::Down, &[]),
            GoalsView::default()
        );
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
                let GoalsView::EveryGoal { selected_goal: before } = view.clone();
                let shown: Goals = match refresh {
                    Some(numbers) => Ok(numbers.into_iter().map(goal).collect()),
                    None => Err(GoalListProblem::WrongShape),
                };
                view = view.after_refresh(&shown);
                let GoalsView::EveryGoal { selected_goal: after } = view.clone();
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
