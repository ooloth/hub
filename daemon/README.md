# daemon

The `hub-daemon` binary — hub's **unattended surface**. Refreshes the signal cache with nobody
present ([Decision 020](../docs/decisions/020-hub-runs-an-unattended-surface.md)).

**Rules:**

- An entry point, like `ui/`: bootstraps config, wires deps, calls workflows
- Sits beside `ui/` rather than inside it, because `ui/` means user interface and this has no user
- I/O lives in `main.rs` and the edge files named under Files; the rest computes from what it is
  handed

**Lives here:** the refresh sequence, applying the rule for when a refresh may replace the cache
(the rule itself is `classify` in `workflows/src/freshness.rs`), recording each pass (the payload
when it replaced it, and the health record always), and the pull request notifications.

## What it does today

A startup line, a `credentials_obtained` line once credentials arrive, then a pass, then one every
15 minutes (`--interval` changes it), each pass logged as one line and recorded in the health
record. One daemon per profile: a second refuses, naming the first.
`--once` runs a single pass and exits. `just daemon-start` runs the installed binary under launchd
for the `default` profile, at every login, logging to `~/.hub/default/daemon.log`. When the daemon
cannot obtain its credentials, it records who was not answering and tries again in the same
process: within about a second after a prompt went unanswered or `op` reached its 90-second
deadline, so a fresh prompt is on screen, and otherwise waiting a second, then doubling up to a
minute. When an attempt finds the 1Password app not running, the daemon opens it (`open -a
1Password`), at most once a minute, so someone returning sees it asking to be unlocked. It never
closes or quits the app. After 10 minutes without credentials it posts a macOS notification through
`terminal-notifier`, saying signals have paused and what's needed, then again every hour while they
stay missing. Each replaces the last, and once credentials arrive the daemon removes it.

It also posts one card that counts the pull requests that are my turn. Whose move it is is read from
what one refresh saw of the pull request, never compared with a push or with an earlier refresh
(`domain/src/pr_turn.rs`). Someone else's pull request is my turn when my review is requested,
unless it is a draft. On my own, the move is mine unless a review request is pending or a thread I
answered last waits on a person's reply, and anything waiting on me overrides that: a thread whose
newest comment is someone else's, changes requested by a reviewer not asked again, or a person's
review body newer than anything of mine. Each turn has the most useful next move as its reason, in
this order: `feedback`, `checks failing`, `draft`, `ready to merge` or `conflicts` once it is
approved, and `no review requested` when nobody else is asked and nothing waits on anyone. Failing checks
and an approval come before a pending request too, and an approved pull request blocked by anything
but a running check is read as not approved.

