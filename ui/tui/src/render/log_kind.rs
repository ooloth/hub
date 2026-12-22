//! The detail pane for one kind of error a log query found: how often and when it occurred, and
//! its newest occurrence in full.

use chrono::{DateTime, Duration, Utc};
use domain::monitoring::error_kind::LogErrorKind;
use domain::monitoring::logs::entries::Coverage;
use domain::monitoring::logs::exception_lines::ExceptionLines;
use domain::monitoring::logs::occurrences::Occurrence;
use ratatui::{
    layout::Rect,
    style::{Modifier, Style},
    text::{Line, Text},
    widgets::{Block, BorderType, Borders, Paragraph},
};

use super::{dim, FOCUS_COLOR};
use crate::display::{format_age_short, log_origin_label, LogLine};

pub(crate) fn render_log_kind_detail(
    frame: &mut ratatui::Frame,
    kind: &LogErrorKind,
    scroll: &mut u16,
    area: Rect,
) {
    let inner_width = area.width.saturating_sub(2) as usize;
    let all_lines = log_kind_lines(kind, inner_width.max(1));

    super::shared::clamp_scroll(
        all_lines.len(),
        area.height.saturating_sub(2) as usize,
        scroll,
    );

    let bold = Style::default().add_modifier(Modifier::BOLD);
    let title = format!(" {} ", shown(kind.tally.name.text()));
    let subtitle = format!(
        " {} · {} · {}:{} ",
        log_origin_label(&kind.origin),
        kind.title,
        kind.project,
        kind.env
    );
    let block = Block::default()
        .title(Line::from(title).style(bold))
        .title_bottom(Line::from(subtitle).style(dim()))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(FOCUS_COLOR));

    let body: Vec<Line<'static>> = all_lines.into_iter().skip(*scroll as usize).collect();
    frame.render_widget(Paragraph::new(Text::from(body)).block(block), area);
}

/// How long before the refresh `at` was. The kind's age is measured from the refresh to its last
/// occurrence, so every other time is measured the same way, with no clock read here.
fn ago(kind: &LogErrorKind, at: DateTime<Utc>) -> String {
    let age = (kind.age + (kind.tally.last_occurred_at - at)).max(Duration::zero());
    match format_age_short(age).as_str() {
        "now" => "now".to_string(),
        short => format!("{short} ago"),
    }
}

fn plural(n: usize, one: &str, many: &str) -> String {
    if n == 1 {
        format!("{n} {one}")
    } else {
        format!("{n} {many}")
    }
}

fn log_kind_lines(kind: &LogErrorKind, width: usize) -> Vec<Line<'static>> {
    let mut lines: Vec<Line<'static>> = Vec::new();
    let count = match kind.tally.count {
        domain::monitoring::logs::tally::OccurrenceCount::Exact(n) => {
            plural(n, "occurrence", "occurrences")
        }
        domain::monitoring::logs::tally::OccurrenceCount::AtLeast(n) => {
            format!("at least {}", plural(n, "occurrence", "occurrences"))
        }
    };
    lines.push(Line::from(format!(
        "{count} in the last {}, the latest {}",
        kind.lookback,
        ago(kind, kind.tally.last_occurred_at)
    )));
    match kind.coverage {
        Coverage::Complete => {}
        Coverage::Capped { oldest_read } => lines.push(Line::styled(
            format!(
                "The query matched more entries than hub reads in a pass, so hub read only the \
                 newest, back to {}.",
                ago(kind, oldest_read)
            ),
            dim(),
        )),
    }
    let recent: Vec<String> = kind.tally.recent.iter().map(|at| ago(kind, *at)).collect();
    lines.push(Line::styled(format!("Seen {}", recent.join(" · ")), dim()));
    lines.push(Line::from(""));

    let example = kind.tally.examples.newest();
    lines.push(Line::styled(example_heading(example), dim()));
    let note = match &example.exception_lines {
        ExceptionLines::InRead => None,
        ExceptionLines::Fetched => Some(
            "GKE logs the lines naming its exception apart from the traceback; hub fetched them \
             and put them back."
                .to_string(),
        ),
        ExceptionLines::Unavailable { reason } => Some(format!(
            "The lines naming its exception are missing: {reason}"
        )),
    };
    lines.extend(
        note.iter()
            .flat_map(|note| super::unified::wrap_text(note, width))
            .map(|line| Line::styled(line, dim())),
    );
    lines.extend(example_lines(example, width));
    lines
}

fn example_heading(example: &Occurrence) -> String {
    let written = plural(example.line_count, "log line", "log lines");
    if example.line_count > example.lines.len() {
        format!(
            "Newest occurrence, written as {written} (the first {} shown):",
            example.lines.len()
        )
    } else {
        format!("Newest occurrence, written as {written}:")
    }
}

fn example_lines(example: &Occurrence, width: usize) -> Vec<Line<'static>> {
    match &example.record_message {
        // A structured record: its whole entry, laid out as JSON.
        Some(_) => example
            .lines
            .iter()
            .flat_map(|text| match LogLine::parse(shown(text)) {
                LogLine::Json(v) => {
                    let pretty =
                        serde_json::to_string_pretty(&v).unwrap_or_else(|_| format!("{v}"));
                    crate::markdown::highlight_json(&pretty)
                }
                LogLine::Raw(s) => wrapped(&s, width),
            })
            .collect(),
        // Text a program wrote, such as a traceback, line by line as it was written.
        None => example
            .lines
            .iter()
            .flat_map(|text| written_lines(shown(text)))
            .flat_map(|line| wrapped(&line, width))
            .collect(),
    }
}

/// The lines one log entry holds. An empty entry is one blank line, as it was written, where
/// `str::lines` would give none.
fn written_lines(text: &str) -> Vec<String> {
    if text.is_empty() {
        vec![String::new()]
    } else {
        text.lines().map(str::to_string).collect()
    }
}

/// Text hub did not write, to draw in the terminal.
fn shown(text: &domain::UntrustedText) -> &str {
    // expose: drawn in the terminal, never put in a prompt.
    text.expose()
}

fn wrapped(text: &str, width: usize) -> Vec<Line<'static>> {
    if text.is_empty() {
        return vec![Line::from("")];
    }
    super::unified::wrap_text(text, width)
        .into_iter()
        .map(Line::from)
        .collect()
}
