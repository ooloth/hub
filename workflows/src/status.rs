use anyhow::Result;
use domain::{CiFailure, Issue, LinearIssue, PullRequest, Urgency};
use secrecy::{ExposeSecret, Secret};
use serde::{Deserialize, Serialize};
use std::cmp::Reverse;
use std::collections::HashMap;
use std::future::Future;
use std::time::Duration;

use crate::goals::{read_each, GoalsRead, ReadGoalsList, GOAL_TIMEOUT};
use crate::sources::{gather, Gathered, Source, SourceAnswer, SourceError};
use domain::goals::GoalsFound;
use domain::known_secrets::KnownSecrets;
use domain::source_failure::SourceFailure;
use domain::source_note::SourceNote;
use domain::source_outcomes::SourceOutcomes;

/// The longest a refresh waits for any one source.
///
/// Whole passes in the daemon's log, which wait on their slowest source, took 9.4 to 30.4 seconds
/// (read 2026-11-30), so this leaves a margin while a source that never answers still cannot hold
/// back the rest. See #338.
pub const SOURCE_TIMEOUT: Duration = Duration::from_mins(1);

/// The source that reports my open pull requests, and so which of mine are my turn.
pub const MY_OPEN_PRS: &str = "github my open prs";

/// The source that reports my draft pull requests, each of which is my turn.
pub const MY_DRAFT_PRS: &str = "github my draft prs";

/// The source that reports pull requests whose review is requested from me.
pub const PRS_AWAITING_REVIEW: &str = "github prs awaiting review";

/// The source that asks GitHub about every author `[prs] teammates` and each `include_authors`
/// name.
pub const PR_AUTHORS: &str = "github pr authors";

/// Bump when the serialized `StatusReport` format changes incompatibly.
///
/// The test `the_cached_payload_format_is_pinned_to_its_schema_version` fails when the format
/// changes, and `ui/tui/README.md` says which changes need a bump.
pub const SCHEMA_VERSION: i32 = 37;

/// How long every repository's GitHub issues have to be read: inside [`SOURCE_TIMEOUT`], so the
/// source always answers in time to name each repository that ran out of time.
const ISSUE_READ_DEADLINE: Duration = Duration::from_secs(50);

const _: () = assert!(
    ISSUE_READ_DEADLINE.as_secs() < SOURCE_TIMEOUT.as_secs(),
    "a repository runs out of time before the source does, so the source can name it"
);

/// A single signal from any source, as stored in the unified status list.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum StatusItem {
    /// A GitHub pull request.
    Pr(PullRequest),
    /// A GitHub issue.
    Issue(Issue),
    /// A failed CI run.
    Ci(CiFailure),
    /// A Linear issue.
    Linear(LinearIssue),
    /// A Jira issue that is not done.
    Jira(domain::JiraIssue),
    /// One kind of error a GCP or Loki log query found.
    LogError(domain::monitoring::error_kind::LogErrorKind),
    /// A vulnerable package, with every open Dependabot alert about it in one repository.
    Security(domain::VulnerablePackage),
    /// A blocked media download (private).
    #[cfg(feature = "private")]
    MediaBlocked(crate::private::status::BlockedItem),
    /// A missing media item (private).
    #[cfg(feature = "private")]
    MediaMissing(crate::private::status::MissingItem),
    /// A media server health issue (private).
    #[cfg(feature = "private")]
    MediaHealth(crate::private::status::HealthItem),
    /// Backlog count for a media source (private).
    #[cfg(feature = "private")]
    MediaBacklog {
        /// The name of the media source.
        source: String,
        /// Number of items in the backlog.
        count: u32,
    },
}

/// Where an item ranks within its urgency tier.
///
/// An error a log query found ranks first, most recently seen first, because one that is
/// happening now needs attention before a signal of the same tier that has waited longer. Every
/// other signal ranks oldest first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum TierRank {
    /// An error a log query found, by how long ago it last occurred.
    LogError(chrono::Duration),
    /// Any other signal, by how long it has waited, longest first.
    Other(Reverse<chrono::Duration>),
}

impl StatusItem {
    const fn tier_rank(&self) -> TierRank {
        match self {
            Self::LogError(k) => TierRank::LogError(k.age),
            _ => TierRank::Other(Reverse(self.age())),
        }
    }

    const fn urgency(&self) -> Urgency {
        match self {
            Self::Pr(pr) => pr.urgency,
            Self::Issue(i) => i.urgency,
            Self::Ci(c) => c.urgency,
            Self::Linear(l) => l.urgency,
            Self::Jira(j) => j.urgency(),
            Self::LogError(k) => k.urgency,
            Self::Security(v) => v.urgency(),
            #[cfg(feature = "private")]
            Self::MediaBlocked(b) => b.urgency,
            #[cfg(feature = "private")]
            Self::MediaMissing(m) => m.urgency,
            #[cfg(feature = "private")]
            Self::MediaHealth(h) => h.urgency,
            #[cfg(feature = "private")]
            Self::MediaBacklog { .. } => Urgency::Low,
        }
    }

    const fn age(&self) -> chrono::Duration {
        match self {
            Self::Pr(pr) => pr.age,
            Self::Issue(i) => i.age,
            Self::Ci(c) => c.age,
            Self::Linear(l) => l.age,
            Self::Jira(j) => j.age,
            Self::LogError(k) => k.age,
            Self::Security(v) => v.age(),
            #[cfg(feature = "private")]
            Self::MediaBlocked(b) => b.age,
            #[cfg(feature = "private")]
            Self::MediaMissing(m) => m.age,
            #[cfg(feature = "private")]
            Self::MediaHealth(h) => h.age,
            #[cfg(feature = "private")]
            Self::MediaBacklog { .. } => chrono::Duration::zero(),
        }
    }
}

/// The complete status payload returned by a full refresh.
#[derive(Debug, Serialize, Deserialize)]
pub struct StatusReport {
    /// All signal items across every configured source.
    pub items: Vec<StatusItem>,
    /// Names of API sources that failed during the refresh (e.g., "github ci failures").
    #[serde(default)]
    pub errors: Vec<String>,
    /// Authors `hub.toml`'s author lists name that GitHub has no account for. Left out of the
    /// payload when there are none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unknown_authors: Vec<domain::AuthorLogin>,
    /// Each goal `hub.toml` lists, in its order, or why the list can't be read.
    pub goals: GoalsFound,
}

/// One refresh: the report the cache stores, and why each failed source failed.
///
/// The reasons travel beside the report rather than inside it, so the cached payload keeps its
/// shape. `report.errors` names the same sources as `sources.failed()`, in the same order.
#[derive(Debug)]
pub struct Refresh {
    /// What the cache stores.
    pub report: StatusReport,
    /// Which sources answered, each that failed with its reason, and each fault a source recovered
    /// from as a note, all redacted of every credential.
    pub sources: SourceOutcomes,
}

/// Returned by the private workflow runner so source names come from data, not hub source code.
#[cfg(feature = "private")]
#[derive(Debug)]
pub(crate) struct PrivateStatusResult {
    /// Items collected from private sources.
    pub(crate) items: Vec<StatusItem>,
    /// Private sources that answered.
    pub(crate) answered: Vec<String>,
    /// Private sources that failed, with the error each failed with.
    pub(crate) failures: Vec<crate::sources::SourceError>,
}

