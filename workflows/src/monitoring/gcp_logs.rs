use anyhow::Result;
use chrono::{DateTime, Utc};
use domain::monitoring::error_kind::{LogErrorKind, LogOrigin};
use domain::monitoring::logs::cut_off::cut_off_by_the_read;
use domain::monitoring::logs::entries::{Coverage, LineBody, LogLine, StreamKey};
use domain::monitoring::logs::occurrences::{assemble, Occurrence};
use domain::monitoring::logs::tally::tally;
use domain::monitoring::queries::gcp::{GcpEnv, GcpQuery};
use domain::{UntrustedText, Urgency};

use super::gcp_detached_lines;

/// The most entries one GCP query reads in a pass.
///
/// gcloud reads 1,000 entries a page, one page after another, at about 2.3 s a page (measured
/// once, 2026-12-16: 18,659 entries in 43 s), so a capped query takes about 23 s. An environment's
/// queries run one after another inside one 60 s source timeout (#445), so two capped queries in
/// one environment fit and three do not.
pub const READ_CAP: usize = 10_000;

/// The most entries the read for detached lines takes. One occurrence's few milliseconds hold
/// about 80 entries across every log of its container (counted on one hourly run, 2026-12-17), so
/// the most windows a read asks for, `gcp_detached_lines::MAX_WINDOWS`, hold about 3,200.
const DETACHED_READ_CAP: usize = 5_000;

/// What an environment's GCP queries found.
#[derive(Debug, Default)]
pub struct GcpFindings {
    /// Each kind of error the queries found.
    pub kinds: Vec<LogErrorKind>,
    /// Faults the queries recovered from, such as a failed read for exception lines, each in a
    /// few words. They quote outside text, so they are redacted before anything writes them.
    pub notes: Vec<String>,
}

/// Queries GCP Logging for each configured query and returns each kind of error it found.
///
/// # Errors
/// Returns an error if a query's own `gcloud` read fails or its output cannot be parsed; a failed
/// read for exception lines is a note instead, and the examples it affects say so.
pub async fn run(env: &GcpEnv) -> Result<GcpFindings> {
    let mut findings = GcpFindings::default();

    for query in &env.queries {
        let read =
            clients::gcp::read(&env.gcp_project, &query.query, &query.lookback, READ_CAP).await?;

        let url = console_url(
            &env.gcp_project,
            env.gcp_region.as_deref(),
            &query.query,
            &query.lookback,
        );

        // Detached lines are fetched before occurrences are named, so each is named and counted
        // by its own exception. A failed read leaves each occurrence and only says what is missing.
        let occurrences = occurrences_in(query, &read);
        let lookups = gcp_detached_lines::lookups(
            &occurrences,
            &gcp_detached_lines::containers_by_stream(&read.entries),
        );
        let occurrences = match gcp_detached_lines::filter(&lookups) {
            None => occurrences,
            Some(filter) => {
                let fetched = clients::gcp::read(
                    &env.gcp_project,
                    &filter,
                    &query.lookback,
                    DETACHED_READ_CAP,
                )
                .await;
                if let Err(error) = &fetched {
                    findings.notes.push(format!(
                        "the read for exception lines of \"{}\" failed: {error:#}",
                        query.title
                    ));
                }
                gcp_detached_lines::with_detached_lines(
                    occurrences,
                    lookups,
                    fetched.as_ref().ok(),
                    |entry| line_for_entry(entry, &query.message_field),
                )
            }
        };
        let kinds = kinds_from(env, query, occurrences, read.coverage, &url, Utc::now());
        findings.kinds.extend(kinds);
    }

    Ok(findings)
}

/// The occurrences one query's read holds, without those its cap cut through.
fn occurrences_in(query: &GcpQuery, read: &clients::gcp::GcpRead) -> Vec<Occurrence> {
    let lines: Vec<LogLine> = read
        .entries
        .iter()
        .map(|entry| line_for_entry(entry, &query.message_field))
        .collect();
    assemble(lines)
        .into_iter()
        .filter(|o| !cut_off_by_the_read(o, read.coverage))
        .collect()
}

