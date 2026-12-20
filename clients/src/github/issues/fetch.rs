//! Every open issue in the repositories hub watches, read a page at a time through GraphQL, with
//! each issue's place among others: its parent, its sub-issues in order, and its open blockers.
//!
//! GitHub's REST listing gives no sub-issue's position, and GraphQL gives each issue's sub-issues
//! in the order GitHub shows them, so goals can follow the tracker's order without a request per
//! goal (issue #508).

use std::str::FromStr;

use anyhow::{bail, Context, Result};
use domain::goals::{IssueRef, Parent, Relations};
use domain::{Issue, RepoSlug, Urgency, NEEDS_HUMAN_REVIEW_LABEL};
use futures::{StreamExt, TryStreamExt};
use serde::Deserialize;

use super::super::age;

const GITHUB_API: &str = "https://api.github.com";

/// One page of a repository's open issues, newest first, 100 to a page, which is the most
/// GitHub's `first` accepts. Sub-issues are read up to the same limit, so a goal's order is known
/// for its first 100 sub-issues.
const QUERY: &str = include_str!("open_issues.graphql");

/// Pages read before a repository's issues count as unreadable: 5,000 open issues, so the loop has
/// a fixed bound. A repository's pages are read one after another, so the source's own time limit
/// can end a read sooner. Each page cost 3 of the 5,000 GraphQL points GitHub allows an hour
/// (read 2026-12-20 on `ooloth/hub`).
const MAX_PAGES: usize = 50;

/// Repositories whose issues are read at once, so a longer list of watched repositories queues
/// rather than bursting GitHub. Six is what the pull request searches hold open
/// (`prs::search::MAX_IN_FLIGHT`), which GitHub answered without refusal.
const MAX_REPOS_IN_FLIGHT: usize = 6;

// ── GraphQL answer ────────────────────────────────────────────────────────────

#[derive(Deserialize)]
struct WireAnswer {
    /// `None` when GitHub refused the query.
    data: Option<WireData>,
    #[serde(default)]
    errors: Vec<WireError>,
}

#[derive(Deserialize)]
struct WireError {
    message: String,
}

#[derive(Deserialize)]
struct WireData {
    /// `None` when the repository does not exist or the token cannot see it.
    repository: Option<WireRepository>,
}

#[derive(Deserialize)]
struct WireRepository {
    issues: WireIssues,
}

#[derive(Deserialize)]
struct WireIssues {
    #[serde(rename = "pageInfo")]
    page_info: WirePageInfo,
    nodes: Vec<WireIssue>,
}

#[derive(Deserialize)]
struct WirePageInfo {
    #[serde(rename = "hasNextPage")]
    has_next_page: bool,
    #[serde(rename = "endCursor")]
    end_cursor: Option<String>,
}

#[derive(Deserialize)]
struct WireIssue {
    number: u64,
    title: String,
    url: String,
    #[serde(rename = "createdAt")]
    created_at: String,
    body: Option<String>,
    /// `None` when the account that opened the issue was deleted.
    author: Option<WireLogin>,
    labels: WireNodes<WireLabel>,
    assignees: WireNodes<WireLogin>,
    parent: Option<WireIssueRef>,
    #[serde(rename = "subIssuesSummary")]
    sub_issues_summary: WireSubIssuesSummary,
    #[serde(rename = "subIssues")]
    sub_issues: WireNodes<WireIssueRef>,
    #[serde(rename = "issueDependenciesSummary")]
    dependencies: WireDependencies,
}

#[derive(Deserialize)]
struct WireNodes<T> {
    nodes: Vec<T>,
}

#[derive(Deserialize)]
struct WireLogin {
    login: String,
}

#[derive(Deserialize)]
struct WireLabel {
    name: String,
}

#[derive(Deserialize)]
struct WireIssueRef {
    number: u64,
    repository: WireRepositoryName,
}

#[derive(Deserialize)]
struct WireRepositoryName {
    #[serde(rename = "nameWithOwner")]
    name_with_owner: String,
}

#[derive(Deserialize)]
struct WireSubIssuesSummary {
    total: u32,
    completed: u32,
}

#[derive(Deserialize)]
struct WireDependencies {
    /// Open issues blocking this one. GitHub counts closed blockers only in `totalBlockedBy`.
    #[serde(rename = "blockedBy")]
    blocked_by: u32,
}