/// All credentials and configuration needed for a full status refresh.
#[derive(Debug)]
pub struct StatusParams {
    /// Reads the goals `hub.toml` lists.
    pub read_goals_list: ReadGoalsList,
    /// GitHub API token.
    pub github_token: Secret<String>,
    /// GitHub username for PR ownership filtering.
    pub github_username: String,
    /// GitHub repositories to fetch PRs from.
    pub pr_repos: Vec<domain::GithubPrsRepo>,
    /// The authors `[prs] teammates` and each `include_authors` name, whom each refresh asks
    /// GitHub about.
    pub pr_authors_to_check: Vec<domain::AuthorLogin>,
    /// GitHub repositories to fetch issues from.
    pub issue_repos: Vec<String>,
    /// `(owner/repo, workflow_name)` pairs for CI failure fetching.
    pub ci_repos: Vec<(String, String)>,
    /// GitHub repositories to fetch open Dependabot alerts from.
    pub dependabot_alert_repos: Vec<domain::RepoSlug>,
    /// Linear API token, if Linear is configured.
    pub linear_token: Option<Secret<String>>,
    /// Where to read Jira issues and with which credentials; `None` when `[jira]` is absent.
    pub jira: Option<domain::JiraConfig>,
    /// Names of private workflows to run.
    pub private_workflow_names: Vec<String>,
    /// Loki environments to query.
    pub loki_envs: Vec<domain::monitoring::queries::loki::LokiEnv>,
    /// GCP environments to query.
    pub gcp_envs: Vec<domain::monitoring::queries::gcp::GcpEnv>,
    /// Extra named credentials passed to private workflows.
    pub extra_credentials: HashMap<String, Secret<String>>,
}

/// Asks every configured source at once, each within [`SOURCE_TIMEOUT`], merges the answers
/// into one list and sorts it by urgency, then by [`TierRank`] within each urgency, so the most
/// pressing item is first.
///
/// Each goal `hub.toml` lists is read beside them, within [`GOAL_TIMEOUT`].
///
/// # Errors
/// Never in practice: a source that fails or runs out of time is not an error. It is collected
/// into [`Refresh::sources`] with its reason, and the remaining sources still contribute.
pub async fn run(params: StatusParams) -> Result<Refresh> {
    // Before the sources take the credentials.
    let secrets = known_secrets(&params);
    let listed = (params.read_goals_list)();
    let token = params.github_token.clone();
    let goals = read_each(listed, GOAL_TIMEOUT, &secrets, |issue| {
        let token = token.clone();
        async move { clients::github::epic(token.expose_secret(), &issue).await }
    });
    Ok(refresh_of(sources(params), goals, &secrets).await)
}

/// Asks `sources` and reads `goals` at the same time, so a refresh takes as long as the slower.
async fn refresh_of(
    sources: Vec<Source>,
    goals: impl Future<Output = GoalsRead>,
    secrets: &KnownSecrets,
) -> Refresh {
    let (gathered, goals) = tokio::join!(gather(sources, SOURCE_TIMEOUT), goals);
    refresh_from(gathered, goals, secrets)
}

/// Every credential a refresh is given, which is everything a failure reason, a source's or the
/// whole pass's, and a note a source records, must not contain.
#[must_use]
pub fn known_secrets(params: &StatusParams) -> KnownSecrets {
    let tokens = std::iter::once(&params.github_token)
        .chain(params.linear_token.as_ref())
        .chain(params.jira.as_ref().map(|jira| &jira.token))
        .chain(params.loki_envs.iter().filter_map(|env| env.token.as_ref()))
        .chain(params.extra_credentials.values());
    KnownSecrets::new(tokens.map(|secret| secret.expose_secret().clone()))
}

/// The refresh `gathered` and `goals` amount to: its items deduplicated and ranked, and each
/// failure's reason and each recovered fault's note redacted of `secrets`.
fn refresh_from(gathered: Gathered, goals: GoalsRead, secrets: &KnownSecrets) -> Refresh {
    let Gathered {
        mut items,
        answered,
        errors,
        unknown_authors,
        mut notes,
    } = gathered;
    notes.extend(goals.notes);
    dedupe_prs(&mut items);
    items.sort_by_key(|i| (i.urgency(), i.tier_rank()));
    let failures: Vec<SourceFailure> = errors
        .iter()
        .map(|failed| SourceFailure::new(failed.source.clone(), &failed.error, secrets))
        .chain(goals.failed)
        .collect();
    let errors = failures
        .iter()
        .map(|failure| failure.source().to_string())
        .collect();
    Refresh {
        report: StatusReport {
            items,
            errors,
            unknown_authors,
            goals: goals.goals,
        },
        sources: SourceOutcomes::new(answered, failures).with_notes(
            notes
                .into_iter()
                .map(|fault| SourceNote::new(fault.source, &fault.note, secrets))
                .collect(),
        ),
    }
}

/// The source that runs one environment's GCP log queries, with the notes of what it recovered from.
fn gcp_source(env: domain::monitoring::queries::gcp::GcpEnv) -> Source {
    let name = format!("gcp ({} · {})", env.project, env.env);
    Source::new(name, async move {
        let found = crate::monitoring::gcp_logs::run(&env).await?;
        Ok(SourceAnswer::Own {
            items: found.kinds.into_iter().map(StatusItem::LogError).collect(),
            notes: found.notes,
        })
    })
}

/// Every source a refresh asks but the goals, named as its failure would be reported, in report
/// order.
fn sources(params: StatusParams) -> Vec<Source> {
    let StatusParams {
        read_goals_list: _,
        github_token,
        github_username,
        pr_repos,
        pr_authors_to_check,
        issue_repos,
        ci_repos,
        dependabot_alert_repos,
        linear_token,
        jira,
        private_workflow_names,
        loki_envs,
        gcp_envs,
        extra_credentials,
    } = params;
    let mut sources = Vec::new();

    let (token, repos, user) = (github_token.clone(), issue_repos, github_username.clone());
    sources.push(Source::new("github issues", async move {
        let read =
            clients::github::issues(token.expose_secret(), &repos, &user, ISSUE_READ_DEADLINE)
                .await;
        Ok(github_issues_answer(&repos, read))
    }));

    let (token, repos, user) = (
        github_token.clone(),
        pr_repos.clone(),
        github_username.clone(),
    );
    sources.push(Source::new(MY_OPEN_PRS, async move {
        let prs = clients::github::my_open_prs(token.expose_secret(), &repos, &user).await?;
        Ok(answer(prs.into_iter().map(StatusItem::Pr)))
    }));

    let (token, repos, user) = (
        github_token.clone(),
        pr_repos.clone(),
        github_username.clone(),
    );
    sources.push(Source::new(PRS_AWAITING_REVIEW, async move {
        let prs =
            clients::github::prs_awaiting_review(token.expose_secret(), &repos, &user).await?;
        Ok(answer(prs.into_iter().map(StatusItem::Pr)))
    }));

    let (token, repos, user) = (
        github_token.clone(),
        pr_repos.clone(),
        github_username.clone(),
    );
    sources.push(Source::new(MY_DRAFT_PRS, async move {
        let prs = clients::github::my_draft_prs(token.expose_secret(), &repos, &user).await?;
        Ok(answer(prs.into_iter().map(StatusItem::Pr)))
    }));

    let (token, repos, user) = (github_token.clone(), pr_repos, github_username);
    sources.push(Source::new("github external prs", async move {
        let prs = clients::github::external_prs(token.expose_secret(), &repos, &user).await?;
        Ok(answer(prs.into_iter().map(StatusItem::Pr)))
    }));

    // A search for an author GitHub does not know matches nothing and says nothing, so the authors
    // the lists show are asked about on their own, beside the searches. When the lists name
    // nobody, there is nothing to ask.
    if !pr_authors_to_check.is_empty() {
        let token = github_token.clone();
        sources.push(Source::new(PR_AUTHORS, async move {
            let unknown_authors =
                clients::github::unknown_authors(token.expose_secret(), &pr_authors_to_check)
                    .await?;
            Ok(SourceAnswer::Checked { unknown_authors })
        }));
    }

    let (token, repos) = (github_token.clone(), ci_repos);
    sources.push(Source::new("github ci failures", async move {
        let failures = clients::github::ci_failures(token.expose_secret(), &repos).await?;
        Ok(answer(failures.into_iter().map(StatusItem::Ci)))
    }));
    sources.extend(dependabot_sources(&github_token, dependabot_alert_repos));
    sources.extend(jira.into_iter().flat_map(jira_sources));

    sources.extend(linear_source(linear_token));

    for env in loki_envs {
        let name = format!("loki ({} · {})", env.project, env.env);
        sources.push(Source::new(name, async move {
            let entries = crate::monitoring::loki_logs::run(&env).await?;
            Ok(answer(entries.into_iter().map(StatusItem::LogError)))
        }));
    }

    sources.extend(gcp_envs.into_iter().map(gcp_source));

    // Source names inside the private workflows come from their own results, not hub's code.
    #[cfg(feature = "private")]
    sources.push(Source::new("private workflows", async move {
        let result = crate::private::status::run(private_workflow_names, &extra_credentials).await;
        Ok(SourceAnswer::Several {
            items: result.items,
            answered: result.answered,
            failed: result.failures,
            notes: vec![],
        })
    }));
    #[cfg(not(feature = "private"))]
    let _ = (private_workflow_names, extra_credentials);

    sources
}

