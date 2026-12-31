//! The screens the number keys show.

/// A screen with a number key of its own.
///
/// The top line, the key handler and the help all read [`Self::ALL`], so a screen added here is in
/// every one of them.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum NumberedScreen {
    /// The epics `hub.toml` lists as goals, and their tickets.
    Goals,
    /// Every signal, ranked.
    #[default]
    Signals,
}

impl NumberedScreen {
    /// Every screen, in the order of its key.
    pub(crate) const ALL: [Self; 2] = [Self::Goals, Self::Signals];

    /// The key that shows it. `1` and `3` are kept for the Today and Loops screens.
    pub(crate) const fn key(self) -> char {
        match self {
            Self::Goals => '2',
            Self::Signals => '4',
        }
    }

    pub(crate) const fn name(self) -> &'static str {
        match self {
            Self::Goals => "Goals",
            Self::Signals => "Signals",
        }
    }

    /// The screen `key` shows, if any.
    pub(crate) fn for_key(key: char) -> Option<Self> {
        Self::ALL.into_iter().find(|screen| screen.key() == key)
    }
}
