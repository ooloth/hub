//! Which authors `hub.toml` names that GitHub has no account for.
//!
//! GraphQL's search for `author:` an account GitHub does not know matches nothing and reports no
//! error (`docs/constraints.md`), so a misspelled teammate would hide their pull requests without
//! a word. Asking GitHub for each author is what makes that loud.

use anyhow::{Context, Result};
use domain::{AuthorLogin, GitHubLogin};
use serde::Deserialize;
use std::collections::HashMap;

const GITHUB_API: &str = "https://api.github.com";

/// The longest one request may take. One lookup of four logins took 0.33 to 0.46 s over five runs
/// (2026-12-06), so this leaves a wide margin below the refresh's limit for one source.
const REQUEST_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(20);

/// People one request asks about. Each is one aliased `user` field, and teammate lists are far
/// shorter than this, so one request is the usual case.
const LOGINS_PER_REQUEST: usize = 100;

/// The authors among `authors` that name no GitHub account, in the order given: a person
/// GitHub's user lookup reports `NOT_FOUND` for, or a bot whose app GitHub has no page for.
///
/// # Errors
/// Returns an error, with GitHub's own messages, if GitHub is unreachable, refuses a request, or
/// answers in a way that does not say whether an author exists, such as a `null` user without a
/// `NOT_FOUND` error beside it. None of those is evidence of a misspelling.
pub async fn unknown_authors(token: &str, authors: &[AuthorLogin]) -> Result<Vec<AuthorLogin>> {
    unknown_authors_at(GITHUB_API, token, authors).await
}

async fn unknown_authors_at(
    base: &str,
    token: &str,
    authors: &[AuthorLogin],
) -> Result<Vec<AuthorLogin>> {
    if authors.is_empty() {
        return Ok(Vec::new());
    }
    let client = reqwest::Client::builder()
        .timeout(REQUEST_TIMEOUT)
        .build()
        .context("failed to build the GitHub client")?;
    let people: Vec<GitHubLogin> = authors
        .iter()
        .filter_map(|author| match author {
            AuthorLogin::User(login) => Some(login.clone()),
            AuthorLogin::Bot(_) => None,
        })
        .collect();
    let unknown_people = unknown_people(&client, base, token, &people).await?;
    let mut unknown_bots = Vec::new();
    for author in authors {
        if let AuthorLogin::Bot(name) = author {
            if !app_exists(&client, base, token, name).await? {
                unknown_bots.push(name.clone());
            }
        }
    }
    Ok(authors
        .iter()
        .filter(|author| match author {
            AuthorLogin::User(login) => unknown_people.contains(login),
            AuthorLogin::Bot(name) => unknown_bots.contains(name),
        })
        .cloned()
        .collect())
}

/// The people among `people` GitHub reports `NOT_FOUND` for.
async fn unknown_people(
    client: &reqwest::Client,
    base: &str,
    token: &str,
    people: &[GitHubLogin],
) -> Result<Vec<GitHubLogin>> {
    let mut unknown = Vec::new();
    for group in people.chunks(LOGINS_PER_REQUEST) {
        let response: LookupResponse = client
            .post(format!("{base}/graphql"))
            .bearer_auth(token)
            .header("User-Agent", "hub-cli")
            .json(&serde_json::json!({ "query": lookup_query(group) }))
            .send()
            .await
            .context("failed to reach GitHub GraphQL API")?
            .error_for_status()
            .context("GitHub GraphQL API returned an error")?
            .json()
            .await
            .context("failed to parse GitHub's answer about logins")?;
        let Some(found) = &response.data else {
            anyhow::bail!("GitHub refused the login lookup: {}", response.messages());
        };
        for (index, login) in group.iter().enumerate() {
            let alias = format!("u{index}");
            match found.get(&alias) {
                Some(Some(_)) => {}
                Some(None) if response.not_found(&alias) => unknown.push(login.clone()),
                Some(None) => anyhow::bail!(
                    "GitHub answered nothing for {login} without saying it does not exist: {}",
                    response.messages()
                ),
                None => anyhow::bail!(
                    "GitHub's answer about logins left out {login}: {}",
                    response.messages()
                ),
            }
        }
    }
    Ok(unknown)
}

/// Whether GitHub has an app called `name`, whose bot a search finds as `app/<name>`.
async fn app_exists(
    client: &reqwest::Client,
    base: &str,
    token: &str,
    name: &GitHubLogin,
) -> Result<bool> {
    let response = client
        .get(format!("{base}/apps/{name}"))
        .bearer_auth(token)
        .header("User-Agent", "hub-cli")
        .header("Accept", "application/vnd.github+json")
        .send()
        .await
        .with_context(|| format!("failed to ask GitHub about the app {name}"))?;
    if response.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(false);
    }
    let _ = response
        .error_for_status()
        .with_context(|| format!("GitHub refused to say whether the app {name} exists"))?;
    Ok(true)
}

