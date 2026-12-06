//! Which logins name no GitHub user.
//!
//! A search for `author:` a login GitHub does not know matches nothing and reports no error, so a
//! misspelled teammate would hide their pull requests without a word. Asking GitHub for each login
//! is what makes that loud.

use anyhow::{Context, Result};
use domain::GitHubLogin;
use serde::Deserialize;
use std::collections::HashMap;

const GITHUB_API: &str = "https://api.github.com";

/// The longest the lookup may take. One lookup of four logins took 0.33 to 0.46 s over five runs
/// (2026-12-06), so this leaves a wide margin below the refresh's limit for one source.
const REQUEST_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(20);

/// Logins one request asks about. Each is one aliased `user` field, and teammate lists are far
/// shorter than this, so one request is the usual case.
const LOGINS_PER_REQUEST: usize = 100;

/// The logins among `logins` that name no GitHub user, in the order given.
///
/// # Errors
/// Returns an error if GitHub is unreachable, answers with a non-2xx status, or refuses the query.
pub async fn unknown_logins(token: &str, logins: &[GitHubLogin]) -> Result<Vec<GitHubLogin>> {
    unknown_logins_at(GITHUB_API, token, logins).await
}

async fn unknown_logins_at(
    base: &str,
    token: &str,
    logins: &[GitHubLogin],
) -> Result<Vec<GitHubLogin>> {
    let client = reqwest::Client::builder()
        .timeout(REQUEST_TIMEOUT)
        .build()
        .context("failed to build the GitHub client")?;
    let mut unknown = Vec::new();
    for group in logins.chunks(LOGINS_PER_REQUEST) {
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
        let Some(found) = response.data else {
            let messages: Vec<String> = response.errors.into_iter().map(|e| e.message).collect();
            anyhow::bail!("GitHub refused the login lookup: {}", messages.join("; "));
        };
        unknown.extend(
            group
                .iter()
                .enumerate()
                .filter(|(index, _)| matches!(found.get(&format!("u{index}")), Some(None)))
                .map(|(_, login)| login.clone()),
        );
    }
    Ok(unknown)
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

/// GitHub's answer: each alias's user, or `null` for a login that names none. A `NOT_FOUND` error
/// for each `null` comes beside the data and says nothing more.
#[derive(Deserialize)]
struct LookupResponse {
    data: Option<HashMap<String, Option<FoundUser>>>,
    #[serde(default)]
    errors: Vec<LookupError>,
}

#[derive(Deserialize)]
struct FoundUser {}

#[derive(Deserialize)]
struct LookupError {
    message: String,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn logins(raws: &[&str]) -> Vec<GitHubLogin> {
        raws.iter()
            .map(|raw| GitHubLogin::parse(raw).unwrap())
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
    async fn the_logins_github_answers_null_for_are_the_unknown_ones() {
        let server = github_answering(json!({
            "data": { "u0": { "login": "alice" }, "u1": null, "u2": { "login": "carol" } },
            "errors": [{ "type": "NOT_FOUND", "path": ["u1"], "message": "Could not resolve to a User with the login of 'alcie'." }]
        }))
        .await;

        let unknown = unknown_logins_at(
            &server.uri(),
            "token",
            &logins(&["alice", "alcie", "carol"]),
        )
        .await
        .unwrap();

        assert_eq!(unknown, logins(&["alcie"]));
    }

    #[tokio::test]
    async fn every_login_is_asked_about_by_name() {
        let server = github_answering(
            json!({ "data": { "u0": { "login": "alice" }, "u1": { "login": "bob" } } }),
        )
        .await;

        let _ = unknown_logins_at(&server.uri(), "token", &logins(&["alice", "bob"]))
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
    async fn no_logins_asks_github_nothing() {
        let server = github_answering(json!({ "data": {} })).await;

        let unknown = unknown_logins_at(&server.uri(), "token", &[])
            .await
            .unwrap();

        assert_eq!(unknown, Vec::<GitHubLogin>::new());
        assert_eq!(server.received_requests().await.unwrap().len(), 0);
    }

    #[tokio::test]
    async fn a_refused_query_fails_with_githubs_reason() {
        let server = github_answering(json!({
            "data": null,
            "errors": [{ "message": "Bad credentials" }]
        }))
        .await;

        let error = unknown_logins_at(&server.uri(), "token", &logins(&["alice"]))
            .await
            .unwrap_err();

        assert!(
            format!("{error:#}").contains("Bad credentials"),
            "{error:#}"
        );
    }

    #[tokio::test]
    async fn more_logins_than_one_request_holds_are_asked_about_in_several() {
        let many: Vec<GitHubLogin> = (0..150)
            .map(|n| GitHubLogin::parse(&format!("user{n}")).unwrap())
            .collect();
        let server = github_answering(json!({ "data": {} })).await;

        let unknown = unknown_logins_at(&server.uri(), "token", &many)
            .await
            .unwrap();

        assert_eq!(server.received_requests().await.unwrap().len(), 2);
        // An answer that leaves an alias out says nothing about that login, so it is not unknown.
        assert_eq!(unknown, Vec::<GitHubLogin>::new());
    }
}
