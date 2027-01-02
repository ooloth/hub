# hub

## Private constraints

If hub-private's `CLAUDE.md` exists (`../hub-private/CLAUDE.md` from the main checkout, `../../../../hub-private/CLAUDE.md` from a worktree under `.claude/worktrees/`), read it before writing or editing any files — it lists terms that must never appear in committed hub files.

Every change must build on macOS and Linux, and on devices with and without each hub-private
module, not only on the device it was written on. hub runs on macOS and is also developed in Linux
Amp orbs ([decision 031](docs/decisions/031-hub-builds-and-tests-on-macos-and-linux.md)). CI checks
both platforms, and `just lint` checks every configuration the checkout can build. See
[the invariant](docs/invariants/hub-builds-with-and-without-each-private-module.md).

## What This Is

Hub is a personal command center that aggregates signals from multiple sources — GitHub PRs, CI status, Dependabot alerts, Loki and GCP log errors (one row per kind), Linear issues, Jira issues, and more via the `private` feature — into a single urgency-ranked terminal view, and delegates action on those signals to agents via filesystem-based investigation sessions.

An open issue whose parent hub doesn't read, with open sub-issues hub does read, shows as one goal row with its open issues nested under it, and `domain::goals::find` decides which can start from what each tracker's client puts in `domain::goals::Relations`, and `i` on a goal's row in Signals starts a session that runs `prioritize` on the epic to recommend its next step.

The Goals screen shows each epic `hub.toml` lists under `[goals]`, with how many of its tickets have landed and how many are open. Nothing there opens or starts a goal. `NumberedScreen` lists the TUI's screens and their keys.

Its three binaries serve three distinct audiences:

- **`hub-tui`** (Ratatui dashboard) — the **human-facing surface**. Read signals and launch investigation sessions.
- **`hub`** (CLI) — the **agent's toolkit** (stub). The task subcommand (`hub task *`) was removed with the task model (ADR 019). Future agent-facing subcommands will be added here as the filesystem session model is built out.
- **`hub-daemon`** — the **unattended surface** (ADR 020). Refreshes the signal cache with nobody present. It refreshes every 15 minutes (`--interval`), one daemon per profile, and `--once` runs a single pass. Each pass is recorded in a health record in the profile's database, and after each refresh that finds pull requests that are my turn, one macOS notification through `terminal-notifier` counts them by reason. `just daemon-start` runs the installed binary under launchd at every login. The TUI's status bar warns when the daemon's refreshes stop.

The core value is cross-domain triage plus agent delegation: signals from different systems are ranked together in one list, and pressing `i` on a signal launches a Claude Code session with injected context, for every kind of signal but Linear and Jira issues and some private ones. That session opens in its own tmux window or Rex tab, whichever encloses the TUI, named after the signal by `domain::InvestigationWindow`, so several investigations run side by side: in tmux it joins the TUI's window list, and in Rex it opens in the background beside the TUI, in the session that holds its pane, labelled with its project and signal ([decision 035](docs/decisions/035-hubs-rex-tabs-open-beside-the-tui-and-name-their-project.md)). In repositories that opt in, a TUI on the `default` profile, as the installed hub runs it, also starts a `review-code` session on its own for requests for your review ([decision 036](docs/decisions/036-hub-starts-an-agent-session-without-a-keypress-in-repos-that-opt-in.md)). `domain::decide` (`domain/src/auto_review.rs`) decides which requests start one and in what order. The session opens in the background without changing what you see. Each such request's row shows what hub does about it (`domain::Disposition`), the detail pane's `review` field says why, the status bar says when automatic reviews are paused or off, and `s` brings a PR's session into view.

See [README.md](README.md) for the full feature list and value proposition.

## Epics

Any parent issue is an epic, and one with at least one closed sub-issue has started. The `next`
skill finds them and ranks their sub-issues against everything else in the tracker:

```bash
gh issue list -R ooloth/hub --state open --limit 300 --json number,title,subIssues
```

Before starting any sub-issue of an epic, read the epic's plan of record:

```bash
gh issue view <sub-issue> --json parent   # finds the epic
gh issue view <epic> --comments
```

The plan lives in a **comment**. `gh issue view <epic>` on its own prints the body and stops, and
the body can predate the plan, so reading it alone can give you a superseded design. The comment
carries the settled architecture, the measured spike findings, and the order the work is planned in.

