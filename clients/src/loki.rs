use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use domain::monitoring::logs::entries::Coverage;
use serde::Deserialize;
use std::collections::{BTreeMap, HashMap};

#[derive(Deserialize)]
struct QueryRangeResponse {
    data: QueryRangeData,
}

#[derive(Deserialize)]
struct QueryRangeData {
    result: Vec<Stream>,
}

#[derive(Deserialize)]
struct Stream {
    stream: HashMap<String, String>,
    values: Vec<(String, String)>,
}

/// A single log entry returned by the Loki API.
#[derive(Debug, PartialEq, Eq)]
pub struct LogEntry {
    /// Unix timestamp in nanoseconds.
    pub timestamp_ns: i64,
    /// Raw log line text.
    pub line: String,
    /// Stream labels attached to this entry.
    pub labels: HashMap<String, String>,
}

impl LogEntry {
    /// The stream the entry was written to: its labels, sorted, so every line one stream wrote
    /// has the same key. `detected_level` is left out, because Loki works it out for each line,
    /// so lines one container wrote together can carry different values of it.
    #[must_use]
    pub fn stream(&self) -> String {
        let sorted: BTreeMap<&String, &String> = self
            .labels
            .iter()
            .filter(|(key, _)| key.as_str() != "detected_level")
            .collect();
        sorted
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join(",")
    }
}

/// What one Loki query returned.
#[derive(Debug)]
pub struct LokiRead {
    /// The entries read, newest first, at most the cap the read was given.
    pub entries: Vec<LogEntry>,
    /// Whether they are every entry the query matched in its lookback.
    pub coverage: Coverage,
}

/// The most lines Loki returns for one request, which its server refuses to raise
/// (`max_entries_limit_per_query`, seen refusing 6,000 on 2026-12-17).
pub const PAGE_LIMIT: usize = 5_000;

/// Reads at most `cap` of the newest entries `query` matches in `lookback`, a page at a time.
///
/// Each page after the first ends at the oldest time the one before it reached. Loki includes
/// that time again, so the lines at it that were already read are dropped.
///
/// # Errors
/// Returns an error if the Loki API is unreachable, returns a non-2xx response,
/// if `lookback` is not a valid duration string (e.g. "1h", "30m"), or if the
/// response contains unparseable timestamps.
///
/// # Panics
/// Panics if the read asks for more pages than its cap needs, which only a bug here can cause.
pub async fn read(
    endpoint: &str,
    token: Option<&str>,
    query: &str,
    lookback: &str,
    cap: usize,
) -> Result<LokiRead> {
    let duration = humantime::parse_duration(lookback)
        .with_context(|| format!("invalid lookback: {lookback}"))?;
    let now_ns = Utc::now()
        .timestamp_nanos_opt()
        .context("system clock out of range")?;
    let lookback_ns = i64::try_from(duration.as_nanos()).unwrap_or(i64::MAX);
    let start_ns = now_ns.saturating_sub(lookback_ns);

    let max_pages = cap / PAGE_LIMIT + 2;
    let mut pages = 0;
    let mut paging = Paging::new(now_ns, cap);
    loop {
        pages += 1;
        assert!(
            pages <= max_pages,
            "a read of {cap} lines takes at most {max_pages} pages"
        );
        let page = page(endpoint, token, query, start_ns, paging.end_ns).await?;
        match paging.add(page) {
            Next::Page => {}
            Next::Done => return Ok(paging.into_read()),
        }
    }
}

/// One request for the newest `PAGE_LIMIT` lines between `start_ns` and `end_ns`, both included.
async fn page(
    endpoint: &str,
    token: Option<&str>,
    query: &str,
    start_ns: i64,
    end_ns: i64,
) -> Result<Vec<LogEntry>> {
    let mut request = reqwest::Client::new()
        .get(format!("{endpoint}/loki/api/v1/query_range"))
        .query(&[
            ("query", query),
            ("start", &start_ns.to_string()),
            ("end", &end_ns.to_string()),
            ("limit", &PAGE_LIMIT.to_string()),
            ("direction", "BACKWARD"),
        ])
        .header("User-Agent", "hub-cli");

    if let Some(t) = token {
        request = request.bearer_auth(t);
    }

    let response: QueryRangeResponse = request
        .send()
        .await
        .context("failed to reach Loki API")?
        .error_for_status()
        .context("Loki API returned an error")?
        .json()
        .await
        .context("failed to parse Loki response")?;

    entries_from_response(response)
}

