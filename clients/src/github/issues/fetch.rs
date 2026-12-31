//! Every open issue in the repositories hub watches, read a page at a time through GraphQL, with
//! each issue's place among others: its parent, its sub-issues in order, and its open blockers.
//!
//! GitHub's REST listing gives no sub-issue's position, and GraphQL gives each issue's sub-issues
//! in the order GitHub shows them, so the goals on Signals can follow the tracker's order
//! without a request per goal (issue #508).

use std::collections::{HashMap, HashSet};
use std::str::FromStr;

use anyhow::{bail, Context, Result};
use domain::goals::{Ancestor, IssueRef, IssueState, Relations};
use domain::{Issue, RepoSlug, Urgency, NEEDS_HUMAN_REVIEW_LABEL};
use futures::StreamExt;
use serde::Deserialize;

use super::super::age;
use super::super::graphql::{post, GraphQlAnswer, MAX_IN_FLIGHT};

pub(super) const GITHUB_API: &str = "https://api.github.com";

/// One page of a repository's open issues, newest first, 100 to a page, which is the most
/// GitHub's `first` accepts. Sub-issues are read up to the same limit, so a goal's order is known
/// for its first 100 sub-issues.
const QUERY: &str = include_str!("open_issues.graphql");

/// Pages read before a repository's issues count as unreadable: 3,000 open issues, so the loop has
/// a fixed bound. A repository's pages are read one after another, and a page takes about a second
/// (`docs/constraints.md`), so one repository's 30 pages fit inside the source's 60 s limit. Every
/// repository shares that limit, six at a time.
const MAX_PAGES: usize = 30;

// ── GraphQL answer ────────────────────────────────────────────────────────────

#[derive(Deserialize)]
struct WireData {
    /// `None` when GitHub could not resolve the repository or a field under it that can't be
    /// null; its errors say why.
    repository: Option<WireRepository>,
}

#[derive(Deserialize)]
struct WireRepository {
    /// The repository's name as GitHub knows it now, which follows a rename or a transfer.
    #[serde(rename = "nameWithOwner")]
    name_with_owner: String,
    issues: WireIssues,
}

#[derive(Deserialize)]
struct WireIssues {
    #[serde(rename = "pageInfo")]
    page_info: WirePageInfo,
    /// `None` for an issue GitHub could not resolve, beside an error saying why.
    nodes: Vec<Option<WireIssue>>,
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
    /// GitHub's schema lets this be null without saying when; it sends an account that was
    /// deleted as `ghost`.
    author: Option<WireLogin>,
    labels: WireNodes<WireLabel>,
    assignees: WireNodes<WireLogin>,
    /// Its parent, holding the parent above it and so on, as far as GitHub nests them.
    parent: Option<WireAncestor>,
    #[serde(rename = "subIssuesSummary")]
    sub_issues_summary: WireSubIssuesSummary,
    /// `None` for a sub-issue GitHub could not resolve, beside an error saying why.
    #[serde(rename = "subIssues")]
    sub_issues: WireNodes<Option<WireIssueRef>>,
    #[serde(rename = "issueDependenciesSummary")]
    dependencies: WireDependencies,
}

#[derive(Deserialize)]
struct WireNodes<T> {
    nodes: Vec<T>,
}

