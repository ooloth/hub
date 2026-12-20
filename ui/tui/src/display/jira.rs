//! How a Jira issue, and a project's group of issues in one status, read in the list.

use workflows::status::StatusItem;

use super::format::format_age_short;
use super::types::{GroupKey, LineParts, RowSeparator};

/// `Jira · In Review · Fix the login page PROJ-12`, with the issue's project as its source, and
/// the assignee after the key on an issue that is not mine, such as `PROJ-12 · Alice`, so a row
/// for someone else's issue never reads as one of mine.
pub(super) fn jira_line(issue: &domain::JiraIssue) -> LineParts {
    let (assignee, shown_assignee) = match &issue.assignee {
        domain::JiraAssignee::Me => ("me".to_string(), None),
        domain::JiraAssignee::Someone(name) => (name.clone(), Some(name.clone())),
        domain::JiraAssignee::Nobody => ("unassigned".to_string(), Some("unassigned".to_string())),
    };
    let secondary = std::iter::once(format!(" {}", issue.key))
        .chain(shown_assignee)
        .map(Into::into)
        .collect();
    let parent = match &issue.parent {
        Some(parent) => vec![parent.key.to_string(), parent.summary.clone()],
        None => vec![],
    };
    LineParts {
        separator: RowSeparator::Bullet,
        primary: vec![issue.summary.clone().into()],
        secondary,
        source: Some(issue.project().to_string()),
        search_only: [issue.issue_type.clone(), assignee]
            .into_iter()
            .chain(issue.priority.clone())
            .chain(issue.labels.iter().cloned())
            .chain(parent)
            .collect(),
        category: "Jira".to_string(),
        subcategory: Some(issue.status.name.clone()),
        age: format_age_short(issue.age),
    }
}

/// `Jira · Ready ▸ 92 issues`: the header of a project's group of issues in one status, which
/// counts the issues rather than repeating its first row's summary, because the group stands for
/// the status.
pub(super) fn jira_group_line(
    first: &domain::JiraIssue,
    issues: usize,
    expanded: bool,
) -> LineParts {
    let noun = if issues == 1 { "issue" } else { "issues" };
    LineParts {
        separator: RowSeparator::Toggle(expanded),
        primary: vec![format!("{issues} {noun}").into()],
        secondary: vec![],
        source: Some(first.project().to_string()),
        search_only: vec![],
        category: "Jira".to_string(),
        subcategory: Some(first.status.name.clone()),
        age: format_age_short(first.age),
    }
}

/// The group an issue folds into: none for an issue assigned to me, which stays a row of its
/// own, and one per project and status for everyone else's.
pub(super) fn jira_group_key(issue: &domain::JiraIssue) -> Option<GroupKey> {
    if issue.is_mine() {
        return None;
    }
    Some(GroupKey::new(format!(
        "jira · {} · {}",
        issue.project(),
        issue.status.name
    )))
}

/// Where an item sits in a Jira group. The variants are in the order the group shows them.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum PlaceInGroup {
    /// An issue with a due date: earliest first, then the team's order, then the key.
    Due(
        chrono::NaiveDate,
        domain::JiraTeamOrder,
        domain::JiraIssueKey,
    ),
    /// An issue with no due date: the team's order, then the key.
    Undated(domain::JiraTeamOrder, domain::JiraIssueKey),
    /// Anything that is not a Jira issue, which a Jira group never holds, last.
    NotJira,
}

/// Orders a group of Jira issues: those with a due date first, earliest first, then the rest, each
/// in the team's order ([`domain::JiraTeamOrder`]), with any issue missing from that order last, by
/// key.
pub(super) fn order_in_group(group: &mut [StatusItem]) {
    group.sort_by_cached_key(|item| match item {
        StatusItem::Jira(issue) => match issue.due {
            Some(due) => PlaceInGroup::Due(due, issue.team_order, issue.key.clone()),
            None => PlaceInGroup::Undated(issue.team_order, issue.key.clone()),
        },
        _ => PlaceInGroup::NotJira,
    });
}

#[cfg(test)]
mod tests {
    use domain::{JiraAssignee, JiraIssue, JiraTeamOrder};
    use rstest::rstest;
    use workflows::status::StatusItem;