/// What to do after a page.
#[derive(Debug, PartialEq, Eq)]
enum Next {
    /// Ask for the page before it.
    Page,
    /// Stop: the read reached its cap or everything the query matched.
    Done,
}

/// A read part way through its pages.
#[derive(Debug)]
struct Paging {
    cap: usize,
    end_ns: i64,
    entries: Vec<LogEntry>,
    matched_more: bool,
}

impl Paging {
    const fn new(now_ns: i64, cap: usize) -> Self {
        Self {
            cap,
            end_ns: now_ns,
            entries: Vec::new(),
            matched_more: false,
        }
    }

    /// Adds a page, newest first, and says whether to ask for another.
    fn add(&mut self, page: Vec<LogEntry>) -> Next {
        let full = page.len() >= PAGE_LIMIT;
        let mut page = page;
        page.sort_by_key(|e| std::cmp::Reverse(e.timestamp_ns));
        let new: Vec<LogEntry> = page
            .into_iter()
            .filter(|e| {
                e.timestamp_ns != self.end_ns
                    || !self
                        .entries
                        .iter()
                        .rev()
                        .take_while(|seen| seen.timestamp_ns == self.end_ns)
                        .any(|seen| seen == e)
            })
            .collect();
        let made_progress = !new.is_empty();
        self.entries.extend(new);
        if self.entries.len() > self.cap {
            self.entries.truncate(self.cap);
            self.matched_more = true;
            return Next::Done;
        }
        match (full, made_progress) {
            (true, true) => {
                if let Some(oldest) = self.entries.last() {
                    self.end_ns = oldest.timestamp_ns;
                }
                Next::Page
            }
            // A full page of lines already read: more than a page share one time, and paging by
            // time cannot get past them.
            (true, false) => {
                self.matched_more = true;
                Next::Done
            }
            (false, _) => Next::Done,
        }
    }

    fn into_read(self) -> LokiRead {
        let oldest = self.entries.last().map(|e| e.timestamp_ns);
        let coverage = match (self.matched_more, oldest) {
            (true, Some(ns)) => Coverage::Capped {
                oldest_read: DateTime::from_timestamp_nanos(ns),
            },
            (true, None) | (false, _) => Coverage::Complete,
        };
        LokiRead {
            entries: self.entries,
            coverage,
        }
    }
}

