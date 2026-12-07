//! GitHub's search for pull requests, in two steps, so that no request grows with the number of
//! pull requests it matches: the IDs of every match, a page at a time, then the fields of those
//! IDs, a small group per request with a few requests open at once. One request for every match
//! and all of its fields runs past GitHub's time limit at about 50 matches, as
//! `docs/constraints.md` records.

use std::collections::HashSet;

use anyhow::{Context, Result};
use futures::{StreamExt, TryStreamExt};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

/// IDs per page of the search. GitHub's `first` and `last` accept at most 100
/// (<https://docs.github.com/en/graphql/overview/rate-limits-and-query-limits-for-the-graphql-api>).
const ID_PAGE_SIZE: u32 = 100;
/// Pages read before the search counts as unreadable. GitHub's search makes at most 1,000 results
/// available, which is 10 pages of 100 (`issueCount` in
/// <https://docs.github.com/en/graphql/reference/search>).
const MAX_ID_PAGES: usize = 10;
/// Pull requests whose fields one request reads. 10 took at most 3.2 s against real pull requests
/// with every field (read 2026-11-30, issue #437), inside GitHub's limit of 10 s
/// (<https://docs.github.com/en/graphql/overview/rate-limits-and-query-limits-for-the-graphql-api>).
const FIELDS_GROUP: usize = 10;
/// Requests to GitHub one source's pull request searches, or their patch reads, hold open at
/// once, however many searches the source runs. Each source has its own six, and the sources run
/// alongside each other. Six at once answered without refusal against the real data (read 2026-11-30,
/// issue #437).
pub(super) const MAX_IN_FLIGHT: usize = 6;

const _: () = assert!(
    FIELDS_GROUP >= 1,
    "a read of fields asks for at least one pull request"
);
// GitHub refuses more with `ARGUMENT_LIMIT`, as `docs/constraints.md` records.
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

/// The ID of every pull request a search matched, each once, as many as GitHub said it matched.
#[derive(Debug)]
pub(super) struct MatchedPrs(Vec<PrNodeId>);

impl MatchedPrs {
    pub(super) fn ids(&self) -> &[PrNodeId] {
        &self.0
    }
}

