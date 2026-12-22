//! The session `i` starts on a goal's row, which recommends the goal's next step.

use domain::goals::IssueRef;
use domain::InvestigationPrompt;

use super::LaunchConfig;

/// The session that runs `prioritize` on `epic`, which reads the goal from the tracker itself.
///
/// Takes only the epic, so hub could build the same session without a keypress, as decision 036
/// does for reviews.
pub(crate) fn config(epic: &IssueRef) -> LaunchConfig {
    // The last sentence is the exception `docs/standards/agent-prompts.md` records for a goal
    // session's prompt.
    LaunchConfig {
        system_prompt: format!(
            "Goal: {epic}.\n\nThe user starts each step hub lists with `i` on its row in hub."
        ),
        prompt: InvestigationPrompt::new().instruction(format!("/prioritize {epic}")),
        supporting_data: None,
        model: "opus".to_string(),
        allowed_tools: "Bash,Read,Glob,Grep".to_string(),
        env: vec![],
    }
}

#[cfg(test)]
mod tests {
    use domain::goals::IssueRef;

    use super::config;

    fn epic() -> IssueRef {
        IssueRef::GitHub {
            repo: domain::RepoSlug::new("ooloth", "hub"),
            number: 327,
        }
    }

    #[test]
    fn a_goal_sessions_system_prompt_names_only_its_epic() {
        assert_eq!(
            config(&epic()).system_prompt,
            "Goal: ooloth/hub#327.\n\nThe user starts each step hub lists with `i` on its row in hub."
        );
    }

    #[test]
    fn a_goal_session_runs_prioritize_on_its_epic() {
        assert_eq!(
            config(&epic()).prompt.render(None),
            "/prioritize ooloth/hub#327"
        );
    }
}
