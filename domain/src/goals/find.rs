//! Every goal among a tracker's open issues, and which of the issues in each can start now.

use std::collections::{HashMap, HashSet};

use super::{Goals, IssueRef, IssueState, OpenIssue, Readiness, TrackedIssue};

/// Every goal among `issues`, each as its epic with the open issues under it, and the issues in
/// none.
///
/// An issue's parent counts only when it is among `issues`, so an issue whose parent is closed,
/// or in a repository hub doesn't read, starts a goal or sits in none. Such an issue's own open
/// blockers stop the issues under it, and so do those of every open issue above it but the top
/// one, because they are parents between those issues and their true epic. Children follow their
/// parent's `sub_issue_order`, and any it doesn't list follow in the order they arrived. An issue
/// no epic reaches through parent links, such as one in a loop of parents, is in no goal. An issue
/// listed twice is placed once, where its first listing puts it.
///
/// # Panics
/// Panics if the result places an issue twice or leaves one out, which only a bug here can cause.
#[must_use]
pub fn find(issues: &[TrackedIssue]) -> Goals {
    // The contract is that an issue listed twice counts once, whatever the tracker sent.
    let mut listed = HashSet::new();
    let issues: Vec<TrackedIssue> = issues
        .iter()
        .filter(|tracked| listed.insert(tracked.issue.clone()))
        .cloned()
        .collect();
    let tree = Tree::of(&issues);

    let mut placed = HashSet::new();
    let mut goals = Goals::default();
    for tracked in &issues {
        if tree.has_parent.contains(&tracked.issue) {
            continue;
        }
        let _ = placed.insert(tracked.issue.clone());
        if tree.sub_issues_of(&tracked.issue).is_empty() {
            goals.no_goal.push(tracked.issue.clone());
            continue;
        }
        let readiness = clear_above(tracked);
        goals
            .goals
            .push(tree.open_issue(tracked, readiness, &mut placed));
    }
    for tracked in &issues {
        if !placed.contains(&tracked.issue) {
            goals.no_goal.push(tracked.issue.clone());
        }
    }

    assert_every_issue_placed(&issues, &goals);
    assert_no_issue_placed_twice(&goals);
    goals
}

/// Which open issues sit under which.
struct Tree {
    /// Each issue, by which issue it is.
    issues: HashMap<IssueRef, TrackedIssue>,
    /// Each issue's open sub-issues among the issues, in the tracker's order.
    sub_issues: HashMap<IssueRef, Vec<IssueRef>>,
    /// The issues whose parent is among the issues.
    has_parent: HashSet<IssueRef>,
}

impl Tree {
    fn of(issues: &[TrackedIssue]) -> Self {
        let by_ref: HashMap<IssueRef, TrackedIssue> = issues
            .iter()
            .map(|tracked| (tracked.issue.clone(), tracked.clone()))
            .collect();
        let mut sub_issues: HashMap<IssueRef, Vec<IssueRef>> = HashMap::new();
        let mut has_parent = HashSet::new();
        for tracked in issues {
            let Some(parent) = tracked.relations.parent() else {
                continue;
            };
            if parent != &tracked.issue && by_ref.contains_key(parent) {
                sub_issues
                    .entry(parent.clone())
                    .or_default()
                    .push(tracked.issue.clone());
                let _ = has_parent.insert(tracked.issue.clone());
            }
        }
        for (parent, kids) in &mut sub_issues {
            let order: HashMap<&IssueRef, usize> = match by_ref.get(parent) {
                Some(tracked) => tracked
                    .relations
                    .sub_issue_order
                    .iter()
                    .enumerate()
                    .map(|(position, listed)| (listed, position))
                    .collect(),
                None => HashMap::new(),
            };
            // A stable sort keeps the arrival order among sub-issues the order doesn't list.
            kids.sort_by_key(|kid| match order.get(kid) {
                Some(&position) => position,
                None => usize::MAX,
            });
        }
        Self {
            issues: by_ref,
            sub_issues,
            has_parent,
        }
    }

