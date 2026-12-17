use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use domain::monitoring::logs::entries::Coverage;
use std::collections::{BTreeMap, HashMap};

/// A single structured log entry returned by `gcloud logging read`.
#[derive(Debug)]
pub struct LogEntry {
    /// RFC 3339 timestamp of the log entry.
    pub timestamp: DateTime<Utc>,
    /// Severity level (e.g. `"ERROR"`, `"WARNING"`).
    pub severity: Option<String>,
    /// Free-text payload, if present.
    pub text_payload: Option<String>,
    /// Structured JSON payload, if present.
    pub json_payload: Option<serde_json::Value>,
    /// HTTP request metadata, if present.
    pub http_request: Option<serde_json::Value>,
    /// Key-value labels from the log entry's `resource.labels` field.
    pub resource_labels: HashMap<String, String>,
    /// The stream the entry was written to: its resource's type and labels, and its log's name,
    /// such as one container's stderr.
    pub stream: String,
    /// Raw JSON representation of the full log entry.
    pub raw: String,
}

/// What one `gcloud logging read` returned.
#[derive(Debug)]
pub struct GcpRead {
    /// The entries read, newest first, at most the cap the read was given.
    pub entries: Vec<LogEntry>,
    /// Whether they are every entry the filter matched in its lookback. Entries whose time
    /// cannot be read are left out, because they cannot be placed among the others.
    pub coverage: Coverage,
}

/// Reads at most `cap` of the newest entries `filter` matches in `lookback`.
///
/// gcloud is asked for one entry more than `cap`, so a filter that matched exactly `cap` entries
/// reads as complete and one that matched more reads as capped.
///
/// # Errors
/// Returns an error if `gcloud` is not installed, exits non-zero, or its
/// output cannot be parsed as JSON log entries.
pub async fn read(gcp_project: &str, filter: &str, lookback: &str, cap: usize) -> Result<GcpRead> {
    let args = gcloud_args(gcp_project, filter, lookback, cap);
    let output = killed_on_drop("gcloud")
        .args(&args)
        .output()
        .await
        .context("failed to run gcloud — is it installed and authenticated?")?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        anyhow::bail!("gcloud exited with status {}: {stderr}", output.status);
    }

    let json = String::from_utf8_lossy(&output.stdout);
    parse_output(&json, cap)
}

/// A command whose process is killed when the future running it is dropped.
///
/// A refresh gives up on a source after a time limit by dropping its future. Without this, a
/// `gcloud` that never answers would keep running after every pass that gave up on it.
fn killed_on_drop(program: &str) -> tokio::process::Command {
    let mut command = tokio::process::Command::new(program);
    let _ = command.kill_on_drop(true);
    command
}

fn gcloud_args(gcp_project: &str, filter: &str, lookback: &str, cap: usize) -> Vec<String> {
    vec![
        "logging".into(),
        "read".into(),
        filter.into(),
        format!("--project={gcp_project}"),
        format!("--freshness={lookback}"),
        "--format=json".into(),
        format!("--limit={}", cap + 1),
    ]
}

/// The newest `cap` entries in the output of `gcloud logging read --format=json`, which lists them
/// newest first, and whether that was all of them.
///
/// # Errors
/// Returns an error if the output is not a JSON list, or if the read was capped and no entry it
/// kept has a readable time.
pub fn parse_output(json: &str, cap: usize) -> Result<GcpRead> {
    let values: Vec<serde_json::Value> =
        serde_json::from_str(json).context("gcloud output was not valid JSON")?;
    let matched_more = values.len() > cap;
    let total_kept = values.len().min(cap);
    let entries: Vec<LogEntry> = values.iter().take(cap).filter_map(parse_entry).collect();
    let coverage = match (matched_more, entries.iter().map(|e| e.timestamp).min()) {
        (false, _) => Coverage::Complete,
        (true, Some(oldest_read)) => Coverage::Capped { oldest_read },
        (true, None) => {
            anyhow::bail!("gcloud returned {total_kept} entries and none had a readable timestamp")
        }
    };
    Ok(GcpRead { entries, coverage })
}

