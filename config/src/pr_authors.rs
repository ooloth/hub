use anyhow::{anyhow, Result};
use domain::{
    AuthorLogin, GitHubLogin, GithubPrsRepo, HubAuthorLists, RepoAuthorLists, RepoAuthorRules,
};

use crate::{toml, Projects};

/// Whose pull requests each `github-prs` repository shows, settled from `[prs]` and each
/// project's own lists when `hub.toml` is read, and the logins a refresh asks GitHub about.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PrAuthors {
    repos: Vec<GithubPrsRepo>,
    logins_to_check: Vec<GitHubLogin>,
}

impl PrAuthors {
    /// Settles the rules of every project with a `github-prs` workflow.
    ///
    /// # Errors
    /// Returns an error naming the list and the value when a login is not one, or naming the
    /// project when its lists contradict themselves or `[prs]`.
    pub(crate) fn resolve(prs: &toml::PrsToml, projects: &Projects) -> Result<Self> {
        let hub = HubAuthorLists {
            teammates: logins(&prs.teammates, "[prs] teammates")?,
            exclude_authors: logins(&prs.exclude_authors, "[prs] exclude_authors")?,
        };
        hub.check().map_err(|reason| anyhow!("{reason}"))?;
        let mut repos = Vec::new();
        let mut shown_by_name = hub.teammates.clone();
        for project in projects.as_slice() {
            let Some(lists) = github_prs_lists(project)? else {
                continue;
            };
            let rules = RepoAuthorRules::new(&hub, &lists)
                .map_err(|reason| anyhow!("project {}: github-prs: {reason}", project.repo))?;
            shown_by_name.extend(lists.include_authors);
            repos.push(GithubPrsRepo {
                repo: project.repo.to_string(),
                rules,
            });
        }
        Ok(Self {
            repos,
            logins_to_check: people(shown_by_name),
        })
    }

    /// Every repository with a `github-prs` workflow, with its rules, in `hub.toml`'s order.
    #[must_use]
    pub fn repos(&self) -> Vec<GithubPrsRepo> {
        self.repos.clone()
    }

    /// Every person `teammates` or an `include_authors` names, each once. A search for a login
    /// GitHub does not know matches nothing and says nothing, so a refresh asks about these. A
    /// bot is left out: GitHub's user lookup finds no bot, and only a person can be looked up.
    #[must_use]
    pub fn logins_to_check(&self) -> Vec<GitHubLogin> {
        self.logins_to_check.clone()
    }
}

/// The author lists of `project`'s `github-prs` workflow, or `None` when it has none.
fn github_prs_lists(project: &crate::Project) -> Result<Option<RepoAuthorLists>> {
    let place = |key: &str| format!("project {}: github-prs {key}", project.repo);
    project
        .workflow
        .iter()
        .find_map(|workflow| match workflow {
            toml::WorkflowConfig::GithubPrs {
                teammates_only,
                include_authors,
                exclude_authors,
            } => Some((teammates_only, include_authors, exclude_authors)),
            _ => None,
        })
        .map(|(teammates_only, include, exclude)| {
            Ok(RepoAuthorLists {
                teammates_only: *teammates_only,
                include_authors: logins(include, &place("include_authors"))?,
                exclude_authors: logins(exclude, &place("exclude_authors"))?,
            })
        })
        .transpose()
}

/// Each of `raws` as an author, or the first that is not one, named with where it was written.
fn logins(raws: &[String], place: &str) -> Result<Vec<AuthorLogin>> {
    raws.iter()
        .map(|raw| AuthorLogin::parse(raw).map_err(|reason| anyhow!("{place}: {reason}")))
        .collect()
}

/// The people among `authors`, each once whatever its case, sorted.
fn people(authors: Vec<AuthorLogin>) -> Vec<GitHubLogin> {
    let mut people: Vec<GitHubLogin> = authors
        .into_iter()
        .filter_map(|author| match author {
            AuthorLogin::User(login) => Some(login),
            AuthorLogin::Bot(_) => None,
        })
        .collect();
    people.sort_by_key(|login| login.as_str().to_ascii_lowercase());
    people.dedup_by(|a, b| a.as_str().eq_ignore_ascii_case(b.as_str()));
    people
}

#[cfg(test)]
mod tests {
    use super::*;
    use domain::Population;

