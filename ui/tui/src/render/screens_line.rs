//! The line at the top that names the screens and marks the one showing.

use ratatui::{
    layout::Rect,
    style::{Modifier, Style},
    text::{Line, Span},
};

use super::{dim, FOCUS_COLOR};
use crate::state::NumberedScreen;

pub(crate) fn render_screens_line(frame: &mut ratatui::Frame, showing: NumberedScreen, area: Rect) {
    let spans: Vec<Span> = NumberedScreen::ALL
        .into_iter()
        .map(|screen| {
            let style = if screen == showing {
                Style::default()
                    .fg(FOCUS_COLOR)
                    .add_modifier(Modifier::BOLD | Modifier::UNDERLINED)
            } else {
                dim()
            };
            Span::styled(format!("{} {}", screen.key(), screen.name()), style)
        })
        .flat_map(|screen| [Span::raw("  "), screen])
        .collect();
    frame.render_widget(Line::from(spans), area);
}
