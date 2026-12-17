---
number: 034
status: accepted
date: 2026-11-18
amended: 2026-12-06
---

# 034 — Investigations start through the launcher hub.toml names

## Forced by

- On the work laptop, a Claude session needs the Vertex AI project, the work logins and the
  related-repo hints that the dotfiles launcher, `cc.bash`, provides. hub started bare `claude`, so
  its sessions failed with "No projectId was given" whenever sessions moved to Vertex AI.
  [#434](https://github.com/ooloth/hub/issues/434). The hints don't reach hub's sessions yet
  ([ooloth/dotfiles#300](https://github.com/ooloth/dotfiles/issues/300)).
- hub is public and runs on machines without dotfiles
  ([002](002-public-repo-private-integrations.md)), and per-machine settings live in `hub.toml`
  ([003](003-config-model.md)).
- Investigations read text other people wrote
  ([023](023-investigation-prompts-fence-foreign-text.md)), and run in auto mode as an interim
  setting while
  [whether they should run with permissions skipped](../questions/should-investigations-run-with-permissions-skipped.md)
  stays an open question hub owns.

## Decision

`launcher` under `[investigation]` in `hub.toml` names, by absolute path, an executable hub runs in
place of `claude` for every investigation and review. Absent, hub runs `claude` from `PATH`. hub
passes the launcher the arguments it would pass `claude`, its `--permission-mode` and
`--append-system-prompt` included, and a launcher passes them on to `claude`. The launcher's path
reaches the window through its environment, as the prompts do. The TUI refuses to start when the
path is not an executable file, and checks it again at each launch, so a launcher removed while
the TUI runs is named in the status bar instead of failing in a window that closes at once. The
daemon, which launches no investigation, checks only that the path is absolute.

## Rejected

- **The dotfiles launcher's path written into hub's code:** hub is public and runs on machines
  without dotfiles.
- **hub's own copy of the launch logic:** it would track the work logins and private values on its
  own, and drift from the launcher.
- **Leaving the permission mode to the launcher:** the dotfiles launcher puts personal Macs in
  bypass mode, and the mode is hub's to decide.
- **A list of words as the launcher:** hub could check only the first word, so a missing script
  would go unseen in tmux, where a window closes as soon as its command fails.

## Risk

A launcher that drops or overrides hub's arguments can undo auto mode, the untrusted-input
guidance or `--strict-mcp-config`
([the MCP invariant](../invariants/an-investigation-never-loads-mcp-servers-from-the-repository-it-investigates.md)),
and so can one that adds its own `--permission-mode`, `--append-system-prompt` or `--mcp-config`.
Two more arguments go only to some launches. `--settings` carries the hook that holds an automatic
session's posts and pushes for a keypress
([036](036-hub-starts-an-agent-session-without-a-keypress-in-repos-that-opt-in.md)), and hub passes
it only to a session it starts on its own. A launcher that adds its own `--settings` merges hub's
into it, as `cc.bash` does, or the hook is lost. `--session-id` carries the id hub recorded for the
session ([037](037-each-agent-session-hub-starts-is-recorded-once-per-signal-step-and-trigger.md)),
and hub passes it only when the launch wrote the session's row. A launcher that drops it starts a
session whose transcript cannot be matched to its row.
`cc.bash` keeps a caller's `--permission-mode` and adds no system prompt and no MCP config for that
reason. hub checks none of this: it
trusts the launcher its own `hub.toml` names. `cc.bash` also runs the work logins before `claude`
starts, so on the work laptop a tab hub opened in the background
([032](032-hubs-rex-tabs-open-in-their-repositorys-session.md), kept by
[035](035-hubs-rex-tabs-open-beside-the-tui-and-name-their-project.md)) can wait on a browser login.

A hub built before this decision refuses a `hub.toml` that sets `launcher`, because
`[investigation]` refuses keys it doesn't know, and the installed daemon then stops at its next
start. A device installs a build with this decision (`just install`) before setting `launcher`,
and removes the setting before going back to an older build.

## Revisit when

- An investigation needs to run through something that doesn't end in the `claude` CLI, which is
  also one of [015](015-accept-tmux-and-claude-code-coupling.md)'s triggers for revisiting the
  coupling.

## Also update

- [x] `hub.example.toml` — documents `launcher` under `[investigation]`.
- [x] [023](023-investigation-prompts-fence-foreign-text.md) — its line saying investigations run
  `claude --permission-mode auto` now names the launcher too.

## Addendum (2026-12-06) — related-repo hints

`cc.bash` no longer sends related-repo hints, and
[ooloth/dotfiles#300](https://github.com/ooloth/dotfiles/issues/300) is closed as not planned. Each
work repo names its related repos in its own `CLAUDE.md` or `AGENTS.md`, which an investigation's
worktree holds like any other checkout, so hub's sessions get that information with nothing from
the launcher. The Vertex AI project and the work logins are still why investigations start through
`cc.bash` on the work laptop.