#[derive(Deserialize)]
pub(super) struct WireLogin {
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
struct WireAncestor {
    number: u64,
    repository: WireRepositoryName,
    state: WireIssueState,
    #[serde(rename = "issueDependenciesSummary")]
    dependencies: WireDependencies,
    /// The issue above it, as far up as the query asks.
    #[serde(default)]
    parent: Option<Box<Self>>,
}

#[derive(Deserialize)]
pub(super) enum WireIssueState {
    #[serde(rename = "OPEN")]
    Open,
    #[serde(rename = "CLOSED")]
    Closed,
}

#[derive(Deserialize)]
pub(super) struct WireRepositoryName {
    #[serde(rename = "nameWithOwner")]
    pub(super) name_with_owner: String,
}

#[derive(Deserialize)]
struct WireSubIssuesSummary {
    total: u32,
    completed: u32,
}

#[derive(Deserialize)]
pub(super) struct WireDependencies {
    /// Open issues blocking this one. GitHub's schema describes it as the "Count of issues this
    /// issue is blocked by" and `totalBlockedBy` as the count "(open and closed)".
    #[serde(rename = "blockedBy")]
    pub(super) blocked_by: u32,
}

// ── What a read returns ───────────────────────────────────────────────────────

/// Every open issue hub could read, what it recovered from on the way, and each repository it
/// could not read.
#[derive(Debug, Default)]
pub struct IssueRead {
    /// The issues of every repository that answered, newest first within each, in the order the
    /// repositories were given, each issue once.
    pub issues: Vec<Issue>,
    /// What the read recovered from without failing a repository.
    pub recovered: Recovered,
    /// Each repository that could not be read, with why, in the order they were given.
    pub failed: Vec<RepoFailure>,
}

/// A repository whose issues could not be read.
#[derive(Debug)]
pub struct RepoFailure {
    /// The repository as `hub.toml` names it.
    pub repo: String,
    /// Why it could not be read.
    pub error: anyhow::Error,
}

/// The faults a read recovered from. Each kept the rest of its repository's issues.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Recovered {
    /// Issues read more than once, such as from a repository `hub.toml` names twice, kept once.
    pub duplicates: u32,
    /// Errors GitHub sent beside a page it still answered, such as for a linked issue the token
    /// can't see.
    pub page_errors: Vec<PageErrors>,
    /// Issues GitHub sent as null in a page it still answered.
    pub unreadable_issues: Vec<UnreadableIssues>,
    /// Repositories GitHub knows by another name than `hub.toml` gives them.
    pub renamed: Vec<Renamed>,
    /// Issues that said more of their sub-issues are completed than they have, which count as
    /// having none open.
    pub contradictory_counts: Vec<IssueRef>,
}

/// GitHub's errors beside one page of a repository's issues.
#[derive(Debug, PartialEq, Eq)]
pub struct PageErrors {
    /// The repository as `hub.toml` names it.
    pub repo: RepoSlug,
    /// Which page of its issues, counting from 1.
    pub page: usize,
    /// GitHub's messages, one per error.
    pub messages: Vec<String>,
}

/// How many issues GitHub sent as null in one repository.
#[derive(Debug, PartialEq, Eq)]
pub struct UnreadableIssues {
    /// The repository as `hub.toml` names it.
    pub repo: RepoSlug,
    /// How many of its issues GitHub sent as null.
    pub count: u32,
}

/// A repository `hub.toml` names by a name GitHub no longer uses.
#[derive(Debug, PartialEq, Eq)]
pub struct Renamed {
    /// The name `hub.toml` gives it, which its issues keep.
    pub configured: RepoSlug,
    /// The name GitHub gives it now.
    pub on_github: RepoSlug,
}

/// One repository's issues, as read.
struct RepoRead {
    configured: RepoSlug,
    on_github: RepoSlug,
    issues: Vec<Issue>,
    recovered: Recovered,
}

// ── Public fetch function ─────────────────────────────────────────────────────

/// Every open issue across `repos`, newest first within each repo, read up to
/// [`MAX_IN_FLIGHT`] repos at once.
///
/// Issues assigned to `username` or labelled `status:needs-human-review` receive
/// `Urgency::Medium`; all others receive `Urgency::Low`. A repo that can't be read, including one
/// with more than [`MAX_PAGES`] pages of open issues, a next page GitHub gave no cursor for, or a
/// read not finished `within` the time given for every repo, is in [`IssueRead::failed`] and the
/// others are still read.
pub async fn issues(
    token: &str,
    repos: &[String],
    username: &str,
    within: std::time::Duration,
) -> IssueRead {
    issues_from(GITHUB_API, token, repos, username, within).await
}