/// The query that asks for each of `logins` as `u<index>`. A [`GitHubLogin`] holds only letters,
/// digits, `-` and `_`, so it needs no escaping inside the quotes.
fn lookup_query(logins: &[GitHubLogin]) -> String {
    let fields: String = logins
        .iter()
        .enumerate()
        .map(|(index, login)| format!(" u{index}: user(login: \"{login}\") {{ login }}"))
        .collect::<Vec<String>>()
        .concat();
    format!("query {{{fields} }}")
}

/// GitHub's answer: each alias's user, or `null` beside a `NOT_FOUND` error naming the alias for
/// a login that names none.
#[derive(Deserialize)]
struct LookupResponse {
    data: Option<HashMap<String, Option<FoundUser>>>,
    #[serde(default)]
    errors: Vec<LookupError>,
}

impl LookupResponse {
    /// Whether GitHub said the user at `alias` does not exist.
    fn not_found(&self, alias: &str) -> bool {
        self.errors.iter().any(|error| {
            error.kind.as_deref() == Some("NOT_FOUND") && error.path.as_slice() == [alias]
        })
    }

    /// GitHub's error messages, or a note that it gave none.
    fn messages(&self) -> String {
        if self.errors.is_empty() {
            return "GitHub gave no error".to_string();
        }
        self.errors
            .iter()
            .map(|error| error.message.as_str())
            .collect::<Vec<&str>>()
            .join("; ")
    }
}

#[derive(Deserialize)]
struct FoundUser {}

