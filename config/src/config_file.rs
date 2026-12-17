use std::collections::HashMap;

use anyhow::{Context, Result};
use domain::credential_failure::CredentialFailure;

use crate::op_read::ResolvedSoFar;
use crate::op_responsibility::OpResponsibility;
use crate::resolved::{Config, Resolved};
use crate::toml;

/// `hub.toml`, read and checked, with its credentials still as written: plain values or `op://`
/// references nobody has asked 1Password about yet.
///
/// Reading it can fail only on the file itself. Resolving it can fail only on a credential, so a
/// caller can try [`ConfigFile::resolve`] again without ever retrying a broken file.
#[derive(Debug, Clone)]
pub struct ConfigFile {
    credentials: toml::CredentialsToml,
    github_username: domain::GitHubLogin,
    projects: crate::Projects,
    monitor: Option<toml::Monitor>,
    investigation_mcp_servers: domain::InvestigationMcpServers,
    investigation_launcher: domain::InvestigationLauncher,
    pr_authors: crate::PrAuthors,
    auto_review: domain::AutoReviewRules,
    jira: Option<crate::jira::JiraFile>,
}

impl ConfigFile {
    /// Reads `hub.toml` from the working directory.
    ///
    /// # Errors
    /// Returns an error if `hub.toml` is missing or malformed, lacks a required credential, has a
    /// `github_username` that is not a GitHub login, names an investigation launcher that is not
    /// an absolute path, gives a project a `name` or `short_name` hub refuses, has author lists
    /// that name something other than a login or contradict themselves, or has Jira settings hub
    /// cannot use: a `[jira]` table with a missing or malformed setting, or Jira credentials
    /// without one.
    pub fn read() -> Result<Self> {
        Self::read_from("hub.toml")
    }

    /// Reads the `hub.toml` at `path`, as [`ConfigFile::read`] does.
    pub(crate) fn read_from(path: &str) -> Result<Self> {
        let hub_toml = toml::parse_file(path)?;
        let github_username = validate_required(&hub_toml.credentials)?;
        let investigation_mcp_servers = hub_toml.investigation.mcp_servers()?;
        let investigation_launcher = hub_toml.investigation.launcher()?;
        let projects = crate::Projects::resolve(hub_toml.project)
            .context("hub.toml has a [[project]] hub cannot use")?;
        let pr_authors = crate::PrAuthors::resolve(&hub_toml.prs, &projects)
            .context("hub.toml has pull request author lists hub cannot use")?;
        let auto_review = crate::auto_review::resolve(&hub_toml.prs, &projects)
            .context("hub.toml has automatic review settings hub cannot use")?;
        let jira = crate::jira::resolve(hub_toml.jira.as_ref(), &hub_toml.credentials)
            .context("hub.toml has Jira settings hub cannot use")?;
        Ok(Self {
            credentials: hub_toml.credentials,
            github_username,
            projects,
            monitor: hub_toml.monitor,
            investigation_mcp_servers,
            investigation_launcher,
            pr_authors,
            auto_review,
            jira,
        })
    }

    /// What investigations run in place of `claude`, from `[investigation] launcher`.
    #[must_use]
    pub(crate) const fn investigation_launcher(&self) -> &domain::InvestigationLauncher {
        &self.investigation_launcher
    }

