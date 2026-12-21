use anyhow::{Context, Result};
use domain::pr_activity::Requested;
use domain::{
    ChangedFile, CiStatus, FilePatch, GithubPrsRepo, Involvement, MergeBlocker, MergeReadiness,
    PrKind, PullRequest, RepoAuthorRules, RepoSlug, ReviewComment, ReviewDecision, ReviewThread,
    Urgency,
};
use futures::StreamExt;
use serde::Deserialize;

use super::super::age;
use super::super::graphql::MAX_IN_FLIGHT;
use super::activity::{activity, ActivityNodes, ACTIVITY_FIELDS};
use super::author_search::{everyone_in, external_searches, SearchScope};
use super::search::matching_prs;

const GITHUB_API: &str = "https://api.github.com";

/// The longest one request to GitHub may take. It is longer than GitHub's own limit of 10 s, so
/// GitHub's answer to a slow query still arrives, and shorter than the refresh's limit for a
/// whole source. A stalled request for IDs or fields fails the search and says which; a stalled
/// patch read leaves that pull request's files [`FilePatch::Unread`], as any failed patch read does.
const REQUEST_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(20);

// ── GraphQL query ─────────────────────────────────────────────────────────────

/// The query for the fields of the pull requests its `$ids` names: every field a [`PrNode`] is
/// read from.
fn fields_query() -> String {
    format!(
        "query($ids: [ID!]!) {{ nodes(ids: $ids) {{ ... on PullRequest {{
            number title url body
            author {{ __typename login }} authorAssociation
            createdAt isDraft reviewDecision mergeStateStatus
            headRefName baseRefName
            repository {{ nameWithOwner }}
            assignees(first: 10) {{ nodes {{ login }} }}
            commits(last: 1) {{ nodes {{ commit {{ statusCheckRollup {{ state }} }} }} }}
            files(first: 100) {{ totalCount nodes {{ path additions deletions }} }}
            comments(first: 50) {{ nodes {{ author {{ login }} createdAt body }} }}
            {ACTIVITY_FIELDS}
        }} }} }}"
    )
}

// ── GraphQL response types ────────────────────────────────────────────────────

/// A pull request as GitHub answers [`fields_query`].
#[derive(Deserialize)]
struct PrNode {
    number: u64,
    title: String,
    url: String,
    body: Option<String>,
    /// `None` when the author's account was deleted.
    author: Option<PrNodeAuthor>,
    /// What the author is to the repository, such as `MEMBER`.
    #[serde(rename = "authorAssociation")]
    author_association: String,
    #[serde(rename = "createdAt")]
    created_at: String,
    #[serde(rename = "isDraft")]
    is_draft: bool,
    #[serde(rename = "reviewDecision")]
    review_decision: Option<String>,
    repository: PrRepository,
    assignees: PrAssignees,
    #[serde(rename = "headRefName")]
    head_ref_name: String,
    #[serde(rename = "baseRefName")]
    base_ref_name: String,
    #[serde(default)]
    commits: CommitConnection,
    #[serde(default)]
    files: FileConnection,
    #[serde(default)]
    comments: PrCommentConnection,
    #[serde(default)]
    #[serde(rename = "mergeStateStatus")]
    merge_state_status: Option<String>,
    #[serde(flatten)]
    activity: ActivityNodes,
}

#[derive(Deserialize)]
struct PrAuthor {
    login: String,
}

/// A pull request's author, with the kind of account, which tells Dependabot's app from a user
/// who took the same login.
#[derive(Deserialize)]
struct PrNodeAuthor {
    #[serde(rename = "__typename")]
    typename: String,
    login: String,
}

/// The login GitHub shows for an account that was deleted.
const DELETED_ACCOUNT: &str = "ghost";

/// The author's login, or the one GitHub shows when the account was deleted.
fn login_or_ghost(login: Option<String>) -> String {
    match login {
        Some(login) => login,
        None => DELETED_ACCOUNT.to_string(),
    }
}

#[derive(Deserialize)]
struct PrRepository {
    #[serde(rename = "nameWithOwner")]
    name_with_owner: String,
}

#[derive(Deserialize)]
struct PrAssignees {
    nodes: Vec<PrAssignee>,
}

#[derive(Deserialize)]
struct PrAssignee {
    login: String,
}

#[derive(Deserialize, Default)]
struct CommitConnection {
    nodes: Vec<CommitNode>,
}

#[derive(Deserialize)]
struct CommitNode {
    commit: CommitObject,
}

#[derive(Deserialize)]
struct CommitObject {
    #[serde(rename = "statusCheckRollup")]
    status_check_rollup: Option<StatusCheckRollup>,
}

#[derive(Deserialize)]
struct StatusCheckRollup {
    state: String,
}

#[derive(Deserialize, Default)]
struct FileConnection {
    #[serde(rename = "totalCount")]
    total_count: u32,
    nodes: Vec<FileNode>,
}

#[derive(Deserialize)]
struct FileNode {
    path: String,
    additions: u32,
    deletions: u32,
}

#[derive(Deserialize)]
struct PrFileEntry {
    filename: String,
    #[serde(default)]
    patch: Option<String>,
}

#[derive(Deserialize, Default)]
struct PrCommentConnection {
    nodes: Vec<PrCommentNode>,
}

#[derive(Deserialize)]
struct PrCommentNode {
    /// `None` when the commenter's account was deleted.
    author: Option<PrAuthor>,
    #[serde(rename = "createdAt")]
    created_at: String,
    body: String,
}

// ── Public fetch functions ────────────────────────────────────────────────────

/// Returns PRs across the given repos where review has been requested from the token's owner
/// (`@me`).
///
/// # Errors
/// Returns an error if the GitHub API is unreachable, returns a non-2xx response, refuses the
/// query, or cannot be read for every pull request the search matches.
pub async fn prs_awaiting_review(
    token: &str,
    repos: &[GithubPrsRepo],
    github_username: &str,
) -> Result<Vec<PullRequest>> {
    fetch_prs(
        GITHUB_API,
        token,
        &Search {
            query: "is:open is:pr review-requested:@me",
            urgency: Urgency::High,
            kind: PrKind::ToReview,
            only_assigned_to_me: false,
        },
        &everyone_in(repos),
        github_username,
    )
    .await
}

