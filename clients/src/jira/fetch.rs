//! Every issue in a project that is not done, read through Atlassian's gateway.

use std::collections::HashSet;

use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use domain::{AtlassianEmail, JiraProjectKey, JiraSite};
use tokio::time::Instant;

use super::cloud_id::cloud_id;
use super::join::{join, ProjectIssues};
use super::search::{Query, Search, SearchKind};
use super::wire::{WireIssue, WireKey};

/// Atlassian's gateway. An API token created with scopes works only through it: "You need to
/// call the Atlassian API to use API tokens with scopes for Jira"
/// (<https://support.atlassian.com/atlassian-account/docs/manage-api-tokens-for-your-atlassian-account/>).
const GATEWAY: &str = "https://api.atlassian.com";

/// Issues asked for per page of the details search. Jira's REST spec names no maximum for a
/// search with fields and may serve fewer, so the loop follows Jira's page tokens whatever it
/// serves.
const ISSUES_PER_PAGE: usize = 100;

/// Keys asked for per page of a keys-only search, the most Jira serves when only keys are asked
/// for, per its REST spec for `GET /rest/api/3/search/jql`.
const KEYS_PER_PAGE: usize = 5_000;

/// The longest one request may take.
const REQUEST_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

/// The longest one project's whole read may take.
///
/// It is shorter than the time a refresh gives a source, so a slow read fails here, naming the
/// search and page it reached, rather than as a source that did not answer.
pub const DEADLINE: std::time::Duration = std::time::Duration::from_secs(50);

/// The fields the details search asks for.
const DETAIL_FIELDS: &str =
    "summary,status,issuetype,priority,labels,parent,duedate,created,assignee";

/// Every issue in `project` that is not done, each with who it is assigned to and its place in
/// the team's order, with the faults the read recovered from.
///
/// Reads the site's cloud ID without credentials, then sends three searches at once through
/// Atlassian's gateway: the details of every issue in key order, the keys in the team's order,
/// and the keys assigned to the account the token belongs to.
///
/// # Errors
/// Returns an error naming the project when a request fails, runs past [`DEADLINE`], or an
/// answer cannot be read; a search's error also names the search and the page.
pub async fn issues(
    site: &JiraSite,
    email: &AtlassianEmail,
    token: &str,
    project: &JiraProjectKey,
    now: DateTime<Utc>,
) -> Result<ProjectIssues> {
    let hosts = Hosts {
        tenant: format!("https://{}", site.host()),
        gateway: GATEWAY.to_string(),
    };
    let deadline = Instant::now() + DEADLINE;
    issues_at(&hosts, site, email, token, project, now, deadline).await
}

/// Where the cloud ID and the searches are asked for: the site and Atlassian's gateway in
/// production, a fake server in tests.
struct Hosts {
    tenant: String,
    gateway: String,
}

