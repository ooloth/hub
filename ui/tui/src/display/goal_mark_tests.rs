//! What a goal's row and the rows pulled out of a goal carry about it.

use std::collections::BTreeSet;

use domain::goals::{IssueRef, OpenIssue, TrackedIssue};
use workflows::status::StatusItem;

use super::*;
use crate::test_support::rows;

/// Each goal row in `items`, as its epic's number and the steps its mark says are left.
fn goal_rows(items: &[DisplayItem]) -> Vec<(u64, u32)> {
    rows(items)
        .into_iter()
        .filter_map(|row| match (row.item, row.mark) {
            (StatusItem::Issue(epic), Some(GoalMark::Epic { steps_left })) => {
                Some((epic.number, steps_left))
            }
            _ => None,
        })
        .collect()
}

fn hub(number: u64) -> IssueRef {
    IssueRef::GitHub {
        repo: domain::RepoSlug::new("ooloth", "hub"),
        number,
    }
}

fn number_of(issue: &IssueRef) -> u64 {
    match issue {
        IssueRef::GitHub { number, .. } => *number,
    }
}

/// #327 in `goal_and_loose_issues` has five steps left: #361, #366, #401, #402 and #403.
#[test]
fn a_goal_row_says_how_many_steps_its_goal_has_left() {
    let shown = build_unified(
        crate::test_support::goal_and_loose_issues(),
        &Filter::default(),
        |_| None,
    );
    assert_eq!(goal_rows(&shown), vec![(327, 5)]);
}

#[test]
fn a_goal_row_counts_every_step_when_a_search_hides_them() {
    let filter = Filter {
        category: None,
        query: Some("count by reason".to_string()),
    };
    let shown = build_unified(
        crate::test_support::goal_and_loose_issues(),
        &filter,
        |_| None,
    );
    assert_eq!(goal_rows(&shown), vec![(327, 5)]);
}

/// Epic #1 holds #2, which needs me and holds #3, and #4.
fn goal_with_a_task_that_needs_me() -> Vec<StatusItem> {
    let mut mine = crate::test_support::hub_issue(2, "task", Some(1));
    mine.urgency = domain::Urgency::Medium;
    vec![
        StatusItem::Issue(crate::test_support::hub_issue(1, "epic", None)),
        StatusItem::Issue(mine),
        StatusItem::Issue(crate::test_support::hub_issue(3, "subtask", Some(2))),
        StatusItem::Issue(crate::test_support::hub_issue(4, "step", Some(1))),
    ]
}

#[test]
fn an_issue_that_needs_me_heads_a_row_of_its_own_with_its_children_and_names_its_epic() {
    let shown = build_unified(goal_with_a_task_that_needs_me(), &Filter::default(), |_| {
        None
    });
    let pulled_out = shown
        .iter()
        .find(|item| match item {
            DisplayItem::Group {
                head: Some(head), ..
            } => {
                matches!(&head.mark, Some(GoalMark::InGoal { goal, .. }) if *goal == hub(1))
            }
            _ => false,
        })
        .unwrap_or_else(|| panic!("no row pulled out of #1 in {shown:?}"));
    let numbers: Vec<u64> = rows(std::slice::from_ref(pulled_out))
        .iter()
        .map(|row| match &row.item {
            StatusItem::Issue(issue) => issue.number,
            _ => unreachable!("only issues here"),
        })
        .collect();
    assert_eq!(numbers, vec![2, 3]);
}

#[test]
fn an_epic_that_needs_me_still_heads_its_goal() {
    let mut epic = crate::test_support::hub_issue(1, "epic", None);
    epic.urgency = domain::Urgency::Medium;
    let items = vec![
        StatusItem::Issue(epic),
        StatusItem::Issue(crate::test_support::hub_issue(2, "step", Some(1))),
    ];
    let shown = build_unified(items, &Filter::default(), |_| None);
    let goal_numbers: Vec<u64> = goal_rows(&shown).iter().map(|(epic, _)| *epic).collect();
    assert_eq!(goal_numbers, vec![1]);
}

/// Every issue under `open`, at any depth.
fn under(open: &OpenIssue) -> BTreeSet<u64> {
    open.children
        .iter()
        .flat_map(|child| std::iter::once(number_of(&child.issue)).chain(under(child)))
        .collect()
}

proptest::proptest! {
    /// Each row pulled out of a goal names the epic whose goal holds it, whichever of several
    /// goals it sits in and however deep.
    #[test]
    fn a_pulled_out_row_names_the_epic_whose_goal_holds_it(
        children in proptest::collection::vec((0_usize..6, proptest::bool::ANY), 1..14),
    ) {
        let epics = [1_u64, 2, 3];
        let mut items: Vec<StatusItem> = epics
            .iter()
            .map(|&epic| StatusItem::Issue(crate::test_support::hub_issue(epic, "epic", None)))
            .collect();
        for (at, (parent, needs_me)) in children.iter().enumerate() {
            let number = 100 + at as u64;
            // Below 3, the parent is an epic; above, an earlier child, so pulled-out rows sit
            // at several depths.
            let parent = match *parent {
                p if p < 3 || at == 0 => epics[p % 3],
                p => 100 + (p as u64 % at as u64),
            };
            let mut child = crate::test_support::hub_issue(number, "child", Some(parent));
            if *needs_me {
                child.urgency = domain::Urgency::Medium;
            }
            items.push(StatusItem::Issue(child));
        }

        let tracked: Vec<TrackedIssue> = items
            .iter()
            .filter_map(|item| match item {
                StatusItem::Issue(issue) => Some(TrackedIssue {
                    issue: issue.issue_ref(),
                    relations: issue.relations.clone(),
                }),
                _ => None,
            })
            .collect();
        let trees = domain::goals::find(&tracked).goals;
        let shown = build_unified(items, &Filter::default(), |_| None);
        for row in rows(&shown) {
            let (Some(GoalMark::InGoal { goal, .. }), StatusItem::Issue(issue)) = (&row.mark, &row.item) else {
                continue;
            };
            proptest::prop_assert!(
                goal_rows(&shown).iter().any(|&(epic, _)| epic == number_of(goal)),
                "#{} names {:?}, which heads no goal row", issue.number, goal
            );
            let holder = trees.iter().find(|tree| &tree.issue == goal);
            proptest::prop_assert!(holder.is_some(), "#{} names {:?}, which find puts at the head of no goal", issue.number, goal);
            proptest::prop_assert!(
                holder.is_some_and(|tree| under(tree).contains(&issue.number)),
                "#{} names {:?}, whose goal does not hold it", issue.number, goal
            );
        }
    }
}
