use anyhow::{Context, Result};
use domain::{Issue, RepoSlug, Urgency, NEEDS_HUMAN_REVIEW_LABEL};
use serde::Deserialize;

use super::super::age;

// ── REST API types ────────────────────────────────────────────────────────────

#[derive(Deserialize)]
struct ApiIssue {
    number: u64,
    title: String,
    html_url: String,
    user: ApiUser,
    created_at: String,
    #[serde(default)]
    labels: Vec<ApiLabel>,
    #[serde(default)]
    assignees: Vec<ApiAssignee>,
    #[serde(default)]
    pull_request: Option<PullRequestMarker>,
    body: Option<String>,
}

#[derive(Deserialize)]
struct ApiUser {
    login: String,
}

#[derive(Deserialize)]
pub(super) struct ApiLabel {
    pub(super) name: String,
}

#[derive(Deserialize)]
struct ApiAssignee {
    login: String,
}

#[derive(Deserialize)]
struct PullRequestMarker {}

// ── Public fetch function ─────────────────────────────────────────────────────

/// Returns all open issues across the given repos.
///
/// Issues assigned to `username` or labelled `status:needs-human-review` receive
/// `Urgency::Medium`; all others receive `Urgency::Low`. Pull requests returned by
/// the API are filtered out. Fetches all pages per repo (up to 100 per page) in
/// parallel across repos.
///
/// # Errors
/// Returns an error if any GitHub API call fails.
pub async fn issues(token: &str, repos: &[String], username: &str) -> Result<Vec<Issue>> {
    if repos.is_empty() {
        return Ok(vec![]);
    }

    let futures: Vec<_> = repos
        .iter()
        .map(|repo| {
            let token = token.to_string();
            let repo = repo.clone();
            async move {
                let (owner, name) = repo
                    .split_once('/')
                    .ok_or_else(|| anyhow::anyhow!("invalid repo slug: {repo}"))?;
                let raw = fetch_repo_issues(&token, owner, name).await?;
                Ok::<(RepoSlug, Vec<ApiIssue>), anyhow::Error>((RepoSlug::new(owner, name), raw))
            }
        })
        .collect();

    let results = futures::future::join_all(futures).await;
    let mut issues = Vec::new();
    for result in results {
        let (repo_slug, raw_items) = result?;
        for item in raw_items {
            if let Some(issue) = to_domain_issue(item, repo_slug.clone(), username) {
                issues.push(issue);
            }
        }
    }
    Ok(issues)
}

// ── Internal helpers ──────────────────────────────────────────────────────────

async fn fetch_repo_issues(token: &str, owner: &str, repo: &str) -> Result<Vec<ApiIssue>> {
    let mut all = Vec::new();
    let mut page = 1u32;
    loop {
        let page_s = page.to_string();
        let items: Vec<ApiIssue> = reqwest::Client::new()
            .get(format!(
                "https://api.github.com/repos/{owner}/{repo}/issues"
            ))
            .query(&[
                ("state", "open"),
                ("per_page", "100"),
                ("page", page_s.as_str()),
            ])
            .bearer_auth(token)
            .header("User-Agent", "hub-cli")
            .header("Accept", "application/vnd.github.v3+json")
            .send()
            .await
            .with_context(|| format!("failed to reach GitHub API for {owner}/{repo}"))?
            .error_for_status()
            .with_context(|| format!("GitHub API error for {owner}/{repo}"))?
            .json()
            .await
            .with_context(|| {
                format!("failed to parse GitHub issues response for {owner}/{repo}")
            })?;
        let done = !has_next_page(items.len(), 100);
        all.extend(items);
        if done {
            break;
        }
        page += 1;
    }
    Ok(all)
}