async fn issues_from(
    base: &str,
    token: &str,
    repos: &[String],
    username: &str,
    within: std::time::Duration,
) -> IssueRead {
    let client = reqwest::Client::new();
    // One instant for every repository, so one still queued behind slower ones runs out of time
    // as one still reading does, and the caller's own limit is never reached unnamed.
    let deadline = tokio::time::Instant::now() + within;
    // Each read owns its repo's name, because a stream of futures that borrow from its items
    // can't be sent to the source's task.
    let reads = repos.iter().cloned().enumerate().map(|(at, repo)| {
        let client = &client;
        async move {
            let read =
                tokio::time::timeout_at(deadline, read_repo(client, base, token, &repo, username))
                    .await;
            let read = match read {
                Ok(read) => read,
                Err(_elapsed) => Err(anyhow::anyhow!(
                    "{repo}'s issues did not finish within {within:?}"
                )),
            };
            (at, read)
        }
    });
    // Reads finish in any order, so each is put back where its repo was given.
    let mut finished: Vec<(usize, Result<RepoRead>)> = futures::stream::iter(reads)
        .buffer_unordered(MAX_IN_FLIGHT)
        .collect()
        .await;
    finished.sort_by_key(|(at, _)| *at);

    let mut read = IssueRead::default();
    let mut answered = Vec::new();
    for ((_, result), repo) in finished.into_iter().zip(repos) {
        match result {
            Ok(repo_read) => answered.push(repo_read),
            Err(error) => read.failed.push(RepoFailure {
                repo: repo.clone(),
                error,
            }),
        }
    }
    let configured_name: HashMap<RepoSlug, RepoSlug> = answered
        .iter()
        .filter(|repo_read| repo_read.on_github != repo_read.configured)
        .map(|repo_read| (repo_read.on_github.clone(), repo_read.configured.clone()))
        .collect();
    let configured: HashSet<RepoSlug> = answered.iter().map(|r| r.configured.clone()).collect();
    let mut listed = HashSet::new();
    for repo_read in answered {
        let RepoRead {
            configured: name,
            on_github,
            issues,
            recovered,
        } = repo_read;
        if on_github != name {
            read.recovered.renamed.push(Renamed {
                configured: name,
                on_github,
            });
        }
        read.recovered.page_errors.extend(recovered.page_errors);
        read.recovered
            .unreadable_issues
            .extend(recovered.unreadable_issues);
        read.recovered
            .contradictory_counts
            .extend(recovered.contradictory_counts);
        for mut issue in issues {
            if !listed.insert(issue.issue_ref()) {
                read.recovered.duplicates += 1;
                continue;
            }
            issue.relations = by_configured_name(issue.relations, &configured_name);
            assert!(
                configured.contains(&issue.repo),
                "{} was read from a repo hub.toml doesn't name",
                issue.issue_ref()
            );
            read.issues.push(issue);
        }
    }
    read
}

/// `relations` with every issue it names in a renamed repository named as `hub.toml` names that
/// repository, so it matches the issues read from there.
fn by_configured_name(relations: Relations, configured: &HashMap<RepoSlug, RepoSlug>) -> Relations {
    let rename = |issue: IssueRef| match issue {
        IssueRef::GitHub { repo, number } => match configured.get(&repo) {
            Some(name) => IssueRef::GitHub {
                repo: name.clone(),
                number,
            },
            None => IssueRef::GitHub { repo, number },
        },
    };
    Relations {
        ancestors: relations
            .ancestors
            .into_iter()
            .map(|ancestor| Ancestor {
                issue: rename(ancestor.issue),
                ..ancestor
            })
            .collect(),
        sub_issue_order: relations.sub_issue_order.into_iter().map(rename).collect(),
        ..relations
    }
}

/// Every open issue in `repo`, page by page, at most [`MAX_PAGES`] pages.
async fn read_repo(
    client: &reqwest::Client,
    base: &str,
    token: &str,
    repo: &str,
    username: &str,
) -> Result<RepoRead> {
    let configured = RepoSlug::from_str(repo).map_err(|e| anyhow::anyhow!("{e}"))?;
    // A slug that parses has exactly one `/`.
    let Some((owner, name)) = repo.split_once('/') else {
        unreachable!("{repo} parsed as a slug, so it has an owner and a name");
    };
    let mut issues = Vec::new();
    let mut recovered = Recovered::default();
    let mut after: Option<String> = None;
    for page in 1..=MAX_PAGES {
        let answer: GraphQlAnswer<WireData> = post(
            client,
            base,
            token,
            &serde_json::json!({
                "query": QUERY,
                "variables": { "owner": owner, "name": name, "after": after },
            }),
        )
        .await
        .with_context(|| format!("failed to read page {page} of {repo}'s issues"))?;
        let messages: Vec<String> = answer.errors.iter().map(|e| e.message.clone()).collect();
        let Some(repository) = answer.data.and_then(|data| data.repository) else {
            bail!(
                "GitHub returned no issues for page {page} of {repo}: {}",
                messages.join("; ")
            );
        };
        if !messages.is_empty() {
            recovered.page_errors.push(PageErrors {
                repo: configured.clone(),
                page,
                messages,
            });
        }
        let on_github = repo_slug(&repository.name_with_owner)?;
        let WireIssues { page_info, nodes } = repository.issues;
        let mut unreadable = 0;
        for node in nodes {
            match node {
                Some(node) => issues.push(to_domain_issue(
                    node,
                    &configured,
                    username,
                    &mut recovered.contradictory_counts,
                )?),
                None => unreadable += 1,
            }
        }
        if unreadable > 0 {
            match recovered.unreadable_issues.last_mut() {
                Some(seen) => seen.count += unreadable,
                None => recovered.unreadable_issues.push(UnreadableIssues {
                    repo: configured.clone(),
                    count: unreadable,
                }),
            }
        }
        if !page_info.has_next_page {
            return Ok(RepoRead {
                configured,
                on_github,
                issues,
                recovered,
            });
        }
        after = Some(page_info.end_cursor.with_context(|| {
            format!("GitHub said page {page} of {repo}'s issues has a next page but gave no cursor")
        })?);
    }
    bail!(
        "{repo} has more than {MAX_PAGES} pages of open issues, more than hub reads in one refresh"
    )
}

