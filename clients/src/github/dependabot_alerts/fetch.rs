use anyhow::{bail, Context, Result};
use chrono::{DateTime, Utc};
use domain::{
    AlertNumber, AlertSeverity, DependabotAlert, DependencyScope, RepoSlug, VulnerablePackageName,
};
use serde::Deserialize;

const GITHUB_API: &str = "https://api.github.com";

/// Alerts asked for per page, the most GitHub serves.
const ALERTS_PER_PAGE: usize = 100;

/// The most pages one repository's alerts are read across, so the loop has a bound a reader can
/// see. Pages are read in turn and the refresh gives one source 60 seconds in all, so a cap above
/// what fits in that time would never be reached; `docs/constraints.md` records how long a page
/// took when the cap was set.
const PAGE_LIMIT: usize = 20;

/// The longest one page may take. Slow pages can still add up past the refresh's limit for the
/// whole source, which then fails the source as a timeout.
const REQUEST_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

// ── REST API types ────────────────────────────────────────────────────────────

#[derive(Deserialize)]
struct ApiAlert {
    number: u64,
    created_at: String,
    dependency: ApiDependency,
    security_advisory: ApiAdvisory,
    security_vulnerability: ApiVulnerability,
}

#[derive(Deserialize)]
struct ApiDependency {
    package: ApiPackage,
    scope: Option<String>,
}

#[derive(Deserialize)]
struct ApiPackage {
    ecosystem: String,
    name: String,
}

#[derive(Deserialize)]
struct ApiAdvisory {
    severity: String,
}

#[derive(Deserialize)]
struct ApiVulnerability {
    first_patched_version: Option<ApiVersion>,
}

#[derive(Deserialize)]
struct ApiVersion {
    identifier: String,
}

#[derive(Deserialize)]
struct ApiError {
    message: String,
}

// ── Public fetch function ─────────────────────────────────────────────────────

/// Returns every open Dependabot security alert on `repo`.
///
/// # Errors
/// Returns an error naming the repository when GitHub is unreachable, refuses the request (such as
/// a `403` because the repository's alerts are turned off or the token lacks the permission),
/// sends an alert hub cannot read, or has more open alerts than hub reads in one refresh. Each
/// refusal carries GitHub's own message.
pub async fn dependabot_alerts(token: &str, repo: &RepoSlug) -> Result<Vec<DependabotAlert>> {
    dependabot_alerts_at(GITHUB_API, token, repo).await
}

async fn dependabot_alerts_at(
    base: &str,
    token: &str,
    repo: &RepoSlug,
) -> Result<Vec<DependabotAlert>> {
    let client = reqwest::Client::builder()
        .timeout(REQUEST_TIMEOUT)
        .build()
        .context("failed to build the GitHub client")?;
    let mut alerts = Vec::new();
    let mut cursor: Option<String> = None;
    for _ in 0..PAGE_LIMIT {
        let page = fetch_page(&client, base, token, repo, cursor.as_deref()).await?;
        for alert in page.alerts {
            alerts.push(
                to_domain_alert(alert)
                    .with_context(|| format!("failed to read a Dependabot alert for {repo}"))?,
            );
        }
        match page.next_cursor {
            Some(next) => cursor = Some(next),
            None => return Ok(alerts),
        }
    }
    bail!(
        "{repo} has more than {} open Dependabot alerts, more than hub reads in one refresh",
        PAGE_LIMIT * ALERTS_PER_PAGE
    )
}

// ── Internal helpers ──────────────────────────────────────────────────────────

struct Page {
    alerts: Vec<ApiAlert>,
    next_cursor: Option<String>,
}

async fn fetch_page(
    client: &reqwest::Client,
    base: &str,
    token: &str,
    repo: &RepoSlug,
    cursor: Option<&str>,
) -> Result<Page> {
    let per_page = ALERTS_PER_PAGE.to_string();
    let mut query = vec![("state", "open"), ("per_page", per_page.as_str())];
    if let Some(after) = cursor {
        query.push(("after", after));
    }
    let response = client
        .get(format!("{base}/repos/{repo}/dependabot/alerts"))
        .query(&query)
        .bearer_auth(token)
        .header("User-Agent", "hub-cli")
        .header("Accept", "application/vnd.github+json")
        .send()
        .await
        .with_context(|| format!("failed to reach GitHub for {repo}'s Dependabot alerts"))?;
    let status = response.status();
    if !status.is_success() {
        let message = match response.json::<ApiError>().await {
            Ok(error) => error.message,
            Err(_) => "no message".to_string(),
        };
        bail!("GitHub refused {repo}'s Dependabot alerts ({status}): {message}");
    }
    let next_cursor = next_cursor(response.headers().get(reqwest::header::LINK));
    let alerts = response
        .json()
        .await
        .with_context(|| format!("failed to parse {repo}'s Dependabot alerts"))?;
    Ok(Page {
        alerts,
        next_cursor,
    })
}

/// The `after` cursor of the `next` link GitHub sends while more alerts remain.
///
/// The alerts API pages by cursor and refuses the `page` parameter. Only the cursor is taken from
/// the link, and the next request is built against hub's own base, so a link can never send a
/// request, and the token with it, to another host.
fn next_cursor(link_header: Option<&reqwest::header::HeaderValue>) -> Option<String> {
    let header = link_header?.to_str().ok()?;
    let next = header
        .split(',')
        .find(|link| link.contains("rel=\"next\""))?;
    let url = next
        .split(';')
        .next()?
        .trim()
        .trim_start_matches('<')
        .trim_end_matches('>');
    let parsed = reqwest::Url::parse(url).ok()?;
    parsed
        .query_pairs()
        .find(|(key, _)| key == "after")
        .map(|(_, value)| value.into_owned())
}

