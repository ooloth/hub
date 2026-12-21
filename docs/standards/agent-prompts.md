# Agent prompts

Standards for the text hub hands an agent session when it starts one. Graded as in `~/.agents/standards/README.md`: a Should has documented exceptions. That every system prompt ends with the paragraph saying what a fence means has none, so it is part of the invariant [text hub did not write reaches an agent fenced](../invariants/foreign-text-reaches-an-agent-fenced.md).

## Should

**A system prompt holds only what the session is about.**
It names the signal, such as a pull request, its repository and who wrote it. How to do the work, what the agent may change and whether it posts anything belong to the skill the session runs, and a session that runs none, such as `i` on a pull request, is asked nothing. A hint in hub's prompt competes with the skill, and the hint can win without anyone seeing it. The exception is a session that runs no skill but has a procedure, such as an investigation of a CI failure, which takes it from `prompts/investigations/` because nothing else holds it. A goal session's prompt is the other exception: its last sentence before the fence paragraph says the user starts each step with `i` on the step's row in hub, a fact about hub that the skill it runs cannot know.

Table tests in `ui/tui/src/investigations/pr.rs` pin the prompt each PR launch builds, exactly, so a hint written back in fails them. `ui/tui/src/investigations/command.rs` then appends the fence paragraph (`UNTRUSTED_INPUT_GUIDANCE`) to every system prompt, and its own tests check that paragraph.
