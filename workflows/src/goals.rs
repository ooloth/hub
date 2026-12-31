//! Reading each goal `hub.toml` lists, beside the sources of signals.
//!
//! A goal brings no signals, so one hub read, or that GitHub says doesn't exist, counts neither
//! as a source that answered nor as one that failed. Only a read that failed is named
//! (`docs/invariants/a-check-on-hub-toml-never-counts-as-a-source-that-answered.md`).

use std::future::Future;
use std::time::Duration;

use anyhow::Result;
use clients::github::EpicRead;
use domain::goals::{ActiveGoal, EpicLookup, GoalListProblem, IssueRef, ListedGoal};

use crate::sources::{within, RecoveredFault, SourceError};

/// How a refresh gets the goals list. A plain function, which can't carry a list with it, so
/// every refresh reads the file as it starts and none can be handed an old one.
pub type ReadGoalsList = fn() -> Result<Vec<ListedGoal>, GoalListProblem>;

/// What reading the listed goals adds to a refresh.
#[derive(Debug)]
pub(crate) struct GoalsRead {
    /// One result per listed goal, in the list's order, or why the list can't be read.
    pub(crate) goals: Result<Vec<ActiveGoal>, GoalListProblem>,
    /// Each goal whose read failed, with what it failed with.
    pub(crate) failed: Vec<SourceError>,
    /// Faults a read recovered from.
    pub(crate) notes: Vec<RecoveredFault>,
}

/// The name a goal's read is reported under.
fn source_name(issue: &IssueRef) -> String {
    format!("github goal ({issue})")
}

/// Reads every goal in `listed` at once, each within `limit`, asking `read_epic` for each GitHub
/// issue.
pub(crate) async fn read_each<F>(
    listed: Result<Vec<ListedGoal>, GoalListProblem>,
    limit: Duration,
    read_epic: impl Fn(IssueRef) -> F + Send + Sync,
) -> GoalsRead
where
    F: Future<Output = Result<EpicRead>> + Send,
{
    let listed = match listed {
        Ok(listed) => listed,
        Err(problem) => {
            return GoalsRead {
                goals: Err(problem),
                failed: vec![],
                notes: vec![],
            }
        }
    };
    let reads = listed.into_iter().map(|goal| {
        let read_epic = &read_epic;
        async move {
            match goal {
                ListedGoal::Jira(key) => (ActiveGoal::JiraUnsupported(key), None, vec![]),
                ListedGoal::Unrecognized(written) => {
                    (ActiveGoal::Unrecognized(written), None, vec![])
                }
                ListedGoal::GitHub(issue) => {
                    let source = source_name(&issue);
                    match within(limit, read_epic(issue.clone())).await {
                        Err(error) => (
                            ActiveGoal::ReadFailed(issue),
                            Some(SourceError::new(source, error)),
                            vec![],
                        ),
                        Ok(EpicRead {
                            lookup,
                            errors_beside,
                        }) => (
                            match lookup {
                                EpicLookup::Found(epic) => ActiveGoal::Read(epic),
                                EpicLookup::NoSuchIssue => ActiveGoal::NotFound(issue),
                            },
                            None,
                            errors_beside
                                .into_iter()
                                .map(|message| RecoveredFault {
                                    source: source.clone(),
                                    note: format!("GitHub reported an error beside it ({message})"),
                                })
                                .collect(),
                        ),
                    }
                }
            }
        }
    });
    let mut goals = Vec::new();
    let mut failed = Vec::new();
    let mut notes = Vec::new();
    for (goal, failure, faults) in futures::future::join_all(reads).await {
        goals.push(goal);
        failed.extend(failure);
        notes.extend(faults);
    }
    GoalsRead {
        goals: Ok(goals),
        failed,
        notes,
    }
}

#[cfg(test)]
mod tests {
    use domain::goals::{Epic, IssueState};
    use proptest::prelude::*;

    use super::*;

    const LIMIT: Duration = Duration::from_secs(60);

    fn issue(number: u64) -> IssueRef {
        IssueRef::GitHub {
            repo: domain::RepoSlug::new("o", "r"),
            number,
        }
    }

    fn epic(issue: IssueRef) -> Epic {
        Epic {
            title: format!("goal {issue}"),
            url: "https://github.com/o/r/issues/1".to_string(),
            author: "ooloth".to_string(),
            state: IssueState::Open,
            tickets: vec![],
            issue,
        }
    }

