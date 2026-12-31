use ratatui::{
    layout::Rect,
    style::{Color, Style},
    text::Span,
};

use super::stance_color;
use crate::display::InlineSegment;
use crate::state::goals_view::GOALS_KEYS;
use crate::state::NumberedScreen;

pub(crate) const fn urgency_color(u: domain::Urgency) -> Color {
    match u {
        domain::Urgency::Critical => Color::Red,
        domain::Urgency::High => Color::Yellow,
        domain::Urgency::Medium => Color::Cyan,
        domain::Urgency::Low => Color::Blue,
    }
}

pub(crate) fn urgency_style(u: domain::Urgency) -> Style {
    Style::default().fg(urgency_color(u))
}

pub(crate) fn bullet_span(color: Color) -> Span<'static> {
    Span::styled(" · ", Style::default().fg(color))
}

/// Draws hints as `key label · key label`, each key in `key_style` and
/// everything else dim.
pub(crate) fn hint_spans(
    hints: &[super::status_bar::KeyHint],
    key_style: Style,
) -> Vec<Span<'static>> {
    hints
        .iter()
        .enumerate()
        .flat_map(|(index, hint)| {
            let separator = (index > 0).then(|| Span::styled(" · ", super::dim()));
            separator.into_iter().chain([
                Span::styled(hint.key.clone(), key_style),
                Span::styled(format!(" {}", hint.label), super::dim()),
            ])
        })
        .collect()
}

/// How many characters `segments` take once joined by ` · `.
pub(crate) fn inline_segment_chars(segments: &[InlineSegment]) -> usize {
    segments
        .iter()
        .flat_map(|segment| &segment.pieces)
        .map(|piece| piece.text.chars().count())
        .sum::<usize>()
        + segments.len().saturating_sub(1) * 3
}

/// Draws as much of `segments` as `chars` holds, joined by ` · `: a whole ` · ` in `bullet_color`,
/// a piece with a reviewer's stance in that stance's colour, and everything else in `style`.
#[allow(clippy::indexing_slicing)] // bounds maintained: pos < chars.len() at each use site
pub(crate) fn push_inline_segments(
    spans: &mut Vec<Span<'static>>,
    segments: &[InlineSegment],
    chars: &[char],
    style: Style,
    bullet_color: Color,
) {
    let mut pos = 0;
    for (i, segment) in segments.iter().enumerate() {
        if pos >= chars.len() {
            break;
        }
        if i > 0 {
            let sep_end = (pos + 3).min(chars.len());
            if sep_end - pos == 3 {
                spans.push(bullet_span(bullet_color));
            } else {
                let partial: String = chars[pos..sep_end].iter().collect();
                spans.push(Span::styled(partial, style));
            }
            pos = sep_end;
        }
        for piece in &segment.pieces {
            if pos >= chars.len() {
                break;
            }
            let take = piece.text.chars().count().min(chars.len() - pos);
            if take > 0 {
                let text: String = chars[pos..pos + take].iter().collect();
                let piece_style = match piece.stance {
                    Some(stance) => Style::default().fg(stance_color(stance)),
                    None => style,
                };
                spans.push(Span::styled(text, piece_style));
                pos += take;
            }
        }
    }
}

const KEYBINDS_LIST: &[(&str, &str)] = &[
    ("?", "toggle help"),
    ("k / j", "up / down"),
    ("gg / G", "go to top / bottom"),
    ("Ctrl-u / Ctrl-d", "page up / down"),
    ("h / l", "collapse / expand group; h in a group closes it"),
    ("Enter", "details"),
    (
        "i",
        "investigate; ask about a PR; recommend a goal's next step",
    ),
    ("v", "review a PR"),
    ("s", "show the PR's agent session"),
    ("p / e / O", "filter PRs / Errors / Issues & security"),
    ("o", "open in browser"),
    ("/", "search"),
    ("a / Esc", "clear filter"),
    ("r", "refresh"),
    ("q / Ctrl-C", "quit"),
];

pub(crate) const KEYBINDS_MERGE_CONFIRM: &[(&str, &str)] = &[
    ("Enter", "squash and merge"),
    ("Esc", "cancel"),
    ("Ctrl-C", "quit"),
];

/// The number keys as one row of the help, such as `2 / 4`, on every screen that has them.
fn screens_keybind() -> (String, String) {
    let joined = |each: fn(NumberedScreen) -> String| {
        NumberedScreen::ALL
            .into_iter()
            .map(each)
            .collect::<Vec<_>>()
            .join(" / ")
    };
    (
        joined(|screen| screen.key().to_string()),
        format!("show {}", joined(|screen| screen.name().to_string())),
    )
}

/// The help on Signals.
pub(crate) fn list_keybinds() -> Vec<(String, String)> {
    std::iter::once(screens_keybind())
        .chain(
            KEYBINDS_LIST
                .iter()
                .map(|(keys, does)| ((*keys).to_string(), (*does).to_string())),
        )
        .collect()
}

/// The help on Goals.
pub(crate) fn goals_keybinds() -> Vec<(String, String)> {
    let shared = [
        ("r", "refresh"),
        ("?", "toggle help"),
        ("q / Ctrl-C", "quit"),
    ];
    std::iter::once(screens_keybind())
        .chain(
            GOALS_KEYS
                .iter()
                .map(|row| (row.keys, row.help))
                .chain(shared)
                .map(|(keys, does)| (keys.to_string(), does.to_string())),
        )
        .collect()
}

pub(crate) fn format_keybinds(keybinds: &[(String, String)]) -> String {
    let key_w = keybinds
        .iter()
        .map(|(k, _)| k.chars().count())
        .max()
        .unwrap_or(0);
    keybinds
        .iter()
        .map(|(k, d)| format!("  {k:<key_w$}   {d}"))
        .collect::<Vec<_>>()
        .join("\n")
}

pub(crate) fn clamp_scroll(total: usize, viewport_height: usize, scroll: &mut u16) {
    let max_scroll = u16::try_from(
        total
            .saturating_sub(viewport_height)
            .min(usize::from(u16::MAX)),
    )
    .unwrap_or(u16::MAX);
    *scroll = (*scroll).min(max_scroll);
}

pub(crate) fn popup_area(area: Rect, content_lines: u16, content_width: u16) -> Rect {
    let width = (content_width + 4).min(area.width);
    let height = (content_lines + 2).min(area.height);
    Rect::new(
        area.x + (area.width.saturating_sub(width)) / 2,
        area.y + (area.height.saturating_sub(height)) / 2,
        width,
        height,
    )
}
