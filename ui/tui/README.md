# ui/tui

The `hub-tui` binary — the **human-facing surface for hub**. This is where you
read urgency-ranked signals, open them in the browser, and launch agent investigation sessions
in their own tmux windows or Rex tabs.

Agents have no interface into a running TUI. [Decision 010](../../docs/decisions/010-hub-cli-as-agent-toolkit.md)
makes the `hub` CLI their toolkit, and it has no subcommands.

A Ratatui terminal dashboard with two screens: Signals, every item in one list ranked by urgency,
and Goals, the epics `hub.toml` lists. It auto-refreshes from SQLite and opens signals in the
browser via keyboard shortcuts.

## Architecture

On launch: load config → open SQLite → read the cached signals and the daemon's health record
together with `store::snapshot::read`. If the cache is fresh (under 30 min old, matching `SCHEMA_VERSION`),
render immediately from it. Otherwise render an empty list and kick off a live fetch in the
background.

The event loop runs on tokio and multiplexes these sources with `tokio::select!`:

- `crossterm::event::EventStream` — keyboard events
- `tokio::time::interval` (30 min) — a fetch of its own, when the signals on screen are older than that
- `tokio::time::interval` (1 min) — a redraw, and a read of the database: newer cached signals
  replace the list, and the daemon's record decides the status bar's warning
- `mpsc::Receiver<Result<Refresh>>` — results from background fetches
- `tokio::time::interval` (3 s) — an ask, on a blocking thread and one at a time, of every tab
  open in every session of the terminal, with each review tab's status, so a session hub
  started still counts after the TUI moves to another session
- `mpsc::Receiver` — the answer to that ask
- `mpsc::Receiver` — what each automatic launch, run off the loop, reports back
- `mpsc::Receiver` — what each launch a key started, run off the loop, reports back
- `mpsc::Receiver` — what `s` found when it brought a session into view
- `mpsc::Receiver` — how each update of the repository clones and their worktrees went

After each answer from the terminal, database read and launch report, the TUI runs
`domain::decide` over the listed pull requests, the `agent_sessions` record, the terminal's tabs
and its launches in flight, and starts what it says to (decision 036).

The status bar says nothing about the daemon while it refreshes on schedule. Otherwise it ends
with a warning naming what stopped, such as `! no refresh in 47m, notifications paused`, decided
by `DaemonRecord::status` in `domain/src/daemon_health.rs`. A read of the database that fails
leaves the signals on screen and shows `! can't read hub.db: <reason>` until a read succeeds. See
[the invariant](../../docs/invariants/the-daemons-health-and-the-signals-are-only-read-together.md).

Background fetches run in spawned tokio tasks and send results back over the
channel. The `rusqlite::Connection` stays in the main task (it is `Send` but not `Sync`, so
tasks cannot share it); tasks return a typed `Refresh`, the update step classifies it with
`workflows::freshness::classify`, and the main task upserts the payload only when the rule
accepted it. A refresh that came back with no signals while a source failed is not cached: the
screen keeps the earlier signals and their time, and the status bar names the failed sources. Goals
then keeps the last counts only for goals that couldn't be read (`goals_after_outage`). See
[the invariant](../../docs/invariants/a-refresh-that-reached-no-source-never-replaces-the-cache.md).

## State machine

Keyboard events flow through a pure Elm-style pipeline before any state
is mutated:

1. `key_to_action(app, key) -> Option<(Action, KeyPress)>` (`input.rs`) — maps a raw
   key event to an `Action` variant, with the `KeyPress` that proves a key asked for it. Only
   this function makes one, and a launch made as a keypress needs it. On Goals, only the keys
   every screen shares (`shared_key`) do anything. On Signals, three modes take every key
   before anything else, in this order: an open submenu (`review_picker_submenu_key` or
   `pr_action_submenu_key`), the query being typed (`query_mode_key`), and the
   merge confirmation (`merge_confirm_key`). `shared_key` comes next (quit, help, refresh
   and the number keys), then back and `gg`, and the remainder goes to `unified_list_keys`.
   Returns `None` for unmapped keys.
