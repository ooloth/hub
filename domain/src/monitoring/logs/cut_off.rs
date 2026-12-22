//! Occurrences a capped read cut through, which would otherwise be kinds named after a fragment.

use chrono::Duration;

use crate::monitoring::logs::entries::Coverage;
use crate::monitoring::logs::occurrences::{Occurrence, SAME_EVENT_GAP_MS};

/// Whether `occurrence` is the end of an error whose start was older than the oldest entry a
/// capped read reached.
///
/// A line joins the one before it only when written less than
/// `SAME_EVENT_GAP_MS` later, so only an occurrence that starts partway and began that close to
/// the cutoff can have lost its start to it, in whichever stream it was written.
#[must_use]
pub fn cut_off_by_the_read(occurrence: &Occurrence, coverage: Coverage) -> bool {
    match coverage {
        Coverage::Complete => false,
        Coverage::Capped { oldest_read } => {
            occurrence.starts_partway()
                && occurrence.first_at - oldest_read < Duration::milliseconds(SAME_EVENT_GAP_MS)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::monitoring::logs::entries::{LineBody, LogLine, StreamKey};
    use crate::monitoring::logs::occurrences::assemble;
    use crate::untrusted::UntrustedText;
    use chrono::{DateTime, Utc};
    use rstest::rstest;

    fn at(ms: i64) -> DateTime<Utc> {
        DateTime::from_timestamp_millis(1_800_000_000_000 + ms).unwrap()
    }

    /// The one occurrence `first_line` makes when written at `ms`.
    fn occurrence(ms: i64, first_line: &str) -> Occurrence {
        let mut occurrences = assemble(vec![LogLine {
            at: at(ms),
            stream: StreamKey::new("pod-b"),
            body: LineBody::Text(UntrustedText::new(first_line)),
        }]);
        assert_eq!(occurrences.len(), 1);
        occurrences.remove(0)
    }

    const FRAME: &str = "  File \"b.py\", line 2, in g";
    const MESSAGE: &str = "Cache warmed";

    #[rstest]
    #[case::a_fragment_at_the_cutoff(0, FRAME, true)]
    #[case::a_fragment_half_a_second_after_it(500, FRAME, true)]
    #[case::a_fragment_a_second_after_it(1_000, FRAME, false)]
    #[case::a_whole_occurrence_at_the_cutoff(0, MESSAGE, false)]
    fn a_capped_read_drops_only_a_fragment_that_began_within_a_second_of_its_cutoff(
        #[case] ms: i64,
        #[case] first_line: &str,
        #[case] expected: bool,
    ) {
        let coverage = Coverage::Capped { oldest_read: at(0) };

        assert_eq!(
            cut_off_by_the_read(&occurrence(ms, first_line), coverage),
            expected
        );
    }

    #[test]
    fn a_complete_read_drops_nothing() {
        assert!(!cut_off_by_the_read(
            &occurrence(0, FRAME),
            Coverage::Complete
        ));
    }
}
