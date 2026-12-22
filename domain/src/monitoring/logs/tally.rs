//! How often each kind of error occurred, and examples of it.

use std::cmp::Reverse;
use std::collections::btree_map::Entry;
use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::monitoring::logs::entries::Coverage;
use crate::monitoring::logs::kinds::{KindName, KindSignature};
use crate::monitoring::logs::occurrences::Occurrence;

/// The most occurrence times a kind keeps.
pub const MAX_RECENT_TIMES: usize = 10;

/// The most example occurrences a kind keeps.
pub const MAX_EXAMPLES: usize = 3;

/// How many times a kind occurred in what hub read.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum OccurrenceCount {
    /// Hub read every entry the query matched, so this is how many times it occurred.
    Exact(usize),
    /// Hub read only the newest entries, so it occurred at least this many times.
    AtLeast(usize),
}

impl OccurrenceCount {
    /// The number of occurrences hub counted.
    #[must_use]
    pub const fn counted(self) -> usize {
        match self {
            Self::Exact(n) | Self::AtLeast(n) => n,
        }
    }
}

/// Between one and [`MAX_EXAMPLES`] occurrences of a kind, newest first.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "Vec<Occurrence>", into = "Vec<Occurrence>")]
pub struct Examples {
    newest: Occurrence,
    older: Vec<Occurrence>,
}

impl Examples {
    /// The newest example.
    #[must_use]
    pub const fn newest(&self) -> &Occurrence {
        &self.newest
    }

    /// The examples, newest first.
    pub fn all(&self) -> impl Iterator<Item = &Occurrence> {
        std::iter::once(&self.newest).chain(&self.older)
    }

    /// These examples, each replaced by what `change` makes of it, in the same order.
    #[must_use]
    pub fn map(self, mut change: impl FnMut(Occurrence) -> Occurrence) -> Self {
        Self {
            newest: change(self.newest),
            older: self.older.into_iter().map(change).collect(),
        }
    }
}

impl TryFrom<Vec<Occurrence>> for Examples {
    type Error = String;

    fn try_from(examples: Vec<Occurrence>) -> Result<Self, Self::Error> {
        if examples.len() > MAX_EXAMPLES {
            return Err(format!("a kind has at most {MAX_EXAMPLES} examples"));
        }
        let mut newest_first = examples.into_iter();
        match newest_first.next() {
            Some(newest) => Ok(Self {
                newest,
                older: newest_first.collect(),
            }),
            None => Err("a kind has at least one example".to_string()),
        }
    }
}

impl From<Examples> for Vec<Occurrence> {
    fn from(examples: Examples) -> Self {
        std::iter::once(examples.newest)
            .chain(examples.older)
            .collect()
    }
}

/// One kind of error: what it is called, how often it occurred, and examples of it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct KindTally {
    /// The name of its newest occurrence, as its row shows it.
    pub name: KindName,
    /// Which kind it is.
    pub signature: KindSignature,
    /// How many times it occurred.
    pub count: OccurrenceCount,
    /// When its newest occurrence happened.
    pub last_occurred_at: DateTime<Utc>,
    /// When it occurred, newest first, at most [`MAX_RECENT_TIMES`] times.
    pub recent: Vec<DateTime<Utc>>,
    /// Its newest occurrences.
    pub examples: Examples,
}

