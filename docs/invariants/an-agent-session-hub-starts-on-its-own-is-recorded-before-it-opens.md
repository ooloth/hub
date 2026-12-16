# An agent session hub starts on its own is recorded before it opens

## The invariant

A session hub starts without a keypress opens only after its row in `agent_sessions` was added by that same start, and it starts under the session id that row holds.

## Why it must hold

The row is what stops a request from starting a second session, after its tab closes, on another TUI, or on the next database read a minute later ([Decision 037](../decisions/037-each-agent-session-hub-starts-is-recorded-once-per-signal-step-and-trigger.md)). A session that opened before its row existed, or that opened when the insert found a row already there, is a session nothing records: the next read starts another, and a launch that fails starts again every minute. A session whose id differs from its row's cannot be matched to its transcript.

## What it forbids

- Launching an automatic session and recording it afterwards, even in the same function.
- Launching an automatic session when the insert returned `AlreadyClaimed` or failed.
- Recording a session id other than the one passed to the agent tool as `--session-id`.
- A second launch path for automatic sessions that does not go through the claim.

A session started with a keypress is outside this invariant: it opens whether or not its row was added, and passes a session id only when it was.

## How it is enforced

`store::agent_sessions::claim` is the only code that can make a `ClaimedSession`, because its field is private, and it makes one only when its insert added a started row, holding that row's session id. Two types then do the enforcing, so the compiler refuses a breach:

- `LaunchConfig.session_id` is an `Option<ClaimedSession>`, so `--session-id` can only come from a claim, and only as the id that claim recorded.
- `start_review` (`ui/tui/src/main.rs`) launches through `ReviewLaunch`, whose `Automatic` variant holds a `ClaimedSession`, so an automatic launch cannot be written without the claim.

`a_started_sessions_claim_holds_the_session_id_its_row_records` (`store/src/agent_sessions.rs`) checks that the claim carries the id its row stores, and `a_recorded_session_starts_under_the_id_hub_recorded` (`ui/tui/src/investigations/command.rs`) that a launch passes that id to the agent tool. `just test` runs both.

What this does not cover: a new launch path that calls `investigations::launch` directly with no session id, bypassing `start_review`, would open an unrecorded automatic session and compile. Nothing marks a launch as automatic except going through `start_review`, so such a path is caught only by review.
