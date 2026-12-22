//! Fetching the lines GKE logs apart from a traceback, so each occurrence names its exception.

use std::collections::HashMap;

use chrono::{DateTime, Utc};
use clients::gcp::{GcpRead, LogEntry};
use domain::monitoring::logs::entries::{Coverage, LogLine, StreamKey};
use domain::monitoring::logs::exception_lines::{rejoin, ExceptionLines, MissingReason};
use domain::monitoring::logs::occurrences::Occurrence;

/// The most occurrences one query fetches detached lines for in a pass.
///
/// Every window is a clause in one filter, and GCP accepts at most 20,000 characters in a filter
/// (<https://cloud.google.com/logging/quotas>). A clause at Kubernetes' longest pod and container
/// names is under 480 characters, so 40 fit.
pub const MAX_WINDOWS: usize = 40;

/// The container an occurrence was written by, and when, which is where its detached lines are.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Window {
    pod: String,
    container: String,
    from: DateTime<Utc>,
    to: DateTime<Utc>,
}

/// Where to look for an occurrence's detached lines, or why it cannot have them.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Lookup {
    /// The occurrence holds every line it needs.
    NotNeeded,
    /// Its detached lines are in this window.
    In(Window),
    /// It lacks its exception line and hub cannot fetch it, for this reason.
    Unavailable(MissingReason),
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

