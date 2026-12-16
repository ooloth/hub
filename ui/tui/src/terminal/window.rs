//! The windows hub opens, found by name or label: claiming one (finding it if it is open, or the
//! right to open it), bringing one into view, reading what each PR's review session is doing, and
//! what the status bar says about each.

use super::detect::Terminal;
use super::rex::SessionWindows;
use super::{rex, tmux};
use anyhow::Result;
use domain::pr_id::PrId;
use domain::{AgentStatus, InvestigationWindow, RexLabel, RexSessionId};
use std::collections::HashMap;
use std::path::Path;

/// The right to open one window, given out only for a name the terminal did
/// not already have.
///
/// `open` is a method on this type and nothing else constructs it, so "open a
/// window without having looked for it" is not expressible, and neither is
/// "open a window somewhere other than where it was looked for": the place
/// `claim` searched travels inside the claim.
///
/// Vacant *when checked*. tmux and Rex both permit duplicate window names and
/// nothing stops one appearing in between, so this type forces the check rather
/// than proving the result still holds. For a single-user TUI that race is not
/// worth closing.
pub(crate) struct VacantWindow {
    target: Target,
    window: InvestigationWindow,
}

/// Where a vacant window will open.
enum Target {
    /// A new tmux window in the TUI's tmux session.
    Tmux,
    /// A new tab in the session that holds the TUI's pane, as the listing hub
    /// searched named it.
    Rex(RexSessionId),
}

impl Target {
    /// What `window` is called where it opens: its tmux name in tmux, and its label in Rex
    /// (decision 035).
    fn name_of(&self, window: &InvestigationWindow) -> String {
        match self {
            Self::Tmux => window.to_string(),
            Self::Rex(_) => window.label().as_str().to_string(),
        }
    }
}

/// What became of a request for a window.
pub(crate) enum WindowClaim {
    /// The terminal already had the window.
    Reused(WindowPlace),
    /// The terminal did not have the window. Only this can be opened.
    Vacant(VacantWindow),
}

/// Where a window is once hub has found or opened it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum WindowPlace {
    /// tmux has brought the window into view.
    InView,
    /// A new Rex tab opened in the background, beside the TUI.
    Opened(RexLabel),
    /// The Rex tab was already open, and is left where it is.
    AlreadyOpen(RexLabel),
}

impl WindowPlace {
    /// What the status bar says, when the user cannot see the window.
    ///
    /// A Rex tab never comes into view, so without this a launch that worked
    /// would look the same as a keypress that did nothing.
    pub(crate) fn notice(&self) -> Option<String> {
        match self {
            Self::InView => None,
            Self::Opened(label) => Some(format!("Opened {label}")),
            Self::AlreadyOpen(label) => Some(format!("Already open: {label}")),
        }
    }
}

/// What the status bar says after a launch, if anything.
///
/// A failure shows its whole chain, because the cause, such as `rex`'s stderr, sits below the
/// context that names what failed, and the status bar is the only place a launch error goes.
pub(crate) fn launch_notice(result: Result<WindowPlace>) -> Option<String> {
    match result {
        Ok(place) => place.notice(),
        Err(err) => Some(format!("{err:#}")),
    }
}

/// Finds `window` if the enclosing terminal already has it, or hands back the
/// right to open it.
///
/// In tmux a found window is brought into view. In Rex it is left as it is,
/// because hub can't bring a Rex tab into view without Remote Control
/// (decision 032, whose background tabs 035 keeps), and it is looked for only
/// in the session that holds the TUI's pane (decision 035).
///
/// A `Reused` claim means the caller is done, and every step the caller would
/// otherwise take (fetching, creating a worktree, writing a prompt) is skipped.
///
/// `purpose` names what the caller was trying to do, so a missing terminal
/// stays actionable.
pub(crate) fn claim(window: &InvestigationWindow, purpose: &str) -> Result<WindowClaim> {
    let terminal = Terminal::detect(
        std::env::var("TMUX").ok().as_deref(),
        std::env::var("REX_BLOCK").ok().as_deref(),
        purpose,
    )?;

    match terminal {
        Terminal::Tmux => match find_window(&tmux::open_windows()?, &window.to_string()) {
            Some(id) => {
                tmux::select_window(&id)?;
                Ok(WindowClaim::Reused(WindowPlace::InView))
            }
            None => Ok(WindowClaim::Vacant(VacantWindow {
                target: Target::Tmux,
                window: window.clone(),
            })),
        },
        Terminal::Rex(pane) => Ok(claim_in_rex(window, rex::open_windows(&pane)?)),
    }
}

