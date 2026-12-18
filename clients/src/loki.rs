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

/// The most lines hub asks Loki for in one request: Loki's default `max_entries_limit_per_query`,
/// which the server hub reads was seen refusing to exceed (6,000 refused on 2026-12-17).
pub const PAGE_LIMIT: usize = 5_000;

/// Reads at most `cap` of the newest entries `query` matches in `lookback`, a page at a time.
///
/// Loki returns lines older than a request's `end`, not at it, so each page after the first ends
/// one nanosecond after the oldest line read so far, and the lines at that instant that were
/// already read are dropped. `logcli` pages the same way.
///
/// # Errors
/// Returns an error if the Loki API is unreachable, returns a non-2xx response,
/// if `lookback` is not a valid duration string (e.g. "1h", "30m"), or if the
/// response contains unparseable timestamps.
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

    let mut paging = Paging::new(now_ns, cap, PAGE_LIMIT);
    // Bounded: `Paging::add` stops once its page budget is spent.
    loop {
        let page = page(endpoint, token, query, start_ns, paging.end_ns).await?;
        match paging.add(page) {
            Next::Page => {}
            Next::Stop(stopped) => return Ok(paging.into_read(stopped)),
        }
    }
}

/// One request for the newest `PAGE_LIMIT` lines at or after `start_ns` and before `end_ns`.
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
    /// Stop reading.
    Stop(Stopped),
}

/// Why a read stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stopped {
    /// A page came back short, so every line the query matched has been read.
    ReadEverything,
    /// Lines the query matched were left unread: the read passed its cap, a full page held only
    /// lines already read, or it spent its page budget.
    ShortOfEverything,
}

/// A read part way through its pages.
#[derive(Debug)]
struct Paging {
    cap: usize,
    page_limit: usize,
    pages_left: usize,
    /// Where the next request ends, which Loki excludes.
    end_ns: i64,
    /// Newest first.
    entries: Vec<LogEntry>,
}

impl Paging {
    /// A read of at most `cap` lines, `page_limit` a request. Its budget allows two pages beyond
    /// those the cap needs, for lines repeated at the instants where pages meet.
    fn new(now_ns: i64, cap: usize, page_limit: usize) -> Self {
        assert!(cap > 0, "a read keeps at least one line");
        assert!(page_limit > 0, "a page holds at least one line");
        Self {
            cap,
            page_limit,
            pages_left: cap.div_ceil(page_limit) + 2,
            end_ns: now_ns,
            entries: Vec::new(),
        }
    }

    /// Adds a page, newest first, and says whether to ask for another.
    fn add(&mut self, page: Vec<LogEntry>) -> Next {
        self.pages_left -= 1;
        let full = page.len() >= self.page_limit;
        let mut page = page;
        page.sort_by_key(|e| std::cmp::Reverse(e.timestamp_ns));
        let oldest_read_ns = self.entries.last().map(|e| e.timestamp_ns);
        let new: Vec<LogEntry> = page
            .into_iter()
            .filter(|e| {
                Some(e.timestamp_ns) != oldest_read_ns
                    || !self
                        .entries
                        .iter()
                        .rev()
                        .take_while(|seen| seen.timestamp_ns == e.timestamp_ns)
                        .any(|seen| seen == e)
            })
            .collect();
        let made_progress = !new.is_empty();
        self.entries.extend(new);
        if self.entries.len() > self.cap {
            self.entries.truncate(self.cap);
            return Next::Stop(Stopped::ShortOfEverything);
        }
        match (full, made_progress, self.pages_left) {
            (false, _, _) => Next::Stop(Stopped::ReadEverything),
            // A full page of lines already read: more than a page share one instant, and paging
            // by time cannot get past them.
            (true, false, _) | (true, true, 0) => Next::Stop(Stopped::ShortOfEverything),
            (true, true, _) => {
                if let Some(oldest) = self.entries.last() {
                    self.end_ns = oldest.timestamp_ns.saturating_add(1);
                }
                Next::Page
            }
        }
    }