2. `App::update(action, key) -> Vec<Effect>` (`state/update/mod.rs`) — applies the action
   to app state and returns zero or more `Effect` values describing required
   side effects, such as `OpenUrl`, `Launch` or `Quit` (`state/types.rs`).
3. The event loop in `main.rs` carries out each effect: it opens a URL or a
   named tmux window or Rex tab, merges or labels on GitHub, or breaks the loop. `Quit`
   short-circuits any remaining effects in the same vec.

**Adding a new interactive behavior:**

1. Add a variant to `Action` in `state/types.rs`
2. Map one or more keys to it in the appropriate per-view function in
   `input.rs` (`unified_list_keys`, `merge_confirm_key`, or a new function for a new view), or in
   `shared_key` for a key every screen has
3. Handle it from `App::update()` in `state/update/mod.rs`, which handles app-wide actions
   itself and hands list actions to `signals.rs` and merge actions to `pr.rs`. The handler
   mutates state and/or returns one or more `Effect` values
4. If a new `Effect` variant is needed, add it to the enum in `state/types.rs`,
   handle it in `handle_effect()` in `main.rs`, and if it launches an investigation add a file
   in `investigations/` (see below). A launch is a `Launch` variant, carried as
   `Effect::Launch` and handled in `handle_launch()`, and an effect that opens a PR tool, such
   as the diff, lazygit or Octo, is an `Effect` variant of its own. Both matches list every
   variant, so an effect nobody handles fails the build. Which signal `i` launches what for is
   decided by `launch_for` in `state/update/signals.rs`: a goal's row gets the session that
   recommends its next step, and every other row the investigation `investigation_for` picks,
   which names every variant, so a new signal fails the build there until it gets an arm, `None`
   when `i` has nothing to launch.

## Render model

PR and issue bodies render through `src/markdown/`, a vendored and patched fork of tui-markdown.
Its [README](src/markdown/README.md) lists how it differs from upstream and how to re-sync it.

Render functions take `&mut Frame`, so testing one means drawing it into a `TestBackend`.
Decision logic is extracted into pure helper functions that unit tests call directly:

- `status_bar_left(app)` (`render/status_bar.rs`): what the left of the status bar shows:
  an open submenu's or the merge question's prompt and keys, else the flash message while
  one is set, else the keys the current view and selected item offer.
  `hint_spans` (`render/shared.rs`) draws the keys, each in the list title's style with its
  label dim
- `list_position_title(selected, row_count)` (`render/unified.rs`): the selected row's
  number out of every row in the filtered list, at the top right of the list's border
- `position_title_fits(left, right, block_width)` (`render/unified.rs`): whether that
  position fits beside the filter title; when it does not, it is left out
- `right_text(app, now)` (`render/status_bar.rs`): the whole right of the status bar, ending in
  `! hub.toml: unknown author …` when the author lists name one GitHub has no account for
- `right_status_text(profile, state, last_updated, now)` (`render/status_bar.rs`): the
  profile and the refresh state on the right of the status bar
- `daemon_warning(daemon, database_error, now)` (`render/status_bar.rs`): the warning that
  ends the status bar when the daemon's refreshes stop or `hub.db` cannot be read

Visual constants live in `render/theme.rs` (`urgency_color` and `urgency_style` are in
`render/shared.rs`) and are accessed by submodules via `super::`:

| Constant/function  | Value                        | Used for                        |
| ------------------ | ---------------------------- | ------------------------------- |
| `FOCUS_COLOR`      | `Color::Rgb(203, 166, 247)`  | focused borders and titles      |
| `LAVENDER`         | `Color::Rgb(180, 190, 254)`  | file and section labels in the PR pane |
| `YELLOW`           | `Color::Rgb(249, 226, 175)`  | review comments and still-requested reviewers in the PR pane, the status bar prompt |
| `stance_color(s)`  | green / red / `LAVENDER`     | a reviewer's stance (approved, changes requested, commented) in rows and the PR pane |
| `SELECTION_BG`     | `Color::Rgb(41, 45, 62)`     | list selection background       |
| `dim()`            | `Modifier::DIM`              | secondary and unfocused text    |
| `list_highlight()` | `SELECTION_BG` + `BOLD`      | stateful list widget highlight  |
| `urgency_color(u)` | red / yellow / cyan / blue   | urgency hue for text and bullets |
| `urgency_style(u)` | `fg(urgency_color(u))`       | urgency-coloured text spans     |

