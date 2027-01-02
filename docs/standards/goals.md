# Goals

A goal is an open issue whose parent hub doesn't read, together with the open issues under it that
hub does read, built by `domain::goals::find` from what each tracker's client puts in
`domain::goals::Relations`.

An active goal is an epic `hub.toml` lists under `[goals]`. It need not be a goal as above: it can
be closed, or sit under an issue hub reads, and `find` has no part in it.

## Should

**Rules about goals on Signals read only an issue's `Relations`, never a tracker's own fields.**
Each tracker's client parses its tracker's parent, sub-issue order, open sub-issues and open
blockers into `domain::goals::Relations`, and `domain::goals::find` decides every goal on Signals
from those alone. A rule that reads a tracker's own field, such as a Jira status or a GitHub label,
holds for one tracker and not the other, so "ready" and "steps left" would mean different things for
two rows in the same list, with nothing to show it. `find` takes only `TrackedIssue`, which holds an
issue's reference and the `Relations` its tracker's client filled in, and that is what keeps this
true.

**Rules about active goals read only a ticket's `TicketStatus`, never its tracker's close reason.**
Each tracker's client reads its own close reason into `domain::goals::TicketStatus`, and fails the
read on one it doesn't know. A screen that read the reason itself could count a ticket closed as a
duplicate as landed for one tracker and not another. GitHub's client does this in
`clients/src/github/issues/epic.rs`.
