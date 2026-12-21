//! What every GraphQL request hub sends to GitHub shares: how it is sent, the shape of GitHub's
//! answer, and how many such requests one source holds open at once.

use anyhow::{Context, Result};
use serde::de::DeserializeOwned;
use serde::Deserialize;

/// Requests to GitHub's GraphQL API one source holds open at once: the pull request searches and
/// their patch reads, or the repositories whose issues are read. Each source has its own six, and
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
}

impl<T> GraphQlAnswer<T> {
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