    fn sub_issues_of(&self, issue: &IssueRef) -> &[IssueRef] {
        match self.sub_issues.get(issue) {
            Some(kids) => kids,
            None => &[],
        }
    }

    /// `tracked` with the open issues under it, each placed once, as recorded in `placed`.
    ///
    /// `readiness` says whether anything open stops work on `tracked`, as [`clear_above`] says for
    /// an epic. Each issue is visited once, so the recursion is at most as deep as there are issues.
    /// GitHub nests sub-issues at most eight levels deep ("up to eight levels of nested
    /// sub-issues",
    /// <https://docs.github.com/en/issues/tracking-your-work-with-issues/using-issues/adding-sub-issues>,
    /// read 2026-12-20).
    fn open_issue(
        &self,
        tracked: &TrackedIssue,
        readiness: Readiness,
        placed: &mut HashSet<IssueRef>,
    ) -> OpenIssue {
        let listed = self.sub_issues_of(&tracked.issue);
        let mut children = Vec::new();
        for kid in listed {
            let Some(child) = self.issues.get(kid) else {
                unreachable!("{kid} is a sub-issue only because it is among the issues");
            };
            if !placed.insert(kid.clone()) {
                continue;
            }
            let child_readiness = match (readiness, child.relations.open_blockers) {
                (Readiness::Ready, 0) => Readiness::Ready,
                _ => Readiness::Blocked,
            };
            children.push(self.open_issue(child, child_readiness, placed));
        }
        let listed = u32::try_from(listed.len()).unwrap_or(u32::MAX);
        OpenIssue {
            issue: tracked.issue.clone(),
            readiness,
            children,
            unread_children: tracked.relations.open_sub_issues.saturating_sub(listed),
        }
    }
}

/// Whether anything open stops work under `epic`. A true epic, at the top of its tracker's tree,
/// stops nothing with its own blockers. An epic with a parent hub can't see is a parent between
/// the issues under it and their true epic, so its own blockers count, and so do those of every
/// open issue above it but the top one.
fn clear_above(epic: &TrackedIssue) -> Readiness {
    let clear = match epic.relations.ancestors.split_last() {
        None => true,
        Some((_top, below_top)) => {
            epic.relations.open_blockers == 0
                && below_top.iter().all(|ancestor| {
                    ancestor.state == IssueState::Closed || ancestor.open_blockers == 0
                })
        }
    };
    if clear {
        Readiness::Ready
    } else {
        Readiness::Blocked
    }
}

/// Every issue `goals` places, in no particular order.
fn placed_issues(goals: &Goals) -> Vec<IssueRef> {
    let mut placed = Vec::new();
    collect(&goals.goals, &mut placed);
    placed.extend(goals.no_goal.iter().cloned());
    placed
}

fn collect(issues: &[OpenIssue], placed: &mut Vec<IssueRef>) {
    for open in issues {
        placed.push(open.issue.clone());
        collect(&open.children, placed);
    }
}

fn assert_every_issue_placed(issues: &[TrackedIssue], goals: &Goals) {
    let placed: HashSet<IssueRef> = placed_issues(goals).into_iter().collect();
    let missing = issues
        .iter()
        .find(|tracked| !placed.contains(&tracked.issue));
    assert!(
        missing.is_none(),
        "goals::find left out {missing:?}, which only a bug in it can do"
    );
}