    /// Resolves every credential, asking 1Password for each `op://` reference through an `op`
    /// started as `responsibility` allows, and says which ways of starting `op` answered.
    ///
    /// # Errors
    /// Returns why the first credential that could not be resolved failed, redacted of every
    /// credential resolved before it.
    pub async fn resolve(
        &self,
        responsibility: OpResponsibility,
    ) -> Result<Resolved, CredentialFailure> {
        let creds = &self.credentials;
        let mut so_far = ResolvedSoFar::new(responsibility);
        let github_token = so_far.read(&creds.github_token).await?;
        let linear_token = match &creds.linear_token {
            Some(value) => Some(so_far.read(value).await?),
            None => None,
        };
        let loki_token = match &creds.loki_token {
            Some(value) => Some(so_far.read(value).await?),
            None => None,
        };
        let jira = match &self.jira {
            Some(file) => Some(domain::JiraConfig {
                site: file.site.clone(),
                projects: file.projects.clone(),
                email: file.email.clone(),
                token: so_far.read(&file.token).await?,
            }),
            None => None,
        };
        let mut extra_credentials = HashMap::new();
        for (name, value) in &creds.extra {
            let _ = extra_credentials.insert(name.clone(), so_far.read(value).await?);
        }
        let config = Config {
            github_token,
            github_username: self.github_username.clone(),
            linear_token,
            loki_token,
            extra_credentials,
            projects: self.projects.clone(),
            monitor: self.monitor.clone(),
            investigation_mcp_servers: self.investigation_mcp_servers.clone(),
            investigation_launcher: self.investigation_launcher.clone(),
            pr_authors: self.pr_authors.clone(),
            auto_review: self.auto_review.clone(),
            jira,
        };
        Ok(Resolved {
            config,
            spawns: so_far.spawns,
        })
    }
}

/// Checks the credentials `hub.toml` must have, and returns `github_username` as the login it
/// names.
fn validate_required(creds: &toml::CredentialsToml) -> Result<domain::GitHubLogin> {
    if creds.github_token.is_empty() {
        anyhow::bail!("credentials.github_token is required in hub.toml");
    }
    if creds.github_username.is_empty() {
        anyhow::bail!("credentials.github_username is required in hub.toml");
    }
    domain::GitHubLogin::parse(&creds.github_username)
        .map_err(|reason| anyhow::anyhow!("credentials.github_username in hub.toml: {reason}"))
}

#[cfg(test)]
pub(crate) mod tests {
    use rstest::rstest;
    use secrecy::ExposeSecret;

    use super::*;

    fn credentials(github_token: &str, github_username: &str) -> toml::CredentialsToml {
        toml::CredentialsToml {
            github_token: github_token.into(),
            github_username: github_username.into(),
            linear_token: None,
            loki_token: None,
            jira_email: None,
            jira_token: None,
            extra: HashMap::new(),
        }
    }

    #[tokio::test]
    async fn plain_credentials_resolve_without_asking_1password() {
        let file = ConfigFile {
            credentials: toml::CredentialsToml {
                linear_token: Some("lin".into()),
                extra: HashMap::from([("media".into(), "key".into())]),
                ..credentials("tok", "user")
            },
            github_username: domain::GitHubLogin::parse("user").unwrap(),
            projects: crate::Projects::default(),
            monitor: None,
            investigation_mcp_servers: domain::InvestigationMcpServers::default(),
            investigation_launcher: domain::InvestigationLauncher::Claude,
            pr_authors: crate::PrAuthors::default(),
            auto_review: domain::AutoReviewRules::default(),
            jira: None,
        };

        // A plain value never reaches a spawn, so either responsibility will do.
        let resolved = file.resolve(OpResponsibility::Inherited).await.unwrap();
        let config = resolved.config;

        assert_eq!(resolved.spawns.to_string(), "none");
        assert_eq!(config.github_token.expose_secret(), "tok");
        assert_eq!(config.github_username.as_str(), "user");
        assert_eq!(
            config
                .linear_token
                .as_ref()
                .map(ExposeSecret::expose_secret),
            Some(&"lin".to_string())
        );
        assert_eq!(config.extra_credentials["media"].expose_secret(), "key");
    }

