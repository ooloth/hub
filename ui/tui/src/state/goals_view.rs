//! Which goal is selected on the Goals screen.

use domain::goals::{ActiveGoal, GoalListProblem, ListedGoal};

/// The goals a refresh found, or why the list of them can't be read.
pub(crate) type GoalsFound = Result<Vec<ActiveGoal>, GoalListProblem>;

/// The Goals screen's own state.
///
/// The selection names the goal itself, not its row, so it stays on that goal when a refresh moves
/// rows. Nothing is selected only while there are no rows.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct GoalsView {
    pub(crate) selected: Option<ListedGoal>,
}

impl GoalsView {
    /// The selected row among `goals`, if there is one.
    pub(crate) fn selected_row(&self, goals: &[ActiveGoal]) -> Option<usize> {
        let selected = self.selected.as_ref()?;
        goals.iter().position(|goal| goal.listed() == *selected)
    }

    /// This view once `goals` is what the screen shows. The selection goes to the first goal when
    /// its own has left the list. A list that can't be read moves nothing, so the selection is
    /// still there when its rows come back.
    pub(crate) fn after_refresh(self, goals: &GoalsFound) -> Self {
        let Ok(goals) = goals else {
            return self;
        };
        match self.selected_row(goals) {
            Some(_) => self,
            None => Self::on_row(goals, 0),
        }
    }

    /// The goal at `row` of `goals` selected.
    pub(crate) fn on_row(goals: &[ActiveGoal], row: usize) -> Self {
        Self {
            selected: goals.get(row).map(ActiveGoal::listed),
        }
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn goal(number: u64) -> ActiveGoal {
        ActiveGoal::NotFound(crate::test_support::hub_ref(number))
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
                let before = view.clone();
                let shown: GoalsFound = match refresh {
                    Some(numbers) => Ok(numbers.into_iter().map(goal).collect()),
                    None => Err(GoalListProblem::WrongShape),
                };
                view = view.after_refresh(&shown);
                match &shown {
                    Err(_) => prop_assert_eq!(&view, &before),
                    Ok(goals) => {
                        if before.selected_row(goals).is_some() {
                            prop_assert_eq!(&view, &before);
                        }
                        prop_assert_eq!(view.selected_row(goals).is_some(), !goals.is_empty());
                    }
                }
            }
        }
    }
}