// ── Public fetch function ─────────────────────────────────────────────────────

/// Returns all open issues across the given repos, newest first within each repo.
///
/// Issues assigned to `username` or labelled `status:needs-human-review` receive
/// `Urgency::Medium`; all others receive `Urgency::Low`. Each repo is read page by page, the repos
/// at the same time.
///
/// # Errors
/// Returns an error if any GitHub API call fails, if a repo has more than [`MAX_PAGES`] pages of
/// open issues, or if GitHub's answer contradicts itself.
pub async fn issues(token: &str, repos: &[String], username: &str) -> Result<Vec<Issue>> {
    issues_from(GITHUB_API, token, repos, username).await
}

async fn issues_from(
    base: &str,
    token: &str,
    repos: &[String],
    username: &str,
) -> Result<Vec<Issue>> {
    let client = reqwest::Client::new();
    // Each read owns what it uses, because a stream of futures that borrow from the closure's
    // argument can't be sent to the source's task.
    let reads = repos.iter().cloned().map(|repo| {
        let (client, base, token, username) = (
            client.clone(),
            base.to_string(),
            token.to_string(),
            username.to_string(),
        );
        async move {
            let (base, token, username, repo) = (
                base.as_str(),
                token.as_str(),
                username.as_str(),
                repo.as_str(),
            );
            let slug = RepoSlug::from_str(repo)
                .map_err(|e| anyhow::anyhow!("invalid repo slug {repo}: {e}"))?;
            // A slug that parses has exactly one `/`.
            let Some((owner, name)) = repo.split_once('/') else {
                unreachable!("{repo} parsed as a slug, so it has an owner and a name");
            };
            let nodes = open_issues(&client, base, token, &slug, (owner, name)).await?;
            nodes
                .into_iter()
                .map(|node| to_domain_issue(node, &slug, username))
                .collect::<Result<Vec<Issue>>>()
        }
    });
    // `buffered` keeps the repos' order, so the list stays newest first within each repo.
    let per_repo: Vec<Vec<Issue>> = futures::stream::iter(reads)
        .buffered(MAX_REPOS_IN_FLIGHT)
        .try_collect()
        .await?;
    Ok(per_repo.into_iter().flatten().collect())
}

// ── Internal helpers ──────────────────────────────────────────────────────────

/// Every open issue in `repo`, page by page, at most [`MAX_PAGES`] pages.
async fn open_issues(
    client: &reqwest::Client,
    base: &str,
    token: &str,
    repo: &RepoSlug,
    (owner, name): (&str, &str),
) -> Result<Vec<WireIssue>> {
    let mut issues = Vec::new();
    let mut after: Option<String> = None;
    for page in 1..=MAX_PAGES {
        let body = serde_json::json!({
            "query": QUERY,
            "variables": { "owner": owner, "name": name, "after": after },
        });
        let answer: WireAnswer = client
            .post(format!("{base}/graphql"))
            .bearer_auth(token)
            .header("User-Agent", "hub-cli")
            .json(&body)
            .send()
            .await
            .with_context(|| format!("failed to reach GitHub for page {page} of {repo}'s issues"))?
            .error_for_status()
            .with_context(|| format!("GitHub refused page {page} of {repo}'s issues"))?
            .json()
            .await
            .with_context(|| format!("failed to parse page {page} of {repo}'s issues"))?;
        let messages: Vec<String> = answer.errors.into_iter().map(|e| e.message).collect();
        let Some(repository) = answer.data.and_then(|data| data.repository) else {
            bail!(
                "GitHub returned no issues for page {page} of {repo}: {}",
                messages.join("; ")
            );
        };
        if !messages.is_empty() {
            bail!(
                "GitHub could not read page {page} of {repo}'s issues: {}",
                messages.join("; ")
            );
        }
        let WireIssues { page_info, nodes } = repository.issues;
        issues.extend(nodes);
        if !page_info.has_next_page {
            return Ok(issues);
        }
        after = Some(page_info.end_cursor.with_context(|| {
            format!("GitHub said page {page} of {repo}'s issues has a next page but gave no cursor")
        })?);
    }
    bail!(
        "{repo} has more than {MAX_PAGES} pages of open issues, more than hub reads in one refresh"
    )
}