Hard dependencies between issues are recorded as GitHub `blockedBy` relationships, which
`gh issue view N --json blockedBy` prints. Beyond those, which sub-issue comes next is a judgement
made from the plan and the current state of the code. An issue body does not name its parent: read
it with `gh issue view N --json parent`, as above.

## What to work on next

Work is ranked by its cost of delay. In hub that cost is high when:

- hub shows a wrong signal or misses one, because ranking signals correctly is the product, and the
  notifications carry the same failure to the user
- a credential, or anything else the user did not mean to share, can leave the machine
- the cache, an investigation session or a worktree can be lost
- my attention goes on finding, starting or nudging work that could move without me. An open
  milestone groups the epics that end this, and its description gives their intended order, which is
  a starting point for ranking and not a fixed plan

## Project Structure

```
clients/     # external API wrappers — one file (or subdirectory) per external service
config/      # reads hub.toml and resolves credentials into typed domain structs
daemon/      # hub-daemon binary — refreshes the cache with nobody present
disclaimed_spawn/ # starts a program macOS holds responsible for itself; hub's only unsafe code
domain/      # types + pure logic; no I/O; no imports from other hub crates
store/       # local SQLite reads/writes
workflows/   # orchestrated operations; the "what hub does"
ui/
  cli/       # hub binary: a stub with no subcommands (decision 010)
  tui/       # hub-tui binary
prompts/     # investigation prompts loaded by the TUI
scripts/     # the `scripts` crate: dev/ops tooling, ships in no binary (Decision 025)
docs/        # architecture, decisions, playbooks
```

`daemon/` sits beside `ui/` rather than inside it because `ui/` means user
interface and the daemon has no user. Both are entry points: they bootstrap
config, wire deps, and call workflows. Decision 020 settles that the daemon
is its own binary; the directory is the only part this repo chose.

Import direction (each crate imports only the crates on its right, and never
the other way):

```
ui/tui     → workflows/, clients/, store/, config/, domain/
daemon/    → workflows/, store/, config/, domain/
workflows/ → clients/, store/, domain/
clients/   → domain/
store/     → domain/
config/    → domain/, disclaimed_spawn/
scripts/   → domain/
```

`ui/tui` calls `clients/` itself to merge pull requests and set issue labels,
and `store/` to open, read and write the database. `ui/cli` is a stub that
depends only on `clap`. Config values are passed as function arguments into
workflows and clients, so those crates do not depend on `config/` directly.

## Stack

| Concern        | Choice                                |
| -------------- | ------------------------------------- |
| Language       | Rust                                  |
| Async runtime  | tokio                                 |
| CLI            | clap (derive)                         |
| TUI            | ratatui                               |
| HTTP clients   | reqwest                               |
| SQLite         | rusqlite (bundled)                    |
| Serialization  | serde                                 |
| Secrets        | 1Password CLI (`secrecy` + `op read`) |
| Error handling | anyhow                                |

### Rust Conventions

See `~/.agents/standards/rust.md` and `~/.agents/standards/type-design.md`.

Hard rules for agents:

- **Error handling**: `anyhow` only. No `thiserror`. `?` everywhere. `.context("msg")` for human-readable chains.
- **Owned types**: structs hold `String`/`Vec<T>`. Functions that only read take `&str`/`&[T]`. Return owned values, not references.
- **No lifetime annotations**: if you're writing `'a`, stop and restructure. Return owned types instead.
- **Clone freely**: don't fight the borrow checker. Clone across `.await` points. Optimize only if profiling shows it matters.
- **Async**: `#[tokio::main]`, `features = ["full"]`. Use `tokio::join!` for parallel work, or a bounded stream such as `buffered` when the number of requests grows with the data. Use `tokio::time`, not `std::thread::sleep`, inside async. Use `tokio::fs` for file I/O that could block; reading a small local file (config, a HEAD ref) with `std::fs` is fine, as `~/.agents/standards/rust.md` says.
- **Secrets**: wrapped in `Secret<String>` (secrecy crate) throughout `Config`, `LokiEnv`, `JiraConfig`, and `StatusParams`. Sourced from `hub.toml`'s `[credentials]` table; `op://` references are resolved at startup via `op read`. `.expose_secret()` is called only at client call sites and in `known_secrets`, which collects the values failure reasons are redacted of.
- **CLI**: `clap` with derive macros. Annotate structs; don't use the builder API.
- **Newtypes over primitives**: IDs, status values, and domain-meaningful strings are
  wrapped in newtypes defined in `domain/`, not passed as bare `u64` or `String`.
  `RepoSlug` (already in `domain/`) is the model: one construction path, validation
  baked in, impossible to substitute for an unrelated string. New domain concepts
  follow the same pattern — the type is proof of validity, not a comment.
  An ID that no code outside one client reads, such as a GraphQL node ID, is still a newtype, but
  it is defined in that client and kept private to it. An opaque ID with no format hub may rely on
  is checked only by parsing it from the wire.

