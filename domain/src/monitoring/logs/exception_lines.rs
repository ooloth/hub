//! The lines naming a traceback's exception, which some platforms log apart from the traceback.
//!
//! GKE writes the first lines of each section of a Python traceback to the container's stderr,
//! with a severity, and the rest of the section, including the line naming its exception, to a
//! log of its own with none. A query filtered by severity reads only the first part, so an
//! example would show frames and caret markers but never say what failed.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use super::entries::{LineBody, LogLine};
use super::occurrences::{final_exception_line, LineShape, Occurrence, MAX_OCCURRENCE_LINES};
use crate::untrusted::UntrustedText;

/// Whether an occurrence holds the lines naming its exception.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ExceptionLines {
    /// Hub fetched nothing apart from the query's read: the occurrence is not a traceback missing
    /// its exception line, or it came from a service that does not log such lines apart, such as
    /// Loki.
    InRead,
    /// Hub fetched the line naming its exception from apart from the traceback and put it back.
    Fetched,
    /// It lacks the line naming its exception, and hub could not put it back.
    Unavailable {
        /// Why not.
        reason: MissingReason,
    },
}

/// Why hub could not put back the line naming an occurrence's exception.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum MissingReason {
    /// It was written by something other than a GKE container, where hub does not look.
    NotGkeContainer,
    /// More occurrences in the read needed one than hub reads them for in a pass.
    OverWindowLimit {
        /// The most occurrences a query reads them for.
        max: usize,
    },
    /// The read for them failed.
    ReadFailed,
    /// The read for them stopped at its cap before reaching this occurrence.
    ReadCapped,
    /// The read for them returned none of this occurrence's own lines.
    OwnLinesNotInRead,
    /// The read for them returned no line naming the exception.
    ExceptionNotInRead,
}

impl std::fmt::Display for MissingReason {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotGkeContainer => {
                write!(f, "hub looks for these lines only in GKE container logs.")
            }
            Self::OverWindowLimit { max } => write!(
                f,
                "hub looks for these lines for at most {max} occurrences a query each pass."
            ),
            Self::ReadFailed => write!(
                f,
                "the read for these lines failed; the daemon log's notes say why."
            ),
            Self::ReadCapped => write!(
                f,
                "the read for these lines reached its cap before this occurrence."
            ),
            Self::OwnLinesNotInRead => write!(
                f,
                "the read for these lines did not return this occurrence."
            ),
            Self::ExceptionNotInRead => write!(
                f,
                "the read for these lines found no line naming the exception."
            ),
        }
    }
}

impl Occurrence {
    /// Whether this occurrence is a traceback with no line naming its exception after its last
    /// section: the shape a severity filter leaves when the rest was logged apart.
    #[must_use]
    pub fn lacks_exception_line(&self) -> bool {
        if self.record_message.is_some() || self.final_exception_line.is_some() {
            return false;
        }
        self.lines
            .iter()
            .flat_map(|text| text.expose().lines())
            .any(|line| LineShape::of(line) == LineShape::TracebackStart)
    }
}

/// `occurrence` rebuilt from a fresh read of the time it was written: `own`, the entries of its own
/// stream, and `detached`, the entries its platform logged apart from it.
///
/// A detached entry carries the time of the traceback section it continues, and the platform
/// records no order among entries that share a time. So each detached entry goes at the end of
/// the section whose `Traceback` line has its time, after that section's caret markers: indented
/// frames first, in the order the read returned them, and the line naming the exception last.
///
/// # Panics
/// Panics if the rebuilt occurrence loses a line it was given, which only a bug here can cause.
#[must_use]
pub fn rejoin(occurrence: &Occurrence, own: Vec<LogLine>, detached: Vec<LogLine>) -> Occurrence {
    let in_window =
        |line: &LogLine| line.at >= occurrence.first_at && line.at <= occurrence.last_at;
    let mut own: Vec<(DateTime<Utc>, UntrustedText)> = own
        .into_iter()
        .filter(in_window)
        .map(|line| (line.at, text_of(line.body)))
        .collect();
    // Lines with one time were returned newest first, like everything a query returns.
    own.reverse();
    own.sort_by_key(|(at, _)| *at);
    let mut detached: Vec<(DateTime<Utc>, UntrustedText)> = detached
        .into_iter()
        .filter(in_window)
        .map(|line| (line.at, text_of(line.body)))
        .collect();
    detached.sort_by_key(|(at, text)| (*at, LineShape::of(text.expose()) == LineShape::Plain));
    let given = own.len() + detached.len();

    let mut lines: Vec<UntrustedText> = Vec::with_capacity(given);
    let mut pending = detached.into_iter().peekable();
    let mut section: Option<DateTime<Utc>> = None;
    for (at, text) in own {
        let shape = LineShape::of(text.expose());
        let ends_section =
            !matches!(shape, LineShape::Continuation) || text.expose().trim().is_empty();
        if ends_section {
            if let Some(opened_at) = section.take() {
                while let Some((_, detached_text)) = pending.next_if(|(t, _)| *t == opened_at) {
                    lines.push(detached_text);
                }
            }
        }
        if shape == LineShape::TracebackStart {
            section = Some(at);
        }
        lines.push(text);
    }
    lines.extend(pending.map(|(_, text)| text));
    assert_eq!(
        lines.len(),
        given,
        "rejoining keeps every line it was given"
    );

    let line_count = lines.len();
    let final_exception_line = final_exception_line(&lines);
    lines.truncate(MAX_OCCURRENCE_LINES);
    Occurrence {
        lines,
        line_count,
        exception_lines: ExceptionLines::Fetched,
        final_exception_line,
        ..occurrence.clone()
    }
}

