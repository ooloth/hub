//! The session `i` starts on a goal's row, which recommends the goal's next step.

use domain::goals::{OpenIssue, Readiness};
use domain::InvestigationPrompt;

use super::LaunchConfig;
use crate::display::steps_left_note;

/// How many open issues the goal session's prompt lists before it says how many more there are.
/// The prompt reaches tmux as one argument, and tmux 3.8a refuses a command over about 16 KB
/// (16,200 bytes accepted, 16,300 refused, measured 2026-12-21). A line here is at most about 60
/// bytes, so 200 of them stay near 12 KB, beside the 2.4 KB the rest of the launch command takes.
const MOST_ISSUES_LISTED: usize = 200;

/// The session that runs `prioritize` on `goal`'s epic, told the goal hub built for it.
///
/// Takes only the goal, so hub could build the same session without a keypress, as decision 036 does
/// for reviews.
pub(crate) fn config(goal: &OpenIssue) -> LaunchConfig {
    LaunchConfig {
        system_prompt: goal_prompt(goal),
        prompt: InvestigationPrompt::new().instruction(format!("/prioritize {}", goal.issue)),
        supporting_data: None,
        model: "opus".to_string(),
        allowed_tools: "Bash,Read,Glob,Grep".to_string(),
        env: vec![],
    }
}

/// One line of the goal's listing: an open issue, or a note about issues hub doesn't list.
enum Line {
    Issue(String),
    Unlisted(String),
}

fn goal_prompt(goal: &OpenIssue) -> String {
    let epic = &goal.issue;
    let mut lines = listed(goal, 0);
    let issues = lines
        .iter()
        .filter(|line| matches!(line, Line::Issue(_)))
        .count();
    if issues > MOST_ISSUES_LISTED {
        let mut kept = 0;
        lines.retain(|line| match line {
            Line::Issue(_) => {
                kept += 1;
                kept <= MOST_ISSUES_LISTED
            }
            Line::Unlisted(_) => kept < MOST_ISSUES_LISTED,
        });
        lines.push(Line::Unlisted(format!(
            "- and {} more open issues under {epic} that this list leaves out",
            issues - MOST_ISSUES_LISTED
        )));
    }
    let lines: Vec<String> = lines
        .into_iter()
        .map(|line| match line {
            Line::Issue(text) | Line::Unlisted(text) => text,
        })
        .collect();
    // The last sentence is the exception `docs/standards/agent-prompts.md` records for a goal
    // session's prompt.
    [
        format!(
            "Goal: {epic}, with {} that hub can see.",
            steps_left_note(goal.steps_left())
        ),
        format!(
            "Its open issues, in the order the tracker shows them:\n{}",
            lines.join("\n")
        ),
        format!(
            "A step, an open issue with no open children, is ready when nothing open blocks it or any \
             issue between it and {epic}, nor, when hub can't see {epic}'s parent, {epic} itself or \
             any open issue above it but the top one. The user starts each step hub lists with `i` \
             on its row in hub."
        ),
    ]
    .join("\n\n")
}

/// The lines for `open`'s children, each child's own children indented under it, `depth` levels
/// in, and a line for the open children hub doesn't list.
fn listed(open: &OpenIssue, depth: usize) -> Vec<Line> {
    let indent = "  ".repeat(depth);
    let mut lines: Vec<Line> = open
        .children
        .iter()
        .flat_map(|child| {
            let issue = &child.issue;
            match (child.children.is_empty(), child.unread_children) {
                (true, 0) => vec![Line::Issue(format!(
                    "{indent}- {issue}: {}",
                    match child.readiness {
                        Readiness::Ready => "ready",
                        Readiness::Blocked => "blocked",
                    }
                ))],
                (true, unread) => vec![Line::Issue(format!(
                    "{indent}- {issue}, whose {} hub doesn't list",
                    open_children(unread, "")
                ))],
                (false, _) => std::iter::once(Line::Issue(format!(
                    "{indent}- {issue}, whose open children are:"
                )))
                .chain(listed(child, depth + 1))
                .collect(),
            }
        })
        .collect();
    if open.unread_children > 0 && !open.children.is_empty() {
        lines.push(Line::Unlisted(format!(
            "{indent}- and {} that hub doesn't list",
            open_children(open.unread_children, "more ")
        )));
    }
    lines
}

