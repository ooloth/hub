//! Every goal among a tracker's open issues, which steps in each can start now, and where each
//! issue goes in the list.

use std::collections::{HashMap, HashSet};

use super::{IssueRef, Parent, Relations};

/// What goals are built from: one open issue, its place among others, and whether it needs me.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrackedIssue {
    /// Which issue this is.
    pub issue: IssueRef,
    /// What the tracker says about its place among others.
    pub relations: Relations,
    /// Whether it ranks above Low, so it gets a row of its own.
    pub needs_me: bool,
}

/// Where every open issue goes: into a goal, onto a row of its own, or into no goal.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Goals {
    /// Each goal, in the order its epic arrived.
    pub goals: Vec<Goal>,
    /// Each issue that needs me and sits under a goal, pulled out of it with its open sub-issues.
    pub needs_me: Vec<NeedsMe>,
    /// Each issue under no goal, in the order it arrived.
    pub no_goal: Vec<IssueRef>,
}

/// An open issue whose open sub-issues hub can see, and that no other issue hub sees holds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Goal {
    /// The issue at the top of the goal.
    pub epic: IssueRef,
    /// How many open steps hub can see in the goal, those pulled onto rows of their own included.
    /// A parent whose open sub-issues all sit where hub doesn't read adds none.
    pub steps_left: u32,
    /// The epic's open sub-issues that stay under it, in the tracker's order.
    pub sub_issues: Vec<Part>,
}

/// One open issue under a goal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Part {
    /// An issue with no open sub-issues: a piece of work itself.
    Step {
        /// Which issue this is.
        issue: IssueRef,
        /// Whether nothing open blocks it or any parent between it and its epic.
        ready: bool,
    },
    /// An issue with open sub-issues. Its work is theirs, so it is never ready itself. Its open
    /// sub-issues can all sit where hub doesn't read, and then it holds none.
    Parent {
        /// Which issue this is.
        issue: IssueRef,
        /// Its open sub-issues that stay under it, in the tracker's order.
        sub_issues: Vec<Self>,
    },
}

impl Part {
    /// Which issue this part is.
    #[must_use]
    pub const fn issue(&self) -> &IssueRef {
        match self {
            Self::Step { issue, .. } | Self::Parent { issue, .. } => issue,
        }
    }
}

/// An issue that needs me, with its open sub-issues, shown on a row of its own.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NeedsMe {
    /// The issue and what stays under it.
    pub part: Part,
    /// The epic of the goal it was pulled out of.
    pub goal: IssueRef,
}