fn to_domain_issue(item: ApiIssue, repo: RepoSlug, username: &str) -> Option<Issue> {
    if item.pull_request.is_some() {
        return None;
    }
    let assignees: Vec<String> = item.assignees.into_iter().map(|a| a.login).collect();
    let labels: Vec<String> = item.labels.into_iter().map(|l| l.name).collect();
    Some(Issue {
        number: item.number,
        title: item.title,
        repo,
        url: item.html_url,
        author: graphql_login(item.user.login),
        age: age(&item.created_at),
        urgency: classify_urgency(&assignees, &labels, username),
        labels,
        body: item.body,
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

/// `rest_login` as GraphQL spells it, which is how pull request authors reach hub.
///
/// REST gives an app's account its login with `[bot]` after it, such as `renovate[bot]`, and
/// GraphQL gives the same account as `renovate`. A person's login can't contain `[`, so only an
/// app's changes. One spelling means a tab label names an app the same way whatever it wrote
/// (decision 033).
fn graphql_login(rest_login: String) -> String {
    match rest_login.strip_suffix("[bot]") {
        Some(app) => app.to_string(),
        None => rest_login,
    }
}

const fn has_next_page(returned: usize, per_page: usize) -> bool {
    returned == per_page
}

#[cfg(test)]
mod tests {
    use super::*;
    use rstest::rstest;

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

    // ── has_next_page ─────────────────────────────────────────────────────────

    #[rstest]
    #[case::full_page(100, true)]
    #[case::short_page(99, false)]
    #[case::empty_page(0, false)]
    fn another_page_follows_only_a_full_one(#[case] returned: usize, #[case] expected: bool) {
        assert_eq!(has_next_page(returned, 100), expected);
    }

    // ── to_domain_issue ───────────────────────────────────────────────────────

    fn make_api_issue(pull_request: Option<PullRequestMarker>) -> ApiIssue {
        ApiIssue {
            number: 7,
            title: "Fix the thing".to_string(),
            html_url: "https://github.com/owner/repo/issues/7".to_string(),
            user: ApiUser {
                login: "bob".to_string(),
            },
            created_at: "2024-01-01T00:00:00Z".to_string(),
            labels: vec![ApiLabel {
                name: "bug".to_string(),
            }],
            assignees: vec![ApiAssignee {
                login: "alice".to_string(),
            }],
            pull_request,
            body: Some("This is the issue body.".to_string()),
        }
    }

    #[test]
    fn to_domain_issue_returns_none_for_pull_request() {
        let item = make_api_issue(Some(PullRequestMarker {}));
        assert!(to_domain_issue(item, RepoSlug::new("owner", "repo"), "alice").is_none());
    }

    #[test]
    fn to_domain_issue_maps_fields_correctly() {
        let item = make_api_issue(None);
        let issue = to_domain_issue(item, RepoSlug::new("owner", "repo"), "alice").unwrap();
        assert_eq!(issue.number, 7);
        assert_eq!(issue.title, "Fix the thing");
        assert_eq!(issue.repo.to_string(), "owner/repo");
        assert_eq!(issue.url, "https://github.com/owner/repo/issues/7");
        assert_eq!(issue.author, "bob");
        assert_eq!(issue.labels, vec!["bug"]);
        assert_eq!(issue.urgency, Urgency::Medium); // assigned to alice
        assert_eq!(issue.body, Some("This is the issue body.".to_string()));
    }

    #[test]
    fn to_domain_issue_body_none_when_absent() {
        let item = ApiIssue {
            body: None,
            ..make_api_issue(None)
        };
        let issue = to_domain_issue(item, RepoSlug::new("owner", "repo"), "alice").unwrap();
        assert_eq!(issue.body, None);
    }

    #[test]
    fn to_domain_issue_unassigned_no_label_is_low_urgency() {
        let item = ApiIssue {
            assignees: vec![],
            labels: vec![],
            ..make_api_issue(None)
        };
        let issue = to_domain_issue(item, RepoSlug::new("owner", "repo"), "alice").unwrap();
        assert_eq!(issue.urgency, Urgency::Low);
    }

    // ── authors an app wrote ──────────────────────────────────────────────────

    /// `renovatebot/renovate#41263` as the REST API returned it, without `closed_by`, which names
    /// a person and which hub doesn't read. REST spells the app's login `renovate[bot]`.
    const RENOVATE_ISSUE: &str = include_str!("renovate_bot_issue.json");

    fn renovate_issue() -> Issue {
        let item: ApiIssue = serde_json::from_str(RENOVATE_ISSUE).unwrap();
        to_domain_issue(item, RepoSlug::new("renovatebot", "renovate"), "alice").unwrap()
    }

    /// GraphQL, which PR authors come from, spells the same account `renovate`.
    #[test]
    fn an_issue_an_app_opened_is_written_by_its_graphql_login() {
        assert_eq!(renovate_issue().author, "renovate");
    }

    #[test]
    fn an_issue_an_app_opened_labels_its_tab() {
        let issue = renovate_issue();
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

    proptest::proptest! {
        /// Any app's REST login gives an author a tab label accepts. An app's slug is letters,
        /// digits and hyphens, and its login with `[bot]` is at most 39 characters.
        #[test]
        fn any_app_login_gives_an_author_a_label_accepts(slug in "[a-z0-9][a-z0-9-]{0,33}") {
            let item = ApiIssue {
                user: ApiUser { login: format!("{slug}[bot]") },
                ..make_api_issue(None)
            };
            let issue = to_domain_issue(item, RepoSlug::new("owner", "repo"), "alice").unwrap();
            proptest::prop_assert!(
                domain::GitHubLogin::parse(&issue.author).is_ok(),
                "{}",
                issue.author
            );
        }
    }
}
