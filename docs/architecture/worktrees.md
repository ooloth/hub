# PR investigation worktrees

Hub creates git worktrees when a PR session opens, whether a keypress opened it
or hub started an automatic review ([decision 036](../decisions/036-hub-starts-an-agent-session-without-a-keypress-in-repos-that-opt-in.md)). The bare
repo at `~/.hub/repos/<repo name>/` is the parent; the worktree is a linked
checkout at `~/.hub/repos/<repo name>/pr-<N>/` on the PR's head branch.

Cleanup runs as part of `fetch::run()`, which the TUI calls at startup, on `r` and every 30
minutes. The daemon does not call it ([#403](https://github.com/ooloth/hub/issues/403)). After each
fetch, any worktree whose remote tracking ref has disappeared (branch deleted on GitHub after merge or
close) is removed, unless it holds uncommitted or unpushed work or a process is
still working in it ([the invariant](../invariants/a-worktree-is-kept-while-it-holds-work-or-a-session.md)).
A commit the deleted branch held, or the pull request's final head on GitHub,
counts as pushed, so a squash-merged PR's worktree is still removed. See
`workflows/src/fetch/merged_worktrees.rs` for that rule, and
`workflows/src/worktree_cleanup.rs` for the checks.

Every session hub starts in a repository, other than a pull request's, runs in a detached worktree
instead (`WorktreeSpec::EphemeralFresh`), at
`~/.hub/repos/<repo name>/investigation-<timestamp>/`. That cleanup skips them,
because they have no branch. The investigation's window removes its worktree
once the agent exits, through `hub-tui remove-worktree-if-unused`, unless the same checks find
work or a process in it, in which case the window says why it kept it
([the invariant](../invariants/a-worktree-is-kept-while-it-holds-work-or-a-session.md)).
A launch whose window fails to open removes it through the same checks. A window
closed before the agent exits leaves its worktree behind.
