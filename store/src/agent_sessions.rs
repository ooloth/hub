//! The record of the `review-code` sessions hub starts, by hand or on its own (decision 037).

use anyhow::{Context, Result};
use chrono::{DateTime, SecondsFormat, Utc};
use domain::{AgentSessionId, LaunchOutcome, NewSession, SessionKey, SessionRecord, StartedBy};
use rusqlite::{params, Connection, OptionalExtension};

/// The table's shape, pinned by `the_tables_shape_is_the_one_shipped`. A table of any other shape
/// is left as it is, because it holds the history that stops a closed session from starting
/// again; a change to a shipped shape comes with a migration keyed by the old text. No earlier
/// shape of this table shipped: the ones before this existed only on the branch that built it, so
/// none needs a migration.
const CREATE_TABLE: &str = "CREATE TABLE agent_sessions (
    id INTEGER PRIMARY KEY,
    signal TEXT NOT NULL,
    step TEXT NOT NULL CHECK (step IN ('review')),
    trigger_kind TEXT NOT NULL CHECK (trigger_kind IN ('review_request')),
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
/// only under the id the row holds. It is neither `Clone` nor `Copy`, so one claim starts one
/// launch.
#[derive(Debug, Eq, PartialEq)]
pub struct ClaimedSession {
    session: AgentSessionId,
}

impl ClaimedSession {
    /// The session id the claimed row records, which the session starts under.
    #[must_use]
    pub const fn session(&self) -> AgentSessionId {
        self.session
    }
}

/// What became of a claim on a record's key.
#[derive(Debug, Eq, PartialEq)]
pub enum Claim {
    /// This write added the row, or replaced one it was allowed to.
    Claimed(ClaimedSession),
    /// A row with the same signal, step and trigger was already there, and was kept: a launch that
    /// may still be running, in whichever hub process started it.
    AlreadyStarting,
    /// A row with the same signal, step and trigger was already there, and was kept: any row but a
    /// launch that may still be running, such as a session that opened.
    AlreadyClaimed,
}

/// Which existing row a claim may replace.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Replace {
    /// None: a request already recorded starts nothing. Automatic starts claim this way, so a
    /// failure is never retried in a loop.
    Nothing,
    /// A row whose launch failed, or whose `launching` row was written before `older_than`, which
    /// a `v` press retries. The caller passes now less `domain::LAUNCH_DEADLINE`, so a launch any
    /// hub process may still be running keeps its row.
    FailedOrInterrupted {
        /// The time before which a `launching` row counts as interrupted.
        older_than: DateTime<Utc>,
    },
}

/// What a launch's report did to the record.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Recorded {
    /// The row still held this session, and now holds its outcome.
    Written,
    /// Another start replaced the row since, so the report changed nothing.
    Superseded,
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
/// write landed gets `Claimed`. A writer that lost reads the row it lost to in the same
/// transaction, so it learns whether that row is a launch that may still be running.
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
    let (may_replace, older_than) = match replace {
        Replace::Nothing => (false, String::new()),
        Replace::FailedOrInterrupted { older_than } => (true, stored_time(older_than)),
    };
    let transaction =
        rusqlite::Transaction::new_unchecked(conn, rusqlite::TransactionBehavior::Immediate)
            .context("failed to record the agent session")?;
    // `started_at` holds `stored_time` text, which sorts as the times do.
    let written = transaction
        .execute(
            "INSERT INTO agent_sessions
                (signal, step, trigger_kind, trigger_id, origin, session_id, window_label,
                 started_at, outcome, failure)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 'launching', NULL)
             ON CONFLICT (signal, step, trigger_kind, trigger_id) DO UPDATE SET
                origin = excluded.origin, session_id = excluded.session_id,
                window_label = excluded.window_label, started_at = excluded.started_at,
                outcome = 'launching', failure = NULL
             WHERE ?9 AND (agent_sessions.outcome = 'failed'
                OR (agent_sessions.outcome = 'launching' AND agent_sessions.started_at < ?10))",
            params![
                key.signal_text(),
                key.step.as_str(),
                key.trigger.kind(),
                key.trigger.id(),
                session.by.as_str(),
                session.session.to_string(),
                session.window_label,
                stored_time(started_at),
                may_replace,
                older_than,
            ],
        )
        .context("failed to record the agent session")?;
    let result = match written {
        1 => Claim::Claimed(ClaimedSession {
            session: session.session,
        }),
        0 => {
            let starting = sessions(&transaction)?
                .iter()
                .any(|kept| kept.key == *key && kept.may_still_be_launching(started_at));
            if starting {
                Claim::AlreadyStarting
            } else {
                Claim::AlreadyClaimed
            }
        }
        other => unreachable!("one insert wrote {other} rows"),
    };
    transaction
        .commit()
        .context("failed to record the agent session")?;
    Ok(result)
}

