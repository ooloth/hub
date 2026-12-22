//! One error as it happened once, joined back together from the log lines it was written as.

use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};

use super::exception_lines::ExceptionLines;
use crate::monitoring::logs::entries::{LineBody, LogLine, StreamKey};
use crate::untrusted::UntrustedText;

/// The most lines an occurrence keeps. A longer occurrence still counts every line it was written
/// as, and keeps its first lines, which hold the message and the start of its traceback.
pub const MAX_OCCURRENCE_LINES: usize = 200;

/// How far apart two lines of one error can be written. Python writes a traceback in one burst,
/// so its lines are microseconds apart, and a line a second later is a new event.
pub(crate) const SAME_EVENT_GAP_MS: i64 = 1_000;

/// One error as it happened once: a log message with the traceback written after it, a warning
/// with its source line, or one structured record.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Occurrence {
    /// The stream it was written to.
    pub stream: StreamKey,
    /// When its first line was written, which is when it happened.
    pub first_at: DateTime<Utc>,
    /// When its last line was written.
    pub last_at: DateTime<Utc>,
    /// Its lines in the order they were written, at most [`MAX_OCCURRENCE_LINES`] of them.
    pub lines: Vec<UntrustedText>,
    /// How many log lines it was written as, including any beyond those kept.
    pub line_count: usize,
    /// The message of a structured record, which names it. An occurrence written as text has
    /// none, and is named from its lines.
    pub record_message: Option<UntrustedText>,
    /// Whether it holds the lines naming its exception.
    pub exception_lines: ExceptionLines,
    /// The last plain line written after its last `Traceback` line, which names the exception that
    /// section ends in, whether or not that line is among the lines kept. None when that section
    /// has no such line. An occurrence with no traceback holds its last plain line, which naming
    /// does not use.
    pub final_exception_line: Option<UntrustedText>,
}

impl Occurrence {
    /// Whether this occurrence starts partway through an error: its first line continues a
    /// message or traceback written before it, which the read did not reach.
    #[must_use]
    pub fn starts_partway(&self) -> bool {
        self.record_message.is_none()
            && self.lines.first().is_some_and(|first| {
                matches!(
                    LineShape::of(first.expose()),
                    LineShape::Continuation | LineShape::ChainMarker
                )
            })
    }
}

/// What the first line of a text entry says about where it belongs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LineShape {
    /// `Traceback (most recent call last):`, which starts a traceback.
    TracebackStart,
    /// The sentence Python writes between two chained tracebacks.
    ChainMarker,
    /// Blank, or indented: a frame, a source line, a caret marker, or the rest of a message.
    Continuation,
    /// Anything else: a log message, a warning, or the line naming a traceback's exception.
    Plain,
}

impl LineShape {
    pub(crate) fn of(text: &str) -> Self {
        let first = text.lines().next().unwrap_or("");
        if first.trim().is_empty() || first.starts_with(char::is_whitespace) {
            Self::Continuation
        } else if first.starts_with("Traceback (most recent call last):") {
            Self::TracebackStart
        } else if first.starts_with("The above exception was the direct cause")
            || first.starts_with("During handling of the above exception")
        {
            Self::ChainMarker
        } else {
            Self::Plain
        }
    }
}

/// Whether `text` starts with a traceback frame, `  File "<path>", line <n>`, as Python writes
/// one. An occurrence that starts with one is the rest of a traceback whose first line the read
/// lacks, so the line naming its exception still belongs to it.
fn is_frame(text: &str) -> bool {
    text.lines()
        .next()
        .is_some_and(|first| first.starts_with("  File \""))
}

/// The line naming the exception the last traceback section in `lines` ends in, as
/// [`Occurrence::final_exception_line`] holds it.
#[must_use]
pub fn final_exception_line(lines: &[UntrustedText]) -> Option<UntrustedText> {
    lines.iter().fold(None, ending_after)
}

