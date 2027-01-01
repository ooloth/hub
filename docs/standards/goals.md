# Goals

A goal is an open issue whose parent hub doesn't read, together with the open issues under it that
hub does read, built by `domain::goals::find` from what each tracker's client puts in
`domain::goals::Relations`.

An active goal is an epic `hub.toml` lists under `[goals]`, open or closed. Its tracker's client
reads each ticket directly under it as open, landed or closed without landing, so no rule or screen
reads a tracker's own close reason.

## Should

**Goal rules read only an issue's `Relations`, never a tracker's own fields.**
Each tracker's client parses its tracker's parent, sub-issue order, open sub-issues and open
blockers into `domain::goals::Relations`, and `domain::goals::find` decides every goal from those
alone. A rule that reads a tracker's own field, such as a Jira status or a GitHub label, holds for
one tracker and not the other, so "ready" and "steps left" would mean different things for two rows
in the same list, with nothing to show it. `find` takes only `TrackedIssue`, which holds an issue's
reference and the `Relations` its tracker's client filled in, and that is what keeps this true.
