---
number: 037
status: accepted
date: 2026-12-15
---

# 037 — Each agent session hub starts is recorded once per signal, step and trigger

_Status: accepted; built for review-code sessions only (`investigations::pr::review_record`)._

## Forced by

- [036](036-hub-starts-an-agent-session-without-a-keypress-in-repos-that-opt-in.md) starts each
  trigger's session at most once, even after I close its window. A window's name shows only that a
  session is open now ([019](019-drop-task-model-filesystem-sessions.md)), so a session I closed
  leaves nothing that stops it starting again.
- Whether a request is new cannot be read from what changed since a push
  ([030](030-whether-a-pull-request-is-my-turn-is-read-from-its-state-in-one-refresh.md)). GitHub
  records each review request as its own event with an id, and a re-request makes a new one while a
  push does not (`timelineItems(itemTypes: [REVIEW_REQUESTED_EVENT])`, read 2026-12-15).
- The instructions a step runs, and the agent tool that runs it, are expected to change: hub may
  come to own its instructions, and another tool may carry some steps. Neither change makes an old
  trigger new.
- The store's only table whose shape is versioned, `daemon_health`, is dropped and recreated when
  its shape changes, which loses at most one pass. A record of sessions dropped that way would
  restart every session it held.

## Decision

The profile's database holds an `agent_sessions` table, written by the TUI. Each row is one session
hub started:

| Column | Holds |
|---|---|
| `signal` | the signal the session is about, such as a pull request |
| `step` | hub's name for what the agent does, such as `review` |
| `trigger_kind`, `trigger_id` | what started it, such as `review_request` and GitHub's event id |
| `origin` | `auto` or `manual` |
| `session_id` | the session id hub gave the tool when it started it |
| `window_label` | what the terminal calls the session's window: its tmux name in tmux, its label in Rex |
| `started_at` | when it started |
| `outcome` | `launching`, `opened` or `failed` |
| `failure` | why the launch failed, set exactly when `outcome` is `failed` |

A row is unique on `signal`, `step`, `trigger_kind` and `trigger_id`. The instructions a step runs
and the agent tool are not recorded, so changing either never makes an old trigger new. hub writes
the row with outcome `launching` before it launches. A session hub starts on its own launches only
if that write added the row, and it never writes over a row that is there. So two TUIs on one
profile cannot both start one trigger on their own, and a refresh never starts a trigger a `v`
press recorded. A session started with `v` for a pending request is recorded the same way when it
can be: its write replaces a row whose launch failed, or whose `launching` row is older than the
longest a launch may take, which is how `v` retries. `ui/tui/src/auto_review/manual.rs` decides
what a press does in every other case, and a press on a row whose session opened goes to its tab
while the tab is open, and starts a second, unrecorded session once it has closed. A launch that outlives that limit fails, so every hub process reading the
record agrees on whether a launch is still starting. The launch outcome is the one fact about a
session nothing else knows; whether its tab is open is read from the terminal each time, by its
`window_label`, so a session stays tracked after its pull request leaves the list. In the TUI that
started it, an automatic launch that reported `opened` counts as starting until a listing of the
terminal taken after its report shows whether its tab is there. In any other hub process, and for
a `v` launch, an `opened` row is read from the terminal's tabs alone.

When the table's shape differs from the one this build writes, hub stops starting sessions on its
own and says so, rather than dropping the table. A change to the shape comes with a migration.

## Rejected

- **Window names alone.** Its strongest case: no store, and 019 already finds sessions that way.
  Rejected because a closed window leaves nothing, so the trigger starts again. Reverses if hub stops
  starting sessions on its own.
- **Keying a pull request's trigger on its head commit.** Its strongest case: the commit is already
  in every refresh. Rejected because a push starts a new session while a re-request without a push
  starts none, the opposite of what a request means. Reverses if GitHub stops recording request
  events.
- **A file per session.** Its strongest case: creating a file can be atomic too. Rejected because it
  is a second store beside the database, which the TUI could not query for history. Reverses if the
  sessions move to a process that has no database.
- **A persisted per-session state column updated on every transition.** Its strongest case: the
  row alone says what the session is doing. Rejected because whether a tab is open is the
  terminal's fact, and a stored copy is left wrong by a crash or a closed tab. Reverses if the
  terminal stops reporting tabs.

## Risk

A launch that fails after its row is written is not tried again on its own, so its trigger waits for
`v`, which writes over a failed or interrupted row. The row keeps the error, and the pull request's
row and detail pane show it.

A session is found by its window label, so a later session under the same label, such as a second
review-code tab on the same pull request, is read as the recorded one until it closes.

## Revisit when

A second agent tool carries a step, or a kind of signal arrives whose trigger has no stable id.

## Also update

- [x] 019: note that a record of started sessions sits beside window names, which still find open
  sessions.
- [x] store/README.md: the table, who writes it, and that its shape changes by migration.