/// The final exception line once `text` follows lines whose final exception line is `found`. A
/// traceback's first line opens a new section with none yet; a plain line names one.
fn ending_after(found: Option<UntrustedText>, text: &UntrustedText) -> Option<UntrustedText> {
    text.expose()
        .lines()
        .fold(found, |found, line| match LineShape::of(line) {
            LineShape::TracebackStart => None,
            LineShape::Plain => Some(UntrustedText::new(line)),
            LineShape::ChainMarker | LineShape::Continuation => found,
        })
}

/// An occurrence still being read, and whether a traceback in it is still open.
#[derive(Debug)]
enum Open {
    /// A message and the lines written with it.
    Event(Occurrence),
    /// A traceback whose exception line has not been written yet: the next plain line names it.
    Traceback(Occurrence),
}

impl Open {
    fn start(stream: &StreamKey, at: DateTime<Utc>, text: &UntrustedText) -> Self {
        let occurrence = Occurrence {
            stream: stream.clone(),
            first_at: at,
            last_at: at,
            lines: vec![text.clone()],
            line_count: 1,
            record_message: None,
            exception_lines: ExceptionLines::InRead,
            final_exception_line: ending_after(None, text),
        };
        match (LineShape::of(text.expose()), is_frame(text.expose())) {
            (LineShape::TracebackStart, _) | (LineShape::Continuation, true) => {
                Self::Traceback(occurrence)
            }
            (LineShape::ChainMarker | LineShape::Continuation | LineShape::Plain, _) => {
                Self::Event(occurrence)
            }
        }
    }

    const fn occurrence(&self) -> &Occurrence {
        match self {
            Self::Event(occurrence) | Self::Traceback(occurrence) => occurrence,
        }
    }

    fn into_occurrence(self) -> Occurrence {
        match self {
            Self::Event(occurrence) | Self::Traceback(occurrence) => occurrence,
        }
    }

    /// Whether `text`, written at `at`, continues this occurrence rather than starting a new one.
    fn continues_with(&self, at: DateTime<Utc>, text: &str) -> bool {
        let close_enough =
            at - self.occurrence().last_at < Duration::milliseconds(SAME_EVENT_GAP_MS);
        let shape = LineShape::of(text);
        close_enough
            && match (self, shape) {
                (
                    _,
                    LineShape::TracebackStart | LineShape::ChainMarker | LineShape::Continuation,
                )
                | (Self::Traceback(_), LineShape::Plain) => true,
                (Self::Event(_), LineShape::Plain) => false,
            }
    }

    /// This occurrence with `text` added. A plain line closes an open traceback, because it is the
    /// line naming the traceback's exception; a new traceback in a chain opens it again.
    fn with(self, at: DateTime<Utc>, text: &UntrustedText) -> Self {
        let in_traceback = matches!(self, Self::Traceback(_));
        let mut occurrence = self.into_occurrence();
        occurrence.last_at = at;
        occurrence.line_count += 1;
        occurrence.final_exception_line = ending_after(occurrence.final_exception_line, text);
        if occurrence.lines.len() < MAX_OCCURRENCE_LINES {
            occurrence.lines.push(text.clone());
        }
        match (LineShape::of(text.expose()), in_traceback) {
            (LineShape::TracebackStart, _)
            | (LineShape::ChainMarker | LineShape::Continuation, true) => {
                Self::Traceback(occurrence)
            }
            (LineShape::Plain, _) | (LineShape::ChainMarker | LineShape::Continuation, false) => {
                Self::Event(occurrence)
            }
        }
    }
}