fn entries_from_response(response: QueryRangeResponse) -> anyhow::Result<Vec<LogEntry>> {
    response
        .data
        .result
        .into_iter()
        .flat_map(|stream| {
            let labels = stream.stream;

            stream.values.into_iter().map(move |(ts, line)| {
                let timestamp_ns = ts
                    .parse()
                    .with_context(|| format!("unparseable Loki timestamp: {ts}"))?;

                Ok(LogEntry {
                    timestamp_ns,
                    line,
                    labels: labels.clone(),
                })
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use rstest::rstest;
    use wiremock::{matchers, Mock, MockServer, ResponseTemplate};

    use super::*;

    fn make_stream(labels: &[(&str, &str)], values: &[(&str, &str)]) -> Stream {
        Stream {
            stream: labels
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
            values: values
                .iter()
                .map(|(ts, line)| (ts.to_string(), line.to_string()))
                .collect(),
        }
    }

    fn make_response(streams: Vec<Stream>) -> QueryRangeResponse {
        QueryRangeResponse {
            data: QueryRangeData { result: streams },
        }
    }

    #[test]
    fn extracts_timestamp_line_and_labels() {
        let stream = make_stream(
            &[("app", "myapp"), ("env", "prod")],
            &[("1000000000", "error: something failed")],
        );
        let entries = entries_from_response(make_response(vec![stream])).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].timestamp_ns, 1_000_000_000);
        assert_eq!(entries[0].line, "error: something failed");
        assert_eq!(entries[0].labels.get("app"), Some(&"myapp".to_string()));
        assert_eq!(entries[0].labels.get("env"), Some(&"prod".to_string()));
    }

    #[test]
    fn returns_empty_for_no_streams() {
        assert_eq!(
            entries_from_response(make_response(vec![])).unwrap(),
            Vec::<LogEntry>::new()
        );
    }

    #[test]
    fn each_entry_carries_its_streams_labels() {
        let stream_a = make_stream(&[("app", "a")], &[("1", "line from a")]);
        let stream_b = make_stream(&[("app", "b")], &[("2", "line from b")]);
        let entries = entries_from_response(make_response(vec![stream_a, stream_b])).unwrap();
        assert_eq!(entries.len(), 2);
        let a = entries.iter().find(|e| e.line == "line from a").unwrap();
        let b = entries.iter().find(|e| e.line == "line from b").unwrap();
        assert_eq!(a.labels.get("app"), Some(&"a".to_string()));
        assert_eq!(b.labels.get("app"), Some(&"b".to_string()));
    }

    #[test]
    fn multiple_entries_in_one_stream_all_share_labels() {
        let stream = make_stream(&[("app", "myapp")], &[("1", "first"), ("2", "second")]);
        let entries = entries_from_response(make_response(vec![stream])).unwrap();
        assert_eq!(entries.len(), 2);
        assert!(entries
            .iter()
            .all(|e| e.labels.get("app") == Some(&"myapp".to_string())));
    }

    #[test]
    fn stream_with_no_labels_yields_empty_label_map() {
        let stream = make_stream(&[], &[("1", "unlabeled line")]);
        let entries = entries_from_response(make_response(vec![stream])).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].labels, HashMap::<String, String>::new());
    }

    #[rstest]
    #[case::not_a_number("not-a-number", "not-a-number")]
    #[case::empty("", "unparseable Loki timestamp")]
    #[case::overflow("99999999999999999999999", "99999999999999999999999")]
    fn an_unparseable_timestamp_is_an_error_naming_it(
        #[case] timestamp: &str,
        #[case] expected_in_error: &str,
    ) {
        let stream = make_stream(&[("app", "myapp")], &[(timestamp, "some log line")]);
        let err = entries_from_response(make_response(vec![stream])).unwrap_err();
        assert!(err.to_string().contains(expected_in_error), "{err}");
    }

    #[test]
    fn negative_timestamps_are_valid() {
        let stream = make_stream(&[("app", "myapp")], &[("-1000", "pre-epoch line")]);
        let entries = entries_from_response(make_response(vec![stream])).unwrap();
        assert_eq!(entries[0].timestamp_ns, -1000);
    }

    /// A Loki that answers every range query with no streams.
    async fn loki_with_no_entries() -> MockServer {
        let server = MockServer::start().await;
        Mock::given(matchers::method("GET"))
            .and(matchers::path("/loki/api/v1/query_range"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(serde_json::json!({ "data": { "result": [] } })),
            )
            .expect(1)
            .mount(&server)
            .await;
        server
    }

    #[rstest]
    #[case::hours("1h")]
    #[case::minutes("30m")]
    #[case::days("7d")]
    #[tokio::test]
    async fn a_valid_lookback_queries_loki(#[case] lookback: &str) {
        let server = loki_with_no_entries().await;

        let found = read(&server.uri(), None, r#"{app="myapp"}"#, lookback, 10)
            .await
            .unwrap();

        assert_eq!(found.entries, Vec::<LogEntry>::new());
        assert_eq!(found.coverage, Coverage::Complete);
    }

    #[tokio::test]
    async fn an_invalid_lookback_is_an_error_and_loki_is_not_asked() {
        let server = MockServer::start().await;
        Mock::given(matchers::any())
            .respond_with(ResponseTemplate::new(200))
            .expect(0)
            .mount(&server)
            .await;

        let err = read(
            &server.uri(),
            None,
            r#"{app="myapp"}"#,
            "not-a-duration",
            10,
        )
        .await
        .unwrap_err();

        assert!(
            format!("{err:#}").contains("invalid lookback: not-a-duration"),
            "{err:#}"
        );
    }

    fn entry(ns: i64, line: &str) -> LogEntry {
        LogEntry {
            timestamp_ns: ns,
            line: line.to_string(),
            labels: HashMap::new(),
        }
    }

    fn full_page(newest_ns: i64) -> Vec<LogEntry> {
        (0..PAGE_LIMIT)
            .map(|i| entry(newest_ns - i64::try_from(i).unwrap(), &format!("line {i}")))
            .collect()
    }

    #[test]
    fn a_short_page_is_everything_the_query_matched() {
        let mut paging = Paging::new(100, 10_000);

        assert_eq!(paging.add(vec![entry(9, "a"), entry(8, "b")]), Next::Done);
        assert_eq!(paging.into_read().coverage, Coverage::Complete);
    }

    #[test]
    fn a_full_page_asks_for_the_one_before_it_ending_at_its_oldest_line() {
        let mut paging = Paging::new(100_000, 10_000);

        assert_eq!(paging.add(full_page(99_999)), Next::Page);
        assert_eq!(
            paging.end_ns,
            99_999 - i64::try_from(PAGE_LIMIT).unwrap() + 1
        );
    }

    /// Loki includes the time a page ends at, so the next page repeats the lines at it.
    #[test]
    fn lines_repeated_at_a_pages_boundary_are_read_once() {
        let mut paging = Paging::new(100_000, 10_000);
        let _ = paging.add(full_page(99_999));
        let boundary = paging.end_ns;

        assert_eq!(
            paging.add(vec![
                entry(boundary, &format!("line {}", PAGE_LIMIT - 1)),
                entry(boundary - 1, "older")
            ]),
            Next::Done
        );
        let read = paging.into_read();
        assert_eq!(read.entries.len(), PAGE_LIMIT + 1);
        assert_eq!(read.coverage, Coverage::Complete);
    }

    #[test]
    fn a_read_stops_at_its_cap_and_says_how_far_back_it_reached() {
        let mut paging = Paging::new(100_000, PAGE_LIMIT - 1);

        assert_eq!(paging.add(full_page(99_999)), Next::Done);
        let read = paging.into_read();
        assert_eq!(read.entries.len(), PAGE_LIMIT - 1);
        assert_eq!(
            read.coverage,
            Coverage::Capped {
                oldest_read: DateTime::from_timestamp_nanos(
                    99_999 - i64::try_from(PAGE_LIMIT).unwrap() + 2
                )
            }
        );
    }

    #[test]
    fn a_full_page_of_lines_already_read_stops_as_capped() {
        let mut paging = Paging::new(100_000, 20_000);
        let same_time: Vec<LogEntry> = (0..PAGE_LIMIT)
            .map(|i| entry(7, &format!("l{i}")))
            .collect();
        let _ = paging.add(same_time);
        let again: Vec<LogEntry> = (0..PAGE_LIMIT)
            .map(|i| entry(7, &format!("l{i}")))
            .collect();

        assert_eq!(paging.add(again), Next::Done);
        assert!(matches!(
            paging.into_read().coverage,
            Coverage::Capped { .. }
        ));
    }

    /// A Loki holding one full page and one line more: the read asks for the page before the
    /// first, ending at the first page's oldest line, and reads that line once.
    #[tokio::test]
    async fn a_read_pages_back_from_the_oldest_line_it_reached() {
        const NEWEST: i64 = 1_700_000_000_000_000_000;
        let oldest_of_first = NEWEST - i64::try_from(PAGE_LIMIT).unwrap() + 1;
        let server = MockServer::start().await;
        Mock::given(matchers::method("GET"))
            .and(matchers::path("/loki/api/v1/query_range"))
            .respond_with(move |request: &wiremock::Request| {
                let end: i64 = request
                    .url
                    .query_pairs()
                    .find(|(k, _)| k == "end")
                    .and_then(|(_, v)| v.parse().ok())
                    .unwrap();
                let values: Vec<(String, String)> = if end > oldest_of_first {
                    (0..PAGE_LIMIT)
                        .map(|i| {
                            (
                                format!("{}", NEWEST - i64::try_from(i).unwrap()),
                                format!("line {i}"),
                            )
                        })
                        .collect()
                } else {
                    vec![
                        (
                            format!("{oldest_of_first}"),
                            format!("line {}", PAGE_LIMIT - 1),
                        ),
                        (format!("{}", oldest_of_first - 1), "older".to_string()),
                    ]
                };
                ResponseTemplate::new(200).set_body_json(serde_json::json!({
                    "data": { "result": [{ "stream": {"app": "myapp"}, "values": values }] }
                }))
            })
            .expect(2)
            .mount(&server)
            .await;

        let found = read(&server.uri(), None, r#"{app="myapp"}"#, "36500d", 10_000)
            .await
            .unwrap();

        assert_eq!(found.entries.len(), PAGE_LIMIT + 1);
        assert_eq!(found.coverage, Coverage::Complete);
    }
}
