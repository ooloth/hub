use crate::{AgentSessionId, TerminalView};

/// What an automatic session that closed before a listing could show its tab is recorded as
/// having failed with.
pub const CLOSED_AT_ONCE: &str = "the session closed as soon as it opened";

/// An automatic session launch this TUI has started and not yet seen settle.
///
/// It lasts from the moment the start is handed out until its launch reports back, and, when the
/// launch reports its window open, until a listing of the terminal taken after that report shows
/// whether the tab is there.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SessionLaunchInFlight {
    /// What the terminal will call the session's window.
    pub window_label: String,
    /// How far the launch has got.
    pub phase: LaunchPhase,
}

/// How far a launch in flight has got.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum LaunchPhase {
    /// Checking its window, writing its row or launching. Nothing has reported back.
    Running,
    /// It reported its window open as `session`, and no listing started at or after poll number
    /// `first_poll` has answered yet.
    AwaitingListing {
        /// The session it recorded.
        session: AgentSessionId,
        /// The first terminal poll that started after the report.
        first_poll: u64,
    },
}

/// What a listing of the terminal says about a launch in flight.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum AfterListing {
    /// The listing cannot settle it: it is still running, the listing started before its report,
    /// or the terminal could not be listed.
    StillAwaiting,
    /// Its tab is there.
    Seen,
    /// Its tab is not there, so the session `session` closed as soon as it opened.
    Vanished {
        /// The session to record as failed.
        session: AgentSessionId,
    },
}

impl SessionLaunchInFlight {
    /// What the listing from poll number `poll`, which saw `view`, settles about this launch.
    #[must_use]
    pub fn after_listing(&self, poll: u64, view: &TerminalView) -> AfterListing {
        let LaunchPhase::AwaitingListing {
            session,
            first_poll,
        } = &self.phase
        else {
            return AfterListing::StillAwaiting;
        };
        if poll < *first_poll {
            return AfterListing::StillAwaiting;
        }
        match view {
            TerminalView::Known(tabs) if tabs.contains(&self.window_label) => AfterListing::Seen,
            TerminalView::Known(_) => AfterListing::Vanished { session: *session },
            TerminalView::Unknown | TerminalView::Unavailable(_) => AfterListing::StillAwaiting,
        }
    }
}

#[cfg(test)]
mod tests {
    use rstest::rstest;

    use super::*;
    use crate::{OpenTabs, TerminalProblem};

    const LABEL: &str = "hub#12 (alice): review-code";

    fn session() -> AgentSessionId {
        AgentSessionId::from_uuid(uuid::Uuid::from_u128(7))
    }

    fn awaiting(first_poll: u64) -> SessionLaunchInFlight {
        SessionLaunchInFlight {
            window_label: LABEL.to_string(),
            phase: LaunchPhase::AwaitingListing {
                session: session(),
                first_poll,
            },
        }
    }

    fn listing(open: &[&str]) -> TerminalView {
        TerminalView::Known(OpenTabs::new(
            open.iter().map(|label| ((*label).to_string(), None)),
        ))
    }

    #[rstest]
    #[case::a_listing_from_after_the_report_with_the_tab_sees_it(
        awaiting(5),
        5,
        listing(&[LABEL]),
        AfterListing::Seen
    )]
    #[case::a_listing_from_after_the_report_without_the_tab_finds_it_vanished(
        awaiting(5),
        6,
        listing(&["hub#13 (bob): review-code"]),
        AfterListing::Vanished { session: session() }
    )]
    #[case::a_listing_that_started_before_the_report_settles_nothing(
        awaiting(5),
        4,
        listing(&[]),
        AfterListing::StillAwaiting
    )]
    #[case::an_unavailable_terminal_settles_nothing(
        awaiting(5),
        5,
        TerminalView::Unavailable(TerminalProblem::new("rex ls failed")),
        AfterListing::StillAwaiting
    )]
    #[case::a_launch_still_running_is_not_settled_by_a_listing(
        SessionLaunchInFlight { window_label: LABEL.to_string(), phase: LaunchPhase::Running },
        9,
        listing(&[]),
        AfterListing::StillAwaiting
    )]
    fn a_listing_settles_a_launch_only_once_it_could_show_the_tab(
        #[case] launch: SessionLaunchInFlight,
        #[case] poll: u64,
        #[case] view: TerminalView,
        #[case] expected: AfterListing,
    ) {
        assert_eq!(launch.after_listing(poll, &view), expected);
    }
}
