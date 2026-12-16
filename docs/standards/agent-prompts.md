# Agent prompts

Standards for the text hub hands an agent session when it starts one. Graded as in `~/.agents/standards/README.md`: a Must has no exception, a Should has documented ones.

## Must

**Every system prompt hub writes ends with the untrusted-input paragraph.**
Decision 023 requires it, so fenced text is data to every session whatever started it. `compose` appends it, so no launch can leave it out.

## Should

**A system prompt for a session that runs a skill holds only what the session is about.**
It names the signal, such as a pull request, its repository and who wrote it. How to do the work, what the agent may change and whether it posts anything belong to the skill. A hint in hub's prompt competes with the skill and can win without anyone seeing it: a review hint once kept a `/review-code` session from fixing a Dependabot pull request, and told every automatic review to post comments although the skill waits for an answer first (#424). The exception is a session no skill runs, such as an investigation of a CI failure, which takes its procedure from `prompts/investigations/` because nothing else holds it.

Table tests in `ui/tui/src/investigations/pr.rs` pin each PR launch's system prompt exactly, so a hint written back in fails them.
