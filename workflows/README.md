# workflows

Orchestrated operations — the "what this tool does."

**Rules:**
- Each file is one end-to-end operation (e.g. `status`, `fetch`)
- Composes clients and store calls. Most files do no I/O of their own; `fetch.rs`, `git.rs`,
  `clone_lock.rs` and `worktree_cleanup.rs` run `git` and touch the filesystem for clones and
  worktrees, and `clone_lock/git_run.rs` is the one place that starts `git`
- Imported by ui/; never imports ui/

**Lives here:** the named things hub can do, expressed as sequences of client fetches, store reads/writes, and domain logic.
`sources.rs` gathers every source at once, each within `SOURCE_TIMEOUT` (`status.rs`), so one
source that never answers cannot hold back the rest.

`freshness.rs` decides whether a refresh may replace the cache. `hub-daemon` and `hub-tui` both
write only a `FreshPayload` it produced, so the two cache writers apply one rule.

To add a workflow: [docs/playbooks/add-a-workflow.md](../docs/playbooks/add-a-workflow.md)