/// Returns open non-draft PRs across the given repos not authored by the token's owner (`@me`) and
/// not where the owner's review was explicitly requested, by the authors each repo's rules show.
///
/// Repos that share rules share one search, narrowed as `author_search` describes.
///
/// # Errors
/// Returns an error if the GitHub API is unreachable, returns a non-2xx response, refuses the
/// query, or cannot be read for every pull request the search matches.
pub async fn external_prs(
    token: &str,
    repos: &[GithubPrsRepo],
    github_username: &str,
) -> Result<Vec<PullRequest>> {
    external_prs_from(GITHUB_API, token, repos, github_username).await
}

async fn external_prs_from(
    base: &str,
    token: &str,
    repos: &[GithubPrsRepo],
    me: &str,
) -> Result<Vec<PullRequest>> {
    // `-author:@me` also keeps a misspelled exclusion from emptying the search, as
    // `docs/constraints.md` records: a negated login GitHub does not know is ignored only beside
    // another `-author:`.
    let search = Search {
        query: "is:open is:pr -is:draft -author:@me -review-requested:@me",
        urgency: Urgency::Medium,
        kind: PrKind::External,
        only_assigned_to_me: false,
    };
    fetch_prs(base, token, &search, &external_searches(repos), me).await
}

/// Returns open non-draft PRs across the given repos authored by the token's owner (`@me`),
/// excluding any PR assigned to someone other than `github_username`.
///
/// # Errors
/// Returns an error if the GitHub API is unreachable, returns a non-2xx response, refuses the
/// query, or cannot be read for every pull request the search matches.
pub async fn my_open_prs(
    token: &str,
    repos: &[GithubPrsRepo],
    github_username: &str,
) -> Result<Vec<PullRequest>> {
    fetch_prs(
        GITHUB_API,
        token,
        &Search {
            query: "is:open is:pr -is:draft author:@me",
            urgency: Urgency::High,
            kind: PrKind::Mine,
            only_assigned_to_me: true,
        },
        &everyone_in(repos),
        github_username,
    )
    .await
}

/// Returns open draft PRs across the given repos authored by the token's owner (`@me`), excluding
/// any PR assigned to someone other than `github_username`.
///
/// # Errors
/// Returns an error if the GitHub API is unreachable, returns a non-2xx response, refuses the
/// query, or cannot be read for every pull request the search matches.
pub async fn my_draft_prs(
    token: &str,
    repos: &[GithubPrsRepo],
    github_username: &str,
) -> Result<Vec<PullRequest>> {
    fetch_prs(
        GITHUB_API,
        token,
        &Search {
            query: "is:open is:pr is:draft author:@me",
            urgency: Urgency::Medium,
            kind: PrKind::Mine,
            only_assigned_to_me: true,
        },
        &everyone_in(repos),
        github_username,
    )
    .await
}

/// One search for pull requests, and what the pull requests it finds are to me.
struct Search {
    query: &'static str,
    urgency: Urgency,
    kind: PrKind,
    /// Whether a pull request assigned to someone else is left out.
    only_assigned_to_me: bool,
}

/// The pull requests `search` finds in each of `scopes`, as `me` sees them, with their changed
/// files' patches. `base` is GitHub's API root.
///
/// For n matches across every scope this waits on each scope's ID pages, ⌈n/100⌉ of them one after
/// another, with up to six scopes read at once (1.5 to 2.3 s a page), then ⌈n/10⌉ reads of fields six at a
/// time (2.4 to 3.2 s each), then n reads of patches six at a time (0.4 to 0.6 s each), with the
/// page size, group size and limit set in `search.rs` and the times read on 2026-11-30 (issue
/// #437). By those figures it passes the refresh's limit of 60 s for one source at about 400
/// matches.
async fn fetch_prs(
    base: &str,
    token: &str,
    search: &Search,
    scopes: &[SearchScope],
    me: &str,
) -> Result<Vec<PullRequest>> {
    let scopes: Vec<&SearchScope> = scopes
        .iter()
        .filter(|scope| !scope.repos.is_empty())
        .collect();
    if scopes.is_empty() {
        return Ok(vec![]);
    }
    let repos: Vec<GithubPrsRepo> = scopes
        .iter()
        .flat_map(|scope| scope.repos.clone())
        .collect();
    let queries: Vec<String> = scopes
        .iter()
        .map(|scope| scope.query(search.query))
        .collect();
    let client = reqwest::Client::builder()
        .timeout(REQUEST_TIMEOUT)
        .build()
        .context("failed to build the GitHub client")?;
    let nodes = matching_prs(&client, base, token, &queries, &fields_query()).await?;
    let mut prs = nodes_to_prs(nodes, search, me, &repos)?;
    enrich_with_file_patches(&client, base, token, &mut prs).await;
    Ok(prs)
}

// ── Conversion ────────────────────────────────────────────────────────────────

fn nodes_to_prs(
    nodes: Vec<PrNode>,
    search: &Search,
    me: &str,
    repos: &[GithubPrsRepo],
) -> Result<Vec<PullRequest>> {
    let mut shown = Vec::new();
    for node in nodes {
        if search.only_assigned_to_me
            && !node
                .assignees
                .nodes
                .iter()
                .all(|a| a.login.eq_ignore_ascii_case(me))
        {
            continue;
        }
        let rules = rules_for(repos, &node.repository.name_with_owner)?;
        let requests_cut_short = node.activity.requests_cut_short();
        let pr = node_to_pr(node, search, me)?;
        if rules.shows(&pr.author, involvement(&pr, requests_cut_short)) {
            shown.push(pr);
        }
    }
    Ok(shown)
}

/// The rules of the repo GitHub calls `name_with_owner`, whatever case either spells it in.
///
/// # Errors
/// Returns an error when the search answered with a pull request from a repo it was not asked
/// about, which only a change in how GitHub reads the query could cause.
fn rules_for(repos: &[GithubPrsRepo], name_with_owner: &str) -> Result<RepoAuthorRules> {
    repos
        .iter()
        .find(|r| r.repo.eq_ignore_ascii_case(name_with_owner))
        .map(|r| r.rules.clone())
        .ok_or_else(|| {
            anyhow::anyhow!("the search answered with a pull request from {name_with_owner}, which it was not asked about")
        })
}

