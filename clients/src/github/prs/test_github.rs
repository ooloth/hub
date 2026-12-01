//! A stand-in for GitHub's API that answers the three requests a pull request search makes: the
//! search for the IDs of every match, page by page, the read of those IDs' fields, and the
//! changed-files request for each pull request.

use serde_json::{json, Value};
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

/// A pull request shaped like GitHub's, with no activity on it, numbered 1 with the ID `PR_1`.
/// Two of them in one search share an ID; [`numbered`] gives each its own.
pub(super) fn node_json(author: &str, repo: &str, assignees: &[&str], draft: bool) -> Value {
    json!({
        "id": "PR_1",
        "number": 1,
        "title": "title",
        "url": "https://github.com/owner/repo/pull/1",
        "body": null,
        "author": { "login": author },
        "createdAt": "2024-01-01T00:00:00Z",
        "isDraft": draft,
        "reviewDecision": null,
        "mergeStateStatus": "CLEAN",
        "headRefName": "feat/test",
        "baseRefName": "main",
        "repository": { "nameWithOwner": repo },
        "assignees": { "nodes": assignees.iter().map(|l| json!({ "login": l })).collect::<Vec<_>>() },
        "commits": { "nodes": [] },
        "files": { "totalCount": 0, "nodes": [] },
        "comments": { "nodes": [] },
        "latestOpinionatedReviews": { "nodes": [] },
        "reviewRequests": { "nodes": [] },
        "reviewThreads": { "nodes": [] },
        "recentReviews": { "nodes": [] },
        "recentComments": { "nodes": [] }
    })
}

/// Pull request `number` in `owner/repo`, by `alice`, with the ID `PR_<number>`.
pub(super) fn numbered(number: u64) -> Value {
    let mut node = node_json("alice", "owner/repo", &[], false);
    node["id"] = json!(format!("PR_{number}"));
    node["number"] = json!(number);
    node["url"] = json!(format!("https://github.com/owner/repo/pull/{number}"));
    node
}

/// Pull requests 1 to `count`.
pub(super) fn numbered_up_to(count: u64) -> Vec<Value> {
    (1..=count).map(numbered).collect()
}

/// What the stand-in answers. `matches` are the pull requests the search finds, in order.
pub(super) struct FakeGitHub {
    pub(super) matches: Vec<Value>,
    /// The body every ID search is answered with, in place of a page of `matches`.
    pub(super) search_answer: Option<Value>,
    /// Every ID page says another page is waiting.
    pub(super) endless: bool,
    /// The ID answered with `null` and GitHub's `NOT_FOUND` error when its fields are read.
    pub(super) not_found: Option<String>,
    /// A read of a group holding this ID is answered with this HTTP status.
    pub(super) failing_group: Option<(String, u16)>,
    /// How a read of fields is answered, unless `not_found` or `failing_group` says otherwise.
    pub(super) fields_answer: FieldsAnswer,
    /// The HTTP status every changed-files request is answered with.
    pub(super) files_status: u16,
    /// The body of every changed-files request answered with 200.
    pub(super) files_answer: Value,
}

/// How the stand-in answers a read of fields.
pub(super) enum FieldsAnswer {
    /// A node for every ID asked for.
    Whole,
    /// A node for every ID, with an error beside the data, as one refused field would carry.
    WithErrorBesideData,
    /// One node fewer than it asked for.
    OneShort,
    /// No data, and GitHub's node-limit error.
    Refused,
}

/// A stand-in that answers with `matches` and nothing unusual.
pub(super) fn finding(matches: Vec<Value>) -> FakeGitHub {
    FakeGitHub {
        matches,
        search_answer: None,
        endless: false,
        not_found: None,
        failing_group: None,
        fields_answer: FieldsAnswer::Whole,
        files_status: 200,
        files_answer: json!([]),
    }
}

impl FakeGitHub {
    fn id_page(&self, first: usize, after: Option<&str>) -> Value {
        let start: usize = match after {
            Some(cursor) => cursor.parse().unwrap(),
            None => 0,
        };
        let end = (start + first).min(self.matches.len());
        let ids: Vec<Value> = self.matches[start..end]
            .iter()
            .map(|node| json!({ "id": node["id"] }))
            .collect();
        json!({ "data": { "search": {
            "issueCount": self.matches.len(),
            "pageInfo": {
                "hasNextPage": self.endless || end < self.matches.len(),
                "endCursor": end.to_string()
            },
            "nodes": ids
        } } })
    }

