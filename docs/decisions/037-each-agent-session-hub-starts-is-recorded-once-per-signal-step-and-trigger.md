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
- The store's only versioned table, `daemon_health`, is dropped and recreated when its shape
  changes, which loses at most one pass. A record of sessions dropped that way would restart every
  session it held.

## Decision

The profile's database holds an `agent_sessions` table, written by the TUI. Each row is one session
hub started, or one trigger set aside without a session:

| Column | Holds |
|---|---|
| `signal` | the signal the session is about, such as a pull request |
| `step` | hub's name for what the agent does, such as `review` |
| `trigger_kind`, `trigger_id` | what started it, such as `review_request` and GitHub's event id |
| `instructions` | what carried the step out, such as `skill:review-code` |
| `agent` | the tool the session ran in, such as `claude-code` |
| `origin` | `auto`, `manual` or `baseline` |
| `session_id` | the session id hub gave the tool when it started it |
| `window_label` | the label of the window the session opened in |
| `started_at` | when it started |

A row is unique on `signal`, `step`, `trigger_kind` and `trigger_id`. `instructions` and `agent` are
not part of that key. hub inserts the row before it launches and launches only if the insert added
it, so two TUIs, or a refresh and a keypress, cannot start one trigger twice. A session started by
hand is recorded the same way. A `baseline` row holds no session: it marks a trigger that was
already waiting when automatic sessions first turned on.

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

## Risk

A launch that fails after its row is inserted is not tried again, so its trigger waits for `v`. The
status bar says the launch failed.

## Revisit when

A second agent tool carries a step, or a kind of signal arrives whose trigger has no stable id.

## Also update

- [x] 019: note that a record of started sessions sits beside window names, which still find open
  sessions.
- [x] store/README.md: the table, who writes it, and that its shape changes by migration.