/// Joins log lines, given newest first as queries return them, back into the occurrences they
/// were written as.
///
/// Lines are read one stream at a time, in the order they were written. A line continues the
/// occurrence before it when it was written to the same stream less than a second later and is
/// part of a traceback or indented under a message; any other line starts a new occurrence. A
/// structured record is always an occurrence of its own.
///
/// The result is ordered by stream, then by time.
///
/// # Panics
/// Panics if the occurrences do not account for every line exactly once, which only a bug here
/// can cause.
#[must_use]
pub fn assemble(lines: Vec<LogLine>) -> Vec<Occurrence> {
    let line_total = lines.len();
    // Lines arrive newest first, so of two lines with the same time the later one in the input
    // was written first.
    let mut indexed: Vec<(usize, LogLine)> = lines.into_iter().enumerate().collect();
    indexed.sort_by(|(i, a), (j, b)| a.stream.cmp(&b.stream).then(a.at.cmp(&b.at)).then(j.cmp(i)));
    let ordered = indexed.into_iter().map(|(_, line)| line);

    let mut occurrences: Vec<Occurrence> = Vec::new();
    let mut open: Option<Open> = None;
    for line in ordered {
        open = match (open, line.body) {
            (current, LineBody::Structured { message, entry }) => {
                occurrences.extend(current.map(Open::into_occurrence));
                occurrences.push(Occurrence {
                    record_message: Some(message),
                    exception_lines: ExceptionLines::InRead,
                    final_exception_line: None,
                    ..Open::start(&line.stream, line.at, &entry).into_occurrence()
                });
                None
            }
            (Some(current), LineBody::Text(text))
                if current.occurrence().stream == line.stream
                    && current.continues_with(line.at, text.expose()) =>
            {
                Some(current.with(line.at, &text))
            }
            (current, LineBody::Text(text)) => {
                occurrences.extend(current.map(Open::into_occurrence));
                Some(Open::start(&line.stream, line.at, &text))
            }
        };
    }
    occurrences.extend(open.map(Open::into_occurrence));

    assert_eq!(
        occurrences.iter().map(|o| o.line_count).sum::<usize>(),
        line_total,
        "every line lands in exactly one occurrence"
    );
    occurrences
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn at(ms: i64) -> DateTime<Utc> {
        DateTime::from_timestamp_millis(1_800_000_000_000 + ms).unwrap()
    }

    fn text(stream: &str, ms: i64, line: &str) -> LogLine {
        LogLine {
            at: at(ms),
            stream: StreamKey::new(stream),
            body: LineBody::Text(UntrustedText::new(line)),
        }
    }

    fn lines_of(occurrence: &Occurrence) -> Vec<&str> {
        occurrence.lines.iter().map(UntrustedText::expose).collect()
    }

    /// The rest of a traceback whose first line the read lacks: its frames, then the line naming
    /// its exception, which belongs to them.
    #[test]
    fn frames_without_their_traceback_line_keep_the_line_naming_their_exception() {
        let lines = vec![
            text("pod-a", 2, "ValueError: bad"),
            text("pod-a", 1, "    raise ValueError(\"bad\")"),
            text("pod-a", 0, "  File \"b.py\", line 2, in g"),
        ];

        let occurrences = assemble(lines);

        assert_eq!(occurrences.len(), 1);
        assert_eq!(
            lines_of(&occurrences[0]),
            vec![
                "  File \"b.py\", line 2, in g",
                "    raise ValueError(\"bad\")",
                "ValueError: bad"
            ]
        );
        assert!(occurrences[0].starts_partway());
    }

    /// An indented line that is not a frame, such as a warning's source line, still ends at the
    /// next plain line.
    #[test]
    fn an_indented_line_that_is_not_a_frame_does_not_take_the_next_message() {
        let lines = vec![
            text("pod-a", 1, "Cache warmed"),
            text("pod-a", 0, "  warnings.warn(\"x\")"),
        ];

        assert_eq!(assemble(lines).len(), 2);
    }

    /// A logged exception, written to stderr one line at a time: the logger's message, then a
    /// chained traceback whose frames, carets and markers each arrive as an entry of their own.
    #[test]
    fn a_logged_exception_and_its_chained_traceback_are_one_occurrence() {
        let lines = vec![
            text("pod-a", 0, "Exception while exporting Span."),
            text(
                "pod-a",
                1,
                "Traceback (most recent call last):\n  File \"a.py\", line 1, in f\n    g()",
            ),
            text("pod-a", 2, "           ^^^^^^^^"),
            text("pod-a", 3, ""),
            text(
                "pod-a",
                4,
                "The above exception was the direct cause of the following exception:",
            ),
            text("pod-a", 5, ""),
            text(
                "pod-a",
                6,
                "Traceback (most recent call last):\n  File \"b.py\", line 2, in h",
            ),
            text("pod-a", 7, "ConnectionError: refused"),
        ];

        let occurrences = assemble(lines);

        assert_eq!(occurrences.len(), 1);
        assert_eq!(occurrences[0].line_count, 8);
        assert_eq!(
            lines_of(&occurrences[0])[0],
            "Exception while exporting Span."
        );
    }

    /// A Python warning is written as two lines: where it was raised, then the source line.
    #[test]
    fn a_warning_and_its_source_line_are_one_occurrence() {
        let lines = vec![
            text(
                "pod-a",
                0,
                "  warnings.warn(\"example_timer is deprecated\")",
            ),
            text(
                "pod-a",
                0,
                "/app/log.py:124: DeprecationWarning: example_timer is deprecated",
            ),
        ];

        let occurrences = assemble(lines);

        assert_eq!(occurrences.len(), 1);
        assert_eq!(occurrences[0].line_count, 2);
    }

    /// The line naming a traceback's exception is not indented, but it belongs to the traceback.
    #[test]
    fn the_exception_line_after_a_traceback_belongs_to_it() {
        let lines = vec![
            text("pod-a", 0, "Traceback (most recent call last):"),
            text("pod-a", 1, "  File \"a.py\", line 1, in f"),
            text("pod-a", 2, "ValueError: bad input"),
            text("pod-a", 3, "Request finished"),
        ];

        let occurrences = assemble(lines);

        assert_eq!(occurrences.len(), 2);
        assert_eq!(
            lines_of(&occurrences[0]),
            vec![
                "Traceback (most recent call last):",
                "  File \"a.py\", line 1, in f",
                "ValueError: bad input"
            ]
        );
        assert_eq!(lines_of(&occurrences[1]), vec!["Request finished"]);
    }

    #[test]
    fn two_streams_writing_at_the_same_moment_make_two_occurrences() {
        let lines = vec![
            text("pod-a", 0, "Exception in worker"),
            text("pod-b", 0, "Exception in worker"),
            text("pod-a", 1, "Traceback (most recent call last):"),
            text("pod-b", 1, "Traceback (most recent call last):"),
            text("pod-a", 2, "  File \"a.py\", line 1, in f"),
            text("pod-b", 2, "  File \"a.py\", line 1, in f"),
        ];

        let occurrences = assemble(lines);

        assert_eq!(occurrences.len(), 2);
        assert_eq!(occurrences[0].line_count, 3);
        assert_eq!(occurrences[1].line_count, 3);
    }

    #[rstest::rstest]
    #[case::just_under_a_second(999, 1)]
    #[case::a_second(1_000, 2)]
    #[case::an_hour(3_600_000, 2)]
    fn a_continuation_joins_only_when_written_within_a_second(
        #[case] gap_ms: i64,
        #[case] expected: usize,
    ) {
        let lines = vec![
            text("pod-a", 0, "Exception in worker"),
            text("pod-a", gap_ms, "Traceback (most recent call last):"),
        ];

        assert_eq!(assemble(lines).len(), expected);
    }

    #[test]
    fn two_plain_messages_in_a_row_are_two_occurrences() {
        let lines = vec![
            text("pod-a", 0, "Booting worker with pid: 7"),
            text("pod-a", 1, "Worker exiting (pid: 7)"),
        ];

        assert_eq!(assemble(lines).len(), 2);
    }

    #[test]
    fn a_structured_record_is_an_occurrence_of_its_own() {
        let record = LogLine {
            at: at(1),
            stream: StreamKey::new("pod-a"),
            body: LineBody::Structured {
                message: UntrustedText::new("Report totals not found in cache"),
                entry: UntrustedText::new(r#"{"message":"Report totals not found in cache"}"#),
            },
        };
        let lines = vec![
            text("pod-a", 0, "Exception in worker"),
            record,
            text("pod-a", 2, "  indented after the record"),
        ];

        let occurrences = assemble(lines);

        assert_eq!(occurrences.len(), 3);
        assert_eq!(
            lines_of(&occurrences[1]),
            vec![r#"{"message":"Report totals not found in cache"}"#]
        );
    }

    /// Queries return entries newest first; an occurrence still reads in the order it was written.
    #[test]
    fn lines_given_newest_first_are_read_in_the_order_they_were_written() {
        let lines = vec![
            text("pod-a", 1, "  File \"a.py\", line 1, in f"),
            text("pod-a", 0, "Exception in worker"),
        ];

        let occurrences = assemble(lines);

        assert_eq!(occurrences.len(), 1);
        assert_eq!(
            lines_of(&occurrences[0]),
            vec!["Exception in worker", "  File \"a.py\", line 1, in f"]
        );
    }

    #[rstest::rstest]
    #[case::a_source_line("  warnings.warn(\"x\")", true)]
    #[case::a_chain_marker(
        "During handling of the above exception, another exception occurred:",
        true
    )]
    #[case::a_message("Exception in worker", false)]
    #[case::a_traceback("Traceback (most recent call last):", false)]
    fn an_occurrence_that_opens_with_a_continuation_starts_partway(
        #[case] first: &str,
        #[case] partway: bool,
    ) {
        let occurrences = assemble(vec![text("pod-a", 0, first)]);
        assert_eq!(occurrences[0].starts_partway(), partway);
    }

    #[test]
    fn an_occurrence_keeps_its_first_lines_and_counts_them_all() {
        let mut lines: Vec<LogLine> = (1..=250)
            .rev()
            .map(|i| text("pod-a", 0, &format!("  frame {i}")))
            .collect();
        lines.push(text("pod-a", 0, "Exception in worker"));

        let occurrences = assemble(lines);

        assert_eq!(occurrences.len(), 1);
        assert_eq!(occurrences[0].line_count, 251);
        assert_eq!(occurrences[0].lines.len(), MAX_OCCURRENCE_LINES);
        assert_eq!(lines_of(&occurrences[0])[0], "Exception in worker");
    }

    fn arbitrary_line() -> impl Strategy<Value = LogLine> {
        let text_line = prop_oneof![
            Just("Exception in worker".to_string()),
            Just("Traceback (most recent call last):".to_string()),
            Just("  File \"a.py\", line 1, in f".to_string()),
            Just(String::new()),
            Just(
                "The above exception was the direct cause of the following exception:".to_string()
            ),
            Just("ValueError: bad".to_string()),
            "[a-z ]{0,12}",
        ];
        let body = prop_oneof![
            4 => text_line.prop_map(|t| LineBody::Text(UntrustedText::new(t))),
            1 => Just(LineBody::Structured {
                message: UntrustedText::new("m"),
                entry: UntrustedText::new("{}"),
            }),
        ];
        (
            prop_oneof![Just("pod-a"), Just("pod-b"), Just("pod-c")],
            0_i64..5_000,
            body,
        )
            .prop_map(|(stream, ms, body)| LogLine {
                at: at(ms),
                stream: StreamKey::new(stream),
                body,
            })
    }

    proptest! {
        /// Every line lands in exactly one occurrence, and within its stream the occurrences
        /// follow one another in time.
        #[test]
        fn every_line_lands_in_exactly_one_occurrence(lines in prop::collection::vec(arbitrary_line(), 0..300)) {
            let total = lines.len();
            let per_stream = |s: &str| lines.iter().filter(|l| l.stream == StreamKey::new(s)).count();
            let expected: Vec<usize> = ["pod-a", "pod-b", "pod-c"].iter().map(|s| per_stream(s)).collect();

            let occurrences = assemble(lines);

            prop_assert_eq!(occurrences.iter().map(|o| o.line_count).sum::<usize>(), total);
            for (stream, count) in ["pod-a", "pod-b", "pod-c"].iter().zip(expected) {
                let assembled: usize = occurrences
                    .iter()
                    .filter(|o| o.stream == StreamKey::new(*stream))
                    .map(|o| o.line_count)
                    .sum();
                prop_assert_eq!(assembled, count);
            }
            for pair in occurrences.windows(2) {
                if pair[0].stream == pair[1].stream {
                    prop_assert!(pair[0].last_at <= pair[1].first_at);
                }
            }
        }
    }
}
