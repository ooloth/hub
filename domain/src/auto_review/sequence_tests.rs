//! `decide` driven through random runs of events: requests, re-requests, pull requests leaving
//! the list, tabs opening and closing, launches succeeding, failing or interrupted, restarts, a
//! second TUI on the same record launching sessions of its own, starts that could not be written
//! pausing automatic reviews, and time passing beyond the launch deadline.
//!
//! The model plays the executor's part as `ui/tui/src/auto_review/executor.rs` does: each start is
//! in flight from the moment it is handed out, its row is written `launching` later, off the loop,
//! and its launch is in flight until it reports back. After
//! every decision it checks what automatic reviews promise (decisions 036 and 037), and `decide`
//! checks its own assertions on every call.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use chrono::{DateTime, Duration, TimeZone, Utc};
use proptest::prelude::*;

use super::{decide, AutoReviewSnapshot, ReviewCandidate};
use crate::pr_id::PrId;
use crate::{
    AgentSessionId, AgentStatus, AuthorTrust, AutoReviewConfig, AutoReviewMaxSessions,
    AutoReviewRules, AutoReviewSwitch, Disposition, GitHubAssociation, LaunchOutcome, OpenTabs,
    PrKind, RecordState, RepoSlug, ReviewRequest, ReviewRequestId, SessionKey, SessionRecord,
    StartedBy, TerminalView, TrustedAuthor,
};

const PRS: u64 = 6;

#[derive(Clone, Debug)]
enum Event {
    /// A new request for my review on pull request `pr`, by an author hub trusts or not, on a
    /// draft or not, by name or only through a team.
    Request {
        pr: u64,
        trusted: bool,
        draft: bool,
        by_name: bool,
    },
    /// The pull request leaves the list, such as when it merges.
    Leave { pr: u64 },
    /// The tab on pull request `pr` closes.
    CloseTab { pr: u64 },
    /// I open a session on pull request `pr` by hand, with `v` or `i`.
    OpenByHand { pr: u64 },
    /// The oldest launch in flight reports back.
    LaunchFinishes { opened: bool },
    /// The TUI stops and starts again, losing every launch in flight.
    Restart,
    /// A second TUI on the same record claims the oldest unrecorded eligible request and starts
    /// launching it. This TUI does not have that launch in flight.
    OtherTuiClaims,
    /// The second TUI's oldest launch reports back.
    OtherTuiFinishes { opened: bool },
    /// The oldest start handed out whose row is not written yet writes it, or finds the row
    /// already taken, or reports back refused before writing it.
    Claims { refused: bool },
    /// A start could not check its window or write its row, which pauses automatic reviews.
    StartTrouble,
    /// Time passes beyond the launch deadline.
    TimePasses,
    /// The loop runs `decide` and starts what it says.
    Tick,
}

fn event() -> impl Strategy<Value = Event> {
    prop_oneof![
        3 => (1..=PRS, any::<bool>(), prop::bool::weighted(0.2), prop::bool::weighted(0.8))
            .prop_map(|(pr, trusted, draft, by_name)| Event::Request { pr, trusted, draft, by_name }),
        1 => (1..=PRS).prop_map(|pr| Event::Leave { pr }),
        2 => (1..=PRS).prop_map(|pr| Event::CloseTab { pr }),
        1 => (1..=PRS).prop_map(|pr| Event::OpenByHand { pr }),
        2 => any::<bool>().prop_map(|opened| Event::LaunchFinishes { opened }),
        1 => Just(Event::Restart),
        1 => Just(Event::OtherTuiClaims),
        1 => any::<bool>().prop_map(|opened| Event::OtherTuiFinishes { opened }),
        3 => prop::bool::weighted(0.2).prop_map(|refused| Event::Claims { refused }),
        1 => Just(Event::StartTrouble),
        1 => Just(Event::TimePasses),
        4 => Just(Event::Tick),
    ]
}

fn hub() -> RepoSlug {
    RepoSlug::new("ooloth", "hub")
}

fn label(pr: u64) -> String {
    format!("hub#{pr} (alice): review-code")
}

/// The world `decide` reads: the list, the record, the terminal and the launches in flight.
#[derive(Default)]
struct World {
    max: usize,
    clock: i64,
    next_request: u64,
    listed: BTreeMap<u64, ReviewCandidate>,
    records: Vec<SessionRecord>,
    /// Each open tab, with the launch that opened it, `None` for one I opened by hand.
    tabs: BTreeMap<String, Option<SessionKey>>,
    in_flight: Vec<SessionKey>,
    /// Starts this TUI has handed out whose rows are not written yet.
    unclaimed: Vec<super::AutoStart>,
    /// When a start last could not check its window or write its row.
    trouble: Option<DateTime<Utc>>,
    /// Launches the second TUI is running, which this TUI has no record of in flight.
    other_in_flight: Vec<SessionKey>,
}

