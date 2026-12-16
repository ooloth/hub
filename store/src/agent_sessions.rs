//! The record of every `review-code` session hub starts, by hand or on its own (decision 037).

use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use domain::{AgentSessionId, LaunchOutcome, NewSession, SessionKey, SessionRecord, StartedBy};
use rusqlite::{params, Connection, OptionalExtension};

/// The table's shape. A table of any other shape is left as it is, because it holds the history
/// that stops a closed session from starting again; a change to a shipped shape comes with a
/// migration keyed by the old text. No earlier shape of this table shipped: the ones before this
/// existed only on the branch that built it, so none needs a migration.
const CREATE_TABLE: &str = "CREATE TABLE agent_sessions (
    id INTEGER PRIMARY KEY,
    signal TEXT NOT NULL,
    step TEXT NOT NULL CHECK (step IN ('review')),
    trigger_kind TEXT NOT NULL CHECK (trigger_kind IN ('review_request', 'keypress')),
    trigger_id TEXT NOT NULL CHECK (trigger_id <> ''),
    origin TEXT NOT NULL CHECK (origin IN ('auto', 'manual')),
    session_id TEXT NOT NULL,
    window_label TEXT NOT NULL,
    started_at TEXT NOT NULL,
    outcome TEXT NOT NULL CHECK (outcome IN ('launching', 'opened', 'failed')),
    failure TEXT,
    UNIQUE (signal, step, trigger_kind, trigger_id),
    CHECK ((outcome = 'failed') = (failure IS NOT NULL))
)";

/// Whether the table can be written.
///
/// Defaults to `Ready`, the shape a database this build opened always has unless something else
/// wrote the table, so a TUI state built without a database can still record.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum TableShape {
    /// The table has the shape this build writes, or was just created with it.
    #[default]
    Ready,
    /// The table has another shape, and is left as it is.
    Other,
}

/// What the status bar and the pause say when the table has another shape.
pub const OTHER_SHAPE: &str = "agent_sessions has another shape than this hub writes";

/// Proof that a claim wrote the row for a session, holding the session id that row records.
///
/// Only [`claim`] makes one, since its field is private, so a session can be given its id, or an
/// automatic session be launched at all, only after its row was written by that same start, and
/// only under the id the row holds.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ClaimedSession {
    session: AgentSessionId,
}

impl ClaimedSession {
    /// The session id the claimed row records, which the session starts under.
    #[must_use]
    pub const fn session(self) -> AgentSessionId {
        self.session
    }
}

/// What became of a claim on a record's key.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Claim {
    /// This write added the row, or replaced one it was allowed to.
    Claimed(ClaimedSession),
    /// A row with the same signal, step and trigger was already there, and was kept.
    AlreadyClaimed,
}

/// Which existing row a claim may replace.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Replace {
    /// None: a request already recorded starts nothing. Automatic starts claim this way, so a
    /// failure is never retried in a loop.
    Nothing,
    /// A row whose launch failed or never reported back, which a `v` press retries. The
    /// caller passes this only for a key it has no launch in flight for.
    FailedOrInterrupted,
}

/// Creates the table when it is missing, and says whether it has the shape this build writes.
///
/// # Errors
/// Returns an error when the database cannot be read or the table cannot be created.
pub fn ensure_table(conn: &Connection) -> Result<TableShape> {
    let stored: Option<String> = conn
        .query_row(
            "SELECT sql FROM sqlite_master WHERE type = 'table' AND name = 'agent_sessions'",
            [],
            |row| row.get(0),
        )
        .optional()
        .context("failed to look for the agent_sessions table")?;
    match stored {
        Some(sql) if sql == CREATE_TABLE => Ok(TableShape::Ready),
        Some(_) => Ok(TableShape::Other),
        None => {
            conn.execute_batch(CREATE_TABLE)
                .context("failed to create the agent_sessions table")?;
            Ok(TableShape::Ready)
        }
    }
}