/// What became of a request to see a session's window.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum Shown {
    /// tmux brought the window into view, or the Rex app now shows its tab.
    InView,
    /// None of the windows asked for is open.
    NotOpen,
}

/// Brings the first of `windows` that is open into view, trying them in order.
///
/// In tmux the window is selected. In Rex the app is asked to show the tab, which needs Remote
/// Control (decision 038), and only the session that holds the TUI's pane is searched
/// (decision 035).
///
/// `purpose` names what the caller was trying to do, so a missing terminal stays actionable.
pub(crate) fn show(windows: &[InvestigationWindow], purpose: &str) -> Result<Shown> {
    let terminal = Terminal::detect(
        std::env::var("TMUX").ok().as_deref(),
        std::env::var("REX_BLOCK").ok().as_deref(),
        purpose,
    )?;

    match terminal {
        Terminal::Tmux => {
            let names: Vec<String> = windows.iter().map(ToString::to_string).collect();
            match first_open(&tmux::open_windows()?, &names) {
                Some(id) => {
                    tmux::select_window(&id)?;
                    Ok(Shown::InView)
                }
                None => Ok(Shown::NotOpen),
            }
        }
        Terminal::Rex(pane) => {
            let SessionWindows {
                session,
                windows: open,
            } = rex::open_windows(&pane)?;
            let labels: Vec<String> = windows
                .iter()
                .map(|window| window.label().as_str().to_string())
                .collect();
            match first_open(&open, &labels) {
                Some(id) => {
                    rex::show_window(&session, &id)?;
                    Ok(Shown::InView)
                }
                None => Ok(Shown::NotOpen),
            }
        }
    }
}

/// What each pull request's agent session is doing, for the sessions open beside the TUI.
///
/// `wanted` pairs each pull request with the window its review session would open in. In Rex the
/// state comes from each tab's `program_status`. tmux reports no state, and a PR's review shares
/// its window name with its investigation, so an open tmux window reads only as open. With
/// neither terminal around the TUI there is nothing to look in, so nothing is open.
pub(crate) fn agent_statuses(
    wanted: &[(PrId, InvestigationWindow)],
) -> Result<HashMap<PrId, AgentStatus>> {
    let tmux = std::env::var("TMUX").ok();
    let rex_block = std::env::var("REX_BLOCK").ok();
    if tmux.is_none() && rex_block.is_none() {
        return Ok(HashMap::new());
    }
    match Terminal::detect(tmux.as_deref(), rex_block.as_deref(), "show agent sessions")? {
        Terminal::Tmux => Ok(statuses_in_tmux(wanted, &tmux::open_windows()?)),
        Terminal::Rex(pane) => {
            let labels: Vec<String> = wanted
                .iter()
                .map(|(_, window)| window.label().as_str().to_string())
                .collect();
            Ok(statuses_in_rex(wanted, &rex::tab_states(&pane, &labels)?))
        }
    }
}

/// Each wanted pull request whose window tmux has open, as open.
fn statuses_in_tmux(
    wanted: &[(PrId, InvestigationWindow)],
    open: &[OpenWindow],
) -> HashMap<PrId, AgentStatus> {
    wanted
        .iter()
        .filter(|(_, window)| find_window(open, &window.to_string()).is_some())
        .map(|(pr, _)| (pr.clone(), AgentStatus::Open))
        .collect()
}

/// Each wanted pull request whose tab Rex has open, with the status its state stands for.
fn statuses_in_rex(
    wanted: &[(PrId, InvestigationWindow)],
    states: &HashMap<String, Option<String>>,
) -> HashMap<PrId, AgentStatus> {
    wanted
        .iter()
        .filter_map(|(pr, window)| {
            let state = states.get(window.label().as_str())?;
            Some((pr.clone(), AgentStatus::of_rex_state(state.as_deref())))
        })
        .collect()
}

/// The id of the first window named in `names`, taken in that order, that is open.
fn first_open(open: &[OpenWindow], names: &[String]) -> Option<String> {
    names.iter().find_map(|name| find_window(open, name))
}

/// What Rex says when its app takes no actions because Remote Control is off, as Rex 1.0.1 words
/// it: `Error: Rex.app is not accepting actions. Turn on Remote Control in its Settings under
/// General.` (seen 2026-12-15).
const REMOTE_CONTROL_OFF: &str = "not accepting actions";

