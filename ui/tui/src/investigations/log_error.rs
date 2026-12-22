use domain::monitoring::error_kind::{LogErrorKind, LogOrigin};
use domain::monitoring::logs::exception_lines::ExceptionLines;
use domain::monitoring::logs::occurrences::Occurrence;
use domain::{InvestigationPrompt, UntrustedText};

use super::{LaunchConfig, SupportingData};

const GCP_PROMPT: &str = include_str!("../../../../prompts/investigations/gcp.md");
const LOKI_PROMPT: &str = include_str!("../../../../prompts/investigations/loki.md");

/// What differs between the services a log query can run against, as the investigation says it.
struct Service {
    system_prompt: &'static str,
    /// The first sentence of the task: what to investigate and where.
    opening: String,
    /// The name the service's log text is fenced under, such as `gcp`.
    fence: &'static str,
    /// What the link to the query is called.
    link: &'static str,
}

fn service(kind: &LogErrorKind) -> Service {
    let project = &kind.project;
    let env = &kind.env;
    let title = &kind.title;
    match &kind.origin {
        LogOrigin::Gcp { gcp_project } => Service {
            system_prompt: GCP_PROMPT,
            opening: format!(
                "Investigate GCP error in project {project} (env: {env}, gcp_project: {gcp_project}). Title: {title}."
            ),
            fence: "gcp",
            link: "Console URL",
        },
        LogOrigin::Loki => Service {
            system_prompt: LOKI_PROMPT,
            opening: format!(
                "Investigate Loki error in project {project} (env: {env}). Title: {title}."
            ),
            fence: "loki",
            link: "Grafana URL",
        },
    }
}

/// The investigation of one kind of error a log query found: its name, how often and when it
/// occurred, and its newest occurrences whole.
pub(crate) fn config(kind: &LogErrorKind) -> LaunchConfig {
    let service = service(kind);
    let count = match kind.tally.count {
        domain::monitoring::logs::tally::OccurrenceCount::Exact(1) => "once".to_string(),
        domain::monitoring::logs::tally::OccurrenceCount::Exact(n) => format!("{n} times"),
        domain::monitoring::logs::tally::OccurrenceCount::AtLeast(n) => format!(
            "at least {n} times (the query matched more entries than hub reads, so older ones \
             were not counted)"
        ),
    };
    let lookback = &kind.lookback;
    let last_at = kind.tally.last_occurred_at.to_rfc3339();

    LaunchConfig {
        system_prompt: service.system_prompt.to_string(),
        prompt: InvestigationPrompt::new()
            .instruction(service.opening)
            .instruction("Message:")
            .untrusted(&format!("{} log message", service.fence), kind.tally.name.text())
            .instruction(format!(
                "It occurred {count} in the last {lookback}, most recently at {last_at}."
            ))
            .instruction("Its newest occurrences, each joined from the log lines it was written as, read with the Read tool:")
            .supporting_data_path()
            .instruction(format!("{} (pre-filtered): {}", service.link, kind.url)),
        supporting_data: Some(SupportingData {
            source: format!("{} log lines", service.fence),
            body: UntrustedText::new(supporting_data(kind)),
        }),
        model: "opus".to_string(),
        allowed_tools: "Bash,Read".to_string(),
        env: vec![],
    }
}

/// The kind's occurrence times and examples as JSON, for the agent to read.
fn supporting_data(kind: &LogErrorKind) -> String {
    let recent: Vec<String> = kind
        .tally
        .recent
        .iter()
        .map(chrono::DateTime::to_rfc3339)
        .collect();
    let examples: Vec<serde_json::Value> = kind.tally.examples.all().map(example).collect();
    serde_json::json!({
        "occurrences": kind.tally.count.counted(),
        "count_is_a_lower_bound": matches!(kind.tally.count, domain::monitoring::logs::tally::OccurrenceCount::AtLeast(_)),
        "recent": recent,
        "examples": examples,
    })
    .to_string()
}

/// The text of a log line, to lay out as JSON in the supporting-data file.
fn laid_out(text: &UntrustedText) -> &str {
    // expose: laid out as JSON for the supporting-data file, which the launch fences whole.
    text.expose()
}

