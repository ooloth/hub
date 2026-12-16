---
number: 036
status: accepted
date: 2026-12-15
---

# 036 — hub starts an agent session without a keypress in repos that opt in

## Forced by

- [009](009-no-scheduled-runs.md) and [020](020-hub-runs-an-unattended-surface.md) say a keypress
  starts every investigation. [#468](https://github.com/ooloth/hub/issues/468) and
  [#455](https://github.com/ooloth/hub/issues/455) ask for a review session that has started by the
  time I look: a request for my review, or new feedback on my own pull request, waits on my
  attention even while hub is on screen.
- 009's first reason, that `claude -p` usage leaves the subscription, no longer holds, as 009's
  2026-12-13 note records. Its second reason was about scheduled runs on another machine, which
  this is not.
- [vision.md](../vision.md)'s trust-gated scaling says machine-initiated dispatch follows earned
  trust and ramps per workflow-kind. A `review-code` session changes no code and posts nothing to
  GitHub until I answer its question, so what it risks is usage spent on a review I would have
  skipped, not a change shipped without me.
- Volume differs by an order of magnitude with how I was asked: on 2026-12-15, 24 open pull requests
  across GitHub asked for my review by name and 285 counting team requests (GitHub search,
  `user-review-requested:@me` and `review-requested:@me`).

## Decision

While the TUI is open, hub starts an agent session for a signal without a keypress, within these
limits:

- A repository opts in, per workflow, in `hub.toml`: `auto_review = true` on its `github-prs`
  workflow. A repository that sets nothing gets no automatic sessions.
- Only a request for my review by name starts one. A request that reaches me only through a team
  does not.
- Each trigger starts at most one session, recorded as
  [037](037-each-agent-session-hub-starts-is-recorded-once-per-signal-step-and-trigger.md) says,
  and triggers already waiting when this first turns on start none.
- At most `[prs] auto_review_max_sessions` automatic sessions are open at once, 3 by default. A
  request beyond that waits until one closes, and the status bar names the setting.
- Only the `default` profile starts sessions on its own, so a development TUI beside the installed
  one does not start a second session for the same request. `HUB_AUTO_REVIEW=1` lets a development
  TUI start them for testing.
- The session opens where `v` opens it, beside the TUI, and posts nothing without my answer.

This supersedes 009's and 020's rule that a keypress starts every investigation, for these sessions
only. The daemon still makes no Claude calls, and the rest of both records stands.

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

## Risk

A session starts on text other people wrote, before I have looked at it. That was already true of
`v`, and the investigation prompt fences foreign text
([023](023-investigation-prompts-fence-foreign-text.md)), but now nobody chose the moment. Each
session spends usage whether or not I read it.

## Revisit when

Automatic sessions are routinely closed without being read, or their usage reaches the limits of the
subscription.

## Also update

- [x] 009: note that 036 supersedes the keypress rule for automatic sessions.
- [x] 020: the same note.
- [x] vision.md: the daemon paragraph's "a keypress still starts every investigation" points to 036.