/// Every match the pages hold, or why they do not hold every match.
///
/// GitHub's cursor counts from the start of the results, so a pull request that opens or closes
/// while the pages are read shifts the later pages, and one match is read twice or skipped. Its
/// total changes with it, so the search fails when any page reports a different total from the
/// first, or when the IDs do not add up to it, and the next refresh reads it again. One pull
/// request that opens and another that closes between two pages leave the total as it was, and a
/// match can then be skipped without the search noticing.
pub(super) fn every_match(pages: Vec<IdPage>) -> Result<MatchedPrs> {
    let page_count = pages.len();
    let (total, more) = match (pages.first(), pages.last()) {
        (Some(first), Some(last)) => (first.total, last.more),
        _ => anyhow::bail!("GitHub's pull request search returned no page"),
    };
    if let Some(changed) = pages.iter().find(|page| page.total != total) {
        anyhow::bail!(
            "GitHub's pull request search matched {total} pull requests, then {} while its \
             {page_count} pages were read",
            changed.total
        );
    }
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

/// Every pull request GitHub's searches for `searches` find, each as `fields_query` reads it, in
/// the order the searches found them. The searches cover different repositories, so no pull
/// request is found twice. `fields_query` takes the pull requests' IDs as `$ids` and reads them
/// through `nodes(ids:)`. `base` is GitHub's API root.
///
/// The searches' ID pages, then the reads of every search's fields together, each hold at most
/// [`MAX_IN_FLIGHT`] requests open, so more searches do not open more requests at once.
pub(super) async fn matching_prs<T: DeserializeOwned + Send>(
    client: &reqwest::Client,
    base: &str,
    token: &str,
    searches: &[String],
    fields_query: &str,
) -> Result<Vec<T>> {
    // Each search owns its query, as in `read_pull_requests`: a future that borrowed one would not
    // be `Send` across every lifetime the stream's closure is called with.
    let found: Vec<MatchedPrs> = futures::stream::iter(searches.to_vec())
        .map(|search| async move {
            read_id_pages(client, base, token, &search)
                .await
                .and_then(every_match)
                .with_context(|| format!("searching {search}"))
        })
        .buffered(MAX_IN_FLIGHT)
        .try_collect()
        .await?;
    let ids: Vec<PrNodeId> = found.into_iter().flat_map(|matched| matched.0).collect();
    let distinct: HashSet<&PrNodeId> = ids.iter().collect();
    assert_eq!(
        distinct.len(),
        ids.len(),
        "searches over different repositories find different pull requests"
    );
    read_pull_requests(client, base, token, fields_query, &MatchedPrs(ids)).await
}

async fn read_id_pages(
    client: &reqwest::Client,
    base: &str,
    token: &str,
    search: &str,
) -> Result<Vec<IdPage>> {
    let mut pages = Vec::new();
    let mut after: Option<String> = None;
    for _ in 0..MAX_ID_PAGES {
        let found = send::<IdData>(
            client,
            base,
            token,
            serde_json::json!({
                "query": ID_QUERY,
                "variables": { "q": search, "first": ID_PAGE_SIZE, "after": after },
            }),
        )
        .await
        .and_then(GraphQlResponse::into_data)
        .context("failed to read the pull request search")?
        .search;
        let next = match (found.page_info.has_next_page, found.page_info.end_cursor) {
            (true, Some(cursor)) => Some(cursor),
            _ => None,
        };
        pages.push(IdPage {
            ids: found.nodes.into_iter().map(|node| node.id).collect(),
            total: found.issue_count,
            more: found.page_info.has_next_page,
        });
        match next {
            Some(cursor) => after = Some(cursor),
            None => break,
        }
    }
    Ok(pages)
}

async fn read_pull_requests<T: DeserializeOwned + Send>(
    client: &reqwest::Client,
    base: &str,
    token: &str,
    fields_query: &str,
    matched: &MatchedPrs,
) -> Result<Vec<T>> {
    let total = matched.ids().len();
    // Each group owns its IDs: a future that borrowed a slice of `matched` would not be `Send`
    // across every lifetime the stream's closure is called with.
    let owned: Vec<(usize, Vec<PrNodeId>)> = matched
        .ids()
        .chunks(FIELDS_GROUP)
        .map(<[PrNodeId]>::to_vec)
        .enumerate()
        .collect();
    let groups: Vec<Vec<T>> = futures::stream::iter(owned)
        .map(|(index, ids)| {
            let first = index * FIELDS_GROUP + 1;
            let last = index * FIELDS_GROUP + ids.len();
            async move {
                read_group(client, base, token, fields_query, &ids)
                    .await
                    .with_context(|| {
                        format!("failed to read pull requests {first}–{last} of {total}")
                    })
            }
        })
        .buffered(MAX_IN_FLIGHT)
        .try_collect()
        .await?;
    let nodes: Vec<T> = groups.into_iter().flatten().collect();
    assert_eq!(
        nodes.len(),
        total,
        "every matched pull request is read once"
    );
    Ok(nodes)
}

/// The fields of the pull requests `ids` names, in the same order.
async fn read_group<T: DeserializeOwned>(
    client: &reqwest::Client,
    base: &str,
    token: &str,
    fields_query: &str,
    ids: &[PrNodeId],
) -> Result<Vec<T>> {
    let response: GraphQlResponse<NodesData<T>> = send(
        client,
        base,
        token,
        serde_json::json!({ "query": fields_query, "variables": { "ids": ids } }),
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

// ── GraphQL query ─────────────────────────────────────────────────────────────

const ID_QUERY: &str = "query($q: String!, $first: Int!, $after: String) {
    search(query: $q, type: ISSUE, first: $first, after: $after) {
        issueCount
        pageInfo { hasNextPage endCursor }
        nodes { ... on PullRequest { id } }
    }
}";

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
#[serde(bound(deserialize = "T: DeserializeOwned"))]
struct NodesData<T> {
    /// `None` for an ID GitHub could not resolve.
    nodes: Vec<Option<T>>,
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn id(n: u8) -> PrNodeId {
        PrNodeId(format!("PR_{n}"))
    }

    /// Pages of IDs and whether another is waiting, with one total GitHub reported for all of
    /// them: as often as not the number of distinct IDs, so the pages often add up. A page now and
    /// then reports a different total, as when a pull request opens or closes between two pages.
    fn pages() -> impl Strategy<Value = Vec<IdPage>> {
        prop::collection::vec((prop::collection::vec(0u8..20, 0..8), any::<bool>()), 1..5)
            .prop_flat_map(|raw| {
                let distinct = raw
                    .iter()
                    .flat_map(|(ids, _)| ids)
                    .collect::<HashSet<_>>()
                    .len();
                let distinct = u32::try_from(distinct).unwrap();
                let count = raw.len();
                (
                    Just(raw),
                    prop_oneof![Just(distinct), 0u32..25],
                    prop::collection::vec(prop::option::weighted(0.2, 0u32..25), count),
                )
            })
            .prop_map(|(raw, total, changed)| {
                raw.into_iter()
                    .zip(changed)
                    .map(|((ids, more), changed)| IdPage {
                        ids: ids.into_iter().map(id).collect(),
                        total: changed.unwrap_or(total),
                        more,
                    })
                    .collect()
            })
    }

    proptest! {
        /// The pages hold every match exactly when every page reported the same total, the IDs
        /// they hold, counted once each, are that many, and no page is still waiting.
        #[test]
        fn the_pages_hold_every_match_only_when_their_ids_add_up_to_one_total_from_github(
            pages in pages()
        ) {
            let unique: HashSet<PrNodeId> = pages.iter().flat_map(|page| page.ids.clone()).collect();
            let first = pages.first().unwrap();
            let last = pages.last().unwrap();
            let one_total = pages.iter().all(|page| page.total == first.total);
            let complete = one_total && !last.more && unique.len() == first.total as usize;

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