/// One source per repository, so a repository whose alerts are turned off is named as failed and
/// the others' alerts still show. A project that lists none adds none.
fn dependabot_sources(
    github_token: &Secret<String>,
    repos: Vec<domain::RepoSlug>,
) -> impl Iterator<Item = Source> {
    let github_token = github_token.clone();
    repos.into_iter().map(move |repo| {
        let token = github_token.clone();
        Source::new(format!("github dependabot alerts ({repo})"), async move {
            let alerts = clients::github::dependabot_alerts(token.expose_secret(), &repo).await?;
            let packages = domain::vulnerable_packages(&repo, alerts, chrono::Utc::now());
            Ok(answer(packages.into_iter().map(StatusItem::Security)))
        })
    })
}

/// Linear's source, when a token configures it. Without a token Linear is not asked: asking
/// would count an empty answer as Linear having answered, and an outage of every other source
/// would then read as a partial refresh.
fn linear_source(token: Option<Secret<String>>) -> Option<Source> {
    let token = token?;
    Some(Source::new("linear issues", async move {
        let issues = clients::linear::issues(token.expose_secret()).await?;
        Ok(answer(issues.into_iter().map(StatusItem::Linear)))
    }))
}

/// One source per project, so a project Jira refuses is named as failed and the others' issues
/// still show.
fn jira_sources(jira: domain::JiraConfig) -> Vec<Source> {
    let domain::JiraConfig {
        site,
        projects,
        email,
        token,
    } = jira;
    projects
        .iter()
        .map(|project| {
            let (site, email, token, project) =
                (site.clone(), email.clone(), token.clone(), project.clone());
            Source::new(format!("jira issues ({project})"), async move {
                let read = clients::jira::issues(
                    &site,
                    &email,
                    token.expose_secret(),
                    &project,
                    chrono::Utc::now(),
                )
                .await?;
                Ok(SourceAnswer::Own {
                    notes: jira_notes(&read.recovered),
                    items: read.issues.into_iter().map(StatusItem::Jira).collect(),
                })
            })
        })
        .collect()
}

/// What a Jira read recovered from, one note per kind of fault that happened.
fn jira_notes(recovered: &clients::jira::Recovered) -> Vec<String> {
    let clients::jira::Recovered {
        duplicates,
        done,
        missing_from_details,
        unranked,
    } = recovered;
    [
        (*duplicates, "returned more than once, kept once"),
        (*done, "done, left out"),
        (
            *missing_from_details,
            "in the team's order but missing from the details search, so not shown",
        ),
        (*unranked, "with no place in the team's order"),
    ]
    .into_iter()
    .filter(|(count, _)| *count > 0)
    .map(|(count, what)| {
        let noun = if count == 1 { "issue" } else { "issues" };
        format!("{count} {noun} {what}")
    })
    .collect()
}

/// The `github issues` source's answer: one source inside it per repository, named
/// `github issues (owner/repo)`, so one repository that fails is named and the others still show.
fn github_issues_answer(repos: &[String], read: clients::github::IssueRead) -> SourceAnswer {
    let name = |repo: &str| format!("github issues ({repo})");
    let failed: Vec<SourceError> = read
        .failed
        .into_iter()
        .map(|failure| SourceError::new(name(&failure.repo), failure.error))
        .collect();
    let answered = repos
        .iter()
        .map(|repo| name(repo))
        .filter(|repo| !failed.iter().any(|failure| &failure.source == repo))
        .collect();
    SourceAnswer::Several {
        notes: github_issue_notes(&read.recovered),
        items: read.issues.into_iter().map(StatusItem::Issue).collect(),
        answered,
        failed,
    }
}

/// What the GitHub issue read recovered from, one note per fault.
fn github_issue_notes(recovered: &clients::github::Recovered) -> Vec<String> {
    let clients::github::Recovered {
        duplicates,
        page_errors,
        unreadable_issues,
        renamed,
        contradictory_counts,
    } = recovered;
    let mut notes = Vec::new();
    match duplicates {
        0 => {}
        1 => notes.push("1 issue listed more than once, kept once".to_string()),
        n => notes.push(format!("{n} issues listed more than once, kept once")),
    }
    for errors in page_errors {
        let first = match errors.messages.first() {
            Some(message) => message.as_str(),
            None => "",
        };
        let count = match errors.messages.len() {
            1 => "an error".to_string(),
            n => format!("{n} errors"),
        };
        notes.push(format!(
            "GitHub reported {count} beside page {} of {}'s issues ({first})",
            errors.page, errors.repo
        ));
    }
    for issues in unreadable_issues {
        let count = match issues.count {
            1 => "1 issue".to_string(),
            n => format!("{n} issues"),
        };
        notes.push(format!(
            "GitHub sent {count} in {} it could not read",
            issues.repo
        ));
    }
    for rename in renamed {
        notes.push(format!(
            "{old} is now {new} on GitHub; hub.toml still names {old}",
            old = rename.configured,
            new = rename.on_github
        ));
    }
    for issue in contradictory_counts {
        notes.push(format!(
            "{issue} reports more completed sub-issues than it has, so it counts as having none open"
        ));
    }
    notes
}

/// A source's own answer, holding `items`.
fn answer(items: impl IntoIterator<Item = StatusItem>) -> SourceAnswer {
    SourceAnswer::Own {
        items: items.into_iter().collect(),
        notes: vec![],
    }
}

