//! Which goals stay on screen when a refresh brings no signals.

use domain::goals::{ActiveGoal, GoalsFound};

/// The goals to show after a refresh that found `found` while the signals `shown` came with stay
/// on screen. A goal that couldn't be read shows as it last did, and everything else `found` says
/// is news, because GitHub answered for it or the list itself changed.
pub(super) fn goals_after_outage(shown: Option<&GoalsFound>, found: GoalsFound) -> GoalsFound {
    let Some(Ok(shown)) = shown else {
        return found;
    };
    let last_shown = |goal: ActiveGoal| {
        let before = shown.iter().find(|each| each.listed() == goal.listed());
        before.cloned().unwrap_or(goal)
    };
    found.map(|goals| {
        goals
            .into_iter()
            .map(|goal| match goal {
                ActiveGoal::ReadFailed { .. } => last_shown(goal),
                ActiveGoal::Read(_)
                | ActiveGoal::NotFound(_)
                | ActiveGoal::JiraUnsupported(_)
                | ActiveGoal::Unrecognized(_) => goal,
            })
            .collect()
    })
}

#[cfg(test)]
mod tests {
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use domain::goals::GoalListProblem;
    use proptest::prelude::*;
    use rstest::rstest;
    use workflows::status::{Refresh, StatusItem, StatusReport, SCHEMA_VERSION};

    use super::*;
    use crate::input::key_to_action;
    use crate::state::{
        handle_msg, take_in_report, App, Effect, Msg, NumberedScreen, RefreshState,
    };
    use crate::test_support::{every_kind_of_goal, goal_and_loose_issues, hub_ref};

    fn listed(numbers: &[u64]) -> Vec<ActiveGoal> {
        numbers
            .iter()
            .map(|number| ActiveGoal::NotFound(hub_ref(*number)))
            .collect()
    }

    fn unread(number: u64) -> ActiveGoal {
        ActiveGoal::ReadFailed {
            issue: hub_ref(number),
            reason: "offline".to_string(),
        }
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
        receive(&mut app, outage(Ok(vec![unread(1)])));
        assert_eq!(app.data.goals, Some(Ok(listed(&[1]))));
    }

    #[test]
    fn an_outage_before_any_goals_were_shown_says_they_could_not_be_read() {
        let mut app = App::default();
        let found = Ok(vec![unread(1)]);
        receive(&mut app, outage(found.clone()));
        assert_eq!(app.data.goals, Some(found));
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
        let found = Ok(vec![unread(1)]);
        receive(&mut app, outage(found.clone()));
        assert_eq!(app.data.goals, Some(found));
    }

    /// Every way the list can differ from the one on screen, beside a goal GitHub didn't answer
    /// for. `listed` goals are ones it did.
    #[rstest]
    #[case::the_first_goal_is_added(listed(&[]), listed(&[1]), listed(&[1]))]
    #[case::one_is_added_and_one_removed(listed(&[1, 2]), listed(&[2, 3]), listed(&[2, 3]))]
    #[case::the_order_changes(listed(&[1, 2]), listed(&[2, 1]), listed(&[2, 1]))]
    #[case::only_the_one_not_read_is_kept(listed(&[1]), vec![unread(1), unread(2)], vec![listed(&[1]).remove(0), unread(2)])]
    fn an_outage_shows_what_it_did_find_out(
        #[case] shown: Vec<ActiveGoal>,
        #[case] found: Vec<ActiveGoal>,
        #[case] then: Vec<ActiveGoal>,
    ) {
        let mut app = App::default();
        receive(&mut app, answered(Ok(shown)));
        receive(&mut app, outage(Ok(found)));
        assert_eq!(app.data.goals, Some(Ok(then)));
    }

    /// Presses `key` and returns what it makes hub do.
    fn press(app: &mut App, key: KeyEvent) -> Vec<Effect> {
        match key_to_action(app, key) {
            Some((action, pressed)) => handle_msg(app, Msg::Action(action, pressed)).unwrap(),
            None => {
                app.ui.pending_g = false;
                vec![]
            }
        }
    }

    fn press_char(app: &mut App, key: char) {
        let _ = press(app, KeyEvent::new(KeyCode::Char(key), KeyModifiers::NONE));
    }

    /// Every key hub gives a meaning but those that change screens or quit.
    fn keys() -> impl Strategy<Value = Vec<KeyEvent>> {
        let letters =
            prop::sample::select("abcdefghijklmoprsuvOGJK/? ".chars().collect::<Vec<_>>());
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
        format!("{:?}", app.ui.screen)
    }

    proptest! {
        /// `2` and `4` are text while a search is typed, so each run ends any search first.
        #[test]
        fn signals_comes_back_from_goals_as_it_was(before in keys(), on_goals in keys()) {
            let mut app = App::default();
            receive(&mut app, answered(Ok(every_kind_of_goal())));
            for key in before {
                let _ = press(&mut app, key);
            }
            app.ui.show_help = false;
            app.ui.query_input = None;
            app.ui.submenu = crate::state::SubmenuState::None;
            prop_assume!(matches!(app.ui.screen, crate::state::Screen::UnifiedList { .. }));
            let signals = signals_state(&app);

            press_char(&mut app, '2');
            prop_assert_eq!(app.ui.shown, NumberedScreen::Goals);
            for key in on_goals {
                let effects = press(&mut app, key);
                prop_assert!(
                    effects.iter().all(|effect| matches!(effect, Effect::StartRefresh)),
                    "{:?} on Goals did more than refresh", key
                );
            }
            app.ui.show_help = false;
            press_char(&mut app, '4');
            prop_assert_eq!(app.ui.shown, NumberedScreen::Signals);
            prop_assert_eq!(signals_state(&app), signals);
        }
    }
}