    /// How GitHub treats one goal in a test.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Answer {
        Whole,
        WithAnErrorBeside,
        NoSuchIssue,
        Refused,
        Never,
    }

    async fn answer(answer: Answer, issue: IssueRef) -> Result<EpicRead> {
        let whole = |errors_beside| EpicRead {
            lookup: EpicLookup::Found(epic(issue.clone())),
            errors_beside,
        };
        match answer {
            Answer::Whole => Ok(whole(vec![])),
            Answer::WithAnErrorBeside => Ok(whole(vec!["half broke".to_string()])),
            Answer::NoSuchIssue => Ok(EpicRead {
                lookup: EpicLookup::NoSuchIssue,
                errors_beside: vec![],
            }),
            Answer::Refused => anyhow::bail!("401"),
            Answer::Never => std::future::pending().await,
        }
    }

    /// Goal `n` of a list gets the `n`th of `answers`.
    fn read(answers: &[Answer]) -> GoalsRead {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .start_paused(true)
            .build()
            .unwrap();
        let listed = (0..answers.len() as u64).map(|n| ListedGoal::GitHub(issue(n + 1)));
        runtime.block_on(read_each(Ok(listed.collect()), LIMIT, |issue| {
            let IssueRef::GitHub { number, .. } = &issue;
            let at = usize::try_from(*number).unwrap() - 1;
            answer(answers[at], issue)
        }))
    }

    proptest! {
        #[test]
        fn every_goal_shows_its_own_result_in_the_lists_order(
            answers in prop::collection::vec(
                prop::sample::select(vec![
                    Answer::Whole, Answer::WithAnErrorBeside, Answer::NoSuchIssue,
                    Answer::Refused, Answer::Never,
                ]),
                0..8,
            ),
        ) {
            let read = read(&answers);

            let expected: Vec<ActiveGoal> = (1u64..).zip(&answers).map(|(number, answer)| match answer {
                Answer::Whole | Answer::WithAnErrorBeside => ActiveGoal::Read(epic(issue(number))),
                Answer::NoSuchIssue => ActiveGoal::NotFound(issue(number)),
                Answer::Refused | Answer::Never => ActiveGoal::ReadFailed(issue(number)),
            }).collect();
            let shown_failed: Vec<String> = expected.iter().filter_map(|goal| match goal {
                ActiveGoal::ReadFailed(issue) => Some(format!("github goal ({issue})")),
                _ => None,
            }).collect();
            let named_failed: Vec<String> =
                read.failed.iter().map(|failure| failure.source.clone()).collect();
            prop_assert_eq!(read.goals, Ok(expected));
            prop_assert_eq!(named_failed, shown_failed);
            let beside = answers.iter().filter(|a| **a == Answer::WithAnErrorBeside).count();
            prop_assert_eq!(read.notes.len(), beside);
        }
    }

    #[tokio::test]
    async fn an_entry_github_cannot_answer_for_is_never_asked_about() {
        let key = domain::JiraIssueKey::parse("PROJ-12").unwrap();
        let listed = vec![
            ListedGoal::Jira(key.clone()),
            ListedGoal::Unrecognized("hub 5".to_string()),
        ];
        let read = read_each(Ok(listed), LIMIT, |issue| async move {
            panic!("asked GitHub about {issue}")
        })
        .await;
        assert_eq!(
            read.goals,
            Ok(vec![
                ActiveGoal::JiraUnsupported(key),
                ActiveGoal::Unrecognized("hub 5".to_string()),
            ])
        );
        assert!(read.failed.is_empty());
    }

    #[tokio::test]
    async fn a_problem_with_the_list_comes_through_as_it_is() {
        let problem = GoalListProblem::InvalidToml { line: 5 };
        let read = read_each(Err(problem.clone()), LIMIT, |issue| async move {
            panic!("asked GitHub about {issue}")
        })
        .await;
        assert_eq!(read.goals, Err(problem));
        assert!(read.failed.is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn goals_that_never_answer_all_end_at_one_limit() {
        let started = tokio::time::Instant::now();
        let listed = (1..=10).map(|n| ListedGoal::GitHub(issue(n))).collect();
        let read = read_each(Ok(listed), LIMIT, |issue| answer(Answer::Never, issue)).await;
        assert_eq!(started.elapsed(), LIMIT);
        assert_eq!(read.failed.len(), 10);
        assert_eq!(
            format!("{:#}", read.failed[9].error),
            "did not answer within 60s"
        );
    }
}
