//! Asking every source at once, each within a time limit, so one that never answers
//! cannot hold back the rest.
use std::future::Future;
use std::pin::Pin;
use std::time::Duration;

use anyhow::Result;

use crate::status::StatusItem;

/// What one source came back with.
#[derive(Debug)]
pub(crate) enum SourceAnswer {
    /// The source answered for itself, with the signals it found and any faults it recovered
    /// from on the way, which the refresh records beside its answer.
    Own {
        /// The signals it found.
        items: Vec<StatusItem>,
        /// What it recovered from, each in a few words; empty when nothing went wrong.
        notes: Vec<String>,
    },
    /// The source is a check on `hub.toml`'s author lists, not a source of signals, and GitHub
    /// answered it. It counts as neither answered nor failed, whatever it found: a refresh where
    /// every source of signals failed has still had no source answer, and a misspelled author is
    /// a problem in `hub.toml`, not a source GitHub failed to answer for.
    Checked {
        /// The authors GitHub has no account for, empty when it knows every one.
        unknown_authors: Vec<domain::AuthorLogin>,
    },
    /// The source runs several sources inside it, each of which answered or failed on its own,
    /// such as one per repository. It names only the sources inside it.
    Several {
        /// The signals from the sources inside it that answered.
        items: Vec<StatusItem>,
        /// The sources inside it that answered.
        answered: Vec<String>,
        /// The sources inside it that failed, with what each failed with.
        failed: Vec<SourceError>,
        /// What the sources inside it recovered from, each in a few words; empty when nothing went
        /// wrong. The refresh records them under this source's own name.
        notes: Vec<String>,
    },
}

/// A source that failed, with the error it failed with.
///
/// The error is as the source raised it, so it can hold a credential. It is redacted into a
/// [`domain::source_failure::SourceFailure`] before it leaves this crate.
#[derive(Debug)]
pub(crate) struct SourceError {
    /// The source's name, as the report names it.
    pub(crate) source: String,
    /// What it failed with.
    pub(crate) error: anyhow::Error,
}

impl SourceError {
    /// `source` failed with `error`.
    pub(crate) fn new(source: impl Into<String>, error: anyhow::Error) -> Self {
        Self {
            source: source.into(),
            error,
        }
    }
}

/// A source's pending answer.
pub(crate) type Fetch = Pin<Box<dyn Future<Output = Result<SourceAnswer>> + Send>>;

/// One place a refresh asks for signals, named as a failure would be reported.
pub(crate) struct Source {
    /// The name reported when this source fails or runs out of time.
    pub(crate) name: String,
    /// The pending answer.
    pub(crate) fetch: Fetch,
}

impl Source {
    /// A source called `name` whose answer comes from `fetch`.
    pub(crate) fn new(
        name: impl Into<String>,
        fetch: impl Future<Output = Result<SourceAnswer>> + Send + 'static,
    ) -> Self {
        Self {
            name: name.into(),
            fetch: Box::pin(fetch),
        }
    }
}

impl std::fmt::Debug for Source {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Source")
            .field("name", &self.name)
            .finish_non_exhaustive()
    }
}

/// Every answer that arrived, and every source that failed or ran out of time.
#[derive(Debug, Default)]
pub(crate) struct Gathered {
    /// Signals from every source that answered, in source order.
    pub(crate) items: Vec<StatusItem>,
    /// Sources that answered, in source order.
    pub(crate) answered: Vec<String>,
    /// Sources that failed or ran out of time, with what they failed with, in source order.
    pub(crate) errors: Vec<SourceError>,
    /// Authors `hub.toml` names that GitHub has no account for.
    pub(crate) unknown_authors: Vec<domain::AuthorLogin>,
    /// Faults sources recovered from while answering, each with the source it came from.
    pub(crate) notes: Vec<RecoveredFault>,
}

/// A fault a source recovered from, in its own words, before redaction makes it a
/// [`domain::source_note::SourceNote`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RecoveredFault {
    /// The source's name, as the report names it.
    pub(crate) source: String,
    /// What it recovered from, in a few words.
    pub(crate) note: String,
}

/// What `read` comes back with, or that it did not answer when `limit` runs out first.
pub(crate) async fn within<T>(limit: Duration, read: impl Future<Output = Result<T>>) -> Result<T> {
    match tokio::time::timeout(limit, read).await {
        Ok(answer) => answer,
        Err(_elapsed) => Err(anyhow::anyhow!(
            "did not answer within {}s",
            limit.as_secs()
        )),
    }
}

