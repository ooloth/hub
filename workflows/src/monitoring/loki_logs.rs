use anyhow::Result;
use chrono::{DateTime, Utc};
use domain::monitoring::error_kind::{LogErrorKind, LogOrigin};
use domain::monitoring::logs::cut_off::cut_off_by_the_read;
use domain::monitoring::logs::entries::{LineBody, LogLine, StreamKey};
use domain::monitoring::logs::occurrences::assemble;
use domain::monitoring::logs::tally::tally;
use domain::monitoring::queries::loki::{LokiEnv, LokiQuery};
use domain::{UntrustedText, Urgency};
use secrecy::ExposeSecret;

/// The most lines one Loki query reads in a pass: two of Loki's pages, as many as a GCP query
/// reads.
pub const READ_CAP: usize = 2 * clients::loki::PAGE_LIMIT;

/// Queries Loki for each configured query and returns each kind of error it found.
///
/// # Errors
/// Returns an error if the Loki HTTP request fails or the response cannot be parsed.
pub async fn run(env: &LokiEnv) -> Result<Vec<LogErrorKind>> {
    let mut results = Vec::new();

    for query in &env.queries {
        let read = clients::loki::read(
            &env.endpoint,
            env.token.as_ref().map(|t| t.expose_secret().as_str()),
            &query.query,
            &query.lookback,
            READ_CAP,
        )
        .await?;

        let url = grafana_explore_url(env.grafana_url.as_deref(), &query.query, &query.lookback);

        results.extend(kinds_found(env, query, &read, &url, Utc::now()));
    }

    Ok(results)
}

/// Each kind of error one query's read found, under the environment and query that found it.
fn kinds_found(
    env: &LokiEnv,
    query: &LokiQuery,
    read: &clients::loki::LokiRead,
    url: &str,
    now: DateTime<Utc>,
) -> Vec<LogErrorKind> {
    let lines: Vec<LogLine> = read
        .entries
        .iter()
        .map(|entry| LogLine {
            at: DateTime::from_timestamp_nanos(entry.timestamp_ns),
            stream: StreamKey::new(entry.stream()),
            body: body_for_entry(entry, &query.message_field),
        })
        .collect();
    let occurrences = assemble(lines)
        .into_iter()
        .filter(|o| !cut_off_by_the_read(o, read.coverage))
        .collect();
    tally(occurrences, read.coverage)
        .into_iter()
        .map(|kind| LogErrorKind {
            origin: LogOrigin::Loki,
            title: query.title.clone(),
            project: env.project.clone(),
            repo: env.repo.clone(),
            env: env.env.clone(),
            lookback: query.lookback.clone(),
            url: url.to_string(),
            urgency: Urgency::High,
            age: (now - kind.last_occurred_at).max(chrono::Duration::zero()),
            tally: kind,
            coverage: read.coverage,
        })
        .collect()
}

/// What a line says. A message found in the configured stream label, the configured field of a
/// JSON line, or after the level of a structlog console line names a record of its own; any other
/// line is text a program wrote, such as one line of a traceback.
fn body_for_entry(entry: &clients::loki::LogEntry, message_field: &str) -> LineBody {
    let line = UntrustedText::new(entry.line.clone());
    let record = |message: &str| LineBody::Structured {
        message: UntrustedText::new(message),
        entry: line.clone(),
    };
    if let Some(msg) = entry.labels.get(message_field) {
        return record(msg);
    }
    if let Ok(json) = serde_json::from_str::<serde_json::Value>(&entry.line) {
        if let Some(msg) = json.get(message_field).and_then(|v| v.as_str()) {
            return record(msg);
        }
    }
    if let Some(after) = after_structlog_level(&entry.line) {
        return record(after);
    }
    LineBody::Text(line)
}

/// The levels structlog's console renderer writes in brackets, padded with spaces.
const STRUCTLOG_LEVELS: [&str; 7] = [
    "debug",
    "info",
    "warning",
    "warn",
    "error",
    "critical",
    "exception",
];

/// The most bytes between a `[` and its `]` that can hold a structlog level: the longest level,
/// `exception`, is 9 and structlog pads to it, so 16 leaves room for a little more padding.
const MAX_LEVEL_BRACKET_WIDTH: usize = 16;

