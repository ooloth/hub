# Goals

A goal is an open issue whose parent hub doesn't read, together with the open issues under it that
hub does read, built by `domain::goals::find` from what each tracker's client puts in
`domain::goals::Relations`.

## Should

**Goal rules read only an issue's `Relations` and whether it needs me, never a tracker's own
fields.**
Each tracker's client parses its tracker's parent, sub-issue order, open sub-issues and open
blockers into `domain::goals::Relations`, and `domain::goals::find` decides every goal from those
alone. A rule that reads a tracker's own field, such as a Jira status or a GitHub label, holds for
one tracker and not the other, so "ready" and "steps left" would mean different things for two rows
in the same list, with nothing to show it. `find` takes only `TrackedIssue`, which holds nothing a
tracker's client didn't put into `Relations`, and that is what keeps this true today.