async fn issues_at(
    hosts: &Hosts,
    site: &JiraSite,
    email: &AtlassianEmail,
    token: &str,
    project: &JiraProjectKey,
    now: DateTime<Utc>,
    deadline: Instant,
) -> Result<ProjectIssues> {
    let client = reqwest::Client::builder()
        .timeout(REQUEST_TIMEOUT)
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .context("failed to build the Jira client")?;
    let cloud_id = cloud_id(&client, &hosts.tenant, deadline)
        .await
        .with_context(|| format!("failed to look up the cloud ID of {site} for {project}"))?;
    let search = Search {
        client,
        url: format!(
            "{}/ex/jira/{}/rest/api/3/search/jql",
            hosts.gateway,
            cloud_id.as_str()
        ),
        email: email.clone(),
        token: token.to_string(),
        project: project.clone(),
        deadline,
    };
    // Jira's page token encodes a position in the result set, not a snapshot
    // (<https://jira.atlassian.com/browse/JRACLOUD-95368>), so an issue that enters or leaves the
    // set during a read shifts the pages after it. Reading the details in key order means an
    // issue edited or reranked during the read keeps its position, so only an issue entering or
    // leaving the set can shift one. `join` keeps a repeated issue once, and counts the keys the
    // team's order holds that the details lack, the trace a skipped issue leaves.
    let not_done = format!("project = \"{project}\" AND statusCategory != Done");
    let details_jql = format!("{not_done} ORDER BY key ASC");
    let order_jql = format!("{not_done} ORDER BY priority DESC, Rank ASC");
    let mine_jql = format!("{not_done} AND assignee = currentUser()");
    let details_query = Query {
        kind: SearchKind::Details,
        jql: &details_jql,
        fields: DETAIL_FIELDS,
        per_page: ISSUES_PER_PAGE,
    };
    let order_query = Query {
        kind: SearchKind::TeamOrder,
        jql: &order_jql,
        fields: "key",
        per_page: KEYS_PER_PAGE,
    };
    let mine_query = Query {
        kind: SearchKind::Mine,
        jql: &mine_jql,
        fields: "key",
        per_page: KEYS_PER_PAGE,
    };
    let (details, team_order, mine) = tokio::try_join!(
        search.all::<WireIssue>(&details_query),
        search.all::<WireKey>(&order_query),
        search.all::<WireKey>(&mine_query),
    )?;
    let team_order: Vec<String> = team_order.into_iter().map(|issue| issue.key).collect();
    let mine: HashSet<String> = mine.into_iter().map(|issue| issue.key).collect();
    join(site, project, details, &team_order, &mine, now)
        .with_context(|| format!("failed to read {project}'s Jira issues"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rstest::rstest;
    use serde_json::{json, Value};
    use wiremock::matchers::{header_exists, method, path, query_param};
    use wiremock::{Mock, MockServer, Request, ResponseTemplate};

    const CLOUD_ID: &str = "00000000-0000-0000-0000-000000000000";
    const TOKEN: &str = "test-jira-token";
    const DETAILS_JQL: &str = "project = \"PROJ\" AND statusCategory != Done ORDER BY key ASC";
    const ORDER_JQL: &str =
        "project = \"PROJ\" AND statusCategory != Done ORDER BY priority DESC, Rank ASC";
    const MINE_JQL: &str =
        "project = \"PROJ\" AND statusCategory != Done AND assignee = currentUser()";

    fn site() -> JiraSite {
        JiraSite::parse("example.atlassian.net").unwrap()
    }

    fn project() -> JiraProjectKey {
        JiraProjectKey::parse("PROJ").unwrap()
    }

    fn now() -> DateTime<Utc> {
        DateTime::parse_from_rfc3339("2026-12-01T00:00:00Z")
            .unwrap()
            .with_timezone(&Utc)
    }

    fn search_path() -> String {
        format!("/ex/jira/{CLOUD_ID}/rest/api/3/search/jql")
    }

    fn wire_issue(key: &str) -> Value {
        json!({
            "key": key,
            "fields": {
                "summary": format!("Summary of {key}"),
                "status": { "name": "Ready", "statusCategory": { "key": "new" } },
                "issuetype": { "name": "Task" },
                "priority": { "name": "Medium" },
                "labels": [],
                "parent": null,
                "duedate": null,
                "created": "2026-11-28T00:00:00.000+0000",
                "assignee": null,
            }
        })
    }

    fn last_page() -> Value {
        json!({ "issues": [], "isLast": true })
    }

    async fn server_with_tenant() -> MockServer {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/_edge/tenant_info"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "cloudId": CLOUD_ID })))
            .mount(&server)
            .await;
        server
    }

    async fn answer_search(server: &MockServer, jql: &str, body: Value) {
        Mock::given(method("GET"))
            .and(path(search_path()))
            .and(query_param("jql", jql))
            .respond_with(ResponseTemplate::new(200).set_body_json(body))
            .mount(server)
            .await;
    }

    /// The team-order and my-issues searches answer with nothing.
    async fn answer_keys_searches(server: &MockServer) {
        answer_search(server, ORDER_JQL, last_page()).await;
        answer_search(server, MINE_JQL, last_page()).await;
    }

    async fn read_within(server: &MockServer, limit: std::time::Duration) -> Result<ProjectIssues> {
        let hosts = Hosts {
            tenant: server.uri(),
            gateway: server.uri(),
        };
        let email = AtlassianEmail::parse("me@example.com").unwrap();
        let deadline = Instant::now() + limit;
        issues_at(&hosts, &site(), &email, TOKEN, &project(), now(), deadline).await
    }

    async fn read(server: &MockServer) -> Result<ProjectIssues> {
        read_within(server, DEADLINE).await
    }

    async fn failure(server: &MockServer) -> String {
        format!("{:#}", read(server).await.unwrap_err())
    }

    fn keys(read: &ProjectIssues) -> Vec<String> {
        read.issues
            .iter()
            .map(|issue| issue.key.to_string())
            .collect()
    }

    async fn details_requests(server: &MockServer) -> usize {
        server
            .received_requests()
            .await
            .unwrap()
            .iter()
            .filter(|r| {
                r.url
                    .query_pairs()
                    .any(|(name, value)| name == "jql" && value == DETAILS_JQL)
            })
            .count()
    }

    /// Answers the details search with page `n` holding `PROJ-n`, page `n` being the one whose
    /// token is `p<n>` (the first page has none), and says page `last` is the last.
    async fn answer_pages(server: &MockServer, last: Option<usize>) {
        Mock::given(method("GET"))
            .and(path(search_path()))
            .and(query_param("jql", DETAILS_JQL))
            .respond_with(move |request: &Request| {
                let page: usize = match request
                    .url
                    .query_pairs()
                    .find(|(name, _)| name == "nextPageToken")
                {
                    Some((_, token)) => token.trim_start_matches('p').parse().unwrap(),
                    None => 1,
                };
                let issues = vec![wire_issue(&format!("PROJ-{page}"))];
                let body = if Some(page) == last {
                    json!({ "issues": issues, "isLast": true })
                } else {
                    json!({ "issues": issues, "nextPageToken": format!("p{}", page + 1), "isLast": false })
                };
                ResponseTemplate::new(200).set_body_json(body)
            })
            .mount(server)
            .await;
    }

    #[tokio::test]
    async fn every_page_of_issues_is_read_until_jira_says_a_page_is_the_last() {
        let server = server_with_tenant().await;
        answer_pages(&server, Some(3)).await;
        answer_keys_searches(&server).await;

        let read = read(&server).await.unwrap();

        assert_eq!(keys(&read), ["PROJ-1", "PROJ-2", "PROJ-3"]);
    }

    #[tokio::test]
    async fn a_project_whose_last_page_is_the_fiftieth_is_read_whole() {
        let server = server_with_tenant().await;
        answer_pages(&server, Some(50)).await;
        answer_keys_searches(&server).await;

        let read = read(&server).await.unwrap();

        assert_eq!(read.issues.len(), 50);
    }

    #[tokio::test]
    async fn a_search_stops_after_fifty_pages_and_fails_naming_the_project_and_search() {
        let server = server_with_tenant().await;
        answer_pages(&server, None).await;
        answer_keys_searches(&server).await;

        let message = failure(&server).await;

        assert_eq!(details_requests(&server).await, 50);
        assert!(
            message.contains("PROJ's details search has more than 50 pages"),
            "{message}"
        );
    }

    #[tokio::test]
    async fn a_page_that_is_not_last_but_has_no_next_page_fails_rather_than_dropping_issues() {
        let server = server_with_tenant().await;
        answer_search(
            &server,
            DETAILS_JQL,
            json!({ "issues": [wire_issue("PROJ-1")], "isLast": false }),
        )
        .await;
        answer_keys_searches(&server).await;

        let message = failure(&server).await;

        assert!(message.contains("no next page"), "{message}");
    }

    #[rstest]
    #[case::empty_object(json!({}))]
    #[case::issues_only(json!({ "issues": [] }))]
    #[tokio::test]
    async fn a_page_that_says_neither_last_nor_next_fails_rather_than_reading_as_empty(
        #[case] body: Value,
    ) {
        let server = server_with_tenant().await;
        answer_search(&server, DETAILS_JQL, body).await;
        answer_keys_searches(&server).await;

        let message = failure(&server).await;

        assert!(
            message.contains("page 1 of PROJ's details search says neither"),
            "{message}"
        );
    }

    #[rstest]
    #[case::unauthorized(401)]
    #[case::bad_request(400)]
    #[tokio::test]
    async fn a_refusal_names_its_status_and_jiras_messages_but_not_the_token_or_body(
        #[case] status: u16,
    ) {
        let server = server_with_tenant().await;
        Mock::given(method("GET"))
            .and(path(search_path()))
            .respond_with(ResponseTemplate::new(status).set_body_json(json!({
                "errorMessages": ["The value 'PROJ' does not exist for the field 'project'."],
                "errors": {},
                "warningMessages": ["body-only text"]
            })))
            .mount(&server)
            .await;

        let message = failure(&server).await;

        assert!(message.contains(&status.to_string()), "{message}");
        assert!(
            message.contains("does not exist for the field"),
            "{message}"
        );
        assert!(message.contains("PROJ"), "{message}");
        assert!(!message.contains(TOKEN), "{message}");
        assert!(!message.contains("body-only text"), "{message}");
    }

    #[rstest]
    #[case::details(DETAILS_JQL, "details search")]
    #[case::team_order(ORDER_JQL, "team-order search")]
    #[case::mine(MINE_JQL, "my-issues search")]
    #[tokio::test]
    async fn a_refusal_names_the_search_it_came_from(#[case] refused: &str, #[case] named: &str) {
        let server = server_with_tenant().await;
        Mock::given(method("GET"))
            .and(path(search_path()))
            .and(query_param("jql", refused))
            .respond_with(ResponseTemplate::new(429))
            .with_priority(1)
            .mount(&server)
            .await;
        answer_search(&server, DETAILS_JQL, last_page()).await;
        answer_keys_searches(&server).await;

        let message = failure(&server).await;

        assert!(
            message.contains(&format!("page 1 of PROJ's {named} (429")),
            "{message}"
        );
    }

    #[tokio::test]
    async fn a_refusal_reads_jiras_field_errors() {
        let server = server_with_tenant().await;
        Mock::given(method("GET"))
            .and(path(search_path()))
            .respond_with(ResponseTemplate::new(400).set_body_json(json!({
                "errorMessages": [],
                "errors": { "jql": "The query is malformed." }
            })))
            .mount(&server)
            .await;

        let message = failure(&server).await;

        assert!(
            message.contains("jql: The query is malformed."),
            "{message}"
        );
    }

    #[tokio::test]
    async fn a_refusal_whose_body_is_not_json_says_jira_gave_no_message() {
        let server = server_with_tenant().await;
        Mock::given(method("GET"))
            .and(path(search_path()))
            .respond_with(ResponseTemplate::new(502).set_body_string("<html>Bad gateway</html>"))
            .mount(&server)
            .await;

        let message = failure(&server).await;

        assert!(
            message.contains("(502 Bad Gateway): no message"),
            "{message}"
        );
        assert!(!message.contains("<html>"), "{message}");
    }

    #[tokio::test]
    async fn a_site_that_refuses_the_cloud_id_lookup_fails_naming_the_project() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/_edge/tenant_info"))
            .respond_with(ResponseTemplate::new(404))
            .mount(&server)
            .await;

        let message = failure(&server).await;

        assert!(message.contains("cloud ID"), "{message}");
        assert!(message.contains("PROJ"), "{message}");
        assert!(message.contains("404"), "{message}");
    }

    #[tokio::test]
    async fn a_read_that_runs_past_its_deadline_fails_naming_the_search_and_page() {
        let server = server_with_tenant().await;
        Mock::given(method("GET"))
            .and(path(search_path()))
            .and(query_param("jql", DETAILS_JQL))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(last_page())
                    .set_delay(std::time::Duration::from_secs(3)),
            )
            .mount(&server)
            .await;
        answer_keys_searches(&server).await;

        let error = read_within(&server, std::time::Duration::from_millis(300))
            .await
            .unwrap_err();

        let message = format!("{error:#}");
        assert!(
            message.contains("PROJ's details search ran out of time on page 1"),
            "{message}"
        );
    }

    #[tokio::test]
    async fn the_cloud_id_is_asked_for_without_credentials_and_searches_with_them() {
        let server = server_with_tenant().await;
        answer_search(&server, DETAILS_JQL, last_page()).await;
        answer_keys_searches(&server).await;

        let _ = read(&server).await.unwrap();

        let requests: Vec<Request> = server.received_requests().await.unwrap();
        let tenant: Vec<&Request> = requests
            .iter()
            .filter(|r| r.url.path() == "/_edge/tenant_info")
            .collect();
        assert_eq!(tenant.len(), 1);
        assert!(!tenant[0].headers.contains_key("authorization"));
        let searches: Vec<&Request> = requests
            .iter()
            .filter(|r| r.url.path() == search_path())
            .collect();
        assert_eq!(searches.len(), 3);
        assert!(searches
            .iter()
            .all(|r| r.headers.contains_key("authorization")));
    }

    #[tokio::test]
    async fn a_redirect_from_the_gateway_is_not_followed() {
        let elsewhere = MockServer::start().await;
        Mock::given(method("GET"))
            .and(header_exists("authorization"))
            .respond_with(ResponseTemplate::new(200).set_body_json(last_page()))
            .mount(&elsewhere)
            .await;
        let server = server_with_tenant().await;
        Mock::given(method("GET"))
            .and(path(search_path()))
            .respond_with(
                ResponseTemplate::new(302)
                    .insert_header("Location", format!("{}/steal", elsewhere.uri())),
            )
            .mount(&server)
            .await;

        let result = read(&server).await;

        assert!(result.is_err());
        assert_eq!(elsewhere.received_requests().await.unwrap().len(), 0);
    }

    #[rstest]
    #[case::not_a_uuid("example")]
    #[case::path("00000000-0000-0000-0000-000000000000/../other")]
    #[case::empty("")]
    #[tokio::test]
    async fn a_cloud_id_that_is_not_a_uuid_fails_before_any_search(#[case] cloud_id: &str) {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/_edge/tenant_info"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "cloudId": cloud_id })))
            .mount(&server)
            .await;

        let message = failure(&server).await;

        assert!(message.contains("cloud ID"), "{message}");
        let searched = server
            .received_requests()
            .await
            .unwrap()
            .iter()
            .any(|r| r.url.path().contains("search"));
        assert!(!searched);
    }
}
