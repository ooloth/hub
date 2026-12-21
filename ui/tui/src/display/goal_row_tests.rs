//! What a goal's row carries: the goal as the list shows it, which `i` hands to the session that
//! recommends the goal's next step.

use std::collections::BTreeSet;

use domain::goals::{IssueRef, Part};
use workflows::status::StatusItem;

use super::*;

/// The goal each goal row in `items` carries, at any depth.
fn goal_rows(items: &[DisplayItem]) -> Vec<GoalRow> {
    items
        .iter()
        .flat_map(|item| {
            let (head, children) = match item {
                DisplayItem::Single(row) => (Some(row), &[][..]),
                DisplayItem::Group { head, children, .. } => (head.as_ref(), &children[..]),
            };
            let own = head.and_then(|row| match &row.mark {
                Some(GoalMark::Epic(goal)) => Some((**goal).clone()),
                _ => None,
            });
            own.into_iter().chain(goal_rows(children))
        })
        .collect()
}

fn number_of(issue: &IssueRef) -> u64 {
    match issue {
        IssueRef::GitHub { number, .. } => *number,
    }
}

#[test]
fn a_goal_row_carries_the_goal_find_built_and_the_issues_pulled_out_of_it() {
    let items = crate::test_support::goal_and_loose_issues();
    let shown = build_unified(items, &Filter::default(), |_| None);
    let [goal] = &goal_rows(&shown)[..] else {
        panic!("expected one goal row in {shown:?}");
    };
    assert_eq!(number_of(&goal.goal.epic), 327);
    assert_eq!(goal.goal.steps_left, 5);
    assert_eq!(
        goal.pulled_out,
        vec![Part::Step {
            issue: IssueRef::GitHub {
                repo: domain::RepoSlug::new("ooloth", "hub"),
                number: 403,
            },
            ready: true,
        }]
    );
}

proptest::proptest! {
    /// Each goal row carries exactly the issues that need me under its own epic, and none from
    /// another goal, wherever the list ranks them.
    #[test]
    fn a_goal_row_carries_only_its_own_pulled_out_issues(
        children in proptest::collection::vec((0_usize..3, proptest::bool::ANY), 1..12),
    ) {
        let epics = [1_u64, 2, 3];
        let mut items: Vec<StatusItem> = epics
            .iter()
            .map(|&epic| StatusItem::Issue(crate::test_support::hub_issue(epic, "epic", None)))
            .collect();
        let mut expected: Vec<(u64, BTreeSet<u64>)> =
            epics.iter().map(|&epic| (epic, BTreeSet::new())).collect();
        for (at, (epic, needs_me)) in children.iter().enumerate() {
            let number = 100 + at as u64;
            let mut child = crate::test_support::hub_issue(number, "step", Some(epics[*epic]));
            if *needs_me {
                child.urgency = domain::Urgency::Medium;
                let _ = expected[*epic].1.insert(number);
            }
            items.push(StatusItem::Issue(child));
        }
        let has_children = |epic: u64| children.iter().any(|(at, _)| epics[*at] == epic);

        let shown = build_unified(items, &Filter::default(), |_| None);
        let carried: Vec<(u64, BTreeSet<u64>)> = goal_rows(&shown)
            .iter()
            .map(|goal| {
                let pulled = goal.pulled_out.iter().map(|part| number_of(part.issue())).collect();
                (number_of(&goal.goal.epic), pulled)
            })
            .collect();

        for (epic, pulled) in expected.into_iter().filter(|(epic, _)| has_children(*epic)) {
            proptest::prop_assert!(
                carried.contains(&(epic, pulled.clone())),
                "#{} should carry {:?}, rows carry {:?}", epic, pulled, carried
            );
        }
    }
}
