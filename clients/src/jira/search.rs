//! One project's searches, read page by page through Atlassian's gateway.

use std::fmt;

use anyhow::{bail, Context, Result};
use domain::{AtlassianEmail, JiraProjectKey};
use tokio::time::Instant;

use super::wire::{WireError, WirePage};

/// The most pages any one search reads, so every read is bounded. It caps the details search at
/// 5,000 issues that are not done (50 pages of 100), above which the project's source fails.
pub(super) const PAGE_LIMIT: usize = 50;

/// Which of a project's three searches a page belongs to, named in every error it raises.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SearchKind {
    /// Every issue's fields.
    Details,
    /// The keys, for the team's order.
    TeamOrder,
    /// The keys assigned to the token's account.
    Mine,
}

impl fmt::Display for SearchKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Details => "details search",
            Self::TeamOrder => "team-order search",
            Self::Mine => "my-issues search",
        })
    }
}

/// What one search asks for.
pub(super) struct Query<'a> {
    pub(super) kind: SearchKind,
    pub(super) jql: &'a str,
    pub(super) fields: &'a str,
    pub(super) per_page: usize,
}

/// One project's searches, sent to the gateway with the account's credentials.
pub(super) struct Search {
    pub(super) client: reqwest::Client,
    pub(super) url: String,
    pub(super) email: AtlassianEmail,
    pub(super) token: String,
    pub(super) project: JiraProjectKey,
    pub(super) deadline: Instant,
}

/// What a page says about the pages after it.
enum Next {
    Page(String),
    Last,
}

impl Search {
    /// Every issue `query` matches, read page by page until Jira says a page is the last, at most
    /// [`PAGE_LIMIT`] pages, all before the deadline.
    pub(super) async fn all<Item: serde::de::DeserializeOwned>(
        &self,
        query: &Query<'_>,
    ) -> Result<Vec<Item>> {
        let project = &self.project;
        let kind = query.kind;
        let mut issues = Vec::new();
        let mut next: Option<String> = None;
        for page in 1..=PAGE_LIMIT {
            let body =
                tokio::time::timeout_at(self.deadline, self.page(query, page, next.as_deref()))
                    .await
                    .with_context(|| {
                        format!(
                        "{project}'s {kind} ran out of time on page {page}, with {} issues read",
                        issues.len()
                    )
                    })??;
            let (items, after) = body;
            issues.extend(items);
            match after {
                Next::Page(token) => next = Some(token),
                Next::Last => return Ok(issues),
            }
        }
        bail!(
            "{project}'s {kind} has more than {PAGE_LIMIT} pages, more than hub reads in one refresh"
        )
    }

    /// One page of `query`, and what it says about the next.
    async fn page<Item: serde::de::DeserializeOwned>(
        &self,
        query: &Query<'_>,
        page: usize,
        token: Option<&str>,
    ) -> Result<(Vec<Item>, Next)> {
        let project = &self.project;
        let kind = query.kind;
        let max_results = query.per_page.to_string();
        let mut params = vec![
            ("jql", query.jql),
            ("fields", query.fields),
            ("maxResults", max_results.as_str()),
        ];
        if let Some(token) = token {
            params.push(("nextPageToken", token));
        }
        let response = self
            .client
            .get(&self.url)
            .query(&params)
            .basic_auth(self.email.as_str(), Some(&self.token))
            .header("Accept", "application/json")
            .send()
            .await
            .with_context(|| {
                format!("failed to reach Jira for page {page} of {project}'s {kind}")
            })?;
        let status = response.status();
        if !status.is_success() {
            let reason = match response.json::<WireError>().await {
                Ok(error) => jira_messages(&error),
                Err(_) => "no message".to_string(),
            };
            bail!("Jira refused page {page} of {project}'s {kind} ({status}): {reason}");
        }
        let body: WirePage<Item> = response
            .json()
            .await
            .with_context(|| format!("failed to parse page {page} of {project}'s {kind}"))?;
        let next = match (body.next_page_token, body.is_last) {
            (Some(token), _) => Next::Page(token),
            (None, Some(true)) => Next::Last,
            (None, Some(false)) => bail!(
                "Jira said page {page} of {project}'s {kind} is not the last, but gave no next page"
            ),
            (None, None) => bail!(
                "page {page} of {project}'s {kind} says neither that it is the last nor where the next one is"
            ),
        };
        Ok((body.issues, next))
    }
}

/// Jira's own reasons for a refusal, from its `errorMessages` and `errors`, without the rest of
/// the body.
fn jira_messages(error: &WireError) -> String {
    let mut fields: Vec<String> = error
        .errors
        .iter()
        .map(|(field, message)| format!("{field}: {message}"))
        .collect();
    fields.sort();
    let all: Vec<String> = error.error_messages.iter().cloned().chain(fields).collect();
    if all.is_empty() {
        "no message".to_string()
    } else {
        all.join("; ")
    }
}