/// Writes `session`'s row with outcome `launching`, timestamped `started_at`, unless a row with
/// its key is already there and `replace` does not allow replacing it.
///
/// The write is the claim: two writers that race on one key both run it, and only the one whose
/// write landed gets `Claimed`.
///
/// # Errors
/// Returns an error when the row cannot be written, such as when the table has another shape.
pub fn claim(
    conn: &Connection,
    session: &NewSession,
    started_at: DateTime<Utc>,
    replace: Replace,
) -> Result<Claim> {
    let key = &session.key;
    let replaceable = match replace {
        Replace::Nothing => "0",
        Replace::FailedOrInterrupted => "agent_sessions.outcome IN ('failed', 'launching')",
    };
    let written = conn
        .execute(
            &format!(
                "INSERT INTO agent_sessions
                    (signal, step, trigger_kind, trigger_id, origin, session_id, window_label,
                     started_at, outcome, failure)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 'launching', NULL)
                 ON CONFLICT (signal, step, trigger_kind, trigger_id) DO UPDATE SET
                    origin = excluded.origin, session_id = excluded.session_id,
                    window_label = excluded.window_label, started_at = excluded.started_at,
                    outcome = 'launching', failure = NULL
                 WHERE {replaceable}"
            ),
            params![
                key.signal_text(),
                key.step.as_str(),
                key.trigger.kind(),
                key.trigger.id(),
                session.by.as_str(),
                session.session.to_string(),
                session.window_label,
                started_at.to_rfc3339(),
            ],
        )
        .context("failed to record the agent session")?;
    match written {
        1 => Ok(Claim::Claimed(ClaimedSession {
            session: session.session,
        })),
        0 => Ok(Claim::AlreadyClaimed),
        other => unreachable!("one insert wrote {other} rows"),
    }
}

/// Records what became of the launch of the session under `key`: `Opened`, or `Failed` with why.
///
/// # Errors
/// Returns an error when the row cannot be written.
///
/// # Panics
/// Panics if `outcome` is `Launching`, which only a claim writes.
pub fn record_outcome(conn: &Connection, key: &SessionKey, outcome: &LaunchOutcome) -> Result<()> {
    assert!(
        *outcome != LaunchOutcome::Launching,
        "only a claim records a launch as launching"
    );
    let _ = conn
        .execute(
            "UPDATE agent_sessions SET outcome = ?5, failure = ?6
             WHERE signal = ?1 AND step = ?2 AND trigger_kind = ?3 AND trigger_id = ?4",
            params![
                key.signal_text(),
                key.step.as_str(),
                key.trigger.kind(),
                key.trigger.id(),
                outcome.as_str(),
                outcome.failure(),
            ],
        )
        .context("failed to record what became of the agent session's launch")?;
    Ok(())
}

/// Every recorded session this build can read.
///
/// A row this build cannot read, such as one a later build wrote for another kind of signal, is
/// left out: it cannot stand for a request this build would start a session for.
///
/// # Errors
/// Returns an error when the table cannot be read.
pub fn sessions(conn: &Connection) -> Result<Vec<SessionRecord>> {
    let mut statement = conn
        .prepare(
            "SELECT signal, step, trigger_kind, trigger_id, origin, session_id, window_label,
                    outcome, failure
             FROM agent_sessions ORDER BY id",
        )
        .context("failed to read the agent_sessions table")?;
    let rows = statement
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, String>(5)?,
                row.get::<_, String>(6)?,
                row.get::<_, String>(7)?,
                row.get::<_, Option<String>>(8)?,
            ))
        })
        .context("failed to read the agent_sessions table")?;
    let mut records = Vec::new();
    for row in rows {
        let (signal, step, kind, id, origin, session, window_label, outcome, failure) =
            row.context("failed to read an agent_sessions row")?;
        let by = match origin.as_str() {
            "auto" => StartedBy::Auto,
            "manual" => StartedBy::Manual,
            other => unreachable!("the table's CHECK allows no origin {other:?}"),
        };
        let outcome = match (outcome.as_str(), failure) {
            ("launching", _) => LaunchOutcome::Launching,
            ("opened", _) => LaunchOutcome::Opened,
            ("failed", Some(reason)) => LaunchOutcome::Failed(reason),
            (other, failure) => {
                unreachable!("the table's CHECKs allow no outcome {other:?} with {failure:?}")
            }
        };
        let (Some(key), Some(session)) = (
            SessionKey::from_stored(&signal, &step, &kind, &id),
            AgentSessionId::parse(&session),
        ) else {
            continue;
        };
        records.push(SessionRecord {
            key,
            by,
            session,
            window_label,
            outcome,
        });
    }
    Ok(records)
}

#[cfg(test)]
mod tests {
    use super::{claim, ensure_table, record_outcome, sessions, Claim, Replace, TableShape};
    use chrono::{TimeZone, Utc};
    use domain::pr_id::PrId;
    use domain::{
        AgentSessionId, AgentStep, LaunchOutcome, NewSession, RepoSlug, ReviewRequestId,
        SessionKey, SessionTrigger, StartedBy,
    };
    use rusqlite::Connection;