/// `item` as an issue of `repo`. An issue whose sub-issue count contradicts itself counts as
/// having none open and is added to `contradictory`.
fn to_domain_issue(
    item: WireIssue,
    repo: &RepoSlug,
    username: &str,
    contradictory: &mut Vec<IssueRef>,
) -> Result<Issue> {
    let number = item.number;
    let assignees: Vec<String> = item.assignees.nodes.into_iter().map(|a| a.login).collect();
    let labels: Vec<String> = item.labels.nodes.into_iter().map(|l| l.name).collect();
    let summary = item.sub_issues_summary;
    let open_sub_issues = match summary.total.checked_sub(summary.completed) {
        Some(open) => open,
        None => {
            contradictory.push(IssueRef::GitHub {
                repo: repo.clone(),
                number,
            });
            0
        }
    };
    let relations = Relations {
        ancestors: ancestors(item.parent)?,
        open_sub_issues,
        open_blockers: item.dependencies.blocked_by,
        sub_issue_order: item
            .sub_issues
            .nodes
            .iter()
            .flatten()
            .map(issue_ref)
            .collect::<Result<_>>()?,
    };
    Ok(Issue {
        number,
        title: item.title,
        repo: repo.clone(),
        url: item.url,
        author: author_login(item.author),
        age: age(&item.created_at),
        urgency: classify_urgency(&assignees, &labels, username),
        labels,
        body: item.body,
        relations,
    })
}

/// The login of whoever opened an issue. GitHub sends a deleted account as `ghost`; this covers a
/// null it doesn't document.
pub(super) fn author_login(author: Option<WireLogin>) -> String {
    match author {
        Some(author) => author.login,
        None => "ghost".to_string(),
    }
}

impl From<WireIssueState> for IssueState {
    fn from(state: WireIssueState) -> Self {
        match state {
            WireIssueState::Open => Self::Open,
            WireIssueState::Closed => Self::Closed,
        }
    }
}

/// `parent` and every issue above it, nearest first.
fn ancestors(parent: Option<WireAncestor>) -> Result<Vec<Ancestor>> {
    let mut ancestors = Vec::new();
    let mut next = parent.map(Box::new);
    while let Some(wire) = next {
        let WireAncestor {
            number,
            repository,
            state,
            dependencies,
            parent,
        } = *wire;
        ancestors.push(Ancestor {
            issue: IssueRef::GitHub {
                repo: repo_slug(&repository.name_with_owner)?,
                number,
            },
            state: state.into(),
            open_blockers: dependencies.blocked_by,
        });
        next = parent;
    }
    Ok(ancestors)
}

pub(super) fn repo_slug(name_with_owner: &str) -> Result<RepoSlug> {
    RepoSlug::from_str(name_with_owner)
        .map_err(|e| anyhow::anyhow!("GitHub named a repository {name_with_owner:?}: {e}"))
}