    /// # Panics
    /// Panics if a read that stopped short holds no lines, which only a bug here can cause: it
    /// stops short only after reading past its cap or a full page.
    fn into_read(self, stopped: Stopped) -> LokiRead {
        let coverage = match stopped {
            Stopped::ReadEverything => Coverage::Complete,
            Stopped::ShortOfEverything => {
                let Some(oldest) = self.entries.last() else {
                    unreachable!("a read that stopped short has read lines");
                };
                Coverage::Capped {
                    oldest_read: DateTime::from_timestamp_nanos(oldest.timestamp_ns),
                }
            }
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

    /// A read of at most `cap` lines, a page of `PAGE_LIMIT` lines at a time.
    fn paging(cap: usize) -> Paging {
        Paging::new(100_000, cap, PAGE_LIMIT)
    }

    /// The read `paging` makes, once it stops after `pages`.
    fn read_of(mut paging: Paging, pages: Vec<Vec<LogEntry>>) -> (Vec<Next>, LokiRead) {
        let mut answers = Vec::new();
        for page in pages {
            let next = paging.add(page);
            let stopped = match &next {
                Next::Page => None,
                Next::Stop(stopped) => Some(*stopped),
            };
            answers.push(next);
            if let Some(stopped) = stopped {
                return (answers, paging.into_read(stopped));
            }
        }
        panic!("the read asked for more pages than the test gave it: {answers:?}");
    }

    #[test]
    fn a_short_page_is_everything_the_query_matched() {
        let (_, read) = read_of(paging(10_000), vec![vec![entry(9, "a"), entry(8, "b")]]);

        assert_eq!(read.coverage, Coverage::Complete);
    }

    #[test]
    fn a_full_page_asks_for_the_one_before_it_ending_just_after_its_oldest_line() {
        let mut paging = paging(10_000);

        assert_eq!(paging.add(full_page(99_999)), Next::Page);
        let oldest = 99_999 - i64::try_from(PAGE_LIMIT).unwrap() + 1;
        assert_eq!(paging.end_ns, oldest + 1);
    }

    #[test]
    fn a_line_at_the_boundary_instant_is_kept_and_a_repeat_of_one_already_read_is_dropped() {
        let first = full_page(99_999);
        let boundary = first.last().unwrap().timestamp_ns;
        let repeat = entry(boundary, &format!("line {}", PAGE_LIMIT - 1));

        let (_, read) = read_of(
            paging(10_000),
            vec![
                first,
                vec![
                    repeat,
                    entry(boundary, "new at the boundary"),
                    entry(boundary - 1, "older"),
                ],
            ],
        );

        assert_eq!(read.entries.len(), PAGE_LIMIT + 2);
        assert_eq!(read.coverage, Coverage::Complete);
    }

    #[test]
    fn a_read_stops_at_its_cap_and_says_how_far_back_it_reached() {
        let (_, read) = read_of(paging(PAGE_LIMIT - 1), vec![full_page(99_999)]);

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
        let same_time = || -> Vec<LogEntry> {
            (0..PAGE_LIMIT)
                .map(|i| entry(7, &format!("l{i}")))
                .collect()
        };

        let (answers, read) = read_of(paging(20_000), vec![same_time(), same_time()]);

        assert_eq!(
            answers.last(),
            Some(&Next::Stop(Stopped::ShortOfEverything))
        );
        assert!(matches!(read.coverage, Coverage::Capped { .. }));
    }

    #[test]
    fn a_read_that_spends_its_page_budget_keeps_what_it_read_as_capped() {
        // Each full page repeats the lines at one instant and adds one more, so every page makes
        // progress and the read only stops when its budget runs out: two pages past the cap's.
        let cap = 10 * PAGE_LIMIT;
        let budget = cap.div_ceil(PAGE_LIMIT) + 2;
        let page = |n: usize| -> Vec<LogEntry> {
            (0..PAGE_LIMIT)
                .map(|i| entry(7, &format!("l{}", i + n)))
                .collect()
        };

        let (answers, read) = read_of(paging(cap), (0..budget).map(page).collect());

        assert_eq!(answers.len(), budget);
        assert_eq!(read.entries.len(), PAGE_LIMIT + budget - 1);
        assert_eq!(
            read.coverage,
            Coverage::Capped {
                oldest_read: DateTime::from_timestamp_nanos(7)
            }
        );
    }

    /// Lines with `start <= t < end`, newest first, at most `limit`, as Loki answers.
    fn loki_answer(lines: &[LogEntry], end_ns: i64, limit: usize) -> Vec<LogEntry> {
        let mut matched: Vec<LogEntry> = lines
            .iter()
            .filter(|e| e.timestamp_ns < end_ns)
            .map(|e| entry(e.timestamp_ns, &e.line))
            .collect();
        matched.sort_by_key(|e| std::cmp::Reverse(e.timestamp_ns));
        matched.truncate(limit);
        matched
    }

    proptest::proptest! {
        /// Timestamps are drawn from a small range so many lines share an instant, and pages hold
        /// a few lines, so ties fall across page boundaries.
        #[test]
        fn a_read_never_skips_or_repeats_a_line_and_says_when_it_stopped_short(
            times in proptest::collection::vec(0_i64..12, 0..60),
            cap in 1_usize..40,
            page_limit in 1_usize..8,
        ) {
            let lines: Vec<LogEntry> = times
                .iter()
                .enumerate()
                .map(|(i, ns)| entry(*ns, &format!("line {i}")))
                .collect();
            let mut paging = Paging::new(100, cap, page_limit);
            let read = loop {
                let page = loki_answer(&lines, paging.end_ns, page_limit);
                if let Next::Stop(stopped) = paging.add(page) {
                    break paging.into_read(stopped);
                }
            };

            let read_lines: std::collections::HashSet<&str> =
                read.entries.iter().map(|e| e.line.as_str()).collect();
            proptest::prop_assert_eq!(read_lines.len(), read.entries.len(), "a line read twice");
            proptest::prop_assert!(read.entries.len() <= cap);
            match read.coverage {
                Coverage::Complete => {
                    proptest::prop_assert_eq!(read.entries.len(), lines.len(), "complete, yet lines unread");
                }
                Coverage::Capped { oldest_read } => {
                    let oldest = oldest_read.timestamp_nanos_opt().unwrap();
                    for line in lines.iter().filter(|e| e.timestamp_ns > oldest) {
                        proptest::prop_assert!(
                            read_lines.contains(line.line.as_str()),
                            "skipped {:?}, newer than the oldest line read", line
                        );
                    }
                }
            }
        }
    }

    /// A Loki holding `lines`, each `(timestamp_ns, text)` in one stream. It answers a range
    /// query as Loki's API does: lines with `start <= t < end`, newest first, at most `limit`.
    async fn fake_loki(lines: Vec<(i64, String)>) -> MockServer {
        let server = MockServer::start().await;
        Mock::given(matchers::method("GET"))
            .and(matchers::path("/loki/api/v1/query_range"))
            .respond_with(move |request: &wiremock::Request| {
                let param = |name: &str| -> i64 {
                    request
                        .url
                        .query_pairs()
                        .find(|(k, _)| k == name)
                        .and_then(|(_, v)| v.parse().ok())
                        .unwrap()
                };
                let (start, end) = (param("start"), param("end"));
                let limit = usize::try_from(param("limit")).unwrap();
                let mut matched: Vec<&(i64, String)> = lines
                    .iter()
                    .filter(|(ns, _)| start <= *ns && *ns < end)
                    .collect();
                matched.sort_by_key(|(ns, _)| std::cmp::Reverse(*ns));
                let values: Vec<(String, String)> = matched
                    .into_iter()
                    .take(limit)
                    .map(|(ns, text)| (ns.to_string(), text.clone()))
                    .collect();
                ResponseTemplate::new(200).set_body_json(serde_json::json!({
                    "data": { "result": [{ "stream": {"app": "myapp"}, "values": values }] }
                }))
            })
            .mount(&server)
            .await;
        server
    }

    const NEWEST: i64 = 1_700_000_000_000_000_000;

    /// `count` lines one nanosecond apart, the newest at `NEWEST`.
    fn spaced_lines(count: usize) -> Vec<(i64, String)> {
        (0..count)
            .map(|i| (NEWEST - i64::try_from(i).unwrap(), format!("line {i}")))
            .collect()
    }

    async fn read_from(server: &MockServer, cap: usize) -> LokiRead {
        read(&server.uri(), None, r#"{app="myapp"}"#, "36500d", cap)
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn lines_at_a_pages_oldest_instant_that_did_not_fit_are_read_on_the_next_page() {
        // The first page's last line shares its instant with two lines it had no room for.
        let mut lines = spaced_lines(PAGE_LIMIT);
        let boundary = lines.last().unwrap().0;
        lines.push((boundary, "also at the boundary".to_string()));
        lines.push((boundary, "and this one".to_string()));
        lines.push((boundary - 1, "older".to_string()));
        let server = fake_loki(lines).await;

        let found = read_from(&server, 10_000).await;

        assert_eq!(found.entries.len(), PAGE_LIMIT + 3);
        assert_eq!(found.coverage, Coverage::Complete);
    }

    #[tokio::test]
    async fn a_query_matching_exactly_the_cap_reads_every_line_and_says_so() {
        let server = fake_loki(spaced_lines(2 * PAGE_LIMIT)).await;

        let found = read_from(&server, 2 * PAGE_LIMIT).await;

        assert_eq!(found.entries.len(), 2 * PAGE_LIMIT);
        assert_eq!(found.coverage, Coverage::Complete);
    }

    #[tokio::test]
    async fn a_query_matching_one_more_than_the_cap_keeps_the_newest_and_says_how_far_back() {
        let server = fake_loki(spaced_lines(2 * PAGE_LIMIT + 1)).await;

        let found = read_from(&server, 2 * PAGE_LIMIT).await;

        assert_eq!(found.entries.len(), 2 * PAGE_LIMIT);
        assert_eq!(
            found.coverage,
            Coverage::Capped {
                oldest_read: DateTime::from_timestamp_nanos(
                    NEWEST - i64::try_from(2 * PAGE_LIMIT).unwrap() + 1
                )
            }
        );
    }
}