/// `count` open children, with `more` before "open", such as "2 more open children".
fn open_children(count: u32, more: &str) -> String {
    match count {
        1 => format!("1 {more}open child"),
        count => format!("{count} {more}open children"),
    }
}

#[cfg(test)]
mod tests {
    use domain::goals::{IssueRef, OpenIssue, Readiness};

    use super::config;

    fn hub(number: u64) -> IssueRef {
        IssueRef::GitHub {
            repo: domain::RepoSlug::new("ooloth", "hub"),
            number,
        }
    }

    fn open(number: u64, readiness: Readiness, children: Vec<OpenIssue>) -> OpenIssue {
        OpenIssue {
            issue: hub(number),
            readiness,
            children,
            unread_children: 0,
        }
    }

    fn unread(open: OpenIssue, unread_children: u32) -> OpenIssue {
        OpenIssue {
            unread_children,
            ..open
        }
    }

    /// #327 with a ready issue, a blocked one, a task whose two subtasks hub lists, a task one of
    /// whose children hub lists and one it doesn't, a task whose two open children hub doesn't
    /// list, and one more open child of its own that hub doesn't list.
    fn a_goal_of_every_shape() -> OpenIssue {
        let ready = Readiness::Ready;
        unread(
            open(
                327,
                ready,
                vec![
                    open(361, ready, vec![]),
                    open(366, Readiness::Blocked, vec![]),
                    open(
                        400,
                        ready,
                        vec![open(402, ready, vec![]), open(401, ready, vec![])],
                    ),
                    unread(open(405, ready, vec![open(406, ready, vec![])]), 1),
                    unread(open(410, ready, vec![]), 2),
                ],
            ),
            1,
        )
    }

    #[test]
    fn a_goal_sessions_system_prompt_lists_the_goal_hub_built() {
        assert_eq!(
            config(&a_goal_of_every_shape()).system_prompt,
            "\
Goal: ooloth/hub#327, with 5 steps left that hub can see.

Its open issues, in the order the tracker shows them:
- ooloth/hub#361: ready
- ooloth/hub#366: blocked
- ooloth/hub#400, whose open children are:
  - ooloth/hub#402: ready
  - ooloth/hub#401: ready
- ooloth/hub#405, whose open children are:
  - ooloth/hub#406: ready
  - and 1 more open child that hub doesn't list
- ooloth/hub#410, whose 2 open children hub doesn't list
- and 1 more open child that hub doesn't list

A step, an open issue with no open children, is ready when nothing open blocks it or any issue \
between it and ooloth/hub#327, nor, when hub can't see ooloth/hub#327's parent, ooloth/hub#327 \
itself or any open issue above it but the top one. The user starts each step hub lists with `i` \
on its row in hub."
        );
    }

    #[test]
    fn a_goal_too_large_to_list_says_how_many_issues_it_leaves_out() {
        let children = (1..=250)
            .map(|number| open(1000 + number, Readiness::Ready, vec![]))
            .collect();
        let prompt = config(&open(327, Readiness::Ready, children)).system_prompt;
        let listed = prompt
            .lines()
            .filter(|line| line.ends_with(": ready"))
            .count();
        assert_eq!(listed, 200, "{prompt}");
        assert!(prompt.contains("ooloth/hub#1200: ready"), "{prompt}");
        assert!(!prompt.contains("ooloth/hub#1201"), "{prompt}");
        assert!(
            prompt.contains(
                "- and 50 more open issues under ooloth/hub#327 that this list leaves out"
            ),
            "{prompt}"
        );
    }

    #[test]
    fn a_goal_session_runs_prioritize_on_its_epic() {
        assert_eq!(
            config(&a_goal_of_every_shape()).prompt.render(None),
            "/prioritize ooloth/hub#327"
        );
    }
}