fn base() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 12, 15, 0, 0, 0).unwrap()
}

impl World {
    fn now(&self) -> DateTime<Utc> {
        base() + Duration::minutes(self.clock)
    }

    /// Moves the clock on by `minutes`, failing each launch, in either TUI, that has run as long
    /// as a launch may before its TUI gives up on it.
    fn advance(&mut self, minutes: i64) {
        self.clock += minutes;
        let now = self.now();
        let limit = Duration::from_std(crate::LAUNCH_GIVE_UP).unwrap();
        for in_flight in [&mut self.in_flight, &mut self.other_in_flight] {
            in_flight.retain(|key| {
                let row = self
                    .records
                    .iter_mut()
                    .find(|row| &row.key == key)
                    .expect("a launch in flight has its row");
                let expired =
                    row.outcome == LaunchOutcome::Launching && now - row.started_at >= limit;
                if expired {
                    row.outcome = LaunchOutcome::Failed("timed out".to_string());
                }
                !expired
            });
        }
    }

    /// Whether pull request `pr`'s window is one a start handed out here is about to open.
    fn unclaimed_label(&self, label: &str) -> bool {
        self.unclaimed
            .iter()
            .any(|start| start.window_label == label)
    }

    /// Whether `row`'s launch is still running in either TUI.
    fn really_launching(&self, row: &SessionRecord) -> bool {
        self.in_flight.contains(&row.key) || self.other_in_flight.contains(&row.key)
    }

    fn snapshot(&self) -> AutoReviewSnapshot {
        let mut snapshot = self.snapshot_from_the_record();
        snapshot.in_flight = self
            .in_flight
            .iter()
            .map(|key| (key.clone(), label(key.signal.number)))
            .chain(
                self.unclaimed
                    .iter()
                    .map(|start| (start.key(), start.window_label.clone())),
            )
            .map(|(key, window_label)| {
                (
                    key,
                    crate::SessionLaunchInFlight {
                        window_label,
                        phase: crate::LaunchPhase::Running,
                    },
                )
            })
            .collect();
        snapshot.start_trouble = self.trouble.map(|at| super::StartTrouble {
            at,
            reason: "attempt to write a readonly database".to_string(),
        });
        snapshot
    }

    /// What a hub process with none of this TUI's launches in flight reads: the second TUI.
    fn snapshot_from_the_record(&self) -> AutoReviewSnapshot {
        AutoReviewSnapshot {
            candidates: self.listed.values().cloned().collect(),
            config: AutoReviewConfig {
                switch: AutoReviewSwitch::Enabled,
                rules: AutoReviewRules::new(
                    BTreeSet::from([hub()]),
                    AutoReviewMaxSessions::parse(self.max as u64).unwrap(),
                ),
            },
            terminal: TerminalView::Known(OpenTabs::new(
                self.tabs
                    .keys()
                    .map(|tab| (tab.clone(), Some(AgentStatus::Reviewing))),
            )),
            record: RecordState::Readable(self.records.clone()),
            in_flight: std::collections::HashMap::new(),
            now: self.now(),
            start_trouble: None,
        }
    }

    /// Writes a row for `start` as a launch does, in this TUI or the other.
    fn claim(&mut self, start: &super::AutoStart) {
        self.records.push(SessionRecord {
            key: start.key(),
            by: StartedBy::Auto,
            session: AgentSessionId::from_uuid(uuid::Uuid::nil()),
            window_label: start.window_label.clone(),
            outcome: LaunchOutcome::Launching,
            started_at: self.now(),
        });
    }

    /// Ends the oldest launch in `which`, as its report does.
    fn finish(&mut self, other: bool, opened: bool) {
        let in_flight = if other {
            &mut self.other_in_flight
        } else {
            &mut self.in_flight
        };
        if in_flight.is_empty() {
            return;
        }
        let key = in_flight.remove(0);
        let row = self
            .records
            .iter_mut()
            .find(|row| row.key == key)
            .expect("a launch in flight has its row");
        if opened {
            row.outcome = LaunchOutcome::Opened;
            let _ = self.tabs.insert(row.window_label.clone(), Some(key));
        } else {
            row.outcome = LaunchOutcome::Failed("rex window new failed".to_string());
        }
    }

