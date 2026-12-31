use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use super::{find, Ancestor, IssueRef, IssueState, Readiness, Relations, TrackedIssue};

/// An epic `hub.toml` lists as a goal, with every ticket directly under it, open and closed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Epic {
    /// Which issue this is, as `hub.toml` names it.
    pub issue: IssueRef,
    /// Its title.
    pub title: String,
    /// Its page on its tracker.
    pub url: String,
    /// The login of whoever opened it.
    pub author: String,
    /// Whether it is open.
    pub state: IssueState,
    /// Every ticket directly under it, in the tracker's order.
    pub tickets: Vec<Ticket>,
}

/// A ticket directly under an [`Epic`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ticket {
    /// Which issue this is.
    pub issue: IssueRef,
    /// Its title.
    pub title: String,
    /// Its page on its tracker.
    pub url: String,
    /// The login of whoever opened it.
    pub author: String,
    /// What its tracker says has become of it.
    pub status: TicketStatus,
}

/// What a tracker says has become of a ticket.
///
/// Each tracker's client reads its own close reason into this, so no rule or screen does.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum TicketStatus {
    /// Still to do.
    Open {
        /// How many open issues block it, wherever they are, as the tracker counts them.
        open_blockers: u32,
    },
    /// Closed because it was done.
    Landed,
    /// Closed without being done, such as a duplicate.
    ClosedWithoutLanding,
}

/// How far a ticket has got, as the Goals screen shows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TicketProgress {
    /// Open, and nothing open stops it.
    Ready,
    /// Open, and an open blocker stops it.
    Blocked,
    /// Closed because it was done.
    Landed,
    /// Closed without being done.
    ClosedWithoutLanding,
}

/// What a tracker answered when asked for an epic.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EpicLookup {
    /// The epic, whole.
    Found(Epic),
    /// The tracker says it has no such issue, or none it lets hub see.
    NoSuchIssue,
}

impl Epic {
    /// How many of its tickets are still open, blocked or not.
    #[must_use]
    pub fn tickets_left(&self) -> usize {
        self.tickets
            .iter()
            .filter(|ticket| matches!(ticket.status, TicketStatus::Open { .. }))
            .count()
    }

    /// Each ticket with how far it has got, in the tracker's order.
    ///
    /// [`find`] decides which open tickets are blocked, as it does for the goals on Signals. The
    /// epic is taken as the top of its tracker's tree, so its own blockers stop nothing.
    ///
    /// # Panics
    /// Panics if `find` leaves out an open ticket, which only a bug can cause.
    #[must_use]
    pub fn progress(&self) -> Vec<(Ticket, TicketProgress)> {
        let readiness = self.readiness_of_open_tickets();
        self.tickets
            .iter()
            .map(|ticket| {
                let progress = match ticket.status {
                    TicketStatus::Landed => TicketProgress::Landed,
                    TicketStatus::ClosedWithoutLanding => TicketProgress::ClosedWithoutLanding,
                    TicketStatus::Open { .. } => match readiness.get(&ticket.issue) {
                        Some(Readiness::Ready) => TicketProgress::Ready,
                        Some(Readiness::Blocked) => TicketProgress::Blocked,
                        None => unreachable!("find left out {}, an open ticket", ticket.issue),
                    },
                };
                (ticket.clone(), progress)
            })
            .collect()
    }