/// How `pr` involves me. A review request it holds beyond the ones read could be to me by name,
/// so when the requests read were `cut_short` it counts as asking me by name: showing an excluded
/// author's pull request is the safer mistake than hiding a request to me.
fn involvement(pr: &PullRequest, cut_short: bool) -> Involvement {
    match pr.kind {
        PrKind::Mine => Involvement::Wrote,
        PrKind::ToReview if cut_short || requests_me_by_name(pr) => Involvement::AskedByName,
        PrKind::ToReview => Involvement::AskedThroughTeam,
        PrKind::External => Involvement::Uninvolved,
    }
}

/// Whether `pr` asks me for a review by name, rather than only through a team.
fn requests_me_by_name(pr: &PullRequest) -> bool {
    pr.activity
        .requests
        .iter()
        .any(|request| matches!(request, Requested::Me))
}

fn node_to_pr(node: PrNode, search: &Search, me: &str) -> Result<PullRequest> {
    let (owner, repo) = node
        .repository
        .name_with_owner
        .split_once('/')
        .ok_or_else(|| {
            anyhow::anyhow!(
                "expected 'owner/repo', got: {}",
                node.repository.name_with_owner
            )
        })?;

    let author_trust = domain::AuthorTrust::parse(
        &node.author_association,
        node.author
            .as_ref()
            .map(|a| (a.typename.as_str(), a.login.as_str())),
    );
    let author = login_or_ghost(node.author.map(|a| a.login));
    let activity = activity(&node.activity, me, &author);
    let threads = node.activity.review_threads.nodes;

    let thread_comment_count: usize = threads.iter().map(|t| t.comments.nodes.len()).sum();
    let total_comments = thread_comment_count + node.comments.nodes.len();
    let comment_count = u32::try_from(total_comments).context("comment count overflow")?;

    Ok(PullRequest {
        number: node.number,
        title: node.title,
        repo: RepoSlug::new(owner, repo),
        url: node.url,
        body: node.body,
        ci_status: node
            .commits
            .nodes
            .first()
            .and_then(|c| c.commit.status_check_rollup.as_ref())
            .and_then(|r| parse_ci_state(&r.state)),
        total_changed_files: node.files.total_count,
        changed_files: node
            .files
            .nodes
            .into_iter()
            .map(|f| ChangedFile {
                path: f.path,
                additions: f.additions,
                deletions: f.deletions,
                patch: FilePatch::Unread,
            })
            .collect(),
        review_threads: threads
            .into_iter()
            .filter(|t| !t.is_resolved && t.diff_side == "RIGHT")
            .map(|t| ReviewThread {
                path: t.path,
                line: t.line,
                comments: t
                    .comments
                    .nodes
                    .into_iter()
                    .map(|c| ReviewComment {
                        author: login_or_ghost(c.author.map(|a| a.login)),
                        age: age(&c.created_at),
                        body: c.body,
                    })
                    .collect(),
            })
            .collect(),
        pr_comments: node
            .comments
            .nodes
            .into_iter()
            .map(|c| ReviewComment {
                author: login_or_ghost(c.author.map(|a| a.login)),
                age: age(&c.created_at),
                body: c.body,
            })
            .collect(),
        age: age(&node.created_at),
        urgency: search.urgency,
        kind: search.kind,
        draft: node.is_draft,
        author,
        author_trust,
        review_decision: parse_review_decision(node.review_decision.as_deref()),
        comment_count,
        head_branch: node.head_ref_name,
        base_branch: node.base_ref_name,
        merge_readiness: parse_merge_readiness(node.merge_state_status.as_deref()),
        activity,
    })
}

/// Each changed file's diff in `repo`'s pull request `number`, by path, `None` for a file GitHub
/// sent no diff for.
async fn fetch_file_patches(
    client: &reqwest::Client,
    base: &str,
    token: &str,
    repo: &str,
    number: u64,
) -> Result<std::collections::HashMap<String, Option<String>>> {
    let entries: Vec<PrFileEntry> = client
        .get(format!("{base}/repos/{repo}/pulls/{number}/files"))
        .query(&[("per_page", "100")])
        .bearer_auth(token)
        .header("User-Agent", "hub-cli")
        .header("Accept", "application/vnd.github.v3+json")
        .send()
        .await
        .context("failed to reach GitHub API for PR files")?
        .error_for_status()
        .context("GitHub API error fetching PR files")?
        .json()
        .await
        .context("failed to parse PR files response")?;
    Ok(entries.into_iter().map(|e| (e.filename, e.patch)).collect())
}

/// Reads each pull request's diffs into its changed files. A file whose diff could not be read
/// stays [`FilePatch::Unread`], so the detail pane says so rather than showing no diff.
async fn enrich_with_file_patches(
    client: &reqwest::Client,
    base: &str,
    token: &str,
    prs: &mut [PullRequest],
) {
    let requests: Vec<_> = prs
        .iter()
        .map(|pr| {
            let token = token.to_string();
            let repo = pr.repo.to_string();
            let number = pr.number;
            async move { fetch_file_patches(client, base, &token, &repo, number).await }
        })
        .collect();

    let all_patches: Vec<_> = futures::stream::iter(requests)
        .buffered(MAX_IN_FLIGHT)
        .collect()
        .await;

    for (pr, patches) in prs.iter_mut().zip(all_patches) {
        let Ok(patches) = patches else { continue };
        for file in &mut pr.changed_files {
            match patches.get(&file.path) {
                Some(Some(diff)) => file.patch = FilePatch::Diff(diff.clone()),
                Some(None) => file.patch = FilePatch::NoDiff,
                None => {}
            }
        }
    }
}

// ── Parsers ───────────────────────────────────────────────────────────────────

fn parse_ci_state(state: &str) -> Option<CiStatus> {
    match state {
        "SUCCESS" => Some(CiStatus::Success),
        "FAILURE" | "ERROR" => Some(CiStatus::Failure),
        "PENDING" | "EXPECTED" => Some(CiStatus::Pending),
        "NEUTRAL" => Some(CiStatus::Neutral),
        _ => None,
    }
}