fn text_of(body: LineBody) -> UntrustedText {
    match body {
        LineBody::Text(text) | LineBody::Structured { entry: text, .. } => text,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[rstest::rstest]
    #[case::not_gke(
        MissingReason::NotGkeContainer,
        "hub looks for these lines only in GKE container logs."
    )]
    #[case::over_limit(
        MissingReason::OverWindowLimit { max: 40 },
        "hub looks for these lines for at most 40 occurrences a query each pass."
    )]
    #[case::read_failed(
        MissingReason::ReadFailed,
        "the read for these lines failed; the daemon log's notes say why."
    )]
    #[case::read_capped(
        MissingReason::ReadCapped,
        "the read for these lines reached its cap before this occurrence."
    )]
    #[case::own_lines(
        MissingReason::OwnLinesNotInRead,
        "the read for these lines did not return this occurrence."
    )]
    #[case::exception(
        MissingReason::ExceptionNotInRead,
        "the read for these lines found no line naming the exception."
    )]
    fn each_reason_reads_as_one_sentence(#[case] reason: MissingReason, #[case] expected: &str) {
        assert_eq!(reason.to_string(), expected);
    }
    use crate::monitoring::logs::entries::StreamKey;

    fn at(micros: i64) -> DateTime<Utc> {
        DateTime::from_timestamp_micros(1_800_000_000_000_000 + micros).unwrap()
    }

    fn line(stream: &str, micros: i64, text: &str) -> LogLine {
        LogLine {
            at: at(micros),
            stream: StreamKey::new(stream),
            body: LineBody::Text(UntrustedText::new(text)),
        }
    }

    fn occurrence(lines: &[&str]) -> Occurrence {
        Occurrence {
            stream: StreamKey::new("stderr"),
            first_at: at(0),
            last_at: at(10),
            lines: lines.iter().map(|l| UntrustedText::new(*l)).collect(),
            line_count: lines.len(),
            record_message: None,
            exception_lines: ExceptionLines::InRead,
            final_exception_line: crate::monitoring::logs::occurrences::final_exception_line(
                &lines
                    .iter()
                    .map(|l| UntrustedText::new(*l))
                    .collect::<Vec<_>>(),
            ),
        }
    }

    fn texts(occurrence: &Occurrence) -> Vec<&str> {
        occurrence.lines.iter().map(UntrustedText::expose).collect()
    }

    #[rstest::rstest]
    #[case::a_traceback_without_its_exception(
        &["Exception while exporting Span.", "Traceback (most recent call last):\n  File \"a.py\", line 1", "    ^^^^"],
        true
    )]
    #[case::a_traceback_with_its_exception(
        &["Traceback (most recent call last):", "  File \"a.py\", line 1", "ValueError: bad"],
        false
    )]
    #[case::a_chain_whose_last_section_lacks_its_exception(
        &["Traceback (most recent call last):", "ValueError: bad", "", "During handling of the above exception, another exception occurred:", "", "Traceback (most recent call last):", "  File \"b.py\", line 2"],
        true
    )]
    #[case::not_a_traceback(&["Report totals not found in cache"], false)]
    fn a_traceback_lacks_its_exception_when_no_plain_line_follows_its_last_section(
        #[case] lines: &[&str],
        #[case] lacks: bool,
    ) {
        assert_eq!(occurrence(lines).lacks_exception_line(), lacks);
    }

    /// Detached lines go at the end of the section they continue, after its carets, with the
    /// exception line last, whatever order the read returned them in.
    #[test]
    fn detached_lines_go_at_the_end_of_their_section_with_the_exception_last() {
        let own = vec![
            line("stderr", 0, "Exception while exporting Span."),
            line(
                "stderr",
                1,
                "Traceback (most recent call last):\n  File \"a.py\", line 1\n    f()",
            ),
            line("stderr", 2, "      ^^^"),
            line("stderr", 3, ""),
            line(
                "stderr",
                4,
                "The above exception was the direct cause of the following exception:",
            ),
        ];
        let detached = vec![
            line("kube", 1, "ConnectionRefusedError: refused"),
            line("kube", 1, "  File \"b.py\", line 2\n    g()"),
        ];

        let rejoined = rejoin(&occurrence(&[]), own, detached);

        assert_eq!(
            texts(&rejoined),
            vec![
                "Exception while exporting Span.",
                "Traceback (most recent call last):\n  File \"a.py\", line 1\n    f()",
                "      ^^^",
                "  File \"b.py\", line 2\n    g()",
                "ConnectionRefusedError: refused",
                "",
                "The above exception was the direct cause of the following exception:",
            ]
        );
        assert_eq!(rejoined.exception_lines, ExceptionLines::Fetched);
        assert_eq!(rejoined.line_count, 7);
    }

    #[test]
    fn a_section_still_open_at_the_end_takes_its_detached_lines() {
        let own = vec![
            line("stderr", 0, "Traceback (most recent call last):"),
            line("stderr", 1, "    ^^^"),
        ];
        let detached = vec![line("kube", 0, "ValueError: bad")];

        let rejoined = rejoin(&occurrence(&[]), own, detached);

        assert_eq!(
            texts(&rejoined),
            vec![
                "Traceback (most recent call last):",
                "    ^^^",
                "ValueError: bad"
            ]
        );
    }

    #[test]
    fn lines_outside_the_occurrences_time_are_left_out() {
        let own = vec![
            line("stderr", 0, "Exception in worker"),
            line("stderr", 50, "Later message"),
        ];
        let detached = vec![line("kube", 99, "ValueError: unrelated")];

        let rejoined = rejoin(&occurrence(&[]), own, detached);

        assert_eq!(texts(&rejoined), vec!["Exception in worker"]);
    }
}