/// What the status bar says after a request to see `subject`'s session, if anything.
///
/// A window brought into view needs no words. Rex's refusal while Remote Control is off becomes
/// the one step that fixes it, because its own wording runs past the status bar. Any other
/// failure, or that one if Rex rewords it, shows its whole chain, so nothing is hidden when the
/// wording does not match.
pub(crate) fn show_notice(result: Result<Shown>, subject: &str) -> Option<String> {
    match result {
        Ok(Shown::InView) => None,
        Ok(Shown::NotOpen) => Some(format!("No agent session open for {subject}")),
        Err(err) if format!("{err:#}").contains(REMOTE_CONTROL_OFF) => {
            Some("Turn on Remote Control in Rex (Settings → General) to switch tabs".to_string())
        }
        Err(err) => Some(format!("couldn't show the session for {subject}: {err:#}")),
    }
}

/// The claim for `window` in Rex, given the session that holds the TUI's pane and the tabs
/// open in it.
///
/// Separate from `claim` so the choice between the two outcomes is tested
/// without a Rex server.
fn claim_in_rex(window: &InvestigationWindow, listing: SessionWindows) -> WindowClaim {
    let SessionWindows { session, windows } = listing;
    match find_window(&windows, window.label().as_str()) {
        Some(_) => WindowClaim::Reused(WindowPlace::AlreadyOpen(window.label().clone())),
        None => WindowClaim::Vacant(VacantWindow {
            target: Target::Rex(session),
            window: window.clone(),
        }),
    }
}

impl VacantWindow {
    /// Opens the window and runs `command` in it, returning where it is.
    ///
    /// A tmux window becomes the one in view. A Rex tab opens in the
    /// background (decision 035). Taking `self` by value spends the claim, so
    /// one check cannot open two windows.
    pub(crate) fn open(
        self,
        cwd: Option<&Path>,
        env: &[(String, String)],
        command: &str,
    ) -> Result<WindowPlace> {
        assert!(!command.is_empty(), "window command must not be empty");

        let Self { target, window } = self;
        let name = target.name_of(&window);
        match target {
            Target::Tmux => {
                tmux::new_window(&name, cwd, env, command)?;
                Ok(WindowPlace::InView)
            }
            Target::Rex(session) => {
                rex::new_window(&session, &name, cwd, env, command)?;
                Ok(WindowPlace::Opened(window.label().clone()))
            }
        }
    }
}

/// A window the terminal currently has open.
#[derive(Debug)]
pub(super) struct OpenWindow {
    /// The terminal's own handle for the window, like tmux's `@7` or Rex's
    /// `window:<uuid>`. Stable while the window lives and, unlike the name,
    /// safe to use as a target.
    pub(super) id: String,
    pub(super) name: String,
}

/// The id of the window called `name`, if the terminal has one: the tmux name in tmux, and the
/// tab's label in Rex (decision 035).
///
/// Comparison is on the whole name in both directions: a substring match would
/// let `hub:pr:33` find `hub:pr:330`, or the reverse, and hijacking another
/// investigation's window is worse than opening a second one.
fn find_window(open: &[OpenWindow], name: &str) -> Option<String> {
    open.iter()
        .find(|candidate| candidate.name == name)
        .map(|candidate| candidate.id.clone())
}

#[cfg(test)]
mod tests {
    use super::{
        claim_in_rex, find_window, first_open, launch_notice, show_notice, statuses_in_rex,
        statuses_in_tmux, OpenWindow, Shown, Target, WindowClaim, WindowPlace,
    };
    use crate::terminal::rex::SessionWindows;
    use anyhow::Context as _;
    use domain::{
        Authorship, GitHubLogin, InvestigationWindow, PrWindowActivity, RepoSlug, ReviewSkill,
        RexSessionId, WindowProject,
    };
    use proptest::prelude::*;
    use rstest::rstest;

    fn hub() -> domain::ProjectShortName {
        short("hub")
    }

    fn on_pr(
        short: &domain::ProjectShortName,
        number: u64,
        activity: PrWindowActivity,
    ) -> InvestigationWindow {
        InvestigationWindow::pr(
            &WindowProject::new(short.clone(), repo_slug()),
            number,
            &Authorship::Theirs(GitHubLogin::parse("alice").unwrap()),
            activity,
        )
    }

    /// The tmux name of `short`'s investigation of pull request `number`.
    fn pr_name(short: &domain::ProjectShortName, number: u64) -> String {
        on_pr(short, number, PrWindowActivity::Investigate).to_string()
    }

