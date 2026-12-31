//! How hub sends a GraphQL request to GitHub and reads its answer, and how many requests to GitHub
//! one source holds open at once.

use anyhow::{Context, Result};
use serde::de::DeserializeOwned;
use serde::Deserialize;

/// Requests to GitHub one source holds open at once: the pull request searches and their patch
/// reads, or the repositories whose issues are read. Each source has its own six, and
/// the sources run alongside each other. Six at once answered without refusal against the real
/// data (read 2026-11-30, issue #437).
pub(super) const MAX_IN_FLIGHT: usize = 6;

const _: () = assert!(
    MAX_IN_FLIGHT >= 1,
    "a source sends at least one request at a time"
);

/// GitHub's answer to a GraphQL request.
#[derive(Deserialize)]
pub(super) struct GraphQlAnswer<T> {
    /// `None` when GitHub refused the query, such as one over its node limit.
    pub(super) data: Option<T>,
    #[serde(default)]
    pub(super) errors: Vec<GraphQlError>,
}

/// One error GitHub reported beside, or in place of, its data.
#[derive(Deserialize)]
pub(super) struct GraphQlError {
    pub(super) message: String,
    /// What kind of error GitHub calls it, such as `NOT_FOUND`.
    #[serde(rename = "type")]
    kind: Option<String>,
}

impl GraphQlError {
    /// Whether GitHub says that what the query named doesn't exist, or that the token can't see it.
    pub(super) fn is_not_found(&self) -> bool {
        self.kind.as_deref() == Some("NOT_FOUND")
    }
}

impl<T> GraphQlAnswer<T> {
    /// Whether GitHub gave at least one error, and each says something named doesn't exist.
    pub(super) fn says_only_not_found(&self) -> bool {
        !self.errors.is_empty() && self.errors.iter().all(GraphQlError::is_not_found)
    }

    /// Every error GitHub reported, as its messages joined by `; `.
    pub(super) fn messages(&self) -> String {
        self.errors
            .iter()
            .map(|error| error.message.as_str())
            .collect::<Vec<_>>()
            .join("; ")
    }
}

/// `body` sent to GitHub's GraphQL API at `base`, and GitHub's answer read as `R`.
///
/// # Errors
/// Returns an error when GitHub can't be reached, answers with an error status, or sends an
/// answer that doesn't read as `R`.
pub(super) async fn post<R: DeserializeOwned>(
    client: &reqwest::Client,
    base: &str,
    token: &str,
    body: &serde_json::Value,
) -> Result<R> {
    client
        .post(format!("{base}/graphql"))
        .bearer_auth(token)
        .header("User-Agent", "hub-cli")
        .json(body)
        .send()
        .await
        .context("failed to reach GitHub GraphQL API")?
        .error_for_status()
        .context("GitHub GraphQL API returned an error")?
        .json()
        .await
        .context("failed to parse GitHub GraphQL response")
}