/// Each kind of error among `occurrences`, under the environment and query that found them.
fn kinds_from(
    env: &GcpEnv,
    query: &GcpQuery,
    occurrences: Vec<Occurrence>,
    coverage: Coverage,
    url: &str,
    now: DateTime<Utc>,
) -> Vec<LogErrorKind> {
    tally(occurrences, coverage)
        .into_iter()
        .map(|kind| LogErrorKind {
            origin: LogOrigin::Gcp {
                gcp_project: env.gcp_project.clone(),
            },
            title: query.title.clone(),
            project: env.project.clone(),
            repo: env.repo.clone(),
            env: env.env.clone(),
            lookback: query.lookback.clone(),
            url: url.to_string(),
            urgency: Urgency::High,
            age: (now - kind.last_occurred_at).max(chrono::Duration::zero()),
            tally: kind,
            coverage,
        })
        .collect()
}

/// An entry as a line occurrences are assembled from.
fn line_for_entry(entry: &clients::gcp::LogEntry, message_field: &str) -> LogLine {
    LogLine {
        at: entry.timestamp,
        stream: StreamKey::new(entry.stream.clone()),
        body: body_for_entry(entry, message_field),
    }
}

/// What an entry says: the configured field of a structured payload, the text a program wrote,
/// or a request's status and URL, in that order of preference.
fn body_for_entry(entry: &clients::gcp::LogEntry, message_field: &str) -> LineBody {
    let raw = UntrustedText::new(entry.raw.clone());
    if let Some(payload) = &entry.json_payload {
        if let Some(msg) = payload.get(message_field).and_then(|v| v.as_str()) {
            return LineBody::Structured {
                message: UntrustedText::new(msg),
                entry: raw,
            };
        }
    }
    if let Some(text) = &entry.text_payload {
        return LineBody::Text(UntrustedText::new(text.clone()));
    }
    if let Some(req) = &entry.http_request {
        let status = req.get("status").and_then(serde_json::Value::as_u64);
        let url = req.get("requestUrl").and_then(|v| v.as_str());
        if let (Some(s), Some(u)) = (status, url) {
            return LineBody::Structured {
                message: UntrustedText::new(format!("HTTP {s} {u}")),
                entry: raw,
            };
        }
    }
    LineBody::Structured {
        message: raw.clone(),
        entry: raw,
    }
}

fn console_url(
    gcp_project: &str,
    gcp_region: Option<&str>,
    filter: &str,
    lookback: &str,
) -> String {
    let duration = lookback_to_seconds(lookback);
    let encoded_filter = percent_encode(filter);
    let base = "https://console.cloud.google.com/logs/query";
    let mut url =
        format!("{base};query={encoded_filter};duration=PT{duration}S?project={gcp_project}");
    if let Some(region) = gcp_region {
        url.push_str("&region=");
        url.push_str(region);
    }
    url
}

/// Converts a lookback string like "1h", "30m", "7d" to total seconds.
fn lookback_to_seconds(lookback: &str) -> u64 {
    if let Some(s) = lookback.strip_suffix('h') {
        if let Ok(n) = s.parse::<u64>() {
            return n * 3600;
        }
    }
    if let Some(s) = lookback.strip_suffix('m') {
        if let Ok(n) = s.parse::<u64>() {
            return n * 60;
        }
    }
    if let Some(s) = lookback.strip_suffix('d') {
        if let Ok(n) = s.parse::<u64>() {
            return n * 86400;
        }
    }
    3600 // default 1h
}

