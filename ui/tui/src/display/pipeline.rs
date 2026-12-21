use std::collections::{HashMap, HashSet};

use domain::goals::{Attention, Goal, Goals, IssueRef, Part, PulledOut, TrackedIssue};
use workflows::status::StatusItem;

use super::format::{group_key, item_category, item_urgency, searched_text};
use super::types::{
    DisplayItem, Filter, FlatRow, GoalMark, GoalRow, GroupKey, ListRow, Nesting, QueryTerms,
};

pub(crate) fn flatten(items: &[DisplayItem], expanded: &HashSet<GroupKey>) -> Vec<FlatRow> {
    let mut rows = Vec::new();
    for item in items {
        push_rows(item, None, 0, false, expanded, &mut rows);
    }
    rows
}

/// `item`'s rows, at `depth` inside the group `parent` heads, and the rows of each expanded group.
fn push_rows(
    item: &DisplayItem,
    parent: Option<&GroupKey>,
    depth: usize,
    is_last: bool,
    expanded: &HashSet<GroupKey>,
    rows: &mut Vec<FlatRow>,
) {
    match item {
        DisplayItem::Single(row) => rows.push(match parent {
            None => FlatRow::Single(row.clone()),
            Some(parent) => FlatRow::GroupChild {
                parent_key: parent.clone(),
                depth,
                item: row.clone(),
                is_last,
            },
        }),
        DisplayItem::Group {
            label,
            head,
            children,
        } => {
            let Some(first_item) = first_signal(item) else {
                return;
            };
            let is_expanded = expanded.contains(label);
            rows.push(FlatRow::GroupHeader {
                key: label.clone(),
                parent_key: parent.cloned(),
                depth,
                is_last,
                count: item.nested_rows(),
                urgency: item_urgency(&first_item),
                expanded: is_expanded,
                first_item,
                head: head.clone(),
            });
            if is_expanded {
                let last = children.len().saturating_sub(1);
                for (at, child) in children.iter().enumerate() {
                    push_rows(child, Some(label), depth + 1, at == last, expanded, rows);
                }
            }
        }
    }
}

/// The signal a group's header takes its look from: its head, else its first row's.
fn first_signal(item: &DisplayItem) -> Option<StatusItem> {
    match item {
        DisplayItem::Single(row)
        | DisplayItem::Group {
            head: Some(row), ..
        } => Some(row.item.clone()),
        DisplayItem::Group {
            head: None,
            children,
            ..
        } => children.first().and_then(first_signal),
    }
}

/// `items` as rows, each in the group its [`group_key`] names, the groups where their first item
/// was. Tests build lists with it; the list itself comes from [`build_unified`].
#[cfg(test)]
pub(crate) fn aggregate(items: Vec<StatusItem>) -> Vec<DisplayItem> {
    let keyed = items.into_iter().map(|item| {
        let key = group_key(&item);
        Unit::Item(item, key)
    });
    group_units(keyed.collect())
}

/// One entry of the list before grouping: a goal or a pulled-out issue already built, or a signal
/// with the group it joins, if any.
enum Unit {
    Built(DisplayItem),
    Item(StatusItem, Option<GroupKey>),
}

/// Where a top-level entry of the list goes while its group's members are still arriving.
enum Slot {
    /// A goal, a pulled-out issue or a signal in no group, already built.
    Built(DisplayItem),
    /// The group this key names, built once every member has arrived.
    Group(GroupKey),
}

/// `units` with each keyed signal gathered into its group where the group's first signal was, and
/// a group of one shown as a row of its own.
fn group_units(units: Vec<Unit>) -> Vec<DisplayItem> {
    let mut slots: Vec<Slot> = Vec::new();
    let mut members: HashMap<GroupKey, Vec<StatusItem>> = HashMap::new();
    for unit in units {
        match unit {
            Unit::Built(item) => slots.push(Slot::Built(item)),
            Unit::Item(item, None) => slots.push(Slot::Built(DisplayItem::single(item))),
            Unit::Item(item, Some(key)) => match members.get_mut(&key) {
                Some(group) => group.push(item),
                None => {
                    let _ = members.insert(key.clone(), vec![item]);
                    slots.push(Slot::Group(key));
                }
            },
        }
    }
    slots
        .into_iter()
        .map(|slot| match slot {
            Slot::Built(item) => item,
            Slot::Group(label) => {
                let Some(mut items) = members.remove(&label) else {
                    unreachable!("{label:?} has a slot only because its first member arrived");
                };
                match items.first() {
                    Some(StatusItem::Security(_)) => super::security::order_by_severity(&mut items),
                    Some(StatusItem::Jira(_)) => super::jira::order_in_group(&mut items),
                    _ => {}
                }
                match items.len() {
                    1 => DisplayItem::single(items.remove(0)),
                    _ => DisplayItem::group(label, items),
                }
            }
        })
        .collect()
}

