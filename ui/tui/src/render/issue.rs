use super::FOCUS_COLOR;
use crate::display::format_age_short;
use ratatui::{
    layout::Rect,
    style::{Modifier, Style},
    text::Line,
    widgets::{Block, BorderType, Borders, Paragraph},
};

/// `issue`'s detail, with how many steps its goal has left when it is a goal's epic.
pub(crate) fn render_issue_detail(
    frame: &mut ratatui::Frame,
    issue: &domain::Issue,
    steps_left: Option<u32>,
    scroll: &mut u16,
    area: Rect,
) {
    let inner_width = area.width.saturating_sub(2) as usize; // subtract block borders

    let raw_body = issue
        .body
        .as_deref()
        .filter(|s| !s.is_empty())
        .unwrap_or("(no description)");

    let total_lines =
        super::status_bar::issue_body_line_count(issue.body.as_deref(), inner_width) + 2;
    super::shared::clamp_scroll(total_lines, area.height.saturating_sub(2) as usize, scroll);

    let bold = Style::default().add_modifier(Modifier::BOLD);

    // Top title: title (left) + repo · #number (right)
    let left_title = Line::from(format!(" {} ", issue.title)).style(bold);
    let right_title = Line::from(format!(" {} · #{} ", issue.repo, issue.number))
        .style(bold)
        .right_aligned();

    // Bottom-left title: a goal's steps left, then labels
    let steps = steps_left.map(steps_left_note);
    let notes: Vec<String> = steps
        .into_iter()
        .chain(issue.labels.iter().cloned())
        .collect();
    let bottom_left = if notes.is_empty() {
        None
    } else {
        Some(Line::from(format!(" {} ", notes.join(" · "))).style(bold))
    };

    // Bottom-right title: author + age
    let bottom_right = Line::from(format!(
        " @{} · {} ",
        issue.author,
        format_age_short(issue.age),
    ))
    .style(bold)
    .right_aligned();

    let mut block = Block::default()
        .title(left_title)
        .title(right_title)
        .title_bottom(bottom_right)
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(FOCUS_COLOR));
    if let Some(bt) = bottom_left {
        block = block.title_bottom(bt);
    }

    let mut body = crate::markdown::from_str(raw_body);
    body.lines.insert(0, ratatui::text::Line::from(""));
    body.lines.push(ratatui::text::Line::from(""));

    let paragraph = Paragraph::new(body)
        .block(block)
        .wrap(ratatui::widgets::Wrap { trim: false })
        .scroll((*scroll, 0));

    frame.render_widget(paragraph, area);
}

/// How a goal's detail pane says how many steps are left.
fn steps_left_note(steps: u32) -> String {
    match steps {
        1 => "1 step left".to_string(),
        steps => format!("{steps} steps left"),
    }
}

#[cfg(test)]
mod tests {
    use rstest::rstest;

    #[rstest]
    #[case::none(0, "0 steps left")]
    #[case::one(1, "1 step left")]
    #[case::several(5, "5 steps left")]
    fn a_goal_says_how_many_steps_are_left(#[case] steps: u32, #[case] note: &str) {
        assert_eq!(super::steps_left_note(steps), note);
    }
}