    /// A `hub.toml` holding `body` under plain credentials, in a folder of its own under the
    /// system's temporary directory. Returns the folder, for the caller to remove, and the file.
    pub(crate) fn hub_toml_with(name: &str, body: &str) -> (std::path::PathBuf, String) {
        let dir = std::env::temp_dir().join(format!("hub-config-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("hub.toml");
        std::fs::write(
            &path,
            format!("[credentials]\ngithub_token = \"tok\"\ngithub_username = \"user\"\n\n{body}"),
        )
        .unwrap();
        (dir, path.to_str().unwrap().to_string())
    }

    #[test]
    fn reading_refuses_a_launcher_that_is_not_absolute_naming_the_setting() {
        let (dir, path) = hub_toml_with(
            "relative-launcher",
            "[investigation]\nlauncher = \"tools/cc.bash\"\n",
        );

        let result = ConfigFile::read_from(&path);

        std::fs::remove_dir_all(&dir).unwrap();
        let message = format!("{:#}", result.unwrap_err());
        assert!(message.contains("[investigation] launcher"), "{message}");
        assert!(message.contains("\"tools/cc.bash\""), "{message}");
    }

    #[test]
    fn reading_refuses_a_project_that_includes_and_excludes_one_author_naming_the_project() {
        let (dir, path) = hub_toml_with(
            "contradictory-authors",
            "[[project]]\nrepo = \"org/a\"\n[[project.workflow]]\nname = \"github-prs\"\n\
             include_authors = [\"bob\"]\nexclude_authors = [\"bob\"]\n",
        );

        let result = ConfigFile::read_from(&path);

        std::fs::remove_dir_all(&dir).unwrap();
        let message = format!("{:#}", result.unwrap_err());
        assert!(message.contains("project org/a"), "{message}");
        assert!(message.contains("bob"), "{message}");
    }

    #[test]
    fn only_a_repo_whose_github_prs_sets_auto_review_gets_automatic_reviews() {
        let (dir, path) = hub_toml_with(
            "auto-review",
            "[[project]]\nrepo = \"org/a\"\n[[project.workflow]]\nname = \"github-prs\"\n\
             auto_review = true\n\n[[project]]\nrepo = \"org/b\"\n\
             [[project.workflow]]\nname = \"github-prs\"\n",
        );

        let result = ConfigFile::read_from(&path);

        std::fs::remove_dir_all(&dir).unwrap();
        let auto_review = result.unwrap().auto_review;
        assert!(auto_review.covers(&domain::RepoSlug::new("org", "a")));
        assert!(!auto_review.covers(&domain::RepoSlug::new("org", "b")));
        assert_eq!(auto_review.max_sessions().get(), 3);
    }

    #[test]
    fn the_session_limit_is_read_from_prs() {
        let (dir, path) =
            hub_toml_with("auto-review-limit", "[prs]\nauto_review_max_sessions = 1\n");

        let result = ConfigFile::read_from(&path);

        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(result.unwrap().auto_review.max_sessions().get(), 1);
    }

    #[test]
    fn a_session_limit_of_zero_is_refused_naming_the_setting() {
        let (dir, path) =
            hub_toml_with("auto-review-zero", "[prs]\nauto_review_max_sessions = 0\n");

        let result = ConfigFile::read_from(&path);

        std::fs::remove_dir_all(&dir).unwrap();
        let message = format!("{:#}", result.unwrap_err());
        assert!(
            message.contains("[prs] auto_review_max_sessions"),
            "{message}"
        );
    }

    #[test]
    fn reading_gives_a_teammates_only_repo_only_the_teammates() {
        let (dir, path) = hub_toml_with(
            "teammates-only",
            "[prs]\nteammates = [\"alice\"]\n\n[[project]]\nrepo = \"org/a\"\n\
             [[project.workflow]]\nname = \"github-prs\"\nteammates_only = true\n",
        );

        let result = ConfigFile::read_from(&path);

        std::fs::remove_dir_all(&dir).unwrap();
        let repos = result.unwrap().pr_authors.repos();
        assert_eq!(repos.len(), 1);
        assert!(repos[0]
            .rules
            .shows("alice", domain::Involvement::Uninvolved));
        assert!(!repos[0]
            .rules
            .shows("carol", domain::Involvement::Uninvolved));
    }

    /// The daemon reads `hub.toml` this way and launches no investigation, so a launcher that
    /// is absolute but missing must not stop it.
    #[test]
    fn reading_accepts_an_absolute_launcher_that_does_not_exist() {
        let (dir, path) = hub_toml_with(
            "missing-launcher",
            "[investigation]\nlauncher = \"/nonexistent/cc.bash\"\n",
        );

        let result = ConfigFile::read_from(&path);

        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(
            result.unwrap().investigation_launcher().program(),
            "/nonexistent/cc.bash"
        );
    }

    #[tokio::test]
    async fn a_jira_table_reaches_the_resolved_config_with_its_token() {
        let (dir, path) = hub_toml_with(
            "jira",
            "[jira]\nsite = \"example.atlassian.net\"\nprojects = [\"PROJ\"]\n",
        );
        let body = std::fs::read_to_string(&path).unwrap().replacen(
            "[credentials]\n",
            "[credentials]\njira_email = \"me@example.com\"\njira_token = \"jira-tok\"\n",
            1,
        );
        std::fs::write(&path, body).unwrap();

        let file = ConfigFile::read_from(&path);

        std::fs::remove_dir_all(&dir).unwrap();
        let resolved = file.unwrap().resolve(OpResponsibility::Inherited).await;
        let jira = resolved.unwrap().config.jira.unwrap();
        assert_eq!(jira.site.host(), "example.atlassian.net");
        assert_eq!(
            jira.projects
                .iter()
                .next()
                .map(domain::JiraProjectKey::as_str),
            Some("PROJ")
        );
        assert_eq!(jira.email.as_str(), "me@example.com");
        assert_eq!(jira.token.expose_secret(), "jira-tok");
    }

    #[test]
    fn a_jira_table_without_its_credentials_stops_the_read_naming_the_first_missing() {
        let (dir, path) = hub_toml_with(
            "jira-no-token",
            "[jira]\nsite = \"example.atlassian.net\"\nprojects = [\"PROJ\"]\n",
        );

        let result = ConfigFile::read_from(&path);

        std::fs::remove_dir_all(&dir).unwrap();
        let message = format!("{:#}", result.unwrap_err());
        assert!(message.contains("credentials.jira_email"), "{message}");
    }

    #[test]
    fn a_misspelled_key_in_the_jira_table_stops_the_read() {
        let (dir, path) = hub_toml_with(
            "jira-typo",
            "[jira]\nsite = \"example.atlassian.net\"\nproject = [\"PROJ\"]\n",
        );

        let result = ConfigFile::read_from(&path);

        std::fs::remove_dir_all(&dir).unwrap();
        let message = format!("{:#}", result.unwrap_err());
        assert!(message.contains("unknown field `project`"), "{message}");
    }

    #[test]
    fn validate_required_passes_with_both_fields_set() {
        assert!(validate_required(&credentials("tok", "user")).is_ok());
    }

    /// The login names my own tabs' authors out of their labels (decision 035), so one that
    /// cannot be a login is refused before anything else runs.
    #[rstest]
    #[case::space("al ice")]
    #[case::at_sign("@ooloth")]
    #[case::email("me@example.com")]
    fn validate_required_refuses_a_username_that_is_not_a_login(#[case] github_username: &str) {
        let err = validate_required(&credentials("tok", github_username)).unwrap_err();
        let message = format!("{err:#}");
        assert!(message.contains("credentials.github_username"), "{message}");
        assert!(message.contains("is not a GitHub login"), "{message}");
    }

    #[test]
    fn validate_required_keeps_the_username_as_written() {
        let login = validate_required(&credentials("tok", "Ooloth")).unwrap();
        assert_eq!(login.as_str(), "Ooloth");
    }

    #[rstest]
    #[case::empty_github_token("", "user", "github_token")]
    #[case::empty_github_username("tok", "", "github_username")]
    fn validate_required_fails_naming_the_empty_field(
        #[case] github_token: &str,
        #[case] github_username: &str,
        #[case] field: &str,
    ) {
        let err = validate_required(&credentials(github_token, github_username)).unwrap_err();
        assert!(err.to_string().contains(field), "{err}");
    }
}