/// The items the list shows under `filter`, ranked and grouped. A search matches what each row
/// shows, so `review_text` gives a pull request's review state, which its row shows in place of
/// the turn reason.
///
/// Goals are found among every issue before the filter runs, so a step that matches still shows
/// under its epic: a goal keeps each row that matches with the rows above it that lead to it, and
/// everything under an epic that matches. Every other signal is filtered before it joins a group,
/// so a group ranks by the rows it keeps.
pub(crate) fn build_unified(
    items: Vec<StatusItem>,
    filter: &Filter,
    review_text: impl Fn(&domain::PullRequest) -> Option<String>,
) -> Vec<DisplayItem> {
    let matches = |row: &ListRow, nesting: Nesting| row_matches(filter, row, nesting, &review_text);
    let units = units(items)
        .into_iter()
        .filter_map(|unit| match unit {
            Unit::Built(item) => prune(item, Nesting::NotUnderGoal, &matches).map(Unit::Built),
            Unit::Item(item, key) => {
                let row = ListRow { item, mark: None };
                matches(&row, Nesting::NotUnderGoal).then_some(Unit::Item(row.item, key))
            }
        })
        .collect();
    group_units(units)
}

/// `items` ranked by urgency, each issue as the goal or pulled-out row it heads, or as a signal
/// with the group it joins. An issue inside a goal is its goal's to show.
fn units(items: Vec<StatusItem>) -> Vec<Unit> {
    let placement = Placement::of(&items);
    let mut sorted = items;
    sorted.sort_by_key(item_urgency);
    sorted
        .into_iter()
        .filter_map(|item| {
            let StatusItem::Issue(issue) = &item else {
                let key = group_key(&item);
                return Some(Unit::Item(item, key));
            };
            match placement.of_issue(&issue.issue_ref()) {
                Place::Epic(at) => {
                    let Some(goal) = placement.goals.goals.get(*at) else {
                        unreachable!("an epic's place is its goal's position among the goals");
                    };
                    Some(Unit::Built(placement.goal_item(goal)))
                }
                Place::PulledOut(at) => {
                    let Some(pulled_out) = placement.goals.pulled_out.get(*at) else {
                        unreachable!("a pulled-out issue's place is its position among them");
                    };
                    Some(Unit::Built(placement.pulled_out_item(pulled_out)))
                }
                Place::InsideGoal => None,
                Place::NoGoal => {
                    let key = match issue.urgency {
                        domain::Urgency::Low => {
                            Some(GroupKey::new(format!("Issues · {}", issue.repo)))
                        }
                        _ => None,
                    };
                    Some(Unit::Item(item, key))
                }
            }
        })
        .collect()
}

/// Whether `row` shows under `filter`: in its category, and holding every term of its search.
fn row_matches(
    filter: &Filter,
    row: &ListRow,
    nesting: Nesting,
    review_text: &impl Fn(&domain::PullRequest) -> Option<String>,
) -> bool {
    if let Some(cat) = filter.category {
        if item_category(&row.item) != cat {
            return false;
        }
    }
    if let Some(q) = &filter.query {
        let terms = QueryTerms::parse(q);
        let text = searched_text(row, nesting, review_text).to_lowercase();
        if !terms.matches(&text) {
            return false;
        }
    }
    true
}

/// `item` with only the rows `matches` keeps, and the rows above them, or `None` when it keeps
/// none. A group whose head matches keeps everything under it. A group with no head left holding
/// one row shows that row on its own.
fn prune(
    item: DisplayItem,
    nesting: Nesting,
    matches: &impl Fn(&ListRow, Nesting) -> bool,
) -> Option<DisplayItem> {
    match item {
        DisplayItem::Single(row) => matches(&row, nesting).then_some(DisplayItem::Single(row)),
        DisplayItem::Group {
            label,
            head: Some(head),
            children,
        } if matches(&head, nesting) => Some(DisplayItem::Group {
            label,
            head: Some(head),
            children,
        }),
        DisplayItem::Group {
            label,
            head,
            children,
        } => {
            let below = match head.as_ref().and_then(|head| head.mark.as_ref()) {
                Some(GoalMark::Epic(_)) => Nesting::UnderGoal,
                Some(GoalMark::Ready | GoalMark::InGoal { .. }) | None => nesting,
            };
            let mut kept: Vec<DisplayItem> = children
                .into_iter()
                .filter_map(|child| prune(child, below, matches))
                .collect();
            match (kept.len(), &head) {
                (0, _) => None,
                (1, None) => Some(kept.remove(0)),
                _ => Some(DisplayItem::Group {
                    label,
                    head,
                    children: kept,
                }),
            }
        }
    }
}

/// Where an issue goes in the list.
enum Place {
    /// It heads the goal at this position in [`Goals::goals`].
    Epic(usize),
    /// It needs me and heads the row at this position in [`Goals::pulled_out`].
    PulledOut(usize),
    /// It shows under a goal or a pulled-out issue, which places it.
    InsideGoal,
    /// It is in no goal.
    NoGoal,
}

