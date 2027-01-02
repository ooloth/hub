# Sources

A source is one part of a refresh that asks one outside system for signals, and is reported as
answered or failed on its own. A read that brings no signals is reported only when it fails, as
[its invariant](../invariants/a-check-on-hub-toml-never-counts-as-a-source-that-answered.md) says.

## Should

**A source that reads one repository per configured project is asked once per repository, under a
name that includes the repository.**
One repository that refuses, such as one with its Dependabot alerts turned off, then fails only its
own source: the refresh names that repository in the status bar, the daemon log and the health
record, and every other repository's signals still arrive. A source that asks every repository at
once fails them all when one refuses, and its failure names no repository.
`github dependabot alerts (owner/repo)` in `workflows/src/status.rs` is built this way.
`github ci failures` asks every repository at once, so one refusal hides every repository's CI
failures. `github issues` answers for each repository inside one source, as
`github issues (owner/repo)`, so a refusal names its repository, though its repositories share one
time limit.
