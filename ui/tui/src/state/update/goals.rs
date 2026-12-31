//! What the Goals screen's keys do, and taking in the goals a refresh found.

use crate::input::KeyPress;
use crate::state::goals::{goals_launch, goals_url, GoalsAction, GoalsFound, GoalsLaunch};
use crate::state::{App, Effect};

impl App {
    pub(super) fn handle_goals(&mut self, action: GoalsAction, key: KeyPress) -> Vec<Effect> {
        let goals = match &self.data.goals {
            Some(Ok(goals)) => goals.as_slice(),
            Some(Err(_)) | None => &[],
        };
        let view = self.ui.goals.clone();
        self.ui.goals = match action {
            GoalsAction::Move(to) => view.moved(to, goals),
            GoalsAction::Open => view.open(goals),
            GoalsAction::Back => view.back(),
            GoalsAction::Investigate => {
                return match goals_launch(&view, goals) {
                    GoalsLaunch::Start(launch) => vec![Effect::Launch(launch, key)],
                    GoalsLaunch::Refused(why) => {
                        self.ui.flash = Some(why);
                        vec![]
                    }
                }
            }
            GoalsAction::OpenUrl => {
                return match goals_url(&view, goals) {
                    Ok(url) => vec![Effect::OpenUrl(url)],
                    Err(why) => {
                        self.ui.flash = Some(why);
                        vec![]
                    }
                }
            }
        };
        vec![]
    }

    /// Shows `goals`, keeping the selection where it still can be. Every change to the goals on
    /// screen goes through here, so the view never points at a goal that has left the list.
    pub(super) fn show_goals(&mut self, goals: GoalsFound) {
        self.ui.goals = self.ui.goals.clone().after_refresh(&goals);
        self.data.goals = Some(goals);
    }
}

#[cfg(test)]
mod tests {
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use domain::goals::{ActiveGoal, GoalListProblem};
    use proptest::prelude::*;
    use rstest::rstest;
    use workflows::status::{Refresh, StatusItem, StatusReport, SCHEMA_VERSION};

    use crate::input::key_to_action;
    use crate::state::goals::GoalsFound;
    use crate::state::{
        handle_msg, take_in_report, App, Effect, Launch, Msg, NumberedScreen, RefreshState,
    };
    use crate::test_support::{every_kind_of_goal, goal_and_loose_issues, hub_ref};

    fn listed(numbers: &[u64]) -> Vec<ActiveGoal> {
        numbers
            .iter()
            .map(|number| ActiveGoal::NotFound(hub_ref(*number)))
            .collect()
    }

    fn report(items: Vec<StatusItem>, goals: GoalsFound) -> StatusReport {
        StatusReport {
            items,
            errors: vec![],
            unknown_authors: vec![],
            goals,
        }
    }

    /// A refresh where a source answered.
    fn answered(goals: GoalsFound) -> Msg {
        Msg::FetchResult(Ok(Refresh {
            report: report(goal_and_loose_issues(), goals),
            sources: domain::source_outcomes::SourceOutcomes::new(
                vec!["github issues".to_string()],
                vec![],
            ),
        }))
    }

    /// A refresh where every source failed, so the earlier signals are kept.
    fn outage(goals: GoalsFound) -> Msg {
        let secrets = domain::known_secrets::KnownSecrets::new(Vec::new());
        let failure = domain::source_failure::SourceFailure::new(
            "github issues",
            &anyhow::anyhow!("offline"),
            &secrets,
        );
        Msg::FetchResult(Ok(Refresh {
            report: StatusReport {
                errors: vec!["github issues".to_string()],
                ..report(vec![], goals)
            },
            sources: domain::source_outcomes::SourceOutcomes::new(vec![], vec![failure]),
        }))
    }

    fn cached(goals: GoalsFound) -> Msg {
        Msg::DatabaseRead(Ok(store::snapshot::Snapshot {
            cached: Some(store::status_cache::CachedStatus {
                refreshed_at: chrono::Utc::now() + chrono::Duration::minutes(1),
                schema_version: SCHEMA_VERSION,
                payload: serde_json::to_string(&report(goal_and_loose_issues(), goals)).unwrap(),
            }),
            daemon: domain::daemon_health::DaemonRecord::NoneRecorded,
        }))
    }

    fn receive(app: &mut App, msg: Msg) {
        let _ = handle_msg(app, msg).unwrap();
    }

    #[test]
    fn starting_from_the_cache_shows_its_goals() {
        let mut app = App::default();
        let _ = take_in_report(
            &mut app,
            report(vec![], Ok(listed(&[1, 2]))),
            chrono::Utc::now(),
        );
        assert_eq!(app.data.goals, Some(Ok(listed(&[1, 2]))));
    }

    #[test]
    fn a_refresh_shows_the_goals_it_found() {
        let mut app = App::default();
        receive(&mut app, answered(Ok(listed(&[1]))));
        receive(&mut app, answered(Ok(listed(&[2]))));
        assert_eq!(app.data.goals, Some(Ok(listed(&[2]))));
    }