/// Every goal among `issues`, and where each issue goes.
///
/// An issue's parent counts only when it is among `issues`, so an issue whose parent is closed,
/// or in a repository hub doesn't read, starts a goal or sits in none. Sub-issues follow their
/// parent's `sub_issue_order`, and any it doesn't list follow in the order they arrived. An issue
/// no epic reaches through parent links, such as one in a loop of parents, is in no goal. An issue
/// listed twice is placed once, where its first listing puts it.
///
/// # Panics
/// Panics if the result places an issue twice or leaves one out, which only a bug here can cause.
#[must_use]
pub fn find(issues: &[TrackedIssue]) -> Goals {
    // A tracker read page by page can list an issue twice when issues open or close between
    // pages, so only the first listing counts.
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
        let epic = tracked.issue.clone();
        let mut pulled = Vec::new();
        // An epic's own blocker doesn't stop its steps, unless the epic has a parent hub can't
        // see: then it is a parent between its steps and their true epic, and its blocker counts.
        let clear = tracked.relations.parent.is_none() || tracked.relations.open_blockers == 0;
        let sub_issues = tree.parts_under(&epic, clear, &mut placed, &mut pulled);
        let steps_left = sub_issues.iter().chain(pulled.iter()).map(steps_in).sum();
        goals
            .needs_me
            .extend(pulled.into_iter().map(|part| NeedsMe {
                part,
                goal: epic.clone(),
            }));
        goals.goals.push(Goal {
            epic,
            steps_left,
            sub_issues,
        });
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
            let Some(Parent::Issue(parent)) = &tracked.relations.parent else {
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

    /// The parts under `issue`, pulling each issue that needs me into `pulled`.
    ///
    /// `clear` says whether nothing open blocks any parent between `issue` and its epic, the epic
    /// itself excepted. Each issue is visited once, recorded in `placed`, so the recursion is at
    /// most as deep as there are issues. GitHub nests sub-issues at most eight levels deep ("up to
    /// eight levels of nested sub-issues",
    /// <https://docs.github.com/en/issues/tracking-your-work-with-issues/using-issues/adding-sub-issues>,
    /// read 2026-12-20).
    fn parts_under(
        &self,
        issue: &IssueRef,
        clear: bool,
        placed: &mut HashSet<IssueRef>,
        pulled: &mut Vec<Part>,
    ) -> Vec<Part> {
        let mut parts = Vec::new();
        for kid in self.sub_issues_of(issue) {
            let Some(tracked) = self.issues.get(kid) else {
                unreachable!("{kid} is a sub-issue only because it is among the issues");
            };
            if !placed.insert(kid.clone()) {
                continue;
            }
            let part = self.part(tracked, clear, placed, pulled);
            if tracked.needs_me {
                pulled.push(part);
            } else {
                parts.push(part);
            }
        }
        parts
    }

    fn part(
        &self,
        tracked: &TrackedIssue,
        clear: bool,
        placed: &mut HashSet<IssueRef>,
        pulled: &mut Vec<Part>,
    ) -> Part {
        let unblocked = clear && tracked.relations.open_blockers == 0;
        if self.sub_issues_of(&tracked.issue).is_empty() && tracked.relations.open_sub_issues == 0 {
            return Part::Step {
                issue: tracked.issue.clone(),
                ready: unblocked,
            };
        }
        Part::Parent {
            issue: tracked.issue.clone(),
            sub_issues: self.parts_under(&tracked.issue, unblocked, placed, pulled),
        }
    }
}

/// How many steps `part` is or holds.
fn steps_in(part: &Part) -> u32 {
    match part {
        Part::Step { .. } => 1,
        Part::Parent { sub_issues, .. } => sub_issues.iter().map(steps_in).sum(),
    }
}

/// Every issue `goals` places, in no particular order.
fn placed_issues(goals: &Goals) -> Vec<IssueRef> {
    let mut placed = Vec::new();
    for goal in &goals.goals {
        placed.push(goal.epic.clone());
        collect(&goal.sub_issues, &mut placed);
    }
    for needs_me in &goals.needs_me {
        collect(std::slice::from_ref(&needs_me.part), &mut placed);
    }
    placed.extend(goals.no_goal.iter().cloned());
    placed
}

fn collect(parts: &[Part], placed: &mut Vec<IssueRef>) {
    for part in parts {
        placed.push(part.issue().clone());
        if let Part::Parent { sub_issues, .. } = part {
            collect(sub_issues, placed);
        }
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
    use crate::pr::RepoSlug;

    fn hub(number: u64) -> IssueRef {
        IssueRef::GitHub {
            repo: RepoSlug::new("ooloth", "hub"),
            number,
        }
    }

    /// Issue `number`, under `parent` when it has one, with nothing else set.
    fn issue(number: u64, parent: Option<u64>) -> TrackedIssue {
        TrackedIssue {
            issue: hub(number),
            relations: Relations {
                parent: parent.map(|p| Parent::Issue(hub(p))),
                ..Relations::default()
            },
            needs_me: false,
        }
    }

    fn blocked(mut tracked: TrackedIssue) -> TrackedIssue {
        tracked.relations.open_blockers = 1;
        tracked
    }

    fn mine(mut tracked: TrackedIssue) -> TrackedIssue {
        tracked.needs_me = true;
        tracked
    }

    fn ordered(mut tracked: TrackedIssue, order: &[u64]) -> TrackedIssue {
        tracked.relations.sub_issue_order = order.iter().copied().map(hub).collect();
        tracked
    }

    fn step(number: u64, ready: bool) -> Part {
        Part::Step {
            issue: hub(number),
            ready,
        }
    }

    fn parent(number: u64, sub_issues: Vec<Part>) -> Part {
        Part::Parent {
            issue: hub(number),
            sub_issues,
        }
    }

    fn only_goal(issues: &[TrackedIssue]) -> Goal {
        let goals = find(issues);
        assert_eq!(goals.goals.len(), 1, "{goals:?}");
        goals.goals.into_iter().next().unwrap()
    }

    // ── ready ─────────────────────────────────────────────────────────────────

    /// Epic 1 holds task 2, which holds subtask 3. `blocked` lists which of 1, 2 and 3 have an
    /// open blocker.
    #[rstest]
    #[case::nothing_blocked(&[], true)]
    #[case::the_step_blocked(&[3], false)]
    #[case::its_parent_blocked(&[2], false)]
    #[case::both_blocked(&[2, 3], false)]
    #[case::only_the_epic_blocked(&[1], true)]
    fn a_step_is_ready_only_when_it_and_every_parent_below_the_epic_are_unblocked(
        #[case] blocked_issues: &[u64],
        #[case] ready: bool,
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
        assert_eq!(
            only_goal(&issues).sub_issues,
            vec![parent(2, vec![step(3, ready)])]
        );
    }

    #[test]
    fn a_task_with_open_subtasks_is_a_parent_never_a_step() {
        let goal = only_goal(&[issue(1, None), issue(2, Some(1)), issue(3, Some(2))]);
        assert!(
            matches!(goal.sub_issues[0], Part::Parent { .. }),
            "{goal:?}"
        );
    }

    #[test]
    fn an_issue_whose_open_sub_issues_hub_cannot_see_is_a_parent_holding_none() {
        let mut task = issue(2, Some(1));
        task.relations.open_sub_issues = 3;
        let goal = only_goal(&[issue(1, None), task]);
        assert_eq!(goal.sub_issues, vec![parent(2, vec![])]);
        assert_eq!(goal.steps_left, 0);
    }

    // ── order ─────────────────────────────────────────────────────────────────

    /// Epic 1's sub-issues 2, 3 and 4 arrive in that order, and its order lists `order`.
    #[rstest]
    #[case::no_order_keeps_arrival(&[], &[2, 3, 4])]
    #[case::full_order_wins(&[4, 2, 3], &[4, 2, 3])]
    #[case::unlisted_follow_in_arrival_order(&[3], &[3, 2, 4])]
    #[case::closed_and_unknown_entries_are_skipped(&[9, 4, 8], &[4, 2, 3])]
    fn sub_issues_follow_the_trackers_order_then_arrival(
        #[case] order: &[u64],
        #[case] expected: &[u64],
    ) {
        let goal = only_goal(&[
            ordered(issue(1, None), order),
            issue(2, Some(1)),
            issue(3, Some(1)),
            issue(4, Some(1)),
        ]);
        let numbers: Vec<IssueRef> = goal.sub_issues.iter().map(|p| p.issue().clone()).collect();
        let expected: Vec<IssueRef> = expected.iter().copied().map(hub).collect();
        assert_eq!(numbers, expected);
    }

    // ── placement ─────────────────────────────────────────────────────────────

    #[test]
    fn an_issue_that_needs_me_leaves_its_goal_with_its_sub_issues_and_names_its_epic() {
        let goals = find(&[
            issue(1, None),
            mine(issue(2, Some(1))),
            issue(3, Some(2)),
            issue(4, Some(1)),
        ]);
        assert_eq!(
            goals.needs_me,
            vec![NeedsMe {
                part: parent(2, vec![step(3, true)]),
                goal: hub(1),
            }]
        );
        assert_eq!(goals.goals[0].sub_issues, vec![step(4, true)]);
        assert_eq!(goals.goals[0].steps_left, 2);
    }

    #[test]
    fn an_epic_that_needs_me_stays_the_goals_epic() {
        let goals = find(&[mine(issue(1, None)), issue(2, Some(1))]);
        assert_eq!(goals.goals[0].epic, hub(1));
        assert_eq!(goals.needs_me, vec![]);
    }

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

    /// #3's parent sits where hub doesn't read, so #3 heads its goal, but it is not the true top:
    /// its own blocker still stops the steps under it.
    #[test]
    fn an_epic_whose_parent_hub_cannot_see_still_blocks_its_steps() {
        let goal = only_goal(&[blocked(issue(3, Some(99))), issue(4, Some(3))]);
        assert_eq!(goal.epic, hub(3));
        assert_eq!(goal.sub_issues, vec![step(4, false)]);
    }

    #[test]
    fn an_issue_listed_twice_is_placed_once() {
        let goals = find(&[issue(1, None), issue(2, Some(1)), issue(2, Some(1))]);
        assert_eq!(goals.goals[0].sub_issues, vec![step(2, true)]);
        assert_eq!(goals.no_goal, vec![]);
    }

    #[test]
    fn an_issue_with_no_open_sub_issues_hub_sees_is_in_no_goal() {
        assert_eq!(find(&[issue(1, None)]).no_goal, vec![hub(1)]);
    }

    // ── any set of issues ─────────────────────────────────────────────────────

    /// Up to 24 issues numbered from 1, each under no parent, an issue among them (itself
    /// included, so loops arise), or one hub can't see, with a few listed twice. Parents are
    /// drawn from a small range so trees grow deep.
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
                    any::<bool>(),
                    prop::collection::vec(1..=count, 0..4),
                ),
                usize::try_from(count).unwrap(),
            )
            .prop_flat_map(move |shapes| {
                let issues: Vec<TrackedIssue> = shapes
                    .into_iter()
                    .zip(1_u64..)
                    .map(
                        |((parent, blockers, hidden, needs_me, order), number)| TrackedIssue {
                            issue: hub(number),
                            relations: Relations {
                                parent: parent.map(|p| Parent::Issue(hub(p))),
                                open_sub_issues: hidden,
                                open_blockers: blockers,
                                sub_issue_order: order.into_iter().map(hub).collect(),
                            },
                            needs_me,
                        },
                    )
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
    /// `None` when it is in a loop or its top issue holds nothing.
    fn epic_by_hand(issues: &[TrackedIssue], number: &IssueRef) -> Option<IssueRef> {
        let first = |wanted: &IssueRef| issues.iter().find(|t| &t.issue == wanted);
        let mut at = number.clone();
        let mut seen = HashSet::new();
        loop {
            if !seen.insert(at.clone()) {
                return None;
            }
            let parent = match &first(&at)?.relations.parent {
                Some(Parent::Issue(parent)) if parent != &at && first(parent).is_some() => {
                    parent.clone()
                }
                _ => return (&at != number).then_some(at),
            };
            at = parent;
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
        fn steps_left_counts_every_open_step_under_the_epic(issues in issue_sets()) {
            let goals = find(&issues);
            for goal in &goals.goals {
                let has_sub_issue = |candidate: &IssueRef| {
                    issues.iter().any(|t| {
                        t.issue != *candidate
                            && t.relations.parent == Some(Parent::Issue(candidate.clone()))
                    })
                };
                let unique: HashSet<IssueRef> = issues.iter().map(|t| t.issue.clone()).collect();
                let by_hand = unique
                    .iter()
                    .filter(|candidate| epic_by_hand(&issues, candidate).as_ref() == Some(&goal.epic))
                    .filter(|candidate| !has_sub_issue(candidate))
                    .filter(|candidate| {
                        issues
                            .iter()
                            .find(|t| &t.issue == *candidate)
                            .is_some_and(|t| t.relations.open_sub_issues == 0)
                    })
                    .count();
                prop_assert_eq!(goal.steps_left as usize, by_hand, "{:?}", goal);
            }
        }
    }
}