/// One entry, or nothing when its time cannot be read: an entry without a time cannot be placed
/// among the others, and giving it the time of the read would make an old error look new.
fn parse_entry(v: &serde_json::Value) -> Option<LogEntry> {
    let timestamp = v
        .get("timestamp")
        .and_then(|t| t.as_str())
        .and_then(|s| s.parse::<DateTime<Utc>>().ok())?;
    let raw = v.to_string();

    let severity = v
        .get("severity")
        .and_then(|s| s.as_str())
        .map(std::string::ToString::to_string);

    let text_payload = v
        .get("textPayload")
        .and_then(|t| t.as_str())
        .map(std::string::ToString::to_string);

    let json_payload = v.get("jsonPayload").cloned();

    let http_request = v.get("httpRequest").cloned();

    let resource_labels: HashMap<String, String> = match v
        .get("resource")
        .and_then(|r| r.get("labels"))
        .and_then(|l| l.as_object())
    {
        Some(obj) => obj
            .iter()
            .filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string())))
            .collect(),
        None => HashMap::new(),
    };

    let resource_type = v
        .get("resource")
        .and_then(|r| r.get("type"))
        .and_then(|t| t.as_str())
        .unwrap_or("");
    let log_name = v.get("logName").and_then(|n| n.as_str()).unwrap_or("");
    let stream = stream_key(resource_type, &resource_labels, log_name);

    Some(LogEntry {
        timestamp,
        severity,
        text_payload,
        json_payload,
        http_request,
        resource_labels,
        stream,
        raw,
    })
}

