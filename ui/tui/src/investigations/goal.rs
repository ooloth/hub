//! The session `i` starts on a goal's row, which recommends the goal's next step.

use domain::goals::{OpenIssue, Readiness};
use domain::InvestigationPrompt;

use super::LaunchConfig;
use crate::display::steps_left_note;

/// The most bytes the goal session's listing of open issues takes before it says how many more
/// there are. The prompt reaches the terminal as one argument, and tmux 3.8a refuses a command
/// over about 16 KB (16,200 bytes accepted, 16,300 refused, measured 2026-12-21), beside the
/// 2.4 KB the rest of the launch command takes. Rex and the operating system allow more, but the
/// prompt is built before the terminal is chosen, and the session reads the goal's issues from
/// the tracker itself.
const MOST_LISTING_BYTES: usize = 10_000;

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
    let lines = listed(goal, 0);
    let issues = lines
        .iter()
        .filter(|line| matches!(line, Line::Issue(_)))
        .count();
    let mut shown = Vec::new();
    let mut bytes = 0;
    let mut issues_shown = 0;
    for line in lines {
        let (text, is_issue) = match line {
            Line::Issue(text) => (text, true),
            Line::Unlisted(text) => (text, false),
        };
        if bytes + text.len() + 1 > MOST_LISTING_BYTES {
            shown.push(match issues - issues_shown {
                0 => "- and more that this list leaves out".to_string(),
                left => {
                    format!("- and {left} more open issues under {epic} that this list leaves out")
                }
            });
            break;
        }
        bytes += text.len() + 1;
        issues_shown += usize::from(is_issue);
        shown.push(text);
    }
    let lines = shown;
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

    /// The listing of a goal of 1,000 open issues in `repo`, and the line saying how many it left
    /// out.
    fn listing_of_a_large_goal(repo: &str) -> (Vec<String>, String) {
        let issue = |number| OpenIssue {
            issue: IssueRef::GitHub {
                repo: domain::RepoSlug::new("ooloth", repo),
                number,
            },
            readiness: Readiness::Ready,
            children: vec![],
            unread_children: 0,
        };
        let goal = OpenIssue {
            children: (1001..=2000).map(issue).collect(),
            ..issue(327)
        };
        let prompt = config(&goal).system_prompt;
        let listed = prompt
            .lines()
            .filter(|line| line.ends_with(": ready"))
            .map(str::to_string)
            .collect();
        let left_out = prompt
            .lines()
            .find(|line| line.contains("that this list leaves out"))
            .unwrap_or_else(|| panic!("no line about what was left out in {prompt}"))
            .to_string();
        (listed, left_out)
    }

    /// Each line of `- ooloth/hub#1001: ready` takes 25 bytes with its newline, so 400 fit.
    #[test]
    fn a_goal_too_large_to_list_lists_what_fits_and_says_how_many_it_leaves_out() {
        let (listed, left_out) = listing_of_a_large_goal("hub");
        assert_eq!(listed.len(), 400);
        assert_eq!(
            listed.last().map(String::as_str),
            Some("- ooloth/hub#1400: ready")
        );
        assert_eq!(
            left_out,
            "- and 600 more open issues under ooloth/hub#327 that this list leaves out"
        );
    }

    /// A repository name GitHub allows, 100 characters long, makes each line about five times
    /// longer, and the listing still stays within its budget.
    #[test]
    fn a_goal_in_a_long_named_repository_stays_within_the_listings_budget() {
        let (listed, left_out) = listing_of_a_large_goal(&"r".repeat(100));
        let bytes: usize = listed.iter().map(|line| line.len() + 1).sum();
        assert!(bytes <= 10_000, "{bytes} bytes listed");
        assert_eq!(
            left_out,
            format!(
                "- and {} more open issues under ooloth/{}#327 that this list leaves out",
                1000 - listed.len(),
                "r".repeat(100)
            )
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
