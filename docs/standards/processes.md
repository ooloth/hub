# Processes

Standards for the programs hub starts. Graded as in `~/.agents/standards/README.md`: a Should has documented exceptions.

## Should

**Every git process hub starts runs through `workflows::git_run`.**
It gives git a null stdin, its own process group and a time limit no longer than what its caller's deadline has left, and kills the whole group when the limit passes or the caller stops waiting. A git started another way can outlive the launch or refresh that started it, as its `ssh` child does when only git is killed. A repository test in `scripts/src/repo_state/` fails on any other `Command::new("git")` outside tests.
