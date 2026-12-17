//! Windows a key is opening, off the loop (#446).

use std::collections::BTreeSet;

/// What became of a launch a key started, reported back to the loop.
#[derive(Debug)]
pub(crate) struct KeyLaunchReport {
    /// The label of the window it opened, or would have.
    pub(crate) label: String,
    /// What the status bar says about it, or `None` when the window in view says it already.
    pub(crate) notice: Option<String>,
}

/// Whether a key may start opening the window labelled `label`.
#[derive(Debug, Eq, PartialEq)]
pub(crate) enum KeyLaunchStart {
    /// Nothing is opening it: start.
    Start,
    /// A launch is already opening it, so a second would find it vacant and open it twice.
    AlreadyOpening,
}

/// Whether a key may start opening `label`, given the windows already `opening`.
pub(crate) fn key_launch_start(opening: &BTreeSet<String>, label: &str) -> KeyLaunchStart {
    if opening.contains(label) {
        KeyLaunchStart::AlreadyOpening
    } else {
        KeyLaunchStart::Start
    }
}

/// What the status bar says while `label` opens.
pub(crate) fn opening_notice(label: &str) -> String {
    format!("opening {label}…")
}

/// What the status bar says when a key asks to open `label` again while it opens.
pub(crate) fn already_opening_notice(label: &str) -> String {
    format!("already opening {label}")
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::{key_launch_start, KeyLaunchStart};

    #[rstest::rstest]
    #[case::nothing_opening(&[], KeyLaunchStart::Start)]
    #[case::another_window_opening(&["hub#13: investigate"], KeyLaunchStart::Start)]
    #[case::this_window_opening(&["hub#12: investigate"], KeyLaunchStart::AlreadyOpening)]
    fn a_key_starts_a_window_only_while_nothing_opens_it(
        #[case] opening: &[&str],
        #[case] expected: KeyLaunchStart,
    ) {
        let opening: BTreeSet<String> = opening.iter().map(|label| (*label).to_string()).collect();
        assert_eq!(key_launch_start(&opening, "hub#12: investigate"), expected);
    }
}
