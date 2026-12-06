use anyhow::{Context, Result};
use serde::Deserialize;
use std::collections::HashMap;

#[derive(Debug, Deserialize, PartialEq, Eq)]
pub(crate) struct HubToml {
    pub credentials: CredentialsToml,
    #[serde(default)]
    pub project: Vec<Project>,
    pub monitor: Option<Monitor>,
    #[serde(default)]
    pub investigation: crate::investigation::InvestigationToml,
    #[serde(default)]
    pub prs: PrsToml,
}

/// The `[prs]` section of `hub.toml`: author lists the `github-prs` workflows share.
#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct PrsToml {
    /// The authors a `teammates_only` repository shows, as GitHub logins.
    #[serde(default)]
    pub teammates: Vec<String>,
    /// Authors hidden in every repository whose own `include_authors` does not name them, unless
    /// they ask for my review by name.
    #[serde(default)]
    pub exclude_authors: Vec<String>,
}

/// Raw credential values from the `[credentials]` section of `hub.toml`.
/// `op://` references are resolved later, by [`crate::ConfigFile::resolve`].
#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
pub struct CredentialsToml {
    /// GitHub personal access token (plain value or `op://` reference).
    pub github_token: String,
    /// GitHub username associated with the token.
    pub github_username: String,
    /// Optional Linear API token.
    pub linear_token: Option<String>,
    /// Optional Loki API token.
    pub loki_token: Option<String>,
    /// Additional named credentials for private integrations.
    #[serde(flatten)]
    pub extra: HashMap<String, String>,
}

/// A project tracked by hub, from a `[[project]]` entry in `hub.toml`.
#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
pub struct Project {
    /// What the TUI calls the project. Defaults to the repository's name.
    pub name: Option<String>,
    /// What tmux window names and Rex tab labels call the project: lowercase letters, digits
    /// and single hyphens, at most 20 characters. Defaults to the repository's
    /// name as a window shows it.
    pub short_name: Option<String>,
    /// GitHub repo slug in `owner/repo` form, validated when the file is read.
    pub repo: domain::RepoSlug,
    /// Workflows enabled at the repo level (e.g. PRs, CI).
    #[serde(default)]
    pub workflow: Vec<WorkflowConfig>,
    /// Per-environment configurations (e.g. prod, staging).
    #[serde(default)]
    pub environment: Vec<Environment>,
}

/// A deployment environment within a project, from `[[project.environment]]`.
#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
pub struct Environment {
    /// Environment name (e.g. `prod`, `staging`).
    pub env: String,
    /// GCP project ID for Cloud Logging queries.
    pub gcp_project: Option<String>,
    /// GCP region used to scope log queries.
    pub gcp_region: Option<String>,
    /// Loki push/query endpoint URL.
    pub loki_endpoint: Option<String>,
    /// Grafana base URL used to generate deep-link URLs in alerts.
    pub grafana_url: Option<String>,
    /// Workflows enabled for this environment (e.g. log queries).
    #[serde(default)]
    pub workflow: Vec<WorkflowConfig>,
}

