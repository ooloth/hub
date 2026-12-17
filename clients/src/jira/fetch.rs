use std::collections::{HashMap, HashSet};

use anyhow::{bail, Context, Result};
use chrono::{DateTime, NaiveDate, Utc};
use domain::{
    AtlassianEmail, JiraAssignee, JiraIssue, JiraIssueKey, JiraParent, JiraProjectKey, JiraSite,
    JiraStatus, JiraStatusCategory, JiraTeamOrder,
};
use serde::Deserialize;

/// Atlassian's gateway, the only host a scoped API token works through.
const GATEWAY: &str = "https://api.atlassian.com";

/// Issues asked for per page of the details search, the most Jira serves with fields.
const ISSUES_PER_PAGE: usize = 100;

/// Keys asked for per page of a keys-only search, the most Jira serves when only keys are asked
/// for, per its REST spec for `GET /rest/api/3/search/jql`.
const KEYS_PER_PAGE: usize = 5_000;

/// The most pages any one search reads, so the loop has a bound a reader can see. A project with
/// more issues than this many pages hold fails its source and says so, though one that large is
/// likelier to run out the source's time limit first.
const PAGE_LIMIT: usize = 50;

/// The longest one request may take. Slow pages can still add up past the refresh's limit for
/// the whole source, which then fails it as a timeout.
const REQUEST_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

/// The fields the details search asks for: what a row shows and `/` matches, plus the status
/// category and due date, which the cache keeps for ranking.
const DETAIL_FIELDS: &str =
    "summary,status,issuetype,priority,labels,parent,duedate,created,assignee";

// ── Wire types ────────────────────────────────────────────────────────────────

#[derive(Deserialize)]
struct WirePage<Item> {
    #[serde(default = "Vec::new")]
    issues: Vec<Item>,
    #[serde(rename = "nextPageToken")]
    next_page_token: Option<String>,
    #[serde(rename = "isLast")]
    is_last: Option<bool>,
}

#[derive(Deserialize)]
struct WireKey {
    key: String,
}

#[derive(Deserialize)]
struct WireIssue {
    key: String,
    fields: WireFields,
}

#[derive(Deserialize)]
struct WireFields {
    summary: String,
    status: WireStatus,
    issuetype: WireNamed,
    priority: Option<WireNamed>,
    #[serde(default)]
    labels: Vec<String>,
    parent: Option<WireParent>,
    duedate: Option<String>,
    created: String,
    assignee: Option<WireUser>,
}

#[derive(Deserialize)]
struct WireStatus {
    name: String,
    #[serde(rename = "statusCategory")]
    status_category: WireCategory,
}

#[derive(Deserialize)]
struct WireCategory {
    key: String,
}

#[derive(Deserialize)]
struct WireNamed {
    name: String,
}

#[derive(Deserialize)]
struct WireParent {
    key: String,
    fields: WireParentFields,
}

#[derive(Deserialize)]
struct WireParentFields {
    summary: String,
}

#[derive(Deserialize)]
struct WireUser {
    #[serde(rename = "displayName")]
    display_name: String,
}

#[derive(Deserialize)]
struct WireError {
    #[serde(rename = "errorMessages", default)]
    error_messages: Vec<String>,
    #[serde(default)]
    errors: HashMap<String, String>,
}

#[derive(Deserialize)]
struct WireTenant {
    #[serde(rename = "cloudId")]
    cloud_id: String,
}

/// The ID Atlassian gives a Jira site, which names it in gateway URLs. Only the UUID form is
/// accepted, so an odd answer cannot change the path the token is sent to.
#[derive(Debug, Clone, PartialEq, Eq)]
struct CloudId(String);

impl CloudId {
    fn parse(raw: &str) -> Result<Self> {
        let groups: Vec<&str> = raw.split('-').collect();
        let lengths: Vec<usize> = groups.iter().map(|group| group.len()).collect();
        let uuid = lengths == [8, 4, 4, 4, 12]
            && groups
                .iter()
                .all(|group| group.bytes().all(|b| b.is_ascii_hexdigit()));
        if !uuid {
            bail!("the site answered with a cloud ID that is not a UUID: {raw:?}");
        }
        Ok(Self(raw.to_ascii_lowercase()))
    }
}

// ── Public fetch function ─────────────────────────────────────────────────────