fn issue_ref(wire: &WireIssueRef) -> Result<IssueRef> {
    Ok(IssueRef::GitHub {
        repo: repo_slug(&wire.repository.name_with_owner)?,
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
    use std::collections::HashMap;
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
    /// issues, and #355 under #348. The repository's own `nameWithOwner`, and each parent's
    /// `state`, open blockers and parent, are added by hand from what GitHub answered for #327 and
    /// #348 on 2026-12-20.
    const HUB_PAGE: &str = include_str!("fixtures/hub_open_issues_page.json");

    /// `renovatebot/renovate#41263`, which Renovate's app opened, as GraphQL answered on
    /// 2026-12-20, set in a page of one, with the repository's `nameWithOwner` added by hand.
    const RENOVATE_PAGE: &str = include_str!("fixtures/renovate_app_issue_page.json");

    /// `rust-lang/rustfmt#7288`, assigned to `jieyouxu`, as this query read it on 2026-12-20, set
    /// in a page of one, body cut short.
    const ASSIGNED_PAGE: &str = include_str!("fixtures/rustfmt_assigned_issue_page.json");

    fn read_page_as(page: &str, owner: &str, name: &str, username: &str) -> Vec<Issue> {
        let answer: GraphQlAnswer<WireData> = serde_json::from_str(page).unwrap();
        let repo = RepoSlug::new(owner, name);
        let mut contradictory = Vec::new();
        answer
            .data
            .unwrap()
            .repository
            .unwrap()
            .issues
            .nodes
            .into_iter()
            .flatten()
            .map(|node| to_domain_issue(node, &repo, username, &mut contradictory).unwrap())
            .collect()
    }

    fn read_page(page: &str, owner: &str, name: &str) -> Vec<Issue> {
        read_page_as(page, owner, name, "alice")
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
        assert_eq!(issue.repo, RepoSlug::new("ooloth", "hub"));
        assert_eq!(issue.url, "https://github.com/ooloth/hub/issues/361");
        assert_eq!(issue.author, "ooloth");
        assert_eq!(issue.labels, vec!["bug"]);
        assert_eq!(issue.urgency, Urgency::Low);
    }

    #[test]
    fn an_issue_keeps_its_body_as_github_sent_it() {
        let issue = read_page(ASSIGNED_PAGE, "rust-lang", "rustfmt").remove(0);
        assert_eq!(
            issue.body.as_deref(),
            Some("> Interesting. Can you double-check if `tests/rustfmt/main.r")
        );
    }

    #[test]
    fn an_issue_assigned_to_me_ranks_medium() {
        let issue = read_page_as(ASSIGNED_PAGE, "rust-lang", "rustfmt", "jieyouxu").remove(0);
        assert_eq!(issue.urgency, Urgency::Medium);
    }

    #[test]
    fn an_issue_assigned_to_someone_else_ranks_low() {
        let issue = read_page_as(ASSIGNED_PAGE, "rust-lang", "rustfmt", "alice").remove(0);
        assert_eq!(issue.urgency, Urgency::Low);
    }

    #[test]
    fn a_sub_issue_names_the_issues_above_it_with_their_state_and_blockers() {
        assert_eq!(
            hub_issue(366).relations.ancestors,
            vec![Ancestor {
                issue: hub(327),
                state: IssueState::Open,
                open_blockers: 0,
            }]
        );
    }

    #[test]
    fn an_issue_with_no_parent_names_none() {
        assert_eq!(hub_issue(327).relations.ancestors, vec![]);
    }

    #[test]
    fn a_chain_of_parents_is_read_nearest_first() {
        let mut answer: Value = serde_json::from_str(HUB_PAGE).unwrap();
        answer["data"]["repository"]["issues"]["nodes"][0]["parent"]["parent"] = json!({
            "number": 7,
            "repository": { "nameWithOwner": "o/elsewhere" },
            "state": "CLOSED",
            "issueDependenciesSummary": { "blockedBy": 2 },
            "parent": null
        });
        let issue = read_page(&answer.to_string(), "ooloth", "hub").remove(0);
        let above: Vec<(IssueRef, IssueState, u32)> = issue
            .relations
            .ancestors
            .into_iter()
            .map(|a| (a.issue, a.state, a.open_blockers))
            .collect();
        assert_eq!(
            above,
            vec![
                (hub(327), IssueState::Open, 0),
                (
                    IssueRef::GitHub {
                        repo: RepoSlug::new("o", "elsewhere"),
                        number: 7
                    },
                    IssueState::Closed,
                    2
                ),
            ]
        );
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

    // ── a server that answers like GitHub ─────────────────────────────────────

    /// An issue numbered `number` in `o/r`, under `parent` when it names one, holding `sub_issues`.
    fn node(number: u64, parent: Option<&str>, sub_issues: &[&str]) -> Value {
        let issue_ref = |name: &str| {
            let (repo, number) = name.split_once('#').unwrap();
            json!({ "number": number.parse::<u64>().unwrap(), "repository": { "nameWithOwner": repo } })
        };
        let ancestor = |name: &str| {
            let mut above = issue_ref(name);
            above["state"] = json!("OPEN");
            above["issueDependenciesSummary"] = json!({ "blockedBy": 0 });
            above["parent"] = Value::Null;
            above
        };
        json!({
            "number": number,
            "title": "t",
            "url": format!("https://github.com/o/r/issues/{number}"),
            "createdAt": "2026-01-01T00:00:00Z",
            "body": "b",
            "author": { "login": "bob" },
            "labels": { "nodes": [] },
            "assignees": { "nodes": [] },
            "parent": parent.map(ancestor),
            "subIssuesSummary": { "total": sub_issues.len(), "completed": 0 },
            "subIssues": { "nodes": sub_issues.iter().map(|name| issue_ref(name)).collect::<Vec<_>>() },
            "issueDependenciesSummary": { "blockedBy": 0 }
        })
    }

    /// A page of `nodes` from the repository GitHub calls `name`, with another page after it when
    /// `next` names its cursor.
    fn page(name: &str, nodes: &[Value], next: Option<&str>) -> Value {
        json!({ "data": { "repository": {
            "nameWithOwner": name,
            "issues": {
                "pageInfo": { "hasNextPage": next.is_some(), "endCursor": next },
                "nodes": nodes
            }
        }}})
    }

    /// A page of one issue numbered `number`, with another page after it when `next` names its
    /// cursor.
    fn page_of_one(number: u64, next: Option<&str>) -> Value {
        page("o/r", &[node(number, None, &[])], next)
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

    /// Answers each repository's first page with what `answers` holds for its name, after the
    /// delay given with it.
    struct ByRepo {
        answers: HashMap<String, (std::time::Duration, ResponseTemplate)>,
    }

    impl Respond for ByRepo {
        fn respond(&self, request: &Request) -> ResponseTemplate {
            let body: Value = serde_json::from_slice(&request.body).unwrap();
            let repo = format!(
                "{}/{}",
                body["variables"]["owner"].as_str().unwrap(),
                body["variables"]["name"].as_str().unwrap()
            );
            let (delay, answer) = self.answers[&repo].clone();
            answer.set_delay(delay)
        }
    }

    async fn serve(answers: impl Respond + 'static) -> MockServer {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/graphql"))
            .respond_with(answers)
            .mount(&server)
            .await;
        server
    }

    async fn answering(body: Value) -> MockServer {
        serve(ResponseTemplate::new(200).set_body_json(body)).await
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

    async fn read(server: &MockServer, repos: &[&str]) -> IssueRead {
        read_within(server, repos, std::time::Duration::from_secs(30)).await
    }

    async fn read_within(
        server: &MockServer,
        repos: &[&str],
        within: std::time::Duration,
    ) -> IssueRead {
        let repos: Vec<String> = repos.iter().map(|repo| (*repo).to_string()).collect();
        issues_from(&server.uri(), "t", &repos, "alice", within).await
    }

    fn numbers(read: &IssueRead) -> Vec<u64> {
        read.issues.iter().map(|issue| issue.number).collect()
    }

    fn failures(read: &IssueRead) -> Vec<String> {
        read.failed
            .iter()
            .map(|failure| format!("{}: {:#}", failure.repo, failure.error))
            .collect()
    }

    // ── paging ────────────────────────────────────────────────────────────────

    #[tokio::test]
    async fn the_listing_follows_pages_until_github_says_none_follow() {
        let server = serve(Pages { last: 3 }).await;
        let read = read(&server, &["o/r"]).await;
        assert_eq!(numbers(&read), vec![1, 2, 3]);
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
        let _read = read(&server, &["owner/name"]).await;
        let body = request_bodies(&server).await.remove(0);
        assert_eq!(body["variables"]["owner"], "owner");
        assert_eq!(body["variables"]["name"], "name");
    }

    #[tokio::test]
    async fn a_repository_with_more_pages_than_hub_reads_fails_naming_it() {
        let server = serve(Pages { last: u64::MAX }).await;
        let read = read(&server, &["o/r"]).await;
        assert_eq!(
            failures(&read),
            vec![format!(
                "o/r: o/r has more than {MAX_PAGES} pages of open issues, more than hub reads in one refresh"
            )]
        );
        assert_eq!(request_bodies(&server).await.len(), MAX_PAGES);
    }

    #[tokio::test]
    async fn a_refused_query_fails_its_repository_with_githubs_reason() {
        let server = answering(json!({
            "data": { "repository": null },
            "errors": [{ "message": "Could not resolve to a Repository" }]
        }))
        .await;
        let read = read(&server, &["o/r"]).await;
        assert_eq!(
            failures(&read),
            vec!["o/r: GitHub returned no issues for page 1 of o/r: Could not resolve to a Repository"]
        );
    }

    #[tokio::test]
    async fn an_issue_listed_on_two_pages_is_kept_once_and_counted() {
        struct Twice;
        impl Respond for Twice {
            fn respond(&self, request: &Request) -> ResponseTemplate {
                let body: Value = serde_json::from_slice(&request.body).unwrap();
                let answer = match body["variables"]["after"].as_str() {
                    None => page("o/r", &[node(2, None, &[]), node(1, None, &[])], Some("c")),
                    Some(_) => page("o/r", &[node(1, None, &[])], None),
                };
                ResponseTemplate::new(200).set_body_json(answer)
            }
        }
        let server = serve(Twice).await;
        let read = read(&server, &["o/r"]).await;
        assert_eq!(numbers(&read), vec![2, 1]);
        assert_eq!(read.recovered.duplicates, 1);
    }

    // ── faults a read recovers from ───────────────────────────────────────────

    #[tokio::test]
    async fn errors_beside_data_keep_the_page_and_are_noted() {
        let mut answer = page("o/r", &[node(1, None, &[]), node(2, None, &[])], None);
        answer["errors"] =
            json!([{ "message": "Resource protected by organization SAML enforcement." }]);
        let server = answering(answer).await;
        let read = read(&server, &["o/r"]).await;
        assert_eq!(numbers(&read), vec![1, 2]);
        assert_eq!(
            read.recovered.page_errors,
            vec![PageErrors {
                repo: RepoSlug::new("o", "r"),
                page: 1,
                messages: vec!["Resource protected by organization SAML enforcement.".to_string()],
            }]
        );
    }

    #[tokio::test]
    async fn an_issue_github_sent_as_null_is_skipped_and_counted() {
        let server = answering(page("o/r", &[Value::Null, node(2, None, &[])], None)).await;
        let read = read(&server, &["o/r"]).await;
        assert_eq!(numbers(&read), vec![2]);
        assert_eq!(
            read.recovered.unreadable_issues,
            vec![UnreadableIssues {
                repo: RepoSlug::new("o", "r"),
                count: 1
            }]
        );
    }

    #[tokio::test]
    async fn a_sub_issue_github_sent_as_null_is_left_out_of_the_order() {
        let mut epic = node(1, None, &["o/r#2", "o/r#3"]);
        epic["subIssues"]["nodes"][0] = Value::Null;
        let server = answering(page("o/r", &[epic], None)).await;
        let read = read(&server, &["o/r"]).await;
        assert_eq!(
            read.issues[0].relations.sub_issue_order,
            vec![IssueRef::GitHub {
                repo: RepoSlug::new("o", "r"),
                number: 3
            }]
        );
    }

    #[tokio::test]
    async fn more_completed_than_total_sub_issues_counts_none_open_and_is_noted() {
        let mut odd = node(1, None, &[]);
        odd["subIssuesSummary"] = json!({ "total": 2, "completed": 3 });
        let server = answering(page("o/r", &[odd, node(2, None, &[])], None)).await;
        let read = read(&server, &["o/r"]).await;
        assert_eq!(numbers(&read), vec![1, 2]);
        assert_eq!(read.issues[0].relations.open_sub_issues, 0);
        assert_eq!(
            read.recovered.contradictory_counts,
            vec![IssueRef::GitHub {
                repo: RepoSlug::new("o", "r"),
                number: 1
            }]
        );
    }

    #[tokio::test]
    async fn a_renamed_repository_keeps_its_configured_name_for_its_issues_and_links() {
        let server = answering(page(
            "o/new",
            &[node(2, Some("o/new#1"), &[]), node(1, None, &["o/new#2"])],
            None,
        ))
        .await;
        let read = read(&server, &["o/old"]).await;
        let old = |number| IssueRef::GitHub {
            repo: RepoSlug::new("o", "old"),
            number,
        };
        assert_eq!(read.issues[0].repo, RepoSlug::new("o", "old"));
        assert_eq!(read.issues[0].relations.parent(), Some(&old(1)));
        assert_eq!(read.issues[1].relations.sub_issue_order, vec![old(2)]);
        assert_eq!(
            read.recovered.renamed,
            vec![Renamed {
                configured: RepoSlug::new("o", "old"),
                on_github: RepoSlug::new("o", "new"),
            }]
        );
    }

    // ── several repositories ──────────────────────────────────────────────────

    #[tokio::test]
    async fn repositories_come_back_in_the_order_given_however_they_finish() {
        let answers = HashMap::from([
            (
                "o/a".to_string(),
                (
                    std::time::Duration::from_millis(200),
                    ResponseTemplate::new(200).set_body_json(page(
                        "o/a",
                        &[node(1, None, &[])],
                        None,
                    )),
                ),
            ),
            (
                "o/b".to_string(),
                (
                    std::time::Duration::ZERO,
                    ResponseTemplate::new(200).set_body_json(page(
                        "o/b",
                        &[node(2, None, &[])],
                        None,
                    )),
                ),
            ),
        ]);
        let server = serve(ByRepo { answers }).await;
        let read = read(&server, &["o/a", "o/b"]).await;
        assert_eq!(numbers(&read), vec![1, 2]);
    }

    #[tokio::test]
    async fn a_repository_that_fails_leaves_the_others_read() {
        let answers = HashMap::from([
            (
                "o/a".to_string(),
                (std::time::Duration::ZERO, ResponseTemplate::new(502)),
            ),
            (
                "o/b".to_string(),
                (
                    std::time::Duration::ZERO,
                    ResponseTemplate::new(200).set_body_json(page(
                        "o/b",
                        &[node(2, None, &[])],
                        None,
                    )),
                ),
            ),
        ]);
        let server = serve(ByRepo { answers }).await;
        let read = read(&server, &["o/a", "o/b"]).await;
        assert_eq!(numbers(&read), vec![2]);
        let failed: Vec<&str> = read.failed.iter().map(|f| f.repo.as_str()).collect();
        assert_eq!(failed, vec!["o/a"]);
    }

    #[tokio::test]
    async fn a_repository_hub_toml_names_without_an_owner_fails_and_github_is_not_asked() {
        let server = serve(Pages { last: 1 }).await;
        let read = read(&server, &["nodash"]).await;
        let failed: Vec<&str> = read.failed.iter().map(|f| f.repo.as_str()).collect();
        assert_eq!(failed, vec!["nodash"]);
        assert_eq!(request_bodies(&server).await.len(), 0);
    }

    // ── a deadline ────────────────────────────────────────────────────────────

    #[tokio::test]
    async fn a_repository_still_reading_at_the_deadline_fails_alone_and_the_read_returns() {
        let answers = HashMap::from([
            (
                "o/slow".to_string(),
                (
                    std::time::Duration::from_secs(5),
                    ResponseTemplate::new(200).set_body_json(page(
                        "o/slow",
                        &[node(1, None, &[])],
                        None,
                    )),
                ),
            ),
            (
                "o/fast".to_string(),
                (
                    std::time::Duration::ZERO,
                    ResponseTemplate::new(200).set_body_json(page(
                        "o/fast",
                        &[node(2, None, &[])],
                        None,
                    )),
                ),
            ),
        ]);
        let server = serve(ByRepo { answers }).await;
        let started = std::time::Instant::now();
        let read = read_within(
            &server,
            &["o/slow", "o/fast"],
            std::time::Duration::from_millis(300),
        )
        .await;
        assert!(
            started.elapsed() < std::time::Duration::from_secs(4),
            "the read waited {:?} for the slow repository",
            started.elapsed()
        );
        assert_eq!(numbers(&read), vec![2]);
        assert_eq!(
            failures(&read),
            vec!["o/slow: o/slow's issues did not finish within 300ms"]
        );
    }
}