    use crate::display::{build_unified, flat_row_line, flatten, DisplayItem, Filter, FlatRow};
    use crate::test_support::jira_issue;

    fn keys(group: &[StatusItem]) -> Vec<String> {
        group
            .iter()
            .map(|item| match item {
                StatusItem::Jira(issue) => issue.key.to_string(),
                _ => unreachable!("only Jira issues are built here"),
            })
            .collect()
    }

    fn with(key: &str, f: impl FnOnce(&mut JiraIssue)) -> StatusItem {
        let mut issue = jira_issue(key);
        f(&mut issue);
        StatusItem::Jira(issue)
    }

    #[test]
    fn a_group_follows_the_team_order_and_puts_unranked_issues_last_by_key() {
        let mut group = vec![
            with("PROJ-10", |i| i.team_order = JiraTeamOrder::Unranked),
            with("PROJ-3", |i| i.team_order = JiraTeamOrder::Ranked(1)),
            with("PROJ-9", |i| i.team_order = JiraTeamOrder::Unranked),
            with("PROJ-7", |i| i.team_order = JiraTeamOrder::Ranked(0)),
        ];

        super::order_in_group(&mut group);

        assert_eq!(keys(&group), ["PROJ-7", "PROJ-3", "PROJ-9", "PROJ-10"]);
    }

    #[test]
    fn issues_with_a_due_date_come_first_earliest_first_then_the_team_order() {
        let due = |day| chrono::NaiveDate::from_ymd_opt(2026, 12, day);
        let mut group = vec![
            with("PROJ-1", |i| i.team_order = JiraTeamOrder::Ranked(0)),
            with("PROJ-2", |i| {
                i.team_order = JiraTeamOrder::Ranked(5);
                i.due = due(20);
            }),
            with("PROJ-3", |i| {
                i.team_order = JiraTeamOrder::Ranked(9);
                i.due = due(10);
            }),
            with("PROJ-4", |i| {
                i.team_order = JiraTeamOrder::Ranked(1);
                i.due = due(20);
            }),
        ];

        super::order_in_group(&mut group);

        assert_eq!(
            keys_or_other(&group),
            ["PROJ-3", "PROJ-4", "PROJ-2", "PROJ-1"]
        );
    }

    #[test]
    fn something_other_than_a_jira_issue_in_a_jira_group_sorts_last_rather_than_crashing() {
        let mut group = vec![
            crate::test_support::linear_issue(),
            with("PROJ-2", |i| i.team_order = JiraTeamOrder::Ranked(1)),
            with("PROJ-1", |i| i.team_order = JiraTeamOrder::Ranked(0)),
        ];

        super::order_in_group(&mut group);

        assert_eq!(keys_or_other(&group), ["PROJ-1", "PROJ-2", "not Jira"]);
    }

    fn keys_or_other(group: &[StatusItem]) -> Vec<String> {
        group
            .iter()
            .map(|item| match item {
                StatusItem::Jira(issue) => issue.key.to_string(),
                _ => "not Jira".to_string(),
            })
            .collect()
    }

    #[test]
    fn a_jira_group_built_from_the_list_shows_its_issues_in_the_team_order() {
        let items = vec![
            with("PROJ-1", |i| i.team_order = JiraTeamOrder::Ranked(2)),
            with("PROJ-2", |i| i.team_order = JiraTeamOrder::Ranked(0)),
            with("PROJ-3", |i| i.team_order = JiraTeamOrder::Ranked(1)),
        ];

        let shown = build_unified(items, &Filter::default(), |_| None);

        let [DisplayItem::Group { children, .. }] = shown.as_slice() else {
            panic!("expected one group, got {shown:?}");
        };
        let items: Vec<StatusItem> = children
            .iter()
            .map(|child| match child {
                DisplayItem::Single(row) => row.item.clone(),
                DisplayItem::Group { .. } => unreachable!("a Jira group holds rows"),
            })
            .collect();
        assert_eq!(keys(&items), ["PROJ-2", "PROJ-3", "PROJ-1"]);
    }

