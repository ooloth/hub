# An investigation worktree is kept while it holds unpushed work

hub removes an investigation worktree only when `git status --porcelain` and `git rev-list HEAD --not --remotes` both print nothing, and both succeed. Any investigation can end in a fix, so a worktree with an uncommitted change or a commit no remote holds is kept, and its window says where it is. The one exception is a worktree whose window never opened, which nothing could have written to.

## How it is enforced

- The tests on `EphemeralWorktree::removal_command` in `ui/tui/src/investigations/launch.rs` run the command against a real repository: it removes a clean, pushed worktree, and keeps one with an untracked file, one with an unpushed commit, and one whose checks fail.

What these do not cover: a new way to remove a worktree that does not go through `removal_command`.