fn percent_encode(s: &str) -> String {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(s.len() * 3);
    for byte in s.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char);
            }
            b => {
                let _ = write!(out, "%{b:02X}");
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The kinds a read holds when no detached lines are fetched.
    fn kinds_found(
        env: &GcpEnv,
        query: &GcpQuery,
        read: &clients::gcp::GcpRead,
        url: &str,
        now: DateTime<Utc>,
    ) -> Vec<LogErrorKind> {
        kinds_from(
            env,
            query,
            occurrences_in(query, read),
            read.coverage,
            url,
            now,
        )
    }
    use clients::gcp::{GcpRead, LogEntry};
    use domain::monitoring::logs::entries::Coverage;
    use domain::monitoring::logs::tally::OccurrenceCount;
    use rstest::rstest;
    use std::collections::HashMap;

    fn env() -> GcpEnv {
        GcpEnv {
            project: "My App".to_string(),
            repo: domain::RepoSlug::new("org", "myapp"),
            env: "prod".to_string(),
            gcp_project: "my-org-prod".to_string(),
            gcp_region: None,
            queries: vec![],
        }
    }

    fn query(message_field: &str) -> GcpQuery {
        GcpQuery {
            title: "errors".to_string(),
            query: "severity>=ERROR".to_string(),
            lookback: "1h".to_string(),
            message_field: message_field.to_string(),
        }
    }

    fn now() -> DateTime<Utc> {
        "2026-12-17T03:00:00Z".parse().unwrap()
    }

    /// A log entry with no payload of any kind.
    fn empty_entry() -> LogEntry {
        LogEntry {
            timestamp: now(),
            severity: None,
            text_payload: None,
            json_payload: None,
            http_request: None,
            resource_labels: HashMap::new(),
            stream: "pod-a".to_string(),
            raw: String::new(),
        }
    }

    fn kinds_in(entries: Vec<LogEntry>, message_field: &str) -> Vec<LogErrorKind> {
        let read = GcpRead {
            entries,
            coverage: Coverage::Complete,
        };
        kinds_found(
            &env(),
            &query(message_field),
            &read,
            "https://console.invalid",
            now(),
        )
    }

    fn kinds_in_fixture(json: &str) -> Vec<LogErrorKind> {
        let read = clients::gcp::parse_output(json, READ_CAP).unwrap();
        kinds_found(
            &env(),
            &query("message"),
            &read,
            "https://console.invalid",
            now(),
        )
    }

    fn names(kinds: &[LogErrorKind]) -> Vec<&str> {
        kinds.iter().map(|k| k.tally.name.text().expose()).collect()
    }

    /// A logged exception from one cron run, as GKE wrote it to GCP: 53 stderr entries, one per
    /// line of a chained traceback. Copied from a real run, with its project, namespace and
    /// workload renamed.
    #[test]
    fn a_traceback_written_line_by_line_is_one_occurrence_of_one_kind() {
        let kinds = kinds_in_fixture(include_str!("fixtures/gcp_traceback_run.json"));

        assert_eq!(names(&kinds), vec!["Exception while exporting Span."]);
        assert_eq!(kinds[0].tally.count, OccurrenceCount::Exact(1));
        assert_eq!(kinds[0].tally.examples.newest().line_count, 53);
    }

    /// A Python warning as GKE wrote it to GCP: where it was raised, then its source line. Copied
    /// from a real entry pair, with its project, namespace, pod and library renamed.
    #[test]
    fn a_warning_and_its_source_line_are_one_occurrence_named_by_the_warning() {
        let kinds = kinds_in_fixture(include_str!("fixtures/gcp_warning.json"));

        assert_eq!(
            names(&kinds),
            vec![
                "DeprecationWarning: log_duration is being deprecated. Please define your own version instead."
            ]
        );
        assert_eq!(kinds[0].tally.count, OccurrenceCount::Exact(1));
    }

    /// A capped read can stop between a warning and its source line, leaving the source line
    /// as the oldest entry read. It is part of an occurrence hub did not reach, not a kind.
    #[rstest]
    #[case::complete(Coverage::Complete, 2)]
    #[case::capped_at_the_fragment(
        Coverage::Capped { oldest_read: now() - chrono::Duration::minutes(5) },
        1
    )]
    fn a_fragment_cut_off_by_the_cap_is_not_a_kind(
        #[case] coverage: Coverage,
        #[case] expected: usize,
    ) {
        let entries = vec![
            LogEntry {
                text_payload: Some("Report totals not found in cache".to_string()),
                ..empty_entry()
            },
            LogEntry {
                timestamp: now() - chrono::Duration::minutes(5),
                text_payload: Some("  warnings.warn(\"x\")".to_string()),
                ..empty_entry()
            },
        ];
        let read = GcpRead { entries, coverage };

        let kinds = kinds_found(
            &env(),
            &query("message"),
            &read,
            "https://console.invalid",
            now(),
        );

        assert_eq!(kinds.len(), expected);
    }

    /// The alert's investigation finds its clone by this repo, so it must be
    /// the configured project's, whatever the project is called.
    #[test]
    fn a_kind_carries_its_environments_repo() {
        let kinds = kinds_in(
            vec![LogEntry {
                text_payload: Some("boom".to_string()),
                ..empty_entry()
            }],
            "message",
        );

        assert_eq!(kinds[0].repo, domain::RepoSlug::new("org", "myapp"));
    }

    #[test]
    fn a_kinds_age_is_the_time_since_it_last_occurred() {
        let kinds = kinds_in(
            vec![LogEntry {
                timestamp: now() - chrono::Duration::minutes(47),
                text_payload: Some("boom".to_string()),
                ..empty_entry()
            }],
            "message",
        );

        assert_eq!(kinds[0].age, chrono::Duration::minutes(47));
    }

    fn named(entry: LogEntry, message_field: &str) -> String {
        names(&kinds_in(vec![entry], message_field))[0].to_string()
    }

    #[test]
    fn a_structured_entry_is_named_by_its_message_field() {
        let entry = LogEntry {
            json_payload: Some(serde_json::json!({"message": "something broke", "code": 500})),
            text_payload: Some("text fallback".to_string()),
            ..empty_entry()
        };
        assert_eq!(named(entry, "message"), "something broke");
    }

    #[test]
    fn a_structured_entry_is_named_by_the_configured_field() {
        let entry = LogEntry {
            json_payload: Some(serde_json::json!({"msg": "custom field value", "code": 500})),
            ..empty_entry()
        };
        assert_eq!(named(entry, "msg"), "custom field value");
    }

    #[test]
    fn a_text_entry_is_named_by_its_first_line() {
        let entry = LogEntry {
            text_payload: Some("line one\nline two".to_string()),
            ..empty_entry()
        };
        assert_eq!(named(entry, "message"), "line one");
    }

    #[test]
    fn an_entry_with_no_payload_is_named_by_its_raw_json() {
        let entry = LogEntry {
            raw: "raw log line content".to_string(),
            ..empty_entry()
        };
        assert_eq!(named(entry, "message"), "raw log line content");
    }

    #[test]
    fn a_request_entry_is_named_by_its_status_and_url() {
        let entry = LogEntry {
            http_request: Some(
                serde_json::json!({"status": 503, "requestUrl": "https://example.com/ingest"}),
            ),
            ..empty_entry()
        };
        assert_eq!(
            named(entry, "message"),
            "HTTP 503 https://example.com/ingest"
        );
    }

    #[test]
    fn a_structured_entry_without_the_configured_field_is_named_by_its_text() {
        let entry = LogEntry {
            json_payload: Some(serde_json::json!({"code": 500})),
            text_payload: Some("text fallback".to_string()),
            ..empty_entry()
        };
        assert_eq!(named(entry, "message"), "text fallback");
    }

    #[test]
    fn console_url_without_region() {
        let url = console_url("my-project", None, "severity>=ERROR", "1h");
        assert!(url.contains("project=my-project"));
        assert!(!url.contains("region="));
        assert!(url.contains("severity"));
        assert!(url.contains("PT3600S"));
    }

    #[test]
    fn console_url_with_region() {
        let url = console_url("my-project", Some("us-central1"), "severity>=ERROR", "1h");
        assert!(url.contains("region=us-central1"));
    }

    #[rstest]
    #[case::one_hour("1h", 3600)]
    #[case::a_day_in_hours("24h", 86400)]
    #[case::minutes("30m", 1800)]
    #[case::days("7d", 604_800)]
    #[case::unknown_defaults_to_one_hour("bad", 3600)]
    fn lookback_to_seconds_reads_each_unit(#[case] lookback: &str, #[case] seconds: u64) {
        assert_eq!(lookback_to_seconds(lookback), seconds);
    }
}