    fn short(name: &str) -> domain::ProjectShortName {
        domain::ProjectShortName::parse(name).unwrap()
    }

    fn repo_slug() -> RepoSlug {
        "ooloth/hub".parse().unwrap()
    }

    /// Window ids are irrelevant to every test that only asks whether a name
    /// matched, so they are generated rather than spelled out.
    fn open(names: &[&str]) -> Vec<OpenWindow> {
        names
            .iter()
            .enumerate()
            .map(|(i, name)| OpenWindow {
                id: format!("@{i}"),
                name: (*name).to_string(),
            })
            .collect()
    }

    #[test]
    fn a_window_already_open_is_found_by_its_id() {
        let windows = open(&["nvim", "hub:pr:330", "shell"]);
        assert_eq!(
            find_window(&windows, &pr_name(&hub(), 330)),
            Some("@1".to_string())
        );
    }

    #[test]
    fn an_empty_window_list_reports_not_open() {
        assert_eq!(find_window(&[], &pr_name(&hub(), 330)), None);
    }

    #[test]
    fn an_unrelated_window_list_reports_not_open() {
        let windows = open(&["nvim", "claude.exe", "just-", "scripts:ci:lint"]);
        assert_eq!(find_window(&windows, &pr_name(&hub(), 330)), None);
    }

    /// The open window is longer or shorter than the one being looked for, so
    /// this fails against a substring match in either direction.
    #[rstest]
    #[case("hub:pr:33")]
    #[case("hub:pr:3300")]
    #[case("hub:pr:330:extra")]
    #[case("x-hub:pr:330")]
    fn a_neighbouring_window_name_is_not_a_match(#[case] open_name: &str) {
        let windows = open(&[open_name]);
        assert_eq!(find_window(&windows, &pr_name(&hub(), 330)), None);
    }

    /// A pull request's lazygit window shares its project and number with the
    /// investigation, so only the kind segment stops a lookup switching to it.
    #[test]
    fn a_pull_requests_lazygit_window_is_not_its_investigation_window() {
        let windows = open(&[&on_pr(&hub(), 330, PrWindowActivity::Lazygit).to_string()]);
        assert_eq!(find_window(&windows, &pr_name(&hub(), 330)), None);
    }

    /// The id is what the terminal is told to switch to, so the wrong one switches to the
    /// wrong window.
    #[test]
    fn the_id_returned_belongs_to_the_matching_window() {
        let windows = vec![
            OpenWindow {
                id: "@4".to_string(),
                name: "hub:pr:12".to_string(),
            },
            OpenWindow {
                id: "@9".to_string(),
                name: "hub:pr:330".to_string(),
            },
        ];
        assert_eq!(
            find_window(&windows, &pr_name(&hub(), 330)),
            Some("@9".to_string())
        );
    }

    proptest! {
        /// Whatever else the terminal happens to have open, the window hub is looking
        /// for is found when it is there.
        #[test]
        fn a_window_is_found_among_any_other_windows(
            repo in "[a-z]{1,8}(-[a-z]{1,4}){0,2}",
            number in 1u64..=100_000,
            others in prop::collection::vec("[a-z:0-9-]{0,20}", 0..6),
        ) {
            let window = pr_name(&short(&repo), number);
            let mut names: Vec<String> = others;
            names.push(window.clone());
            let borrowed: Vec<&str> = names.iter().map(String::as_str).collect();
            prop_assert!(find_window(&open(&borrowed), &window).is_some());
        }

        /// The generator is biased toward one repository and adjacent numbers,
        /// because names sharing a prefix are where a substring bug hides.
        #[test]
        fn a_list_holding_one_window_does_not_report_another(
            repo in "hub(-[a-z]{1,4})?",
            a in 1u64..=400,
            b in 1u64..=400,
        ) {
            prop_assume!(a != b);
            let present = pr_name(&short(&repo), a);
            prop_assert!(find_window(&open(&[&present]), &pr_name(&short(&repo), b)).is_none());
        }
    }

    /// What a claim in Rex became, in a form a test can compare.
    #[derive(Debug, Eq, PartialEq)]
    enum Outcome {
        Reused(WindowPlace),
        InSession(String),
    }

    /// The claim for `window` when the TUI's session, `session:tui`, has `tabs` open.
    fn rex_outcome_for(window: &InvestigationWindow, tabs: &[&str]) -> Outcome {
        let listing = SessionWindows {
            session: RexSessionId::parse("session:tui").unwrap(),
            windows: open(tabs),
        };
        match claim_in_rex(window, listing) {
            WindowClaim::Reused(place) => Outcome::Reused(place),
            WindowClaim::Vacant(vacant) => match vacant.target {
                Target::Rex(id) => Outcome::InSession(id.to_string()),
                Target::Tmux => panic!("a Rex claim targeted tmux"),
            },
        }
    }