fn assert_no_issue_placed_twice(goals: &Goals) {
    let mut seen = HashSet::new();
    let twice = placed_issues(goals)
        .into_iter()
        .find(|issue| !seen.insert(issue.clone()));
    assert!(
        twice.is_none(),
        "goals::find placed {twice:?} twice, which only a bug in it can do"
    );
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;
    use rstest::rstest;

    use super::*;
    use crate::goals::{Ancestor, Relations};
    use crate::pr::RepoSlug;

    fn hub(number: u64) -> IssueRef {
        IssueRef::GitHub {
            repo: RepoSlug::new("ooloth", "hub"),
            number,
        }
    }

    /// Open issue `number` with no blocker, as an ancestor.
    fn open_above(number: u64) -> Ancestor {
        Ancestor {
            issue: hub(number),
            state: IssueState::Open,
            open_blockers: 0,
        }
    }

    /// Issue `number`, under `parent` when it has one, with nothing else set.
    fn issue(number: u64, parent: Option<u64>) -> TrackedIssue {
        TrackedIssue {
            issue: hub(number),
            relations: Relations {
                ancestors: parent.into_iter().map(open_above).collect(),
                ..Relations::default()
            },
        }
    }

    /// Issue `number` under `ancestors`, its parent first, which hub doesn't list.
    fn under(number: u64, ancestors: Vec<Ancestor>) -> TrackedIssue {
        TrackedIssue {
            issue: hub(number),
            relations: Relations {
                ancestors,
                ..Relations::default()
            },
        }
    }

    fn blocked(mut tracked: TrackedIssue) -> TrackedIssue {
        tracked.relations.open_blockers = 1;
        tracked
    }

    fn ordered(mut tracked: TrackedIssue, order: &[u64]) -> TrackedIssue {
        tracked.relations.sub_issue_order = order.iter().copied().map(hub).collect();
        tracked
    }

    /// Issue `number` with no open children.
    fn no_children(number: u64, readiness: Readiness) -> OpenIssue {
        OpenIssue {
            issue: hub(number),
            readiness,
            children: vec![],
            unread_children: 0,
        }
    }

    fn only_goal(issues: &[TrackedIssue]) -> OpenIssue {
        let goals = find(issues);
        assert_eq!(goals.goals.len(), 1, "{goals:?}");
        goals.goals.into_iter().next().unwrap()
    }

    // ── readiness ─────────────────────────────────────────────────────────────

    /// Epic 1 holds task 2, which holds subtask 3. `blocked_issues` lists which of 1, 2 and 3 have
    /// an open blocker.
    #[rstest]
    #[case::nothing_blocked(&[], Readiness::Ready)]
    #[case::the_issue_blocked(&[3], Readiness::Blocked)]
    #[case::its_parent_blocked(&[2], Readiness::Blocked)]
    #[case::both_blocked(&[2, 3], Readiness::Blocked)]
    #[case::only_the_epic_blocked(&[1], Readiness::Ready)]
    fn an_issue_is_ready_only_when_it_and_every_parent_below_the_epic_are_unblocked(
        #[case] blocked_issues: &[u64],
        #[case] readiness: Readiness,
    ) {
        let issues: Vec<TrackedIssue> = [issue(1, None), issue(2, Some(1)), issue(3, Some(2))]
            .into_iter()
            .map(|tracked| match &tracked.issue {
                IssueRef::GitHub { number, .. } if blocked_issues.contains(number) => {
                    blocked(tracked)
                }
                IssueRef::GitHub { .. } => tracked,
            })
            .collect();
        let goal = only_goal(&issues);
        assert_eq!(goal.children[0].children, vec![no_children(3, readiness)]);
    }

    /// Task 2 holds issue 3 in a repository hub reads, under task 1 and epic 0, which it doesn't.
    #[rstest]
    #[case::nothing_above_blocked(IssueState::Open, 0, Readiness::Ready)]
    #[case::the_hidden_parent_blocked(IssueState::Open, 1, Readiness::Blocked)]
    #[case::the_hidden_parent_blocked_but_closed(IssueState::Closed, 1, Readiness::Ready)]
    fn a_blocker_above_a_parent_hub_cannot_see_stops_the_issues_below_it(
        #[case] state: IssueState,
        #[case] open_blockers: u32,
        #[case] readiness: Readiness,
    ) {
        let hidden_parent = Ancestor {
            issue: hub(1),
            state,
            open_blockers,
        };
        let task = under(2, vec![hidden_parent, open_above(0)]);
        let goal = only_goal(&[task, issue(3, Some(2))]);
        assert_eq!(goal.children, vec![no_children(3, readiness)]);
    }

    #[test]
    fn the_top_issue_above_a_parent_hub_cannot_see_stops_nothing() {
        let top = Ancestor {
            open_blockers: 1,
            ..open_above(1)
        };
        let goal = only_goal(&[under(2, vec![top]), issue(3, Some(2))]);
        assert_eq!(goal.children, vec![no_children(3, Readiness::Ready)]);
    }

    /// #3's parent sits where hub doesn't read, so #3 heads its goal, but it is not the true top:
    /// its own blocker still stops the issues under it.
    #[test]
    fn an_epic_whose_parent_hub_cannot_see_still_blocks_the_issues_under_it() {
        let goal = only_goal(&[blocked(issue(3, Some(99))), issue(4, Some(3))]);
        assert_eq!(goal.issue, hub(3));
        assert_eq!(goal.children, vec![no_children(4, Readiness::Blocked)]);
    }

    #[test]
    fn a_task_with_open_subtasks_has_open_children_and_cannot_start() {
        let goal = only_goal(&[issue(1, None), issue(2, Some(1)), issue(3, Some(2))]);
        assert!(goal.children[0].has_open_children(), "{goal:?}");
        assert!(!goal.children[0].can_start(), "{goal:?}");
    }

    // ── children hub doesn't list ─────────────────────────────────────────────

    #[test]
    fn an_issue_whose_open_children_hub_cannot_see_counts_them_as_unread() {
        let mut task = issue(2, Some(1));
        task.relations.open_sub_issues = 3;
        let goal = only_goal(&[issue(1, None), task]);
        assert_eq!(
            goal.children,
            vec![OpenIssue {
                unread_children: 3,
                ..no_children(2, Readiness::Ready)
            }]
        );
        assert_eq!(goal.steps_left(), 0);
    }

    #[test]
    fn an_issue_with_some_children_hub_lists_and_some_it_does_not_holds_the_first_and_counts_the_rest(
    ) {
        let mut task = issue(2, Some(1));
        task.relations.open_sub_issues = 3;
        let goal = only_goal(&[issue(1, None), task, issue(3, Some(2))]);
        assert_eq!(
            goal.children,
            vec![OpenIssue {
                children: vec![no_children(3, Readiness::Ready)],
                unread_children: 2,
                ..no_children(2, Readiness::Ready)
            }]
        );
    }

    #[test]
    fn an_issue_whose_open_children_hub_all_lists_counts_none_as_unread() {
        let mut task = issue(2, Some(1));
        task.relations.open_sub_issues = 1;
        let goal = only_goal(&[issue(1, None), task, issue(3, Some(2))]);
        assert_eq!(goal.children[0].unread_children, 0);
        assert_eq!(
            goal.children[0].children,
            vec![no_children(3, Readiness::Ready)]
        );
    }

    // ── order ─────────────────────────────────────────────────────────────────

    /// Epic 1's children 2, 3 and 4 arrive in that order, and its order lists `order`.
    #[rstest]
    #[case::no_order_keeps_arrival(&[], &[2, 3, 4])]
    #[case::full_order_wins(&[4, 2, 3], &[4, 2, 3])]
    #[case::unlisted_follow_in_arrival_order(&[3], &[3, 2, 4])]
    #[case::closed_and_unknown_entries_are_skipped(&[9, 4, 8], &[4, 2, 3])]
    fn children_follow_the_trackers_order_then_arrival(
        #[case] order: &[u64],
        #[case] expected: &[u64],
    ) {
        let goal = only_goal(&[
            ordered(issue(1, None), order),
            issue(2, Some(1)),
            issue(3, Some(1)),
            issue(4, Some(1)),
        ]);
        let numbers: Vec<IssueRef> = goal.children.iter().map(|c| c.issue.clone()).collect();
        let expected: Vec<IssueRef> = expected.iter().copied().map(hub).collect();
        assert_eq!(numbers, expected);
    }

    // ── placement ─────────────────────────────────────────────────────────────

    #[test]
    fn an_issue_whose_parent_hub_cannot_see_is_in_no_goal() {
        let goals = find(&[issue(2, Some(99))]);
        assert_eq!(goals.no_goal, vec![hub(2)]);
        assert_eq!(goals.goals, vec![]);
    }

    #[test]
    fn issues_in_a_loop_of_parents_are_in_no_goal() {
        let goals = find(&[issue(2, Some(3)), issue(3, Some(2))]);
        assert_eq!(goals.no_goal, vec![hub(2), hub(3)]);
    }

    #[test]
    fn an_issue_listed_twice_is_placed_once() {
        let goals = find(&[issue(1, None), issue(2, Some(1)), issue(2, Some(1))]);
        assert_eq!(
            goals.goals[0].children,
            vec![no_children(2, Readiness::Ready)]
        );
        assert_eq!(goals.no_goal, vec![]);
    }

    #[test]
    fn an_issue_with_no_open_children_hub_sees_is_in_no_goal() {
        assert_eq!(find(&[issue(1, None)]).no_goal, vec![hub(1)]);
    }

    // ── steps left ────────────────────────────────────────────────────────────

    #[test]
    fn steps_left_counts_listed_issues_with_no_open_children_at_any_depth() {
        let mut unread = issue(5, Some(1));
        unread.relations.open_sub_issues = 2;
        let goal = only_goal(&[
            issue(1, None),
            issue(2, Some(1)),
            issue(3, Some(1)),
            issue(4, Some(3)),
            unread,
        ]);
        assert_eq!(goal.steps_left(), 2);
    }

    // ── any set of issues ─────────────────────────────────────────────────────

    /// Up to 23 issues numbered from 1, each under no parent, an issue among them (itself
    /// included, so loops arise), or one hub can't see with up to three more above it, some
    /// blocked or closed, and a few listed more than once. Parents are drawn from a small range so
    /// trees grow deep.
    fn issue_sets() -> impl Strategy<Value = Vec<TrackedIssue>> {
        (1_u64..24).prop_flat_map(|count| {
            prop::collection::vec(
                (
                    prop_oneof![
                        2 => Just(None),
                        6 => (1..=count).prop_map(Some),
                        1 => Just(Some(99)),
                    ],
                    0_u32..2,
                    0_u32..2,
                    prop::collection::vec(1..=count, 0..4),
                    prop::collection::vec((0_u32..2, any::<bool>()), 0..4),
                ),
                usize::try_from(count).unwrap(),
            )
            .prop_flat_map(move |shapes| {
                let issues: Vec<TrackedIssue> = shapes
                    .into_iter()
                    .zip(1_u64..)
                    .map(|((parent, blockers, hidden, order, above), number)| {
                        let ancestors = match parent {
                            None => vec![],
                            // A parent hub can't see, with more it can't see above it.
                            Some(99) => std::iter::once(open_above(99))
                                .chain(above.into_iter().zip(100_u64..).map(
                                    |((blockers, closed), number)| Ancestor {
                                        issue: hub(number),
                                        state: if closed {
                                            IssueState::Closed
                                        } else {
                                            IssueState::Open
                                        },
                                        open_blockers: blockers,
                                    },
                                ))
                                .collect(),
                            Some(p) => vec![open_above(p)],
                        };
                        TrackedIssue {
                            issue: hub(number),
                            relations: Relations {
                                ancestors,
                                open_sub_issues: hidden,
                                open_blockers: blockers,
                                sub_issue_order: order.into_iter().map(hub).collect(),
                            },
                        }
                    })
                    .collect();
                let len = issues.len();
                (Just(issues), prop::collection::vec(0..len, 0..3))
            })
            .prop_map(|(mut issues, repeats)| {
                let copies: Vec<TrackedIssue> =
                    repeats.into_iter().map(|at| issues[at].clone()).collect();
                issues.extend(copies);
                issues
            })
        })
    }

    /// The epic of `number`'s goal, found by following parents through the issues by hand, or
    /// `None` when it is in a loop or is itself a top issue.
    fn epic_by_hand(issues: &[TrackedIssue], number: &IssueRef) -> Option<IssueRef> {
        let first = |wanted: &IssueRef| issues.iter().find(|t| &t.issue == wanted);
        let mut at = number.clone();
        let mut seen = HashSet::new();
        loop {
            if !seen.insert(at.clone()) {
                return None;
            }
            let parent = match first(&at)?.relations.parent() {
                Some(parent) if parent != &at && first(parent).is_some() => parent.clone(),
                _ => return (&at != number).then_some(at),
            };
            at = parent;
        }
    }

    /// Each issue under `open` that can start, with `epic`, the goal it is in.
    fn startable(open: &OpenIssue, epic: &IssueRef, found: &mut Vec<(IssueRef, IssueRef)>) {
        for child in &open.children {
            if child.can_start() {
                found.push((epic.clone(), child.issue.clone()));
            }
            startable(child, epic, found);
        }
    }

    proptest! {
        #[test]
        fn every_issue_is_placed_exactly_once(issues in issue_sets()) {
            let goals = find(&issues);
            let placed = placed_issues(&goals);
            let unique: HashSet<IssueRef> = issues.iter().map(|t| t.issue.clone()).collect();
            prop_assert_eq!(placed.len(), unique.len());
            prop_assert_eq!(placed.into_iter().collect::<HashSet<_>>(), unique);
        }

        #[test]
        fn steps_left_counts_every_open_issue_under_the_epic_with_no_open_children(
            issues in issue_sets(),
        ) {
            let goals = find(&issues);
            for goal in &goals.goals {
                let has_child = |candidate: &IssueRef| {
                    issues.iter().any(|t| {
                        t.issue != *candidate && t.relations.parent() == Some(candidate)
                    })
                };
                let unique: HashSet<IssueRef> = issues.iter().map(|t| t.issue.clone()).collect();
                let by_hand = unique
                    .iter()
                    .filter(|candidate| epic_by_hand(&issues, candidate).as_ref() == Some(&goal.issue))
                    .filter(|candidate| !has_child(candidate))
                    .filter(|candidate| {
                        issues
                            .iter()
                            .find(|t| &t.issue == *candidate)
                            .is_some_and(|t| t.relations.open_sub_issues == 0)
                    })
                    .count();
                prop_assert_eq!(goal.steps_left() as usize, by_hand, "{:?}", goal);
            }
        }

        #[test]
        fn an_issue_that_can_start_has_no_open_blocker_on_it_or_above_it_below_the_top(
            issues in issue_sets(),
        ) {
            let goals = find(&issues);
            let first = |wanted: &IssueRef| issues.iter().find(|t| &t.issue == wanted).unwrap();
            let mut found = Vec::new();
            for goal in &goals.goals {
                startable(goal, &goal.issue, &mut found);
            }
            for (epic, issue) in found {
                let mut at = issue.clone();
                while at != epic {
                    let tracked = first(&at);
                    prop_assert_eq!(tracked.relations.open_blockers, 0, "{:?} under {:?}", issue, at);
                    at = tracked.relations.parent().unwrap().clone();
                }
                let epic = first(&epic);
                if let Some((_top, below_top)) = epic.relations.ancestors.split_last() {
                    prop_assert_eq!(epic.relations.open_blockers, 0, "{:?}", issue);
                    for ancestor in below_top {
                        if ancestor.state == IssueState::Open {
                            prop_assert_eq!(ancestor.open_blockers, 0, "{:?}", issue);
                        }
                    }
                }
            }
        }
    }
}
