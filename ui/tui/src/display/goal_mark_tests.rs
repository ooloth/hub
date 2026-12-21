//! What a goal's row and the rows pulled out of a goal carry about it.

use std::collections::BTreeSet;

use domain::goals::{IssueRef, OpenIssue, Readiness};
use workflows::status::StatusItem;

use super::*;

/// Every row `items` shows, heads of groups included, at any depth.
fn rows(items: &[DisplayItem]) -> Vec<ListRow> {
    items
        .iter()
        .flat_map(|item| match item {
            DisplayItem::Single(row) => vec![row.clone()],
            DisplayItem::Group { head, children, .. } => {
                head.iter().cloned().chain(rows(children)).collect()
            }
        })
        .collect()
}

/// The goal each goal row in `items` carries.
fn goals(items: &[DisplayItem]) -> Vec<OpenIssue> {
    rows(items)
        .into_iter()
        .filter_map(|row| match row.mark {
            Some(GoalMark::Epic(goal)) => Some(*goal),
            _ => None,
        })
        .collect()
}

fn number_of(issue: &IssueRef) -> u64 {
    match issue {
        IssueRef::GitHub { number, .. } => *number,
    }
}

fn hub(number: u64) -> IssueRef {
    IssueRef::GitHub {
        repo: domain::RepoSlug::new("ooloth", "hub"),
        number,
    }
}

fn open(number: u64, readiness: Readiness, children: Vec<OpenIssue>) -> OpenIssue {
    OpenIssue {
        issue: hub(number),
        readiness,
        children,
        unread_children: 0,
    }
}

/// #327 as `goal_and_loose_issues` holds it: #361 can start, two open issues block #366, task
/// #400 holds #402 and #401 in the order they arrived, and #403, which needs me, stays in the tree.
fn goal_327() -> OpenIssue {
    let ready = Readiness::Ready;
    open(
        327,
        ready,
        vec![
            open(361, ready, vec![]),
            open(366, Readiness::Blocked, vec![]),
            open(
                400,
                ready,
                vec![open(402, ready, vec![]), open(401, ready, vec![])],
            ),
            open(403, ready, vec![]),
        ],
    )
}

#[test]
fn a_goal_row_carries_every_open_issue_under_its_epic() {
    let shown = build_unified(
        crate::test_support::goal_and_loose_issues(),
        &Filter::default(),
        |_| None,
    );
    assert_eq!(goals(&shown), vec![goal_327()]);
}

#[test]
fn a_goal_row_carries_its_whole_goal_when_a_search_hides_its_issues() {
    let filter = Filter {
        category: None,
        query: Some("notice when".to_string()),
    };
    let shown = build_unified(
        crate::test_support::goal_and_loose_issues(),
        &filter,
        |_| None,
    );
    assert_eq!(goals(&shown), vec![goal_327()]);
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
    let goal_numbers: Vec<u64> = goals(&shown)
        .iter()
        .map(|goal| number_of(&goal.issue))
        .collect();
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

        let shown = build_unified(items, &Filter::default(), |_| None);
        let trees = goals(&shown);
        for row in rows(&shown) {
            let (Some(GoalMark::InGoal { goal, .. }), StatusItem::Issue(issue)) = (&row.mark, &row.item) else {
                continue;
            };
            let holder = trees.iter().find(|tree| &tree.issue == goal);
            proptest::prop_assert!(holder.is_some(), "#{} names {:?}, which heads no goal row", issue.number, goal);
            proptest::prop_assert!(
                holder.is_some_and(|tree| under(tree).contains(&issue.number)),
                "#{} names {:?}, whose goal does not hold it", issue.number, goal
            );
        }
    }
}