fn to_domain_issue(item: WireIssue, repo: &RepoSlug, username: &str) -> Result<Issue> {
    let number = item.number;
    let assignees: Vec<String> = item.assignees.nodes.into_iter().map(|a| a.login).collect();
    let labels: Vec<String> = item.labels.nodes.into_iter().map(|l| l.name).collect();
    let summary = item.sub_issues_summary;
    let open_sub_issues = summary
        .total
        .checked_sub(summary.completed)
        .with_context(|| {
            format!(
                "GitHub said {repo}#{number} has {} completed sub-issues out of {}",
                summary.completed, summary.total
            )
        })?;
    let relations = Relations {
        parent: item
            .parent
            .as_ref()
            .map(issue_ref)
            .transpose()?
            .map(Parent::Issue),
        open_sub_issues,
        open_blockers: item.dependencies.blocked_by,
        sub_issue_order: item
            .sub_issues
            .nodes
            .iter()
            .map(issue_ref)
            .collect::<Result<_>>()?,
    };
    Ok(Issue {
        number,
        title: item.title,
        repo: repo.clone(),
        url: item.url,
        // GitHub shows a deleted account as `ghost`.
        author: match item.author {
            Some(author) => author.login,
            None => "ghost".to_string(),
        },
        age: age(&item.created_at),
        urgency: classify_urgency(&assignees, &labels, username),
        labels,
        body: item.body,
        relations,
    })
}

fn issue_ref(wire: &WireIssueRef) -> Result<IssueRef> {
    let repo = RepoSlug::from_str(&wire.repository.name_with_owner).map_err(|e| {
        anyhow::anyhow!(
            "GitHub named an issue's repository {:?}: {e}",
            wire.repository.name_with_owner
        )
    })?;
    Ok(IssueRef::GitHub {
        repo,
        number: wire.number,
    })
}

