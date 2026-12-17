//! How the three searches' answers become issues.

use std::collections::{HashMap, HashSet};

use anyhow::{bail, Context, Result};
use chrono::{DateTime, NaiveDate, Utc};
use domain::{
    JiraAssignee, JiraCategoryKey, JiraIssue, JiraIssueKey, JiraParent, JiraProjectKey, JiraSite,
    JiraStatus, JiraTeamOrder,
};

use super::wire::WireIssue;

/// One project's issues, and the faults the read recovered from on the way.
#[derive(Debug)]
pub struct ProjectIssues {
    /// Every issue in the project that is not done.
    pub issues: Vec<JiraIssue>,
    /// What the read set aside or could not place, which the daemon's pass line prints.
    pub recovered: Recovered,
}

/// What a read set aside or could not place.
///
/// Each count is a fault the read recovered from without failing the project. An issue counted in
/// `missing_from_details` is not shown until a later refresh reads it.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Recovered {
    /// Issues the details search returned more than once, kept once.
    pub duplicates: usize,
    /// Done issues the details search returned, left out.
    pub done: usize,
    /// Keys the team-order search had that the details search did not.
    pub missing_from_details: usize,
    /// Issues with no place in the team's order.
    pub unranked: usize,
}

/// What an issue becomes: shown, or left out because it is done.
enum Joined {
    Shown(Box<JiraIssue>),
    Done,
}

/// The three searches' answers, joined into issues.
pub(super) fn join(
    site: &JiraSite,
    project: &JiraProjectKey,
    details: Vec<WireIssue>,
    team_order: &[String],
    mine: &HashSet<String>,
    now: DateTime<Utc>,
) -> Result<ProjectIssues> {
    let mut positions: HashMap<&str, u32> = HashMap::new();
    for (position, key) in (0..).zip(team_order) {
        let _ = positions.entry(key.as_str()).or_insert(position);
    }
    let mut recovered = Recovered::default();
    let mut seen: HashSet<String> = HashSet::new();
    let mut issues = Vec::new();
    for issue in details {
        if !seen.insert(issue.key.clone()) {
            recovered.duplicates += 1;
            continue;
        }
        let place = match positions.get(issue.key.as_str()) {
            Some(position) => JiraTeamOrder::Ranked(*position),
            None => JiraTeamOrder::Unranked,
        };
        let assignee_is_me = mine.contains(&issue.key);
        let key = issue.key.clone();
        match to_domain(site, project, issue, place, assignee_is_me, now)
            .with_context(|| format!("issue {key} is not what hub reads"))?
        {
            Joined::Shown(issue) => {
                if issue.team_order == JiraTeamOrder::Unranked {
                    recovered.unranked += 1;
                }
                issues.push(*issue);
            }
            Joined::Done => recovered.done += 1,
        }
    }
    recovered.missing_from_details = positions.keys().filter(|key| !seen.contains(**key)).count();
    Ok(ProjectIssues { issues, recovered })
}