**A pull request's reviews.** A PR row that is not a draft counts its reviewers by where each
stands, such as `✓ 1  ✗ 1  ○ 2`: `✓` approved, `✗` asked for changes, `○` left only comment
reviews. Each reviewer counts once, at their latest approval or request for changes, or at
commented when they have neither (`PrActivity::reviewers`). The row leads with GitHub's decision,
`approved` or `changes requested`, when no counted verdict accounts for it, and says `no reviews`
when nobody has reviewed it. The `/` filter matches `approved`, `changes requested` and `commented`
for the counts a row shows. The detail pane's `reviewers` rows name who stands where, me as `you`,
then, after a `●`, everyone still asked, with requested teams counted together. Each kind of
reviewer takes at most two lines.

**Adding a screen with a number key:** add a variant to `NumberedScreen` and to its `ALL`. Every
`match` on `UiState::shown` then fails to compile until the screen has its keys, hints, help and
drawing. Any state of its own goes in `UiState`. An action only that screen has must not reach
Signals' handlers, which act on the hidden list. Add a full-screen snapshot test for it.

**Adding a new view of Signals:**

1. Add a variant to `Screen` in `state/types.rs`; include a `selected: usize` field if the view has
   a scrollable list
2. Switch to the new view in `App::update` from the action that opens it
3. Add a render function in `render/`; extract any decision logic (what to
   show, what hint to display) into a pure function alongside it
4. Dispatch to it in `render_signals()` in `render/mod.rs`
5. Add a full-screen snapshot test for the new view (see below)

## Snapshot tests

Render functions take `&mut Frame`, so tests use ratatui's `TestBackend` to
render into a real buffer and inspect the result as plain text.

Two helpers extract buffer content:

- `screen_text(buf)` (`test_support.rs`) — the full buffer as a multi-line string, one line
  per row. Use this for full-screen snapshots that cover borders, urgency
  dividers, item layout, and popup overlay.
- `status_row(buf)` (`render/mod.rs`) — the last row only. Use this for focused tests on
  status bar content across terminal widths or frame transitions.

The test suite keeps one full-screen snapshot per major screen state:

| Snapshot | What it locks in |
| --- | --- |
| `full_screen_unified_list_empty` | bare border with no position, no items, hints only in the status bar |
| `full_screen_unified_list_mixed_urgency` | urgency divider between tiers |
| `full_screen_unified_list_group_selected` | collapsed group row, with `l expand` in the status bar |
| `full_screen_unified_list_security_alerts_collapsed_under_their_repo` | a repo's security rows folded into one row that names the repo |
| `full_screen_unified_list_my_jira_issue_beside_others_collapsed_by_status` | my Jira issue as its own row, and others' issues folded under a header naming their status |
| `full_screen_unified_list_goal_with_nested_steps` | a goal as its epic's row, labelled `Goal`, with its open sub-issues nested under it, `ready` on steps that can start, an issue ranked above Low on its own row naming its epic, and Low issues in no goal folded under `No goal` |
| `full_screen_unified_list_goal_detail_says_steps_left` | a goal's row selected with its epic's detail pane, whose bottom border says how many steps are left |
| `full_screen_unified_list_pr_selected` | PR item selected with the investigate and review hints, "2/2" on the list border; the session hint does not fit in 80 columns |
| `full_screen_unified_list_empty_filter_result` | category filter with no matching items, "Nothing matches." in the body |
| `full_screen_unified_list_category_filter` | focus-colour border + category label in title |
| `full_screen_unified_list_committed_query` | focus-colour border + query text in title |
| `full_screen_unified_list_query_input` | yellow border while query is being typed |
| `full_screen_unified_list_narrow_terminal` | 40-col terminal, rows truncated to width |
| `full_screen_unified_list_scrolled` | 15 items, last selected, scroll offset visible |
| `full_screen_unified_list_help_popup` | keybind popup overlaid on list |
| `full_screen_unified_list_dev_profile` | `dev` profile label at the right of the status bar |
| `full_screen_unified_list_refreshes_overdue` | the daemon warning crowding the key hints at 80 columns |
| `full_screen_unified_list_unknown_author` | a misspelled author named as a problem in `hub.toml` at the right of the status bar |
| `full_screen_unified_list_turn_reasons_{80,200}` | a turn's reason after `PR`, in one column, never truncated |
| `full_screen_unified_list_agent_statuses` | three PRs' agent statuses in place of their turn reasons |
| `split_view_pr_queued_for_an_automatic_review` | a request's detail pane giving its place in the automatic review queue |
| `split_view_pr_whose_automatic_review_failed` | a request's detail pane giving why its automatic review did not start, wrapped |
| `full_screen_unified_list_review_dispositions` | each disposition's row text in place of a turn reason, and a closed session's row keeping its own |
| those in `render/goals.rs` | the Goals screen in each state: no goals and why, each kind of goal, a list longer than the screen, and the help |
| `full_screen_merging_pr` | merge confirmation prompt in the status bar, under the PR body |
| `full_screen_expanded_group_first_child_selected` | group expanded, first item selected |
| `full_screen_expanded_group_last_child_selected` | group expanded, last item selected |
| `split_view_pr_selected` | detail pane open on a PR |
| `split_view_issue_selected` | detail pane open on an issue |
| `split_view_log_error_kind_selected` | detail pane open on a kind of log error from a capped read, with its newest occurrence whole |
| `split_view_log_error_kind_missing_its_exception_lines` | the same pane when hub could not fetch the lines naming its exception |
| `split_view_placeholder_for_ci_item` | placeholder in the detail pane for an item with no detail view |
| `split_view_empty_filter_result` | a filter that matches nothing keeps one list row for "Nothing matches." above the detail pane |
| `split_view_pr_scrolled` | detail pane scrolled down |
| `split_view_pr_with_loose_task_list` | a loose task list in a PR body, each checkbox on its bullet's line |
| `split_view_narrow_terminal` | detail pane on an 80-col terminal |
| `split_view_multi_urgency_tiers` | list height includes the urgency divider |
| `split_view_list_capped_at_20_percent_of_viewport_height` | list capped at a fifth of the screen |
| `fullscreen_list_after_esc_from_split_view` | the list on its own once the pane is closed |

**Add a new snapshot whenever you introduce** a new screen variant, a new
item type that changes how a row renders (different hint, different dot
style), or a new layout mode. The snapshot is the acceptance test for
the visual change.

**Use a unit test instead** for pure functions (`wrap_text`,
`right_status_text`, `daemon_warning`) where the interesting variation is
parameterised logic or time-sensitive data that cannot go in a
deterministic snapshot.

**To update snapshots after an intentional change:**

```bash
just test-update
```

## Investigations

Investigation types live in `investigations/`, one file per kind of signal; `log_error.rs`
serves both GCP and Loki. Each exposes
a function that returns a `LaunchConfig` (`config()` for most; `ask_config()`
and `review_config()` for pull requests) with a system prompt, a context-specific
prompt string, and tool/model settings. The system prompt is loaded via
`include_str!` from `prompts/`, except a pull request's, a vulnerable package's and a goal's,
which `pr.rs`, `security.rs` and `goal.rs` write themselves. `goal.rs` builds the session `i`
opens on a goal's row: it runs `prioritize` on the epic. `launch.rs` holds the shared launch function,
`command.rs` builds the command it runs, and `unattended.rs` holds the hook that makes an
automatic session ask before a send it recognises. `src/terminal/` opens the window in tmux or Rex,
whichever encloses the TUI ([Decision 029](../../docs/decisions/029-hub-opens-windows-in-whichever-of-tmux-or-rex-encloses-it.md)). A Rex tab opens in the background, in the session that holds the TUI's pane, labelled with its project and its signal, which is how a later launch finds it again ([Decision 035](../../docs/decisions/035-hubs-rex-tabs-open-beside-the-tui-and-name-their-project.md)).