    fn investigation_of_330() -> InvestigationWindow {
        on_pr(&hub(), 330, PrWindowActivity::Investigate)
    }

    /// A window opens under the name it is found by again: its label in Rex, and its tmux name
    /// in tmux, which decision 035 leaves unchanged.
    #[rstest]
    #[case::tmux(Target::Tmux, "hub:pr:330")]
    #[case::rex(
        Target::Rex(RexSessionId::parse("session:tui").unwrap()),
        "hub#330 (alice): investigate"
    )]
    fn a_window_opens_under_the_name_its_terminal_finds_it_by(
        #[case] target: Target,
        #[case] expected: &str,
    ) {
        assert_eq!(target.name_of(&investigation_of_330()), expected);
    }

    /// A tab is reused only when its label is the window's label exactly. Anything else is
    /// another tab, and a new one opens in the session the listing named.
    #[rstest]
    #[case::open(
        vec!["tui", "hub#330 (alice): investigate"],
        Outcome::Reused(WindowPlace::AlreadyOpen(investigation_of_330().label().clone()))
    )]
    #[case::only_other_tabs(vec!["tui", "hub#330 (alice): lazygit"], Outcome::InSession("session:tui".to_string()))]
    #[case::empty(vec![], Outcome::InSession("session:tui".to_string()))]
    #[case::shorter_number(vec!["hub#33 (alice): investigate"], Outcome::InSession("session:tui".to_string()))]
    #[case::longer_number(vec!["hub#3300 (alice): investigate"], Outcome::InSession("session:tui".to_string()))]
    #[case::another_project(vec!["hub-private#330 (alice): investigate"], Outcome::InSession("session:tui".to_string()))]
    #[case::decision_033_label(vec!["PR 330 (alice): investigate"], Outcome::InSession("session:tui".to_string()))]
    #[case::tmux_name(vec!["hub:pr:330"], Outcome::InSession("session:tui".to_string()))]
    fn a_rex_claim_reuses_only_the_exact_label(#[case] tabs: Vec<&str>, #[case] expected: Outcome) {
        assert_eq!(rex_outcome_for(&investigation_of_330(), &tabs), expected);
    }

    /// Each review skill has its own tab, so an open investigation does not swallow a review.
    #[test]
    fn a_review_opens_beside_the_prs_open_investigation() {
        let review = on_pr(
            &hub(),
            330,
            PrWindowActivity::Review(ReviewSkill::ReviewConverge),
        );
        assert_eq!(
            rex_outcome_for(
                &review,
                &[
                    "hub#330 (alice): investigate",
                    "hub#330 (alice): review-code"
                ]
            ),
            Outcome::InSession("session:tui".to_string())
        );
    }

    /// A Rex tab never comes into view, so the status bar is the only sign a launch worked.
    #[rstest]
    #[case(WindowPlace::InView, None)]
    #[case(
        WindowPlace::Opened(investigation_of_330().label().clone()),
        Some("Opened hub#330 (alice): investigate")
    )]
    #[case(
        WindowPlace::AlreadyOpen(investigation_of_330().label().clone()),
        Some("Already open: hub#330 (alice): investigate")
    )]
    fn each_place_names_the_tab(#[case] place: WindowPlace, #[case] expected: Option<&str>) {
        assert_eq!(place.notice().as_deref(), expected);
    }

    /// The status bar is the only record of a failed launch, so it carries `rex`'s own words
    /// as well as what hub was doing.
    #[test]
    fn a_failed_launch_shows_the_cause_beneath_its_context() {
        let failure: anyhow::Result<WindowPlace> = Err(anyhow::anyhow!(
            "exit status: 1: Error: no Rex server is running"
        ))
        .context("rex block inspect failed");
        assert_eq!(
            launch_notice(failure).as_deref(),
            Some("rex block inspect failed: exit status: 1: Error: no Rex server is running")
        );
    }

    #[test]
    fn a_launch_in_view_says_nothing() {
        assert_eq!(launch_notice(Ok(WindowPlace::InView)), None);
    }

    // ── show ─────────────────────────────────────────────────────────────────

    fn names(of: &[&str]) -> Vec<String> {
        of.iter().map(|name| (*name).to_string()).collect()
    }

    #[test]
    fn the_first_window_asked_for_that_is_open_is_the_one_shown() {
        let tabs = open(&["hub#12: investigate", "hub#12 (alice): review-code"]);
        assert_eq!(
            first_open(
                &tabs,
                &names(&["hub#12 (alice): review-code", "hub#12: investigate"])
            ),
            Some("@1".to_string())
        );
    }

    #[test]
    fn a_later_window_is_shown_when_the_earlier_ones_are_closed() {
        let tabs = open(&["dotfiles#3: lazygit", "hub#12: investigate"]);
        assert_eq!(
            first_open(
                &tabs,
                &names(&["hub#12 (alice): review-code", "hub#12: investigate"])
            ),
            Some("@1".to_string())
        );
    }

    #[test]
    fn nothing_is_shown_when_no_window_asked_for_is_open() {
        let tabs = open(&["hub#120 (alice): review-code"]);
        assert_eq!(
            first_open(&tabs, &names(&["hub#12 (alice): review-code"])),
            None
        );
    }

    #[test]
    fn a_window_brought_into_view_needs_no_notice() {
        assert_eq!(show_notice(Ok(Shown::InView), "hub#12"), None);
    }

    #[test]
    fn a_pull_request_with_no_session_says_so() {
        assert_eq!(
            show_notice(Ok(Shown::NotOpen), "hub#12"),
            Some("No agent session open for hub#12".to_string())
        );
    }

    #[test]
    fn rex_s_refusal_says_to_turn_on_remote_control() {
        let refusal = anyhow::anyhow!(
            "exit status: 1: Error: Rex.app is not accepting actions. Turn on Remote Control in its Settings under General."
        );
        assert_eq!(
            show_notice(Err(refusal), "hub#12"),
            Some("Turn on Remote Control in Rex (Settings → General) to switch tabs".to_string())
        );
    }

    #[test]
    fn any_other_failure_shows_its_whole_chain() {
        let failure = anyhow::anyhow!("exit status: 1: Error: connection refused")
            .context("rex client ls failed");
        assert_eq!(
            show_notice(Err(failure), "hub#12"),
            Some(
                "couldn't show the session for hub#12: rex client ls failed: exit status: 1: Error: connection refused"
                    .to_string()
            )
        );
    }

    // ── agent_statuses ───────────────────────────────────────────────────────

    fn wanted(numbers: &[u64]) -> Vec<(domain::pr_id::PrId, domain::InvestigationWindow)> {
        numbers
            .iter()
            .map(|&number| {
                (
                    domain::pr_id::PrId {
                        repo: repo_slug(),
                        number,
                    },
                    on_pr(
                        &hub(),
                        number,
                        domain::PrWindowActivity::Review(domain::ReviewSkill::ReviewCode),
                    ),
                )
            })
            .collect()
    }

    fn pr(number: u64) -> domain::pr_id::PrId {
        domain::pr_id::PrId {
            repo: repo_slug(),
            number,
        }
    }

    #[test]
    fn a_rex_tab_s_state_becomes_its_pull_request_s_status() {
        let wanted = wanted(&[12, 13, 14]);
        let states = std::collections::HashMap::from([
            (
                wanted[0].1.label().as_str().to_string(),
                Some("working".to_string()),
            ),
            (
                wanted[1].1.label().as_str().to_string(),
                Some("done".to_string()),
            ),
        ]);
        assert_eq!(
            statuses_in_rex(&wanted, &states),
            std::collections::HashMap::from([
                (pr(12), domain::AgentStatus::Reviewing),
                (pr(13), domain::AgentStatus::ReviewReady),
            ])
        );
    }

    #[test]
    fn a_rex_tab_that_reports_nothing_needs_me() {
        let wanted = wanted(&[12]);
        let states =
            std::collections::HashMap::from([(wanted[0].1.label().as_str().to_string(), None)]);
        assert_eq!(
            statuses_in_rex(&wanted, &states),
            std::collections::HashMap::from([(pr(12), domain::AgentStatus::NeedsYou)])
        );
    }

    #[test]
    fn an_open_tmux_window_is_open_and_a_closed_one_is_absent() {
        let wanted = wanted(&[12, 13]);
        let windows = open(&[&wanted[0].1.to_string(), "hub:pr:130"]);
        assert_eq!(
            statuses_in_tmux(&wanted, &windows),
            std::collections::HashMap::from([(pr(12), domain::AgentStatus::Open)])
        );
    }
}