/// The stream an entry was written to, the same for every entry one container writes to one log.
fn stream_key(resource_type: &str, labels: &HashMap<String, String>, log_name: &str) -> String {
    let sorted: BTreeMap<&String, &String> = labels.iter().collect();
    let labels = sorted
        .iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join(",");
    format!("{resource_type}{{{labels}}}{log_name}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use rstest::rstest;

    /// Whether `pid` is still running. Running means present and not a zombie: a killed process
    /// stays listed as `Z` until something reaps it, and is no longer running.
    fn running(pid: &str) -> bool {
        let output = std::process::Command::new("ps")
            .args(["-o", "stat=", "-p", pid])
            .output()
            .unwrap();
        let state = String::from_utf8_lossy(&output.stdout).trim().to_string();
        !state.is_empty() && !state.starts_with('Z')
    }

    #[tokio::test]
    async fn a_process_given_up_on_is_killed() {
        let dir = std::env::temp_dir().join(format!("hub-killed-on-drop-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let pid_file = dir.join("pid");
        let script = format!("echo $$ > {}; exec sleep 30", pid_file.display());

        let given_up = tokio::time::timeout(
            std::time::Duration::from_millis(500),
            killed_on_drop("sh").args(["-c", &script]).output(),
        )
        .await;
        assert!(
            given_up.is_err(),
            "sleep 30 should not finish within the limit"
        );

        let pid = std::fs::read_to_string(&pid_file)
            .unwrap()
            .trim()
            .to_string();
        let stopped = (0..50).any(|attempt| {
            if attempt > 0 {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            !running(&pid)
        });
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(
            stopped,
            "process {pid} was still running after its future was dropped"
        );
    }

    #[test]
    fn gcloud_is_asked_for_one_entry_more_than_the_cap() {
        assert_eq!(
            gcloud_args("my-project", "severity>=ERROR", "1h", 10_000),
            [
                "logging",
                "read",
                "severity>=ERROR",
                "--project=my-project",
                "--freshness=1h",
                "--format=json",
                "--limit=10001",
            ]
        );
    }

    #[rstest]
    #[case::one_hour("1h")]
    #[case::thirty_minutes("30m")]
    #[case::one_day_in_hours("24h")]
    #[case::seven_days("7d")]
    fn the_lookback_is_passed_to_gcloud_unchanged(#[case] lookback: &str) {
        let args = gcloud_args("proj", "filter", lookback, 10);
        assert!(
            args.contains(&format!("--freshness={lookback}")),
            "expected --freshness={lookback} in {args:?}"
        );
    }

    fn parse(json: &str) -> Result<Vec<LogEntry>> {
        parse_output(json, 1_000).map(|read| read.entries)
    }

    fn entry_at(second: u32) -> String {
        format!(r#"{{"timestamp": "2024-01-15T10:30:{second:02}Z", "textPayload": "x"}}"#)
    }

    fn newest_first(seconds: &[u32]) -> String {
        format!(
            "[{}]",
            seconds
                .iter()
                .map(|s| entry_at(*s))
                .collect::<Vec<_>>()
                .join(",")
        )
    }

    #[test]
    fn a_read_that_returned_no_more_than_the_cap_is_complete() {
        let read = parse_output(&newest_first(&[3, 2, 1]), 3).unwrap();
        assert_eq!(read.coverage, Coverage::Complete);
        assert_eq!(read.entries.len(), 3);
    }

    #[test]
    fn a_read_that_returned_more_than_the_cap_is_capped_at_its_oldest_kept_entry() {
        let read = parse_output(&newest_first(&[4, 3, 2, 1]), 3).unwrap();
        assert_eq!(
            read.coverage,
            Coverage::Capped {
                oldest_read: "2024-01-15T10:30:02Z".parse().unwrap()
            }
        );
        assert_eq!(read.entries.len(), 3);
    }

    #[test]
    fn entries_written_to_one_container_log_share_a_stream_and_others_do_not() {
        let entry = |pod: &str, log: &str| {
            format!(
                r#"{{"timestamp": "2024-01-15T10:30:00Z", "logName": "projects/p/logs/{log}",
                    "resource": {{"type": "k8s_container", "labels": {{"pod_name": "{pod}", "container_name": "web"}}}}}}"#
            )
        };
        let json = format!(
            "[{},{},{},{}]",
            entry("pod-a", "stderr"),
            entry("pod-a", "stderr"),
            entry("pod-b", "stderr"),
            entry("pod-a", "stdout")
        );
        let streams: Vec<String> = parse(&json)
            .unwrap()
            .into_iter()
            .map(|e| e.stream)
            .collect();
        assert_eq!(streams[0], streams[1]);
        assert_ne!(streams[0], streams[2]);
        assert_ne!(streams[0], streams[3]);
    }

    #[test]
    fn no_entries_parse_as_none() {
        let entries = parse("[]").unwrap();
        assert!(entries.is_empty());
    }

    #[test]
    fn output_that_is_not_json_is_an_error() {
        assert!(parse("not json").is_err());
    }

    #[test]
    fn a_structured_entry_keeps_its_json_payload() {
        let json = r#"[{
            "timestamp": "2024-01-15T10:30:00Z",
            "severity": "ERROR",
            "jsonPayload": {"message": "something broke", "code": 500}
        }]"#;
        let entries = parse(json).unwrap();
        assert_eq!(entries.len(), 1);
        let e = &entries[0];
        assert_eq!(e.severity.as_deref(), Some("ERROR"));
        assert!(e.text_payload.is_none());
        assert_eq!(
            e.json_payload
                .as_ref()
                .unwrap()
                .get("message")
                .and_then(|v| v.as_str()),
            Some("something broke")
        );
    }

    #[test]
    fn a_text_entry_keeps_its_text_payload() {
        let json = r#"[{
            "timestamp": "2024-01-15T10:30:00Z",
            "severity": "WARNING",
            "textPayload": "disk usage above 90%"
        }]"#;
        let entries = parse(json).unwrap();
        assert_eq!(entries.len(), 1);
        let e = &entries[0];
        assert_eq!(e.severity.as_deref(), Some("WARNING"));
        assert_eq!(e.text_payload.as_deref(), Some("disk usage above 90%"));
        assert!(e.json_payload.is_none());
    }

    /// Giving such an entry the time of the read would make an old error look new (#225).
    #[test]
    fn an_entry_without_a_readable_timestamp_is_left_out() {
        let json = r#"[{"severity": "ERROR"}, {"timestamp": "yesterday"}, {"timestamp": "2024-01-15T10:30:00Z"}]"#;
        let read = parse_output(json, 10).unwrap();
        assert_eq!(read.entries.len(), 1);
        assert_eq!(
            read.entries[0].timestamp,
            "2024-01-15T10:30:00Z".parse::<DateTime<Utc>>().unwrap()
        );
    }

    #[test]
    fn an_entry_keeps_its_raw_json() {
        let json = r#"[{"timestamp": "2024-01-15T10:30:00Z", "severity": "ERROR"}]"#;
        let entries = parse(json).unwrap();
        assert_eq!(entries.len(), 1);
        let raw: serde_json::Value = serde_json::from_str(&entries[0].raw).unwrap();
        assert_eq!(raw.get("severity").and_then(|v| v.as_str()), Some("ERROR"));
    }

    #[test]
    fn a_request_entry_keeps_its_http_request() {
        let json = r#"[{
            "timestamp": "2024-01-15T10:30:00Z",
            "severity": "ERROR",
            "httpRequest": {"status": 503, "requestUrl": "https://example.com/ingest", "latency": "54s"}
        }]"#;
        let entries = parse(json).unwrap();
        assert_eq!(entries.len(), 1);
        let e = &entries[0];
        assert!(e.json_payload.is_none());
        assert!(e.text_payload.is_none());
        assert_eq!(
            e.http_request
                .as_ref()
                .unwrap()
                .get("status")
                .and_then(serde_json::Value::as_u64),
            Some(503)
        );
    }

    #[test]
    fn an_entry_keeps_its_resource_labels() {
        let json = r#"[{
            "timestamp": "2024-01-15T10:30:00Z",
            "resource": {
                "type": "cloud_run_revision",
                "labels": {"service_name": "my-service", "revision_name": "my-service-00042-abc"}
            }
        }]"#;
        let entries = parse(json).unwrap();
        assert_eq!(
            entries[0]
                .resource_labels
                .get("service_name")
                .map(String::as_str),
            Some("my-service")
        );
    }
}