/// `UNSTABLE` is ready: only checks that are not required are failing, and GitHub allows the merge.
fn parse_merge_readiness(s: Option<&str>) -> MergeReadiness {
    match s {
        Some("DIRTY") => MergeReadiness::Blocked(MergeBlocker::Conflict),
        Some("BEHIND") => MergeReadiness::Blocked(MergeBlocker::Behind),
        Some("BLOCKED") => MergeReadiness::Blocked(MergeBlocker::Blocked),
        Some("CLEAN" | "UNSTABLE" | "HAS_HOOKS") => MergeReadiness::Ready,
        _ => MergeReadiness::NotYetKnown,
    }
}

fn parse_review_decision(s: Option<&str>) -> Option<ReviewDecision> {
    match s? {
        "APPROVED" => Some(ReviewDecision::Approved),
        "CHANGES_REQUESTED" => Some(ReviewDecision::ChangesRequested),
        "REVIEW_REQUIRED" => Some(ReviewDecision::ReviewRequired),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_github::{
        finding, graphql_bodies, node_json, numbered, numbered_up_to, reads_fields, requested_ids,
        serve, FieldsAnswer, Timing,
    };
    use super::*;
    use domain::pr_activity::Participant;
    use rstest::rstest;

    // ── parse_ci_state ────────────────────────────────────────────────────────

    #[rstest]
    #[case("SUCCESS", Some(CiStatus::Success))]
    #[case("FAILURE", Some(CiStatus::Failure))]
    #[case("ERROR", Some(CiStatus::Failure))]
    #[case("PENDING", Some(CiStatus::Pending))]
    #[case("EXPECTED", Some(CiStatus::Pending))]
    #[case("NEUTRAL", Some(CiStatus::Neutral))]
    #[case("", None)]
    #[case("UNKNOWN", None)]
    fn parse_ci_state_cases(#[case] input: &str, #[case] expected: Option<CiStatus>) {
        assert_eq!(parse_ci_state(input), expected);
    }

    // ── author trust ──────────────────────────────────────────────────────────

    /// A pull request's node with its author and association as GitHub answered them on
    /// 2026-12-16: ooloth/hub#452 by Dependabot and ooloth/hub#435 by its owner. The `MEMBER` and
    /// `CONTRIBUTOR` user cases put GitHub's other values in the same captured shape.
    #[rstest]
    #[case::dependabot(
        r#"{"__typename":"Bot","login":"dependabot"}"#,
        "CONTRIBUTOR",
        domain::AuthorTrust::Trusted(domain::TrustedAuthor::Dependabot)
    )]
    #[case::the_owner(
        r#"{"__typename":"User","login":"ooloth"}"#,
        "OWNER",
        domain::AuthorTrust::Trusted(domain::TrustedAuthor::Owner)
    )]
    #[case::a_member(
        r#"{"__typename":"User","login":"alice"}"#,
        "MEMBER",
        domain::AuthorTrust::Trusted(domain::TrustedAuthor::Member)
    )]
    #[case::a_contributor(r#"{"__typename":"User","login":"carol"}"#, "CONTRIBUTOR", domain::AuthorTrust::Untrusted(domain::GitHubAssociation::Reported("CONTRIBUTOR".to_string())))]
    #[case::an_unknown_value(r#"{"__typename":"User","login":"dave"}"#, "SOMETHING_NEW", domain::AuthorTrust::Untrusted(domain::GitHubAssociation::Reported("SOMETHING_NEW".to_string())))]
    fn author_trust_is_read_from_the_authors_account_and_association(
        #[case] author: &str,
        #[case] association: &str,
        #[case] expected: domain::AuthorTrust,
    ) {
        let mut json = node_json("x", "owner/a", &[], false);
        json["author"] = serde_json::from_str(author).unwrap();
        json["authorAssociation"] = serde_json::json!(association);
        let node: PrNode = serde_json::from_value(json).unwrap();
        let search = Search {
            query: "",
            urgency: Urgency::High,
            kind: PrKind::ToReview,
            only_assigned_to_me: false,
        };
        assert_eq!(
            node_to_pr(node, &search, "ooloth").unwrap().author_trust,
            expected
        );
    }

    #[test]
    fn a_pull_request_without_its_authors_association_fails_the_read() {
        let mut json = node_json("alice", "owner/a", &[], false);
        let _ = json.as_object_mut().unwrap().remove("authorAssociation");
        assert!(serde_json::from_value::<PrNode>(json).is_err());
    }

    // ── nodes_to_prs (assignee and author filtering) ─────────────────────────

    fn node(author: &str, repo: &str, assignees: &[&str]) -> PrNode {
        serde_json::from_value(node_json(author, repo, assignees, false)).unwrap()
    }

    fn search(kind: PrKind, only_assigned_to_me: bool) -> Search {
        Search {
            query: "is:open is:pr",
            urgency: Urgency::Medium,
            kind,
            only_assigned_to_me,
        }
    }

    /// `repo`, showing everyone but `exclude_authors`, or only `teammates` when there are any.
    fn pr_repo_with(repo: &str, teammates: &[&str], exclude_authors: &[&str]) -> GithubPrsRepo {
        let logins = |raws: &[&str]| -> Vec<domain::AuthorLogin> {
            raws.iter()
                .map(|raw| domain::AuthorLogin::parse(raw).unwrap())
                .collect()
        };
        let hub = domain::HubAuthorLists {
            teammates: logins(teammates),
            exclude_authors: vec![],
        };
        let lists = domain::RepoAuthorLists {
            teammates_only: !teammates.is_empty(),
            include_authors: vec![],
            exclude_authors: logins(exclude_authors),
        };
        GithubPrsRepo {
            repo: repo.into(),
            rules: RepoAuthorRules::new(&hub, &lists).unwrap(),
        }
    }

    fn pr_repo(repo: &str, exclude_authors: &[&str]) -> GithubPrsRepo {
        pr_repo_with(repo, &[], exclude_authors)
    }

    /// A pull request by `author` in `owner/a` asking `requested` for review by name.
    fn requesting(author: &str, requested: &str) -> PrNode {
        let mut json = node_json(author, "owner/a", &[], false);
        json["reviewRequests"] = serde_json::json!({ "totalCount": 1, "nodes": [
            { "requestedReviewer": { "__typename": "User", "login": requested } }
        ] });
        serde_json::from_value(json).unwrap()
    }

    #[rstest]
    #[case::unassigned(&[], 1)]
    #[case::assigned_to_me(&["alice"], 1)]
    #[case::assigned_to_me_in_another_case(&["Alice"], 1)]
    #[case::assigned_to_someone_else(&["bob"], 0)]
    fn my_pull_requests_assigned_to_someone_else_are_left_out(
        #[case] assignees: &[&str],
        #[case] kept: usize,
    ) {
        let result = nodes_to_prs(
            vec![node("alice", "owner/repo", assignees)],
            &search(PrKind::Mine, true),
            "alice",
            &[pr_repo("owner/repo", &[])],
        )
        .unwrap();
        assert_eq!(result.len(), kept);
    }

    #[rstest]
    #[case::author_excluded_in_its_repo(
        &["dependabot-preview"],
        vec![pr_repo("owner/a", &["dependabot-preview"])],
        0
    )]
    #[case::author_excluded_only_in_another_repo(
        &["dependabot"],
        vec![pr_repo("owner/b", &["dependabot"]), pr_repo("owner/a", &[])],
        1
    )]
    #[case::author_not_on_the_list(&["alice"], vec![pr_repo("owner/a", &["dependabot"])], 1)]
    #[case::no_list(&["alice", "bob"], vec![pr_repo("owner/a", &[])], 2)]
    #[case::bot_written_with_its_suffix(
        &["renovate"],
        vec![pr_repo("owner/a", &["renovate[bot]"])],
        0
    )]
    fn someone_elses_pull_request_is_left_out_only_when_its_repo_excludes_its_author(
        #[case] authors: &[&str],
        #[case] repos: Vec<GithubPrsRepo>,
        #[case] kept: usize,
    ) {
        let result = nodes_to_prs(
            authors
                .iter()
                .map(|author| node(author, "owner/a", &[]))
                .collect(),
            &search(PrKind::External, false),
            "me",
            &repos,
        )
        .unwrap();
        assert_eq!(result.len(), kept);
    }

    #[test]
    fn a_teammates_only_repo_leaves_out_someone_elses_pull_request_by_a_stranger() {
        let repos = [pr_repo_with("owner/a", &["alice"], &[])];
        let result = nodes_to_prs(
            vec![node("alice", "owner/a", &[]), node("zed", "owner/a", &[])],
            &search(PrKind::External, false),
            "me",
            &repos,
        )
        .unwrap();
        let authors: Vec<&str> = result.iter().map(|pr| pr.author.as_str()).collect();
        assert_eq!(authors, vec!["alice"]);
    }

    #[rstest::rstest]
    #[case::spelled_as_in_hub_toml("me")]
    #[case::spelled_in_another_case("ME")]
    fn an_excluded_author_who_asks_me_by_name_is_shown_however_my_login_is_spelled(
        #[case] requested_login: &str,
    ) {
        let repos = [pr_repo("owner/a", &["carol"])];
        let result = nodes_to_prs(
            vec![requesting("carol", requested_login)],
            &search(PrKind::ToReview, false),
            "me",
            &repos,
        )
        .unwrap();
        assert_eq!(result.len(), 1);
    }

    /// GitHub records the author's replies in their own threads as comment reviews.
    #[test]
    fn the_author_of_a_pull_request_is_not_one_of_its_commenters() {
        let mut json = node_json("carol", "owner/a", &[], false);
        json["latestReviews"] = serde_json::json!({ "nodes": [
            { "state": "COMMENTED", "author": { "__typename": "User", "login": "carol" }, "submittedAt": "2026-05-16T01:00:00Z" },
            { "state": "COMMENTED", "author": { "__typename": "User", "login": "bob" }, "submittedAt": "2026-05-16T02:00:00Z" }
        ] });

        let result = nodes_to_prs(
            vec![serde_json::from_value(json).unwrap()],
            &search(PrKind::ToReview, false),
            "me",
            &[pr_repo("owner/a", &[])],
        )
        .unwrap();

        assert_eq!(
            result[0].activity.commenters,
            vec![Participant::Person("bob".to_string())]
        );
    }

    #[test]
    fn an_excluded_author_who_asks_only_my_team_is_left_out() {
        let repos = [pr_repo("owner/a", &["carol"])];
        let result = nodes_to_prs(
            vec![requesting("carol", "someone-else")],
            &search(PrKind::ToReview, false),
            "me",
            &repos,
        )
        .unwrap();
        assert_eq!(result.len(), 0);
    }

    /// GitHub reads at most 20 review requests, so a request to me by name can sit past the ones
    /// read. Showing such a pull request is the safe mistake: hiding it would hide a request to me.
    #[test]
    fn an_excluded_authors_request_list_cut_short_before_me_still_shows() {
        let repos = [pr_repo("owner/a", &["carol"])];
        let mut json = node_json("carol", "owner/a", &[], false);
        json["reviewRequests"] = serde_json::json!({ "totalCount": 21, "nodes": [
            { "requestedReviewer": { "__typename": "User", "login": "someone-else" } }
        ] });

        let result = nodes_to_prs(
            vec![serde_json::from_value(json).unwrap()],
            &search(PrKind::ToReview, false),
            "me",
            &repos,
        )
        .unwrap();

        assert_eq!(result.len(), 1);
    }

    #[test]
    fn a_stranger_who_asks_my_team_is_shown_in_a_teammates_only_repo() {
        let repos = [pr_repo_with("owner/a", &["alice"], &[])];
        let result = nodes_to_prs(
            vec![requesting("zed", "someone-else")],
            &search(PrKind::ToReview, false),
            "me",
            &repos,
        )
        .unwrap();
        assert_eq!(result.len(), 1);
    }

    #[test]
    fn my_own_pull_request_is_shown_in_a_repo_that_excludes_me() {
        let repos = [pr_repo("owner/a", &["alice"])];
        let result = nodes_to_prs(
            vec![node("alice", "owner/a", &[])],
            &search(PrKind::Mine, true),
            "alice",
            &repos,
        )
        .unwrap();
        assert_eq!(result.len(), 1);
    }

    #[test]
    fn a_pull_request_from_a_repo_the_search_did_not_ask_about_fails_the_search() {
        let error = nodes_to_prs(
            vec![node("alice", "owner/elsewhere", &[])],
            &search(PrKind::External, false),
            "me",
            &[pr_repo("owner/a", &[])],
        )
        .unwrap_err();
        assert!(error.to_string().contains("owner/elsewhere"), "{error}");
    }

    #[test]
    fn a_repo_is_matched_whatever_case_github_spells_it_in() {
        let result = nodes_to_prs(
            vec![node("carol", "Owner/A", &[])],
            &search(PrKind::External, false),
            "me",
            &[pr_repo("owner/a", &["carol"])],
        )
        .unwrap();
        assert_eq!(result.len(), 0);
    }

    // ── drafts ────────────────────────────────────────────────────────────────

    /// A draft someone else opened and asked me to review stays theirs (#380).
    #[test]
    fn a_draft_keeps_the_kind_its_search_gave_it() {
        let draft: PrNode =
            serde_json::from_value(node_json("ada", "owner/repo", &[], true)).unwrap();

        let pr = node_to_pr(draft, &search(PrKind::ToReview, false), "me").unwrap();

        assert_eq!(pr.kind, PrKind::ToReview);
        assert!(pr.draft);
    }

    // ── parse_review_decision ─────────────────────────────────────────────────

    #[rstest]
    #[case(Some("APPROVED"), Some(ReviewDecision::Approved))]
    #[case(Some("CHANGES_REQUESTED"), Some(ReviewDecision::ChangesRequested))]
    #[case(Some("REVIEW_REQUIRED"), Some(ReviewDecision::ReviewRequired))]
    #[case(Some("SOMETHING_NEW"), None)]
    #[case(None, None)]
    fn a_review_decision_is_read_as_github_gave_it(
        #[case] input: Option<&str>,
        #[case] expected: Option<ReviewDecision>,
    ) {
        assert_eq!(parse_review_decision(input), expected);
    }

    // ── parse_merge_readiness ─────────────────────────────────────────────────

    #[rstest]
    #[case::conflict(Some("DIRTY"), MergeReadiness::Blocked(MergeBlocker::Conflict))]
    #[case::behind(Some("BEHIND"), MergeReadiness::Blocked(MergeBlocker::Behind))]
    #[case::blocked(Some("BLOCKED"), MergeReadiness::Blocked(MergeBlocker::Blocked))]
    #[case::clean(Some("CLEAN"), MergeReadiness::Ready)]
    #[case::failing_checks_not_required(Some("UNSTABLE"), MergeReadiness::Ready)]
    #[case::hooks(Some("HAS_HOOKS"), MergeReadiness::Ready)]
    #[case::not_computed_yet(Some("UNKNOWN"), MergeReadiness::NotYetKnown)]
    #[case::draft(Some("DRAFT"), MergeReadiness::NotYetKnown)]
    #[case::unrecognised(Some("SOMETHING_NEW"), MergeReadiness::NotYetKnown)]
    #[case::empty(Some(""), MergeReadiness::NotYetKnown)]
    #[case::absent(None, MergeReadiness::NotYetKnown)]
    fn a_merge_state_is_ready_only_when_github_says_nothing_blocks_it(
        #[case] state: Option<&str>,
        #[case] expected: MergeReadiness,
    ) {
        assert_eq!(parse_merge_readiness(state), expected);
    }

    // ── fetching ──────────────────────────────────────────────────────────────

    async fn fetch_mine(server: &wiremock::MockServer) -> Result<Vec<PullRequest>> {
        fetch_prs(
            &server.uri(),
            "token",
            &search(PrKind::Mine, true),
            &everyone_in(&[pr_repo("owner/repo", &[])]),
            "alice",
        )
        .await
    }

    async fn fetch_external(server: &wiremock::MockServer) -> Result<Vec<PullRequest>> {
        fetch_prs(
            &server.uri(),
            "token",
            &search(PrKind::External, false),
            &everyone_in(&[pr_repo("owner/repo", &[])]),
            "me",
        )
        .await
    }

    #[tokio::test]
    async fn a_refused_search_for_ids_fails_with_githubs_reason() {
        let mut github = finding(vec![]);
        github.search_answer = Some(serde_json::json!({
            "data": null,
            "errors": [{ "type": "MAX_NODE_LIMIT_EXCEEDED", "message": "This query requests up to 598,200 possible nodes which exceeds the maximum limit of 500,000." }]
        }));
        let server = serve(github).await;

        let error = fetch_mine(&server).await.unwrap_err();

        assert!(
            format!("{error:#}").contains("exceeds the maximum limit of 500,000"),
            "{error:#}"
        );
    }

    /// Whose move it is comes from the search alone: the search for IDs, the read of their
    /// fields, and a request per pull request for its changed files' patches, with no lookup of
    /// anything else.
    #[tokio::test]
    async fn a_refresh_reads_whose_move_it_is_from_the_search_alone() {
        let server = serve(finding(vec![node_json("alice", "owner/repo", &[], false)])).await;

        let prs = fetch_mine(&server).await.unwrap();

        let paths: Vec<String> = server
            .received_requests()
            .await
            .unwrap()
            .iter()
            .map(|request| request.url.path().to_string())
            .collect();
        assert_eq!(prs.len(), 1);
        assert_eq!(
            paths,
            ["/graphql", "/graphql", "/repos/owner/repo/pulls/1/files"],
            "{paths:?}"
        );
    }

    /// A field GitHub could not resolve for one pull request comes back as an error beside the
    /// data, and the rest of the search is still usable.
    #[tokio::test]
    async fn an_error_beside_data_still_returns_the_search() {
        let mut github = finding(vec![node_json("alice", "owner/repo", &[], false)]);
        github.fields_answer = FieldsAnswer::WithErrorBesideData;
        let server = serve(github).await;

        let prs = fetch_mine(&server).await.unwrap();

        assert_eq!(prs.len(), 1);
    }

    #[tokio::test]
    async fn a_search_matching_more_than_a_page_lists_every_match() {
        let server = serve(finding(numbered_up_to(150))).await;

        let prs = fetch_external(&server).await.unwrap();

        let numbers: Vec<u64> = prs.iter().map(|pr| pr.number).collect();
        assert_eq!(numbers, (1..=150).collect::<Vec<u64>>());
        let searches: Vec<serde_json::Value> = graphql_bodies(&server)
            .await
            .into_iter()
            .filter(|body| !reads_fields(body))
            .collect();
        assert_eq!(searches.len(), 2, "{searches:?}");
        assert_eq!(searches[0]["variables"]["after"], serde_json::Value::Null);
        assert_eq!(searches[1]["variables"]["after"], "100");
    }

    #[tokio::test]
    async fn each_read_of_fields_asks_for_at_most_ten_pull_requests_and_together_they_ask_for_every_match_once(
    ) {
        let server = serve(finding(numbered_up_to(25))).await;

        let _ = fetch_external(&server).await.unwrap();

        let mut groups: Vec<Vec<String>> = graphql_bodies(&server)
            .await
            .iter()
            .filter(|body| reads_fields(body))
            .map(requested_ids)
            .collect();
        // The groups are sent a few at a time, so they can arrive in any order.
        groups.sort_by_key(|group| pr_number(&group[0]));
        let sizes: Vec<usize> = groups.iter().map(Vec::len).collect();
        assert_eq!(sizes, [10, 10, 5]);
        let asked: Vec<String> = groups.into_iter().flatten().collect();
        let every_match: Vec<String> = (1..=25).map(|n| format!("PR_{n}")).collect();
        assert_eq!(asked, every_match);
    }

    #[tokio::test]
    async fn a_search_matching_nothing_reads_no_fields_and_lists_nothing() {
        let server = serve(finding(vec![])).await;

        let prs = fetch_external(&server).await.unwrap();

        assert!(prs.is_empty(), "{} pull requests", prs.len());
        let reads = graphql_bodies(&server)
            .await
            .into_iter()
            .filter(reads_fields)
            .count();
        assert_eq!(reads, 0);
    }

    #[tokio::test]
    async fn a_search_still_waiting_on_a_page_after_the_last_page_it_reads_fails_saying_how_far_it_got(
    ) {
        let mut github = finding(numbered_up_to(5));
        github.endless = true;
        let server = serve(github).await;

        let error = fetch_external(&server).await.unwrap_err();

        let message = format!("{error:#}");
        assert!(message.contains("matched 5 pull requests"), "{message}");
        assert!(message.contains("10 pages"), "{message}");
        assert!(message.contains("more were waiting"), "{message}");
    }

    #[tokio::test]
    async fn a_pull_request_github_cannot_find_when_its_fields_are_read_fails_the_search_naming_it()
    {
        let mut github = finding(numbered_up_to(3));
        github.not_found = Some("PR_2".to_string());
        let server = serve(github).await;

        let error = fetch_external(&server).await.unwrap_err();

        let message = format!("{error:#}");
        assert!(
            message.contains("Could not resolve to a node with the global id of 'PR_2'"),
            "{message}"
        );
    }

    #[tokio::test]
    async fn a_read_of_fields_that_fails_fails_the_search_naming_its_pull_requests() {
        let mut github = finding(numbered_up_to(25));
        github.failing_group = Some(("PR_15".to_string(), 502));
        let server = serve(github).await;

        let error = fetch_external(&server).await.unwrap_err();

        let message = format!("{error:#}");
        assert!(message.contains("pull requests 11–20 of 25"), "{message}");
        assert!(message.contains("502"), "{message}");
    }

    fn pr_number(id: &str) -> u64 {
        id.trim_start_matches("PR_").parse().unwrap()
    }

    #[tokio::test]
    async fn the_search_sends_its_query_with_a_filter_for_each_repo() {
        let server = serve(finding(numbered_up_to(1))).await;

        let _ = fetch_prs(
            &server.uri(),
            "token",
            &search(PrKind::External, false),
            &everyone_in(&[pr_repo("owner/repo", &[]), pr_repo("owner/other", &[])]),
            "me",
        )
        .await
        .unwrap();

        let searches: Vec<serde_json::Value> = graphql_bodies(&server)
            .await
            .into_iter()
            .filter(|body| !reads_fields(body))
            .collect();
        assert_eq!(
            searches[0]["variables"]["q"],
            "is:open is:pr repo:owner/repo repo:owner/other"
        );
    }

    #[tokio::test]
    async fn other_peoples_pull_requests_are_searched_once_per_set_of_rules_narrowed_to_their_authors(
    ) {
        let server = serve(finding(vec![])).await;

        let prs = external_prs_from(
            &server.uri(),
            "token",
            &[
                pr_repo("owner/repo", &["renovate[bot]"]),
                pr_repo_with("owner/platform", &["alice", "bob"], &[]),
                pr_repo("owner/other", &["renovate[bot]"]),
            ],
            "me",
        )
        .await
        .unwrap();

        let mut queries: Vec<String> = graphql_bodies(&server)
            .await
            .into_iter()
            .filter(|body| !reads_fields(body))
            .map(|body| body["variables"]["q"].as_str().unwrap().to_string())
            .collect();
        queries.sort();
        assert_eq!(
            queries,
            vec![
                "is:open is:pr -is:draft -author:@me -review-requested:@me repo:owner/platform author:alice author:bob",
                "is:open is:pr -is:draft -author:@me -review-requested:@me repo:owner/repo repo:owner/other -author:app/renovate",
            ]
        );
        assert_eq!(prs.len(), 0);
    }

    /// Pull request `number` in `repo`, by `author`, with an ID of its own.
    fn numbered_in(repo: &str, number: u64, author: &str) -> serde_json::Value {
        let mut node = node_json(author, repo, &[], false);
        node["id"] = serde_json::json!(format!("PR_{repo}_{number}"));
        node["number"] = serde_json::json!(number);
        node
    }

    /// Three repos with different rules, so three searches.
    fn three_rule_sets() -> Vec<GithubPrsRepo> {
        vec![
            pr_repo("owner/repo", &["renovate[bot]"]),
            pr_repo_with("owner/platform", &["alice", "bob"], &[]),
            pr_repo("owner/other", &[]),
        ]
    }

    #[tokio::test]
    async fn each_rule_sets_pull_requests_come_back_from_the_external_search() {
        let mut github = finding(vec![
            numbered_in("owner/repo", 1, "carol"),
            numbered_in("owner/platform", 2, "alice"),
        ]);
        github.by_repo = true;
        let server = serve(github).await;

        let prs = external_prs_from(
            &server.uri(),
            "token",
            &[
                pr_repo("owner/repo", &["renovate[bot]"]),
                pr_repo_with("owner/platform", &["alice", "bob"], &[]),
            ],
            "me",
        )
        .await
        .unwrap();

        let mut found: Vec<String> = prs
            .iter()
            .map(|pr| format!("{}#{}", pr.repo, pr.number))
            .collect();
        found.sort();
        assert_eq!(found, vec!["owner/platform#2", "owner/repo#1"]);
    }

    #[tokio::test]
    async fn a_failed_external_search_names_the_search_that_failed() {
        let mut github = finding(vec![]);
        github.search_answer = Some(serde_json::json!({
            "data": null,
            "errors": [{ "message": "Something went wrong while executing your query." }]
        }));
        let server = serve(github).await;

        let error = external_prs_from(&server.uri(), "token", &three_rule_sets(), "me")
            .await
            .unwrap_err();

        let message = format!("{error:#}");
        assert!(message.contains("searching is:open is:pr"), "{message}");
        assert!(message.contains("repo:owner/"), "{message}");
    }

    #[tokio::test]
    async fn the_external_search_holds_at_most_six_requests_open_however_many_rule_sets_it_runs() {
        let matches: Vec<serde_json::Value> = ["owner/repo", "owner/platform", "owner/other"]
            .iter()
            .flat_map(|repo| (1..=20).map(move |n| numbered_in(repo, n, "alice")))
            .collect();
        let mut github = finding(matches);
        github.by_repo = true;
        let timing = Timing::of(std::time::Duration::from_millis(60));
        github.timing = Some(timing.clone());
        let server = serve(github).await;

        let prs = external_prs_from(&server.uri(), "token", &three_rule_sets(), "me")
            .await
            .unwrap();

        assert_eq!(prs.len(), 60);
        let most = timing.most_open_at_once();
        assert!(most <= MAX_IN_FLIGHT, "{most} requests were open at once");
        assert!(
            most > 1,
            "the requests never overlapped, so the bound was not tested"
        );
    }

    #[tokio::test]
    async fn a_read_of_fields_answering_fewer_pull_requests_than_it_asked_for_fails_the_search() {
        let mut github = finding(numbered_up_to(3));
        github.fields_answer = FieldsAnswer::OneShort;
        let server = serve(github).await;

        let error = fetch_external(&server).await.unwrap_err();

        let message = format!("{error:#}");
        assert!(
            message.contains("answered 2 of 3 pull requests"),
            "{message}"
        );
    }

    #[tokio::test]
    async fn a_refused_read_of_fields_fails_with_githubs_reason() {
        let mut github = finding(numbered_up_to(3));
        github.fields_answer = FieldsAnswer::Refused;
        let server = serve(github).await;

        let error = fetch_external(&server).await.unwrap_err();

        let message = format!("{error:#}");
        assert!(
            message.contains("exceeds the maximum limit of 500,000"),
            "{message}"
        );
    }

    /// Pull request 1, changing `src/lib.rs` and `logo.png`.
    fn changing_a_text_file_and_an_image() -> serde_json::Value {
        let mut node = numbered(1);
        node["files"] = serde_json::json!({ "totalCount": 2, "nodes": [
            { "path": "src/lib.rs", "additions": 1, "deletions": 0 },
            { "path": "logo.png", "additions": 0, "deletions": 0 }
        ] });
        node
    }

    fn patches(prs: &[PullRequest]) -> Vec<(String, FilePatch)> {
        prs[0]
            .changed_files
            .iter()
            .map(|file| (file.path.clone(), file.patch.clone()))
            .collect()
    }

    #[tokio::test]
    async fn each_changed_file_carries_its_diff_or_says_github_sent_none() {
        let mut github = finding(vec![changing_a_text_file_and_an_image()]);
        github.files_answer = serde_json::json!([
            { "filename": "src/lib.rs", "patch": "@@ -0,0 +1 @@\n+fn f() {}" },
            { "filename": "logo.png" }
        ]);
        let server = serve(github).await;

        let prs = fetch_external(&server).await.unwrap();

        assert_eq!(
            patches(&prs),
            [
                (
                    "src/lib.rs".to_string(),
                    FilePatch::Diff("@@ -0,0 +1 @@\n+fn f() {}".to_string())
                ),
                ("logo.png".to_string(), FilePatch::NoDiff),
            ]
        );
    }

    #[tokio::test]
    async fn a_failed_read_of_changed_files_leaves_every_file_unread() {
        let mut github = finding(vec![changing_a_text_file_and_an_image()]);
        github.files_status = 500;
        let server = serve(github).await;

        let prs = fetch_external(&server).await.unwrap();

        assert_eq!(
            patches(&prs),
            [
                ("src/lib.rs".to_string(), FilePatch::Unread),
                ("logo.png".to_string(), FilePatch::Unread),
            ]
        );
    }

    /// GitHub returns `null` for the author of a deleted account.
    #[test]
    fn deleted_accounts_show_as_ghost_on_a_pull_request_and_its_comments() {
        let mut json = node_json("alice", "owner/repo", &[], false);
        json["author"] = serde_json::Value::Null;
        json["comments"] = serde_json::json!({ "nodes": [
            { "author": null, "createdAt": "2024-01-01T00:00:00Z", "body": "gone" }
        ] });
        json["reviewThreads"] = serde_json::json!({ "nodes": [{
            "isResolved": false,
            "path": "src/lib.rs",
            "line": 1,
            "diffSide": "RIGHT",
            "comments": { "nodes": [
                { "author": null, "createdAt": "2024-01-01T00:00:00Z", "body": "gone" }
            ] }
        }] });
        let node: PrNode = serde_json::from_value(json).unwrap();

        let pr = node_to_pr(node, &search(PrKind::External, false), "me").unwrap();

        assert_eq!(pr.author, "ghost");
        assert_eq!(pr.pr_comments[0].author, "ghost");
        assert_eq!(pr.review_threads[0].comments[0].author, "ghost");
    }
}