    fn projects(body: &str) -> (toml::PrsToml, Projects) {
        let parsed = toml::parse(&format!(
            "[credentials]\ngithub_token = \"t\"\ngithub_username = \"me\"\n{body}"
        ))
        .unwrap();
        (parsed.prs, Projects::resolve(parsed.project).unwrap())
    }

    fn resolve(body: &str) -> Result<PrAuthors> {
        let (prs, projects) = projects(body);
        PrAuthors::resolve(&prs, &projects)
    }

    #[test]
    fn a_hub_toml_with_no_author_lists_shows_everyone_everywhere() {
        let resolved = resolve(
            r#"
            [[project]]
            repo = "org/a"
            [[project.workflow]]
            name = "github-prs"
            "#,
        )
        .unwrap();
        assert_eq!(
            resolved.repos(),
            vec![GithubPrsRepo {
                repo: "org/a".into(),
                rules: RepoAuthorRules::default(),
            }]
        );
    }

    #[test]
    fn an_exclusion_without_the_bot_suffix_still_hides_the_bot() {
        let resolved = resolve(
            r#"
            [[project]]
            repo = "org/a"
            [[project.workflow]]
            name = "github-prs"
            exclude_authors = ["dependabot"]
            "#,
        )
        .unwrap();
        let rules = &resolved.repos()[0].rules;
        assert!(!rules.shows("dependabot", domain::ReviewRequest::NotRequested));
    }

    #[test]
    fn a_project_without_github_prs_has_no_rules() {
        let resolved = resolve(
            r#"
            [[project]]
            repo = "org/a"
            [[project.workflow]]
            name = "github-ci"
            "#,
        )
        .unwrap();
        assert_eq!(resolved.repos(), Vec::<GithubPrsRepo>::new());
    }

    #[test]
    fn excluding_a_teammate_in_one_repo_leaves_them_shown_in_another() {
        let resolved = resolve(
            r#"
            [prs]
            teammates = ["alice", "bob"]
            [[project]]
            repo = "org/a"
            [[project.workflow]]
            name = "github-prs"
            teammates_only = true
            exclude_authors = ["alice"]
            [[project]]
            repo = "org/b"
            [[project.workflow]]
            name = "github-prs"
            teammates_only = true
            "#,
        )
        .unwrap();
        let repos = resolved.repos();
        let request = domain::ReviewRequest::NotRequested;
        assert!(!repos[0].rules.shows("alice", request));
        assert!(repos[1].rules.shows("alice", request));
        assert!(matches!(repos[1].rules.population(), Population::Only(_)));
    }

    #[test]
    fn a_contradiction_is_refused_naming_the_project() {
        let error = resolve(
            r#"
            [[project]]
            repo = "org/a"
            [[project.workflow]]
            name = "github-prs"
            include_authors = ["bob"]
            exclude_authors = ["bob"]
            "#,
        )
        .unwrap_err();
        let message = format!("{error:#}");
        assert!(message.contains("project org/a"), "{message}");
        assert!(message.contains("bob"), "{message}");
    }

    #[test]
    fn a_contradiction_in_prs_is_refused_naming_prs_with_no_project_using_it() {
        let error = resolve(
            r#"
            [prs]
            teammates = ["alice"]
            exclude_authors = ["Alice"]
            "#,
        )
        .unwrap_err();
        let message = format!("{error:#}");
        assert!(message.contains("[prs]"), "{message}");
        assert!(!message.contains("project"), "{message}");
    }

    #[test]
    fn a_login_that_is_not_one_is_refused_naming_where_it_was_written() {
        let error = resolve("[prs]\nteammates = [\"al ice\"]").unwrap_err();
        let message = format!("{error:#}");
        assert!(message.contains("[prs] teammates"), "{message}");
        assert!(message.contains("\"al ice\""), "{message}");
    }

    #[test]
    fn the_people_to_check_are_every_teammate_and_include_once_without_bots() {
        let resolved = resolve(
            r#"
            [prs]
            teammates = ["bob", "alice"]
            exclude_authors = ["zed"]
            [[project]]
            repo = "org/a"
            [[project.workflow]]
            name = "github-prs"
            include_authors = ["Alice", "dana", "renovate[bot]"]
            "#,
        )
        .unwrap();
        let checked: Vec<String> = resolved
            .logins_to_check()
            .iter()
            .map(ToString::to_string)
            .collect();
        assert_eq!(checked, vec!["alice", "bob", "dana"]);
    }
}
