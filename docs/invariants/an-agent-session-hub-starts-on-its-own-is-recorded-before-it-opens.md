# An agent session hub starts on its own is recorded before it opens

## The invariant

A session hub starts without a keypress opens only after its row in `agent_sessions` was added by that same start, and it starts under the session id that row holds.

## Why it must hold

The row is what stops a request from starting a second session, after its tab closes, on another TUI, or on the next decision, which runs after every terminal poll ([Decision 037](../decisions/037-each-agent-session-hub-starts-is-recorded-once-per-signal-step-and-trigger.md)). A session that opened before its row existed, or that opened when the insert found a row already there, is a session nothing records: the next read starts another, and a launch that fails starts again within seconds. A session whose id differs from its row's cannot be matched to its transcript.

## What it forbids

- Launching an automatic session and recording it afterwards, even in the same function.
- Launching an automatic session when the insert returned anything but `Claim::Claimed`.
- Recording a session id other than the one passed to the agent tool as `--session-id`.
- A second launch path for automatic sessions that does not go through the claim.
- Writing over an existing row from an automatic start. Only a `v` press replaces a failed or interrupted row.

A session started with a keypress is outside this invariant. A `v` press on a pending request opens nothing while another start's launch may still be running (`Claim::AlreadyStarting`), and otherwise opens whether or not its row was added. It passes a session id only when its row was added. Every other key records nothing.

## How it is enforced

`store::agent_sessions::claim` is the only code that can make a `ClaimedSession`, because its field is private. It makes one only when its write added the row, or for a `v` press replaced a failed or interrupted one, holding that row's session id. Then the types enforce the rest for every launch made with `LaunchedBy::Unattended`, so the compiler refuses a breach there:

- `investigations::launch` takes a `LaunchedBy` (`ui/tui/src/investigations/launch.rs`). `LaunchedBy::Unattended(ClaimedSession)` cannot be built without a claim. It is the only launch that never moves tmux, looks for an open window in every session, and starts the session with the hook that holds its posts and pushes (`--settings`). `LaunchedBy::Keypress(Option<ClaimedSession>)` is for a key. In tmux it moves to the window it opens or finds. In Rex it opens its tab in the background, as every tab hub opens there does ([decision 035](../decisions/035-hubs-rex-tabs-open-beside-the-tui-and-name-their-project.md)), so in Rex nothing on screen tells a keypress launch from an automatic one. `--session-id` comes only from the claim either carries, as the id that claim recorded.
- The automatic path is `start_one` and the `start_off_loop` it spawns in `ui/tui/src/auto_review/executor.rs`. It builds its row through `investigations::pr::review_record`, as `v` does, claims it with `Replace::Nothing`, so a recorded request is never written over, and reaches the launch only from `Claim::Claimed`. It asserts that the label the row records is the name of the window that opens, and that the row's key is the request `domain::decide` chose.

`a_started_sessions_claim_holds_the_session_id_its_row_records` (`store/src/agent_sessions.rs`) checks that the claim carries the id its row stores, `a_recorded_session_starts_under_the_id_hub_recorded` (`ui/tui/src/investigations/command.rs`) that a launch passes that id to the agent tool, and `only_a_claim_allowed_to_replace_a_failed_start_does` (`store/src/agent_sessions.rs`) that a claim with `Replace::Nothing` never writes over a row. `just test` runs them.

What this does not cover: a new automatic path that launches with `LaunchedBy::Keypress(None)` would open a session nothing records, and without the hook that holds its posts and pushes. In tmux it would move to its window, so it would be seen. In Rex it would open in the background like any other tab, so nothing would show it. Nothing marks a launch as automatic except going through `start_one`, so such a path is caught only by review.