## Development

```bash
just check   # fmt + lint (autofixes where possible)
just test    # run all tests
just build   # build all crates
just cli     # run the CLI
just tui     # run the TUI
just daemon  # refresh every 15 minutes with nobody present (--once for one pass)
just daemon-start  # run the installed daemon under launchd at every login (also -stop, -restart, -uninstall, -logs)
```

Every `just` recipe that runs hub from source uses the `dev` profile (`~/.hub/dev/hub.db`).
`HUB_PROFILE=default just …` reaches the installed hub's state. With `default`, `just tui` also starts automatic review sessions in repositories that set `auto_review`. Whether a TUI starts them is decided from the profile and `HUB_AUTO_REVIEW` by `domain::AutoReviewSwitch::parse`. The `daemon-*` recipes manage the
installed daemon, which always uses `default`.

A Claude Code hook guards `gh` posts against hub-private's banned terms. It runs the built
`scripts` binary, so it needs `just build` once per checkout (see `scripts/README.md`).

**Finished work lands on `main` by a merge, unless the user asks for a pull request.** This
repo squash-merges pull requests and takes the commit message from the PR body, so a branch's own
commits and the `Fixes #N` lines in them are lost, and the issues they fixed stay open (seen on
#384, 2026-10-28). An independent review of the change still runs before the push, and the user
sees its findings first.

**A Dependabot PR that changes `Cargo.toml` or `Cargo.lock` is merged only after `just lint` and
`just test` pass at its head commit, in a checkout where `just setup-private` has linked every
hub-private module.** CI builds only the configuration without hub-private, so a dependency update
that breaks a hub-private build still passes CI. `just check` is not enough here: it rewrites files
and runs no tests.

## Verifying TUI changes

**Every change that alters what the TUI shows or how it behaves is driven live
in tmux before it is reported as working.** That includes rendering and layout
changes, not only interaction ones. The point of the live run is to find
behaviour the tests did not predict, so it happens even when every test and
every snapshot is green — especially then.

A live run resolves credentials through `op read`, which raises 1Password
prompts the user answers with a fingerprint. That is normal and expected, and
it is never a reason to skip a run, defer one, or ask permission first.

**Snapshots — necessary, never sufficient**

Full-screen `insta` snapshots cover all major screen states (see
`ui/tui/README.md` for the full list and conventions). If a rendering
change causes a visual regression, a snapshot diff will show exactly what
changed. Run `just test` and review any failures.

If the diff is intentional, accept it:

```bash
just test-update
```

When adding a new screen state or item type, add a snapshot for it —
don't rely on the existing snapshots to catch regressions in new code
paths.

What a snapshot cannot show is anything outside the buffer this code
produces: the real terminal's width and wrapping, real signal text, the
startup path, timing, and how the screen behaves once keys arrive. Those need
the live run.

**Driving it live**

Run the TUI in tmux, drive the interaction, and read the screen back. Look
past the thing you changed: check the rows either side of it, resize the
window, move the selection, open and close a detail pane. Report what you
observed, not that it rendered.

**Choosing the signal you test against.** Signals come from live APIs, so a live
run covers whichever signals exist at the time. When the change concerns a kind
of signal that has none right now, the report says that path went unobserved
live.

**Driving an automatic start.** `just tui` runs the `dev` profile, which starts
no automatic reviews. To see one, copy `hub.toml` into a `mktemp -d` folder, set
`auto_review = true` on the `github-prs` workflow of a repository with a pull
request that asks for your review by name, then run `just build` and, with the
loop's `qa` session running, from the repo,
`just qa-tmux new-window -t qa -c <folder> 'HUB_PROFILE=dev HUB_AUTO_REVIEW=1 <repo>/target/debug/hub-tui'`.
The session it starts is real: it opens beside the TUI and runs
`review-code` on that pull request, though its posts and pushes wait for
approval. Afterwards, close its window and delete its row from the dev database,
`sqlite3 ~/.hub/dev/hub.db "DELETE FROM agent_sessions WHERE signal =
'pr:<owner>/<repo>#<n>'"`, so a later run can start it again, then delete the
folder.

**Driving the Goals screen.** Goals shows nothing until `hub.toml` has a `[goals]` list, and every
running hub reads that list again at each refresh, so test goals never go in the real file. Copy
`hub.toml` into a `mktemp -d` folder and give the copy a `[goals]` list with an open epic, a closed
one, a number that doesn't exist and a misspelled entry. Then run `just build` and, with the loop's
`qa` session running, from the repo,
`just qa-tmux new-window -t qa -c <folder> 'HUB_PROFILE=dev <repo>/target/debug/hub-tui'`, and
press `2`. Delete the folder afterwards.

**Seeing how hub behaves when sources fail.** `just sources-unreachable <recipe>`
runs any recipe with every source refused, as a network failure would refuse it,
while 1Password still answers: `just sources-unreachable daemon --once`, or
`just sources-unreachable tui`. It points the proxy variables at a closed local
port and exempts 1Password's domains, so it does not cut 1Password, DNS, or
anything that ignores proxy variables, such as `git` over SSH. The GitHub sources
and the private workflows have been seen to fail through it; Jira, Linear, Loki and GCP
have not been tried. A TUI refresh through it leaves the cache and the signals on screen as
they were, and the status bar names the sources that failed. Goals keeps its last counts but still
follows a changed list.

**Which terminal to drive it in.** hub opens its windows in whichever terminal
encloses the TUI, so the terminal the loop runs the TUI in decides which path
is exercised, whatever terminal the agent itself is in. A change to code that
decides where a Rex tab goes, what it is labelled or what a launch does when it
fails is driven live in both tmux and Rex. What the change does decides it, not
which file it is in. Every other change is driven in tmux, which exists wherever an agent runs and
takes an exact size.

**The loop.**

```bash
just build                                        # send-keys races a cargo build
just qa-tmux new-session -d -s qa -n tui -x 200 -y 50 -c "$PWD"
just qa-tmux send-keys -t qa:tui "just tui" Enter
sleep 12                                          # wait for the first render
just qa-tmux capture-pane -t qa:tui -p
find ~/.hub/repos -mindepth 2 -maxdepth 2 -name 'investigation-*'   # before i, to tell the run's worktree apart
find /tmp/ -maxdepth 1 -name 'hub-supporting-data-*.json'           # before i, to tell the run's data file apart (/tmp/ keeps its slash: on macOS /tmp is a symlink)
just qa-tmux send-keys -t qa:tui "i"
sleep 12
just qa-tmux list-panes -s -t qa -F '#{window_name} :: #{pane_start_command}'
just qa-tmux capture-pane -t qa:tui -p | tail -1          # the status bar: nothing new after a launch that worked, the error after one that failed
```

Then clean up every time: `just qa-tmux kill-server`, then run the two `find` commands again. Killing
the loop's server ends the investigation before its own cleanup runs, so a launch whose window opened
in a new `investigation-*` worktree always leaves that worktree behind. Remove a worktree or data file
only when exactly one appeared since the listings before `i`. Remove a worktree with `target/debug/hub-tui
remove-worktree-if-unused ~/.hub/repos/<repo> <path>`, which removes it only when nothing in it
would be lost, and report a worktree it keeps. When
none or more than one appeared, remove nothing and report what the listings showed: the others
belong to investigations still running, which another hub or another agent may have started during
the run.

**The loop in Rex.** The TUI gets its own tab in a session of its own, created
with a fixed size so the status bar is not cut off. hub opens each tab in the
TUI's session ([decision 035](docs/decisions/035-hubs-rex-tabs-open-beside-the-tui-and-name-their-project.md)),
so the run's tabs open in that session and nowhere else:

```bash
just build
S=$(rex new hub-qa --json | jq -er .session_id)
B=$(rex api call -s "$S" session.new_window \
  "{\"window_label\":\"tui\",\"layout\":{\"block\":{\"flavor\":\"com.superlogical.terminal.shell\",\"options\":{\"cwd\":\"$PWD\",\"size\":{\"columns\":200,\"rows\":50}}}}}" \
  | jq -er '.block_ids[0]')
rex send -s "$S" -b "$B" 'just tui' && rex send-key -s "$S" -b "$B" enter
sleep 12                                          # wait for the first render
rex capture -s "$S" -b "$B" --trim
find ~/.hub/repos -mindepth 2 -maxdepth 2 -name 'investigation-*'   # before i, to tell the run's worktree apart
find /tmp/ -maxdepth 1 -name 'hub-supporting-data-*.json'           # before i, to tell the run's data file apart (/tmp/ keeps its slash: on macOS /tmp is a symlink)
rex send -s "$S" -b "$B" i
sleep 12
rex capture -s "$S" -b "$B" --trim | tail -1  # the status bar: Opened or Already open after a launch that worked, the error after one that failed
rex window ls -s "$S" --json | jq -r '.windows[] | "\(.window_id) \(.label)"'
```

The status bar names the tab: `Opened hub#205: investigate` when the run opened
it, or `Already open: hub#205: investigate` when it was there before. The tab is
labelled as decision 035 says: `<short name>#<number>: <activity>`, with
` (<author>)` after the number when someone other than `github_username` opened
the PR or issue, such as `hub#205: investigate` or
`portal#305 (alice): review-code`, or `hub security npm/cross-spawn: discuss` for a security row. The listing shows the tab `rex new` created, the TUI's tab `tui`, and the run's tab beside them, in `$S`.

Clean up in this order, every time:

1. `rex session kill "$S"`. It closes the TUI and every tab the run opened,
   because they are all in `$S`.
2. Run the two `find` commands again. Remove a worktree or data file only when
   exactly one appeared since the listings before `i`. Remove a worktree with
   `target/debug/hub-tui remove-worktree-if-unused ~/.hub/repos/<repo> <path>`,
   which removes it only when nothing in it would be lost, and report a worktree
   it keeps. When none or more than one
   appeared, remove nothing and report what the listings showed. Killing the
   session ends its investigation before its own cleanup runs, so that worktree
   is left behind. A PR tab works in the shared `pr-<N>` worktree, which stays.

**Gotchas that cost time**

- **The TUI's window is `qa:tui`, not a number.** The first window's index is the user's
  `base-index`, 1 on this Mac and 0 in a fresh orb, so the loop names the window instead.
- **`capture-pane` shows the shell until the TUI enters the alternate screen.**
  An empty-looking capture usually means it has not rendered yet, not that it
  crashed. Poll `just qa-tmux display-message -p -t qa:tui '#{alternate_on}'` for `1`.
- **`op whoami` is not the credentials check.** It reports the CLI session,
  which says `account is not signed in` on a working machine, because the
  1Password desktop app's CLI integration authorises each `op read` on its own
  instead of creating a session. A signed-out `op whoami` is never a reason to
  skip running hub. See the findings behind
  [decision 027](docs/decisions/027-daemon-resolves-credentials-once-per-start-and-holds-them-in-memory.md).
- **`op read` raises 1Password prompts, and that is normal.** `Config::load`
  resolves every `op://` reference in `hub.toml` before the first fetch, so one
  run raises several prompts, each answered with a fingerprint. Expect them.
  They are never a reason to skip a live run or to ask before starting one.
- **`couldn't connect to the 1Password desktop app` means the app is not
  running.** `op read` fails within a second with that message, before any
  fetch starts. Start the app and run again. The first run after starting it
  can fail the same way while the app finishes launching (observed 2026-10-02).
- **A wait with nothing in the terminal is a different state.** `op read` is
  waiting on an approval prompt nobody has answered. After about a minute it
  fails with `authorization timeout`, and hub exits (observed twice,
  2026-11-04). Look for a Touch ID prompt, or a
  macOS "would like to access data from other apps" dialog, waiting on screen.
  Diagnose on this symptom, not on anything `op whoami` says.
- **You cannot `echo` inside a launched investigation window** — it is running
  Claude Code. Read the prompts off the process instead:
  `ps -p $(just qa-tmux display-message -p -t <window id> '#{pane_pid}') -wwE -o command=`, with the
  investigation's `@` id from `just qa-tmux list-windows -t qa -F '#{window_id} #{window_name}'`.
- **`#{pane_start_command}` is the exact command tmux was handed**, which is what
  to assert against when the change affects how an investigation is launched. tmux prints it
  quoted and escaped, starting `"\"\$HUB_LAUNCHER\" --permission-mode auto --strict-mcp-config`.
  The launcher it names is in the pane process's environment, which the `ps … -wwE` command above
  reads; `tmux show-environment` does not show it.
- **A configured launcher can make a launch wait.** On a device whose `hub.toml` sets
  `[investigation] launcher`, the launcher runs before `claude` starts, and `cc.bash` can stop at
  a browser login there. The launch worked: leave the login for the user and report it. Until
  `claude` starts, no process for this window matches the `pgrep` commands in Rex pitfalls, and
  `pgrep -n` answers with an older investigation's `claude`.
- **An investigation can open at Claude Code's "trust this folder" prompt
  instead of a session.** Each investigation runs in a new worktree, and Claude
  Code checks the trust recorded for the worktree's repository, here the bare
  repo under `~/.hub/repos/<repo name>`, not for the parent folder. Answering
  "Yes" once records it under the bare repo's path in `~/.claude.json`, and
  every later worktree of that repo skips the prompt. Running
  `claude` in the bare repo itself never prompts, so it records nothing
  (observed 2026-10-26). The prompt means the launch worked; it is not a
  failure of the change. Trusting a repo also loads its `.claude/settings.json`
  hooks in its investigations, so it is the user's call: leave the prompt
  unanswered and report it rather than answering it yourself.
- **The loop runs its own tmux server, `just qa-tmux`, named after a hash of the checkout's path, because the shared one can be broken and other sessions run the loop too.** A server with a fixed name is one any session's `kill-server` ends, along with every window another session opened on it, and a recipe keeps the name the same in every command, where a shell variable would be gone by the next one. A tmux
  server keeps the directory it started in. Once that directory is deleted, such as a removed
  worktree, every new window on that server starts in an unreadable directory even with `-c`, and a
  launched window exits at once with `getcwd: cannot access parent directories` (tmux 3.8, observed
  2026-11-30). `lsof -a -p $(tmux display-message -p '#{pid}') -d cwd` shows the server's
  directory. A server started with `-L` from the repo does not inherit it, and hub's own `tmux`
  calls follow `$TMUX` to the TUI's server.

**Rex pitfalls**

- **The tab `rex new` creates is 80×24 and owned by the Rex app,** so a later
  `resize` on it does nothing. That is why the loop opens a second tab with
  `size` set at creation.
- **The Rex app can still take a sized tab over.** Once it does, the tab takes
  the app window's size (150×43 was observed, 2026-10-26). If the status bar
  reads cut off, check `rex block call -s "$S" -b "$B" size '{}'`.
- **Text sent while the TUI is not running goes to the shell.** A key such as
  `i` then shows as whatever zsh suggests from history, which looks like a
  command nobody typed. Read the capture for the TUI before sending keys.
  Clear the line with `rex send-key -s "$S" -b "$B" ctrl+c`; Rex refuses `ctrl-c`.
- **There is no `#{pane_start_command}`.** Read an investigation's launch
  command off its process. `pgrep -n` takes the newest, so an investigation
  left open from earlier answers if this one did not start, or has not started yet
  because a configured launcher is still running. These notes assume the launcher
  is `claude` or `exec`s it, as `cc.bash` does; a launcher that runs `claude` as a
  child is its parent instead. When a cleanup step follows the launcher, `/bin/sh`
  stays as `claude`'s parent and holds hub's command:

  ```bash
  ps -p $(ps -o ppid= -p $(pgrep -n -f "claude .*--strict-mcp-config")) -ww -o command=
  ```

  When the launcher is the whole command, as in every PR investigation, `/bin/sh`
  hands itself to it, so `claude`'s parent is Rex's own process. Read `claude`
  itself, whose environment carries the prompts:

  ```bash
  ps -p $(pgrep -n -f "claude .*--strict-mcp-config") -wwE -o command=
  ```

**tmux send-keys pitfalls**

- Use named keys for special keys: `"Enter"`, `"Escape"`, `"Backspace"`,
  `"Up"`, `"Down"`, `"Tab"`. An empty string `""` sends **nothing** — it is
  not a shorthand for Enter.
- When testing the filter query flow: commit the query with `"Enter"` before
  pressing `"/"` again. If the query is not committed the TUI stays in query
  mode and the second `"/"` is treated as `AppendQuery('/')`, not `StartQuery`.

If E2E validation cannot be run, explicitly state why and what weaker
validation was run instead. Before concluding it cannot be run, verify
by inspection: read the config, check the relevant directories, confirm
what is actually available. Never assume a prerequisite is missing.

## Docs by Area

### Conventions and architecture

The organizing rule: **`architecture/` describes what is built; `vision.md`
and the `decisions/` ADRs describe where we are going.** One concept, one home.

**An accepted ADR is not a built system.** An ADR whose subject has not been
built carries `_Status: accepted; not yet implemented._` under its title, naming
the file or symbol that proves it. So:

```bash
rg "not yet implemented" docs/decisions/
```

is the list of designs that are settled and pending. Read it before writing code
against anything an ADR describes, and delete an ADR's line in the change that
builds it.

**An open milestone says where hub is going, and a decision record says what held when it was
written.** When an epic in an open milestone asks for something a record rules out, I've already
chosen to go that way. Don't refuse, and don't build around the record. Say which record it is and
what harm it was preventing, design for that harm, and amend the record in the same change.

| Doc                                      | Covers                                                                                                            |
| ---------------------------------------- | ----------------------------------------------------------------------------------------------------------------- |
| `docs/vision.md`                         | **Read this first** — the why; the trust-building flywheel; what we are and are not building                      |
| `docs/architecture/worktrees.md`         | PR investigation worktrees — read before touching `workflows/src/fetch.rs` or `workflows/src/fetch/`              |
| `docs/architecture/secrets.md`           | 1Password → op read → Secret<String> model                                                                        |
| `docs/architecture/private-workflows.md` | Two-repo model for private workflows                                                                              |
| `docs/questions/`                        | Open design questions, one per file                                                                               |
| `docs/constraints.md`                    | Measured facts about GitHub and other dependencies that limit which designs work                                  |
| `docs/decisions/`                        | ADRs (rationale). Unbuilt ones say so under the title — see the note above          |
| `docs/invariants/`                       | What must always hold, and the check that holds it up. No exceptions, unlike a standard |
| `docs/standards/`                        | How hub's parts are built: graded rules a change can break only for a stated reason, unlike an invariant |
| `clients/README.md`                      | reqwest pattern for HTTP clients                                                                                  |
| `store/README.md`                        | rusqlite pattern, db path, Connection threading notes                                                             |
| `ui/cli/README.md`                       | clap derive API for CLI commands                                                                                  |
| `ui/tui/README.md`                       | TUI architecture, cache/schema version, keybindings                                                               |
| `ui/tui/src/markdown/README.md`          | Vendored tui-markdown fork: how it differs from upstream and how to re-sync                                       |
| `daemon/README.md`                       | The unattended refresh surface: what lives in `daemon/` and its rules                                             |
| `scripts/README.md`                      | The `scripts` crate: repository checks, Claude Code hooks, local setup                                            |

### Playbooks

| Doc                                                     | Covers                                      |
| ------------------------------------------------------- | ------------------------------------------- |
| `docs/playbooks/add-a-workflow.md`                      | Adding a new workflow end to end            |
| `docs/playbooks/add-a-project.md`                       | Adding a project to a device config         |
| `docs/playbooks/add-a-private-workflow.md`              | Adding a workflow to hub-private            |
| `docs/playbooks/set-up-private-workflows-repository.md` | First-time or recovery setup of hub-private |

## File relationships

- `AGENTS.md` and `CLAUDE.md` are symlinked
- `.agents/skills/` and `.claude/skills/` are symlinked

## File and module boundaries

Every `lib.rs` and `mod.rs` is navigation only — module declarations and re-exports, nothing else. The tree reads like a CLI's help: each folder names a part of hub and each file names one concept or step within it, so `ls` at any level tells a reader where to go next, the way `domain/src/pull_requests/reviewers.rs` would where `domain/src/pr_reviewer.rs` does not. A new concept goes in the folder of the part it belongs to, never at the top of a crate's `src/`. Files over ~400 lines are a signal that a boundary exists and wants a name.

## Directory notes

`.agents/` holds the Amp orb scripts: `setup` prepares a fresh orb to build,
test and lint hub, and `resume` updates `../hub-private` each time an orb wakes.
Its `skills/` directory, which `.claude/skills/` links to, is empty. It is not a
Rust crate. The `agents/` Rust crate that Decision 005 describes was cancelled by Decision 009
and does not exist.