/// Asks every source at once and waits at most `limit` for each.
pub(crate) async fn gather(sources: Vec<Source>, limit: Duration) -> Gathered {
    let names: Vec<String> = sources.iter().map(|source| source.name.clone()).collect();
    let answers = futures::future::join_all(
        sources
            .into_iter()
            .map(|source| within(limit, source.fetch)),
    )
    .await;

    // Pairing by position would silently drop a source if the two lists ever differed.
    assert_eq!(names.len(), answers.len(), "every source has an answer");
    let mut gathered = Gathered::default();
    for (name, answer) in names.into_iter().zip(answers) {
        match answer {
            Ok(SourceAnswer::Own { items, notes }) => {
                gathered.items.extend(items);
                gathered
                    .notes
                    .extend(notes.into_iter().map(|note| RecoveredFault {
                        source: name.clone(),
                        note,
                    }));
                gathered.answered.push(name);
            }
            Ok(SourceAnswer::Checked { unknown_authors }) => {
                gathered.unknown_authors.extend(unknown_authors);
            }
            Ok(SourceAnswer::Several {
                items,
                answered,
                failed,
                notes,
            }) => {
                gathered.items.extend(items);
                gathered
                    .notes
                    .extend(notes.into_iter().map(|note| RecoveredFault {
                        source: name.clone(),
                        note,
                    }));
                gathered.answered.extend(answered);
                gathered.errors.extend(failed);
            }
            Err(error) => gathered.errors.push(SourceError::new(name, error)),
        }
    }
    gathered
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIMIT: Duration = Duration::from_secs(60);

    fn ci_failure(workflow: &str) -> StatusItem {
        StatusItem::Ci(domain::CiFailure {
            repo: domain::RepoSlug::new("owner", "repo"),
            workflow_name: workflow.to_string(),
            job_name: None,
            step_name: None,
            error: None,
            age: chrono::Duration::zero(),
            urgency: domain::Urgency::High,
            url: "https://github.com/owner/repo/actions/runs/1".to_string(),
        })
    }

    fn workflows(items: &[StatusItem]) -> Vec<String> {
        items
            .iter()
            .map(|item| match item {
                StatusItem::Ci(ci) => ci.workflow_name.clone(),
                _ => panic!("only CI items are used here"),
            })
            .collect()
    }

    /// Each failure as `source: reason`, the reason being the whole error chain.
    fn failures(gathered: &Gathered) -> Vec<String> {
        gathered
            .errors
            .iter()
            .map(|failure| format!("{}: {:#}", failure.source, failure.error))
            .collect()
    }

    fn answering(name: &str, after: Duration, workflow: &str) -> Source {
        let item = ci_failure(workflow);
        Source::new(name, async move {
            tokio::time::sleep(after).await;
            Ok(SourceAnswer::Own {
                items: vec![item],
                notes: vec![],
            })
        })
    }

    #[tokio::test(start_paused = true)]
    async fn a_source_that_never_answers_is_named_and_the_others_are_kept() {
        let started = tokio::time::Instant::now();
        let sources = vec![
            Source::new("hung", std::future::pending()),
            answering("quick", Duration::from_secs(1), "from quick"),
        ];

        let gathered = gather(sources, LIMIT).await;

        assert_eq!(workflows(&gathered.items), vec!["from quick"]);
        assert_eq!(failures(&gathered), vec!["hung: did not answer within 60s"]);
        assert_eq!(started.elapsed(), LIMIT);
    }

    #[tokio::test(start_paused = true)]
    async fn a_source_that_errors_is_reported_with_its_whole_error_chain() {
        let sources = vec![
            answering("first", Duration::ZERO, "from first"),
            Source::new("broken", async {
                Err(anyhow::anyhow!("401 Unauthorized").context("failed to reach GitHub API"))
            }),
        ];

        let gathered = gather(sources, LIMIT).await;

        assert_eq!(workflows(&gathered.items), vec!["from first"]);
        assert_eq!(
            failures(&gathered),
            vec!["broken: failed to reach GitHub API: 401 Unauthorized"]
        );
    }

    #[tokio::test(start_paused = true)]
    async fn sources_are_asked_at_the_same_time() {
        let started = tokio::time::Instant::now();
        let sources = vec![
            answering("a", Duration::from_secs(50), "from a"),
            answering("b", Duration::from_secs(50), "from b"),
        ];

        let gathered = gather(sources, LIMIT).await;

        assert_eq!(workflows(&gathered.items), vec!["from a", "from b"]);
        assert_eq!(started.elapsed(), Duration::from_secs(50));
    }

    #[tokio::test(start_paused = true)]
    async fn failures_a_source_reports_itself_come_through_with_their_reasons_in_order() {
        let sources = vec![
            Source::new("broken", async { Err(anyhow::anyhow!("down")) }),
            Source::new("private workflows", async {
                Ok(SourceAnswer::Several {
                    items: vec![],
                    answered: vec![],
                    failed: vec![SourceError::new(
                        "inner source",
                        anyhow::anyhow!("connection refused"),
                    )],
                    notes: vec![],
                })
            }),
        ];

        let gathered = gather(sources, LIMIT).await;

        assert_eq!(
            failures(&gathered),
            vec!["broken: down", "inner source: connection refused"]
        );
    }

    #[tokio::test(start_paused = true)]
    async fn each_source_that_answers_is_named_as_answered_and_no_other() {
        let sources = vec![
            answering("quick", Duration::ZERO, "from quick"),
            Source::new("broken", async { Err(anyhow::anyhow!("down")) }),
            Source::new("hung", std::future::pending()),
            Source::new("empty", async {
                Ok(SourceAnswer::Own {
                    items: vec![],
                    notes: vec![],
                })
            }),
        ];

        let gathered = gather(sources, LIMIT).await;

        assert_eq!(gathered.answered, vec!["quick", "empty"]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_check_that_answers_leaves_an_outage_of_every_source_with_none_answered() {
        let alcie = domain::AuthorLogin::parse("alcie").unwrap();
        let unknown = vec![alcie.clone()];
        let sources = vec![
            Source::new("broken", async { Err(anyhow::anyhow!("down")) }),
            Source::new("check", async move {
                Ok(SourceAnswer::Checked {
                    unknown_authors: unknown,
                })
            }),
        ];

        let gathered = gather(sources, LIMIT).await;

        assert_eq!(gathered.answered, Vec::<String>::new());
        assert_eq!(failures(&gathered), vec!["broken: down"]);
        assert_eq!(gathered.unknown_authors, vec![alcie]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_source_running_several_names_the_ones_inside_it_that_answered_not_itself() {
        let sources = vec![Source::new("private workflows", async {
            Ok(SourceAnswer::Several {
                items: vec![],
                answered: vec!["inner one".to_string()],
                failed: vec![SourceError::new("inner two", anyhow::anyhow!("down"))],
                notes: vec![],
            })
        })];

        let gathered = gather(sources, LIMIT).await;

        assert_eq!(gathered.answered, vec!["inner one"]);
        assert_eq!(failures(&gathered), vec!["inner two: down"]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_source_that_answered_with_notes_counts_as_answered_and_its_notes_name_it() {
        let item = ci_failure("from noted");
        let sources = vec![Source::new("jira issues (PROJ)", async move {
            Ok(SourceAnswer::Own {
                items: vec![item],
                notes: vec!["1 issue done, left out".to_string()],
            })
        })];

        let gathered = gather(sources, LIMIT).await;

        assert_eq!(workflows(&gathered.items), vec!["from noted"]);
        assert_eq!(gathered.answered, vec!["jira issues (PROJ)"]);
        assert_eq!(
            gathered.notes,
            vec![RecoveredFault {
                source: "jira issues (PROJ)".to_string(),
                note: "1 issue done, left out".to_string(),
            }]
        );
    }

    #[tokio::test(start_paused = true)]
    async fn notes_from_a_source_running_several_come_through_under_its_own_name() {
        let sources = vec![Source::new("github issues", async {
            Ok(SourceAnswer::Several {
                items: vec![],
                answered: vec!["github issues (o/r)".to_string()],
                failed: vec![],
                notes: vec!["1 issue listed more than once, kept once".to_string()],
            })
        })];

        let gathered = gather(sources, LIMIT).await;

        assert_eq!(
            gathered.notes,
            vec![RecoveredFault {
                source: "github issues".to_string(),
                note: "1 issue listed more than once, kept once".to_string(),
            }]
        );
    }
}