    #[rstest]
    #[case::someone_elses(JiraAssignee::Someone("Alice".into()), " PROJ-4 · Alice")]
    #[case::nobodys(JiraAssignee::Nobody, " PROJ-4 · unassigned")]
    #[case::mine(JiraAssignee::Me, " PROJ-4")]
    fn a_row_shows_whose_issue_it_is_unless_it_is_mine(
        #[case] assignee: JiraAssignee,
        #[case] after_summary: &str,
    ) {
        let mut issue = jira_issue("PROJ-4");
        issue.assignee = assignee;

        let shown = super::jira_line(&issue).flat();

        assert_eq!(shown, format!("{}{after_summary}", issue.summary));
    }

    #[test]
    fn my_issue_is_a_row_of_its_own_and_others_fold_by_project_and_status() {
        let items = vec![
            with("PROJ-1", |i| i.assignee = JiraAssignee::Me),
            with("PROJ-2", |i| i.assignee = JiraAssignee::Nobody),
            with("PROJ-3", |i| {
                i.assignee = JiraAssignee::Someone("Alice".into());
            }),
            with("PROJ-4", |i| {
                i.assignee = JiraAssignee::Nobody;
                i.status.name = "To Scope".into();
            }),
        ];

        let shown = build_unified(items, &Filter::default(), |_| None);

        let shapes: Vec<String> = shown
            .iter()
            .map(|item| match item {
                DisplayItem::Single(crate::display::ListRow {
                    item: StatusItem::Jira(issue),
                    ..
                }) => issue.key.to_string(),
                DisplayItem::Group { children, .. } => format!("{} in a group", children.len()),
                DisplayItem::Single(_) => unreachable!("only Jira issues are built here"),
            })
            .collect();
        assert_eq!(shapes, ["PROJ-1", "2 in a group", "PROJ-4"]);
    }

    #[test]
    fn a_groups_header_names_its_status_and_counts_its_issues() {
        let items = vec![
            with("PROJ-2", |i| i.assignee = JiraAssignee::Nobody),
            with("PROJ-3", |i| i.assignee = JiraAssignee::Nobody),
        ];
        let shown = build_unified(items, &Filter::default(), |_| None);
        let rows = flatten(&shown, &std::collections::HashSet::new());

        let FlatRow::GroupHeader { .. } = &rows[0] else {
            panic!("expected a group header, got {:?}", rows[0]);
        };
        let header = flat_row_line(&rows[0]).all_text();
        assert!(header.contains("Jira"), "{header}");
        assert!(header.contains("Ready"), "{header}");
        assert!(header.contains("2 issues"), "{header}");
        assert!(header.contains("PROJ"), "{header}");
    }

    /// Each of these is a field a Jira row stores, found through `/`.
    #[rstest]
    #[case::key("proj-42")]
    #[case::summary("checkout")]
    #[case::status("in review")]
    #[case::issue_type("bug")]
    #[case::priority("highest")]
    #[case::assignee("alice")]
    #[case::label("payments")]
    #[case::parent_key("proj-1")]
    #[case::parent_summary("billing")]
    fn search_finds_a_jira_issue_by_each_field_it_stores(#[case] query: &str) {
        let target = with("PROJ-42", |i| {
            i.summary = "Checkout fails on retry".into();
            i.status.name = "In Review".into();
            i.issue_type = "Bug".into();
            i.priority = Some("Highest".into());
            i.assignee = JiraAssignee::Someone("Alice".into());
            i.labels = vec!["payments".into()];
            i.parent = Some(domain::JiraParent {
                key: domain::JiraIssueKey::parse("PROJ-1").unwrap(),
                summary: "Billing revamp".into(),
            });
        });
        let other = with("PROJ-5", |i| i.assignee = JiraAssignee::Me);
        let filter = Filter {
            query: Some(query.to_string()),
            ..Filter::default()
        };

        let shown = build_unified(vec![target, other], &filter, |_| None);

        let found: Vec<String> = shown
            .iter()
            .map(|item| match item {
                DisplayItem::Single(crate::display::ListRow {
                    item: StatusItem::Jira(issue),
                    ..
                }) => issue.key.to_string(),
                other => format!("{other:?}"),
            })
            .collect();
        assert_eq!(found, ["PROJ-42"]);
    }
}