Use the existing types in `investigations/` as templates when adding a new one.

### Worktree routing

Each investigation's handler in `main.rs` passes `launch()` a `WorktreeSpec` variant that
controls which git worktree the agent session opens in. The right choice depends on whether the
work needs a repository at all, and whether it is PR-specific.

| Variant         | When to use                                                    | Examples       |
| --------------- | -------------------------------------------------------------- | -------------- |
| `EphemeralFresh`| Any session in a repository that is not about one pull request: an investigation can end in a fix, and a goal's session reads the code its steps touch | every launch but a pull request's and a media row's |
| `PullRequest`   | PR-specific branch; persistent across re-opens                 | All PR types   |
| `CurrentDir`    | No repository needed; runs in the TUI's working directory      | MediaBlocked   |

**Do not route investigations to the default-branch worktree directly.**

`~/.hub/repos/<repo name>/<branch>/` is reset unconditionally with
`git reset --hard origin/<branch>` by the TUI, at startup, on `r` and every 30 minutes, and
whenever an `EphemeralFresh` session starts in that repository. That keeps it a current copy of the
code to search while the TUI is open.

An agent working directly in that directory is reset mid-session whenever the refresh
runs, silently discarding scratch changes, checked-out branches, or local commits that
haven't been pushed yet. `EphemeralFresh` is immune because each
investigation gets its own detached-HEAD worktree that the refresh loop never touches.
Its window's command removes it once the agent exits, unless it holds uncommitted or unpushed
work or a process is still working in it, in which case the window says why it kept it
([the invariant](../../docs/invariants/a-worktree-is-kept-while-it-holds-work-or-a-session.md)).
A launch whose window fails to open removes it the same way. Closing the tab or window before the agent exits skips that
command and leaves the worktree behind.

### PR sessions

Both `i` and `v` open an interactive Claude Code session in a per-PR git worktree
(`~/.hub/repos/<repo name>/pr-<number>/`). They differ in whether a skill is chosen.

`i` chooses nothing. It opens a session carrying the PR number, repo, and whether
the PR is yours, with no task prompt, ready for a question. Routing `i` by PR kind
was tried and removed in `9f402d6` for being too prescriptive, so treat a request
to make `i` "smarter" as a change of direction rather than a fix.

`v` opens the review picker, which is the only place a person selects a skill. Which
reviews it offers depends on who wrote the PR, because a session on another person's
branch must not edit it:

| Key | Your PR (`Mine`, drafts too)   | Someone else's (`Peer`)                 |
| --- | ------------------------------ | --------------------------------------- |
| c   | `/review-code`                 | `/review-code`                          |
| f   | `/review-converge`             | not offered                             |
| m   | `/review-pr-comments-converge` | not offered                             |

The offered set lives in `PrOwnership::review_options` (`src/state/types.rs`), which
the status bar renders from and the key handler resolves against. Adding a review
means adding a `PrReview` variant and a row to that table; the bar and the handler
cannot drift apart because there is only one table. A review that runs a skill hub does
not start yet also needs a `domain::ReviewSkill` variant, which names its slash command
and the activity its Rex tab's label ends in.

**Sessions hub starts, and what a row shows.** In a repository whose `github-prs`
workflow sets `auto_review = true`, a TUI on the `default` profile starts a `review-code`
session on its own for some requests for your review. `domain::decide`
(`domain/src/auto_review.rs`) decides which ones and in what order, and decision 036 says why.
The session opens in the background, a detached tmux window or a background Rex
tab, so what you see and where your keys go stay as they were. Whether a TUI starts them is
decided from the profile and `HUB_AUTO_REVIEW` by `domain::AutoReviewSwitch::parse`. While a
repository has opted in, the status bar says when they are off. A `review-code`
session hub starts on its own is always recorded in `agent_sessions` before it opens, and Claude Code
starts under the recorded session id (decision 037). What a `v` press does about a request
whose session failed, is starting or opened is decided in `src/auto_review/manual.rs`
(`press_start` and `after_claim`).