    fn ready() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        assert_eq!(ensure_table(&conn).unwrap(), TableShape::Ready);
        conn
    }

    fn key(request: &str) -> SessionKey {
        SessionKey {
            signal: PrId {
                repo: RepoSlug::new("ooloth", "hub"),
                number: 12,
            },
            step: AgentStep::Review,
            trigger: SessionTrigger::ReviewRequest(ReviewRequestId::parse(request).unwrap()),
        }
    }

    const FIRST: &str = "6f1c1f6e-3b1e-4c6a-9a51-2f8a3c1d9e70";
    const SECOND: &str = "0b0a8f53-6a3c-4a61-8f86-1a2a7c8d5e11";

    fn new(request: &str, by: StartedBy, session: &str) -> NewSession {
        NewSession {
            key: key(request),
            by,
            session: AgentSessionId::parse(session).unwrap(),
            window_label: "hub#12 (alice): review-code".to_string(),
        }
    }

    fn at() -> chrono::DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 12, 15, 21, 0, 0).unwrap()
    }

    fn outcomes(conn: &Connection) -> Vec<LaunchOutcome> {
        sessions(conn)
            .unwrap()
            .into_iter()
            .map(|record| record.outcome)
            .collect()
    }

    #[test]
    fn the_first_claim_on_a_trigger_is_the_only_one_that_starts_a_session() {
        let conn = ready();
        let manual = new("RRE_abc", StartedBy::Manual, FIRST);
        let auto = new("RRE_abc", StartedBy::Auto, SECOND);
        assert!(matches!(
            claim(&conn, &manual, at(), Replace::Nothing).unwrap(),
            Claim::Claimed(_)
        ));
        assert_eq!(
            claim(&conn, &auto, at(), Replace::Nothing).unwrap(),
            Claim::AlreadyClaimed
        );
    }

    #[test]
    fn a_new_request_on_the_same_pull_request_is_a_new_claim() {
        let conn = ready();
        assert!(matches!(
            claim(
                &conn,
                &new("RRE_abc", StartedBy::Auto, FIRST),
                at(),
                Replace::Nothing
            )
            .unwrap(),
            Claim::Claimed(_)
        ));
        assert!(matches!(
            claim(
                &conn,
                &new("RRE_def", StartedBy::Auto, SECOND),
                at(),
                Replace::Nothing
            )
            .unwrap(),
            Claim::Claimed(_)
        ));
    }

    #[test]
    fn a_claim_records_its_session_as_launching() {
        let conn = ready();
        let _ = claim(
            &conn,
            &new("RRE_abc", StartedBy::Auto, FIRST),
            at(),
            Replace::Nothing,
        )
        .unwrap();
        let read = sessions(&conn).unwrap();
        assert_eq!(read.len(), 1);
        assert_eq!(read[0].key, key("RRE_abc"));
        assert_eq!(read[0].by, StartedBy::Auto);
        assert_eq!(read[0].session, AgentSessionId::parse(FIRST).unwrap());
        assert_eq!(read[0].window_label, "hub#12 (alice): review-code");
        assert_eq!(read[0].outcome, LaunchOutcome::Launching);
    }

    #[test]
    fn an_outcome_update_changes_only_its_own_row() {
        let conn = ready();
        let _ = claim(
            &conn,
            &new("RRE_abc", StartedBy::Auto, FIRST),
            at(),
            Replace::Nothing,
        )
        .unwrap();
        let _ = claim(
            &conn,
            &new("RRE_def", StartedBy::Auto, SECOND),
            at(),
            Replace::Nothing,
        )
        .unwrap();
        record_outcome(
            &conn,
            &key("RRE_def"),
            &LaunchOutcome::Failed("rex window new failed".to_string()),
        )
        .unwrap();
        assert_eq!(
            outcomes(&conn),
            vec![
                LaunchOutcome::Launching,
                LaunchOutcome::Failed("rex window new failed".to_string())
            ]
        );
        record_outcome(&conn, &key("RRE_abc"), &LaunchOutcome::Opened).unwrap();
        assert_eq!(
            outcomes(&conn),
            vec![
                LaunchOutcome::Opened,
                LaunchOutcome::Failed("rex window new failed".to_string())
            ]
        );
    }

    #[test]
    fn the_database_refuses_a_failure_without_its_reason() {
        let conn = ready();
        let refused = conn.execute(
            "INSERT INTO agent_sessions
                (signal, step, trigger_kind, trigger_id, origin, session_id, window_label,
                 started_at, outcome, failure)
             VALUES ('pr:ooloth/hub#12', 'review', 'review_request', 'RRE_abc', 'auto', 'x',
                     'hub#12: review-code', 't', 'failed', NULL)",
            [],
        );
        assert!(refused.is_err());
    }

    #[test]
    fn the_database_refuses_a_reason_on_a_session_that_did_not_fail() {
        let conn = ready();
        let refused = conn.execute(
            "INSERT INTO agent_sessions
                (signal, step, trigger_kind, trigger_id, origin, session_id, window_label,
                 started_at, outcome, failure)
             VALUES ('pr:ooloth/hub#12', 'review', 'review_request', 'RRE_abc', 'auto', 'x',
                     'hub#12: review-code', 't', 'opened', 'oops')",
            [],
        );
        assert!(refused.is_err());
    }

    #[test]
    fn the_database_refuses_a_row_without_its_session_or_window() {
        let conn = ready();
        let refused = conn.execute(
            "INSERT INTO agent_sessions
                (signal, step, trigger_kind, trigger_id, origin, started_at, outcome)
             VALUES ('pr:ooloth/hub#12', 'review', 'review_request', 'RRE_abc', 'auto', 't',
                     'launching')",
            [],
        );
        assert!(refused.is_err());
    }

    /// A failed start keeps its row, so automatic reviews never retry it, and only a `v` press,
    /// which asks to, writes over it.
    #[test]
    fn only_a_claim_allowed_to_replace_a_failed_start_does() {
        let conn = ready();
        let _ = claim(
            &conn,
            &new("RRE_abc", StartedBy::Auto, FIRST),
            at(),
            Replace::Nothing,
        )
        .unwrap();
        record_outcome(
            &conn,
            &key("RRE_abc"),
            &LaunchOutcome::Failed("no clone".to_string()),
        )
        .unwrap();
        assert_eq!(
            claim(
                &conn,
                &new("RRE_abc", StartedBy::Auto, SECOND),
                at(),
                Replace::Nothing
            )
            .unwrap(),
            Claim::AlreadyClaimed
        );
        let retry = new("RRE_abc", StartedBy::Manual, SECOND);
        assert_eq!(
            claim(&conn, &retry, at(), Replace::FailedOrInterrupted).unwrap(),
            Claim::Claimed(super::ClaimedSession {
                session: retry.session
            })
        );
        let read = sessions(&conn).unwrap();
        assert_eq!(read.len(), 1);
        assert_eq!(read[0].by, StartedBy::Manual);
        assert_eq!(read[0].session, retry.session);
        assert_eq!(read[0].outcome, LaunchOutcome::Launching);
    }

    #[test]
    fn a_retry_never_replaces_a_session_that_opened() {
        let conn = ready();
        let _ = claim(
            &conn,
            &new("RRE_abc", StartedBy::Auto, FIRST),
            at(),
            Replace::Nothing,
        )
        .unwrap();
        record_outcome(&conn, &key("RRE_abc"), &LaunchOutcome::Opened).unwrap();
        assert_eq!(
            claim(
                &conn,
                &new("RRE_abc", StartedBy::Manual, SECOND),
                at(),
                Replace::FailedOrInterrupted
            )
            .unwrap(),
            Claim::AlreadyClaimed
        );
        assert_eq!(
            sessions(&conn).unwrap()[0].session,
            AgentSessionId::parse(FIRST).unwrap()
        );
    }

    #[test]
    fn a_table_of_another_shape_is_reported_and_kept() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE agent_sessions (id INTEGER PRIMARY KEY, signal TEXT);
             INSERT INTO agent_sessions (signal) VALUES ('pr:ooloth/hub#12');",
        )
        .unwrap();
        assert_eq!(ensure_table(&conn).unwrap(), TableShape::Other);
        let kept: i64 = conn
            .query_row("SELECT count(*) FROM agent_sessions", [], |row| row.get(0))
            .unwrap();
        assert_eq!(kept, 1);
    }

    #[test]
    fn a_table_this_build_created_is_ready_the_next_time() {
        let conn = ready();
        assert_eq!(ensure_table(&conn).unwrap(), TableShape::Ready);
    }

    #[test]
    fn a_started_sessions_claim_holds_the_session_id_its_row_records() {
        let conn = ready();
        let Claim::Claimed(claimed) = claim(
            &conn,
            &new("RRE_abc", StartedBy::Manual, FIRST),
            at(),
            Replace::Nothing,
        )
        .unwrap() else {
            panic!("a first claim is claimed");
        };
        let stored: String = conn
            .query_row("SELECT session_id FROM agent_sessions", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(stored, claimed.session().to_string());
    }
}
