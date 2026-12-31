# Hub

A personal command center that surfaces what needs my attention today — including (especially!)
the things I didn't know were broken. Everything I'm responsible for appears in a single terminal
window, ranked by urgency so the most important signal is always at the top.

## What This Is

Other tools already surface individual signals — Sentry monitors production errors, GitHub
shows PRs, Loki aggregates logs. Hub's value is in how it combines those insights in one
prioritized view with agentic capabilities built in:

- **Urgency-ranked** — items sorted by urgency, then by age, with production errors seen most
  recently first; the top item is always the most pressing, and an epic's open issues sit under
  it in the order its tracker shows them
- **Goals** — `2` shows the epics `hub.toml` lists under `[goals]`, each with how many of its tickets
  are left. Enter opens one to show its tickets, `i` starts a session on
  either, and `4` goes back to the ranked signals
- **Cross-domain triage** — signals from GitHub, Jira, Linear, Loki, home servers, and any other
  source appear in one ranked list; hub is the only place their urgency is compared
- **Pre-loaded investigation** — `i` on most kinds of signal opens a Claude Code session in its own
  tmux window or Rex tab with `hub.toml` context already loaded (endpoint, query, project name). A Rex tab
  opens in the background beside the TUI, labelled with its project and what it holds, such as
  `hub#205: investigate` or `hub security npm/cross-spawn: discuss`, and the status bar names it. `v`
  on a pull request picks a review skill to run; investigation starts immediately, not after
  setup. On a goal's row, `i` starts a session that runs `prioritize` on the epic and recommends
  its next step
- **Automatic reviews** — in a repository whose `github-prs` workflow sets `auto_review = true`,
  the installed TUI starts a `review-code` session in the background for requests for your review
  by name, at most `[prs] auto_review_max_sessions` at once.
  [Decision 036](docs/decisions/036-hub-starts-an-agent-session-without-a-keypress-in-repos-that-opt-in.md)
  says which requests start one. Each `gh` post, `git push` and other send hub's hook recognises waits for your approval. Each such row shows
  what hub does about the request, and `s` brings a PR's session into view
- **Agent hand-off** — `a` on an agent-filed issue open in the detail pane approves it,
  relabelling it `status:ready-for-agent` for the agent workflows that pick it up (in the list
  alone, `a` clears the filter)
- **Trust-building flywheel** — every agent run is visible, reviewable, and mined to
  improve the next one's context and instructions; the goal is agents you can delegate to
  at scale, not steer one at a time; see [Vision](docs/vision.md)
- **Single config source of truth** — `hub.toml` is git-ignored and per-device; onboarding
  a new project to existing workflows is one file edit, no code changes; work and personal
  contexts stay naturally separate
- **Launch pad** — hub surfaces signals and launches Claude Code skills or autonomous agents
  preloaded with the right context, and leaves long conversations with them to Claude Code; see
  [Decision 007](docs/decisions/007-tui-over-web-app.md)
- **Extensible** — adding a new workflow follows a short, documented playbook spanning
  `clients/`, `workflows/`, and `config/`; see [add a workflow](docs/playbooks/add-a-workflow.md)
- **Local-only** — no server, no cloud sync; each profile has its own SQLite database
  (`~/.hub/<profile>/hub.db`, [Decision 024](docs/decisions/024-hub-state-is-per-profile.md)) and
  runs independently
- **Rust** — three binaries: `hub` (CLI), `hub-tui` (Ratatui dashboard) and `hub-daemon`
  (refreshes the cache with nobody present, and posts one macOS notification counting the pull
  requests that are my turn)

## Docs

- [Vision](docs/vision.md) — what this is, why, and where it's going
- [Decisions](docs/decisions/) — architectural decisions and their rationale
- [Daemon](daemon/README.md) — `hub-daemon`, the unattended refresh
- [Conventions](CLAUDE.md#rust-conventions) — Rust patterns used throughout
- [Playbooks](docs/playbooks/) — step-by-step guides for common tasks
- [Contributing](CONTRIBUTING.md) — setup and development instructions
- [Private Workflows](docs/architecture/private-workflows.md) — `hub-private` wiring, symlinks, and Cargo features
