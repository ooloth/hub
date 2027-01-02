//! Reading each goal `hub.toml` lists, beside the sources of signals.
//!
//! Which reads count as failed is decided here, as
//! `docs/invariants/a-check-on-hub-toml-never-counts-as-a-source-that-answered.md` says.

use std::future::Future;
use std::time::Duration;

use anyhow::Result;
use clients::github::EpicRead;
use domain::goals::{ActiveGoal, EpicLookup, GoalListProblem, GoalsFound, IssueRef, ListedGoal};
use domain::known_secrets::KnownSecrets;
use domain::source_failure::SourceFailure;

use crate::sources::{within, RecoveredFault};

/// How a refresh gets the goals list: a function it calls as it starts, so a change to the file
/// needs no restart. A plain `fn` can't capture a list read earlier.
pub type ReadGoalsList = fn() -> Result<Vec<ListedGoal>, GoalListProblem>;

/// How long one goal may take. GitHub gives up on a query after 10 seconds (`docs/constraints.md`),
/// so a goal without an answer by now won't get one, and the whole refresh is waiting for it.
pub(crate) const GOAL_TIMEOUT: Duration = Duration::from_secs(20);

/// What reading the listed goals adds to a refresh.
#[derive(Debug)]
pub(crate) struct GoalsRead {
    /// One result per listed goal, in the list's order, or why the list can't be read.
    pub(crate) goals: GoalsFound,
    /// Each goal whose read failed, and why.
    pub(crate) failed: Vec<SourceFailure>,
    /// Faults a read recovered from.
    pub(crate) notes: Vec<RecoveredFault>,
}

fn source_name(issue: &IssueRef) -> String {
    format!("github goal ({issue})")
}

/// Reads every goal in `listed` at once, each within `limit`, asking `read_epic` for each GitHub
/// issue. What a failed read says is redacted of `secrets`.
///
/// There is no cap on how many it reads at once, because the list is written by hand and so stays
/// short, and a queue would make the last goal wait on the first.
pub(crate) async fn read_each<F>(
    listed: Result<Vec<ListedGoal>, GoalListProblem>,
    limit: Duration,
    secrets: &KnownSecrets,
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
                        Err(error) => {
                            let failure = SourceFailure::new(source, &error, secrets);
                            let reason = failure.reason().as_str().to_string();
                            (
                                ActiveGoal::ReadFailed { issue, reason },
                                Some(failure),
                                vec![],
                            )
                        }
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
    use domain::goals::{Epic, TicketCounts, TicketStatus};
    use proptest::prelude::*;

    use super::*;

    const LIMIT: Duration = GOAL_TIMEOUT;

    fn no_secrets() -> KnownSecrets {
        KnownSecrets::new(Vec::new())
    }

    fn unread(issue: IssueRef, reason: &str) -> ActiveGoal {
        ActiveGoal::ReadFailed {
            issue,
            reason: reason.to_string(),
        }
    }

    fn issue(number: u64) -> IssueRef {
        IssueRef::GitHub {
            repo: domain::RepoSlug::new("o", "r"),
            number,
        }
    }

    fn epic(issue: IssueRef) -> Epic {
        Epic {
            title: format!("goal {issue}"),
            status: TicketStatus::Open,
            tickets: TicketCounts::default(),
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

    /// Goal `n` of a list gets the `n`th of `answers`. Also returns each issue GitHub was asked
    /// about, in order.
    fn read(answers: &[Answer]) -> (GoalsRead, Vec<IssueRef>) {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .start_paused(true)
            .build()
            .unwrap();
        let listed = (0..answers.len() as u64).map(|n| ListedGoal::GitHub(issue(n + 1)));
        let asked = std::sync::Mutex::new(Vec::new());
        let read = runtime.block_on(read_each(
            Ok(listed.collect()),
            LIMIT,
            &no_secrets(),
            |issue| {
                asked.lock().unwrap().push(issue.clone());
                let IssueRef::GitHub { number, .. } = &issue;
                let at = usize::try_from(*number).unwrap() - 1;
                answer(answers[at], issue)
            },
        ));
        (read, asked.into_inner().unwrap())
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
            let (read, asked) = read(&answers);

            let expected: Vec<ActiveGoal> = (1u64..).zip(&answers).map(|(number, answer)| match answer {
                Answer::Whole | Answer::WithAnErrorBeside => ActiveGoal::Read(epic(issue(number))),
                Answer::NoSuchIssue => ActiveGoal::NotFound(issue(number)),
                Answer::Refused => unread(issue(number), "401"),
                Answer::Never => unread(issue(number), "did not answer within 20s"),
            }).collect();
            let shown_failed: Vec<String> = expected.iter().filter_map(|goal| match goal {
                ActiveGoal::ReadFailed { issue, .. } => Some(format!("github goal ({issue})")),
                _ => None,
            }).collect();
            let named_failed: Vec<String> =
                read.failed.iter().map(|failure| failure.source().to_string()).collect();
            prop_assert_eq!(read.goals, Ok(expected));
            prop_assert_eq!(named_failed, shown_failed);
            let beside = answers.iter().filter(|a| **a == Answer::WithAnErrorBeside).count();
            prop_assert_eq!(read.notes.len(), beside);
            let each_once: Vec<IssueRef> = (1u64..).zip(&answers).map(|(number, _)| issue(number)).collect();
            prop_assert_eq!(asked, each_once);
        }
    }

    #[tokio::test]
    async fn an_entry_github_cannot_answer_for_is_never_asked_about() {
        let key = domain::JiraIssueKey::parse("PROJ-12").unwrap();
        let listed = vec![
            ListedGoal::Jira(key.clone()),
            ListedGoal::Unrecognized("hub 5".to_string()),
        ];
        let read = read_each(Ok(listed), LIMIT, &no_secrets(), |issue| async move {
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
        assert_eq!(read.failed, Vec::<SourceFailure>::new());
    }

    #[tokio::test]
    async fn a_problem_with_the_list_comes_through_as_it_is() {
        let problem = GoalListProblem::InvalidToml { line: 5 };
        let read = read_each(
            Err(problem.clone()),
            LIMIT,
            &no_secrets(),
            |issue| async move { panic!("asked GitHub about {issue}") },
        )
        .await;
        assert_eq!(read.goals, Err(problem));
        assert_eq!(read.failed, Vec::<SourceFailure>::new());
    }

    #[tokio::test(start_paused = true)]
    async fn goals_that_never_answer_all_end_at_one_limit() {
        let started = tokio::time::Instant::now();
        let listed = (1..=10).map(|n| ListedGoal::GitHub(issue(n))).collect();
        let read = read_each(Ok(listed), LIMIT, &no_secrets(), |issue| {
            answer(Answer::Never, issue)
        })
        .await;
        assert_eq!(started.elapsed(), LIMIT);
        assert_eq!(read.failed.len(), 10);
    }

    #[tokio::test]
    async fn what_a_goal_says_about_its_failure_holds_no_credential() {
        let secrets = KnownSecrets::new(vec!["tok-123456".to_string()]);
        let listed = vec![ListedGoal::GitHub(issue(1))];
        let read = read_each(Ok(listed), LIMIT, &secrets, |_| async {
            anyhow::bail!("refused tok-123456")
        })
        .await;
        let Ok([ActiveGoal::ReadFailed { reason, .. }]) = read.goals.as_deref() else {
            panic!("the read failed: {:?}", read.goals);
        };
        assert_eq!(reason, read.failed[0].reason().as_str());
        assert!(reason.starts_with("refused "), "{reason}");
        assert!(!reason.contains("tok-123456"), "{reason}");
    }
}