/// Every unresolved issue in `project`, each with who it is assigned to and its place in the
/// project's order: priority first, then the board's rank.
///
/// Reads the site's cloud ID without credentials, then sends three searches at once through
/// Atlassian's gateway: the details of every unresolved issue in key order, the keys in the
/// team's order, and the keys assigned to the account the token belongs to. Each search pages
/// until Jira gives no next page, at most [`PAGE_LIMIT`] pages.
///
/// # Errors
/// Returns an error naming the project when the site or the gateway is unreachable, refuses a
/// request (with its status and Jira's own messages, never the token or the raw body), answers
/// with an issue hub cannot read, a done issue or a status category hub does not know, or has
/// more issues than one search reads.
pub async fn issues(
    site: &JiraSite,
    email: &AtlassianEmail,
    token: &str,
    project: &JiraProjectKey,
    now: DateTime<Utc>,
) -> Result<Vec<JiraIssue>> {
    let hosts = Hosts {
        tenant: format!("https://{}", site.host()),
        gateway: GATEWAY.to_string(),
    };
    issues_at(&hosts, site, email, token, project, now).await
}

// ── Internal helpers ──────────────────────────────────────────────────────────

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
) -> Result<Vec<JiraIssue>> {
    let client = reqwest::Client::builder()
        .timeout(REQUEST_TIMEOUT)
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .context("failed to build the Jira client")?;
    let cloud_id = cloud_id(&client, &hosts.tenant)
        .await
        .with_context(|| format!("failed to look up the cloud ID of {site} for {project}"))?;
    let search = Search {
        client,
        url: format!(
            "{}/ex/jira/{}/rest/api/3/search/jql",
            hosts.gateway, cloud_id.0
        ),
        email: email.clone(),
        token: token.to_string(),
        project: project.clone(),
    };
    // The details are read in key order because Jira's page token records the sort values of the
    // last issue read: an issue edited during the read keeps its key, so it is never skipped or
    // read twice. The team's order can shift during its own read, which costs an issue only its
    // place, never its row.
    let unresolved = format!("project = \"{project}\" AND statusCategory != Done");
    let details_jql = format!("{unresolved} ORDER BY key ASC");
    let order_jql = format!("{unresolved} ORDER BY priority DESC, Rank ASC");
    let mine_jql = format!("{unresolved} AND assignee = currentUser()");
    let (details, team_order, mine) = tokio::try_join!(
        search.all::<WireIssue>(&details_jql, DETAIL_FIELDS, ISSUES_PER_PAGE),
        search.all::<WireKey>(&order_jql, "key", KEYS_PER_PAGE),
        search.all::<WireKey>(&mine_jql, "key", KEYS_PER_PAGE),
    )?;
    let team_order: Vec<String> = team_order.into_iter().map(|issue| issue.key).collect();
    let mine: HashSet<String> = mine.into_iter().map(|issue| issue.key).collect();
    join(site, project, details, &team_order, &mine, now)
        .with_context(|| format!("failed to read {project}'s Jira issues"))
}

/// The site's cloud ID, asked for without credentials: `tenant_info` is public, and the token
/// goes only to the gateway.
async fn cloud_id(client: &reqwest::Client, tenant: &str) -> Result<CloudId> {
    let response = client
        .get(format!("{tenant}/_edge/tenant_info"))
        .send()
        .await
        .context("failed to reach the Jira site")?;
    let status = response.status();
    if !status.is_success() {
        bail!("the Jira site refused the cloud ID lookup ({status})");
    }
    let tenant: WireTenant = response
        .json()
        .await
        .context("the Jira site's tenant_info is not what hub reads")?;
    CloudId::parse(&tenant.cloud_id)
}

/// One project's searches, sent to the gateway with the account's credentials.
struct Search {
    client: reqwest::Client,
    url: String,
    email: AtlassianEmail,
    token: String,
    project: JiraProjectKey,
}