/// Where to look for each occurrence's detached lines, one lookup for each, in the same order.
/// The newest occurrences get the windows when more need one than a read can take.
///
/// # Panics
/// Panics if more than [`MAX_WINDOWS`] windows are planned, which only a bug here can cause.
pub(crate) fn lookups(
    occurrences: &[Occurrence],
    containers: &HashMap<StreamKey, (String, String)>,
) -> Vec<Lookup> {
    let mut newest_first: Vec<(usize, &Occurrence)> = occurrences.iter().enumerate().collect();
    newest_first.sort_by_key(|(_, occurrence)| std::cmp::Reverse(occurrence.first_at));
    let mut windows = 0;
    let mut planned: Vec<(usize, Lookup)> = newest_first
        .into_iter()
        .map(|(i, occurrence)| {
            let lookup = if !occurrence.lacks_exception_line() {
                Lookup::NotNeeded
            } else if let Some((pod, container)) = containers.get(&occurrence.stream) {
                if windows == MAX_WINDOWS {
                    Lookup::Unavailable(MissingReason::OverWindowLimit { max: MAX_WINDOWS })
                } else {
                    windows += 1;
                    Lookup::In(Window {
                        pod: pod.clone(),
                        container: container.clone(),
                        from: occurrence.first_at,
                        to: occurrence.last_at,
                    })
                }
            } else {
                Lookup::Unavailable(MissingReason::NotGkeContainer)
            };
            (i, lookup)
        })
        .collect();
    planned.sort_by_key(|(i, _)| *i);
    let lookups: Vec<Lookup> = planned.into_iter().map(|(_, lookup)| lookup).collect();
    assert_eq!(
        lookups.len(),
        occurrences.len(),
        "one lookup for each occurrence"
    );
    assert!(
        lookups
            .iter()
            .filter(|l| matches!(l, Lookup::In(_)))
            .count()
            <= MAX_WINDOWS,
        "a read plans at most {MAX_WINDOWS} windows"
    );
    lookups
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

/// `occurrences` with each one that lacked its exception line rebuilt from `fetched`, or marked
/// unavailable with the reason. `lookups` holds one lookup for each occurrence, in order, and
/// `fetched` is None when the read for detached lines failed.
///
/// # Panics
/// Panics if `lookups` does not hold one lookup for each occurrence, which only a bug in the
/// caller can cause.
pub(crate) fn with_detached_lines(
    occurrences: Vec<Occurrence>,
    lookups: Vec<Lookup>,
    fetched: Option<&GcpRead>,
    to_line: impl Fn(&LogEntry) -> LogLine,
) -> Vec<Occurrence> {
    assert_eq!(
        occurrences.len(),
        lookups.len(),
        "one lookup for each occurrence"
    );
    occurrences
        .into_iter()
        .zip(lookups)
        .map(|(occurrence, lookup)| rebuilt(occurrence, lookup, fetched, &to_line))
        .collect()
}

/// What one occurrence becomes once its lookup and the read for detached lines are known.
/// `fetched` is None when that read failed.
fn rebuilt(
    occurrence: Occurrence,
    lookup: Lookup,
    fetched: Option<&GcpRead>,
    to_line: &impl Fn(&LogEntry) -> LogLine,
) -> Occurrence {
    let unavailable = |reason: MissingReason| Occurrence {
        exception_lines: ExceptionLines::Unavailable { reason },
        ..occurrence.clone()
    };
    let window = match (lookup, fetched) {
        (Lookup::NotNeeded, _) => return occurrence,
        (Lookup::Unavailable(reason), _) => return unavailable(reason),
        (Lookup::In(_), None) => return unavailable(MissingReason::ReadFailed),
        (Lookup::In(window), Some(read)) => (window, read),
    };
    let (window, read) = window;
    if let Coverage::Capped { oldest_read } = read.coverage {
        if oldest_read >= window.from {
            return unavailable(MissingReason::ReadCapped);
        }
    }
    let in_window = |entry: &&LogEntry| {
        entry.resource_labels.get("pod_name") == Some(&window.pod)
            && entry.resource_labels.get("container_name") == Some(&window.container)
            && entry.timestamp >= window.from
            && entry.timestamp <= window.to
    };
    let (own, detached): (Vec<&LogEntry>, Vec<&LogEntry>) = read
        .entries
        .iter()
        .filter(in_window)
        .partition(|entry| StreamKey::new(entry.stream.clone()) == occurrence.stream);
    if own.is_empty() {
        return unavailable(MissingReason::OwnLinesNotInRead);
    }
    let detached: Vec<LogLine> = detached
        .into_iter()
        .filter(|entry| entry.severity.is_none())
        .map(to_line)
        .collect();
    let rejoined = rejoin(
        &occurrence,
        own.into_iter().map(to_line).collect(),
        detached,
    );
    if rejoined.lacks_exception_line() {
        return unavailable(MissingReason::ExceptionNotInRead);
    }
    rejoined
}

#[cfg(test)]
mod tests {
    use super::*;
    use domain::monitoring::logs::entries::LineBody;
    use domain::monitoring::logs::kinds::KindName;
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

    fn occurrences_in(read: &GcpRead) -> Vec<Occurrence> {
        domain::monitoring::logs::occurrences::assemble(read.entries.iter().map(to_line).collect())
    }

    fn text_of(occurrence: &Occurrence) -> String {
        occurrence
            .lines
            .iter()
            .map(UntrustedText::expose)
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// A real hourly run: its stderr entries carry a severity, and the lines naming each exception
    /// were logged apart with none. Copied from GCP, with its project, namespace, workload and entry ids renamed.
    #[test]
    fn an_occurrence_missing_its_exception_lines_gets_them_from_the_detached_log() {
        let filtered = filtered_read();
        let occurrences = occurrences_in(&filtered);
        assert!(!text_of(&occurrences[0]).contains("MaxRetryError"));
        let lookups = lookups(&occurrences, &containers_by_stream(&filtered.entries));

        let all = read(ALL_LOGS);
        let occurrences = with_detached_lines(occurrences, lookups, Some(&all), to_line);

        assert_eq!(occurrences[0].exception_lines, ExceptionLines::Fetched);
        assert!(text_of(&occurrences[0]).contains("urllib3.exceptions.MaxRetryError"));
        assert!(text_of(&occurrences[0]).contains("ConnectionRefusedError"));
        assert_eq!(occurrences[0].line_count, 76);
        assert_eq!(
            KindName::of(&occurrences[0]).text().expose(),
            "Exception while exporting Span."
        );
    }

    #[test]
    fn a_failed_read_keeps_the_occurrence_and_says_why_its_exception_lines_are_missing() {
        let filtered = filtered_read();
        let occurrences = occurrences_in(&filtered);
        let lookups = lookups(&occurrences, &containers_by_stream(&filtered.entries));

        let occurrences = with_detached_lines(occurrences, lookups, None, to_line);

        assert_eq!(
            occurrences[0].exception_lines,
            ExceptionLines::Unavailable {
                reason: MissingReason::ReadFailed
            }
        );
    }

    #[test]
    fn the_filter_reads_each_occurrences_container_for_the_time_it_was_written() {
        let filtered = filtered_read();
        let lookups = lookups(
            &occurrences_in(&filtered),
            &containers_by_stream(&filtered.entries),
        );

        assert_eq!(
            filter(&lookups).as_deref(),
            Some(
                "resource.type=\"k8s_container\" AND ((resource.labels.pod_name=\"example-cronjob-29958840-abcde\" \
                 AND resource.labels.container_name=\"example-cronjob\" \
                 AND timestamp>=\"2026-12-17T18:00:01.887177279Z\" \
                 AND timestamp<=\"2026-12-17T18:00:01.887821128Z\"))"
            )
        );
    }

    /// One GKE entry as JSON: a stderr line with a severity, or a detached one without.
    fn gke_entry(at: &str, text: &str, detached: bool) -> serde_json::Value {
        let mut entry = serde_json::json!({
            "timestamp": at,
            "textPayload": text,
            "logName": if detached {
                "projects/example-prod/logs/kube_shop_job-1_job"
            } else {
                "projects/example-prod/logs/stderr"
            },
            "resource": {"type": "k8s_container", "labels": {
                "project_id": "example-prod", "namespace_name": "shop",
                "container_name": "job", "pod_name": "job-1"
            }},
        });
        if !detached {
            entry["severity"] = serde_json::json!("ERROR");
        }
        entry
    }

    /// Two uncaught crashes an hour apart, each a traceback line on stderr whose frames and
    /// exception line were logged apart.
    fn two_crashes() -> (GcpRead, GcpRead) {
        let crash = |at: &str, exception: &str| {
            vec![
                gke_entry(at, "Traceback (most recent call last):", false),
                gke_entry(at, "  File \"job.py\", line 3, in main", true),
                gke_entry(at, exception, true),
            ]
        };
        let all: Vec<serde_json::Value> = [
            crash("2026-12-17T19:00:00.000001Z", "KeyError: 'region'"),
            crash("2026-12-17T18:00:00.000001Z", "ValueError: bad input"),
        ]
        .concat();
        let filtered: Vec<&serde_json::Value> =
            all.iter().filter(|e| e.get("severity").is_some()).collect();
        (
            read(&serde_json::to_string(&filtered).unwrap()),
            read(&serde_json::to_string(&all).unwrap()),
        )
    }

    #[test]
    fn crashes_whose_exception_lines_were_logged_apart_are_named_and_counted_apart() {
        let (filtered, all) = two_crashes();
        let occurrences = occurrences_in(&filtered);
        let lookups = lookups(&occurrences, &containers_by_stream(&filtered.entries));
        let occurrences = with_detached_lines(occurrences, lookups, Some(&all), to_line);

        let kinds = domain::monitoring::logs::tally::tally(occurrences, filtered.coverage);

        let mut names: Vec<&str> = kinds.iter().map(|k| k.name.text().expose()).collect();
        names.sort_unstable();
        assert_eq!(names, vec!["KeyError: 'region'", "ValueError: bad input"]);
    }

    #[test]
    fn only_the_occurrence_that_lacks_its_exception_line_is_rebuilt() {
        let (filtered, all) = two_crashes();
        let whole = Occurrence {
            exception_lines: ExceptionLines::InRead,
            final_exception_line: Some(UntrustedText::new("OSError: disk full")),
            ..occurrences_in(&filtered)[0].clone()
        };
        let mut occurrences = vec![whole.clone()];
        occurrences.extend(occurrences_in(&filtered));
        let lookups = lookups(&occurrences, &containers_by_stream(&filtered.entries));

        let rebuilt = with_detached_lines(occurrences, lookups, Some(&all), to_line);

        assert_eq!(rebuilt[0], whole);
        assert!(rebuilt[1..]
            .iter()
            .all(|o| o.exception_lines == ExceptionLines::Fetched));
    }

    #[test]
    fn windows_beyond_the_limit_go_to_the_newest_occurrences_and_the_rest_say_why() {
        let containers = HashMap::from([(
            StreamKey::new("pod"),
            ("job-1".to_string(), "job".to_string()),
        )]);
        let occurrences: Vec<Occurrence> = (0..=MAX_WINDOWS)
            .map(|minute| {
                let at = DateTime::from_timestamp(
                    1_800_000_000 + 60 * i64::try_from(minute).unwrap(),
                    0,
                )
                .unwrap();
                domain::monitoring::logs::occurrences::assemble(vec![LogLine {
                    at,
                    stream: StreamKey::new("pod"),
                    body: LineBody::Text(UntrustedText::new("Traceback (most recent call last):")),
                }])
                .remove(0)
            })
            .collect();

        let lookups = lookups(&occurrences, &containers);

        assert_eq!(
            lookups[0],
            Lookup::Unavailable(MissingReason::OverWindowLimit { max: MAX_WINDOWS })
        );
        assert!(lookups[1..].iter().all(|l| matches!(l, Lookup::In(_))));
        assert_eq!(
            filter(&lookups).unwrap().matches(" OR ").count(),
            MAX_WINDOWS - 1
        );
    }

    #[test]
    fn a_filter_of_every_window_at_the_longest_names_fits_gcps_limit() {
        let window = Window {
            pod: "p".repeat(253),
            container: "c".repeat(63),
            from: DateTime::from_timestamp(1_800_000_000, 123_456_789).unwrap(),
            to: DateTime::from_timestamp(1_800_000_000, 987_654_321).unwrap(),
        };
        let lookups: Vec<Lookup> = (0..MAX_WINDOWS)
            .map(|_| Lookup::In(window.clone()))
            .collect();

        assert!(filter(&lookups).unwrap().len() < 20_000);
    }

    /// The filtered read's one occurrence, its lookup, and the full read of its container.
    fn one_lookup() -> (Vec<Occurrence>, Vec<Lookup>, GcpRead) {
        let filtered = filtered_read();
        let occurrences = occurrences_in(&filtered);
        let lookups = lookups(&occurrences, &containers_by_stream(&filtered.entries));
        (occurrences, lookups, read(ALL_LOGS))
    }

    #[rstest::rstest]
    #[case::capped_after_it_started(0, true)]
    #[case::capped_exactly_at_its_start(1, true)]
    #[case::capped_before_it_started(2, false)]
    fn a_read_capped_at_or_after_an_occurrences_start_cannot_rebuild_it(
        #[case] case: usize,
        #[case] capped: bool,
    ) {
        let (occurrences, lookups, all) = one_lookup();
        let start = occurrences[0].first_at;
        let oldest_read = [
            start + chrono::Duration::microseconds(1),
            start,
            start - chrono::Duration::seconds(1),
        ][case];
        let read = GcpRead {
            coverage: Coverage::Capped { oldest_read },
            ..all
        };

        let rebuilt = with_detached_lines(occurrences, lookups, Some(&read), to_line);

        assert_eq!(
            rebuilt[0].exception_lines
                == ExceptionLines::Unavailable {
                    reason: MissingReason::ReadCapped
                },
            capped
        );
    }

    #[test]
    fn a_read_holding_only_other_times_of_its_container_does_not_rebuild_it() {
        let (occurrences, lookups, all) = one_lookup();
        let original_lines = occurrences[0].lines.clone();
        let start = occurrences[0].first_at;
        let elsewhere = GcpRead {
            entries: all
                .entries
                .into_iter()
                .map(|entry| LogEntry {
                    timestamp: start - chrono::Duration::minutes(10),
                    ..entry
                })
                .collect(),
            ..all
        };

        let rebuilt = with_detached_lines(occurrences, lookups, Some(&elsewhere), to_line);

        assert_eq!(
            rebuilt[0].exception_lines,
            ExceptionLines::Unavailable {
                reason: MissingReason::OwnLinesNotInRead
            }
        );
        assert_eq!(rebuilt[0].lines, original_lines);
    }

    #[test]
    fn detached_frames_without_the_exception_line_keep_the_original_and_say_so() {
        let (occurrences, lookups, all) = one_lookup();
        let original = occurrences[0].clone();
        let without_exception = GcpRead {
            entries: all
                .entries
                .into_iter()
                .filter(|entry| {
                    entry.severity.is_some()
                        || entry.text_payload.as_deref().is_some_and(|text| {
                            text.lines().all(|line| {
                                line.is_empty() || line.starts_with(char::is_whitespace)
                            })
                        })
                })
                .collect(),
            ..all
        };

        let rebuilt = with_detached_lines(occurrences, lookups, Some(&without_exception), to_line);

        assert_eq!(
            rebuilt[0],
            Occurrence {
                exception_lines: ExceptionLines::Unavailable {
                    reason: MissingReason::ExceptionNotInRead
                },
                ..original
            }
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
    fn an_occurrence_from_a_log_that_is_not_a_gke_container_cannot_have_them() {
        let filtered = filtered_read();

        assert_eq!(
            lookups(&occurrences_in(&filtered), &HashMap::new()),
            vec![Lookup::Unavailable(MissingReason::NotGkeContainer)]
        );
    }

    #[test]
    fn nothing_is_read_when_no_example_needs_it() {
        assert_eq!(filter(&[Lookup::NotNeeded]), None);
    }
}