/// A time as the record stores it: RFC 3339 in UTC to the microsecond, every value the same width,
/// so comparing the text compares the times.
fn stored_time(at: DateTime<Utc>) -> String {
    at.to_rfc3339_opts(SecondsFormat::Micros, true)
}

/// Records what became of the launch of `session`: `Opened`, or `Failed` with why.
///
/// Only the row under `key` still holding `session` changes, so a report from a launch whose row
/// another start replaced since changes nothing and says so.
///
/// # Errors
/// Returns an error when the row cannot be written.
///
/// # Panics
/// Panics if `outcome` is `Launching`, which only a claim writes.
pub fn record_outcome(
    conn: &Connection,
    key: &SessionKey,
    session: AgentSessionId,
    outcome: &LaunchOutcome,
) -> Result<Recorded> {
    assert!(
        *outcome != LaunchOutcome::Launching,
        "only a claim records a launch as launching"
    );
    let written = conn
        .execute(
            "UPDATE agent_sessions SET outcome = ?6, failure = ?7
             WHERE signal = ?1 AND step = ?2 AND trigger_kind = ?3 AND trigger_id = ?4
               AND session_id = ?5",
            params![
                key.signal_text(),
                key.step.as_str(),
                key.trigger.kind(),
                key.trigger.id(),
                session.to_string(),
                outcome.as_str(),
                outcome.failure(),
            ],
        )
        .context("failed to record what became of the agent session's launch")?;
    match written {
        1 => Ok(Recorded::Written),
        0 => Ok(Recorded::Superseded),
        other => unreachable!("the key is unique, yet {other} rows held it"),
    }
}