/// Counts `occurrences` by kind, the most recently seen kind first.
///
/// A count is a lower bound when `coverage` says hub did not read everything the query matched.
///
/// # Panics
/// Panics if a kind's figures disagree with one another, which only a bug here can cause.
#[must_use]
pub fn tally(occurrences: Vec<Occurrence>, coverage: Coverage) -> Vec<KindTally> {
    // Each kind starts with the occurrence that created it, so none is empty.
    let mut by_kind: BTreeMap<KindSignature, (Occurrence, Vec<Occurrence>)> = BTreeMap::new();
    for occurrence in occurrences {
        let signature = KindSignature::of(&KindName::of(&occurrence));
        match by_kind.entry(signature) {
            Entry::Vacant(slot) => {
                let _ = slot.insert((occurrence, Vec::new()));
            }
            Entry::Occupied(mut slot) => slot.get_mut().1.push(occurrence),
        }
    }

    let mut kinds: Vec<KindTally> = by_kind
        .into_iter()
        .map(|(signature, (first, rest))| {
            let mut of_kind = rest;
            of_kind.push(first);
            of_kind.sort_by_key(|o| Reverse(o.first_at));
            let total = of_kind.len();
            let count = match coverage {
                Coverage::Complete => OccurrenceCount::Exact(total),
                Coverage::Capped { .. } => OccurrenceCount::AtLeast(total),
            };
            let recent: Vec<DateTime<Utc>> = of_kind
                .iter()
                .take(MAX_RECENT_TIMES)
                .map(|o| o.first_at)
                .collect();
            let mut newest_first = of_kind.into_iter();
            let Some(newest) = newest_first.next() else {
                unreachable!("a kind holds the occurrence that created it");
            };
            let examples = Examples {
                newest,
                older: newest_first.take(MAX_EXAMPLES - 1).collect(),
            };
            let name = KindName::of(examples.newest());
            let last_occurred_at = examples.newest().first_at;

            assert!(
                count.counted() >= examples.all().count(),
                "a kind has no more examples than occurrences"
            );
            assert!(
                recent.len() <= count.counted(),
                "a kind has no more recent times than occurrences"
            );
            assert!(
                recent.windows(2).all(|pair| pair.first() >= pair.last()),
                "a kind's recent times are newest first"
            );
            KindTally {
                name,
                signature,
                count,
                last_occurred_at,
                recent,
                examples,
            }
        })
        .collect();
    kinds.sort_by_key(|kind| Reverse(kind.last_occurred_at));
    kinds
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::monitoring::logs::entries::StreamKey;
    use crate::untrusted::UntrustedText;

    fn at(minute: i64) -> DateTime<Utc> {
        DateTime::from_timestamp(1_800_000_000 + minute * 60, 0).unwrap()
    }

    fn occurrence(minute: i64, message: &str) -> Occurrence {
        Occurrence {
            stream: StreamKey::new("pod-a"),
            first_at: at(minute),
            last_at: at(minute),
            lines: vec![UntrustedText::new(message)],
            line_count: 1,
            record_message: None,
            exception_lines: crate::monitoring::logs::exception_lines::ExceptionLines::InRead,
            final_exception_line: None,
        }
    }

    fn names(kinds: &[KindTally]) -> Vec<&str> {
        kinds.iter().map(|k| k.name.text().expose()).collect()
    }

    #[test]
    fn occurrences_of_one_kind_are_counted_together_whatever_their_values() {
        let kinds = tally(
            vec![
                occurrence(1, "Worker exiting (pid: 7)"),
                occurrence(2, "Worker exiting (pid: 9)"),
                occurrence(3, "Report totals not found in cache"),
            ],
            Coverage::Complete,
        );

        assert_eq!(kinds.len(), 2);
        let worker = kinds
            .iter()
            .find(|k| k.name.text().expose().starts_with("Worker"))
            .unwrap();
        assert_eq!(worker.count, OccurrenceCount::Exact(2));
    }

    #[test]
    fn a_kind_is_named_by_its_newest_occurrence() {
        let kinds = tally(
            vec![
                occurrence(1, "Worker exiting (pid: 7)"),
                occurrence(5, "Worker exiting (pid: 9)"),
            ],
            Coverage::Complete,
        );

        assert_eq!(names(&kinds), vec!["Worker exiting (pid: 9)"]);
        assert_eq!(kinds[0].last_occurred_at, at(5));
    }

    #[test]
    fn the_most_recently_seen_kind_comes_first() {
        let kinds = tally(
            vec![
                occurrence(9, "Product not found"),
                occurrence(1, "Report totals not found in cache"),
                occurrence(4, "Report totals not found in cache"),
                occurrence(6, "Gunicorn worker exited"),
            ],
            Coverage::Complete,
        );

        assert_eq!(
            names(&kinds),
            vec![
                "Product not found",
                "Gunicorn worker exited",
                "Report totals not found in cache"
            ]
        );
    }

    #[test]
    fn a_count_from_a_capped_read_is_a_lower_bound() {
        let kinds = tally(
            vec![occurrence(1, "Product not found")],
            Coverage::Capped { oldest_read: at(0) },
        );

        assert_eq!(kinds[0].count, OccurrenceCount::AtLeast(1));
    }

    #[test]
    fn a_kind_keeps_its_newest_times_and_examples() {
        let occurrences: Vec<Occurrence> = (0..15)
            .map(|minute| occurrence(minute, "Product not found"))
            .collect();

        let kinds = tally(occurrences, Coverage::Complete);

        assert_eq!(kinds[0].count, OccurrenceCount::Exact(15));
        assert_eq!(kinds[0].recent.len(), MAX_RECENT_TIMES);
        assert_eq!(kinds[0].recent[0], at(14));
        let example_times: Vec<DateTime<Utc>> =
            kinds[0].examples.all().map(|o| o.first_at).collect();
        assert_eq!(example_times, vec![at(14), at(13), at(12)]);
    }

    #[test]
    fn nothing_read_is_no_kinds() {
        assert_eq!(tally(vec![], Coverage::Complete), Vec::<KindTally>::new());
    }

    #[test]
    fn a_kind_without_examples_cannot_be_read_from_the_cache() {
        let result = serde_json::from_str::<Examples>("[]");
        assert!(result.is_err());
    }
}
