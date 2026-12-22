---
number: 035
status: accepted
date: 2026-11-30
amended: 2026-11-30
---

# 035 — hub's Rex tabs open beside the TUI and name their project

## Forced by

- I arrange Rex with its tabs along the top, so a session reads as one row of tabs. The tabs an
  investigation opens belong beside the TUI that opened them, not in another session I have to
  switch to. [032](032-hubs-rex-tabs-open-in-their-repositorys-session.md) put them in their
  repository's `Workers (<repo>)` session.
- hub finds an open tab by building its label again
  ([019](019-drop-task-model-filesystem-sessions.md)), and a Rex tab carries no working directory
  or other field that could tell two tabs with one label apart (`rex window ls --json`, read
  2026-11-30). One session holding every project's tabs needs every label to be unique across
  projects, and [033](033-hubs-rex-tabs-say-what-is-happening-in-them.md)'s labels, such as
  `PR 205 (ooloth): investigate`, name no project.
- Numbers collide across my repositories. On 2026-11-30, `ooloth/hub` and `ooloth/dotfiles` had
  about 60 numbers open in both at once, every one opened by `ooloth`
  (`gh search issues --author ooloth --owner ooloth --state open --include-prs`).
- Rex sets `REX_BLOCK`, the pane's id. An agent reported `REX_SESSION` missing from some panes on
  2026-11-30, including a running `hub-tui`, but nobody has reproduced it: later that day every
  process with `REX_BLOCK` also had `REX_SESSION` (`ps -wwE`). hub reads `REX_BLOCK` so it does
  not depend on that report. `rex block inspect <block id> --json` prints the session that holds
  the pane, as a top-level `session_id`. `rex window ls -s` takes a session, by its id, label or
  id suffix, and not a block: given a block's id it fails with
  `"block:…" is a block ID, not a session` (observed 2026-11-30, Rex `0.1.0-preview.16`, for the
  TUI's pane and a Claude Code pane).

## Decision

Each Rex tab hub opens goes in the session that holds the TUI's pane. hub reads `REX_BLOCK`,
asks Rex which session holds that pane with `rex block inspect <block id>`, lists that session's
tabs with `rex window ls -s <session id>`, reuses a tab whose label matches exactly, and
otherwise opens the tab in the session the listing named. hub never creates a session. Tabs
still open with `--focus=false`, and the status bar names the tab: `Opened hub#205: investigate`
or `Already open: hub#205: investigate`.

`TMUX` still decides first. `REX_BLOCK` replaces `REX_SESSION` as the sign that Rex encloses the
TUI.

Each label names its project by its `short_name`, which `hub.toml` already keeps unique across
projects:

| Tab | Label |
|---|---|
| A PR or issue you opened | `hub#205: investigate` |
| A PR or issue someone else opened | `portal#305 (alice): investigate` |
| A review | `hub#205: review-code`, `review-converge` or `review-pr-comments-converge` |
| A goal's next step | `hub#508: prioritize` |
| lazygit, Octo, the diff | `hub#205: lazygit`, `octo` or `diff` |
| CI | `hub CI test-suite: investigate` |
| A Loki or GCP alert | `hub Loki prod <excerpt>: investigate` or `hub GCP prod <excerpt>: investigate` |
| A media item | `Media <title>: investigate` |
| A vulnerable package | `hub security npm/cross-spawn: discuss` |

A security tab names the package's ecosystem and name, which stay the same while any of its alerts is open.

The author is left out when it is the `github_username` in `hub.toml`, compared without regard
to case, because in my own repositories it is always me. PRs and issues share one form because
GitHub numbers them from one sequence per repository. The rest of 033 stands: the activity is the
skill or one plain word, and signal text is cleaned, cut and hashed as it says.

This supersedes 032, and 033's label table. tmux names do not change.

## Rejected

- **Tabs in their repository's session (032).** Its strongest case: the dotfiles launcher puts its
  tabs there, so hub found and reused them. Rejected because with tabs along the top, finding a
  tab means switching sessions, which costs more than reading a longer label. Reverses if I go
  back to a session sidebar.
- **`<author>#<n>: <activity>`.** Its strongest case: it is the shortest and names who wrote the
  work. Rejected because numbers collide across my repositories, as above, and a collision makes
  `i` report `Already open` for another repository's tab and open nothing. Reverses if hub tracks
  one repository.
- **Showing the author only for work projects.** Its strongest case: the author matters at work
  and not at home. Rejected because my own PRs collide across work repositories too, and hub,
  `monitor-prs` and the launcher would each need the same rule for what counts as work. Leaving
  out my own login gives the same reading with no such rule.
- **The repository's full name instead of its short name.** Its strongest case: it needs no
  config. Rejected because tab space is short along the top, and `short_name` already exists for
  exactly that in tmux.

## Risk

The dotfiles launcher and `monitor-prs` still label tabs `PR <n> (<author>): <skill>` in
`Workers (<repo>)`. hub no longer finds their tabs, and `monitor-prs` no longer sees hub's
`review-pr-comments-converge` tabs, so the two can prepare a reply session on the same PR. The
check `review-pr-comments-converge` runs before posting shows each session the other's replies.

A label depends on `hub.toml`. Changing a project's `short_name` or `github_username` stops hub
finding the tabs already open under the old one, and asking again opens a second tab. An
untracked repository whose name equals another project's chosen `short_name` shares its labels.

## Revisit when

The launcher or `monitor-prs` move to the session they are started from, Rex gives tabs a field
other than the label that hub could match on, or `REX_SESSION` is shown to be set in every pane Rex
opens, which would let hub read it and drop the `rex block inspect` call.

## Also update

- [x] 032: marked as superseded.
- [x] 033: its label table marked as superseded.
- [x] 029: its note points to 035 instead of 032.
- [x] CLAUDE.md's Rex QA loop: investigations open in the QA session itself.
- [x] `docs/playbooks/add-a-project.md`: `short_name` names Rex tabs too.
