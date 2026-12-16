//! The record of every agent session hub starts, and every trigger it set aside (decision 037).

use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use domain::{AgentSessionId, AgentSessionRecord, RecordedOrigin, SessionKey, SessionOrigin};
use rusqlite::{params, Connection, OptionalExtension};

/// The table's shape. A table of any other shape is left as it is, because it holds the history
/// that stops a closed session from starting again; a change to this text comes with a migration.
const CREATE_TABLE: &str = "CREATE TABLE agent_sessions (
    id INTEGER PRIMARY KEY,
    signal TEXT NOT NULL,
    step TEXT NOT NULL CHECK (step IN ('review')),
    trigger_kind TEXT NOT NULL CHECK (trigger_kind IN ('review_request', 'keypress')),
    trigger_id TEXT NOT NULL CHECK (trigger_id <> ''),
    instructions TEXT,
    agent TEXT CHECK (agent IN ('claude-code')),
    origin TEXT NOT NULL CHECK (origin IN ('auto', 'manual', 'baseline')),
    session_id TEXT,
    window_label TEXT,
    started_at TEXT NOT NULL,
    UNIQUE (signal, step, trigger_kind, trigger_id),
    CHECK ((origin = 'baseline') = (session_id IS NULL)),
    CHECK ((session_id IS NULL) = (agent IS NULL)),
    CHECK ((session_id IS NULL) = (instructions IS NULL)),
    CHECK ((session_id IS NULL) = (window_label IS NULL))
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

/// Proof that a claim added the row for a started session, holding the session id that row
/// records.
///
/// Only [`claim`] makes one, since its field is private, so a session can be given its id, or an
/// automatic session be launched at all, only after its row was added by that same start, and only
/// under the id the row holds (docs/invariants/an-agent-session-hub-starts-on-its-own-is-recorded-before-it-opens.md).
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
    /// This write added the row. A started session's claim carries its [`ClaimedSession`]; a
    /// baseline row, which holds no session, carries none.
    Claimed(Option<ClaimedSession>),
    /// A row with the same signal, step and trigger was already there.
    AlreadyClaimed,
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

/// Adds `record` unless a row with its key is already there, timestamped `started_at`.
///
/// The insert is the claim: two writers that race on one key both run it, and only the one that
/// added the row gets `Claimed`.
///
/// # Errors
/// Returns an error when the row cannot be written, such as when the table has another shape.
pub fn claim(
    conn: &Connection,
    record: &AgentSessionRecord,
    started_at: DateTime<Utc>,
) -> Result<Claim> {
    let key = &record.key;
    let (origin, session, agent, instructions, window_label) = match &record.origin {
        SessionOrigin::Baseline => ("baseline", None, None, None, None),
        SessionOrigin::Started {
            by,
            session,
            agent,
            instructions,
            window_label,
        } => (
            by.as_str(),
            Some(session.to_string()),
            Some(agent.as_str()),
            Some(instructions.as_str()),
            Some(window_label.as_str()),
        ),
    };
    let added = conn
        .execute(
            "INSERT INTO agent_sessions
                (signal, step, trigger_kind, trigger_id, instructions, agent, origin, session_id,
                 window_label, started_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
             ON CONFLICT (signal, step, trigger_kind, trigger_id) DO NOTHING",
            params![
                key.signal_text(),
                key.step.as_str(),
                key.trigger.kind(),
                key.trigger.id(),
                instructions,
                agent,
                origin,
                session,
                window_label,
                started_at.to_rfc3339(),
            ],
        )
        .context("failed to record the agent session")?;
    match added {
        1 => Ok(Claim::Claimed(match &record.origin {
            SessionOrigin::Started { session, .. } => Some(ClaimedSession { session: *session }),
            SessionOrigin::Baseline => None,
        })),
        0 => Ok(Claim::AlreadyClaimed),
        other => unreachable!("one insert added {other} rows"),
    }
}

/// Every recorded session and skipped request this build can read, with where each came from.
///
/// A row this build cannot read, such as one a later build wrote for another kind of signal, is
/// left out: it cannot stand for a request this build would start a session for.
///
/// # Errors
/// Returns an error when the table cannot be read.
pub fn recorded(conn: &Connection) -> Result<Vec<(SessionKey, RecordedOrigin)>> {
    let mut statement = conn
        .prepare("SELECT signal, step, trigger_kind, trigger_id, origin FROM agent_sessions")
        .context("failed to read the agent_sessions table")?;
    let rows = statement
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
            ))
        })
        .context("failed to read the agent_sessions table")?;
    let mut recorded = Vec::new();
    for row in rows {
        let (signal, step, kind, id, origin) =
            row.context("failed to read an agent_sessions row")?;
        let origin = match origin.as_str() {
            "baseline" => RecordedOrigin::Baseline,
            "auto" => RecordedOrigin::Auto,
            "manual" => RecordedOrigin::Manual,
            other => unreachable!("the table's CHECK allows no origin {other:?}"),
        };
        if let Some(key) = SessionKey::from_stored(&signal, &step, &kind, &id) {
            recorded.push((key, origin));
        }
    }
    Ok(recorded)
}

