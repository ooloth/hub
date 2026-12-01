//! GitHub's search for pull requests, in two steps, so that no request grows with the number of
//! pull requests it matches: the IDs of every match, a page at a time, then the fields of those
//! IDs, a small group per request with a few requests open at once.
//!
//! One request for every match and all of their fields made GitHub give up past its time limit:
//! 57 pull requests took 10.9 s and failed with 502, where 10 took 2.4 to 3.2 s (measured
//! 2026-11-30, issue #437).

use std::collections::HashSet;

use anyhow::{Context, Result};
use futures::{StreamExt, TryStreamExt};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use super::activity::ACTIVITY_FIELDS;
use super::fetch::PrNode;

/// IDs per page of the search. 100 is the most GitHub's search returns per page.
const ID_PAGE_SIZE: u32 = 100;
/// Pages read before the search counts as unreadable. GitHub's search returns at most 1,000
/// results, which is 10 pages of 100.
const MAX_ID_PAGES: usize = 10;
/// Pull requests whose fields one request reads. 10 took at most 3.2 s against real pull requests
/// with every field, inside GitHub's limit of about 10 s.
const FIELDS_GROUP: usize = 10;
/// Requests to GitHub one search, or one search's patch reads, holds open at once. Hub's four pull
/// request searches run together, so GitHub can see up to 24. Six at once answered without refusal
/// against the real data (measured 2026-11-30, issue #437).
pub(super) const MAX_IN_FLIGHT: usize = 6;

const _: () = assert!(
    FIELDS_GROUP >= 1,
    "a read of fields asks for at least one pull request"
);
const _: () = assert!(FIELDS_GROUP <= 100, "nodes(ids:) accepts at most 100 IDs");
const _: () = assert!(
    MAX_IN_FLIGHT >= 1,
    "a search sends at least one request at a time"
);

/// A pull request's GraphQL node ID, as GitHub's search returns it.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub(super) struct PrNodeId(String);

/// One page of a search for the IDs of matching pull requests.
#[derive(Debug, Clone)]
pub(super) struct IdPage {
    pub(super) ids: Vec<PrNodeId>,
    /// How many pull requests GitHub said the search matched when it answered this page.
    pub(super) total: u32,
    /// Whether GitHub said another page was waiting.
    pub(super) more: bool,
}

/// The ID of every pull request a search matched, each once: proof that the search was read whole.
#[derive(Debug)]
pub(super) struct MatchedPrs(Vec<PrNodeId>);

impl MatchedPrs {
    pub(super) fn ids(&self) -> &[PrNodeId] {
        &self.0
    }
}

/// Every match the pages hold, or why they do not hold every match.
///
/// A pull request that opens or closes while the pages are read can shift them, so one is read
/// twice or skipped. The IDs then no longer add up to GitHub's total, and the search fails rather
/// than showing part of what it matched; the next refresh reads it again.
pub(super) fn every_match(pages: Vec<IdPage>) -> Result<MatchedPrs> {
    let page_count = pages.len();
    let (total, more) = match pages.last() {
        Some(last) => (last.total, last.more),
        None => anyhow::bail!("GitHub's pull request search returned no page"),
    };
    let mut seen = HashSet::new();
    let ids: Vec<PrNodeId> = pages
        .into_iter()
        .flat_map(|page| page.ids)
        .filter(|id| seen.insert(id.clone()))
        .collect();
    if more || ids.len() != total as usize {
        let waiting = if more { ", and more were waiting" } else { "" };
        anyhow::bail!(
            "GitHub's pull request search matched {total} pull requests, but {read} were read in \
             {page_count} pages{waiting}",
            read = ids.len()
        );
    }
    Ok(MatchedPrs(ids))
}

/// The pull requests GitHub's search for `query` finds, each with every field a pull request is
/// read from, in the order the search found them. `base` is GitHub's API root.
pub(super) async fn matching_prs(base: &str, token: &str, query: &str) -> Result<Vec<PrNode>> {
    let client = reqwest::Client::new();
    let pages = read_id_pages(&client, base, token, query).await?;
    let matched = every_match(pages)?;
    read_pull_requests(&client, base, token, &matched).await
}