/// A workflow configuration entry, discriminated by the `name` field in TOML.
///
/// A key a workflow does not read is refused, so a misspelled one, such as `teamates_only`,
/// stops hub at startup rather than leaving the setting at its default.
#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(tag = "name", deny_unknown_fields)]
pub enum WorkflowConfig {
    /// Poll GitHub Actions runs for a repo (`name = "github-ci"`).
    #[serde(rename = "github-ci")]
    GithubCi {
        /// How far back to look for runs (e.g. `"24h"`). Defaults to `"24h"`.
        lookback: Option<String>,
    },
    /// Poll open pull requests for a repo (`name = "github-prs"`).
    #[serde(rename = "github-prs")]
    GithubPrs {
        /// Whether only `[prs] teammates` show, rather than everyone, before `include_authors`
        /// and `exclude_authors` add and remove names. Defaults to `false`.
        #[serde(default)]
        teammates_only: bool,
        /// PR authors to show here, even when `[prs]` excludes them.
        #[serde(default)]
        include_authors: Vec<String>,
        /// PR authors to hide here (e.g. bots), teammates included, unless they ask for my review
        /// by name.
        #[serde(default)]
        exclude_authors: Vec<String>,
    },
    /// Poll open GitHub issues for a repo (`name = "github-issues"`).
    #[serde(rename = "github-issues")]
    GithubIssues {},
    /// Query Google Cloud Logging (`name = "gcp-logs"`).
    #[serde(rename = "gcp-logs")]
    GcpLogs {
        /// Display title shown in the TUI for this query.
        title: String,
        /// Log filter query string.
        query: String,
        /// How far back to query (e.g. `"1h"`). Defaults to `"1h"`.
        lookback: Option<String>,
        /// JSON field name containing the log message. Defaults to `"message"`.
        message_field: Option<String>,
    },
    /// Query a Loki instance (`name = "loki-logs"`).
    #[serde(rename = "loki-logs")]
    LokiLogs {
        /// Display title shown in the TUI for this query.
        title: String,
        /// `LogQL` query string.
        query: String,
        /// How far back to query (e.g. `"1h"`). Defaults to `"1h"`.
        lookback: Option<String>,
        /// JSON field name containing the log message. Defaults to `"message"`.
        message_field: Option<String>,
    },
}

/// Monitor configuration from the `[monitor]` section of `hub.toml`.
#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
pub struct Monitor {
    /// Private workflows every refresh runs, by name. The daemon and the TUI both pass them to
    /// hub-private's status orchestrator.
    #[serde(default)]
    pub workflow: Vec<MonitorWorkflowConfig>,
}

/// A single workflow entry under `[[monitor.workflow]]`.
#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
pub struct MonitorWorkflowConfig {
    /// Workflow name, as hub-private's status orchestrator matches it.
    pub name: String,
}

pub(crate) fn parse(content: &str) -> Result<HubToml> {
    toml::from_str(content).context("failed to parse hub.toml")
}

