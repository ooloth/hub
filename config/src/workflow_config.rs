//! The workflows a `[[project.workflow]]` or `[[project.environment.workflow]]` entry names, and
//! the keys each one reads.
// `deny_unknown_fields` makes serde generate an empty field enum for each variant with no keys,
// and clippy's `empty_enums` refuses it inside the derive's output, where an attribute on
// `WorkflowConfig` does not reach. Making them unit variants would silence the lint and also let
// them accept any key, so the lint is allowed for this file alone, which holds nothing else.
#![allow(
    clippy::empty_enums,
    reason = "serde's derive generates an empty field enum for each key-less variant"
)]

use serde::Deserialize;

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
        /// Whether a request for my review by name here starts a review session without a
        /// keypress while the TUI is open (decision 036). Defaults to `false`.
        #[serde(default)]
        auto_review: bool,
    },
    /// Poll open GitHub issues for a repo (`name = "github-issues"`).
    #[serde(rename = "github-issues")]
    GithubIssues {},
    /// Poll open Dependabot security alerts for a repo (`name = "github-dependabot-alerts"`).
    ///
    /// These are the alerts on the repo's security tab, not Dependabot's pull requests.
    #[serde(rename = "github-dependabot-alerts")]
    GithubDependabotAlerts {},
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
