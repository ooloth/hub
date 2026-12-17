//! The `[jira]` table and the Jira credentials, checked when `hub.toml` is read.

use anyhow::{anyhow, bail, Result};
use serde::Deserialize;

use crate::toml::CredentialsToml;

/// The `[jira]` table of `hub.toml`, as written.
#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct JiraToml {
    /// The Jira Cloud site, such as `example.atlassian.net`.
    pub site: String,
    /// The keys of the projects whose unresolved issues hub shows.
    pub projects: Vec<String>,
}

/// Where hub reads Jira, checked, with the token still as written: a plain value or an `op://`
/// reference nobody has asked 1Password about yet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct JiraFile {
    pub site: domain::JiraSite,
    pub projects: Vec<domain::JiraProjectKey>,
    pub email: domain::AtlassianEmail,
    pub token: String,
}

/// Checks the `[jira]` table against the credentials it needs.
///
/// Without a `[jira]` table hub never asks Jira, so Jira credentials set without one are refused
/// rather than resolved for nothing: they say the device meant to read Jira and does not.
///
/// # Errors
/// Returns which setting is missing or malformed, naming it as `hub.toml` spells it.
pub(crate) fn resolve(
    table: Option<&JiraToml>,
    credentials: &CredentialsToml,
) -> Result<Option<JiraFile>> {
    let Some(table) = table else {
        if credentials.jira_email.is_some() || credentials.jira_token.is_some() {
            bail!(
                "credentials.jira_email or credentials.jira_token is set, but hub.toml has no [jira] \
                 table, so hub would never ask Jira: add [jira] with site and projects, or remove them"
            );
        }
        return Ok(None);
    };
    let site =
        domain::JiraSite::parse(&table.site).map_err(|reason| anyhow!("[jira] site: {reason}"))?;
    let projects = project_keys(&table.projects)?;
    let Some(email) = &credentials.jira_email else {
        bail!("credentials.jira_email is required with a [jira] table");
    };
    let email = domain::AtlassianEmail::parse(email)
        .map_err(|reason| anyhow!("credentials.jira_email: {reason}"))?;
    let Some(token) = credentials.jira_token.clone() else {
        bail!("credentials.jira_token is required with a [jira] table");
    };
    Ok(Some(JiraFile {
        site,
        projects,
        email,
        token,
    }))
}

/// The project keys `[jira] projects` lists: at least one, each a key, none twice.
fn project_keys(raw: &[String]) -> Result<Vec<domain::JiraProjectKey>> {
    if raw.is_empty() {
        bail!("[jira] projects lists no project, so hub would read nothing from Jira");
    }
    let mut keys: Vec<domain::JiraProjectKey> = Vec::with_capacity(raw.len());
    for value in raw {
        let key = domain::JiraProjectKey::parse(value)
            .map_err(|reason| anyhow!("[jira] projects: {reason}"))?;
        if keys.contains(&key) {
            bail!("[jira] projects lists {key} more than once");
        }
        keys.push(key);
    }
    Ok(keys)
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use rstest::rstest;

    use super::*;

    fn credentials(email: Option<&str>, token: Option<&str>) -> CredentialsToml {
        CredentialsToml {
            github_token: "tok".into(),
            github_username: "user".into(),
            linear_token: None,
            loki_token: None,
            jira_email: email.map(Into::into),
            jira_token: token.map(Into::into),
            extra: HashMap::new(),
        }
    }

    fn table(site: &str, projects: &[&str]) -> JiraToml {
        JiraToml {
            site: site.into(),
            projects: projects.iter().map(|p| (*p).to_string()).collect(),
        }
    }

    #[test]
    fn without_a_jira_table_or_jira_credentials_there_is_nothing_to_read() {
        assert_eq!(resolve(None, &credentials(None, None)).unwrap(), None);
    }

    #[test]
    fn a_jira_table_with_both_credentials_names_the_site_projects_and_account() {
        let file = resolve(
            Some(&table("Example.atlassian.net", &["proj", "OTHER"])),
            &credentials(Some("me@example.com"), Some("op://Vault/Jira/token")),
        )
        .unwrap()
        .unwrap();

        assert_eq!(file.site.host(), "example.atlassian.net");
        assert_eq!(
            file.projects
                .iter()
                .map(domain::JiraProjectKey::as_str)
                .collect::<Vec<_>>(),
            ["PROJ", "OTHER"]
        );
        assert_eq!(file.email.as_str(), "me@example.com");
        assert_eq!(file.token, "op://Vault/Jira/token");
    }

    #[rstest]
    #[case::no_token(Some("me@example.com"), None, "credentials.jira_token")]
    #[case::no_email(None, Some("tok"), "credentials.jira_email")]
    #[case::bad_email(Some("op://Vault/Jira/email"), Some("tok"), "credentials.jira_email")]
    fn a_jira_table_without_usable_credentials_is_refused_naming_the_setting(
        #[case] email: Option<&str>,
        #[case] token: Option<&str>,
        #[case] setting: &str,
    ) {
        let error = resolve(
            Some(&table("example.atlassian.net", &["PROJ"])),
            &credentials(email, token),
        )
        .unwrap_err();
        let message = format!("{error:#}");
        assert!(message.contains(setting), "{message}");
    }

    #[rstest]
    #[case::bad_site("https://example.atlassian.net", &["PROJ"], "[jira] site")]
    #[case::no_projects("example.atlassian.net", &[], "[jira] projects")]
    #[case::bad_project("example.atlassian.net", &["PRO J"], "[jira] projects")]
    #[case::repeated_project("example.atlassian.net", &["PROJ", "proj"], "PROJ")]
    fn a_jira_table_hub_cannot_read_is_refused_naming_the_setting(
        #[case] site: &str,
        #[case] projects: &[&str],
        #[case] named: &str,
    ) {
        let error = resolve(
            Some(&table(site, projects)),
            &credentials(Some("me@example.com"), Some("tok")),
        )
        .unwrap_err();
        let message = format!("{error:#}");
        assert!(message.contains(named), "{message}");
    }

    #[rstest]
    #[case::token_only(None, Some("tok"))]
    #[case::email_only(Some("me@example.com"), None)]
    fn jira_credentials_without_a_jira_table_are_refused(
        #[case] email: Option<&str>,
        #[case] token: Option<&str>,
    ) {
        let error = resolve(None, &credentials(email, token)).unwrap_err();
        let message = format!("{error:#}");
        assert!(message.contains("no [jira] table"), "{message}");
    }
}