fn to_domain_alert(alert: ApiAlert) -> Result<DependabotAlert> {
    let opened_at = DateTime::parse_from_rfc3339(&alert.created_at)
        .with_context(|| format!("alert {} has an unreadable created_at", alert.number))?
        .with_timezone(&Utc);
    Ok(DependabotAlert {
        number: AlertNumber::new(alert.number),
        package: VulnerablePackageName::new(
            &alert.dependency.package.ecosystem,
            &alert.dependency.package.name,
        )
        .with_context(|| format!("alert {} names no package", alert.number))?,
        severity: AlertSeverity::parse(&alert.security_advisory.severity)
            .with_context(|| format!("alert {} has an unknown severity", alert.number))?,
        scope: DependencyScope::parse(alert.dependency.scope.as_deref())
            .with_context(|| format!("alert {} has an unknown scope", alert.number))?,
        fixed_in: alert
            .security_vulnerability
            .first_patched_version
            .map(|version| version.identifier),
        opened_at,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};
    use wiremock::matchers::{header, method, path, query_param, query_param_is_missing};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    /// Five open alerts GitHub sent for `ooloth/michaeluloth.com` on 2026-12-15.
    const CAPTURED: &str = include_str!("michaeluloth_com_alerts.json");

    fn repo() -> RepoSlug {
        RepoSlug::new("ooloth", "michaeluloth.com")
    }

    fn alert(number: u64, severity: &str) -> Value {
        json!({
            "number": number,
            "created_at": "2026-12-01T00:00:00Z",
            "dependency": { "package": { "ecosystem": "npm", "name": "glob" }, "scope": "runtime" },
            "security_advisory": { "severity": severity },
            "security_vulnerability": { "first_patched_version": { "identifier": "14.0.6" } }
        })
    }

    fn next_link(server: &MockServer, cursor: &str) -> String {
        format!(
            "<{}/repositories/1/dependabot/alerts?state=open&per_page=100&after={cursor}>; rel=\"next\"",
            server.uri()
        )
    }

    #[test]
    fn a_captured_payload_reads_into_the_alerts_it_holds() {
        let raw: Vec<ApiAlert> = serde_json::from_str(CAPTURED).unwrap();
        let alerts: Vec<DependabotAlert> = raw
            .into_iter()
            .map(|alert| to_domain_alert(alert).unwrap())
            .collect();
        let read: Vec<(u64, &str, AlertSeverity, DependencyScope, Option<&str>)> = alerts
            .iter()
            .map(|a| {
                (
                    a.number.get(),
                    a.package.name(),
                    a.severity,
                    a.scope,
                    a.fixed_in.as_deref(),
                )
            })
            .collect();
        assert_eq!(
            read,
            vec![
                (
                    203,
                    "css-what",
                    AlertSeverity::Medium,
                    DependencyScope::Development,
                    Some("8.1.0")
                ),
                (
                    200,
                    "cross-spawn",
                    AlertSeverity::High,
                    DependencyScope::Development,
                    Some("7.1.1")
                ),
                (
                    199,
                    "glob",
                    AlertSeverity::Medium,
                    DependencyScope::Development,
                    Some("14.0.6")
                ),
                (
                    198,
                    "minimatch",
                    AlertSeverity::Medium,
                    DependencyScope::Development,
                    Some("11.0.8")
                ),
                (
                    196,
                    "cross-spawn",
                    AlertSeverity::High,
                    DependencyScope::Development,
                    Some("7.1.0")
                ),
            ]
        );
    }

    #[tokio::test]
    async fn open_alerts_are_read_across_every_page() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/repos/ooloth/michaeluloth.com/dependabot/alerts"))
            .and(query_param("state", "open"))
            .and(query_param("per_page", "100"))
            .and(query_param_is_missing("after"))
            .and(header("authorization", "Bearer token"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("link", next_link(&server, "Y3Vyc29y").as_str())
                    .set_body_json(json!([alert(2, "high")])),
            )
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/repos/ooloth/michaeluloth.com/dependabot/alerts"))
            .and(query_param("after", "Y3Vyc29y"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([alert(1, "low")])))
            .mount(&server)
            .await;

        let alerts = dependabot_alerts_at(&server.uri(), "token", &repo())
            .await
            .unwrap();

        let numbers: Vec<u64> = alerts.iter().map(|a| a.number.get()).collect();
        assert_eq!(numbers, vec![2, 1]);
    }

    #[tokio::test]
    async fn alerts_turned_off_fail_with_githubs_reason_and_the_repo() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(403).set_body_json(json!({
                "message": "Dependabot alerts are disabled for this repository.",
                "status": "403"
            })))
            .mount(&server)
            .await;

        let error = dependabot_alerts_at(&server.uri(), "token", &repo())
            .await
            .unwrap_err();

        let message = format!("{error:#}");
        assert!(message.contains("ooloth/michaeluloth.com"), "{message}");
        assert!(
            message.contains("Dependabot alerts are disabled for this repository."),
            "{message}"
        );
    }

    #[tokio::test]
    async fn an_unknown_severity_fails_and_names_the_value() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([alert(7, "moderate")])))
            .mount(&server)
            .await;

        let error = dependabot_alerts_at(&server.uri(), "token", &repo())
            .await
            .unwrap_err();

        assert!(format!("{error:#}").contains("\"moderate\""), "{error:#}");
    }

    #[tokio::test]
    async fn more_pages_than_the_limit_fail_and_name_the_cap() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("link", next_link(&server, "more").as_str())
                    .set_body_json(json!([alert(1, "low")])),
            )
            .mount(&server)
            .await;

        let error = dependabot_alerts_at(&server.uri(), "token", &repo())
            .await
            .unwrap_err();

        assert!(format!("{error:#}").contains("more than 2000"), "{error:#}");
    }
}