    fn fields(&self, ids: &[String]) -> ResponseTemplate {
        if let Some((failing, status)) = &self.failing_group {
            if ids.contains(failing) {
                return ResponseTemplate::new(*status);
            }
        }
        if matches!(self.fields_answer, FieldsAnswer::Refused) {
            return ResponseTemplate::new(200).set_body_json(json!({
                "data": null,
                "errors": [{ "type": "MAX_NODE_LIMIT_EXCEEDED", "message": "This query requests up to 598,200 possible nodes which exceeds the maximum limit of 500,000." }]
            }));
        }
        let mut errors = Vec::new();
        let nodes: Vec<Value> = ids
            .iter()
            .enumerate()
            .map(|(index, id)| {
                if self.not_found.as_ref() == Some(id) {
                    errors.push(json!({
                        "type": "NOT_FOUND",
                        "path": ["nodes", index],
                        "message": format!("Could not resolve to a node with the global id of '{id}'")
                    }));
                    return Value::Null;
                }
                self.matches
                    .iter()
                    .find(|node| node["id"] == json!(id))
                    .cloned()
                    .unwrap_or(Value::Null)
            })
            .collect();
        let nodes = if matches!(self.fields_answer, FieldsAnswer::OneShort) {
            nodes[..nodes.len() - 1].to_vec()
        } else {
            nodes
        };
        if matches!(self.fields_answer, FieldsAnswer::WithErrorBesideData) {
            errors.push(json!({ "type": "FORBIDDEN", "message": "Resource protected by organization SAML enforcement." }));
        }
        ResponseTemplate::new(200)
            .set_body_json(json!({ "data": { "nodes": nodes }, "errors": errors }))
    }
}

impl Respond for FakeGitHub {
    fn respond(&self, request: &Request) -> ResponseTemplate {
        let body: Value = serde_json::from_slice(&request.body).unwrap();
        if reads_fields(&body) {
            return self.fields(&requested_ids(&body));
        }
        match &self.search_answer {
            Some(answer) => ResponseTemplate::new(200).set_body_json(answer),
            None => ResponseTemplate::new(200).set_body_json(self.id_page(
                usize::try_from(body["variables"]["first"].as_u64().unwrap()).unwrap(),
                body["variables"]["after"].as_str(),
            )),
        }
    }
}

/// The IDs a read of fields asked for.
pub(super) fn requested_ids(body: &Value) -> Vec<String> {
    body["variables"]["ids"]
        .as_array()
        .unwrap()
        .iter()
        .map(|id| id.as_str().unwrap().to_string())
        .collect()
}

/// A server answering as `fake` does.
pub(super) async fn serve(fake: FakeGitHub) -> MockServer {
    let server = MockServer::start().await;
    let files = match fake.files_status {
        200 => ResponseTemplate::new(200).set_body_json(fake.files_answer.clone()),
        status => ResponseTemplate::new(status),
    };
    Mock::given(wiremock::matchers::method("POST"))
        .and(wiremock::matchers::path("/graphql"))
        .respond_with(fake)
        .mount(&server)
        .await;
    Mock::given(wiremock::matchers::method("GET"))
        .and(wiremock::matchers::path_regex(
            r"^/repos/.+/pulls/\d+/files$",
        ))
        .respond_with(files)
        .mount(&server)
        .await;
    server
}

/// The body of every GraphQL request `server` received, in order.
pub(super) async fn graphql_bodies(server: &MockServer) -> Vec<Value> {
    server
        .received_requests()
        .await
        .unwrap()
        .iter()
        .filter(|request| request.url.path() == "/graphql")
        .map(|request| serde_json::from_slice(&request.body).unwrap())
        .collect()
}

/// Whether `body` is a read of fields rather than a search for IDs.
pub(super) fn reads_fields(body: &Value) -> bool {
    body["query"].as_str().unwrap().contains("nodes(ids:")
}