    fn apply(&mut self, event: &Event) -> Result<(), TestCaseError> {
        match event {
            &Event::Request {
                pr,
                trusted,
                draft,
                by_name,
            } => {
                self.advance(1);
                self.next_request += 1;
                let trust = if trusted {
                    AuthorTrust::Trusted(TrustedAuthor::Collaborator)
                } else {
                    AuthorTrust::Untrusted(GitHubAssociation::Reported("CONTRIBUTOR".to_string()))
                };
                let request = by_name.then(|| ReviewRequest {
                    id: ReviewRequestId::parse(&format!("RRE_{}", self.next_request)).unwrap(),
                    requested_at: base() + Duration::minutes(self.clock),
                });
                let _ = self.listed.insert(
                    pr,
                    ReviewCandidate {
                        pr: PrId {
                            repo: hub(),
                            number: pr,
                        },
                        author: "alice".to_string(),
                        kind: PrKind::ToReview,
                        draft,
                        trust,
                        request,
                        asked_by_name: by_name,
                        asked_through_team: !by_name,
                        window_label: Some(label(pr)),
                    },
                );
            }
            &Event::Leave { pr } => {
                let _ = self.listed.remove(&pr);
            }
            &Event::CloseTab { pr } => {
                let _ = self.tabs.remove(&label(pr));
            }
            &Event::OpenByHand { pr } => {
                let _ = self.tabs.entry(label(pr)).or_insert(None);
            }
            &Event::LaunchFinishes { opened } => self.finish(false, opened),
            &Event::OtherTuiFinishes { opened } => self.finish(true, opened),
            &Event::Claims { refused } => self.claim_oldest(refused),
            Event::StartTrouble => self.trouble = Some(self.now()),
            Event::TimePasses => self.advance(7),
            Event::Restart => {
                self.in_flight.clear();
                self.unclaimed.clear();
            }
            // The other TUI decides from the same record, so it claims what `decide` would start
            // there; a claim only adds a row no other has. It cannot see a start this TUI has
            // handed out but not written yet, so claiming then can take the two TUIs past the
            // limit together (#489). That race is left out here: the limit is checked as each TUI
            // can enforce it.
            Event::OtherTuiClaims if !self.unclaimed.is_empty() => {}
            Event::OtherTuiClaims => {
                let view = decide(&self.snapshot_from_the_record());
                if let Some(start) = view.starts.first().cloned() {
                    if self.records.iter().all(|row| row.key != start.key()) {
                        self.claim(&start);
                        self.other_in_flight.push(start.key());
                    }
                }
            }
            Event::Tick => self.tick()?,
        }
        Ok(())
    }

    /// Writes the row of the oldest start handed out here, as its task does off the loop, unless
    /// the start is refused first or another TUI already holds the row.
    fn claim_oldest(&mut self, refused: bool) {
        if self.unclaimed.is_empty() {
            return;
        }
        let start = self.unclaimed.remove(0);
        if refused || self.records.iter().any(|row| row.key == start.key()) {
            return;
        }
        self.claim(&start);
        self.in_flight.push(start.key());
    }

    /// Plays the executor for each start, checking what it must never do.
    fn start_all(&mut self, starts: &[super::AutoStart]) -> Result<(), TestCaseError> {
        for start in starts {
            let candidate = &self.listed[&start.pr.number];
            // Only a trusted author's by-name request on a ready pull request.
            prop_assert!(
                candidate.trust.is_trusted(),
                "an untrusted author's request started"
            );
            prop_assert!(!candidate.draft, "a draft started");
            prop_assert_eq!(candidate.request.as_ref(), Some(&start.request));
            // The executor's vacancy check: decide never starts on top of an open tab.
            prop_assert!(
                !self.tabs.contains_key(&start.window_label),
                "a start found its tab open"
            );
            // P3: no trigger gets two sessions.
            prop_assert!(
                self.records.iter().all(|row| row.key != start.key()),
                "a request started twice"
            );
            prop_assert!(
                self.unclaimed
                    .iter()
                    .all(|other| other.key() != start.key()),
                "a request handed out twice before its row was written"
            );
            self.unclaimed.push(start.clone());
        }

        Ok(())
    }

    /// A pause stops starts and nothing else: a session whose tab is open still shows it.
    fn check_pause(&self, view: &super::AutoReviewView) -> Result<(), TestCaseError> {
        if matches!(view.mode, crate::AutoReviewMode::Paused(_)) {
            prop_assert!(
                view.starts.is_empty(),
                "a paused decision started a session"
            );
            for candidate in self.listed.values() {
                if self.tabs.contains_key(&label(candidate.pr.number)) {
                    prop_assert!(
                        matches!(
                            view.dispositions.get(&candidate.pr),
                            Some(
                                Disposition::Open { .. }
                                    | Disposition::Manual {
                                        session: Some(_),
                                        ..
                                    }
                            )
                        ),
                        "a paused decision hid the open session on {}",
                        candidate.pr
                    );
                }
            }
        }
        Ok(())
    }