#[derive(Deserialize)]
struct LookupError {
    message: String,
    #[serde(rename = "type")]
    kind: Option<String>,
    #[serde(default)]
    path: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};
    use wiremock::matchers::{body_string_contains, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn authors(raws: &[&str]) -> Vec<AuthorLogin> {
        raws.iter()
            .map(|raw| AuthorLogin::parse(raw).unwrap())
            .collect()
    }

    async fn github_answering(body: Value) -> MockServer {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/graphql"))
            .respond_with(ResponseTemplate::new(200).set_body_json(body))
            .mount(&server)
            .await;
        server
    }

    #[tokio::test]
    async fn a_login_github_reports_not_found_for_is_unknown() {
        let server = github_answering(json!({
            "data": { "u0": { "login": "alice" }, "u1": null, "u2": { "login": "carol" } },
            "errors": [{ "type": "NOT_FOUND", "path": ["u1"], "message": "Could not resolve to a User with the login of 'alcie'." }]
        }))
        .await;

        let unknown = unknown_authors_at(
            &server.uri(),
            "token",
            &authors(&["alice", "alcie", "carol"]),
        )
        .await
        .unwrap();

        assert_eq!(unknown, authors(&["alcie"]));
    }

    #[tokio::test]
    async fn a_null_user_without_not_found_fails_with_githubs_messages() {
        let server = github_answering(json!({
            "data": { "u0": null },
            "errors": [{ "type": "INTERNAL", "path": ["u0"], "message": "Something went wrong" }]
        }))
        .await;

        let error = unknown_authors_at(&server.uri(), "token", &authors(&["alice"]))
            .await
            .unwrap_err();

        let message = format!("{error:#}");
        assert!(message.contains("alice"), "{message}");
        assert!(message.contains("Something went wrong"), "{message}");
    }

    #[tokio::test]
    async fn an_answer_that_leaves_a_login_out_fails_the_check() {
        let server = github_answering(json!({ "data": { "u0": { "login": "alice" } } })).await;

        let error = unknown_authors_at(&server.uri(), "token", &authors(&["alice", "bob"]))
            .await
            .unwrap_err();

        assert!(format!("{error:#}").contains("left out bob"), "{error:#}");
    }

    #[tokio::test]
    async fn every_login_is_asked_about_by_name() {
        let server = github_answering(
            json!({ "data": { "u0": { "login": "alice" }, "u1": { "login": "bob" } } }),
        )
        .await;

        let _ = unknown_authors_at(&server.uri(), "token", &authors(&["alice", "bob"]))
            .await
            .unwrap();

        let requests = server.received_requests().await.unwrap();
        let body: Value = serde_json::from_slice(&requests[0].body).unwrap();
        assert_eq!(
            body["query"],
            "query { u0: user(login: \"alice\") { login } u1: user(login: \"bob\") { login } }"
        );
    }

    #[tokio::test]
    async fn no_authors_asks_github_nothing() {
        let server = github_answering(json!({ "data": {} })).await;

        let unknown = unknown_authors_at(&server.uri(), "token", &[])
            .await
            .unwrap();

        assert_eq!(unknown, Vec::<AuthorLogin>::new());
        assert_eq!(server.received_requests().await.unwrap().len(), 0);
    }

    #[tokio::test]
    async fn a_refused_query_fails_with_githubs_reason() {
        let server = github_answering(json!({
            "data": null,
            "errors": [{ "message": "Bad credentials" }]
        }))
        .await;

        let error = unknown_authors_at(&server.uri(), "token", &authors(&["alice"]))
            .await
            .unwrap_err();

        assert!(
            format!("{error:#}").contains("Bad credentials"),
            "{error:#}"
        );
    }

    /// The answer to `logins`, numbered from `u0`, with `missing` answered `null` and `NOT_FOUND`.
    fn answer_for(logins: &[String], missing: &str) -> Value {
        let mut data = serde_json::Map::new();
        let mut errors = Vec::new();
        for (index, login) in logins.iter().enumerate() {
            let alias = format!("u{index}");
            if login == missing {
                errors.push(
                    json!({ "type": "NOT_FOUND", "path": [alias], "message": "no such user" }),
                );
                let _ = data.insert(alias, Value::Null);
            } else {
                let _ = data.insert(alias, json!({ "login": login }));
            }
        }
        json!({ "data": data, "errors": errors })
    }

    #[tokio::test]
    async fn an_unknown_login_in_the_second_request_is_named_from_that_request() {
        let raws: Vec<String> = (0..150).map(|n| format!("user{n}")).collect();
        let (first, second) = raws.split_at(LOGINS_PER_REQUEST);
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/graphql"))
            .and(body_string_contains("user0\\\""))
            .respond_with(ResponseTemplate::new(200).set_body_json(answer_for(first, "")))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/graphql"))
            .and(body_string_contains("user100\\\""))
            .respond_with(ResponseTemplate::new(200).set_body_json(answer_for(second, "user100")))
            .mount(&server)
            .await;
        let asked: Vec<&str> = raws.iter().map(String::as_str).collect();

        let unknown = unknown_authors_at(&server.uri(), "token", &authors(&asked))
            .await
            .unwrap();

        assert_eq!(unknown, authors(&["user100"]));
        assert_eq!(server.received_requests().await.unwrap().len(), 2);
    }

    async fn apps(known: &[&str], unknown: &[&str]) -> MockServer {
        let server = MockServer::start().await;
        for name in known {
            Mock::given(method("GET"))
                .and(path(format!("/apps/{name}")))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "slug": name })))
                .mount(&server)
                .await;
        }
        for name in unknown {
            Mock::given(method("GET"))
                .and(path(format!("/apps/{name}")))
                .respond_with(ResponseTemplate::new(404))
                .mount(&server)
                .await;
        }
        server
    }

    #[tokio::test]
    async fn a_bot_whose_app_github_does_not_have_is_unknown() {
        let server = apps(&["dependabot"], &["dependabott"]).await;

        let unknown = unknown_authors_at(
            &server.uri(),
            "token",
            &authors(&["dependabot[bot]", "dependabott[bot]"]),
        )
        .await
        .unwrap();

        assert_eq!(unknown, authors(&["dependabott[bot]"]));
        let asked: Vec<String> = server
            .received_requests()
            .await
            .unwrap()
            .iter()
            .map(|request| format!("{} {}", request.method, request.url.path()))
            .collect();
        assert_eq!(asked, vec!["GET /apps/dependabot", "GET /apps/dependabott"]);
    }

    #[tokio::test]
    async fn an_app_lookup_github_refuses_fails_the_check() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/apps/renovate"))
            .respond_with(ResponseTemplate::new(500))
            .mount(&server)
            .await;

        let error = unknown_authors_at(&server.uri(), "token", &authors(&["renovate[bot]"]))
            .await
            .unwrap_err();

        assert!(format!("{error:#}").contains("renovate"), "{error:#}");
    }

    #[tokio::test]
    async fn people_and_bots_come_back_in_the_order_given() {
        let server = github_answering(json!({
            "data": { "u0": null },
            "errors": [{ "type": "NOT_FOUND", "path": ["u0"], "message": "no such user" }]
        }))
        .await;
        Mock::given(method("GET"))
            .and(path("/apps/renovat"))
            .respond_with(ResponseTemplate::new(404))
            .mount(&server)
            .await;

        let unknown =
            unknown_authors_at(&server.uri(), "token", &authors(&["renovat[bot]", "alcie"]))
                .await
                .unwrap();

        assert_eq!(unknown, authors(&["renovat[bot]", "alcie"]));
    }
}