Each such request's row says what hub does about it in place of its turn reason, such as
`agent queue #N`, `agent reviewing` or `review requested · manual`
(`domain::Disposition::row_text`). The detail pane's `review` field says why, such as
`automatic, 2nd in queue` (`Disposition::detail_text`). While automatic reviews are paused,
such as outside tmux and Rex, the status bar shows `! auto-review paused: <reason>`. Any other PR with a `review-code` tab open shows its
agent's status the same way, from Rex's `program_status`; tmux reports no state, so a PR
window there reads `agent session open`. `s` brings the PR's session into view
(decision 038).

## Cache and schema version

The cache is a single SQLite row (see `store::status_cache`). `SCHEMA_VERSION` is a
constant in `workflows::status`. When the TUI reads a cached row, it checks
`schema_version == SCHEMA_VERSION` before deserializing. At startup a mismatch triggers a
live fetch, discarding the stale row. The once-a-minute database read skips a mismatched row and
keeps the signals on screen.

Today both the TUI (its own refresh, when the signals on screen are older than
`REFRESH_INTERVAL_SECS`) and `hub-daemon` write this same row. Decision 021 makes the daemon the
row's only writer; decision 022's status line says how much of that is built.

**Bump `SCHEMA_VERSION` whenever `StatusReport` or any nested type changes in
a way that would break deserialization of a cached row.** Forgetting to bump
means a binary reads a payload of another shape, and serde's error stops the TUI with "failed to
deserialize cached status" at startup, or "failed to deserialize the cached signals" in the
once-a-minute read.

`the_cached_payload_format_is_pinned_to_its_schema_version` in `workflows/src/status.rs`
snapshots one signal of each public kind and one of each kind of goal, with every field filled,
beside `SCHEMA_VERSION`. A change to the format fails it, and accepting the new snapshot is the
moment to decide on the bump.
It does not show a renamed enum variant the payload does not use, or a change to the private
signals. A new public kind of signal is added to `every_public_signal` in the same file by hand.

Rules of thumb:
- Adding a new variant to `StatusItem`, or to any other enum in the payload → bump (a binary built before it cannot read a row that holds it)
- Removing or renaming a field → bump
- Changing a field's type → bump
- Adding a new optional field with `#[serde(default)]` → no bump needed
- Renaming the enum variant itself → bump

## Navigation

A number key shows a screen, and the line at the top names each one and marks the one showing.
`state::NumberedScreen` holds the screens that exist and their keys. While a search is being typed a
number is text, and in a menu, the help and the merge confirmation it does what any other unused key
does there. Signals keeps its own state while another screen shows.

**Goals** — the epics `hub.toml` lists under `[goals]`, in its order, each with how many of its
tickets have landed and how many are open. Landed means closed as completed. A ticket closed as not
planned or as a duplicate is in neither count, and an epic closed that way says `dropped`. An entry
hub has no epic for says why. Nothing here opens or starts a goal, and a list longer than the screen
ends by saying how many more there are.

**Signals** — the list (`UnifiedList`), with an optional split detail pane, and the merge confirmation (`MergingPr`), which shows the PR body in place of the list. `Enter` opens the pane; `Esc` closes it.

**UnifiedList** — every signal ranked by urgency, with related signals folded into groups that `l` and `h` open and close

