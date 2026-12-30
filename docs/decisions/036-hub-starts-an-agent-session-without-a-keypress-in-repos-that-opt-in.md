---
number: 036
status: accepted
date: 2026-12-15
amended: 2026-12-30
---

# 036 — hub starts a review session without a keypress in repos that opt in

## Forced by

- [009](009-no-scheduled-runs.md) and [020](020-hub-runs-an-unattended-surface.md) had a keypress
  start every investigation. [#468](https://github.com/ooloth/hub/issues/468) and
  [#455](https://github.com/ooloth/hub/issues/455) ask for a review session that has started by the
  time I look: a request for my review, or new feedback on my own pull request, waits on my
  attention even while hub is on screen.
- 009's main reason, that `claude -p` usage leaves the subscription, no longer holds, as 009 records.
- A `review-code` session changes no code and posts nothing to
  GitHub until I answer its question, so what it risks is usage spent on a review I would have
  skipped, not a change shipped without me.
- Volume differs by an order of magnitude with how I was asked: on 2026-12-15, 24 open pull requests
  across GitHub asked for my review by name and 285 counting team requests (GitHub search,
  `user-review-requested:@me` and `review-requested:@me`).

## Decision

While the TUI is open, hub starts a `review-code` session for a request for my review without a
keypress. The limits below are how automatic reviews work. They aren't rules for other work hub
starts by itself: each kind sets its own trigger, limits and approvals, to fit what could go wrong
with it. One danger is the same for all of them. A session in a checkout runs that checkout's hooks
and code on this machine, so each kind says whose code it trusts.

- A repository opts in, per workflow, in `hub.toml`: `auto_review = true` on its `github-prs`
  workflow. A repository that sets nothing gets no automatic reviews.
- Only a request for my review by name starts one. A request that reaches me only through a team
  does not, and neither does a draft. A request by name is always listed, so `exclude_authors` does
  not stop one; which authors start sessions is #480's question.
- Only a pull request opened by an owner, member or collaborator of the repository (GitHub's
  `authorAssociation`), or by Dependabot, starts one. GitHub reports Dependabot as a `CONTRIBUTOR`
  (read on hub#452, 2026-12-16), so it is recognised by its account, a `Bot` with the login
  `dependabot`. An association hub does not know reads as untrusted. A collaborator is trusted
  because the repository's owner gave them access to it.
- Each trigger starts at most one session, recorded as
  [037](037-each-agent-session-hub-starts-is-recorded-once-per-signal-step-and-trigger.md) says.
  Turning this on works through the requests already waiting, oldest request first, within the
  limit.
- At most `[prs] auto_review_max_sessions` automatic sessions are open or starting at once, 3 by
  default, counted from the record and the terminal's tabs, so a session whose pull request left
  the list still counts. A request beyond that waits until one closes, and its row shows its place
  in the queue.
- Only the `default` profile starts sessions on its own, so a development TUI beside the installed
  one does not start a second session for the same request. `HUB_AUTO_REVIEW=1` lets a development
  TUI start them for testing, `HUB_AUTO_REVIEW=0` stops any TUI from starting them, and the status
  bar says when they are off; any other value stops hub at startup.
- The session opens in the background beside the TUI, a detached tmux window or a background Rex
  tab, so hub never changes what I see or where my keys go; a launcher `hub.toml` names may still
  open a browser login.
- An automatic review's posts and pushes that hub recognises wait for my keypress. It starts with a
  Claude Code hook, run by `hub-tui` itself, that asks before any `gh` action hub does not know to
  be a read, and before a send through `git push`, `curl`, `wget`, `acli`, a skill script hub does
  not know to be a read, or an MCP tool whose name does not read as a read. Claude Code refuses the
  call if the hook itself fails. What the hook cannot see, such as a send run through `bash -c` or a
  program that opens its own connection, is checked only by auto mode's classifier and my own
  permission rules: Claude Code's network sandbox allows by domain and cannot tell a read of GitHub
  from a write.
- Every request in an opted-in repository shows on its row and in the detail pane whether hub will
  start it, and if not, why (`domain::ManualReason`), such as a team request, a draft or its
  author's association. A request hub will never start says why even when a `review-code` tab is
  open on its pull request, and its row shows that tab's status. While automatic reviews cannot run,
  such as outside tmux and Rex or with a record of another shape, the status bar says why.

This ends 009's and 020's rule that a keypress starts every investigation.

## Rejected

- **The daemon starts sessions, so they run while the TUI is closed.** Its strongest case: the
  review is ready even when I have not opened hub. Rejected because the daemon has no terminal to
  open a window in ([029](029-hub-opens-windows-in-whichever-of-tmux-or-rex-encloses-it.md)), and a
  configured launcher can stop at a browser login nobody would see. Reverses if the TUI is often
  closed while requests arrive, and a launch path exists that reports a stalled start.
- **Clicking the notification starts the session.** Its strongest case: I still choose each one,
  from where the interruption happens. Rejected because the review still waits for me to act, which
  is the delay this exists to remove. Reverses if automatic sessions are routinely closed unread.
- **Not yet: keep the keypress.** Its strongest case: no usage is spent on a review I would skip.
  Rejected because the review's latency, not the keypress, is the cost, and the per-repo switch and
  the session limit bound the usage. Reverses on the same sign as the option above.
- **Skipping the requests already waiting when this first turns on.** Its strongest case: turning
  it on starts nothing old. Rejected because it could skip a request with nothing on screen saying
  why, and the order, the limit and the trust rule already bound what turning it on starts.
  Reverses if turning it on routinely starts reviews I don't want.

## Risk

A session starts on text other people wrote, before I have looked at it. That was already true of
`v`, and the investigation prompt fences foreign text
([023](023-investigation-prompts-fence-foreign-text.md)), but now nobody chose the moment. Each
session spends usage whether or not I read it.

An automatic session runs in a checkout of the pull request's head, so the hooks in its
`.claude/settings.json` and the instructions in its `CLAUDE.md` run as Claude Code loads them. The
trust rule above is therefore also trust to run code on this machine.

## Revisit when

Automatic sessions are routinely closed without being read, or their usage reaches the limits of the
subscription.

## Also update

- [x] 009: superseded by this record.
- [x] 020: no longer says that a keypress starts every investigation.
- [x] vision.md: the daemon paragraph says the TUI also starts sessions by itself.