fn classify_urgency(assignees: &[String], labels: &[String], username: &str) -> Urgency {
    if assignees.iter().any(|a| a == username)
        || labels.iter().any(|l| l == NEEDS_HUMAN_REVIEW_LABEL)
    {
        Urgency::Medium
    } else {
        Urgency::Low
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rstest::rstest;
    use serde_json::{json, Value};
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

    // ── classify_urgency ──────────────────────────────────────────────────────

    #[rstest]
    #[case::assigned_to_me(vec!["alice"], vec![], "alice", Urgency::Medium)]
    #[case::labelled_for_human_review(vec![], vec!["status:needs-human-review"], "alice", Urgency::Medium)]
    #[case::assigned_to_me_and_labelled(vec!["alice"], vec!["status:needs-human-review"], "alice", Urgency::Medium)]
    #[case::unassigned_and_unlabelled(vec![], vec![], "alice", Urgency::Low)]
    #[case::assigned_to_someone_else(vec!["bob"], vec![], "alice", Urgency::Low)]
    #[case::assigned_elsewhere_with_another_label(vec!["bob"], vec!["other-label"], "alice", Urgency::Low)]
    fn urgency_is_medium_when_assigned_to_me_or_labelled_for_review(
        #[case] assignees: Vec<&str>,
        #[case] labels: Vec<&str>,
        #[case] username: &str,
        #[case] expected: Urgency,
    ) {
        let assignees: Vec<String> = assignees.into_iter().map(str::to_string).collect();
        let labels: Vec<String> = labels.into_iter().map(str::to_string).collect();
        assert_eq!(classify_urgency(&assignees, &labels, username), expected);
    }

    // ── a page GitHub sent ────────────────────────────────────────────────────

    /// Five of `ooloth/hub`'s open issues as GitHub's GraphQL answered on 2026-12-20, bodies cut
    /// short: the goals #327 and #348, #361 and #366 under #327, with #366 blocked by two open
    /// issues, and #355 under #348.
    const HUB_PAGE: &str = include_str!("fixtures/hub_open_issues_page.json");

    /// `renovatebot/renovate#41263`, which Renovate's app opened, as GraphQL answered on
    /// 2026-12-20, set in a page of one.
    const RENOVATE_PAGE: &str = include_str!("fixtures/renovate_app_issue_page.json");

    fn read_page(page: &str, owner: &str, name: &str) -> Vec<Issue> {
        let answer: WireAnswer = serde_json::from_str(page).unwrap();
        let repo = RepoSlug::new(owner, name);
        answer
            .data
            .unwrap()
            .repository
            .unwrap()
            .issues
            .nodes
            .into_iter()
            .map(|node| to_domain_issue(node, &repo, "alice").unwrap())
            .collect()
    }

    fn hub_issue(number: u64) -> Issue {
        read_page(HUB_PAGE, "ooloth", "hub")
            .into_iter()
            .find(|issue| issue.number == number)
            .unwrap()
    }

    fn hub(number: u64) -> IssueRef {
        IssueRef::GitHub {
            repo: RepoSlug::new("ooloth", "hub"),
            number,
        }
    }

    #[test]
    fn a_page_keeps_every_issue_in_the_order_github_sent_it() {
        let numbers: Vec<u64> = read_page(HUB_PAGE, "ooloth", "hub")
            .iter()
            .map(|issue| issue.number)
            .collect();
        assert_eq!(numbers, vec![366, 361, 355, 348, 327]);
    }

    #[test]
    fn an_issue_keeps_what_its_row_shows() {
        let issue = hub_issue(361);
        assert_eq!(
            issue.title,
            "`just install` confirms the new hub-daemon started, or says macOS refused to start it"
        );
        assert_eq!(issue.url, "https://github.com/ooloth/hub/issues/361");
        assert_eq!(issue.author, "ooloth");
        assert_eq!(issue.labels, vec!["bug"]);
        assert_eq!(issue.urgency, Urgency::Low);
        assert!(issue.body.is_some());
    }

    #[test]
    fn a_sub_issue_names_its_parent() {
        assert_eq!(
            hub_issue(366).relations.parent,
            Some(Parent::Issue(hub(327)))
        );
    }

    #[test]
    fn an_issue_with_no_parent_names_none() {
        assert_eq!(hub_issue(327).relations.parent, None);
    }

    #[test]
    fn an_issue_counts_only_its_open_blockers() {
        assert_eq!(hub_issue(366).relations.open_blockers, 2);
        assert_eq!(hub_issue(361).relations.open_blockers, 0);
    }

    #[test]
    fn a_goal_counts_its_open_sub_issues_from_githubs_summary() {
        // 37 sub-issues, 21 completed.
        assert_eq!(hub_issue(327).relations.open_sub_issues, 16);
    }

    #[test]
    fn a_goal_keeps_its_sub_issues_in_the_order_github_shows_them() {
        let order = hub_issue(327).relations.sub_issue_order;
        assert_eq!(order.len(), 37);
        assert_eq!(order[..3], [hub(329), hub(330), hub(331)]);
    }

    #[test]
    fn an_issue_an_app_opened_is_written_by_its_graphql_login() {
        let issue = read_page(RENOVATE_PAGE, "renovatebot", "renovate").remove(0);
        assert_eq!(issue.author, "renovate");
    }

    #[test]
    fn an_issue_an_app_opened_labels_its_tab() {
        let issue = read_page(RENOVATE_PAGE, "renovatebot", "renovate").remove(0);
        let author = domain::GitHubLogin::parse(&issue.author).unwrap();
        let me = domain::GitHubLogin::parse("alice").unwrap();
        let project = domain::WindowProject::new(
            domain::ProjectShortName::parse("renovate").unwrap(),
            issue.repo.clone(),
        );
        let window = domain::InvestigationWindow::issue(
            &project,
            issue.number,
            &domain::Authorship::of(author, &me),
        );
        assert_eq!(
            window.label().as_str(),
            "renovate#41263 (renovate): investigate"
        );
    }

    #[test]
    fn more_completed_than_total_sub_issues_fails_naming_the_issue() {
        let mut answer: Value = serde_json::from_str(HUB_PAGE).unwrap();
        answer["data"]["repository"]["issues"]["nodes"][4]["subIssuesSummary"] =
            json!({ "total": 2, "completed": 3 });
        let answer: WireAnswer = serde_json::from_value(answer).unwrap();
        let node = answer
            .data
            .unwrap()
            .repository
            .unwrap()
            .issues
            .nodes
            .into_iter()
            .nth(4)
            .unwrap();
        let error = to_domain_issue(node, &RepoSlug::new("ooloth", "hub"), "alice").unwrap_err();
        assert!(error.to_string().contains("ooloth/hub#327"), "{error:#}");
    }

    // ── paging ────────────────────────────────────────────────────────────────

    /// A page of one issue numbered `number`, with another page after it when `next` names its
    /// cursor.
    fn page_of_one(number: u64, next: Option<&str>) -> Value {
        json!({ "data": { "repository": { "issues": {
            "pageInfo": { "hasNextPage": next.is_some(), "endCursor": next },
            "nodes": [{
                "number": number,
                "title": "t",
                "url": format!("https://github.com/o/r/issues/{number}"),
                "createdAt": "2026-01-01T00:00:00Z",
                "body": "b",
                "author": { "login": "bob" },
                "labels": { "nodes": [] },
                "assignees": { "nodes": [] },
                "parent": null,
                "subIssuesSummary": { "total": 0, "completed": 0 },
                "subIssues": { "nodes": [] },
                "issueDependenciesSummary": { "blockedBy": 0 }
            }]
        }}}})
    }

    /// Answers each request with the page its `after` cursor names: no cursor gets page 1, and
    /// cursor `n` gets page `n + 1`. Page `last` says no page follows it.
    struct Pages {
        last: u64,
    }

    impl Respond for Pages {
        fn respond(&self, request: &Request) -> ResponseTemplate {
            let body: Value = serde_json::from_slice(&request.body).unwrap();
            let page = match body["variables"]["after"].as_str() {
                None => 1,
                Some(cursor) => cursor.parse::<u64>().unwrap() + 1,
            };
            let next = (page < self.last).then(|| page.to_string());
            ResponseTemplate::new(200).set_body_json(page_of_one(page, next.as_deref()))
        }
    }

    async fn serve(pages: Pages) -> MockServer {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/graphql"))
            .respond_with(pages)
            .mount(&server)
            .await;
        server
    }

    async fn request_bodies(server: &MockServer) -> Vec<Value> {
        server
            .received_requests()
            .await
            .unwrap()
            .iter()
            .map(|request| serde_json::from_slice(&request.body).unwrap())
            .collect()
    }

    #[tokio::test]
    async fn the_listing_follows_pages_until_github_says_none_follow() {
        let server = serve(Pages { last: 3 }).await;
        let issues = issues_from(&server.uri(), "t", &["o/r".to_string()], "alice")
            .await
            .unwrap();
        let numbers: Vec<u64> = issues.iter().map(|issue| issue.number).collect();
        assert_eq!(numbers, vec![1, 2, 3]);
        let cursors: Vec<Value> = request_bodies(&server)
            .await
            .iter()
            .map(|body| body["variables"]["after"].clone())
            .collect();
        assert_eq!(cursors, vec![Value::Null, json!("1"), json!("2")]);
    }

    #[tokio::test]
    async fn the_listing_asks_for_the_repository_it_reads() {
        let server = serve(Pages { last: 1 }).await;
        let _issues = issues_from(&server.uri(), "t", &["owner/name".to_string()], "alice")
            .await
            .unwrap();
        let body = request_bodies(&server).await.remove(0);
        assert_eq!(body["variables"]["owner"], "owner");
        assert_eq!(body["variables"]["name"], "name");
    }

    #[tokio::test]
    async fn a_repository_with_more_pages_than_hub_reads_fails_naming_it() {
        let server = serve(Pages { last: u64::MAX }).await;
        let error = issues_from(&server.uri(), "t", &["o/r".to_string()], "alice")
            .await
            .unwrap_err();
        assert!(
            error.to_string().contains("o/r has more than 50 pages"),
            "{error:#}"
        );
        assert_eq!(request_bodies(&server).await.len(), MAX_PAGES);
    }

    #[tokio::test]
    async fn a_refused_query_fails_with_githubs_reason() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/graphql"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": { "repository": null },
                "errors": [{ "message": "Could not resolve to a Repository" }]
            })))
            .mount(&server)
            .await;
        let error = issues_from(&server.uri(), "t", &["o/r".to_string()], "alice")
            .await
            .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("Could not resolve to a Repository"),
            "{error:#}"
        );
    }
}