An open issue whose parent hub doesn't list, with open sub-issues in the repos and projects hub reads, is a goal. Its row is the epic's own, labelled `Goal` where any other GitHub issue's says `Issue`, with the usual ` (N)` count of the rows nested under it after its title, and its open sub-issues nest under it at every level, in the order its tracker shows them. A step that nothing open blocks, nor any parent between it and its epic, shows `ready`; when hub doesn't list the epic's own parent (it is closed, or sits where hub doesn't read), the epic's blockers and those of every open issue above it but the top one count too. An issue ranked above Low leaves its goal, with its open sub-issues, for a row of its own that shows `in #N` and the epic's title. The epic's detail pane says how many steps are left (`domain::goals::OpenIssue::steps_left`), which can differ from the row's count. `domain::goals::find` decides which issues each goal holds and which steps are ready. A goal whose open issues all left it shows as the epic's row alone, with no ` (N)` after its title. When a repository has more than one Low issue in no goal, they fold under a `No goal` group for it. A search keeps each matching row with the rows above it that lead to it, a goal whose epic matches keeps everything under it, and every other row is filtered before it joins a group, so it keeps its rank. A search for `issue` matches a goal's row too. `goal` counts for every row under a goal, so `-goal` leaves out whole goals and `goal ready` finds their ready steps. `display::pipeline::build_unified` decides where each row goes and which a search keeps.

| Key        | Action                                          |
| ---------- | ----------------------------------------------- |
| j / ↓      | next item                                       |
| k / ↑      | prev item                                       |
| l          | expand group                                    |
| h          | collapse group (on a row inside one, or a collapsed group inside one, collapse the group above it) |
| g g        | move to top                                     |
| G          | move to bottom                                  |
| Ctrl-d     | page down                                       |
| Ctrl-u     | page up                                         |
| Enter      | open split detail pane (or no-op if already open) |
| Esc        | close split detail pane (if open), otherwise clear filter |
| i          | investigate (auto-routes by item type; on a goal's row, starts a session that recommends its next step; flashes "No investigation mapped" for a signal with none) |
| o          | open URL in browser                             |
| v          | open review picker (PR only; see PR sessions)   |
| s          | bring the PR's agent session into view: its review, else its investigation (Rex needs Remote Control; flashes "No agent session open" when none is) |
| p          | filter to PRs                                   |
| O          | filter to issues (GitHub, Linear and Jira) and security alerts |
| e          | filter to errors                                |
| a          | clear filter                                    |
| /          | start query filter                              |
| r          | refresh                                         |
| ?          | toggle help                                     |
| q / Ctrl-C | quit                                            |

**Split detail pane** — additional keys while the detail pane is open

| Key        | Action                                          |
| ---------- | ----------------------------------------------- |
| J          | scroll detail down                              |
| K          | scroll detail up                                |
| Esc        | close split detail pane                         |
| m          | merge PR (PR only)                              |
| d          | open PR submenu (PR only; see below)            |
| a          | approve for agent (issue only; otherwise clears filter)         |

**PR submenu** — keys after `d` on a PR in the detail pane

| Key        | Action                                          |
| ---------- | ----------------------------------------------- |
| d          | show the PR diff in delta, in its own window    |
| l          | open the PR in lazygit                          |
| o          | open the PR in octo                             |
| Esc / other| dismiss the submenu, keep the detail pane open  |

## Terminal cleanup

The TUI enters raw mode and the alternate screen on launch. On exit, including when the event loop
returns an error, `TerminalSession`'s `Drop` turns raw mode off, leaves the alternate screen and
shows the cursor.

A panic on the TUI's own thread is handled by a panic hook instead, which restores the terminal
before the panic message prints, so the message stays on screen. `Drop` skips its restore while
panicking, because leaving the alternate screen a second time wipes that message. A panic on
another thread, such as a fetch task, leaves the terminal alone, because the TUI keeps running.
Telling the two apart relies on `#[tokio::main]`'s multi-thread runtime, which polls `main` on its
own thread and runs spawned tasks on worker threads.

## Playbooks

| Doc                                                          | Covers                              |
| ------------------------------------------------------------ | ----------------------------------- |
| `docs/playbooks/add-a-workflow.md`                           | Adding a workflow end to end        |
| `docs/playbooks/add-a-private-workflow.md`                   | Adding a private workflow end to end |
| `docs/architecture/private-workflows.md`                     | Device-specific module cfg pattern  |

## Running

```bash
just tui          # build and run (with secrets and hub-private workflows if installed)
```