#[cfg(test)]
mod tests {
    use super::{claim, ensure_table, recorded, Claim, TableShape};
    use chrono::{TimeZone, Utc};
    use domain::pr_id::PrId;
    use domain::{
        AgentKind, AgentSessionId, AgentSessionRecord, AgentStep, RepoSlug, ReviewRequestId,
        SessionKey, SessionOrigin, SessionTrigger, StartedBy,
    };
    use rusqlite::Connection;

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

    fn started(by: StartedBy, session: &str) -> AgentSessionRecord {
        AgentSessionRecord {
            key: key(),
            origin: SessionOrigin::Started {
                by,
                session: AgentSessionId::parse(session).unwrap(),
                agent: AgentKind::ClaudeCode,
                instructions: "skill:review-code".to_string(),
                window_label: "hub#12 (alice): review-code".to_string(),
            },
        }
    }

    fn at() -> chrono::DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 12, 15, 21, 0, 0).unwrap()
    }

    #[test]
    fn the_first_claim_on_a_trigger_is_the_only_one_that_starts_a_session() {
        let conn = ready();
        let manual = started(StartedBy::Manual, "6f1c1f6e-3b1e-4c6a-9a51-2f8a3c1d9e70");
        let auto = started(StartedBy::Auto, "0b0a8f53-6a3c-4a61-8f86-1a2a7c8d5e11");
        assert!(matches!(
            claim(&conn, &manual, at()).unwrap(),
            Claim::Claimed(_)
        ));
        assert_eq!(claim(&conn, &auto, at()).unwrap(), Claim::AlreadyClaimed);
    }

    #[test]
    fn a_new_request_on_the_same_pull_request_is_a_new_claim() {
        let conn = ready();
        let first = started(StartedBy::Auto, "6f1c1f6e-3b1e-4c6a-9a51-2f8a3c1d9e70");
        let again = AgentSessionRecord {
            key: SessionKey {
                trigger: SessionTrigger::ReviewRequest(ReviewRequestId::parse("RRE_def").unwrap()),
                ..key()
            },
            ..started(StartedBy::Auto, "0b0a8f53-6a3c-4a61-8f86-1a2a7c8d5e11")
        };
        assert!(matches!(
            claim(&conn, &first, at()).unwrap(),
            Claim::Claimed(_)
        ));
        assert!(matches!(
            claim(&conn, &again, at()).unwrap(),
            Claim::Claimed(_)
        ));
    }

    #[test]
    fn a_baseline_row_marks_a_trigger_as_claimed() {
        let conn = ready();
        let baseline = AgentSessionRecord {
            key: key(),
            origin: SessionOrigin::Baseline,
        };
        assert_eq!(claim(&conn, &baseline, at()).unwrap(), Claim::Claimed(None));
        let auto = started(StartedBy::Auto, "6f1c1f6e-3b1e-4c6a-9a51-2f8a3c1d9e70");
        assert_eq!(claim(&conn, &auto, at()).unwrap(), Claim::AlreadyClaimed);
    }

    #[test]
    fn the_database_refuses_a_baseline_row_that_holds_a_session() {
        let conn = ready();
        let refused = conn.execute(
            "INSERT INTO agent_sessions
                (signal, step, trigger_kind, trigger_id, instructions, agent, origin, session_id,
                 window_label, started_at)
             VALUES ('pr:ooloth/hub#12', 'review', 'review_request', 'RRE_abc', 'skill:review-code',
                     'claude-code', 'baseline', 'x', 'hub#12 (alice): review-code', 't')",
            [],
        );
        assert!(refused.is_err());
    }

    #[test]
    fn the_database_refuses_a_started_row_without_its_session() {
        let conn = ready();
        let refused = conn.execute(
            "INSERT INTO agent_sessions (signal, step, trigger_kind, trigger_id, origin, started_at)
             VALUES ('pr:ooloth/hub#12', 'review', 'review_request', 'RRE_abc', 'auto', 't')",
            [],
        );
        assert!(refused.is_err());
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
    fn each_recorded_row_reads_back_with_its_key_and_origin() {
        let conn = ready();
        let manual = started(StartedBy::Manual, "6f1c1f6e-3b1e-4c6a-9a51-2f8a3c1d9e70");
        let baseline = AgentSessionRecord {
            key: SessionKey {
                trigger: SessionTrigger::ReviewRequest(ReviewRequestId::parse("RRE_def").unwrap()),
                ..key()
            },
            origin: SessionOrigin::Baseline,
        };
        let _ = claim(&conn, &manual, at()).unwrap();
        let _ = claim(&conn, &baseline, at()).unwrap();
        assert_eq!(
            recorded(&conn).unwrap(),
            vec![
                (manual.key, domain::RecordedOrigin::Manual),
                (baseline.key, domain::RecordedOrigin::Baseline),
            ]
        );
    }

    #[test]
    fn a_started_sessions_claim_holds_the_session_id_its_row_records() {
        let conn = ready();
        let manual = started(StartedBy::Manual, "6f1c1f6e-3b1e-4c6a-9a51-2f8a3c1d9e70");
        let Claim::Claimed(Some(claimed)) = claim(&conn, &manual, at()).unwrap() else {
            panic!("a started record's first claim returns its session");
        };
        assert_eq!(
            claimed.session(),
            AgentSessionId::parse("6f1c1f6e-3b1e-4c6a-9a51-2f8a3c1d9e70").unwrap()
        );
        let stored: String = conn
            .query_row("SELECT session_id FROM agent_sessions", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(stored, claimed.session().to_string());
    }
}