async fn read_id_pages(
    client: &reqwest::Client,
    base: &str,
    token: &str,
    query: &str,
) -> Result<Vec<IdPage>> {
    let mut pages = Vec::new();
    let mut after: Option<String> = None;
    for _ in 0..MAX_ID_PAGES {
        let search = post::<IdData>(
            client,
            base,
            token,
            serde_json::json!({
                "query": ID_QUERY,
                "variables": { "q": query, "first": ID_PAGE_SIZE, "after": after },
            }),
        )
        .await
        .context("failed to read the pull request search")?
        .search;
        let next = match (search.page_info.has_next_page, search.page_info.end_cursor) {
            (true, Some(cursor)) => Some(cursor),
            _ => None,
        };
        pages.push(IdPage {
            ids: search.nodes.into_iter().map(|node| node.id).collect(),
            total: search.issue_count,
            more: search.page_info.has_next_page,
        });
        match next {
            Some(cursor) => after = Some(cursor),
            None => break,
        }
    }
    Ok(pages)
}

async fn read_pull_requests(
    client: &reqwest::Client,
    base: &str,
    token: &str,
    matched: &MatchedPrs,
) -> Result<Vec<PrNode>> {
    let total = matched.ids().len();
    let query = fields_query();
    // Each group owns its IDs: a future that borrowed a slice of `matched` would not be `Send`
    // across every lifetime the stream's closure is called with.
    let owned: Vec<(usize, Vec<PrNodeId>)> = matched
        .ids()
        .chunks(FIELDS_GROUP)
        .map(<[PrNodeId]>::to_vec)
        .enumerate()
        .collect();
    let groups: Vec<Vec<PrNode>> = futures::stream::iter(owned)
        .map(|(index, ids)| {
            let first = index * FIELDS_GROUP + 1;
            let last = index * FIELDS_GROUP + ids.len();
            let query = query.clone();
            async move {
                read_group(client, base, token, &query, &ids)
                    .await
                    .with_context(|| {
                        format!("failed to read pull requests {first}–{last} of {total}")
                    })
            }
        })
        .buffered(MAX_IN_FLIGHT)
        .try_collect()
        .await?;
    let nodes: Vec<PrNode> = groups.into_iter().flatten().collect();
    assert_eq!(
        nodes.len(),
        total,
        "every matched pull request is read once"
    );
    Ok(nodes)
}

/// The fields of the pull requests `ids` names, in the same order.
async fn read_group(
    client: &reqwest::Client,
    base: &str,
    token: &str,
    query: &str,
    ids: &[PrNodeId],
) -> Result<Vec<PrNode>> {
    let response: GraphQlResponse<NodesData> = send(
        client,
        base,
        token,
        serde_json::json!({ "query": query, "variables": { "ids": ids } }),
    )
    .await?;
    let messages = response.messages();
    let nodes = response.into_data()?.nodes;
    if nodes.len() != ids.len() {
        anyhow::bail!(
            "GitHub answered {} of {} pull requests: {messages}",
            nodes.len(),
            ids.len()
        );
    }
    nodes
        .into_iter()
        .zip(ids)
        .map(|(node, id)| {
            node.ok_or_else(|| {
                anyhow::anyhow!("GitHub could not read pull request {}: {messages}", id.0)
            })
        })
        .collect()
}

/// The data GitHub answered `body` with.
async fn post<T: DeserializeOwned>(
    client: &reqwest::Client,
    base: &str,
    token: &str,
    body: serde_json::Value,
) -> Result<T> {
    send::<T>(client, base, token, body).await?.into_data()
}

async fn send<T: DeserializeOwned>(
    client: &reqwest::Client,
    base: &str,
    token: &str,
    body: serde_json::Value,
) -> Result<GraphQlResponse<T>> {
    client
        .post(format!("{base}/graphql"))
        .bearer_auth(token)
        .header("User-Agent", "hub-cli")
        .json(&body)
        .send()
        .await
        .context("failed to reach GitHub GraphQL API")?
        .error_for_status()
        .context("GitHub GraphQL API returned an error")?
        .json()
        .await
        .context("failed to parse GitHub GraphQL response")
}

// ── GraphQL queries ───────────────────────────────────────────────────────────

