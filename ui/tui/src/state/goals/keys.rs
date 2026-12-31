//! The keys that act on goals and tickets.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use super::view::{GoalsView, Move};

/// What a key asks of the Goals screen.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum GoalsAction {
    Move(Move),
    /// Open the selected goal.
    Open,
    /// Go back from an opened goal to the list.
    Back,
    /// Start a session on the selected goal or ticket.
    Investigate,
    /// Open the selected goal's or ticket's page.
    OpenUrl,
}

/// One row of the keys that act on goals.
#[derive(Debug)]
pub(crate) struct GoalsKey {
    pressed: &'static [Pressed],
    works: Works,
    /// What the status bar offers it for. `None` for a key it doesn't offer, and for `i` and `o`,
    /// whose offer depends on the row, so the status bar works it out.
    pub(crate) hint: Option<&'static str>,
    pub(crate) action: GoalsAction,
    /// The keys as the help writes them.
    pub(crate) keys: &'static str,
    /// What they do, as the help says it.
    pub(crate) help: &'static str,
}

/// Where on the Goals screen a key does something.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Works {
    Everywhere,
    /// In the list, with a goal selected.
    InTheList,
    InAnOpenedGoal,
}

impl GoalsKey {
    /// Whether it does something in `view`.
    pub(crate) const fn works_in(&self, view: &GoalsView) -> bool {
        match (self.works, view) {
            (Works::Everywhere, _)
            | (
                Works::InTheList,
                GoalsView::EveryGoal {
                    selected_goal: Some(_),
                },
            )
            | (Works::InAnOpenedGoal, GoalsView::OneGoal { .. }) => true,
            (Works::InTheList, _) | (Works::InAnOpenedGoal, GoalsView::EveryGoal { .. }) => false,
        }
    }
}

/// A key press the Goals screen knows.
#[derive(Clone, Copy, Debug)]
enum Pressed {
    Key(KeyCode),
    Ctrl(char),
    /// The key twice.
    Twice(char),
}

/// Every key that acts on goals. The handler, the status bar and the help all read it.
pub(crate) const GOALS_KEYS: &[GoalsKey] = &[
    GoalsKey {
        pressed: &[Pressed::Key(KeyCode::Up), Pressed::Key(KeyCode::Char('k'))],
        works: Works::Everywhere,
        hint: None,
        action: GoalsAction::Move(Move::Up),
        keys: "k / ↑",
        help: "up",
    },
    GoalsKey {
        pressed: &[
            Pressed::Key(KeyCode::Down),
            Pressed::Key(KeyCode::Char('j')),
        ],
        works: Works::Everywhere,
        hint: None,
        action: GoalsAction::Move(Move::Down),
        keys: "j / ↓",
        help: "down",
    },
    GoalsKey {
        pressed: &[Pressed::Twice('g')],
        works: Works::Everywhere,
        hint: None,
        action: GoalsAction::Move(Move::Top),
        keys: "gg",
        help: "go to top",
    },
    GoalsKey {
        pressed: &[Pressed::Key(KeyCode::Char('G'))],
        works: Works::Everywhere,
        hint: None,
        action: GoalsAction::Move(Move::Bottom),
        keys: "G",
        help: "go to bottom",
    },
    GoalsKey {
        pressed: &[Pressed::Ctrl('u')],
        works: Works::Everywhere,
        hint: None,
        action: GoalsAction::Move(Move::PageUp),
        keys: "Ctrl-u",
        help: "page up",
    },
    GoalsKey {
        pressed: &[Pressed::Ctrl('d')],
        works: Works::Everywhere,
        hint: None,
        action: GoalsAction::Move(Move::PageDown),
        keys: "Ctrl-d",
        help: "page down",
    },
    GoalsKey {
        pressed: &[Pressed::Key(KeyCode::Enter)],
        works: Works::InTheList,
        hint: Some("tickets"),
        action: GoalsAction::Open,
        keys: "↩",
        help: "open a goal to see its tickets",
    },
    GoalsKey {
        pressed: &[Pressed::Key(KeyCode::Esc)],
        works: Works::InAnOpenedGoal,
        hint: Some("back"),
        action: GoalsAction::Back,
        keys: "Esc",
        help: "back to the list of goals",
    },
    GoalsKey {
        pressed: &[Pressed::Key(KeyCode::Char('i'))],
        works: Works::Everywhere,
        hint: None,
        action: GoalsAction::Investigate,
        keys: "i",
        help: "recommend a goal's next step; investigate a ticket",
    },
    GoalsKey {
        pressed: &[Pressed::Key(KeyCode::Char('o'))],
        works: Works::Everywhere,
        hint: None,
        action: GoalsAction::OpenUrl,
        keys: "o",
        help: "open in browser",
    },
];

/// What a key press means on the Goals screen.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum GoalsKeyPress {
    Action(GoalsAction),
    /// The first press of a key that acts when pressed twice.
    FirstOfTwo,
    Unknown,
}

/// What `key` means in `view`, given whether the key before it was a first `g`.
pub(crate) fn goals_key(key: KeyEvent, view: &GoalsView, after_g: bool) -> GoalsKeyPress {
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    for row in GOALS_KEYS.iter().filter(|row| row.works_in(view)) {
        for pressed in row.pressed {
            match *pressed {
                Pressed::Key(code) if code == key.code && !ctrl => {
                    return GoalsKeyPress::Action(row.action)
                }
                Pressed::Ctrl(c) if key.code == KeyCode::Char(c) && ctrl => {
                    return GoalsKeyPress::Action(row.action)
                }
                Pressed::Twice(c) if key.code == KeyCode::Char(c) && !ctrl => {
                    return if after_g {
                        GoalsKeyPress::Action(row.action)
                    } else {
                        GoalsKeyPress::FirstOfTwo
                    }
                }
                Pressed::Key(_) | Pressed::Ctrl(_) | Pressed::Twice(_) => {}
            }
        }
    }
    GoalsKeyPress::Unknown
}