/// The goals among the list's issues, and each issue's signal to show them with.
struct Placement {
    goals: Goals,
    places: HashMap<IssueRef, Place>,
    issues: HashMap<IssueRef, StatusItem>,
}

impl Placement {
    fn of(items: &[StatusItem]) -> Self {
        let tracked: Vec<TrackedIssue> = items
            .iter()
            .filter_map(|item| match item {
                StatusItem::Issue(issue) => Some(TrackedIssue {
                    issue: issue.issue_ref(),
                    relations: issue.relations.clone(),
                    attention: match issue.urgency {
                        domain::Urgency::Low => Attention::CanWait,
                        _ => Attention::NeedsMe,
                    },
                }),
                _ => None,
            })
            .collect();
        let goals = domain::goals::find(&tracked);
        let mut places = HashMap::new();
        for (at, goal) in goals.goals.iter().enumerate() {
            let _ = places.insert(goal.epic.clone(), Place::Epic(at));
            mark_inside(&goal.sub_issues, &mut places);
        }
        for (at, pulled_out) in goals.pulled_out.iter().enumerate() {
            let _ = places.insert(pulled_out.part.issue().clone(), Place::PulledOut(at));
            if let Part::Parent { sub_issues, .. } = &pulled_out.part {
                mark_inside(sub_issues, &mut places);
            }
        }
        let issues = items
            .iter()
            .filter_map(|item| match item {
                StatusItem::Issue(issue) => Some((issue.issue_ref(), item.clone())),
                _ => None,
            })
            .collect();
        Self {
            goals,
            places,
            issues,
        }
    }

    fn of_issue(&self, issue: &IssueRef) -> &Place {
        self.places.get(issue).unwrap_or(&Place::NoGoal)
    }

    fn row(&self, issue: &IssueRef, mark: Option<GoalMark>) -> ListRow {
        let item = self
            .issues
            .get(issue)
            .unwrap_or_else(|| unreachable!("goals hold only the issues they were found among"))
            .clone();
        ListRow { item, mark }
    }

    /// `goal` as a group headed by its epic, or as the epic's row alone when every open issue
    /// under it was pulled onto a row of its own, so no group opens onto nothing.
    fn goal_item(&self, goal: &Goal) -> DisplayItem {
        let Goal {
            epic, sub_issues, ..
        } = goal;
        let mark = || Some(GoalMark::Epic(Box::new(self.goal_row(goal))));
        if sub_issues.is_empty() {
            return DisplayItem::Single(self.row(epic, mark()));
        }
        DisplayItem::Group {
            label: goal_key(epic),
            head: Some(self.row(epic, mark())),
            children: sub_issues
                .iter()
                .map(|part| self.part_item(part, None))
                .collect(),
        }
    }

    /// `goal` as its row shows it, with the open issues pulled out of it.
    fn goal_row(&self, goal: &Goal) -> GoalRow {
        GoalRow {
            goal: goal.clone(),
            pulled_out: self
                .goals
                .pulled_out
                .iter()
                .filter(|pulled_out| pulled_out.goal == goal.epic)
                .map(|pulled_out| pulled_out.part.clone())
                .collect(),
        }
    }

    fn pulled_out_item(&self, pulled_out: &PulledOut) -> DisplayItem {
        let PulledOut { part, goal } = pulled_out;
        let title = match self.row(goal, None).item {
            StatusItem::Issue(epic) => epic.title,
            _ => unreachable!("goals hold only issues"),
        };
        let ready = matches!(part, Part::Step { ready: true, .. });
        self.part_item(
            part,
            Some(GoalMark::InGoal {
                goal: goal.clone(),
                title,
                ready,
            }),
        )
    }

    /// `part` as a row, or as a group when it holds open sub-issues, marked `mark`, or as ready
    /// when it is a ready step and has no other mark. A pulled-out row's mark carries its own
    /// readiness.
    fn part_item(&self, part: &Part, mark: Option<GoalMark>) -> DisplayItem {
        match part {
            Part::Step { issue, ready } => {
                let mark = mark.or_else(|| ready.then_some(GoalMark::Ready));
                DisplayItem::Single(self.row(issue, mark))
            }
            Part::Parent { issue, sub_issues } if sub_issues.is_empty() => {
                DisplayItem::Single(self.row(issue, mark))
            }
            Part::Parent { issue, sub_issues } => DisplayItem::Group {
                label: goal_key(issue),
                head: Some(self.row(issue, mark)),
                children: sub_issues
                    .iter()
                    .map(|sub| self.part_item(sub, None))
                    .collect(),
            },
        }
    }
}

fn mark_inside(parts: &[Part], places: &mut HashMap<IssueRef, Place>) {
    for part in parts {
        let _ = places.insert(part.issue().clone(), Place::InsideGoal);
        if let Part::Parent { sub_issues, .. } = part {
            mark_inside(sub_issues, places);
        }
    }
}

/// The key a group headed by `issue` is expanded and collapsed by.
fn goal_key(issue: &IssueRef) -> GroupKey {
    GroupKey::new(format!("goal · {issue}"))
}
