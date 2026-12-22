//! What an occurrence is called, and the signature that says which occurrences are the same kind.

use serde::{Deserialize, Serialize};

use crate::monitoring::logs::occurrences::Occurrence;
use crate::untrusted::UntrustedText;

/// What one occurrence is called, in the words its row shows.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct KindName(UntrustedText);

impl KindName {
    /// The name of `occurrence`.
    ///
    /// A structured record is named by its message, and a message logged before a traceback names
    /// it. A traceback written with no message, or the rest of one whose first line is missing, is
    /// named by the line naming the exception it ends in, the outermost in its chain. When that
    /// line never reached the log, it is named by the last exception line it does hold, or by its
    /// first line. A Python warning drops the file and line it was raised at, so it reads
    /// `DeprecationWarning: …`.
    #[must_use]
    pub fn of(occurrence: &Occurrence) -> Self {
        if let Some(message) = &occurrence.record_message {
            return Self(message.clone());
        }
        let head = occurrence
            .lines
            .first()
            .and_then(|text| text.expose().lines().next())
            .unwrap_or("");
        let is_traceback =
            head.starts_with("Traceback (most recent call last):") || head.starts_with("  File \"");
        let name = if is_traceback {
            match &occurrence.final_exception_line {
                Some(line) => return Self(line.clone()),
                None => last_exception_line(occurrence).unwrap_or(head),
            }
        } else {
            without_warning_location(head)
        };
        Self(UntrustedText::new(name))
    }

    /// The name itself.
    #[must_use]
    pub const fn text(&self) -> &UntrustedText {
        &self.0
    }
}

/// The last line of a traceback that names an exception: not indented, not blank, and not one of
/// the sentences Python writes between chained tracebacks.
fn last_exception_line(occurrence: &Occurrence) -> Option<&str> {
    occurrence
        .lines
        .iter()
        .rev()
        .flat_map(|text| text.expose().lines().rev())
        .find(|line| {
            !line.trim().is_empty()
                && !line.starts_with(char::is_whitespace)
                && !line.starts_with("Traceback (most recent call last):")
                && !line.starts_with("The above exception was the direct cause")
                && !line.starts_with("During handling of the above exception")
        })
}

/// `Category: message` from a warning written as `path.py:12: Category: message`, or the line as
/// it is when it is not one.
fn without_warning_location(line: &str) -> &str {
    let Some((location, rest)) = line.split_once(": ") else {
        return line;
    };
    let Some((path, line_number)) = location.rsplit_once(':') else {
        return line;
    };
    let category = rest.split_once(": ").map(|(category, _)| category);
    let is_location = !path.is_empty()
        && !path.contains(char::is_whitespace)
        && !line_number.is_empty()
        && line_number.chars().all(|c| c.is_ascii_digit());
    let is_category = category.is_some_and(|c| {
        c.starts_with(|first: char| first.is_ascii_uppercase())
            && c.chars().all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
    });
    if is_location && is_category {
        rest
    } else {
        line
    }
}

/// Which kind an occurrence is: its name with the values that change from one occurrence to the
/// next replaced by a placeholder.
///
/// A value is a run of letters and digits with at least one digit in it, such as a number, a
/// duration, an id, a hash or part of a timestamp. Values joined by `.`, `:` or `-` are one value,
/// and so is a run of the letters a to f, in either case, joined to a value that way, as a UUID's
/// segment can be.
/// A run of letters standing alone is a word and is kept, so names that differ in a word are
/// different kinds.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct KindSignature(String);

/// What a value is replaced with.
const PLACEHOLDER: &str = "<v>";

impl KindSignature {
    /// The signature of `name`.
    #[must_use]
    pub fn of(name: &KindName) -> Self {
        let text = name.text().expose();
        let mut signature = String::with_capacity(text.len());
        let mut token = String::new();
        for c in text.chars() {
            if c.is_ascii_alphanumeric() {
                token.push(c);
            } else {
                push_token(&mut signature, &token);
                token.clear();
                signature.push(c);
            }
        }
        push_token(&mut signature, &token);
        Self(signature)
    }

    /// The signature itself, which is derived from text hub did not write.
    #[must_use]
    pub fn as_untrusted(&self) -> UntrustedText {
        UntrustedText::new(self.0.clone())
    }
}

/// Adds `token` to `signature`. A value that follows another value across a `.`, `:` or `-` is
/// part of it, so an address, a timestamp or a UUID becomes one placeholder.
fn push_token(signature: &mut String, token: &str) {
    let joins_previous_value = signature
        .strip_suffix(['.', ':', '-'])
        .is_some_and(|rest| rest.ends_with(PLACEHOLDER));
    let is_hex_letters = !token.is_empty() && token.chars().all(|c| c.is_ascii_hexdigit());
    match (
        is_value(token) || (joins_previous_value && is_hex_letters),
        joins_previous_value,
    ) {
        (false, _) => signature.push_str(token),
        (true, true) => {
            let _ = signature.pop();
        }
        (true, false) => signature.push_str(PLACEHOLDER),
    }
}

