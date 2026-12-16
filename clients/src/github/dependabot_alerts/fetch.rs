use anyhow::{bail, Context, Result};
use chrono::{DateTime, Utc};
use domain::{
    Advisory, AlertNumber, AlertSeverity, DependabotAlert, DependencyScope, RepoSlug,
    UntrustedText, VulnerablePackageName,
};
use serde::Deserialize;

const GITHUB_API: &str = "https://api.github.com";

/// Alerts asked for per page, the most GitHub serves.
const ALERTS_PER_PAGE: usize = 100;

/// The most pages one repository's alerts are read across, so the loop has a bound a reader can
/// see. Pages are read in turn and the refresh gives one source `workflows::status::SOURCE_TIMEOUT`
/// in all, so a cap above what fits in that time would never be reached; `docs/constraints.md`
/// records how long a page took when the cap was set.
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

/// GitHub documents `summary` and `description` as always present. A missing one reads as empty
/// rather than failing the repository's source, because hub ranks nothing by them.
#[derive(Deserialize)]
struct ApiAdvisory {
    severity: String,
    #[serde(default)]
    summary: String,
    #[serde(default)]
    description: String,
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
/// sends an alert hub cannot read, links a next page without a cursor hub can read, or has more
/// open alerts than hub reads in one refresh. A refusal carries GitHub's message when it sends
/// one.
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
    let mut cursor: Option<Cursor> = None;
    for _ in 0..PAGE_LIMIT {
        let page = fetch_page(&client, base, token, repo, cursor.as_ref()).await?;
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
    next_cursor: Option<Cursor>,
}

/// GitHub's opaque position in a repository's alerts, read from a `next` link and sent back as
/// `after`. Nothing outside this client reads one.
struct Cursor(String);

async fn fetch_page(
    client: &reqwest::Client,
    base: &str,
    token: &str,
    repo: &RepoSlug,
    cursor: Option<&Cursor>,
) -> Result<Page> {
    let per_page = ALERTS_PER_PAGE.to_string();
    let mut query = vec![("state", "open"), ("per_page", per_page.as_str())];
    if let Some(Cursor(after)) = cursor {
        query.push(("after", after.as_str()));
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
    let next_cursor = next_cursor(response.headers().get(reqwest::header::LINK))
        .with_context(|| format!("failed to read {repo}'s next page of Dependabot alerts"))?;
    let alerts = response
        .json()
        .await
        .with_context(|| format!("failed to parse {repo}'s Dependabot alerts"))?;
    Ok(Page {
        alerts,
        next_cursor,
    })
}

/// The `after` cursor of the `next` link GitHub sends while more alerts remain, or `None` when
/// there is no `next` link, which is the last page.
///
/// A `next` link hub cannot read a cursor from is an error that quotes the header, never the last
/// page, because reading it as the last page would drop every alert after it with nothing to say
/// so. The alerts API pages by cursor and refuses the `page` parameter (`docs/constraints.md`).
/// Only the cursor is taken from the link, and the next request is built against hub's own base,
/// so a link can never send a request, and the token with it, to another host.
fn next_cursor(link_header: Option<&reqwest::header::HeaderValue>) -> Result<Option<Cursor>> {
    let Some(raw) = link_header else {
        return Ok(None);
    };
    let header = raw
        .to_str()
        .with_context(|| format!("GitHub sent a Link header that is not text: {raw:?}"))?;
    let Some(next) = header.split(',').find(|link| link.contains("rel=\"next\"")) else {
        return Ok(None);
    };
    let url = next
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .trim_start_matches('<')
        .trim_end_matches('>');
    let parsed = reqwest::Url::parse(url)
        .with_context(|| format!("GitHub's next link is not a URL: {header:?}"))?;
    match parsed.query_pairs().find(|(key, _)| key == "after") {
        Some((_, after)) => Ok(Some(Cursor(after.into_owned()))),
        None => bail!("GitHub's next link has no `after` cursor: {header:?}"),
    }
}

fn to_domain_alert(alert: ApiAlert) -> Result<DependabotAlert> {
    let opened_at = DateTime::parse_from_rfc3339(&alert.created_at)
        .with_context(|| {
            format!(
                "alert {} has an unreadable created_at {:?}",
                alert.number, alert.created_at
            )
        })?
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
        advisory: Advisory {
            summary: UntrustedText::new(alert.security_advisory.summary),
            description: UntrustedText::new(alert.security_advisory.description),
        },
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

    #[test]
    fn a_captured_alert_keeps_when_github_opened_it() {
        let raw: Vec<ApiAlert> = serde_json::from_str(CAPTURED).unwrap();
        let first = to_domain_alert(raw.into_iter().next().unwrap()).unwrap();

        assert_eq!(first.opened_at.to_rfc3339(), "2026-12-14T13:47:20+00:00");
    }

    /// The advisory's words come through whole, as text hub did not write.
    #[test]
    fn a_captured_alert_keeps_its_advisorys_summary_and_description() {
        let raw: Vec<ApiAlert> = serde_json::from_str(CAPTURED).unwrap();
        let first = to_domain_alert(raw.into_iter().next().unwrap()).unwrap();

        assert_eq!(
            first.advisory.summary.expose(),
            "css-what accepts and re-emits raw CSS structural delimiters in selectors (scope-escape / CSS injection in consumers)"
        );
        assert!(first
            .advisory
            .description
            .expose()
            .starts_with("### Impact\n\nApplications that parse untr"));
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
            .expect(PAGE_LIMIT as u64)
            .mount(&server)
            .await;

        let error = dependabot_alerts_at(&server.uri(), "token", &repo())
            .await
            .unwrap_err();

        assert!(format!("{error:#}").contains("more than 2000"), "{error:#}");
    }

    /// Which `Link` headers mean the last page, which give a cursor, and which are an error
    /// that quotes the header, written from GitHub's documented `<url>; rel="…"` form.
    #[rstest::rstest]
    #[case::no_header(None, Ok(None))]
    #[case::only_a_previous_page(
        Some(r#"<https://api.github.com/r?after=abc>; rel="prev""#),
        Ok(None)
    )]
    #[case::a_next_page_after_a_previous_one(
        Some(r#"<https://api.github.com/r?before=abc>; rel="prev", <https://api.github.com/r?per_page=100&after=def>; rel="next""#),
        Ok(Some("def"))
    )]
    #[case::a_next_page_by_number(
        Some(r#"<https://api.github.com/r?page=2>; rel="next""#),
        Err("no `after` cursor")
    )]
    #[case::a_next_page_with_no_query(
        Some(r#"<https://api.github.com/r>; rel="next""#),
        Err("no `after` cursor")
    )]
    #[case::a_next_link_that_is_not_a_url(Some(r#"<not a url>; rel="next""#), Err("not a URL"))]
    fn a_link_header_gives_the_next_cursor_or_says_why_not(
        #[case] header: Option<&str>,
        #[case] expected: Result<Option<&str>, &str>,
    ) {
        let value = header.map(|raw| reqwest::header::HeaderValue::from_str(raw).unwrap());

        let read = next_cursor(value.as_ref());

        match (read, expected) {
            (Ok(cursor), Ok(want)) => {
                assert_eq!(cursor.map(|Cursor(after)| after).as_deref(), want);
            }
            (Err(error), Err(want)) => {
                let message = format!("{error:#}");
                assert!(message.contains(want), "{message}");
                let url = header
                    .and_then(|raw| raw.split(['<', '>']).nth(1))
                    .unwrap_or_default();
                assert!(message.contains(url), "{message}");
            }
            (Ok(cursor), Err(want)) => {
                panic!(
                    "expected an error saying {want:?}, got {:?}",
                    cursor.map(|Cursor(after)| after)
                )
            }
            (Err(error), Ok(want)) => panic!("expected {want:?}, got {error:#}"),
        }
    }

    #[test]
    fn a_link_header_that_is_not_text_is_an_error() {
        let value =
            reqwest::header::HeaderValue::from_bytes(b"<https://api.github.com/r>\xff").unwrap();

        let error = next_cursor(Some(&value)).err().unwrap();

        assert!(format!("{error:#}").contains("not text"), "{error:#}");
    }

    /// A next link hub cannot read a cursor from fails the source, rather than ending the list
    /// with the alerts read so far.
    #[tokio::test]
    async fn a_next_link_without_a_cursor_fails_the_source_naming_the_repo_and_the_link() {
        let server = MockServer::start().await;
        let link = format!(
            "<{}/repositories/1/dependabot/alerts?page=2>; rel=\"next\"",
            server.uri()
        );
        Mock::given(method("GET"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("link", link.as_str())
                    .set_body_json(json!([alert(2, "high")])),
            )
            .mount(&server)
            .await;

        let error = dependabot_alerts_at(&server.uri(), "token", &repo())
            .await
            .unwrap_err();

        let message = format!("{error:#}");
        assert!(message.contains("ooloth/michaeluloth.com"), "{message}");
        assert!(message.contains("page=2"), "{message}");
    }

    /// Exactly the cap's worth of pages, the last without a next link, is read whole.
    #[tokio::test]
    async fn exactly_the_cap_in_pages_is_read_with_one_request_per_page() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("link", next_link(&server, "more").as_str())
                    .set_body_json(json!([alert(1, "low")])),
            )
            .up_to_n_times(PAGE_LIMIT as u64 - 1)
            .expect(PAGE_LIMIT as u64 - 1)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([alert(2, "low")])))
            .expect(1)
            .mount(&server)
            .await;

        let alerts = dependabot_alerts_at(&server.uri(), "token", &repo())
            .await
            .unwrap();

        assert_eq!(alerts.len(), PAGE_LIMIT);
    }

    #[tokio::test]
    async fn a_malformed_created_at_fails_naming_the_repo_the_alert_and_the_value() {
        let server = MockServer::start().await;
        let mut bad = alert(7, "low");
        bad["created_at"] = json!("yesterday");
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([bad])))
            .mount(&server)
            .await;

        let error = dependabot_alerts_at(&server.uri(), "token", &repo())
            .await
            .unwrap_err();

        let message = format!("{error:#}");
        assert!(message.contains("ooloth/michaeluloth.com"), "{message}");
        assert!(message.contains("alert 7"), "{message}");
        assert!(message.contains("\"yesterday\""), "{message}");
    }

    /// GitHub documents both fields as nullable: a missing scope reads as runtime, so the alert
    /// never ranks lower than it might deserve, and a missing patch reads as no fix yet.
    #[tokio::test]
    async fn an_alert_with_no_scope_and_no_fix_reads_as_runtime_with_no_fix() {
        let server = MockServer::start().await;
        let mut bare = alert(7, "high");
        bare["dependency"]["scope"] = Value::Null;
        bare["security_vulnerability"]["first_patched_version"] = Value::Null;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([bare])))
            .mount(&server)
            .await;

        let alerts = dependabot_alerts_at(&server.uri(), "token", &repo())
            .await
            .unwrap();

        let read: Vec<(DependencyScope, Option<&str>)> = alerts
            .iter()
            .map(|a| (a.scope, a.fixed_in.as_deref()))
            .collect();
        assert_eq!(read, vec![(DependencyScope::Runtime, None)]);
    }

    /// One alert page compressed with Python's `gzip.compress`, as GitHub compresses a response
    /// for a client that asks.
    const GZIPPED_PAGE: &[u8] = &[
        31, 139, 8, 0, 0, 0, 0, 0, 2, 255, 85, 142, 75, 10, 195, 48, 12, 68, 239, 162, 117, 2, 78,
        160, 93, 248, 28, 93, 181, 148, 160, 216, 106, 106, 106, 203, 198, 159, 148, 16, 114, 247,
        218, 217, 21, 180, 144, 230, 205, 12, 122, 236, 192, 197, 205, 20, 65, 94, 58, 80, 145, 48,
        147, 158, 48, 131, 132, 81, 140, 215, 126, 24, 123, 49, 220, 132, 144, 231, 220, 161, 3,
        77, 129, 88, 19, 171, 13, 228, 14, 1, 213, 7, 23, 106, 43, 41, 159, 182, 148, 201, 213, 44,
        7, 87, 173, 140, 174, 18, 88, 172, 159, 225, 232, 32, 41, 31, 218, 29, 11, 103, 83, 73,
        147, 72, 149, 104, 242, 54, 161, 94, 77, 242, 241, 236, 76, 180, 82, 19, 171, 213, 250,
        239, 159, 109, 45, 150, 41, 226, 108, 236, 201, 119, 120, 153, 152, 242, 20, 48, 171, 119,
        253, 187, 230, 146, 241, 12, 146, 139, 181, 199, 241, 252, 1, 43, 230, 135, 2, 222, 0, 0,
        0,
    ];

    #[tokio::test]
    async fn pages_are_asked_for_and_read_compressed() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(header("accept-encoding", "gzip"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-encoding", "gzip")
                    .set_body_raw(GZIPPED_PAGE, "application/json"),
            )
            .mount(&server)
            .await;

        let alerts = dependabot_alerts_at(&server.uri(), "token", &repo())
            .await
            .unwrap();

        let numbers: Vec<u64> = alerts.iter().map(|a| a.number.get()).collect();
        assert_eq!(numbers, vec![5]);
    }
}
