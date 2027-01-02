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

#[cfg(test)]
mod tests {
    use ratatui::{backend::TestBackend, Terminal};
    use rstest::rstest;

    use super::*;

    #[rstest]
    #[case(NumberedScreen::Goals, "2 Goals")]
    #[case(NumberedScreen::Signals, "4 Signals")]
    fn only_the_screen_showing_is_marked(#[case] showing: NumberedScreen, #[case] marked: &str) {
        let mut terminal = Terminal::new(TestBackend::new(40, 1)).unwrap();
        let _ = terminal
            .draw(|frame| render_screens_line(frame, showing, frame.area()))
            .unwrap();
        let underlined: String = terminal
            .backend()
            .buffer()
            .content
            .iter()
            .filter(|cell| cell.modifier.contains(Modifier::UNDERLINED))
            .map(ratatui::buffer::Cell::symbol)
            .collect();
        assert_eq!(underlined, marked);
    }
}
