# Processes

Standards for the programs hub starts. Graded as in `~/.agents/standards/README.md`: a Should has documented exceptions.

## Should

**Every git process hub starts runs through `workflows::clone_lock`'s runner.**
It gives git a null stdin, its own process group and a time limit no longer than what its caller's deadline has left, and kills the whole group when the limit passes or the caller stops waiting. A git started another way can outlive the launch or refresh that started it, as its `ssh` child does when only git is killed. A repository test in `scripts/src/repo_state/` fails on any other `Command::new("git")` outside tests.

**A git command on a bare clone runs only through the `LockedClone` that holds its lock.**
`workflows::clone_lock::LockedClone` owns the clone's path and the only route to the git runner, so git on a clone without its lock does not compile, and a first clone appears at its path only by renaming a finished one into place.