fn is_value(token: &str) -> bool {
    token.chars().any(|c| c.is_ascii_digit())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::monitoring::logs::entries::StreamKey;
    use chrono::DateTime;
    use proptest::prelude::*;

    fn occurrence(lines: &[&str]) -> Occurrence {
        let at = DateTime::from_timestamp(1_800_000_000, 0).unwrap();
        Occurrence {
            stream: StreamKey::new("pod-a"),
            first_at: at,
            last_at: at,
            lines: lines.iter().map(|l| UntrustedText::new(*l)).collect(),
            line_count: lines.len(),
            record_message: None,
            exception_lines: crate::monitoring::logs::exception_lines::ExceptionLines::InRead,
            final_exception_line: crate::monitoring::logs::occurrences::final_exception_line(
                &lines
                    .iter()
                    .map(|l| UntrustedText::new(*l))
                    .collect::<Vec<_>>(),
            ),
        }
    }

    fn name_of(lines: &[&str]) -> String {
        KindName::of(&occurrence(lines)).text().expose().to_string()
    }

    #[test]
    fn a_message_logged_before_its_traceback_names_it() {
        let name = name_of(&[
            "Exception while exporting Span.",
            "Traceback (most recent call last):\n  File \"a.py\", line 1",
            "ConnectionError: refused",
        ]);
        assert_eq!(name, "Exception while exporting Span.");
    }

    #[test]
    fn a_traceback_without_a_message_is_named_by_its_outermost_exception() {
        let name = name_of(&[
            "Traceback (most recent call last):\n  File \"a.py\", line 1, in f",
            "ConnectionRefusedError: [Errno 111] Connection refused",
            "",
            "The above exception was the direct cause of the following exception:",
            "",
            "Traceback (most recent call last):\n  File \"b.py\", line 2, in g",
            "requests.exceptions.ConnectionError: Max retries exceeded",
        ]);
        assert_eq!(
            name,
            "requests.exceptions.ConnectionError: Max retries exceeded"
        );
    }

    fn assembled(lines: &[&str]) -> Occurrence {
        let at = DateTime::from_timestamp(1_800_000_000, 0).unwrap();
        let mut occurrences = crate::monitoring::logs::occurrences::assemble(
            lines
                .iter()
                .enumerate()
                .map(|(i, line)| crate::monitoring::logs::entries::LogLine {
                    at: at + chrono::Duration::microseconds(i64::try_from(i).unwrap()),
                    stream: StreamKey::new("pod-a"),
                    body: crate::monitoring::logs::entries::LineBody::Text(UntrustedText::new(
                        *line,
                    )),
                })
                .collect(),
        );
        assert_eq!(occurrences.len(), 1);
        occurrences.remove(0)
    }

    #[test]
    fn a_traceback_longer_than_the_lines_kept_is_named_by_its_exception() {
        let mut lines = vec!["Traceback (most recent call last):"];
        lines.extend(std::iter::repeat_n("  File \"a.py\", line 1, in f", 250));
        lines.push("ValueError: outermost");
        let occurrence = assembled(&lines);

        assert_eq!(
            KindName::of(&occurrence).text().expose(),
            "ValueError: outermost"
        );
        assert!(!occurrence.lacks_exception_line());
    }

    #[test]
    fn frames_without_their_traceback_line_are_named_by_their_exception() {
        let occurrence = assembled(&[
            "  File \"b.py\", line 2, in g",
            "    raise ValueError(\"bad\")",
            "ValueError: bad",
        ]);

        assert_eq!(KindName::of(&occurrence).text().expose(), "ValueError: bad");
    }

    #[test]
    fn a_traceback_whose_exception_line_never_reached_the_log_is_named_by_its_first_line() {
        let name = name_of(&["Traceback (most recent call last):", "           ^^^^^^^"]);
        assert_eq!(name, "Traceback (most recent call last):");
    }

    #[rstest::rstest]
    #[case::a_library_warning(
        "/opt/venv/lib/python3.11/site-packages/applog/log.py:124: DeprecationWarning: log_duration is being deprecated.",
        "DeprecationWarning: log_duration is being deprecated."
    )]
    #[case::a_warning_class_without_warning_in_its_name(
        "/app/types.py:9: PydanticDeprecatedSince20: Support for class-based config is deprecated",
        "PydanticDeprecatedSince20: Support for class-based config is deprecated"
    )]
    #[case::a_message_with_a_colon_that_is_not_a_warning(
        "Listening at: http://0.0.0.0:8000 (1)",
        "Listening at: http://0.0.0.0:8000 (1)"
    )]
    #[case::a_plain_message("Report totals not found in cache", "Report totals not found in cache")]
    fn a_warning_drops_the_place_it_was_raised(#[case] line: &str, #[case] expected: &str) {
        assert_eq!(name_of(&[line]), expected);
    }

    fn signature(name: &str) -> KindSignature {
        KindSignature::of(&KindName(UntrustedText::new(name)))
    }

    #[rstest::rstest]
    #[case::a_pid("Worker exiting (pid: 7)", "Worker exiting (pid: 912)")]
    #[case::an_ip_and_port(
        "Get \"http://192.0.2.10:8000/ready\"",
        "Get \"http://192.0.2.27:8050/ready\""
    )]
    #[case::a_uuid(
        "job 8517a84e-25f4-42f9-a490-88bdca5a90bf failed",
        "job 0b3e1c2d-0000-4abc-9def-123456789abc failed"
    )]
    #[case::a_hex_address("object at 0x7f3a2c", "object at 0xdeadbeef")]
    #[case::a_duration_in_ms("Slow query took 1532ms", "Slow query took 87ms")]
    #[case::a_duration_in_s("retry in 30s", "retry in 5s")]
    #[case::a_timestamp(
        "Token expired at 2026-12-17T18:00:01Z",
        "Token expired at 2026-12-18T09:12:44.123456Z"
    )]
    #[case::a_pod_name("pod api-7d9f8b6c5-x2k4p failed", "pod api-7d9f8b6c5-q9z1m failed")]
    #[case::a_uuid_with_a_segment_of_letters(
        "job 8517a84e-cafe-42f9-a490-88bdca5a90bf failed",
        "job 0b3e1c2d-0000-4abc-9def-123456789abc failed"
    )]
    fn names_that_differ_only_in_values_share_a_signature(#[case] a: &str, #[case] b: &str) {
        assert_eq!(signature(a), signature(b));
    }

    #[rstest::rstest]
    #[case::a_word("Product not found", "Product details not found")]
    #[case::a_hex_spelled_word("cache is dead", "cache is fed")]
    fn names_that_differ_in_a_word_are_different_kinds(#[case] a: &str, #[case] b: &str) {
        assert_ne!(signature(a), signature(b));
    }

    fn value() -> impl Strategy<Value = String> {
        prop_oneof![
            "[0-9]{1,8}",
            "[0-9]{1,5}(ms|s|m|h|MB|KB)",
            "20[0-9]{2}-[01][0-9]-[0-3][0-9]T[0-2][0-9]:[0-5][0-9]:[0-5][0-9](\\.[0-9]{1,6})?Z",
            "[a-z]{0,3}[0-9][a-z0-9]{0,6}",
            "[0-9a-f]{7}[0-9]-[a-f]{4}-[0-9a-f]{3}[0-9]-[0-9a-f]{3}[0-9]-[0-9a-f]{11}[0-9]",
            "0x[0-9a-f]{1,12}",
            "[0-9]{1,3}\\.[0-9]{1,3}\\.[0-9]{1,3}\\.[0-9]{1,3}",
            "[0-9a-f]{7}[0-9]-[0-9a-f]{3}[0-9]-[0-9a-f]{3}[0-9]-[0-9a-f]{3}[0-9]-[0-9a-f]{11}[0-9]",
        ]
    }

    /// Words made of letters outside a to f, so no word can be read as a value.
    fn word() -> impl Strategy<Value = String> {
        "[g-zG-Z]{1,10}"
    }

    proptest! {
        #[test]
        fn names_that_differ_only_in_their_values_are_one_kind(
            words in prop::collection::vec(word(), 1..6),
            first in prop::collection::vec(value(), 6),
            second in prop::collection::vec(value(), 6),
        ) {
            let render = |values: &[String]| {
                words
                    .iter()
                    .zip(values)
                    .map(|(w, v)| format!("{w} {v}"))
                    .collect::<Vec<_>>()
                    .join(" ")
            };
            prop_assert_eq!(signature(&render(&first)), signature(&render(&second)));
        }

        #[test]
        fn names_that_differ_in_a_word_are_two_kinds(
            words in prop::collection::vec(word(), 1..6),
            other in word(),
            values in prop::collection::vec(value(), 6),
        ) {
            prop_assume!(other != words[0]);
            let render = |ws: &[String]| {
                ws.iter()
                    .zip(&values)
                    .map(|(w, v)| format!("{w} {v}"))
                    .collect::<Vec<_>>()
                    .join(" ")
            };
            let mut changed = words.clone();
            changed[0].clone_from(&other);
            prop_assert_ne!(signature(&render(&words)), signature(&render(&changed)));
        }
    }
}
