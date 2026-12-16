use anyhow::{bail, Result};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::pr::RepoSlug;
use crate::untrusted::UntrustedText;
use crate::urgency::Urgency;

/// How severe GitHub's advisory says a vulnerability is, most severe first.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash, Serialize, Deserialize)]
pub enum AlertSeverity {
    /// GitHub's `critical`.
    Critical,
    /// GitHub's `high`.
    High,
    /// GitHub's `medium`.
    Medium,
    /// GitHub's `low`.
    Low,
}

impl AlertSeverity {
    /// Reads a severity as GitHub's alerts API spells it.
    ///
    /// # Errors
    /// Returns an error naming the value when it is not one of GitHub's four severities, so an
    /// alert hub cannot rank is never ranked by a guess.
    pub fn parse(value: &str) -> Result<Self> {
        match value {
            "critical" => Ok(Self::Critical),
            "high" => Ok(Self::High),
            "medium" => Ok(Self::Medium),
            "low" => Ok(Self::Low),
            other => bail!("unknown Dependabot alert severity {other:?}"),
        }
    }

    /// The severity as GitHub spells it, for a row to show.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Critical => "critical",
            Self::High => "high",
            Self::Medium => "medium",
            Self::Low => "low",
        }
    }

    /// One level less severe. `Low` stays `Low`.
    const fn lowered(self) -> Self {
        match self {
            Self::Critical => Self::High,
            Self::High => Self::Medium,
            Self::Medium | Self::Low => Self::Low,
        }
    }
}

/// Whether the vulnerable dependency ships with the code or is only used to develop it.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Serialize, Deserialize)]
pub enum DependencyScope {
    /// The dependency ships, or GitHub did not say.
    Runtime,
    /// The dependency is only used in development, such as a test or build tool.
    Development,
}

impl DependencyScope {
    /// Reads a scope as GitHub's alerts API spells it.
    ///
    /// GitHub documents the field as nullable, and a missing scope reads as `Runtime`, so an
    /// alert GitHub could not place never ranks lower than it might deserve.
    ///
    /// # Errors
    /// Returns an error naming the value when it is neither `runtime` nor `development`.
    pub fn parse(value: Option<&str>) -> Result<Self> {
        match value {
            None | Some("runtime") => Ok(Self::Runtime),
            Some("development") => Ok(Self::Development),
            Some(other) => bail!("unknown Dependabot alert dependency scope {other:?}"),
        }
    }
}

/// The number GitHub gives an alert within its repository, which its link ends with.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct AlertNumber(u64);

impl AlertNumber {
    /// Wraps an alert number read from GitHub.
    #[must_use]
    pub const fn new(number: u64) -> Self {
        Self(number)
    }

    /// The number itself.
    #[must_use]
    pub const fn get(self) -> u64 {
        self.0
    }

    /// The alert's page on GitHub, built from the repository and this number in the form
    /// GitHub's own `html_url` takes, so the link carries no text from outside hub.
    #[must_use]
    pub fn link(self, repo: &RepoSlug) -> String {
        format!("https://github.com/{repo}/security/dependabot/{}", self.0)
    }
}

/// A package one upgrade fixes: its ecosystem, such as `npm`, and its name in that ecosystem.
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Hash, Serialize, Deserialize)]
pub struct VulnerablePackageName {
    ecosystem: String,
    name: String,
}

impl VulnerablePackageName {
    /// Names a package as GitHub's alerts API reports it.
    ///
    /// # Errors
    /// Returns an error when the ecosystem or the name is empty.
    pub fn new(ecosystem: &str, name: &str) -> Result<Self> {
        if ecosystem.is_empty() {
            bail!("a Dependabot alert's package has no ecosystem");
        }
        if name.is_empty() {
            bail!("a Dependabot alert's package has no name");
        }
        Ok(Self {
            ecosystem: ecosystem.to_string(),
            name: name.to_string(),
        })
    }

    /// The package's ecosystem, such as `npm` or `pip`.
    #[must_use]
    pub fn ecosystem(&self) -> &str {
        &self.ecosystem
    }

    /// The package's name in its ecosystem.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }
}

/// What a GitHub security advisory says about a vulnerability, in its reporters' and
/// maintainers' words, so it reaches an investigation only fenced.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Advisory {
    /// The advisory's one-line summary.
    pub summary: UntrustedText,
    /// The advisory's full description, usually Markdown.
    pub description: UntrustedText,
}