    #[rstest]
    #[case::between_refreshes(RefreshState::Idle)]
    #[case::during_one(RefreshState::InProgress)]
    fn a_newer_cache_shows_its_goals(#[case] refresh_state: RefreshState) {
        let mut app = App::default();
        receive(&mut app, answered(Ok(listed(&[1]))));
        app.data.refresh_state = refresh_state;
        receive(&mut app, cached(Ok(listed(&[2]))));
        assert_eq!(app.data.goals, Some(Ok(listed(&[2]))));
    }

    #[test]
    fn an_outage_keeps_the_goals_on_screen() {
        let mut app = App::default();
        receive(&mut app, answered(Ok(listed(&[1]))));
        receive(
            &mut app,
            outage(Ok(vec![ActiveGoal::ReadFailed(hub_ref(1))])),
        );
        assert_eq!(app.data.goals, Some(Ok(listed(&[1]))));
    }

    #[test]
    fn an_outage_before_any_goals_were_shown_says_they_could_not_be_read() {
        let mut app = App::default();
        let unread = Ok(vec![ActiveGoal::ReadFailed(hub_ref(1))]);
        receive(&mut app, outage(unread.clone()));
        assert_eq!(app.data.goals, Some(unread));
    }

    #[test]
    fn an_outage_does_not_hide_a_problem_with_the_list() {
        let mut app = App::default();
        receive(&mut app, answered(Ok(listed(&[1]))));
        receive(&mut app, outage(Err(GoalListProblem::WrongShape)));
        assert_eq!(app.data.goals, Some(Err(GoalListProblem::WrongShape)));
    }

    #[test]
    fn a_list_fixed_during_an_outage_no_longer_shows_its_problem() {
        let mut app = App::default();
        receive(&mut app, answered(Err(GoalListProblem::WrongShape)));
        let unread = Ok(vec![ActiveGoal::ReadFailed(hub_ref(1))]);
        receive(&mut app, outage(unread.clone()));
        assert_eq!(app.data.goals, Some(unread));
    }

    /// An app showing signals and goals, on `shown`.
    fn app_on(shown: NumberedScreen) -> App {
        let mut app = App::default();
        receive(&mut app, answered(Ok(every_kind_of_goal())));
        app.ui.shown = shown;
        app
    }

    fn press(app: &mut App, key: KeyEvent) {
        match key_to_action(app, key) {
            Some((action, pressed)) => receive(app, Msg::Action(action, pressed)),
            None => app.ui.pending_g = false,
        }
    }

    fn effects_of(app: &mut App, c: char) -> Vec<Effect> {
        let key = KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE);
        let (action, pressed) = key_to_action(app, key).unwrap();
        handle_msg(app, Msg::Action(action, pressed)).unwrap()
    }

    #[test]
    fn i_and_o_act_on_the_selected_goal() {
        let mut app = app_on(NumberedScreen::Goals);
        assert!(matches!(
            effects_of(&mut app, 'i').as_slice(),
            [Effect::Launch(Launch::Goal { epic, .. }, _)] if *epic == hub_ref(557)
        ));
        assert!(matches!(
            effects_of(&mut app, 'o').as_slice(),
            [Effect::OpenUrl(url)] if url == "https://github.com/ooloth/hub/issues/557"
        ));
        assert_eq!(app.ui.flash, None);
    }

    #[test]
    fn i_on_a_closed_goal_opens_nothing_and_says_why() {
        let mut app = app_on(NumberedScreen::Goals);
        press(&mut app, KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        assert!(effects_of(&mut app, 'i').is_empty());
        assert_eq!(
            app.ui.flash.as_deref(),
            Some("ooloth/hub#327 is closed, so it has no next step")
        );
    }

    /// Any key but the ones that change screens.
    fn keys() -> impl Strategy<Value = Vec<KeyEvent>> {
        let letters = prop::sample::select("abdeghijklmoprsuvOGJK/? ".chars().collect::<Vec<_>>());
        let key = prop_oneof![
            8 => letters.prop_map(|c| KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE)),
            1 => prop::sample::select(vec!['d', 'u'])
                .prop_map(|c| KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL)),
            3 => prop::sample::select(vec![
                KeyCode::Enter, KeyCode::Esc, KeyCode::Up, KeyCode::Down, KeyCode::Backspace,
            ]).prop_map(|code| KeyEvent::new(code, KeyModifiers::NONE)),
        ];
        prop::collection::vec(key, 0..20)
    }

    fn signals_state(app: &App) -> String {
        format!(
            "{:?} {:?} {:?}",
            app.ui.screen, app.ui.query_input, app.ui.submenu
        )
    }

    proptest! {
        #[test]
        fn no_key_pressed_on_goals_changes_signals(before in keys(), on_goals in keys()) {
            let mut app = app_on(NumberedScreen::Signals);
            for key in before {
                press(&mut app, key);
            }
            app.ui.shown = NumberedScreen::Goals;
            let signals = signals_state(&app);
            for key in on_goals {
                press(&mut app, key);
            }
            prop_assert_eq!(signals_state(&app), signals);
        }

        #[test]
        fn no_key_pressed_on_signals_changes_goals(before in keys(), on_signals in keys()) {
            let mut app = app_on(NumberedScreen::Goals);
            for key in before {
                press(&mut app, key);
            }
            app.ui.shown = NumberedScreen::Signals;
            let goals = app.ui.goals.clone();
            for key in on_signals {
                press(&mut app, key);
            }
            prop_assert_eq!(app.ui.goals, goals);
        }
    }
}
