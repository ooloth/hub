//! Fetching the lines GKE logs apart from a traceback, so each example names its exception.

use std::collections::HashMap;

use chrono::{DateTime, Utc};
use clients::gcp::{GcpRead, LogEntry};
use domain::monitoring::error_kind::LogErrorKind;
use domain::monitoring::logs::entries::{LogLine, StreamKey};
use domain::monitoring::logs::exception_lines::{rejoin, ExceptionLines};
use domain::monitoring::logs::occurrences::Occurrence;

/// The most examples one query fetches detached lines for in a pass.
///
/// It bounds the extra read: each example is one clause of about 250 characters in a single
/// filter, so 20 make about 5,000, well inside the 20,000 characters GCP accepts in a filter.
pub const MAX_WINDOWS: usize = 20;

/// The container an example was written by, and when, which is where its detached lines are.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Window {
    pod: String,
    container: String,
    from: DateTime<Utc>,
    to: DateTime<Utc>,
}

/// Where to look for each example's detached lines, or why an example cannot have them.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Lookup {
    /// The example holds every line it needs.
    NotNeeded,
    /// Its detached lines are in this window.
    In(Window),
    /// It lacks its exception line and hub cannot fetch it, for this reason.
    Unavailable(String),
}

/// The pod and container that wrote to each stream, from the entries a query read.
pub(crate) fn containers_by_stream(entries: &[LogEntry]) -> HashMap<StreamKey, (String, String)> {
    entries
        .iter()
        .filter_map(|entry| {
            let pod = entry.resource_labels.get("pod_name")?;
            let container = entry.resource_labels.get("container_name")?;
            Some((
                StreamKey::new(entry.stream.clone()),
                (pod.clone(), container.clone()),
            ))
        })
        .collect()
}

/// Where to look for each example's detached lines, in the order `kinds` holds the examples.
pub(crate) fn lookups(
    kinds: &[LogErrorKind],
    containers: &HashMap<StreamKey, (String, String)>,
) -> Vec<Lookup> {
    let mut windows = 0;
    kinds
        .iter()
        .flat_map(|kind| kind.tally.examples.all())
        .map(|example| {
            if !example.lacks_exception_line() {
                return Lookup::NotNeeded;
            }
            let Some((pod, container)) = containers.get(&example.stream) else {
                return Lookup::Unavailable(
                    "hub fetches the lines naming an exception only for GKE container logs"
                        .to_string(),
                );
            };
            if windows == MAX_WINDOWS {
                return Lookup::Unavailable(format!(
                    "hub fetches them for at most {MAX_WINDOWS} examples a query each pass"
                ));
            }
            windows += 1;
            Lookup::In(Window {
                pod: pod.clone(),
                container: container.clone(),
                from: example.first_at,
                to: example.last_at,
            })
        })
        .collect()
}

/// The filter that reads every window in `lookups` at once, or nothing when none needs reading.
pub(crate) fn filter(lookups: &[Lookup]) -> Option<String> {
    let clauses: Vec<String> =
        lookups
            .iter()
            .filter_map(|lookup| match lookup {
                Lookup::In(window) => {
                    Some(format!(
                "(resource.labels.pod_name=\"{}\" AND resource.labels.container_name=\"{}\" \
                 AND timestamp>=\"{}\" AND timestamp<=\"{}\")",
                quoted(&window.pod),
                quoted(&window.container),
                window.from.to_rfc3339_opts(chrono::SecondsFormat::Nanos, true),
                window.to.to_rfc3339_opts(chrono::SecondsFormat::Nanos, true),
            ))
                }
                Lookup::NotNeeded | Lookup::Unavailable(_) => None,
            })
            .collect();
    if clauses.is_empty() {
        return None;
    }
    Some(format!(
        "resource.type=\"k8s_container\" AND ({})",
        clauses.join(" OR ")
    ))
}

/// A label value as a quoted string in a Logging filter. The value comes from the logs, so a quote
/// or backslash in it stays part of the value rather than ending the string.
fn quoted(value: &str) -> String {
    value.replace('\\', "\\\\").replace('"', "\\\"")
}