impl Search {
    /// Every issue `jql` matches, read page by page until Jira gives no next page, at most
    /// [`PAGE_LIMIT`] pages.
    async fn all<Item: serde::de::DeserializeOwned>(
        &self,
        jql: &str,
        fields: &str,
        per_page: usize,
    ) -> Result<Vec<Item>> {
        let project = &self.project;
        let max_results = per_page.to_string();
        let mut issues = Vec::new();
        let mut next: Option<String> = None;
        for page in 1..=PAGE_LIMIT {
            let mut query = vec![
                ("jql", jql),
                ("fields", fields),
                ("maxResults", max_results.as_str()),
            ];
            if let Some(token) = &next {
                query.push(("nextPageToken", token.as_str()));
            }
            let response = self
                .client
                .get(&self.url)
                .query(&query)
                .basic_auth(self.email.as_str(), Some(&self.token))
                .header("Accept", "application/json")
                .send()
                .await
                .with_context(|| format!("failed to reach Jira for {project}'s issues"))?;
            let status = response.status();
            if !status.is_success() {
                let reason = match response.json::<WireError>().await {
                    Ok(error) => jira_messages(&error),
                    Err(_) => "no message".to_string(),
                };
                bail!("Jira refused page {page} of {project}'s issues ({status}): {reason}");
            }
            let body: WirePage<Item> = response
                .json()
                .await
                .with_context(|| format!("failed to parse page {page} of {project}'s issues"))?;
            issues.extend(body.issues);
            match (body.next_page_token, body.is_last) {
                (Some(token), _) => next = Some(token),
                (None, Some(false)) => bail!(
                    "Jira said page {page} of {project}'s issues is not the last, but gave no next page"
                ),
                (None, Some(true) | None) => return Ok(issues),
            }
        }
        bail!(
            "{project} has more than {PAGE_LIMIT} pages of unresolved issues, more than hub reads in one refresh"
        )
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

/// The three searches' answers, joined into issues.
///
/// # Errors
/// Returns an error naming the issue and the value when an issue's key, project, status
/// category, due date or creation time cannot be read.
fn join(
    site: &JiraSite,
    project: &JiraProjectKey,
    details: Vec<WireIssue>,
    team_order: &[String],
    mine: &HashSet<String>,
    now: DateTime<Utc>,
) -> Result<Vec<JiraIssue>> {
    let mut positions: HashMap<&str, u32> = HashMap::new();
    for (position, key) in (0..).zip(team_order) {
        let _ = positions.entry(key.as_str()).or_insert(position);
    }
    details
        .into_iter()
        .map(|issue| {
            let place = match positions.get(issue.key.as_str()) {
                Some(position) => JiraTeamOrder::Ranked(*position),
                None => JiraTeamOrder::Unranked,
            };
            let is_mine = mine.contains(&issue.key);
            let key = issue.key.clone();
            to_domain(site, project, issue, place, is_mine, now)
                .with_context(|| format!("issue {key} is not what hub reads"))
        })
        .collect()
}

fn to_domain(
    site: &JiraSite,
    project: &JiraProjectKey,
    issue: WireIssue,
    team_order: JiraTeamOrder,
    is_mine: bool,
    now: DateTime<Utc>,
) -> Result<JiraIssue> {
    let key = JiraIssueKey::parse(&issue.key).map_err(anyhow::Error::msg)?;
    if key.project() != project {
        bail!("it belongs to {}, not {project}", key.project());
    }
    let fields = issue.fields;
    let category = JiraStatusCategory::from_jira_key(&fields.status.status_category.key)
        .map_err(anyhow::Error::msg)?;
    let created = DateTime::parse_from_str(&fields.created, "%Y-%m-%dT%H:%M:%S%.f%z")
        .with_context(|| format!("its created time {:?} is unreadable", fields.created))?
        .with_timezone(&Utc);
    let due = match &fields.duedate {
        Some(raw) => Some(
            NaiveDate::parse_from_str(raw, "%Y-%m-%d")
                .with_context(|| format!("its due date {raw:?} is unreadable"))?,
        ),
        None => None,
    };
    let parent = match fields.parent {
        Some(parent) => Some(JiraParent {
            key: JiraIssueKey::parse(&parent.key).map_err(anyhow::Error::msg)?,
            summary: parent.fields.summary,
        }),
        None => None,
    };
    let assignee = match (is_mine, fields.assignee) {
        (true, _) => JiraAssignee::Me,
        (false, Some(user)) => JiraAssignee::Someone(user.display_name),
        (false, None) => JiraAssignee::Nobody,
    };
    Ok(JiraIssue {
        url: site.browse_url(&key),
        key,
        summary: fields.summary,
        status: JiraStatus {
            name: fields.status.name,
            category,
        },
        issue_type: fields.issuetype.name,
        priority: fields.priority.map(|priority| priority.name),
        labels: fields.labels,
        parent,
        due,
        age: (now - created).max(chrono::Duration::zero()),
        assignee,
        team_order,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use rstest::rstest;
    use serde_json::{json, Value};
    use wiremock::matchers::{header_exists, method, path, query_param};
    use wiremock::{Mock, MockServer, Request, ResponseTemplate};

    const CLOUD_ID: &str = "00000000-0000-0000-0000-000000000000";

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

    const TOKEN: &str = "test-jira-token";

    fn search_path() -> String {
        format!("/ex/jira/{CLOUD_ID}/rest/api/3/search/jql")
    }

    const DETAILS_JQL: &str = "project = \"PROJ\" AND statusCategory != Done ORDER BY key ASC";
    const ORDER_JQL: &str =
        "project = \"PROJ\" AND statusCategory != Done ORDER BY priority DESC, Rank ASC";
    const MINE_JQL: &str =
        "project = \"PROJ\" AND statusCategory != Done AND assignee = currentUser()";

    fn wire_issue(key: &str, category: &str, assignee: Option<&str>) -> Value {
        json!({
            "key": key,
            "fields": {
                "summary": format!("Summary of {key}"),
                "status": { "name": "Ready", "statusCategory": { "key": category } },
                "issuetype": { "name": "Task" },
                "priority": { "name": "Medium" },
                "labels": [],
                "parent": null,
                "duedate": null,
                "created": "2026-11-28T00:00:00.000+0000",
                "assignee": assignee.map(|name| json!({ "displayName": name })),
            }
        })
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

    async fn read(server: &MockServer) -> Result<Vec<JiraIssue>> {
        let hosts = Hosts {
            tenant: server.uri(),
            gateway: server.uri(),
        };
        let email = AtlassianEmail::parse("me@example.com").unwrap();
        issues_at(&hosts, &site(), &email, TOKEN, &project(), now()).await
    }

    #[tokio::test]
    async fn every_page_of_issues_is_read_until_jira_gives_no_next_page() {
        let server = server_with_tenant().await;
        Mock::given(method("GET"))
            .and(path(search_path()))
            .and(query_param("jql", DETAILS_JQL))
            .and(query_param("nextPageToken", "page-2"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "issues": [wire_issue("PROJ-2", "new", None)], "isLast": true
            })))
            .with_priority(1)
            .mount(&server)
            .await;
        answer_search(
            &server,
            DETAILS_JQL,
            json!({ "issues": [wire_issue("PROJ-1", "new", None)], "nextPageToken": "page-2", "isLast": false }),
        )
        .await;
        answer_search(
            &server,
            ORDER_JQL,
            json!({ "issues": [{ "key": "PROJ-2" }, { "key": "PROJ-1" }], "isLast": true }),
        )
        .await;
        answer_search(&server, MINE_JQL, json!({ "issues": [], "isLast": true })).await;

        let issues = read(&server).await.unwrap();

        let keys: Vec<String> = issues.iter().map(|issue| issue.key.to_string()).collect();
        assert_eq!(keys, ["PROJ-1", "PROJ-2"]);
    }

    #[tokio::test]
    async fn a_project_with_more_pages_than_hub_reads_fails_naming_the_project() {
        let server = server_with_tenant().await;
        answer_search(
            &server,
            DETAILS_JQL,
            json!({ "issues": [wire_issue("PROJ-1", "new", None)], "nextPageToken": "again", "isLast": false }),
        )
        .await;
        answer_search(&server, ORDER_JQL, json!({ "issues": [], "isLast": true })).await;
        answer_search(&server, MINE_JQL, json!({ "issues": [], "isLast": true })).await;

        let message = format!("{:#}", read(&server).await.unwrap_err());

        assert!(message.contains("PROJ"), "{message}");
        assert!(message.contains("more than"), "{message}");
    }

    #[tokio::test]
    async fn a_page_that_is_not_last_but_has_no_next_page_fails_rather_than_dropping_issues() {
        let server = server_with_tenant().await;
        answer_search(
            &server,
            DETAILS_JQL,
            json!({ "issues": [wire_issue("PROJ-1", "new", None)], "isLast": false }),
        )
        .await;
        answer_search(&server, ORDER_JQL, json!({ "issues": [], "isLast": true })).await;
        answer_search(&server, MINE_JQL, json!({ "issues": [], "isLast": true })).await;

        let message = format!("{:#}", read(&server).await.unwrap_err());

        assert!(message.contains("no next page"), "{message}");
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

        let message = format!("{:#}", read(&server).await.unwrap_err());

        assert!(message.contains(&status.to_string()), "{message}");
        assert!(
            message.contains("does not exist for the field"),
            "{message}"
        );
        assert!(message.contains("PROJ"), "{message}");
        assert!(!message.contains("test-jira-token"), "{message}");
        assert!(!message.contains("body-only text"), "{message}");
    }

    #[tokio::test]
    async fn the_cloud_id_is_asked_for_without_credentials_and_searches_with_them() {
        let server = server_with_tenant().await;
        answer_search(
            &server,
            DETAILS_JQL,
            json!({ "issues": [], "isLast": true }),
        )
        .await;
        answer_search(&server, ORDER_JQL, json!({ "issues": [], "isLast": true })).await;
        answer_search(&server, MINE_JQL, json!({ "issues": [], "isLast": true })).await;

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
            .respond_with(
                ResponseTemplate::new(200).set_body_json(json!({ "issues": [], "isLast": true })),
            )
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

        let message = format!("{:#}", read(&server).await.unwrap_err());

        assert!(message.contains("cloud ID"), "{message}");
        let searched = server
            .received_requests()
            .await
            .unwrap()
            .iter()
            .any(|r| r.url.path().contains("search"));
        assert!(!searched);
    }

    fn details(issues: &[Value]) -> Vec<WireIssue> {
        issues
            .iter()
            .map(|issue| serde_json::from_value(issue.clone()).unwrap())
            .collect()
    }

    #[test]
    fn an_issue_in_my_search_is_mine_and_others_are_someones_or_nobodys() {
        let joined = join(
            &site(),
            &project(),
            details(&[
                wire_issue("PROJ-1", "new", Some("Me Myself")),
                wire_issue("PROJ-2", "new", Some("Alice")),
                wire_issue("PROJ-3", "new", None),
            ]),
            &[],
            &HashSet::from(["PROJ-1".to_string()]),
            now(),
        )
        .unwrap();

        let assignees: Vec<JiraAssignee> = joined.into_iter().map(|issue| issue.assignee).collect();
        assert_eq!(
            assignees,
            [
                JiraAssignee::Me,
                JiraAssignee::Someone("Alice".into()),
                JiraAssignee::Nobody
            ]
        );
    }

    #[test]
    fn each_issue_takes_its_place_in_the_team_order_and_a_missing_one_is_unranked() {
        let joined = join(
            &site(),
            &project(),
            details(&[
                wire_issue("PROJ-1", "new", None),
                wire_issue("PROJ-2", "new", None),
                wire_issue("PROJ-3", "new", None),
            ]),
            &["PROJ-3".into(), "PROJ-1".into(), "PROJ-1".into()],
            &HashSet::new(),
            now(),
        )
        .unwrap();

        let orders: Vec<JiraTeamOrder> = joined.into_iter().map(|issue| issue.team_order).collect();
        assert_eq!(
            orders,
            [
                JiraTeamOrder::Ranked(1),
                JiraTeamOrder::Unranked,
                JiraTeamOrder::Ranked(0)
            ]
        );
    }

    #[rstest]
    #[case::done("done")]
    #[case::unknown("blocked")]
    fn a_done_or_unknown_category_fails_naming_the_issue(#[case] category: &str) {
        let error = join(
            &site(),
            &project(),
            details(&[wire_issue("PROJ-7", category, None)]),
            &[],
            &HashSet::new(),
            now(),
        )
        .unwrap_err();

        let message = format!("{error:#}");
        assert!(message.contains("PROJ-7"), "{message}");
        assert!(message.contains(category), "{message}");
    }

    #[test]
    fn an_issue_from_another_project_fails_naming_it() {
        let error = join(
            &site(),
            &project(),
            details(&[wire_issue("OTHER-1", "new", None)]),
            &[],
            &HashSet::new(),
            now(),
        )
        .unwrap_err();

        let message = format!("{error:#}");
        assert!(message.contains("OTHER-1"), "{message}");
    }

    /// Two issues from a real search response, with names, emails, summaries, labels, account
    /// IDs, the site and the project key replaced. The page envelope (`isLast`) is as Jira's REST
    /// spec documents it, because the response was read through a tool that rewraps it.
    #[test]
    fn a_real_page_of_issues_reads_into_the_issues_it_holds() {
        let page: WirePage<WireIssue> =
            serde_json::from_str(include_str!("fixtures/search-page.json")).unwrap();

        let joined = join(
            &site(),
            &project(),
            page.issues,
            &["PROJ-39".into(), "PROJ-3".into()],
            &HashSet::new(),
            now(),
        )
        .unwrap();

        insta::assert_debug_snapshot!(joined);
    }
}