/// One open Dependabot security alert.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct DependabotAlert {
    /// The alert's number in its repository.
    pub number: AlertNumber,
    /// The package the alert is about.
    pub package: VulnerablePackageName,
    /// How severe the advisory says the vulnerability is.
    pub severity: AlertSeverity,
    /// Whether the vulnerable dependency ships or is development-only.
    pub scope: DependencyScope,
    /// The first version that fixes the vulnerability, when one exists.
    pub fixed_in: Option<String>,
    /// When GitHub opened the alert.
    pub opened_at: DateTime<Utc>,
    /// What the advisory behind the alert says.
    pub advisory: Advisory,
}

impl DependabotAlert {
    /// The severity the alert ranks by: its own, or one level lower when the dependency is
    /// development-only, because a development-only dependency does not ship.
    #[must_use]
    pub const fn ranking_severity(&self) -> AlertSeverity {
        match self.scope {
            DependencyScope::Runtime => self.severity,
            DependencyScope::Development => self.severity.lowered(),
        }
    }

    /// Where the alert ranks against every other signal. The highest an alert ranks is `High`, the
    /// tier production errors share, so no alert ranks in a tier above one. Inside that tier the
    /// list orders by age, so an old alert sits above a new production error.
    #[must_use]
    pub const fn urgency(&self) -> Urgency {
        match self.ranking_severity() {
            AlertSeverity::Critical => Urgency::High,
            AlertSeverity::High => Urgency::Medium,
            AlertSeverity::Medium | AlertSeverity::Low => Urgency::Low,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rstest::rstest;

    fn alert(severity: AlertSeverity, scope: DependencyScope) -> DependabotAlert {
        DependabotAlert {
            number: AlertNumber::new(1),
            package: VulnerablePackageName::new("npm", "glob").unwrap(),
            severity,
            scope,
            fixed_in: None,
            opened_at: DateTime::parse_from_rfc3339("2026-12-01T00:00:00Z")
                .unwrap()
                .to_utc(),
            advisory: Advisory {
                summary: UntrustedText::new("glob summary"),
                description: UntrustedText::new("glob description"),
            },
        }
    }

    #[rstest]
    #[case::critical_runtime("critical", Some("runtime"), Urgency::High)]
    #[case::critical_without_a_scope("critical", None, Urgency::High)]
    #[case::critical_development("critical", Some("development"), Urgency::Medium)]
    #[case::high_runtime("high", Some("runtime"), Urgency::Medium)]
    #[case::high_development("high", Some("development"), Urgency::Low)]
    #[case::medium_runtime("medium", Some("runtime"), Urgency::Low)]
    #[case::medium_development("medium", Some("development"), Urgency::Low)]
    #[case::low_runtime("low", Some("runtime"), Urgency::Low)]
    #[case::low_development("low", Some("development"), Urgency::Low)]
    fn an_alert_ranks_by_its_severity_lowered_when_development_only(
        #[case] severity: &str,
        #[case] scope: Option<&str>,
        #[case] expected: Urgency,
    ) {
        let alert = alert(
            AlertSeverity::parse(severity).unwrap(),
            DependencyScope::parse(scope).unwrap(),
        );
        assert_eq!(alert.urgency(), expected);
    }

    #[test]
    fn an_unknown_severity_is_refused_by_name() {
        let error = AlertSeverity::parse("moderate").unwrap_err().to_string();
        assert!(error.contains("\"moderate\""), "{error}");
    }

    #[test]
    fn an_unknown_scope_is_refused_by_name() {
        let error = DependencyScope::parse(Some("test"))
            .unwrap_err()
            .to_string();
        assert!(error.contains("\"test\""), "{error}");
    }

    #[test]
    fn a_package_without_a_name_is_refused() {
        assert!(VulnerablePackageName::new("npm", "").is_err());
    }

    #[test]
    fn an_alert_links_to_its_page_on_github() {
        let repo = RepoSlug::new("ooloth", "michaeluloth.com");
        assert_eq!(
            AlertNumber::new(200).link(&repo),
            "https://github.com/ooloth/michaeluloth.com/security/dependabot/200"
        );
    }
}