    fn readiness_of_open_tickets(&self) -> HashMap<IssueRef, Readiness> {
        let epic = TrackedIssue {
            issue: self.issue.clone(),
            relations: Relations::default(),
        };
        let open = self
            .tickets
            .iter()
            .filter_map(|ticket| match ticket.status {
                TicketStatus::Open { open_blockers } => Some(TrackedIssue {
                    issue: ticket.issue.clone(),
                    relations: Relations {
                        ancestors: vec![Ancestor {
                            issue: self.issue.clone(),
                            state: self.state,
                            open_blockers: 0,
                        }],
                        open_blockers,
                        ..Relations::default()
                    },
                }),
                TicketStatus::Landed | TicketStatus::ClosedWithoutLanding => None,
            });
        let tracked: Vec<TrackedIssue> = std::iter::once(epic).chain(open).collect();
        find(&tracked)
            .goals
            .into_iter()
            .flat_map(|goal| goal.children)
            .map(|child| (child.issue, child.readiness))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;
    use crate::pr::RepoSlug;

    fn hub(number: u64) -> IssueRef {
        IssueRef::GitHub {
            repo: RepoSlug::new("ooloth", "hub"),
            number,
        }
    }

    fn ticket(number: u64, status: TicketStatus) -> Ticket {
        Ticket {
            issue: hub(number),
            title: format!("ticket {number}"),
            url: format!("https://github.com/ooloth/hub/issues/{number}"),
            author: "ooloth".to_string(),
            status,
        }
    }

    fn epic(state: IssueState, statuses: &[TicketStatus]) -> Epic {
        Epic {
            issue: hub(1),
            title: "an epic".to_string(),
            url: "https://github.com/ooloth/hub/issues/1".to_string(),
            author: "ooloth".to_string(),
            state,
            tickets: (2..)
                .zip(statuses)
                .map(|(number, status)| ticket(number, *status))
                .collect(),
        }
    }

    const EVERY_STATUS: [TicketStatus; 4] = [
        TicketStatus::Open { open_blockers: 0 },
        TicketStatus::Open { open_blockers: 2 },
        TicketStatus::Landed,
        TicketStatus::ClosedWithoutLanding,
    ];

    #[test]
    fn each_ticket_shows_its_own_progress_in_the_trackers_order() {
        for state in [IssueState::Open, IssueState::Closed] {
            let progress: Vec<(IssueRef, TicketProgress)> = epic(state, &EVERY_STATUS)
                .progress()
                .into_iter()
                .map(|(ticket, progress)| (ticket.issue, progress))
                .collect();
            assert_eq!(
                progress,
                vec![
                    (hub(2), TicketProgress::Ready),
                    (hub(3), TicketProgress::Blocked),
                    (hub(4), TicketProgress::Landed),
                    (hub(5), TicketProgress::ClosedWithoutLanding),
                ]
            );
        }
    }

    #[test]
    fn only_open_tickets_are_left_blocked_or_not() {
        assert_eq!(epic(IssueState::Open, &EVERY_STATUS).tickets_left(), 2);
    }

    #[test]
    fn an_epic_with_no_tickets_has_none_left_and_nothing_to_show() {
        let empty = epic(IssueState::Open, &[]);
        assert_eq!(empty.tickets_left(), 0);
        assert_eq!(empty.progress(), vec![]);
    }

    proptest! {
        /// Signals runs `find` over every open issue hub reads. An epic at the top of that set,
        /// cut out of it as Goals reads one, marks the same tickets blocked. Each ticket has a
        /// blocker count and some issues of its own, and #1 has blockers that stop nothing.
        #[test]
        fn a_top_epics_ticket_is_blocked_exactly_when_it_is_on_signals(
            epic_blockers in 0u32..3,
            tickets in prop::collection::vec((0u32..3, 0u64..3), 0..8),
        ) {
            let above = |issue: u64, open_blockers: u32| Ancestor {
                issue: hub(issue),
                state: IssueState::Open,
                open_blockers,
            };
            let mut everything = vec![TrackedIssue {
                issue: hub(1),
                relations: Relations { open_blockers: epic_blockers, ..Relations::default() },
            }];
            for (number, (blockers, own)) in (2u64..).zip(&tickets) {
                everything.push(TrackedIssue {
                    issue: hub(number),
                    relations: Relations {
                        ancestors: vec![above(1, epic_blockers)],
                        open_blockers: *blockers,
                        ..Relations::default()
                    },
                });
                for nested in 0..*own {
                    everything.push(TrackedIssue {
                        issue: hub(100 * number + nested),
                        relations: Relations {
                            ancestors: vec![above(number, *blockers), above(1, epic_blockers)],
                            ..Relations::default()
                        },
                    });
                }
            }
            let on_signals: Vec<(IssueRef, bool)> = find(&everything)
                .goals
                .into_iter()
                .flat_map(|goal| goal.children)
                .map(|child| (child.issue, child.readiness == Readiness::Blocked))
                .collect();

            let statuses: Vec<TicketStatus> = tickets
                .iter()
                .map(|(open_blockers, _)| TicketStatus::Open { open_blockers: *open_blockers })
                .collect();
            let goal = epic(IssueState::Open, &statuses);
            let on_goals: Vec<(IssueRef, bool)> = goal
                .progress()
                .into_iter()
                .map(|(ticket, progress)| (ticket.issue, progress == TicketProgress::Blocked))
                .collect();

            prop_assert_eq!(on_goals, on_signals);
            prop_assert_eq!(goal.tickets_left(), tickets.len());
        }
    }
}