    /// Checks the limit against what really opened or is opening sessions.
    fn check_limit(&self) -> Result<(), TestCaseError> {
        // P4: automatic sessions open or starting never exceed the limit, in both TUIs together
        // outside the claim race `OtherTuiClaims` leaves out,
        // counted from what really opened them, which hub cannot always tell apart from a tab I
        // opened under the same name.
        let truly_open: BTreeSet<&str> = self
            .tabs
            .iter()
            .filter(|(_, opener)| opener.is_some())
            .map(|(tab, _)| tab.as_str())
            .chain(
                self.records
                    .iter()
                    .filter(|row| self.really_launching(row))
                    .map(|row| row.window_label.as_str()),
            )
            .chain(
                self.unclaimed
                    .iter()
                    .map(|start| start.window_label.as_str()),
            )
            .collect();
        prop_assert!(
            truly_open.len() <= self.max,
            "{} automatic sessions open with a limit of {}",
            truly_open.len(),
            self.max
        );
        Ok(())
    }

    /// Runs `decide`, plays the executor, and checks the properties.
    fn tick(&mut self) -> Result<(), TestCaseError> {
        let snapshot = self.snapshot();
        let view = decide(&snapshot);

        self.start_all(&view.starts)?;

        self.check_pause(&view)?;

        self.check_limit()?;
        // A launch that may still be running in some TUI: in flight in this one, or `launching`
        // and younger than the launch deadline.
        let now = self.now();
        let starting = |row: &SessionRecord| {
            !matches!(row.outcome, LaunchOutcome::Failed(_))
                && (self.in_flight.contains(&row.key) || row.may_still_be_launching(now))
        };
        // What hub counts: an automatic session that did not fail, with its tab open or its launch
        // starting. Never fewer than really opened.
        let occupied: BTreeSet<&str> = self
            .records
            .iter()
            .filter(|row| row.by == StartedBy::Auto)
            .filter(|row| !matches!(row.outcome, LaunchOutcome::Failed(_)))
            .filter(|row| self.tabs.contains_key(&row.window_label) || starting(row))
            .map(|row| row.window_label.as_str())
            .chain(
                self.unclaimed
                    .iter()
                    .map(|start| start.window_label.as_str()),
            )
            .collect();

        // A launching row reads starting only while it is younger than the launch deadline, or
        // this TUI has it in flight.
        for row in &self.records {
            let shows_starting = matches!(
                view.dispositions.get(&row.key.signal),
                Some(Disposition::Starting)
            ) && self.listed.values().any(|candidate| {
                candidate.pr == row.key.signal
                    && candidate
                        .request
                        .as_ref()
                        .map(|r| super::request_key(&candidate.pr, r))
                        == Some(row.key.clone())
            });
            if shows_starting && row.outcome == LaunchOutcome::Launching {
                prop_assert!(
                    starting(row) || view.starts.iter().any(|start| start.key() == row.key),
                    "a launching row past the deadline read as starting"
                );
            }
        }

        // An eligible request starts before any newer one.
        let queued: Vec<&ReviewCandidate> = self
            .listed
            .values()
            .filter(|candidate| {
                matches!(
                    view.dispositions.get(&candidate.pr),
                    Some(Disposition::Queued { .. })
                )
            })
            .collect();
        for start in &view.starts {
            for waiting in &queued {
                let waiting_at = waiting.request.as_ref().unwrap().requested_at;
                prop_assert!(
                    start.request.requested_at <= waiting_at,
                    "a newer request started before an older one"
                );
            }
        }

        // With room free, every eligible unrecorded request starts. Eligible is worked out here
        // from the world, not read from the dispositions, so a `decide` that starts nothing fails.
        let recorded: HashSet<&SessionKey> = self.records.iter().map(|row| &row.key).collect();
        let still_eligible = self
            .listed
            .values()
            .filter(|candidate| candidate.trust.is_trusted() && !candidate.draft)
            .filter(|candidate| !self.tabs.contains_key(&label(candidate.pr.number)))
            .filter(|candidate| !self.unclaimed_label(&label(candidate.pr.number)))
            // A window an earlier launch may still be opening holds a new request back.
            .filter(|candidate| {
                !self
                    .records
                    .iter()
                    .any(|row| row.window_label == label(candidate.pr.number) && starting(row))
            })
            .filter(|candidate| match &candidate.request {
                Some(request) => !recorded.contains(&super::request_key(&candidate.pr, request)),
                None => false,
            })
            .count();
        if occupied.len() < self.max && !matches!(view.mode, crate::AutoReviewMode::Paused(_)) {
            prop_assert_eq!(
                still_eligible,
                0,
                "requests left waiting with room for {} more",
                self.max - occupied.len()
            );
        }
        prop_assert_eq!(queued.len(), still_eligible.min(queued.len()));
        Ok(())
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]

    #[test]
    fn over_any_run_of_events_automatic_reviews_keep_their_promises(
        max in 1usize..=3,
        events in prop::collection::vec(event(), 1..80),
    ) {
        let mut world = World { max, ..World::default() };
        for event in events {
            world.apply(&event)?;
        }
        world.apply(&Event::Tick)?;
    }
}