const ID_QUERY: &str = "query($q: String!, $first: Int!, $after: String) {
    search(query: $q, type: ISSUE, first: $first, after: $after) {
        issueCount
        pageInfo { hasNextPage endCursor }
        nodes { ... on PullRequest { id } }
    }
}";

/// The query for the fields of the pull requests its `$ids` names: every field a pull request is
/// read from.
fn fields_query() -> String {
    format!(
        "query($ids: [ID!]!) {{ nodes(ids: $ids) {{ ... on PullRequest {{
            number title url body
            author {{ login }}
            createdAt isDraft reviewDecision mergeStateStatus
            headRefName baseRefName
            repository {{ nameWithOwner }}
            assignees(first: 10) {{ nodes {{ login }} }}
            commits(last: 1) {{ nodes {{ commit {{ statusCheckRollup {{ state }} }} }} }}
            files(first: 100) {{ totalCount nodes {{ path additions deletions }} }}
            comments(first: 50) {{ nodes {{ author {{ login }} createdAt body }} }}
            {ACTIVITY_FIELDS}
        }} }} }}"
    )
}

// ── GraphQL response types ────────────────────────────────────────────────────

#[derive(Deserialize)]
struct GraphQlResponse<T> {
    /// `None` when GitHub refused the query, such as one over its node limit.
    data: Option<T>,
    #[serde(default)]
    errors: Vec<GraphQlError>,
}

#[derive(Deserialize)]
struct GraphQlError {
    message: String,
}

impl<T> GraphQlResponse<T> {
    fn messages(&self) -> String {
        self.errors
            .iter()
            .map(|error| error.message.as_str())
            .collect::<Vec<_>>()
            .join("; ")
    }

    /// The data, or why GitHub refused the query.
    ///
    /// GitHub can answer with data and errors together, when it could not resolve a field for one
    /// pull request. The data is still the answer then, so only a response without data fails.
    fn into_data(self) -> Result<T> {
        let messages = self.messages();
        match self.data {
            Some(data) => Ok(data),
            None => anyhow::bail!("GitHub refused the pull request query: {messages}"),
        }
    }
}

#[derive(Deserialize)]
struct IdData {
    search: IdSearch,
}

#[derive(Deserialize)]
struct IdSearch {
    #[serde(rename = "issueCount")]
    issue_count: u32,
    #[serde(rename = "pageInfo")]
    page_info: PageInfo,
    nodes: Vec<IdNode>,
}

#[derive(Deserialize)]
struct PageInfo {
    #[serde(rename = "hasNextPage")]
    has_next_page: bool,
    #[serde(rename = "endCursor")]
    end_cursor: Option<String>,
}

#[derive(Deserialize)]
struct IdNode {
    id: PrNodeId,
}

#[derive(Deserialize)]
struct NodesData {
    /// `None` for an ID GitHub could not resolve.
    nodes: Vec<Option<PrNode>>,
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn id(n: u8) -> PrNodeId {
        PrNodeId(format!("PR_{n}"))
    }

    fn page() -> impl Strategy<Value = IdPage> {
        (
            prop::collection::vec(0u8..20, 0..8),
            0u32..25,
            any::<bool>(),
        )
            .prop_map(|(ids, total, more)| IdPage {
                ids: ids.into_iter().map(id).collect(),
                total,
                more,
            })
    }

    proptest! {
        /// The pages hold every match exactly when the IDs they hold, counted once each, are as
        /// many as GitHub's last answer said it matched and no page is still waiting.
        #[test]
        fn the_pages_hold_every_match_only_when_their_ids_add_up_to_githubs_total(
            pages in prop::collection::vec(page(), 1..5)
        ) {
            let unique: HashSet<PrNodeId> = pages.iter().flat_map(|page| page.ids.clone()).collect();
            let last = pages.last().unwrap();
            let complete = !last.more && unique.len() == last.total as usize;

            let matched = every_match(pages.clone());

            prop_assert_eq!(matched.is_ok(), complete, "{:?}", matched);
            if let Ok(matched) = matched {
                let read: Vec<PrNodeId> = matched.ids().to_vec();
                let read_once: HashSet<PrNodeId> = read.iter().cloned().collect();
                prop_assert_eq!(read.len(), read_once.len(), "an ID is read twice: {:?}", read);
                prop_assert_eq!(read_once, unique);
            }
        }
    }
}
