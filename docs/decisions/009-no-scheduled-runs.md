# 009 — Hub drops scheduled runs

> **Superseded by [Decision 036](036-hub-starts-an-agent-session-without-a-keypress-in-repos-that-opt-in.md).** Nothing here limits what hub may start by itself.

Hub once dropped every scheduled and unattended run, and a keypress started each session. The main
reason was that `claude -p` usage was expected to leave the subscription. That change was paused on
2026-06-15 ([Anthropic help article](https://support.claude.com/en/articles/15036540-use-the-claude-agent-sdk-with-your-claude-plan),
read 2026-12-13).