pub(crate) fn parse_file(path: &str) -> Result<HubToml> {
    let content = std::fs::read_to_string(path).with_context(|| {
        if std::path::Path::new(path)
            .try_exists()
            .unwrap_or(false)
        {
            format!("failed to read {path}")
        } else {
            format!("{path} not found — copy hub.example.toml to hub.toml and add a [credentials] section")
        }
    })?;
    parse(&content)
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;
    use rstest::rstest;

    const CREDENTIALS: &str = r#"
        [credentials]
        github_token = "test-token"
        github_username = "testuser"
    "#;

    fn with_credentials(rest: &str) -> String {
        format!("{CREDENTIALS}\n{rest}")
    }

    #[test]
    fn credentials_only_config_parses() {
        let result = parse(CREDENTIALS).unwrap();
        assert_eq!(result.credentials.github_token, "test-token");
        assert_eq!(result.credentials.github_username, "testuser");
        assert!(result.credentials.linear_token.is_none());
        assert!(result.credentials.loki_token.is_none());
        assert_eq!(result.credentials.extra, HashMap::<String, String>::new());
        assert_eq!(result.project, vec![]);
        assert!(result.monitor.is_none());
    }

    #[test]
    fn credentials_with_all_fields_parse() {
        let result = parse(
            r#"
            [credentials]
            github_token = "tok"
            github_username = "user"
            linear_token = "lin"
            loki_token = "loki"
            service_url = "http://service.local"
            service_api_key = "key"
        "#,
        )
        .unwrap();
        assert_eq!(result.credentials.linear_token.as_deref(), Some("lin"));
        assert_eq!(result.credentials.loki_token.as_deref(), Some("loki"));
        // Unrecognized credential keys land in the `extra` catch-all map, so
        // private integrations resolve their own keys by name without a typed
        // field per service.
        assert_eq!(
            result
                .credentials
                .extra
                .get("service_url")
                .map(String::as_str),
            Some("http://service.local")
        );
        assert_eq!(
            result
                .credentials
                .extra
                .get("service_api_key")
                .map(String::as_str),
            Some("key")
        );
    }

    #[rstest]
    #[case("github-ci", WorkflowConfig::GithubCi { lookback: None })]
    #[case("github-issues", WorkflowConfig::GithubIssues {})]
    #[case("github-prs", WorkflowConfig::GithubPrs { teammates_only: false, include_authors: vec![], exclude_authors: vec![] })]
    fn all_workflow_types_parse_with_name_only(
        #[case] name: &str,
        #[case] expected: WorkflowConfig,
    ) {
        let toml = with_credentials(&format!(
            r#"
            [[project]]
            name = "hub"
            repo = "ooloth/hub"

            [[project.workflow]]
            name = "{name}"
        "#
        ));
        let result = parse(&toml).unwrap();
        assert_eq!(result.project[0].workflow, vec![expected]);
    }

    #[test]
    fn a_github_ci_lookback_is_read() {
        let result = parse(&with_credentials(
            r#"
            [[project]]
            name = "hub"
            repo = "ooloth/hub"

            [[project.workflow]]
            name = "github-ci"
            lookback = "48h"
        "#,
        ))
        .unwrap();
        assert_eq!(
            result.project[0].workflow,
            vec![WorkflowConfig::GithubCi {
                lookback: Some("48h".into()),
            }]
        );
    }

    #[test]
    fn github_prs_author_lists_are_read() {
        let result = parse(&with_credentials(
            r#"
            [[project]]
            name = "hub"
            repo = "ooloth/hub"

            [[project.workflow]]
            name = "github-prs"
            teammates_only = true
            include_authors = ["dana"]
            exclude_authors = ["dependabot", "renovate"]
        "#,
        ))
        .unwrap();
        assert_eq!(
            result.project[0].workflow,
            vec![WorkflowConfig::GithubPrs {
                teammates_only: true,
                include_authors: vec!["dana".into()],
                exclude_authors: vec!["dependabot".into(), "renovate".into()],
            }]
        );
    }

    #[rstest]
    #[case::github_prs("github-prs", "teamates_only = true", "teamates_only")]
    #[case::github_ci("github-ci", "look_back = \"48h\"", "look_back")]
    fn a_misspelled_workflow_key_is_refused_naming_it(
        #[case] name: &str,
        #[case] line: &str,
        #[case] key: &str,
    ) {
        let toml = with_credentials(&format!(
            "[[project]]\nrepo = \"ooloth/hub\"\n[[project.workflow]]\nname = \"{name}\"\n{line}"
        ));
        let error = parse(&toml).unwrap_err();
        assert!(format!("{error:#}").contains(key), "{error:#}");
    }

    #[test]
    fn the_prs_section_is_read() {
        let result = parse(&with_credentials(
            r#"
            [prs]
            teammates = ["alice", "bob"]
            exclude_authors = ["renovate[bot]"]
        "#,
        ))
        .unwrap();
        assert_eq!(
            result.prs,
            PrsToml {
                teammates: vec!["alice".into(), "bob".into()],
                exclude_authors: vec!["renovate[bot]".into()],
            }
        );
    }

    #[test]
    fn a_misspelled_key_in_the_prs_section_is_refused() {
        let error = parse(&with_credentials("[prs]\nteamates = [\"alice\"]")).unwrap_err();
        assert!(format!("{error:#}").contains("teamates"), "{error:#}");
    }

    #[test]
    fn loki_logs_parses_with_required_fields_only() {
        let result = parse(&with_credentials(
            r#"
            [[project]]
            name = "myapp"
            repo = "org/myapp"

            [[project.environment]]
            env = "internal"
            loki_endpoint = "https://loki.example.com"

            [[project.environment.workflow]]
            name = "loki-logs"
            title = "app errors"
            query = '{app="myapp"} | logfmt | level="error"'
        "#,
        ))
        .unwrap();
        let env = &result.project[0].environment[0];
        assert_eq!(
            env.loki_endpoint.as_deref(),
            Some("https://loki.example.com")
        );
        assert_eq!(
            env.workflow,
            vec![WorkflowConfig::LokiLogs {
                title: "app errors".into(),
                query: "{app=\"myapp\"} | logfmt | level=\"error\"".into(),
                lookback: None,
                message_field: None,
            }]
        );
    }

    #[test]
    fn loki_logs_parses_with_lookback() {
        let result = parse(&with_credentials(
            r#"
            [[project]]
            name = "myapp"
            repo = "org/myapp"

            [[project.environment]]
            env = "internal"
            loki_endpoint = "https://loki.example.com"

            [[project.environment.workflow]]
            name = "loki-logs"
            title = "worker panics"
            query = '{app="myapp",component="worker"} |= "panic"'
            lookback = "30m"
        "#,
        ))
        .unwrap();
        assert_eq!(
            result.project[0].environment[0].workflow,
            vec![WorkflowConfig::LokiLogs {
                title: "worker panics".into(),
                query: r#"{app="myapp",component="worker"} |= "panic""#.into(),
                lookback: Some("30m".into()),
                message_field: None,
            }]
        );
    }

    #[test]
    fn gcp_logs_parses_with_required_fields_only() {
        let result = parse(&with_credentials(
            r#"
            [[project]]
            name = "myapp"
            repo = "org/myapp"

            [[project.environment]]
            env = "neuro"
            gcp_project = "my-org-prod"

            [[project.environment.workflow]]
            name = "gcp-logs"
            title = "errors"
            query = 'resource.type="cloud_run_revision" AND severity>=ERROR'
        "#,
        ))
        .unwrap();
        let env = &result.project[0].environment[0];
        assert_eq!(env.gcp_project.as_deref(), Some("my-org-prod"));
        assert_eq!(
            env.workflow,
            vec![WorkflowConfig::GcpLogs {
                title: "errors".into(),
                query: "resource.type=\"cloud_run_revision\" AND severity>=ERROR".into(),
                lookback: None,
                message_field: None,
            }]
        );
    }

    #[test]
    fn gcp_logs_parses_with_lookback() {
        let result = parse(&with_credentials(
            r#"
            [[project]]
            name = "myapp"
            repo = "org/myapp"

            [[project.environment]]
            env = "neuro"
            gcp_project = "my-org-prod"
            gcp_region = "us-central1"

            [[project.environment.workflow]]
            name = "gcp-logs"
            title = "errors"
            query = 'resource.type="cloud_run_revision" AND severity>=ERROR'
            lookback = "30m"
        "#,
        ))
        .unwrap();
        assert_eq!(
            result.project[0].environment[0].workflow,
            vec![WorkflowConfig::GcpLogs {
                title: "errors".into(),
                query: "resource.type=\"cloud_run_revision\" AND severity>=ERROR".into(),
                lookback: Some("30m".into()),
                message_field: None,
            }]
        );
    }

    /// Monitor workflow names are not checked against hub's own, because
    /// private integrations add names hub does not know.
    #[rstest]
    #[case::known("github-prs")]
    #[case::unknown("private-integration")]
    fn a_monitor_workflow_name_is_kept_whether_or_not_hub_knows_it(#[case] name: &str) {
        let result = parse(&with_credentials(&format!(
            r#"
            [[monitor.workflow]]
            name = "{name}"
        "#
        )))
        .unwrap();
        let monitor = result.monitor.unwrap();
        assert_eq!(
            monitor.workflow,
            vec![MonitorWorkflowConfig {
                name: name.to_string()
            }]
        );
    }

    #[test]
    fn unknown_workflow_name_is_an_error() {
        let err = parse(&with_credentials(
            r#"
            [[project]]
            name = "hub"
            repo = "ooloth/hub"

            [[project.workflow]]
            name = "nonexistent-workflow"
        "#,
        ))
        .unwrap_err();
        assert!(err.to_string().contains("failed to parse hub.toml"));
    }

    /// A malformed slug fails at startup, naming itself, rather than later
    /// when fetch or a launch first needs it.
    #[test]
    fn a_malformed_repo_fails_to_load_naming_it() {
        let err = parse(&with_credentials(
            r#"
            [[project]]
            name = "hub"
            repo = "hub"
        "#,
        ))
        .unwrap_err();
        assert!(
            format!("{err:#}").contains(r#"invalid repo slug "hub""#),
            "{err:#}"
        );
    }

    #[test]
    fn a_project_can_set_a_short_name_and_leave_out_its_name() {
        let result = parse(&with_credentials(
            r#"
            [[project]]
            repo = "ooloth/michaeluloth.com"
            short_name = "site"
        "#,
        ))
        .unwrap();

        assert_eq!(result.project[0].name, None);
        assert_eq!(result.project[0].short_name.as_deref(), Some("site"));
    }

    /// The example is what a new device copies, so hub's own reader has to
    /// accept it, not only the schema taplo checks it against.
    #[test]
    fn the_example_config_loads() {
        let example = concat!(env!("CARGO_MANIFEST_DIR"), "/../hub.example.toml");
        let hub_toml = parse_file(example).unwrap();

        let projects = crate::Projects::resolve(hub_toml.project).unwrap();

        assert_ne!(projects.as_slice(), []);
    }

    #[test]
    fn a_missing_file_is_an_error_saying_it_was_not_found() {
        let err = parse_file("/nonexistent/path/hub.toml").unwrap_err();
        assert!(err.to_string().contains("not found"));
    }

    #[test]
    fn a_project_without_workflows_parses_with_none() {
        let result = parse(&with_credentials(
            r#"
            [[project]]
            name = "hub"
            repo = "ooloth/hub"
        "#,
        ))
        .unwrap();
        assert_eq!(result.project.len(), 1);
        assert_eq!(result.project[0].name.as_deref(), Some("hub"));
        assert_eq!(result.project[0].repo.to_string(), "ooloth/hub");
        assert_eq!(result.project[0].workflow, vec![]);
        assert_eq!(result.project[0].environment, vec![]);
    }

    #[test]
    fn a_full_device_config_parses_every_section() {
        let result = parse(
            r#"
            [credentials]
            github_token = "op://Scripts/GitHub/token"
            github_username = "testuser"
            linear_token = "op://Scripts/Linear/key"

            [[project]]
            name = "myapp"
            repo = "org/myapp"

            [[project.workflow]]
            name = "github-prs"
            exclude_authors = ["dependabot"]

            [[project.workflow]]
            name = "github-issues"

            [[project.environment]]
            env = "internal"
            loki_endpoint = "https://loki.example.com"
            grafana_url = "https://grafana.example.com"

            [[project.environment.workflow]]
            name = "loki-logs"
            title = "app errors"
            query = '{app="myapp"} | logfmt | level="error"'
            lookback = "1h"

            [[project.environment]]
            env = "neuro"
            gcp_project = "org-prod"
            gcp_region = "us-central1"

            [[project.environment.workflow]]
            name = "gcp-logs"
            title = "errors"
            query = 'resource.type="cloud_run_revision" AND severity>=ERROR'

            [[project.environment.workflow]]
            name = "gcp-logs"
            title = "errors (external)"
            query = 'resource.type="cloud_run_revision" AND severity>=ERROR AND labels."user-type"="external"'
            lookback = "30m"

            [[monitor.workflow]]
            name = "github-prs"

            [investigation]
            launcher = "/opt/tools/cc.bash"

            [investigation.mcp_servers.atlassian-rovo]
            type = "http"
            url = "https://mcp.atlassian.com/v1/mcp"
        "#,
        )
        .unwrap();
        insta::assert_debug_snapshot!(result);
    }

    proptest! {
        #[test]
        fn project_fields_round_trip(
            name in "[a-zA-Z][a-zA-Z0-9_. -]{0,30}",
            owner in "[a-zA-Z][a-zA-Z0-9_-]{0,15}",
            repo in "[a-zA-Z][a-zA-Z0-9_-]{0,15}",
        ) {
            let toml = format!(
                "[credentials]\ngithub_token = \"tok\"\ngithub_username = \"user\"\n\n[[project]]\nname = \"{name}\"\nrepo = \"{owner}/{repo}\"\n"
            );
            let result = parse(&toml).unwrap();
            prop_assert_eq!(result.project[0].name.as_deref(), Some(name.as_str()));
            prop_assert_eq!(result.project[0].repo.to_string(), format!("{owner}/{repo}"));
        }
    }
}