The card's title says how many pull requests are waiting, such as "3 PRs are waiting for you", and
its message has one row per reason, such as "2 need your review", in a fixed order: review requests
and feedback first, drafts last (`domain/src/waiting_card.rs`). It names no pull request, and
clicking it opens nothing. It is posted in the profile's own group, `hub-<profile>-turns`, after
every refresh that finds a turn, so it shows again each time even when nothing changed. A pull
request stops being counted only when every source of turns answered (my open pull requests, my
drafts, and review requests), so a source that failed never takes one away; a card built from such
a refresh says "GitHub didn't provide complete results". When a refresh that heard from every source
finds no turn, the card is removed. The daemon also removes any per-pull-request cards an earlier
build left showing, listing them before each refresh until a listing succeeds. Listing and posting
happen beside the passes, so no pass waits on `terminal-notifier`.
The TUI's status bar warns when the daemon's refreshes stop, reading the health record from the
database (#364). The TUI asking the daemon for a pass is
[#365](https://github.com/ooloth/hub/issues/365).

## Files

- `main.rs` — parses flags, takes the lock, prints the startup line, reads `hub.toml`, obtains
  credentials once, then runs passes. It calls each edge, including each pass's fetch and write
- `credentials.rs` — `obtain`, which resolves credentials until they arrive, `Backoff`, the waits
  between attempts, `AttemptReport`, the log line for a failed attempt, and `ObtainedReport`, the
  line once they arrive. No I/O of its own
- `startup.rs` — `Startup`, the line printed before credentials load, and `StartupFailure`, the
  `start_failed` line for a start that ends before them. Pure
- `instance_lock.rs` — one daemon per profile: the `flock` on `~/.hub/<profile>/daemon.lock`
- `schedule.rs` — `every`, which runs a pass now and then once per period, never catching up
- `pass.rs` — `PassReport`, the per-pass log line, and what `--once` exits with. Pure. The pass
  itself, `domain::daemon_pass::Pass`, lives in `domain/` so the store can record it
- `refresh.rs` — `params` and `fetch`, which asks all sources once and merges the answers. The
  network edge
- `notification.rs` — the `terminal-notifier` commands: the missing-credentials notification, the
  card counting the pull requests waiting on me, and listing the cards showing. The notification
  edge
- `pr_notifier.rs` — `PrNotifier`, which posts, removes or leaves the card to match the turns each
  pass hands it, removes leftover per-pull-request cards, and its log lines. What is counted is
  decided in `domain::waiting_on_me` and what to do with the card in `domain::waiting_card`, purely
- `onepassword_app.rs` — `open`, which runs `open -a 1Password` when the app is not running. The
  1Password app edge
- `cache.rs` — `open` and `record`, which writes the pass and its payload in one transaction and
  falls back to recording the pass as failed, and `record_credential_attempt`. The SQLite edge

`refresh::fetch` takes no database handle on purpose: `rusqlite::Connection` is not `Sync`, so
holding one across the fetch would make the surrounding future non-`Send` and unspawnable. The
interval loop (`schedule::every`) needs it spawnable, and so will the socket server planned in
[#327](https://github.com/ooloth/hub/issues/327) and named in
[Decision 021](../docs/decisions/021-daemon-owns-signal-refresh.md).

## The rule that makes this more than a wrapper

`workflows::status::run` returns `Ok` whether or not anything answered. A failing source goes
into `Refresh::sources` with its reason and is named in `StatusReport::errors`, while the rest
still contribute items. So a total outage produces a well-formed report with an empty item list,
and writing that over a populated cache is silent data loss. A source that does not answer within
60 seconds (`SOURCE_TIMEOUT`, `workflows/src/status.rs`) is reported as failed like any other, and
the others still contribute.

A refresh is cached unless it came back with nothing **and** a source failed. The rule is
`classify` in `workflows/src/freshness.rs`, which the TUI applies to its own refreshes too:

- items, no failures → written
- items, some failures → written (partial)
- nothing, no failures → written (the queue genuinely drained, and the cache has to say so)
- nothing, some failures → refused, previous row untouched, logged as `payload=kept` with
  `outcome=no_source_answered`, or `outcome=partial` when some sources answered with nothing

The conjunction matters in both directions. See
[the invariant](../docs/invariants/a-refresh-that-reached-no-source-never-replaces-the-cache.md)
for what enforces it and what the enforcement misses.

## Running it

```bash
just daemon                    # a pass now, then every 15 minutes, until stopped
just daemon --interval 20s     # the same, every 20 seconds
just daemon --once             # one pass, then exit
```

Expect fingerprint prompts at startup if 1Password has not been touched recently: every `op://`
reference resolves once, before the first pass, and later passes reuse them. Each start asks again,
including a restart, so a daemon that restarts while nobody is there waits on prompts nobody
answers.

The daemon starts each `op` the ordinary way first, so on macOS 26 one macOS dialog naming
`hub-daemon` covers every `op` a start makes. A credential 1Password refuses with "No accounts
configured", as it did every time it was measured on macOS 27 for an `op` that answers to the
ad-hoc-signed `hub-daemon`, is read again through an `op` that answers for itself. On macOS 26 that costs one
dialog naming `op` per `op` process. Each failed attempt's `credentials` line says which way its
`op` was started (`spawn=inherited` or `spawn=disclaimed`), and once credentials arrive a
`credentials_obtained` line says which ways answered:

```
hub-daemon credentials_obtained at=2026-11-03T13:59:01Z pid=4242 profile=default attempt=1 spawns=inherited
```

[`disclaimed_spawn`](../disclaimed_spawn/README.md) explains how and why.

Before resolving credentials the daemon prints one line, so a start with nothing after it is a
daemon in its first attempt. Each `op read` in it ends within 90 seconds, or up to 65 seconds later
while a Touch ID prompt is on screen, and a refused credential is read twice:

```
hub-daemon start at=2026-10-03T23:15:55Z pid=4242 profile=default
```

A failure before the first pass prints one line to stderr and exits 1. The line omits `profile`
when `HUB_PROFILE` itself was the failure:

```
hub-daemon start_failed at=2026-10-10T23:14:30Z pid=1048 profile=default error="hub-daemon is already running for profile default (pid 829, ...)"
```

Each attempt to resolve credentials that fails prints one line to stdout and is recorded in the
health record, with `cause` one of:

- `touch_id_prompt_unanswered`: 1Password's Touch ID prompt went unanswered, and `op` gave up after
  60 seconds. A Touch ID prompt on screen at the 90-second deadline gets up to 65 seconds more, so
  it isn't cut short
- `macos_prompt_waiting_for_you`: `op` had not answered after 90 seconds and a macOS alert is on
  screen, such as one asking to "access data from other apps"
- `app_running_not_answering`: `op` had not answered after 90 seconds, no alert is on screen, and
  the 1Password app is running
- `no_accounts`: `op` sees no 1Password account. The daemon logs it only with `spawn=disclaimed`,
  after the ordinary `op` was refused the same way and the one that answers for itself was too, so
  "Integrate with 1Password CLI" is most likely off in 1Password's Developer settings
- `app_not_running`, `unreachable` or `other`

When the daemon opened the app after an attempt, the line also says `opened_app=yes`, or
`opened_app=failed` with `open_error`, and the health record keeps the same in `opened_app` and
`open_error`. When it posted a notification, the line says `notified=yes`, or `notified=failed` with
`notify_error`, kept in `notified` and `notify_error`. Removing it once credentials arrive leaves a
`hub-daemon notification_removed` line, or `notification_remove_failed` with the error.

`retry_in` is absent with `--once`, which makes one attempt and exits 1:

```
hub-daemon credentials at=2026-10-12T08:59:03Z pid=4242 profile=default attempt=3 cause=app_not_running spawn=inherited duration_ms=812 retry_in=4s error="failed to resolve credential from 1Password: ... couldn't connect to the 1Password desktop app."
```

Each pass prints one line to stdout:

```
hub-daemon pass at=2026-10-03T23:15:55Z pid=4242 profile=dev outcome=partial payload=written duration_ms=6412 items=1066 answered=9 failed_sources=1 failed="private workflows: connection refused"
```

`outcome` says how far the pass reached: `ok` (every source answered), `partial` (some failed, at
least one answered), `no_source_answered` (every source failed) or `pass_failed` (the pass itself
failed, with `error`). `payload` says whether the cache was replaced: `written`, or `kept` when
nothing that answered had any signals and something failed. `pid` changes when the daemon
restarts. `notes="…"` follows `failed` when a source recovered from a fault without failing, such
as a Jira read leaving out an issue that was done, and the pass line is the only place those faults
show. `unknown_authors=zzqqnotauser93847,dependabott[bot]` follows when `[prs] teammates` or an
`include_authors` names an author GitHub has no account for, and the TUI's status bar names the
first of them and counts the rest.

Each round of the notifier prints one line saying what it did with the card. A round works from the
newest pass that reached its sources, so a pass that arrives while a round is still posting is
skipped:

```
hub-daemon notifications at=2026-10-28T23:15:55Z pid=4242 profile=default turns=2 coverage=complete counted="ooloth/hub#344 ooloth/hub#345" card=posted
```

`turns` is how many pull requests this refresh found to be my turn, and `counted` names every pull
request the card counted, including ones kept from earlier refreshes because a source failed
(`coverage=incomplete`). `card` is `posted`, `removed`, `left` (nothing counted, but a source
failed, so the card was not touched), `post_failed` or `remove_failed`; a failure is named in
`failed` with the reason, and the next refresh tries again. `leftovers_removed` names the
per-pull-request cards from an earlier build removed this round. Before that line, a
`hub-daemon notifications_found` line names those leftovers, read with
`terminal-notifier -list ALL`, or the `error` that stopped it reading them. It is printed before
each round until a listing succeeds, and not again after.

When the database refuses the write, the line ends with `recorded=as_failed record_error="..."`:
the pass was recorded as `pass_failed` instead, health only. When it refuses that too, the line
ends with `recorded=no`, both errors, and the health record keeps its previous pass.

## Running it under launchd

Opt-in per device. `just install` installs `hub-daemon` beside `hub-tui`, and these run it for the
`default` profile, the one the installed TUI reads:

```bash
just daemon-start      # install the LaunchAgent and start the daemon; it starts again at every login
just daemon-logs       # follow ~/.hub/default/daemon.log
just daemon-restart    # restart it, such as after editing hub.toml; fails when it is not running
just daemon-stop       # stop it until the next login; the LaunchAgent stays installed
just daemon-uninstall  # stop it and remove the LaunchAgent, so it no longer starts at login
```

`just install` ends by restarting a running daemon, so it runs the binary just installed. A stopped
daemon stays stopped and loads the new binary at the next login, and a device that never ran
`just daemon-start` is left alone.

`just daemon-start` writes `~/Library/LaunchAgents/com.ooloth.hub.daemon.plist`
(`scripts daemon start`, in `scripts/src/daemon_agent/`). The plist holds absolute paths, because
launchd expands neither `~` nor variables:

- the binary: the first `hub-daemon` on the caller's `PATH`
- the working directory: the main checkout, even from a worktree, since `hub.toml` is read from it
- `PATH`: the directories where the caller's shell finds `git`, `op` and `gcloud`, then
  `/usr/bin:/bin:/usr/sbin:/sbin`. See
  [the invariant](../docs/invariants/every-program-the-daemon-runs-is-on-its-launchd-path.md)
- stdout and stderr: both to the log, appended and never rotated, at about 280 bytes per pass

It sets no `HUB_PROFILE`, so the daemon uses `default` whatever the calling shell exports.
`KeepAlive` restarts a daemon that exits, at most once a minute (`ThrottleInterval` 60), so a
daemon that cannot start leaves one `start_failed` line in the log per minute.

Rerunning `just daemon-start` with nothing changed does nothing. It writes the plist only when its
bytes would change, and reloads a running daemon only then, because macOS posts a Background Items
notification whenever the plist is rewritten, even with identical content.

**macOS can disallow the daemon** from System Settings > General > Login Items & Extensions,
where it is listed as `hub-daemon`. `just daemon-start` checks that launchd loaded the job after
starting it, and fails naming Login Items when it did not. Whether a disallowed job reaches that
check, or fails earlier in `launchctl bootstrap`, has not been observed. A daemon disallowed later
stops passing, and the TUI's status bar warns once its last pass is overdue.

## Observing it work

**It wrote the cache.** Run this before and after; `refreshed_at` should jump to the second the
daemon ran, and there is only ever one row.

```bash
sqlite3 ~/.hub/dev/hub.db "SELECT schema_version, refreshed_at, length(payload) FROM status_cache WHERE id=1;"
sqlite3 ~/.hub/dev/hub.db "SELECT count(*) FROM status_cache;"   # always 1
```

**What it recorded about the pass.** The health record is one row, rewritten every pass, and
`started_at` moves on even when the payload is kept. `interval_ms` is the interval the daemon runs
on, or NULL after `--once`, so the TUI can tell when a pass is overdue.

```bash
sqlite3 -line ~/.hub/dev/hub.db "SELECT * FROM daemon_health;"
```

**What it fetched.** Useful for confirming the private sources resolved, since those need the
`op://` credentials:

```bash
sqlite3 ~/.hub/dev/hub.db "SELECT payload FROM status_cache WHERE id=1;" | python3 -c "
import json,sys,collections
r = json.load(sys.stdin)
for k,v in collections.Counter(list(i)[0] for i in r['items']).most_common(): print(f'{v:6d}  {k}')
print('errors:', r['errors'])
"
```

**The TUI renders what the daemon wrote.** Within 30 minutes of the daemon's pass, note
`refreshed_at`, open the TUI, quit, and check again. Unchanged means the TUI fetched nothing of its
own. On an older cache the TUI fetches for itself and rewrites the row (see "Gotchas that cost time").

```bash
sqlite3 ~/.hub/dev/hub.db "SELECT refreshed_at FROM status_cache WHERE id=1;"
just tui        # look, then q
sqlite3 ~/.hub/dev/hub.db "SELECT refreshed_at FROM status_cache WHERE id=1;"
```

**A failed refresh leaves the cache alone.** Point egress at a dead port, exempting 1Password so
credentials still resolve:

```bash
just sources-unreachable daemon --once; echo "exit $?"
```

Expect `outcome=no_source_answered payload=kept` naming every failed source, exit 1,
`refreshed_at` untouched, and the health record's `started_at` moved to this pass. Without
`--once` the same line repeats each pass and the daemon keeps running.

**Exit codes with `--once`**: 0 wrote, 1 did not. A second daemon for the same profile also exits 1,
naming the running one.

```bash
just daemon --once >/dev/null 2>&1; echo $?
```

## Gotchas that cost time

- **Everything above runs against the `dev` profile**, because `just` exports `HUB_PROFILE=dev`
  and `cargo run` inherits it from the recipe. The installed hub's database at
  `~/.hub/default/hub.db` is untouched. To look at that one instead, set the variable for the
  invocation: `HUB_PROFILE=default just daemon`.
- **The TUI refetches if the cache is older than 30 minutes** (`REFRESH_INTERVAL_SECS`,
  `../ui/tui/src/main.rs`), so it is a second cache writer until decision 022 is built. Check the
  daemon's work within that window, or the TUI will overwrite the row and it will look like the
  daemon did nothing.
- **Pointing egress at a dead port without exempting 1Password exercises the wrong path.** The
  proxy also blocks `op read`, which reaches `my.1password.com` even with the 1Password desktop
  integration enabled, so credentials never arrive and no pass runs: the log shows a failed
  `credentials` line instead of a pass line. Exit 1 and an intact row either way, for two different
  reasons, so read the log, not the exit code. `just sources-unreachable` exempts 1Password.
- **`op whoami` is not a test of whether credentials work.** With the desktop integration it
  reports "account is not signed in" while `op read` succeeds, because the integration authorises
  individual reads rather than creating a CLI session. Run the binary instead.
