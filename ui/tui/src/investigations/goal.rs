//! The session `i` starts on a goal's row, which recommends the goal's next step.

use domain::goals::{Goal, Part};
use domain::InvestigationPrompt;

use super::LaunchConfig;
use crate::display::{steps_left_note, GoalRow};

/// The session that runs `prioritize` on `goal`'s epic, told the goal hub built for it.
///
/// Built from the goal alone, so a start without a key (decision 036) can build the same session.
/// It carries only issue references, counts and `ready` marks, none of them text a tracker's users
/// wrote, so nothing in it needs a fence.
pub(crate) fn config(goal: &GoalRow) -> LaunchConfig {
    LaunchConfig {
        system_prompt: outline(goal),
        prompt: InvestigationPrompt::new().instruction(format!("/prioritize {}", goal.goal.epic)),
        supporting_data: None,
        model: "opus".to_string(),
        allowed_tools: "Bash,Read,Glob,Grep".to_string(),
        env: vec![],
    }
}

/// The goal written out for the session: its steps left, each open issue under it in the
/// tracker's order with whether it is ready, and the issues pulled onto rows of their own.
fn outline(goal: &GoalRow) -> String {
    let GoalRow {
        goal: Goal {
            epic,
            steps_left,
            sub_issues,
        },
        pulled_out,
    } = goal;
    let mut sections = vec![format!(
        "Goal: {epic}, with {}.",
        steps_left_note(*steps_left)
    )];
    if !sub_issues.is_empty() {
        sections.push(format!(
            "Its open issues, in the order the tracker shows them:\n{}",
            listed(sub_issues, 0).join("\n")
        ));
    }
    if !pulled_out.is_empty() {
        sections.push(format!(
            "Its open issues that need the user, each on a row of its own:\n{}",
            listed(pulled_out, 0).join("\n")
        ));
    }
    // The last sentence is the agent-prompts standard's documented exception: it says what happens
    // after the session, not how `prioritize` ranks, so the session points to `i` rather than
    // offering to start a step itself.
    sections.push(format!(
        "A step is ready when nothing open blocks it or any issue between it and {epic}, nor, when \
         hub can't see {epic}'s parent, any open issue above {epic} but the top one. The user starts \
         each step themselves, with `i` on its row in hub."
    ));
    sections.join("\n\n")
}

/// One line per part, a parent's open sub-issues indented under it, `depth` levels in.
fn listed(parts: &[Part], depth: usize) -> Vec<String> {
    let indent = "  ".repeat(depth);
    parts
        .iter()
        .flat_map(|part| match part {
            Part::Step { issue, ready } => {
                let ready = match ready {
                    true => "ready",
                    false => "not ready",
                };
                vec![format!("{indent}- {issue}: {ready}")]
            }
            Part::Parent { issue, sub_issues } if sub_issues.is_empty() => vec![format!(
                "{indent}- {issue}, whose open sub-issues are in repositories hub doesn't read"
            )],
            Part::Parent { issue, sub_issues } => {
                std::iter::once(format!("{indent}- {issue}, whose open sub-issues are:"))
                    .chain(listed(sub_issues, depth + 1))
                    .collect()
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use domain::goals::{Goal, IssueRef, Part};

    use super::config;
    use crate::display::GoalRow;

    fn hub(number: u64) -> IssueRef {
        IssueRef::GitHub {
            repo: domain::RepoSlug::new("ooloth", "hub"),
            number,
        }
    }

    fn step(number: u64, ready: bool) -> Part {
        Part::Step {
            issue: hub(number),
            ready,
        }
    }

    /// #327 with a ready step, a blocked step, a task whose steps are nested under it, a task whose
    /// open sub-issues hub doesn't read, and a step that needs me on a row of its own.
    fn goal_327() -> GoalRow {
        GoalRow {
            goal: Goal {
                epic: hub(327),
                steps_left: 5,
                sub_issues: vec![
                    step(361, true),
                    step(366, false),
                    Part::Parent {
                        issue: hub(400),
                        sub_issues: vec![step(402, true), step(401, true)],
                    },
                    Part::Parent {
                        issue: hub(410),
                        sub_issues: vec![],
                    },
                ],
            },
            pulled_out: vec![step(403, true)],
        }
    }

    #[test]
    fn a_goal_sessions_system_prompt_is_the_goal_as_its_row_shows_it() {
        assert_eq!(
            config(&goal_327()).system_prompt,
            "\
Goal: ooloth/hub#327, with 5 steps left.

Its open issues, in the order the tracker shows them:
- ooloth/hub#361: ready
- ooloth/hub#366: not ready
- ooloth/hub#400, whose open sub-issues are:
  - ooloth/hub#402: ready
  - ooloth/hub#401: ready
- ooloth/hub#410, whose open sub-issues are in repositories hub doesn't read

Its open issues that need the user, each on a row of its own:
- ooloth/hub#403: ready

A step is ready when nothing open blocks it or any issue between it and ooloth/hub#327, nor, \
when hub can't see ooloth/hub#327's parent, any open issue above ooloth/hub#327 but the top one. \
The user starts each step themselves, with `i` on its row in hub."
        );
    }

    #[test]
    fn a_goal_with_nothing_pulled_out_leaves_that_list_out() {
        let goal = GoalRow {
            pulled_out: vec![],
            ..goal_327()
        };
        let prompt = config(&goal).system_prompt;
        assert!(!prompt.contains("need the user"), "{prompt}");
    }

    #[test]
    fn a_goal_session_runs_prioritize_on_its_epic() {
        assert_eq!(
            config(&goal_327()).prompt.render(None),
            "/prioritize ooloth/hub#327"
        );
    }
}