fn to_domain(
    site: &JiraSite,
    project: &JiraProjectKey,
    issue: WireIssue,
    team_order: JiraTeamOrder,
    assignee_is_me: bool,
    now: DateTime<Utc>,
) -> Result<Joined> {
    let key = JiraIssueKey::parse(&issue.key).map_err(anyhow::Error::msg)?;
    if key.project() != project {
        bail!("it belongs to {}, not {project}", key.project());
    }
    let fields = issue.fields;
    let category = match JiraCategoryKey::parse(&fields.status.status_category.key)
        .map_err(anyhow::Error::msg)?
    {
        JiraCategoryKey::Done => return Ok(Joined::Done),
        JiraCategoryKey::NotDone(category) => category,
    };
    let created = DateTime::parse_from_str(&fields.created, "%Y-%m-%dT%H:%M:%S%.f%z")
        .with_context(|| format!("its created time {:?} is unreadable", fields.created))?
        .with_timezone(&Utc);
    let due = match &fields.duedate {
        Some(raw) => Some(
            NaiveDate::parse_from_str(raw, "%Y-%m-%d")
                .with_context(|| format!("its due date {raw:?} is unreadable"))?,
        ),
        None => None,
    };
    let parent = match fields.parent {
        Some(parent) => Some(JiraParent {
            key: JiraIssueKey::parse(&parent.key).map_err(anyhow::Error::msg)?,
            summary: parent.fields.summary,
        }),
        None => None,
    };
    let assignee = match (assignee_is_me, fields.assignee) {
        (true, _) => JiraAssignee::Me,
        (false, Some(user)) => JiraAssignee::Someone(user.display_name),
        (false, None) => JiraAssignee::Nobody,
    };
    Ok(Joined::Shown(Box::new(JiraIssue {
        url: site.browse_url(&key),
        key,
        summary: fields.summary,
        status: JiraStatus {
            name: fields.status.name,
            category,
        },
        issue_type: fields.issuetype.name,
        priority: fields.priority.map(|priority| priority.name),
        labels: fields.labels,
        parent,
        due,
        age: (now - created).max(chrono::Duration::zero()),
        assignee,
        team_order,
    })))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rstest::rstest;
    use serde_json::{json, Value};

    use super::super::wire::WirePage;

    fn site() -> JiraSite {
        JiraSite::parse("example.atlassian.net").unwrap()
    }

    fn project() -> JiraProjectKey {
        JiraProjectKey::parse("PROJ").unwrap()
    }

    fn now() -> DateTime<Utc> {
        DateTime::parse_from_rfc3339("2026-12-01T00:00:00Z")
            .unwrap()
            .with_timezone(&Utc)
    }

    fn wire_issue(key: &str, category: &str, assignee: Option<&str>) -> Value {
        json!({
            "key": key,
            "fields": {
                "summary": format!("Summary of {key}"),
                "status": { "name": "Ready", "statusCategory": { "key": category } },
                "issuetype": { "name": "Task" },
                "priority": { "name": "Medium" },
                "labels": [],
                "parent": null,
                "duedate": null,
                "created": "2026-11-28T00:00:00.000+0000",
                "assignee": assignee.map(|name| json!({ "displayName": name })),
            }
        })
    }

    fn details(issues: &[Value]) -> Vec<WireIssue> {
        issues
            .iter()
            .map(|issue| serde_json::from_value(issue.clone()).unwrap())
            .collect()
    }

    fn joined(issues: &[Value], team_order: &[&str], mine: &[&str]) -> Result<ProjectIssues> {
        let team_order: Vec<String> = team_order.iter().map(|key| (*key).to_string()).collect();
        let mine: HashSet<String> = mine.iter().map(|key| (*key).to_string()).collect();
        join(
            &site(),
            &project(),
            details(issues),
            &team_order,
            &mine,
            now(),
        )
    }

    fn keys(read: &ProjectIssues) -> Vec<String> {
        read.issues
            .iter()
            .map(|issue| issue.key.to_string())
            .collect()
    }

    #[test]
    fn an_issue_in_my_search_is_mine_and_others_are_someones_or_nobodys() {
        let read = joined(
            &[
                wire_issue("PROJ-1", "new", Some("Me Myself")),
                wire_issue("PROJ-2", "new", Some("Alice")),
                wire_issue("PROJ-3", "new", None),
            ],
            &[],
            &["PROJ-1"],
        )
        .unwrap();

        let assignees: Vec<JiraAssignee> = read
            .issues
            .into_iter()
            .map(|issue| issue.assignee)
            .collect();
        assert_eq!(
            assignees,
            [
                JiraAssignee::Me,
                JiraAssignee::Someone("Alice".into()),
                JiraAssignee::Nobody
            ]
        );
    }

    #[test]
    fn each_issue_takes_its_place_in_the_team_order_and_a_missing_one_is_unranked() {
        let read = joined(
            &[
                wire_issue("PROJ-1", "new", None),
                wire_issue("PROJ-2", "new", None),
                wire_issue("PROJ-3", "new", None),
            ],
            &["PROJ-3", "PROJ-1", "PROJ-1"],
            &[],
        )
        .unwrap();

        let orders: Vec<JiraTeamOrder> = read.issues.iter().map(|issue| issue.team_order).collect();
        assert_eq!(
            orders,
            [
                JiraTeamOrder::Ranked(1),
                JiraTeamOrder::Unranked,
                JiraTeamOrder::Ranked(0)
            ]
        );
        assert_eq!(read.recovered.unranked, 1);
    }

    #[test]
    fn an_issue_returned_twice_is_kept_once_and_counted() {
        let read = joined(
            &[
                wire_issue("PROJ-1", "new", None),
                wire_issue("PROJ-2", "new", None),
                wire_issue("PROJ-1", "new", None),
            ],
            &["PROJ-1", "PROJ-2"],
            &[],
        )
        .unwrap();

        assert_eq!(keys(&read), ["PROJ-1", "PROJ-2"]);
        assert_eq!(read.recovered.duplicates, 1);
    }

    #[test]
    fn a_done_issue_is_left_out_and_the_rest_of_the_project_stays() {
        let read = joined(
            &[
                wire_issue("PROJ-1", "new", None),
                wire_issue("PROJ-2", "done", None),
                wire_issue("PROJ-3", "indeterminate", None),
            ],
            &["PROJ-1", "PROJ-2", "PROJ-3"],
            &[],
        )
        .unwrap();

        assert_eq!(keys(&read), ["PROJ-1", "PROJ-3"]);
        assert_eq!(read.recovered.done, 1);
    }

    #[test]
    fn a_key_the_team_order_has_and_the_details_lack_is_counted() {
        let read = joined(
            &[wire_issue("PROJ-1", "new", None)],
            &["PROJ-9", "PROJ-1"],
            &[],
        )
        .unwrap();

        assert_eq!(
            read.recovered,
            Recovered {
                missing_from_details: 1,
                ..Recovered::default()
            }
        );
    }

    #[test]
    fn a_read_with_nothing_to_recover_from_counts_nothing() {
        let read = joined(&[wire_issue("PROJ-1", "new", None)], &["PROJ-1"], &[]).unwrap();
        assert_eq!(read.recovered, Recovered::default());
    }

    #[test]
    fn an_unknown_category_fails_naming_the_issue() {
        let message = format!(
            "{:#}",
            joined(&[wire_issue("PROJ-7", "blocked", None)], &[], &[]).unwrap_err()
        );

        assert!(message.contains("PROJ-7"), "{message}");
        assert!(message.contains("blocked"), "{message}");
    }

    #[test]
    fn an_issue_from_another_project_fails_naming_it() {
        let message = format!(
            "{:#}",
            joined(&[wire_issue("OTHER-1", "new", None)], &[], &[]).unwrap_err()
        );

        assert!(message.contains("OTHER-1"), "{message}");
    }

    #[test]
    fn a_due_date_is_read_as_a_date() {
        let mut issue = wire_issue("PROJ-1", "new", None);
        issue["fields"]["duedate"] = json!("2026-12-24");

        let read = joined(&[issue], &[], &[]).unwrap();

        assert_eq!(read.issues[0].due, NaiveDate::from_ymd_opt(2026, 12, 24));
    }

    #[rstest]
    #[case::due_date("duedate", "24/12/2026", "due date")]
    #[case::created("created", "yesterday", "created time")]
    fn an_unreadable_date_fails_naming_the_issue_and_the_field(
        #[case] field: &str,
        #[case] value: &str,
        #[case] named: &str,
    ) {
        let mut issue = wire_issue("PROJ-4", "new", None);
        issue["fields"][field] = json!(value);

        let message = format!("{:#}", joined(&[issue], &[], &[]).unwrap_err());

        assert!(message.contains("PROJ-4"), "{message}");
        assert!(message.contains(named), "{message}");
    }

    /// Two issues from a real search response, with names, emails, summaries, labels, account
    /// IDs, the site and the project key replaced. The page envelope (`isLast`) is as Jira's REST
    /// spec documents it.
    #[test]
    fn a_real_page_of_issues_reads_into_the_issues_it_holds() {
        let page: WirePage<WireIssue> =
            serde_json::from_str(include_str!("fixtures/search-page.json")).unwrap();

        let read = join(
            &site(),
            &project(),
            page.issues,
            &["PROJ-39".into(), "PROJ-3".into()],
            &HashSet::new(),
            now(),
        )
        .unwrap();

        insta::assert_debug_snapshot!(read.issues);
    }
}