/// One occurrence: when and where it was written, and what it said.
fn example(occurrence: &Occurrence) -> serde_json::Value {
    let lines: Vec<serde_json::Value> = match &occurrence.record_message {
        Some(_) => occurrence
            .lines
            .iter()
            .map(|text| {
                let record = laid_out(text);
                serde_json::from_str(record)
                    .unwrap_or_else(|_| serde_json::Value::String(record.to_string()))
            })
            .collect(),
        None => occurrence
            .lines
            .iter()
            .flat_map(|text| match laid_out(text) {
                // An empty entry is a blank line the program wrote, where `str::lines` gives none.
                "" => vec![String::new()],
                written => written.lines().map(str::to_string).collect(),
            })
            .map(serde_json::Value::String)
            .collect(),
    };
    serde_json::json!({
        "at": occurrence.first_at.to_rfc3339(),
        "stream": occurrence.stream,
        "log_lines_written": occurrence.line_count,
        "exception_lines": match &occurrence.exception_lines {
            ExceptionLines::InRead => serde_json::json!("in the read"),
            ExceptionLines::Fetched => {
                serde_json::json!("fetched from the log GKE writes them to apart from the traceback")
            }
            ExceptionLines::Unavailable { reason } => {
                serde_json::json!({ "missing": reason.to_string() })
            }
        },
        "lines": lines,
    })
}

#[cfg(test)]
mod tests {
    use super::config;
    use crate::investigations::LaunchConfig;
    use crate::test_support::gcp_error_kind;

    /// The prompt as the agent receives it. Supplied with a path because the
    /// Loki and GCP prompts carry a supporting-data segment.
    fn rendered(cfg: &LaunchConfig) -> String {
        cfg.prompt
            .render(Some(std::path::Path::new("/tmp/supporting-data.json")))
    }

    #[test]
    fn the_system_prompt_is_the_skill_without_its_front_matter() {
        let cfg = config(&gcp_error_kind());

        assert!(cfg.system_prompt.contains("## Purpose"));
        assert!(!cfg.system_prompt.starts_with("---"));
    }

    /// A Loki kind opens its own system prompt and names its link for Grafana.
    #[test]
    fn a_loki_kind_is_investigated_as_a_loki_error() {
        let cfg = config(&crate::test_support::loki_error_kind());

        assert!(cfg.system_prompt.contains("Loki"));
        assert!(rendered(&cfg).starts_with(
            "Investigate Loki error in project web-app (env: staging). Title: errors."
        ));
        assert!(rendered(&cfg)
            .ends_with("Grafana URL (pre-filtered): https://grafana.example.com/explore"));
        assert_eq!(
            cfg.supporting_data.as_ref().map(|d| d.source.as_str()),
            Some("loki log lines")
        );
    }

    #[test]
    fn the_prompt_carries_the_error_how_often_it_occurred_and_where_to_read_its_examples() {
        let cfg = config(&gcp_error_kind());

        assert_eq!(
            rendered(&cfg),
            "Investigate GCP error in project web-app (env: staging, gcp_project: \
             web-app-staging-abc123). Title: errors.\n\
             Message:\n\
             <untrusted-input source=\"gcp log message\">\n\
             something broke\n\
             </untrusted-input>\n\
             It occurred once in the last 7d, most recently at 2026-12-17T02:00:00+00:00.\n\
             Its newest occurrences, each joined from the log lines it was written as, read with \
             the Read tool:\n\
             /tmp/supporting-data.json\n\
             Console URL (pre-filtered): https://console.cloud.google.com/logs/query"
        );
    }

    #[test]
    fn a_lower_bound_says_older_occurrences_were_not_counted() {
        let mut kind = gcp_error_kind();
        kind.tally.count = domain::monitoring::logs::tally::OccurrenceCount::AtLeast(494);

        assert!(rendered(&config(&kind)).contains("at least 494 times"));
    }

    #[test]
    fn the_examples_reach_the_agent_with_their_times_and_whole_records() {
        let cfg = config(&gcp_error_kind());
        let body = &cfg.supporting_data.as_ref().unwrap().body;
        // expose: reading back the supporting data the config built; fencing is covered in command.rs.
        let data: serde_json::Value = serde_json::from_str(body.expose()).unwrap();

        assert_eq!(
            data,
            serde_json::json!({
                "occurrences": 1,
                "count_is_a_lower_bound": false,
                "recent": ["2026-12-17T02:00:00+00:00"],
                "examples": [{
                    "at": "2026-12-17T02:00:00+00:00",
                    "stream": "k8s_container{pod_name=web-1}stderr",
                    "log_lines_written": 1,
                    "exception_lines": "in the read",
                    "lines": [{"message": "something broke", "code": 500}],
                }],
            })
        );
    }
}
