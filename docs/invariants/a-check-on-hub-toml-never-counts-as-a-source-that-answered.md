# A check on hub.toml never counts as a source that answered

## The invariant

A source that checks `hub.toml` rather than fetching signals, such as `github pr authors`, is named
neither among the sources that answered nor among those that failed when its check completes,
whatever it found. The read of a goal `hub.toml` lists counts the same way once GitHub gives the
whole epic or says there is none.

## Why it must hold

The daemon's health record tells a pass where every source failed from one where some answered by
whether any source answered ([Decision 026](../decisions/026-daemon-health-is-one-row-in-its-own-table.md)),
and a refresh whose items are empty keeps the cache when any source failed
([the cache invariant](a-refresh-that-reached-no-source-never-replaces-the-cache.md)). A check
that counted as answered would turn an outage of every source of signals into `partial`, and
`no_source_answered` could never occur while it passes. A check that counted as failed when it
finds a misspelled author would mark every pass `partial` and keep a stale cache for as long as
the typo stays in `hub.toml`, though every source of signals answered.

## What it forbids

- Answering the check with an empty list of signals, which counts it among the sources that
  answered. This is the tempting form, because the list is accurate: a check has no signals.
- Failing the check because it found a problem in `hub.toml`. A misspelling is not a source GitHub
  failed to answer for; it is reported as the problem it is, such as the status bar's
  `! hub.toml: unknown author …`.

A check that gets no answer from GitHub, such as when GitHub is unreachable, still counts as
failed: that is an outage like any other.

## How it is enforced

- `SourceAnswer::Checked` in `workflows/src/sources.rs` is how a check answers, and `gather` adds
  it to neither list.
  `a_check_that_answers_leaves_an_outage_of_every_source_with_none_answered` checks that a check
  naming an unknown author beside a failed source leaves no source answered.
- A goal that hub read in full, or that GitHub says doesn't exist, is named in neither list. A goal
  whose read failed is named as failed, including when GitHub's answer was incomplete or hub
  couldn't interpret it. `goals_that_were_read_leave_an_outage_of_every_source_with_none_answered`
  checks that a goal read in full counts as no answer, and
  `every_goal_shows_its_own_result_in_the_lists_order` in `workflows/src/goals.rs` checks which
  reads are named as failed.
- `unknown_authors_reach_the_report_without_counting_as_a_failure` in `workflows/src/status.rs`
  checks that a refresh whose only problem is an unknown author replaces the cache.

What these do not cover: a new check added to `sources` in `workflows/src/status.rs` that answers
with `SourceAnswer::Own` or fails on what it finds, or a new read added beside `sources`, as goals
are. Nothing enumerates the sources to tell checks
from sources of signals.