/// The message after a structlog console line's `[level  ]`, when the line has one. A bracket that
/// holds anything else, such as `[Errno 111]` or `d["k"]`, is part of the text.
///
/// Each `[` is followed for at most `MAX_LEVEL_BRACKET_WIDTH` bytes, so a line costs time linear
/// in its length however many brackets it holds.
fn after_structlog_level(line: &str) -> Option<&str> {
    line.match_indices('[').find_map(|(open, _)| {
        let rest = line.get(open + 1..)?;
        let window = rest
            .as_bytes()
            .get(..rest.len().min(MAX_LEVEL_BRACKET_WIDTH + 2))?;
        let close = window.windows(2).position(|pair| pair == b"] ")?;
        let (inside, after) = (rest.get(..close)?, rest.get(close + 2..)?);
        let level = inside.trim_end();
        let is_level = STRUCTLOG_LEVELS.contains(&level);
        let message = after.trim_start();
        (is_level && !message.is_empty()).then_some(message)
    })
}

fn grafana_explore_url(grafana_url: Option<&str>, query: &str, lookback: &str) -> String {
    let Some(base) = grafana_url else {
        return String::new();
    };
    let expr = query.replace('\\', r"\\").replace('"', "\\\"");
    let json = format!(
        r#"{{"datasource":"Loki","queries":[{{"refId":"A","expr":"{expr}"}}],"range":{{"from":"now-{lookback}","to":"now"}}}}"#
    );
    let encoded = percent_encode(&json);
    format!("{base}/explore?orgId=1&left={encoded}")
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
    use domain::monitoring::logs::entries::Coverage;
    use proptest::strategy::Strategy as _;
    use rstest::rstest;
    use std::collections::HashMap;

    fn make_entry(labels: &[(&str, &str)], line: &str) -> clients::loki::LogEntry {
        clients::loki::LogEntry {
            timestamp_ns: at_ns(0, 0),
            line: line.to_string(),
            labels: labels
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect::<HashMap<_, _>>(),
        }
    }

    fn env() -> LokiEnv {
        LokiEnv {
            project: "My App".to_string(),
            repo: domain::RepoSlug::new("org", "myapp"),
            env: "prod".to_string(),
            endpoint: "https://loki.invalid".to_string(),
            token: None,
            grafana_url: None,
            queries: vec![],
        }
    }

    fn query(message_field: &str) -> LokiQuery {
        LokiQuery {
            title: "errors".to_string(),
            query: "{app=\"myapp\"}".to_string(),
            lookback: "1h".to_string(),
            message_field: message_field.to_string(),
        }
    }

    fn now() -> DateTime<Utc> {
        DateTime::from_timestamp(1_800_000_000, 0).unwrap()
    }

    fn kinds_in(entries: Vec<clients::loki::LogEntry>, message_field: &str) -> Vec<LogErrorKind> {
        let read = clients::loki::LokiRead {
            entries,
            coverage: Coverage::Complete,
        };
        kinds_found(
            &env(),
            &query(message_field),
            &read,
            "https://grafana.invalid",
            now(),
        )
    }

    fn at_ns(seconds_before_now: i64, micros: i64) -> i64 {
        (now().timestamp() - seconds_before_now) * 1_000_000_000 + micros * 1_000
    }

    /// One pod holds the oldest line a capped read reached, and another pod's traceback
    /// started before it, so the read holds only that traceback's last lines.
    #[test]
    fn a_traceback_the_cap_cut_through_in_another_stream_is_not_a_kind() {
        let line = |pod: &str, ns: i64, text: &str| clients::loki::LogEntry {
            timestamp_ns: ns,
            line: text.to_string(),
            labels: HashMap::from([("pod".to_string(), pod.to_string())]),
        };
        let oldest = at_ns(60, 0);
        let entries = vec![
            line("pod-a", at_ns(10, 0), "worker started"),
            line("pod-b", oldest + 300_000, "ValueError: bad"),
            line("pod-b", oldest + 200_000, "    raise ValueError(\"bad\")"),
            line("pod-b", oldest + 100_000, "  File \"b.py\", line 2, in g"),
            line("pod-a", oldest, "cache warmed"),
        ];
        let read = clients::loki::LokiRead {
            entries,
            coverage: Coverage::Capped {
                oldest_read: DateTime::from_timestamp_nanos(oldest),
            },
        };

        let kinds = kinds_found(&env(), &query("message"), &read, "", now());

        let names: Vec<&str> = kinds.iter().map(|k| k.tally.name.text().expose()).collect();
        assert_eq!(names, vec!["worker started", "cache warmed"]);
    }

    /// A Python traceback a container wrote to Loki one line at a time, newest first as Loki
    /// returns it, with the lines of a second run an hour earlier.
    #[test]
    fn a_traceback_written_line_by_line_is_one_occurrence_of_one_kind() {
        let run = |seconds_before_now: i64| {
            [
                "Exception while exporting Span.",
                "Traceback (most recent call last):",
                "  File \"/app/export.py\", line 155, in _export",
                "ConnectionError: refused",
            ]
            .iter()
            .enumerate()
            .rev()
            .map(|(i, line)| clients::loki::LogEntry {
                timestamp_ns: at_ns(seconds_before_now, i64::try_from(i).unwrap()),
                ..make_entry(&[("pod", "checks-1")], line)
            })
            .collect::<Vec<_>>()
        };
        let mut entries = run(60);
        entries.extend(run(3_660));

        let kinds = kinds_in(entries, "message");

        assert_eq!(kinds.len(), 1);
        assert_eq!(
            kinds[0].tally.name.text().expose(),
            "Exception while exporting Span."
        );
        assert_eq!(
            kinds[0].tally.count,
            domain::monitoring::logs::tally::OccurrenceCount::Exact(2)
        );
        assert_eq!(kinds[0].tally.examples.newest().line_count, 4);
        assert_eq!(kinds[0].origin, LogOrigin::Loki);
        assert_eq!(kinds[0].age, chrono::Duration::seconds(60));
    }

    /// A bracket inside a line, such as an errno or a dictionary key in a frame, is not a
    /// structlog level, so the line stays part of its traceback.
    #[test]
    fn a_traceback_line_with_a_bracket_stays_in_its_traceback() {
        let entries: Vec<clients::loki::LogEntry> = [
            "Traceback (most recent call last):",
            "    x = d[\"k\"] + 1",
            "ConnectionRefusedError: [Errno 111] Connection refused",
        ]
        .iter()
        .enumerate()
        .rev()
        .map(|(i, line)| clients::loki::LogEntry {
            timestamp_ns: at_ns(60, i64::try_from(i).unwrap()),
            ..make_entry(&[("pod", "checks-1")], line)
        })
        .collect();

        let kinds = kinds_in(entries, "message");

        assert_eq!(kinds.len(), 1);
        assert_eq!(
            kinds[0].tally.name.text().expose(),
            "ConnectionRefusedError: [Errno 111] Connection refused"
        );
    }

    /// Loki computes `detected_level` for each line, so one container's traceback can carry
    /// several values of it; the lines are still one stream.
    #[test]
    fn lines_that_differ_only_in_their_detected_level_are_one_stream() {
        let entries: Vec<clients::loki::LogEntry> = [
            ("error", "Exception while exporting Span."),
            ("unknown", "Traceback (most recent call last):"),
        ]
        .iter()
        .enumerate()
        .rev()
        .map(|(i, (level, line))| clients::loki::LogEntry {
            timestamp_ns: at_ns(60, i64::try_from(i).unwrap()),
            ..make_entry(&[("pod", "checks-1"), ("detected_level", level)], line)
        })
        .collect();

        let kinds = kinds_in(entries, "message");

        assert_eq!(kinds.len(), 1);
        assert_eq!(kinds[0].tally.examples.newest().line_count, 2);
    }

    /// The alert's investigation finds its clone by this repo, so it must be
    /// the configured project's, whatever the project is called.
    #[test]
    fn a_kind_carries_its_environments_repo() {
        let kinds = kinds_in(vec![make_entry(&[], "boom")], "message");

        assert_eq!(kinds[0].repo, domain::RepoSlug::new("org", "myapp"));
    }

    #[rstest]
    #[case::configured_label_when_present(
        &[("message", "something broke"), ("app", "myapp")],
        "",
        "message",
        "something broke"
    )]
    #[case::custom_label_name(
        &[("msg", "custom field value"), ("app", "myapp")],
        "",
        "msg",
        "custom field value"
    )]
    #[case::field_from_a_json_line(
        &[("app", "myapp")],
        r#"{"message":"connection refused","level":"error","status":500}"#,
        "message",
        "connection refused"
    )]
    #[case::configured_field_from_a_json_line(
        &[("app", "myapp")],
        r#"{"event":"connection refused","level":"error"}"#,
        "event",
        "connection refused"
    )]
    #[case::text_after_the_level_bracket_in_structlog_console_format(
        &[("app", "myapp")],
        r#"pod_name="mypod" 2026-05-29 13:25:21 [warning  ] Error: connection refused   url="https://example.com""#,
        "message",
        r#"Error: connection refused   url="https://example.com""#
    )]
    #[case::raw_line_when_the_label_is_absent(
        &[("app", "myapp")],
        "raw log line content",
        "message",
        "raw log line content"
    )]
    fn a_kind_is_named_from_the_entry(
        #[case] labels: &[(&str, &str)],
        #[case] line: &str,
        #[case] message_field: &str,
        #[case] expected: &str,
    ) {
        let kinds = kinds_in(vec![make_entry(labels, line)], message_field);
        assert_eq!(kinds[0].tally.name.text().expose(), expected);
    }

    /// The unbounded form of the check, which the property test compares the bounded one with: it
    /// searches the rest of the line for the closing bracket after every `[`.
    fn after_structlog_level_unbounded(line: &str) -> Option<&str> {
        line.match_indices('[').find_map(|(open, _)| {
            let rest = line.get(open + 1..)?;
            let (inside, after) = rest.split_once("] ")?;
            let level = inside.trim_end();
            let is_level = STRUCTLOG_LEVELS.contains(&level);
            let message = after.trim_start();
            (is_level && !message.is_empty()).then_some(message)
        })
    }

    #[test]
    fn a_level_bracket_after_another_bracket_is_found() {
        assert_eq!(
            after_structlog_level("[2026-12-18 09:00:00] [error    ] refused"),
            Some("refused")
        );
    }

    #[test]
    fn a_line_made_of_brackets_is_checked_in_time_linear_in_its_length() {
        let line = "[".repeat(64 * 1024);
        let started = std::time::Instant::now();

        assert_eq!(after_structlog_level(&line), None);
        assert!(
            started.elapsed() < std::time::Duration::from_secs(1),
            "took {:?}",
            started.elapsed()
        );
    }

    proptest::proptest! {
        /// Lines built from words, brackets, levels and padding, so level brackets, near misses
        /// and stray brackets fall in every order.
        #[test]
        fn the_bounded_check_finds_what_the_unbounded_one_did(
            parts in proptest::collection::vec(
                proptest::prop_oneof![
                    proptest::sample::select(STRUCTLOG_LEVELS.to_vec()).prop_map(str::to_string),
                    proptest::sample::select(vec!["[", "]", "] ", " ", "Errno 111", "d[\"k\"]", "msg"])
                        .prop_map(str::to_string),
                    (0_usize..12).prop_map(|n| " ".repeat(n)),
                ],
                0..20,
            ),
        ) {
            let line = parts.concat();
            let fits = line.match_indices('[').all(|(open, _)| {
                line[open + 1..]
                    .find("] ")
                    .is_none_or(|close| close <= MAX_LEVEL_BRACKET_WIDTH)
            });
            proptest::prop_assume!(fits);
            proptest::prop_assert_eq!(
                after_structlog_level(&line),
                after_structlog_level_unbounded(&line)
            );
        }
    }

    #[test]
    fn grafana_url_none_when_no_grafana_base() {
        assert_eq!(grafana_explore_url(None, "my query", "1h"), "");
    }

    #[test]
    fn grafana_url_encodes_query_and_lookback() {
        let url = grafana_explore_url(
            Some("https://grafana.example.com"),
            r#"{app="myapp"} | json | severity = "error""#,
            "1h",
        );
        assert!(url.starts_with("https://grafana.example.com/explore?orgId=1&left="));
        assert!(url.contains("%22datasource%22"));
        assert!(url.contains("now-1h"));
    }

    #[test]
    fn percent_encode_passes_through_unreserved_chars() {
        assert_eq!(percent_encode("abc-._~"), "abc-._~");
    }

    #[test]
    fn percent_encode_encodes_special_chars() {
        let encoded = percent_encode("{\"key\":\"val\"}");
        assert_eq!(encoded, "%7B%22key%22%3A%22val%22%7D");
    }
}