/// `kinds` with each example that lacked its exception line rebuilt from `fetched`, or marked
/// unavailable with the reason.
pub(crate) fn with_detached_lines(
    kinds: Vec<LogErrorKind>,
    lookups: Vec<Lookup>,
    fetched: &Result<GcpRead, String>,
    to_line: impl Fn(&LogEntry) -> LogLine,
) -> Vec<LogErrorKind> {
    let mut lookups = lookups.into_iter();
    kinds
        .into_iter()
        .map(|kind| {
            let examples = kind.tally.examples.map(|example| {
                let lookup = lookups.next().unwrap_or(Lookup::NotNeeded);
                rebuilt(example, lookup, fetched, &to_line)
            });
            LogErrorKind {
                tally: domain::monitoring::logs::tally::KindTally {
                    examples,
                    ..kind.tally
                },
                ..kind
            }
        })
        .collect()
}

fn rebuilt(
    example: Occurrence,
    lookup: Lookup,
    fetched: &Result<GcpRead, String>,
    to_line: &impl Fn(&LogEntry) -> LogLine,
) -> Occurrence {
    let unavailable = |reason: String| Occurrence {
        exception_lines: ExceptionLines::Unavailable { reason },
        ..example.clone()
    };
    match (lookup, fetched) {
        (Lookup::NotNeeded, _) => example,
        (Lookup::Unavailable(reason), _) => unavailable(reason),
        (Lookup::In(_), Err(error)) => unavailable(format!("the read for them failed: {error}")),
        (Lookup::In(window), Ok(read)) => {
            let in_container = |entry: &&LogEntry| {
                entry.resource_labels.get("pod_name") == Some(&window.pod)
                    && entry.resource_labels.get("container_name") == Some(&window.container)
            };
            let own: Vec<LogLine> = read
                .entries
                .iter()
                .filter(in_container)
                .filter(|entry| StreamKey::new(entry.stream.clone()) == example.stream)
                .map(to_line)
                .collect();
            let detached: Vec<LogLine> = read
                .entries
                .iter()
                .filter(in_container)
                .filter(|entry| entry.severity.is_none())
                .filter(|entry| StreamKey::new(entry.stream.clone()) != example.stream)
                .map(to_line)
                .collect();
            match (own.is_empty(), detached.is_empty()) {
                (true, _) => {
                    unavailable("the read for them found none of its own lines".to_string())
                }
                (false, true) => unavailable("the read for them found none".to_string()),
                (false, false) => rejoin(&example, own, detached),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use domain::monitoring::logs::entries::LineBody;
    use domain::UntrustedText;

    const ALL_LOGS: &str = include_str!("fixtures/gcp_traceback_run_all_logs.json");

    fn read(json: &str) -> GcpRead {
        clients::gcp::parse_output(json, 10_000).unwrap()
    }

    /// The run as a severity filter reads it: only the entries that carry a severity.
    fn filtered_read() -> GcpRead {
        let all: Vec<serde_json::Value> = serde_json::from_str(ALL_LOGS).unwrap();
        let with_severity: Vec<&serde_json::Value> =
            all.iter().filter(|e| e.get("severity").is_some()).collect();
        read(&serde_json::to_string(&with_severity).unwrap())
    }

    fn to_line(entry: &LogEntry) -> LogLine {
        LogLine {
            at: entry.timestamp,
            stream: StreamKey::new(entry.stream.clone()),
            body: LineBody::Text(UntrustedText::new(
                entry.text_payload.clone().unwrap_or_default(),
            )),
        }
    }

    fn kinds_in(read: &GcpRead) -> Vec<LogErrorKind> {
        let lines: Vec<LogLine> = read.entries.iter().map(to_line).collect();
        let tally = domain::monitoring::logs::tally::tally(
            domain::monitoring::logs::occurrences::assemble(lines),
            read.coverage,
        );
        tally
            .into_iter()
            .map(|tally| LogErrorKind {
                origin: domain::monitoring::error_kind::LogOrigin::Gcp {
                    gcp_project: "example-prod".to_string(),
                },
                title: "checks".to_string(),
                project: "shop".to_string(),
                repo: domain::RepoSlug::new("org", "shop"),
                env: "prod".to_string(),
                lookback: "6h".to_string(),
                url: String::new(),
                urgency: domain::Urgency::High,
                age: chrono::Duration::zero(),
                tally,
                coverage: read.coverage,
            })
            .collect()
    }

    fn example_text(kind: &LogErrorKind) -> String {
        kind.tally
            .examples
            .newest()
            .lines
            .iter()
            .map(UntrustedText::expose)
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// A real hourly run: its stderr entries carry a severity, and the lines naming each exception
    /// were logged apart with none. Copied from GCP, with its project, namespace and pod renamed.
    #[test]
    fn an_example_missing_its_exception_lines_gets_them_from_the_detached_log() {
        let filtered = filtered_read();
        let kinds = kinds_in(&filtered);
        assert!(!example_text(&kinds[0]).contains("MaxRetryError"));
        let lookups = lookups(&kinds, &containers_by_stream(&filtered.entries));

        let kinds = with_detached_lines(kinds, lookups, &Ok(read(ALL_LOGS)), to_line);

        let example = kinds[0].tally.examples.newest();
        assert_eq!(example.exception_lines, ExceptionLines::Fetched);
        assert!(example_text(&kinds[0]).contains("urllib3.exceptions.MaxRetryError"));
        assert!(example_text(&kinds[0]).contains("ConnectionRefusedError"));
        assert_eq!(example.line_count, 76);
        assert_eq!(
            kinds[0].tally.name.text().expose(),
            "Exception while exporting Span."
        );
    }

    #[test]
    fn a_failed_read_keeps_the_kind_and_says_why_its_exception_lines_are_missing() {
        let filtered = filtered_read();
        let kinds = kinds_in(&filtered);
        let count = kinds[0].tally.count;
        let lookups = lookups(&kinds, &containers_by_stream(&filtered.entries));

        let kinds = with_detached_lines(
            kinds,
            lookups,
            &Err("gcloud exited with status 1".to_string()),
            to_line,
        );

        assert_eq!(kinds[0].tally.count, count);
        assert_eq!(
            kinds[0].tally.examples.newest().exception_lines,
            ExceptionLines::Unavailable {
                reason: "the read for them failed: gcloud exited with status 1".to_string()
            }
        );
    }

    #[test]
    fn the_filter_reads_each_examples_container_for_the_time_it_was_written() {
        let filtered = filtered_read();
        let kinds = kinds_in(&filtered);
        let lookups = lookups(&kinds, &containers_by_stream(&filtered.entries));

        assert_eq!(
            filter(&lookups).as_deref(),
            Some(
                "resource.type=\"k8s_container\" AND ((resource.labels.pod_name=\"checks-cronjob-29958840-abcde\" \
                 AND resource.labels.container_name=\"checks-cronjob\" \
                 AND timestamp>=\"2026-12-17T18:00:01.887177279Z\" \
                 AND timestamp<=\"2026-12-17T18:00:01.887821128Z\"))"
            )
        );
    }

    #[test]
    fn a_quote_in_a_label_stays_inside_its_string() {
        let window = Window {
            pod: "a\" OR \"b".to_string(),
            container: "c\\".to_string(),
            from: DateTime::from_timestamp(0, 0).unwrap(),
            to: DateTime::from_timestamp(0, 0).unwrap(),
        };

        let text = filter(&[Lookup::In(window)]).unwrap();

        assert!(text.contains(r#"pod_name="a\" OR \"b""#), "{text}");
        assert!(text.contains(r#"container_name="c\\""#), "{text}");
    }

    #[test]
    fn an_example_from_a_log_that_is_not_a_gke_container_cannot_have_them() {
        let filtered = filtered_read();
        let kinds = kinds_in(&filtered);

        assert_eq!(
            lookups(&kinds, &HashMap::new()),
            vec![Lookup::Unavailable(
                "hub fetches the lines naming an exception only for GKE container logs".to_string()
            )]
        );
    }

    #[test]
    fn nothing_is_read_when_no_example_needs_it() {
        assert_eq!(filter(&[Lookup::NotNeeded]), None);
    }
}
