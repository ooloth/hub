//! Everyone who reviewed a pull request, and where each of them stands on it.
//!
//! GitHub offers a reviewer three choices: approve, request changes, or comment. A reviewer's
//! latest approval or request for changes is where they stand, since GitHub keeps counting an
//! approval after a later comment review: on cli/cli#15159, `BagToad` approved and then left a
//! comment review, and its `reviewDecision` stayed `APPROVED` and `latestOpinionatedReviews` kept
//! the approval (read 2026-12-15). Someone who has only ever commented stands at commented.
use std::collections::HashSet;

use crate::pr_activity::{Opinion, Participant, PrActivity};

/// Where a reviewer stands on a pull request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stance {
    /// Their latest verdict approved it.
    Approved,
    /// Their latest verdict asked for changes.
    ChangesRequested,
    /// They left comment reviews and no verdict.
    Commented,
}

impl Stance {
    /// Every stance, in the order they are shown.
    pub const ALL: [Self; 3] = [Self::Approved, Self::ChangesRequested, Self::Commented];
}

/// Someone who reviewed a pull request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reviewer {
    /// Who they are.
    pub by: Participant,
    /// Where they stand.
    pub stance: Stance,
}

impl PrActivity {
    /// Everyone who reviewed the pull request, each once: those with a verdict first, in the order
    /// GitHub gave them, then those who only commented.
    ///
    /// # Panics
    /// When someone would be listed twice, which only a bug in how the activity was read can
    /// cause.
    #[must_use]
    pub fn reviewers(&self) -> Vec<Reviewer> {
        let judged: HashSet<&Participant> = self.verdicts.iter().map(|v| &v.by).collect();
        let verdicts = self.verdicts.iter().map(|verdict| Reviewer {
            by: verdict.by.clone(),
            stance: stance_of(verdict.opinion),
        });
        let only_commented = self
            .commenters
            .iter()
            .filter(|commenter| !judged.contains(commenter))
            .map(|commenter| Reviewer {
                by: commenter.clone(),
                stance: Stance::Commented,
            });
        let reviewers: Vec<Reviewer> = verdicts.chain(only_commented).collect();
        let mut listed = HashSet::new();
        for reviewer in &reviewers {
            assert!(
                listed.insert(&reviewer.by),
                "{:?} is listed as a reviewer twice",
                reviewer.by
            );
        }
        reviewers
    }
}

const fn stance_of(opinion: Opinion) -> Stance {
    match opinion {
        Opinion::Approved => Stance::Approved,
        Opinion::ChangesRequested => Stance::ChangesRequested,
    }
}

#[cfg(test)]
mod tests {
    use chrono::DateTime;
    use proptest::prelude::*;

    use super::*;
    use crate::pr_activity::LatestVerdict;

    fn person(login: &str) -> Participant {
        Participant::Person(login.to_string())
    }

    fn verdict(by: Participant, opinion: Opinion) -> LatestVerdict {
        LatestVerdict {
            by,
            opinion,
            at: DateTime::UNIX_EPOCH,
        }
    }

    #[test]
    fn a_comment_review_after_an_approval_leaves_the_reviewer_approved() {
        // cli/cli#15159: BagToad approved, then submitted a comment review.
        let activity = PrActivity {
            verdicts: vec![verdict(person("BagToad"), Opinion::Approved)],
            commenters: vec![person("BagToad")],
            ..PrActivity::default()
        };

        assert_eq!(
            activity.reviewers(),
            vec![Reviewer {
                by: person("BagToad"),
                stance: Stance::Approved,
            }]
        );
    }

    #[test]
    fn someone_who_only_commented_stands_at_commented() {
        let activity = PrActivity {
            commenters: vec![Participant::Me],
            ..PrActivity::default()
        };

        assert_eq!(
            activity.reviewers(),
            vec![Reviewer {
                by: Participant::Me,
                stance: Stance::Commented,
            }]
        );
    }

    #[test]
    fn verdicts_come_before_comments() {
        let activity = PrActivity {
            verdicts: vec![
                verdict(person("ada"), Opinion::ChangesRequested),
                verdict(Participant::Bot("rex".to_string()), Opinion::Approved),
            ],
            commenters: vec![person("grace"), person("ada")],
            ..PrActivity::default()
        };

        assert_eq!(
            activity.reviewers(),
            vec![
                Reviewer {
                    by: person("ada"),
                    stance: Stance::ChangesRequested,
                },
                Reviewer {
                    by: Participant::Bot("rex".to_string()),
                    stance: Stance::Approved,
                },
                Reviewer {
                    by: person("grace"),
                    stance: Stance::Commented,
                },
            ]
        );
    }

    #[test]
    fn nobody_reviewed_means_no_reviewers() {
        assert_eq!(PrActivity::default().reviewers(), Vec::<Reviewer>::new());
    }

    /// Someone from a small pool, so that verdicts and commenters often overlap.
    fn anyone() -> impl Strategy<Value = Participant> {
        prop_oneof![
            Just(Participant::Me),
            (0..4u8).prop_map(|n| Participant::Person(format!("person-{n}"))),
            (0..2u8).prop_map(|n| Participant::Bot(format!("bot-{n}"))),
        ]
    }

    /// Up to `max` different people, each once, as the client reads them.
    fn distinct(max: usize) -> impl Strategy<Value = Vec<Participant>> {
        prop::collection::vec(anyone(), 0..=max).prop_map(|mut people| {
            let mut seen = Vec::new();
            people.retain(|p| {
                let new = !seen.contains(p);
                seen.push(p.clone());
                new
            });
            people
        })
    }

    fn opinion() -> impl Strategy<Value = Opinion> {
        prop_oneof![Just(Opinion::Approved), Just(Opinion::ChangesRequested)]
    }

    proptest! {
        #[test]
        fn everyone_who_reviewed_is_listed_once_where_their_latest_verdict_puts_them(
            judges in distinct(7).prop_flat_map(|people| {
                let n = people.len();
                (Just(people), prop::collection::vec(opinion(), n))
            }),
            commenters in distinct(7),
        ) {
            let (people, opinions) = judges;
            let activity = PrActivity {
                verdicts: people
                    .iter()
                    .cloned()
                    .zip(opinions.iter().copied())
                    .map(|(by, opinion)| verdict(by, opinion))
                    .collect(),
                commenters: commenters.clone(),
                ..PrActivity::default()
            };

            let reviewers = activity.reviewers();

            for (by, opinion) in people.iter().zip(&opinions) {
                let expected = match opinion {
                    Opinion::Approved => Stance::Approved,
                    Opinion::ChangesRequested => Stance::ChangesRequested,
                };
                let listed: Vec<Stance> = reviewers
                    .iter()
                    .filter(|r| &r.by == by)
                    .map(|r| r.stance)
                    .collect();
                prop_assert_eq!(listed, vec![expected]);
            }
            for by in commenters.iter().filter(|c| !people.contains(c)) {
                let listed: Vec<Stance> = reviewers
                    .iter()
                    .filter(|r| &r.by == by)
                    .map(|r| r.stance)
                    .collect();
                prop_assert_eq!(listed, vec![Stance::Commented]);
            }
            let everyone = people.len() + commenters.iter().filter(|c| !people.contains(c)).count();
            prop_assert_eq!(reviewers.len(), everyone);
        }
    }
}