/// Keeps the first occurrence of each pull request. A PR can match several queries
/// (author and review-requested, say).
fn dedupe_prs(items: &mut Vec<StatusItem>) {
    let mut seen: std::collections::HashSet<(String, u64)> = std::collections::HashSet::new();
    items.retain(|item| match item {
        StatusItem::Pr(pr) => seen.insert((pr.repo.to_string(), pr.number)),
        _ => true,
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use domain::goals::{ActiveGoal, GoalListProblem};

    fn loki_env(token: Option<Secret<String>>) -> domain::monitoring::queries::loki::LokiEnv {
        domain::monitoring::queries::loki::LokiEnv {
            project: "app".to_string(),
            repo: domain::RepoSlug::new("ooloth", "app"),
            env: "prod".to_string(),
            endpoint: "https://loki.invalid".to_string(),
            token,
            grafana_url: None,
            queries: vec![],
        }
    }

    fn no_goals() -> GoalsRead {
        GoalsRead {
            goals: Ok(vec![]),
            failed: vec![],
            notes: vec![],
        }
    }

    fn params() -> StatusParams {
        StatusParams {
            read_goals_list: || Ok(vec![]),
            github_token: Secret::new("token".to_string()),
            github_username: "me".to_string(),
            pr_repos: vec![],
            pr_authors_to_check: vec![],
            issue_repos: vec![],
            ci_repos: vec![],
            dependabot_alert_repos: vec![],
            linear_token: None,
            jira: None,
            private_workflow_names: vec![],
            loki_envs: vec![loki_env(None)],
            gcp_envs: vec![domain::monitoring::queries::gcp::GcpEnv {
                project: "api".to_string(),
                repo: domain::RepoSlug::new("ooloth", "api"),
                env: "staging".to_string(),
                gcp_project: "gcp-project".to_string(),
                gcp_region: None,
                queries: vec![],
            }],
            extra_credentials: HashMap::new(),
        }
    }

    fn jira(projects: &[&str]) -> domain::JiraConfig {
        domain::JiraConfig {
            site: domain::JiraSite::parse("example.atlassian.net").unwrap(),
            projects: domain::JiraProjects::new(
                projects
                    .iter()
                    .map(|key| domain::JiraProjectKey::parse(key).unwrap())
                    .collect(),
            )
            .unwrap(),
            email: domain::AtlassianEmail::parse("me@example.com").unwrap(),
            token: Secret::new("test-jira-token".to_string()),
        }
    }

    #[test]
    fn without_jira_configured_no_jira_source_is_asked() {
        let names = source_names(params());

        assert!(
            names.iter().all(|name| !name.starts_with("jira")),
            "{names:?}"
        );
    }

    #[test]
    fn a_jira_read_that_recovered_from_nothing_leaves_no_note() {
        assert_eq!(
            jira_notes(&clients::jira::Recovered::default()),
            Vec::<String>::new()
        );
    }

    #[test]
    fn each_kind_of_fault_a_jira_read_recovered_from_is_one_note_with_its_count() {
        let notes = jira_notes(&clients::jira::Recovered {
            duplicates: 1,
            done: 2,
            missing_from_details: 0,
            unranked: 3,
        });

        assert_eq!(
            notes,
            [
                "1 issue returned more than once, kept once",
                "2 issues done, left out",
                "3 issues with no place in the team's order",
            ]
        );
    }

    #[test]
    fn a_github_issue_read_that_recovered_from_nothing_leaves_no_note() {
        assert_eq!(
            github_issue_notes(&clients::github::Recovered::default()),
            Vec::<String>::new()
        );
    }

    #[test]
    fn each_fault_a_github_issue_read_recovered_from_is_a_note_naming_where() {
        let repo = |name: &str| {
            let (owner, name) = name.split_once('/').unwrap();
            domain::RepoSlug::new(owner, name)
        };
        let notes = github_issue_notes(&clients::github::Recovered {
            duplicates: 2,
            page_errors: vec![clients::github::PageErrors {
                repo: repo("o/r"),
                page: 3,
                messages: vec!["SAML".to_string(), "other".to_string()],
            }],
            unreadable_issues: vec![clients::github::UnreadableIssues {
                repo: repo("o/r"),
                count: 1,
            }],
            renamed: vec![clients::github::Renamed {
                configured: repo("o/old"),
                on_github: repo("o/new"),
            }],
            contradictory_counts: vec![domain::goals::IssueRef::GitHub {
                repo: repo("o/r"),
                number: 12,
            }],
        });
        assert_eq!(
            notes,
            vec![
                "2 issues listed more than once, kept once",
                "GitHub reported 2 errors beside page 3 of o/r's issues (SAML)",
                "GitHub sent 1 issue in o/r it could not read",
                "o/old is now o/new on GitHub; hub.toml still names o/old",
                "o/r#12 reports more completed sub-issues than it has, so it counts as having none open",
            ]
        );
    }

    #[test]
    fn a_github_issue_read_names_each_repository_that_failed_and_each_that_answered() {
        let read = clients::github::IssueRead {
            failed: vec![clients::github::RepoFailure {
                repo: "o/a".to_string(),
                error: anyhow::anyhow!("refused"),
            }],
            ..clients::github::IssueRead::default()
        };
        let SourceAnswer::Several {
            answered, failed, ..
        } = github_issues_answer(&["o/a".to_string(), "o/b".to_string()], read)
        else {
            panic!("the github issues source answers for each repository");
        };
        assert_eq!(answered, vec!["github issues (o/b)"]);
        let failed: Vec<String> = failed
            .iter()
            .map(|failure| format!("{}: {}", failure.source, failure.error))
            .collect();
        assert_eq!(failed, vec!["github issues (o/a): refused"]);
    }

    #[test]
    fn the_jira_client_gives_up_before_the_refresh_gives_up_on_it() {
        assert!(clients::jira::DEADLINE < SOURCE_TIMEOUT);
    }

    fn done_fault() -> crate::sources::RecoveredFault {
        crate::sources::RecoveredFault {
            source: "jira issues (PROJ)".to_string(),
            note: "1 issue done, left out".to_string(),
        }
    }

    #[test]
    fn notes_reach_the_refresh_beside_its_sources() {
        let gathered = Gathered {
            answered: vec!["jira issues (PROJ)".to_string()],
            notes: vec![done_fault()],
            ..Gathered::default()
        };

        let refresh = refresh_from(gathered, no_goals(), &KnownSecrets::new(Vec::new()));

        assert_eq!(
            refresh.sources.notes(),
            [SourceNote::new(
                "jira issues (PROJ)",
                "1 issue done, left out",
                &KnownSecrets::new(Vec::new())
            )]
        );
    }

    #[test]
    fn a_note_quoting_a_credential_reaches_the_refresh_without_it() {
        let gathered = Gathered {
            answered: vec!["gcp (shop · prod)".to_string()],
            notes: vec![crate::sources::RecoveredFault {
                source: "gcp (shop · prod)".to_string(),
                note: "the read for exception lines of \"errors\" failed: token sk-test-9 refused"
                    .to_string(),
            }],
            ..Gathered::default()
        };

        let refresh = refresh_from(
            gathered,
            no_goals(),
            &KnownSecrets::new(["sk-test-9".to_string()]),
        );

        let note = refresh.sources.notes()[0].to_string();
        assert!(!note.contains("sk-test-9"), "{note}");
        assert!(
            note.starts_with("gcp (shop · prod): the read for exception lines"),
            "{note}"
        );
    }

    fn jira_item(assignee: domain::JiraAssignee) -> StatusItem {
        StatusItem::Jira(domain::JiraIssue {
            key: domain::JiraIssueKey::parse("PROJ-1").unwrap(),
            summary: "a jira issue".to_string(),
            url: "https://example.atlassian.net/browse/PROJ-1".to_string(),
            status: domain::JiraStatus {
                name: "Ready".to_string(),
                category: domain::JiraStatusCategory::ToDo,
            },
            issue_type: "Task".to_string(),
            priority: None,
            labels: vec![],
            parent: None,
            due: None,
            age: chrono::Duration::days(1),
            assignee,
            team_order: domain::JiraTeamOrder::Ranked(0),
        })
    }

    #[rstest::rstest]
    #[case::mine(domain::JiraAssignee::Me, Urgency::Medium)]
    #[case::someone_elses(domain::JiraAssignee::Someone("Alice".to_string()), Urgency::Low)]
    #[case::nobodys(domain::JiraAssignee::Nobody, Urgency::Low)]
    fn a_jira_issue_ranks_medium_when_mine_and_low_otherwise(
        #[case] assignee: domain::JiraAssignee,
        #[case] urgency: Urgency,
    ) {
        assert_eq!(jira_item(assignee).urgency(), urgency);
    }

    #[test]
    fn each_jira_project_is_its_own_source_named_after_it() {
        let names = source_names(StatusParams {
            jira: Some(jira(&["PROJ", "OTHER"])),
            ..params()
        });

        let jira_names: Vec<&String> = names.iter().filter(|n| n.starts_with("jira")).collect();
        assert_eq!(jira_names, ["jira issues (PROJ)", "jira issues (OTHER)"]);
    }

    fn source_names(params: StatusParams) -> Vec<String> {
        sources(params)
            .into_iter()
            .map(|source| source.name)
            .collect()
    }

    #[test]
    fn sources_are_named_as_the_report_has_always_named_them() {
        let expected: Vec<&str> = [
            "github issues",
            "github my open prs",
            "github prs awaiting review",
            "github my draft prs",
            "github external prs",
            "github ci failures",
            "loki (app · prod)",
            "gcp (api · staging)",
        ]
        .into_iter()
        .chain(cfg!(feature = "private").then_some("private workflows"))
        .collect();

        assert_eq!(source_names(params()), expected);
    }

    #[test]
    fn linear_is_asked_only_when_a_linear_token_is_configured() {
        let names = source_names(StatusParams {
            linear_token: Some(Secret::new("lin-token-value".to_string())),
            ..params()
        });

        assert!(
            names.iter().any(|name| name == "linear issues"),
            "{names:?}"
        );
    }

    #[test]
    fn dependabot_alerts_are_asked_once_for_each_repo_that_lists_them() {
        let names = source_names(StatusParams {
            dependabot_alert_repos: vec![
                domain::RepoSlug::new("ooloth", "hub"),
                domain::RepoSlug::new("ooloth", "michaeluloth.com"),
            ],
            ..params()
        });

        let alert_sources: Vec<&str> = names
            .iter()
            .map(String::as_str)
            .filter(|name| name.starts_with("github dependabot alerts"))
            .collect();
        assert_eq!(
            alert_sources,
            vec![
                "github dependabot alerts (ooloth/hub)",
                "github dependabot alerts (ooloth/michaeluloth.com)",
            ]
        );
    }

    #[test]
    fn dependabot_alerts_are_not_asked_when_no_repo_lists_them() {
        let names = source_names(params());

        assert!(
            !names
                .iter()
                .any(|name| name.starts_with("github dependabot alerts")),
            "{names:?}"
        );
    }

    #[test]
    fn the_author_check_is_asked_only_when_the_author_lists_name_someone() {
        let names = source_names(StatusParams {
            pr_authors_to_check: vec![domain::AuthorLogin::parse("alice").unwrap()],
            ..params()
        });

        assert!(names.iter().any(|name| name == PR_AUTHORS), "{names:?}");
        assert!(!source_names(params()).iter().any(|name| name == PR_AUTHORS));
    }

    fn failed(source: &str, error: &str) -> crate::sources::SourceError {
        crate::sources::SourceError::new(source, anyhow::anyhow!(error.to_string()))
    }

    #[test]
    fn the_report_names_the_failed_sources_in_the_order_they_failed() {
        let gathered = Gathered {
            items: vec![],
            answered: vec![],
            errors: vec![
                failed("github issues", "401"),
                failed("linear issues", "timeout"),
            ],
            unknown_authors: vec![],
            notes: vec![],
        };

        let refresh = refresh_from(gathered, no_goals(), &KnownSecrets::new(Vec::new()));

        let failed_sources: Vec<&str> = refresh
            .sources
            .failed()
            .iter()
            .map(SourceFailure::source)
            .collect();
        assert_eq!(refresh.report.errors, failed_sources);
        assert_eq!(
            refresh.report.errors,
            vec!["github issues", "linear issues"]
        );
    }

    #[test]
    fn the_refresh_names_the_sources_that_answered_beside_those_that_failed() {
        let gathered = Gathered {
            items: vec![],
            answered: vec!["github issues".to_string(), "loki (app · prod)".to_string()],
            errors: vec![failed("linear issues", "timeout")],
            unknown_authors: vec![],
            notes: vec![],
        };

        let refresh = refresh_from(gathered, no_goals(), &KnownSecrets::new(Vec::new()));

        assert_eq!(
            refresh.sources.answered(),
            ["github issues", "loki (app · prod)"]
        );
        assert_eq!(refresh.report.errors, vec!["linear issues"]);
    }

    #[test]
    fn every_credential_a_refresh_is_given_is_redacted_from_failure_reasons() {
        let params = StatusParams {
            github_token: Secret::new("ghp-token-value".to_string()),
            linear_token: Some(Secret::new("lin-token-value".to_string())),
            jira: Some(jira(&["PROJ"])),
            loki_envs: vec![loki_env(Some(Secret::new("loki-token-value".to_string())))],
            extra_credentials: HashMap::from([(
                "service_url".to_string(),
                Secret::new("https://service.example.com:8080".to_string()),
            )]),
            ..params()
        };
        let gathered = Gathered {
            items: vec![],
            answered: vec![],
            errors: vec![failed(
                "every source",
                "sent ghp-token-value lin-token-value test-jira-token loki-token-value to service.example.com",
            )],
            unknown_authors: vec![],
            notes: vec![],
        };

        let refresh = refresh_from(gathered, no_goals(), &known_secrets(&params));

        let reason = refresh
            .sources
            .failed()
            .first()
            .unwrap()
            .reason()
            .as_str()
            .to_string();
        assert_eq!(
            reason,
            "sent [redacted] [redacted] [redacted] [redacted] to [redacted]"
        );
    }

    fn pr(number: u64, title: &str) -> StatusItem {
        StatusItem::Pr(PullRequest {
            number,
            title: title.to_string(),
            repo: domain::RepoSlug::new("owner", "repo"),
            url: format!("https://github.com/owner/repo/pull/{number}"),
            age: chrono::Duration::zero(),
            urgency: Urgency::Medium,
            kind: domain::PrKind::ToReview,
            draft: false,
            author: "alice".to_string(),
            author_trust: domain::AuthorTrust::default(),
            review_decision: None,
            comment_count: 0,
            head_branch: "feat".to_string(),
            base_branch: "main".to_string(),
            body: None,
            ci_status: None,
            changed_files: vec![],
            total_changed_files: 0,
            review_threads: vec![],
            pr_comments: vec![],
            merge_readiness: domain::MergeReadiness::NotYetKnown,
            activity: domain::pr_activity::PrActivity::default(),
        })
    }

    fn titles(items: &[StatusItem]) -> Vec<String> {
        items
            .iter()
            .map(|item| match item {
                StatusItem::Pr(pr) => pr.title.clone(),
                _ => "not a pr".to_string(),
            })
            .collect()
    }

    #[test]
    fn a_pr_found_by_two_queries_is_kept_once_at_its_first_occurrence() {
        let mut items = vec![pr(1, "first match"), pr(2, "other"), pr(1, "second match")];

        dedupe_prs(&mut items);

        assert_eq!(titles(&items), vec!["first match", "other"]);
    }

    /// A fixed moment, so the snapshot does not change from run to run.
    fn at(minute: u32) -> chrono::DateTime<chrono::Utc> {
        format!("2026-11-01T12:{minute:02}:00Z").parse().unwrap()
    }

    /// A pull request with every optional field set, every list holding an entry, and each
    /// variant of who can take part in its activity.
    fn pull_request_with_everything_set() -> StatusItem {
        use domain::pr_activity::{
            LatestVerdict, OpenThread, Opinion, Participant, PrActivity, Requested, ReviewBody,
        };

        StatusItem::Pr(PullRequest {
            number: 7,
            title: "a pull request".to_string(),
            repo: domain::RepoSlug::new("owner", "repo"),
            url: "https://github.com/owner/repo/pull/7".to_string(),
            age: chrono::Duration::hours(3),
            urgency: Urgency::High,
            kind: domain::PrKind::Mine,
            draft: true,
            author: "alice".to_string(),
            author_trust: domain::AuthorTrust::Untrusted(domain::GitHubAssociation::Reported(
                "CONTRIBUTOR".to_string(),
            )),
            review_decision: Some(domain::ReviewDecision::ChangesRequested),
            comment_count: 2,
            head_branch: "feat".to_string(),
            base_branch: "main".to_string(),
            body: Some("the body".to_string()),
            ci_status: Some(domain::CiStatus::Failure),
            changed_files: vec![domain::ChangedFile {
                path: "src/lib.rs".to_string(),
                additions: 4,
                deletions: 1,
                patch: domain::FilePatch::Diff("@@ -1 +1 @@".to_string()),
            }],
            total_changed_files: 3,
            review_threads: vec![domain::ReviewThread {
                path: "src/lib.rs".to_string(),
                line: Some(12),
                comments: vec![domain::ReviewComment {
                    author: "bob".to_string(),
                    age: chrono::Duration::minutes(30),
                    body: "a thread comment".to_string(),
                }],
            }],
            pr_comments: vec![domain::ReviewComment {
                author: "carol".to_string(),
                age: chrono::Duration::minutes(20),
                body: "a top-level comment".to_string(),
            }],
            merge_readiness: domain::MergeReadiness::Blocked(domain::MergeBlocker::Conflict),
            activity: PrActivity {
                requests: vec![
                    Requested::Person("bob".to_string()),
                    Requested::Me,
                    Requested::Bot("a-bot".to_string()),
                    Requested::Team("a-team".to_string()),
                ],
                open_threads: OpenThread::from_comments(&[
                    (Participant::Person("bob".to_string()), at(1)),
                    (Participant::Bot("a-bot".to_string()), at(2)),
                    (Participant::Me, at(3)),
                ])
                .into_iter()
                .collect(),
                verdicts: vec![
                    LatestVerdict {
                        by: Participant::Person("bob".to_string()),
                        opinion: Opinion::Approved,
                        at: at(4),
                    },
                    LatestVerdict {
                        by: Participant::Bot("a-bot".to_string()),
                        opinion: Opinion::ChangesRequested,
                        at: at(5),
                    },
                ],
                commenters: vec![
                    Participant::Me,
                    Participant::Person("carol".to_string()),
                    Participant::Bot("a-bot".to_string()),
                ],
                bodies: vec![ReviewBody {
                    by: "carol".to_string(),
                    at: at(6),
                }],
                my_latest: Some(at(7)),
                my_request: Some(domain::ReviewRequest {
                    id: domain::ReviewRequestId::parse("RRE_a-request").unwrap(),
                    requested_at: at(8),
                }),
            },
        })
    }

    /// One vulnerable package with two alerts, one fixed and one development-only.
    fn vulnerable_package(repo: &domain::RepoSlug) -> StatusItem {
        let opened_at = chrono::DateTime::parse_from_rfc3339("2026-12-01T00:00:00Z")
            .unwrap()
            .to_utc();
        let alert = |number, severity, scope, fixed_in: Option<&str>| domain::DependabotAlert {
            number: domain::AlertNumber::new(number),
            package: domain::VulnerablePackageName::new("npm", "cross-spawn").unwrap(),
            severity,
            scope,
            fixed_in: fixed_in.map(str::to_string),
            opened_at,
            advisory: domain::Advisory {
                summary: domain::UntrustedText::new(format!("advisory {number}")),
                description: domain::UntrustedText::new("What the advisory says."),
            },
        };
        let rows = domain::vulnerable_packages(
            repo,
            vec![
                alert(
                    200,
                    domain::AlertSeverity::High,
                    domain::DependencyScope::Runtime,
                    Some("7.1.1"),
                ),
                alert(
                    196,
                    domain::AlertSeverity::Critical,
                    domain::DependencyScope::Development,
                    None,
                ),
            ],
            opened_at + chrono::Duration::days(14),
        );
        StatusItem::Security(rows.into_iter().next().unwrap())
    }

    /// A kind of error from a capped GCP read, with a two-line example.
    fn log_error_kind(repo: &domain::RepoSlug) -> StatusItem {
        let at: chrono::DateTime<chrono::Utc> = "2026-12-17T02:00:02Z".parse().unwrap();
        let example = domain::monitoring::logs::occurrences::Occurrence {
            stream: domain::monitoring::logs::entries::StreamKey::new(
                "k8s_container{pod_name=web-1}stderr",
            ),
            first_at: at,
            last_at: at,
            lines: vec![
                domain::UntrustedText::new("Exception while exporting Span."),
                domain::UntrustedText::new("Traceback (most recent call last):"),
            ],
            line_count: 2,
            record_message: None,
            exception_lines:
                domain::monitoring::logs::exception_lines::ExceptionLines::Unavailable {
                    reason:
                        domain::monitoring::logs::exception_lines::MissingReason::OverWindowLimit {
                            max: 40,
                        },
                },
            final_exception_line: Some(domain::UntrustedText::new("ConnectionError: refused")),
        };
        let tally = domain::monitoring::logs::tally::tally(
            vec![example],
            domain::monitoring::logs::entries::Coverage::Capped {
                oldest_read: at - chrono::Duration::hours(2),
            },
        );
        StatusItem::LogError(domain::monitoring::error_kind::LogErrorKind {
            origin: domain::monitoring::error_kind::LogOrigin::Gcp {
                gcp_project: "myapp-staging".to_string(),
            },
            title: "worker errors".to_string(),
            project: "myapp".to_string(),
            repo: repo.clone(),
            env: "staging".to_string(),
            lookback: "7d".to_string(),
            url: "https://console.cloud.google.com/logs".to_string(),
            urgency: Urgency::Medium,
            age: chrono::Duration::minutes(9),
            tally: tally.into_iter().next().unwrap(),
            coverage: domain::monitoring::logs::entries::Coverage::Capped {
                oldest_read: at - chrono::Duration::hours(2),
            },
        })
    }

    /// One signal of each public kind, with every optional field set and every list holding
    /// an entry.
    fn every_public_signal() -> Vec<StatusItem> {
        let repo = domain::RepoSlug::new("owner", "repo");
        let items = vec![
            pull_request_with_everything_set(),
            StatusItem::Issue(Issue {
                number: 8,
                title: "an issue".to_string(),
                repo: repo.clone(),
                url: "https://github.com/owner/repo/issues/8".to_string(),
                author: "dave".to_string(),
                age: chrono::Duration::days(2),
                urgency: Urgency::Low,
                labels: vec!["bug".to_string()],
                body: Some("the issue body".to_string()),
                relations: domain::goals::Relations {
                    ancestors: vec![domain::goals::Ancestor {
                        issue: domain::goals::IssueRef::GitHub {
                            repo: repo.clone(),
                            number: 3,
                        },
                        state: domain::goals::IssueState::Open,
                        open_blockers: 1,
                    }],
                    open_sub_issues: 1,
                    open_blockers: 2,
                    sub_issue_order: vec![domain::goals::IssueRef::GitHub {
                        repo: repo.clone(),
                        number: 9,
                    }],
                },
            }),
            StatusItem::Ci(CiFailure {
                repo: repo.clone(),
                workflow_name: "CI".to_string(),
                job_name: Some("check".to_string()),
                step_name: Some("clippy".to_string()),
                error: Some("a warning".to_string()),
                age: chrono::Duration::minutes(5),
                urgency: Urgency::High,
                url: "https://github.com/owner/repo/actions/runs/1".to_string(),
            }),
            StatusItem::Linear(LinearIssue {
                identifier: "ENG-1".to_string(),
                title: "a linear issue".to_string(),
                url: "https://linear.app/team/issue/ENG-1".to_string(),
                state: "In Progress".to_string(),
                age: chrono::Duration::days(1),
                urgency: Urgency::Medium,
            }),
            StatusItem::Jira(domain::JiraIssue {
                key: domain::JiraIssueKey::parse("PROJ-12").unwrap(),
                summary: "a jira issue".to_string(),
                url: "https://example.atlassian.net/browse/PROJ-12".to_string(),
                status: domain::JiraStatus {
                    name: "In Review".to_string(),
                    category: domain::JiraStatusCategory::InProgress,
                },
                issue_type: "Bug".to_string(),
                priority: Some("High".to_string()),
                labels: vec!["frontend".to_string()],
                parent: Some(domain::JiraParent {
                    key: domain::JiraIssueKey::parse("PROJ-1").unwrap(),
                    summary: "an epic".to_string(),
                }),
                due: chrono::NaiveDate::from_ymd_opt(2026, 12, 24),
                age: chrono::Duration::days(4),
                assignee: domain::JiraAssignee::Someone("Alice".to_string()),
                team_order: domain::JiraTeamOrder::Ranked(3),
            }),
            log_error_kind(&repo),
            vulnerable_package(&repo),
        ];
        // A compile error here means a public kind of signal was added: add one of it, with
        // every field filled, to the list above, then add its arm. The private kinds share the
        // last arm, so only a build without the `private` feature catches a missing public one.
        for item in &items {
            match item {
                StatusItem::Pr(_)
                | StatusItem::Issue(_)
                | StatusItem::Ci(_)
                | StatusItem::Linear(_)
                | StatusItem::Jira(_)
                | StatusItem::LogError(_)
                | StatusItem::Security(_) => {}
                #[cfg(feature = "private")]
                _ => {}
            }
        }
        items
    }

    fn with_age_and_urgency(item: StatusItem, minutes: i64, urgency: Urgency) -> StatusItem {
        let age = chrono::Duration::minutes(minutes);
        match item {
            StatusItem::LogError(kind) => {
                StatusItem::LogError(domain::monitoring::error_kind::LogErrorKind {
                    age,
                    urgency,
                    ..kind
                })
            }
            StatusItem::Issue(issue) => StatusItem::Issue(Issue {
                age,
                urgency,
                ..issue
            }),
            other => other,
        }
    }

    fn issue() -> StatusItem {
        every_public_signal()
            .into_iter()
            .find(|i| matches!(i, StatusItem::Issue(_)))
            .unwrap()
    }

    /// An error happening now needs attention before a signal of the same tier that has waited.
    #[test]
    fn log_errors_rank_first_in_their_tier_most_recently_seen_first() {
        let repo = domain::RepoSlug::new("owner", "repo");
        let gathered = Gathered {
            items: vec![
                with_age_and_urgency(issue(), 60, Urgency::High),
                with_age_and_urgency(log_error_kind(&repo), 90, Urgency::High),
                with_age_and_urgency(issue(), 600, Urgency::High),
                with_age_and_urgency(log_error_kind(&repo), 5, Urgency::High),
                with_age_and_urgency(log_error_kind(&repo), 1, Urgency::Low),
            ],
            answered: vec!["gcp (myapp · staging)".to_string()],
            ..Gathered::default()
        };

        let refresh = refresh_from(gathered, no_goals(), &KnownSecrets::new(Vec::new()));

        let order: Vec<(&str, i64)> = refresh
            .report
            .items
            .iter()
            .map(|item| match item {
                StatusItem::LogError(k) => ("log", k.age.num_minutes()),
                other => ("other", other.age().num_minutes()),
            })
            .collect();
        assert_eq!(
            order,
            vec![
                ("log", 5),
                ("log", 90),
                ("other", 600),
                ("other", 60),
                ("log", 1)
            ]
        );
    }

    #[test]
    fn unknown_authors_reach_the_report_without_counting_as_a_failure() {
        let alcie = domain::AuthorLogin::parse("alcie").unwrap();
        let gathered = Gathered {
            answered: vec!["github issues".to_string()],
            unknown_authors: vec![alcie.clone()],
            ..Gathered::default()
        };

        let refresh = refresh_from(gathered, no_goals(), &KnownSecrets::new(Vec::new()));

        assert_eq!(refresh.report.unknown_authors, vec![alcie]);
        assert_eq!(refresh.report.errors, Vec::<String>::new());
        assert!(
            matches!(
                crate::freshness::classify(refresh),
                crate::freshness::RefreshOutcome::Refreshed(_)
            ),
            "a refresh whose only problem is an unknown author replaces the cache"
        );
    }

    #[test]
    fn unknown_authors_survive_the_cache() {
        let report = StatusReport {
            items: vec![],
            errors: vec![],
            unknown_authors: vec![
                domain::AuthorLogin::parse("alcie").unwrap(),
                domain::AuthorLogin::parse("dependabott[bot]").unwrap(),
            ],
            goals: Ok(vec![]),
        };

        let payload = serde_json::to_string(&report).unwrap();
        let read: StatusReport = serde_json::from_str(&payload).unwrap();

        assert_eq!(read.unknown_authors, report.unknown_authors);
        assert!(
            payload.contains(r#""unknown_authors":["alcie","dependabott[bot]"]"#),
            "{payload}"
        );
    }

    /// The cached payload's format, under the schema version it is stored with. It holds one
    /// signal of each public kind and one of each kind of goal, with every field filled, so
    /// renaming, adding or removing a field shows here, and so does renaming any enum variant the
    /// payload uses. Renaming a variant it does not use, and the private signals, which public CI
    /// cannot build, do not show. Accepting a change here is where to decide whether
    /// `SCHEMA_VERSION` needs a bump, by the rules in `ui/tui/README.md`.
    #[test]
    fn the_cached_payload_format_is_pinned_to_its_schema_version() {
        let report = StatusReport {
            items: every_public_signal(),
            errors: vec!["github issues".to_string()],
            unknown_authors: vec![],
            goals: Ok(every_goal()),
        };

        insta::assert_json_snapshot!(serde_json::json!({
            "schema_version": SCHEMA_VERSION,
            "payload": report,
            "goals_when_the_list_cannot_be_read": every_goal_list_problem()
                .into_iter()
                .map(Err::<Vec<ActiveGoal>, _>)
                .collect::<Vec<_>>(),
        }));
    }

    fn goal_ref(number: u64) -> domain::goals::IssueRef {
        domain::goals::IssueRef::GitHub {
            repo: domain::RepoSlug::new("owner", "repo"),
            number,
        }
    }

    fn unread_goal() -> ActiveGoal {
        ActiveGoal::ReadFailed {
            issue: goal_ref(31),
            reason: "401".to_string(),
        }
    }

    /// One goal of each kind.
    fn every_goal() -> Vec<ActiveGoal> {
        use domain::goals::{Epic, TicketCounts, TicketStatus};
        let goals = vec![
            ActiveGoal::Read(Epic {
                issue: goal_ref(20),
                title: "an epic".to_string(),
                status: TicketStatus::Landed,
                tickets: TicketCounts {
                    open: 1,
                    landed: 2,
                    closed_without_landing: 3,
                },
            }),
            ActiveGoal::NotFound(goal_ref(30)),
            unread_goal(),
            ActiveGoal::JiraUnsupported(domain::JiraIssueKey::parse("PROJ-1").unwrap()),
            ActiveGoal::Unrecognized("hub 5".to_string()),
        ];
        // A compile error here means a kind of goal was added: add it to the list above.
        for goal in &goals {
            match goal {
                ActiveGoal::Read(_)
                | ActiveGoal::NotFound(_)
                | ActiveGoal::ReadFailed { .. }
                | ActiveGoal::JiraUnsupported(_)
                | ActiveGoal::Unrecognized(_) => {}
            }
        }
        goals
    }

    fn every_goal_list_problem() -> Vec<GoalListProblem> {
        let problems = vec![
            GoalListProblem::FileUnreadable {
                reason: "denied".to_string(),
            },
            GoalListProblem::InvalidToml { line: 5 },
            GoalListProblem::WrongShape,
        ];
        // A compile error here means a problem was added: add it to the list above.
        for problem in &problems {
            match problem {
                GoalListProblem::FileUnreadable { .. }
                | GoalListProblem::InvalidToml { .. }
                | GoalListProblem::WrongShape => {}
            }
        }
        problems
    }

    /// The refresh a goal in the state `goal` adds to `gathered`, naming it as failed when its
    /// read did.
    fn refresh_with_goal(gathered: Gathered, goal: ActiveGoal) -> Refresh {
        let failed = match goal {
            ActiveGoal::ReadFailed { .. } => vec![SourceFailure::new(
                "github goal (owner/repo#31)",
                &anyhow::anyhow!("401"),
                &KnownSecrets::new(Vec::new()),
            )],
            _ => vec![],
        };
        let goals = GoalsRead {
            goals: Ok(vec![goal]),
            failed,
            notes: vec![],
        };
        refresh_from(gathered, goals, &KnownSecrets::new(Vec::new()))
    }

    #[test]
    fn goals_that_were_read_leave_an_outage_of_every_source_with_none_answered() {
        let outage = Gathered {
            errors: vec![failed("github issues", "timeout")],
            ..Gathered::default()
        };
        let refresh = refresh_with_goal(outage, every_goal().remove(0));

        assert_eq!(refresh.sources.answered(), Vec::<String>::new());
        assert!(matches!(
            crate::freshness::classify(refresh),
            crate::freshness::RefreshOutcome::NothingRefreshed { .. }
        ));
    }

    #[test]
    fn a_goal_github_cannot_find_is_no_failure_and_the_refresh_replaces_the_cache() {
        let nothing_waiting = Gathered {
            answered: vec!["github issues".to_string()],
            ..Gathered::default()
        };
        let refresh = refresh_with_goal(nothing_waiting, ActiveGoal::NotFound(goal_ref(30)));

        assert_eq!(refresh.report.errors, Vec::<String>::new());
        assert_eq!(refresh.sources.answered(), ["github issues"]);
        assert!(matches!(
            crate::freshness::classify(refresh),
            crate::freshness::RefreshOutcome::Refreshed(_)
        ));
    }

    #[test]
    fn a_goal_that_could_not_be_read_is_named_beside_the_signals_that_were() {
        let gathered = Gathered {
            items: vec![issue()],
            answered: vec!["github issues".to_string()],
            ..Gathered::default()
        };
        let refresh = refresh_with_goal(gathered, unread_goal());

        assert_eq!(refresh.report.items.len(), 1);
        assert_eq!(refresh.report.errors, ["github goal (owner/repo#31)"]);
        assert_eq!(
            refresh.sources.failed()[0].source(),
            "github goal (owner/repo#31)"
        );
    }

    /// A source and a goal that never answer end together, at the source's own limit.
    #[tokio::test(start_paused = true)]
    async fn goals_are_read_while_the_sources_are_asked() {
        let started = tokio::time::Instant::now();
        let secrets = KnownSecrets::new(Vec::new());
        let listed = Ok(vec![domain::goals::ListedGoal::GitHub(goal_ref(1))]);
        let silent = Source::new("silent", std::future::pending());

        let refresh = refresh_of(
            vec![silent],
            read_each(listed, GOAL_TIMEOUT, &secrets, |_| std::future::pending()),
            &secrets,
        )
        .await;

        assert_eq!(started.elapsed(), SOURCE_TIMEOUT);
        assert_eq!(
            refresh.report.errors,
            ["silent", "github goal (owner/repo#1)"]
        );
    }

    #[test]
    fn a_fault_beside_a_goal_is_noted_with_no_credential() {
        let secrets = KnownSecrets::new(vec!["tok-123456".to_string()]);
        let goals = GoalsRead {
            goals: Ok(vec![]),
            failed: vec![],
            notes: vec![crate::sources::RecoveredFault {
                source: "github goal (owner/repo#1)".to_string(),
                note: "half broke for tok-123456".to_string(),
            }],
        };
        let answered = Gathered {
            answered: vec!["github issues".to_string()],
            ..Gathered::default()
        };

        let refresh = refresh_from(answered, goals, &secrets);

        let notes: Vec<String> = refresh
            .sources
            .notes()
            .iter()
            .map(ToString::to_string)
            .collect();
        assert_eq!(notes.len(), 1);
        assert!(notes[0].contains("half broke"), "{}", notes[0]);
        assert!(!notes[0].contains("tok-123456"), "{}", notes[0]);
    }

    /// `params` asks no source for anything, and no entry here names a GitHub issue, so nothing
    /// is asked over the network.
    #[tokio::test]
    async fn each_refresh_reads_the_goals_list_again() {
        use std::sync::atomic::{AtomicU32, Ordering};
        static READS: AtomicU32 = AtomicU32::new(0);
        for expected in ["list 1", "list 2"] {
            let refresh = run(StatusParams {
                read_goals_list: || {
                    let read = READS.fetch_add(1, Ordering::SeqCst) + 1;
                    let entry = domain::goals::ListedGoal::Unrecognized(format!("list {read}"));
                    Ok(vec![entry])
                },
                loki_envs: vec![],
                gcp_envs: vec![],
                ..params()
            })
            .await
            .unwrap();
            assert_eq!(
                refresh.report.goals,
                Ok(vec![ActiveGoal::Unrecognized(expected.to_string())])
            );
        }
    }
}
