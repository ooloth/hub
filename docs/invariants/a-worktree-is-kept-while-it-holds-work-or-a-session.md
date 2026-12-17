# A worktree is kept while it holds work or a session

## The invariant

hub removes a worktree only when `domain::keep_or_remove` says to: nothing uncommitted, nothing unpushed and no process inside it, each shown by a check that ran.

## Why it must hold

Any session can end in a fix, and a session can still be running in a worktree whose pull request has closed, so a worktree with work in it or a process inside it is kept.

## What it forbids

- `git worktree remove --force` on a worktree a window or session may have used.
- Treating a check that failed to run as a check that found nothing.

A worktree whose window never opened is outside this invariant: nothing could have written to it, so the launch removes it whatever it holds.

## How it is enforced

The decision is one pure function with an example test for each outcome; integration tests run both removal paths against real worktrees; and a repository test in `scripts/src/repo_state/` fails on any other `worktree remove` in shipped code.
