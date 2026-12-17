# store

Local SQLite access. Reads and writes domain entities to the local database.

**Rules:**
- One file per domain entity
- Imports domain types; never imported by domain
- The only code that runs SQL against the database. The TUI and the daemon hold the `Connection`
  this crate opens and pass it back to it

**Lives here:** queries, inserts, upserts, migrations, connection setup.

## Tables

- `status_cache` (`status_cache.rs`): one row holding the serialized status payload the TUI reads.
- `daemon_health` (`daemon_health.rs`): one row describing the daemon's last pass, or its last
  failed attempt to obtain credentials. `record` writes it in the same transaction as the payload
  when the pass replaced it, and `record_credential_attempt` writes it alone.
  `only_the_store_names_the_daemon_health_table` in `scripts/` keeps the table's SQL inside this
  file. See [Decision 026](../docs/decisions/026-daemon-health-is-one-row-in-its-own-table.md).

- `agent_sessions` (`agent_sessions.rs`): one row per review request a `review-code` session was
  started for, by `v` or on its own, holding the latest start; its key and columns are in
  `CREATE_TABLE`. A `v` session with no pending request, or whose row holds a session that
  opened, is not recorded. The TUI writes the table, and a row is written `launching` before its
  session opens, so two writers cannot both claim one trigger, and a press whose row holds a launch
  that may still be running opens nothing. A failed row is kept, so an automatic start is never retried in a loop, and only
  a `v` press writes over it, or over a `launching` row older than `domain::LAUNCH_DEADLINE`. A table of another shape is left as it is and nothing is recorded,
  because the rows are the history that stops a closed session from starting again: its shape
  changes only with a migration. See [Decision 037](../docs/decisions/037-each-agent-session-hub-starts-is-recorded-once-per-signal-step-and-trigger.md).

## Reading

`snapshot::read` (`snapshot.rs`) is the only public read of `status_cache` or `daemon_health`. It returns the cached
signals and the daemon's last record from one read transaction, so the two always come from the same
moment. See [the invariant](../docs/invariants/the-daemons-health-and-the-signals-are-only-read-together.md).

## Database path

`store::status_cache::connect(profile)` opens the whole of `~/.hub/<profile>/hub.db`, the file that
holds every table, sets WAL mode and a 5-second busy timeout, and drops the `tasks` and
`task_comments` tables if they exist. The profile comes
from `HUB_PROFILE` via `config::profile::from_env()` and is `default` when unset, so the
installed hub reads `~/.hub/default/hub.db` and anything run through `just` reads
`~/.hub/dev/hub.db`. See [decision 024](../docs/decisions/024-hub-state-is-per-profile.md).

On first run after upgrading from an older build, `connect()` copies a database from an
older layout via `VACUUM INTO`, a WAL-safe one-time migration. Two layouts are tried,
newest first: `~/.hub/hub.db` (before profiles) and `~/Library/Application Support/hub/hub.db`
on macOS (before that). The source file is left in place, and later runs skip the migration
because the destination already exists.

**Only the `default` profile inherits.** Migrating into `dev` would copy the real cache into
the sandbox, which is the collision profiles exist to prevent, so `dev` always starts empty.

The profile directory is created automatically if absent. The `bundled` feature compiles
SQLite in — no system dependency.

## SQLite (rusqlite)

```toml
rusqlite = { version = "0.31", features = ["bundled"] }
```

```rust
let conn = Connection::open(&db_path)?;
conn.execute("INSERT INTO items (title) VALUES (?1)", [&title])?;
let count: i64 = conn.query_row("SELECT COUNT(*) FROM items", [], |r| r.get(0))?;
```

`rusqlite::Connection` is `Send` but not `Sync`. A connection can move into one task, but a
reference to it cannot be shared across tasks, and holding a reference across an `.await` in a
spawned future makes that future non-`Send`. The TUI pattern is correct: keep the connection
in the main task and send results over an `mpsc` channel from spawned tasks.

Upgrade to `sqlx` if async DB access becomes necessary.
