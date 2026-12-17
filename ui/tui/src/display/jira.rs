//! How a Jira issue, and a project's group of issues in one status, read in the list.

use workflows::status::StatusItem;

use super::format::format_age_short;
use super::types::{GroupKey, LineParts, RowSeparator};

/// `Jira · In Review  Fix the login page  PROJ-12`, with the issue's project as its source.
///
/// What the row does not show, `/` still matches: the issue's type, priority, assignee, labels,
/// and its parent's key and summary.
pub(super) fn jira_line(issue: &domain::JiraIssue) -> LineParts {
    let assignee = match &issue.assignee {
        domain::Assignee::Me => "me".to_string(),
        domain::Assignee::Someone(name) => name.clone(),
        domain::Assignee::Nobody => "unassigned".to_string(),
    };
    let parent = match &issue.parent {
        Some(parent) => vec![parent.key.to_string(), parent.summary.clone()],
        None => vec![],
    };
    LineParts {
        separator: RowSeparator::Bullet,
        primary: vec![issue.summary.clone().into()],
        secondary: vec![format!(" {}", issue.key).into()],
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

/// `Jira · Ready  92 issues  PROJ`: the header of a project's group of issues in one status,
/// named after the status rather than copied from its first row, because the group stands for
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
    match issue.assignee {
        domain::Assignee::Me => None,
        domain::Assignee::Someone(_) | domain::Assignee::Nobody => Some(GroupKey::new(format!(
            "jira · {} · {}",
            issue.project(),
            issue.status.name
        ))),
    }
}

/// Orders a group of Jira issues as the team ordered them: by priority, then the board's rank,
/// with any issue missing from that order last, by key.
pub(super) fn order_by_team(group: &mut [StatusItem]) {
    group.sort_by(|a, b| match (a, b) {
        (StatusItem::Jira(a), StatusItem::Jira(b)) => {
            (a.team_order, &a.key).cmp(&(b.team_order, &b.key))
        }
        _ => unreachable!("a Jira group holds only Jira issues, because its key names Jira"),
    });
}

#[cfg(test)]
mod tests {
    use domain::{Assignee, JiraIssue, TeamOrder};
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
            with("PROJ-10", |i| i.team_order = TeamOrder::Unranked),
            with("PROJ-3", |i| i.team_order = TeamOrder::Ranked(1)),
            with("PROJ-9", |i| i.team_order = TeamOrder::Unranked),
            with("PROJ-7", |i| i.team_order = TeamOrder::Ranked(0)),
        ];

        super::order_by_team(&mut group);

        assert_eq!(keys(&group), ["PROJ-7", "PROJ-3", "PROJ-9", "PROJ-10"]);
    }

    #[test]
    fn my_issue_is_a_row_of_its_own_and_others_fold_by_project_and_status() {
        let items = vec![
            with("PROJ-1", |i| i.assignee = Assignee::Me),
            with("PROJ-2", |i| i.assignee = Assignee::Nobody),
            with("PROJ-3", |i| i.assignee = Assignee::Someone("Alice".into())),
            with("PROJ-4", |i| {
                i.assignee = Assignee::Nobody;
                i.status.name = "To Scope".into();
            }),
        ];

        let shown = build_unified(items, &Filter::default(), |_| None);

        let shapes: Vec<String> = shown
            .iter()
            .map(|item| match item {
                DisplayItem::Single(StatusItem::Jira(issue)) => issue.key.to_string(),
                DisplayItem::Group { items, .. } => format!("{} in a group", items.len()),
                DisplayItem::Single(_) => unreachable!("only Jira issues are built here"),
            })
            .collect();
        assert_eq!(shapes, ["PROJ-1", "2 in a group", "PROJ-4"]);
    }

    #[test]
    fn a_groups_header_names_its_status_and_counts_its_issues() {
        let items = vec![
            with("PROJ-2", |i| i.assignee = Assignee::Nobody),
            with("PROJ-3", |i| i.assignee = Assignee::Nobody),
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
            i.assignee = Assignee::Someone("Alice".into());
            i.labels = vec!["payments".into()];
            i.parent = Some(domain::JiraParent {
                key: domain::JiraIssueKey::parse("PROJ-1").unwrap(),
                summary: "Billing revamp".into(),
            });
        });
        let other = with("PROJ-5", |i| i.assignee = Assignee::Me);
        let filter = Filter {
            query: Some(query.to_string()),
            ..Filter::default()
        };

        let shown = build_unified(vec![target, other], &filter, |_| None);

        let found: Vec<String> = shown
            .iter()
            .map(|item| match item {
                DisplayItem::Single(StatusItem::Jira(issue)) => issue.key.to_string(),
                other => format!("{other:?}"),
            })
            .collect();
        assert_eq!(found, ["PROJ-42"]);
    }
}