/// Every recorded session this build can read.
///
/// A row this build cannot read, such as one a later build wrote for another kind of signal or
/// with an origin or outcome this build does not know, is left out: it cannot stand for a request
/// this build would start a session for, and a later build writing one is no reason to stop.
///
/// # Errors
/// Returns an error when the table cannot be read.
pub fn sessions(conn: &Connection) -> Result<Vec<SessionRecord>> {
    let mut statement = conn
        .prepare(
            "SELECT signal, step, trigger_kind, trigger_id, origin, session_id, window_label,
                    outcome, failure, started_at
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
                row.get::<_, String>(9)?,
            ))
        })
        .context("failed to read the agent_sessions table")?;
    let mut records = Vec::new();
    for row in rows {
        let (signal, step, kind, id, origin, session, window_label, outcome, failure, started) =
            row.context("failed to read an agent_sessions row")?;
        let by = match origin.as_str() {
            "auto" => StartedBy::Auto,
            "manual" => StartedBy::Manual,
            _ => continue,
        };
        let outcome = match (outcome.as_str(), failure) {
            ("launching", _) => LaunchOutcome::Launching,
            ("opened", _) => LaunchOutcome::Opened,
            ("failed", Some(reason)) => LaunchOutcome::Failed(reason),
            _ => continue,
        };
        let (Some(key), Some(session), Ok(started_at)) = (
            SessionKey::from_stored(&signal, &step, &kind, &id),
            AgentSessionId::parse(&session),
            DateTime::parse_from_rfc3339(&started),
        ) else {
            continue;
        };
        records.push(SessionRecord {
            key,
            by,
            session,
            window_label,
            outcome,
            started_at: started_at.with_timezone(&Utc),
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

    fn session(raw: &str) -> AgentSessionId {
        AgentSessionId::parse(raw).unwrap()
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
            Claim::AlreadyStarting
        );
    }

    /// A `v` press while another start's launch may still be running is told so, so it can open
    /// nothing rather than a second session on the request.
    #[test]
    fn a_claim_on_a_launch_that_may_still_be_running_says_it_is_starting() {
        let conn = ready();
        let _ = claim(
            &conn,
            &new("RRE_abc", StartedBy::Auto, FIRST),
            at(),
            Replace::Nothing,
        )
        .unwrap();
        let later = at() + chrono::Duration::minutes(1);
        assert_eq!(
            claim(
                &conn,
                &new("RRE_abc", StartedBy::Manual, SECOND),
                later,
                Replace::FailedOrInterrupted {
                    older_than: later - domain::LAUNCH_DEADLINE
                }
            )
            .unwrap(),
            Claim::AlreadyStarting
        );
    }

    /// A launch past the deadline is interrupted, not starting, even where the claim may not
    /// replace it.
    #[test]
    fn a_kept_launch_past_the_deadline_is_not_starting() {
        let conn = ready();
        let _ = claim(
            &conn,
            &new("RRE_abc", StartedBy::Auto, FIRST),
            at(),
            Replace::Nothing,
        )
        .unwrap();
        assert_eq!(
            claim(
                &conn,
                &new("RRE_abc", StartedBy::Auto, SECOND),
                at() + chrono::Duration::minutes(7),
                Replace::Nothing
            )
            .unwrap(),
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
        let _ = record_outcome(
            &conn,
            &key("RRE_def"),
            session(SECOND),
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
        let _ = record_outcome(
            &conn,
            &key("RRE_abc"),
            session(FIRST),
            &LaunchOutcome::Opened,
        )
        .unwrap();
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
        let _ = record_outcome(
            &conn,
            &key("RRE_abc"),
            session(FIRST),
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
            claim(
                &conn,
                &retry,
                at(),
                Replace::FailedOrInterrupted { older_than: at() }
            )
            .unwrap(),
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
        let _ = record_outcome(
            &conn,
            &key("RRE_abc"),
            session(FIRST),
            &LaunchOutcome::Opened,
        )
        .unwrap();
        assert_eq!(
            claim(
                &conn,
                &new("RRE_abc", StartedBy::Manual, SECOND),
                at(),
                Replace::FailedOrInterrupted { older_than: at() }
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

#[cfg(test)]
mod liveness_tests {
    use super::{
        claim, ensure_table, record_outcome, sessions, Claim, Recorded, Replace, TableShape,
        CREATE_TABLE,
    };
    use chrono::{Duration, TimeZone, Utc};
    use domain::pr_id::PrId;
    use domain::{
        AgentSessionId, AgentStep, LaunchOutcome, NewSession, RepoSlug, ReviewRequestId,
        SessionKey, SessionTrigger, StartedBy,
    };
    use rusqlite::Connection;

    const FIRST: &str = "6f1c1f6e-3b1e-4c6a-9a51-2f8a3c1d9e70";
    const SECOND: &str = "0b0a8f53-6a3c-4a61-8f86-1a2a7c8d5e11";

    fn ready() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        assert_eq!(ensure_table(&conn).unwrap(), TableShape::Ready);
        conn
    }

    fn key() -> SessionKey {
        SessionKey {
            signal: PrId {
                repo: RepoSlug::new("ooloth", "hub"),
                number: 12,
            },
            step: AgentStep::Review,
            trigger: SessionTrigger::ReviewRequest(ReviewRequestId::parse("RRE_abc").unwrap()),
        }
    }

    fn new(by: StartedBy, session: &str) -> NewSession {
        NewSession {
            key: key(),
            by,
            session: AgentSessionId::parse(session).unwrap(),
            window_label: "hub#12 (alice): review-code".to_string(),
        }
    }

    fn now() -> chrono::DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 12, 15, 21, 0, 0).unwrap()
    }

    /// A `v` retry replaces only a row past the launch deadline (`older_than`), so a launch
    /// another TUI is still running keeps its row.
    #[rstest::rstest]
    #[case::a_launching_row_five_minutes_old_is_kept(5, None, false)]
    #[case::a_launching_row_seven_minutes_old_is_replaced(7, None, true)]
    #[case::a_failed_row_is_replaced_however_young(0, Some("no clone"), true)]
    fn a_retry_replaces_only_a_launch_past_the_deadline_or_a_failure(
        #[case] minutes_old: i64,
        #[case] failed: Option<&str>,
        #[case] replaced: bool,
    ) {
        let conn = ready();
        let written = now() - Duration::minutes(minutes_old);
        let _ = claim(
            &conn,
            &new(StartedBy::Auto, FIRST),
            written,
            Replace::Nothing,
        )
        .unwrap();
        if let Some(reason) = failed {
            let _ = record_outcome(
                &conn,
                &key(),
                AgentSessionId::parse(FIRST).unwrap(),
                &LaunchOutcome::Failed(reason.to_string()),
            )
            .unwrap();
        }
        let retry = claim(
            &conn,
            &new(StartedBy::Manual, SECOND),
            now(),
            Replace::FailedOrInterrupted {
                older_than: now() - Duration::minutes(6),
            },
        )
        .unwrap();
        assert_eq!(matches!(retry, Claim::Claimed(_)), replaced);
    }

    #[test]
    fn a_report_from_a_launch_whose_row_was_replaced_changes_nothing() {
        let conn = ready();
        let _ = claim(
            &conn,
            &new(StartedBy::Auto, FIRST),
            now() - Duration::minutes(10),
            Replace::Nothing,
        )
        .unwrap();
        let _ = claim(
            &conn,
            &new(StartedBy::Manual, SECOND),
            now(),
            Replace::FailedOrInterrupted {
                older_than: now() - Duration::minutes(6),
            },
        )
        .unwrap();
        let late = record_outcome(
            &conn,
            &key(),
            AgentSessionId::parse(FIRST).unwrap(),
            &LaunchOutcome::Opened,
        )
        .unwrap();
        assert_eq!(late, Recorded::Superseded);
        let read = sessions(&conn).unwrap();
        assert_eq!(read[0].session, AgentSessionId::parse(SECOND).unwrap());
        assert_eq!(read[0].outcome, LaunchOutcome::Launching);
    }

    #[test]
    fn a_rows_start_time_reads_back_as_written() {
        let conn = ready();
        let _ = claim(&conn, &new(StartedBy::Auto, FIRST), now(), Replace::Nothing).unwrap();
        assert_eq!(sessions(&conn).unwrap()[0].started_at, now());
    }

    /// A row this build cannot read, such as one a later build wrote, is skipped rather than
    /// stopping the TUI.
    #[rstest::rstest]
    #[case::another_kind_of_signal("ci:ooloth/hub#1", "auto", "launching")]
    #[case::an_origin_this_build_does_not_know("pr:ooloth/hub#1", "daemon", "launching")]
    #[case::an_outcome_this_build_does_not_know("pr:ooloth/hub#1", "auto", "abandoned")]
    fn a_row_this_build_cannot_read_is_skipped(
        #[case] signal: &str,
        #[case] origin: &str,
        #[case] outcome: &str,
    ) {
        let conn = Connection::open_in_memory().unwrap();
        // The shape a later build might write: the same columns without this build's CHECKs.
        conn.execute_batch(
            "CREATE TABLE agent_sessions (id INTEGER PRIMARY KEY, signal TEXT, step TEXT,
                trigger_kind TEXT, trigger_id TEXT, origin TEXT, session_id TEXT,
                window_label TEXT, started_at TEXT, outcome TEXT, failure TEXT)",
        )
        .unwrap();
        let insert = "INSERT INTO agent_sessions (signal, step, trigger_kind, trigger_id, origin,
                session_id, window_label, started_at, outcome, failure)
             VALUES (?1, 'review', 'review_request', ?2, ?3, ?4, 'w', ?5, ?6, NULL)";
        let _ = conn
            .execute(
                insert,
                rusqlite::params![signal, "RRE_x", origin, FIRST, now().to_rfc3339(), outcome],
            )
            .unwrap();
        let _ = conn
            .execute(
                insert,
                rusqlite::params![
                    "pr:ooloth/hub#12",
                    "RRE_abc",
                    "auto",
                    SECOND,
                    now().to_rfc3339(),
                    "opened"
                ],
            )
            .unwrap();
        let read = sessions(&conn).unwrap();
        assert_eq!(read.len(), 1);
        assert_eq!(read[0].key, key());
    }

    #[test]
    fn the_database_refuses_a_keypress_row() {
        let conn = ready();
        let refused = conn.execute(
            "INSERT INTO agent_sessions
                (signal, step, trigger_kind, trigger_id, origin, session_id, window_label,
                 started_at, outcome, failure)
             VALUES ('pr:ooloth/hub#12', 'review', 'keypress', 'x', 'manual', 'x',
                     'hub#12: review-code', 't', 'launching', NULL)",
            [],
        );
        assert!(refused.is_err());
    }

    /// The shape every database this build created holds. Changing it marks each existing table
    /// as another shape, so a change here comes with a migration keyed by this text.
    #[test]
    fn the_tables_shape_is_the_one_shipped() {
        assert_eq!(
            CREATE_TABLE,
            "CREATE TABLE agent_sessions (
    id INTEGER PRIMARY KEY,
    signal TEXT NOT NULL,
    step TEXT NOT NULL CHECK (step IN ('review')),
    trigger_kind TEXT NOT NULL CHECK (trigger_kind IN ('review_request')),
    trigger_id TEXT NOT NULL CHECK (trigger_id <> ''),
    origin TEXT NOT NULL CHECK (origin IN ('auto', 'manual')),
    session_id TEXT NOT NULL,
    window_label TEXT NOT NULL,
    started_at TEXT NOT NULL,
    outcome TEXT NOT NULL CHECK (outcome IN ('launching', 'opened', 'failed')),
    failure TEXT,
    UNIQUE (signal, step, trigger_kind, trigger_id),
    CHECK ((outcome = 'failed') = (failure IS NOT NULL))
)"
        );
    }
}
