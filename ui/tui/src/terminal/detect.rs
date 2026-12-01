//! Which terminal the TUI is running in.

use anyhow::{anyhow, bail, Result};
use domain::RexPane;

/// The terminal hub opens its windows in.
///
/// Rex is a GUI terminal, so it is normally the outermost layer: tmux started in
/// a Rex pane inherits `REX_BLOCK`, and the windows on screen are tmux's. That
/// is why `TMUX` decides first. A Rex server started from inside tmux would
/// break this, as decision 029's Risk says.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) enum Terminal {
    /// A tmux session, addressed through the `TMUX` socket tmux set.
    Tmux,
    /// Rex, where each window is a tab, opened in the session that holds the
    /// TUI's pane (decision 035).
    Rex(RexPane),
}

impl Terminal {
    /// Chooses the terminal from the values of `TMUX` and `REX_BLOCK`. Each counts
    /// only when it is set and not empty.
    ///
    /// `purpose` names what the caller was trying to do, so the error stays
    /// actionable: "opening lazygit requires a tmux session or a Rex terminal"
    /// tells the user more than "no terminal" alone.
    ///
    /// # Errors
    /// Returns an error naming both terminals when neither is present, and one
    /// naming `REX_BLOCK` when it holds something other than a pane id.
    pub(super) fn detect(
        tmux: Option<&str>,
        rex_block: Option<&str>,
        purpose: &str,
    ) -> Result<Self> {
        // tmux never sets `TMUX` empty, so an empty one was cleared by hand.
        if tmux.is_some_and(|value| !value.is_empty()) {
            return Ok(Self::Tmux);
        }
        match rex_block {
            Some(block) if !block.is_empty() => RexPane::parse(block)
                .map(Self::Rex)
                .map_err(|reason| anyhow!("REX_BLOCK holds no Rex pane, so {purpose} can't find the TUI's session: {reason}")),
            _ => {
                bail!("not in tmux or Rex; {purpose} requires a tmux session or a Rex terminal")
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Terminal;
    use domain::RexPane;
    use rstest::rstest;

    const BLOCK: &str = "block:01a1947a-6cfa-7213-a3ee-008e1e8db22b";

    /// tmux running in a Rex pane inherits `REX_BLOCK`, and the windows the
    /// user can see are tmux's.
    #[rstest]
    #[case(Some("/private/tmp/tmux-501/default,1234,0"), None)]
    #[case(Some("/private/tmp/tmux-501/default,1234,0"), Some(BLOCK))]
    #[case(Some("/private/tmp/tmux-501/default,1234,0"), Some("not a pane"))]
    fn tmux_is_chosen_whenever_tmux_is_present(
        #[case] tmux: Option<&str>,
        #[case] rex_block: Option<&str>,
    ) {
        assert_eq!(
            Terminal::detect(tmux, rex_block, "investigation").unwrap(),
            Terminal::Tmux
        );
    }

    /// tmux never sets `TMUX` empty, so an empty one was cleared by hand and does not mean tmux.
    #[rstest]
    #[case::absent(None)]
    #[case::empty(Some(""))]
    fn rex_is_chosen_from_the_pane_when_tmux_is_absent(#[case] tmux: Option<&str>) {
        assert_eq!(
            Terminal::detect(tmux, Some(BLOCK), "investigation").unwrap(),
            Terminal::Rex(RexPane::parse(BLOCK).unwrap())
        );
    }

    #[rstest]
    #[case(None, None)]
    #[case(None, Some(""))]
    #[case(Some(""), None)]
    #[case(Some(""), Some(""))]
    fn without_either_terminal_the_error_names_both_and_the_purpose(
        #[case] tmux: Option<&str>,
        #[case] rex_block: Option<&str>,
    ) {
        let message = Terminal::detect(tmux, rex_block, "opening lazygit")
            .unwrap_err()
            .to_string();
        assert!(message.contains("tmux"), "{message}");
        assert!(message.contains("Rex"), "{message}");
        assert!(message.contains("opening lazygit"), "{message}");
    }

    /// A value that is not a pane id can't lead to a session, so the launch stops and says
    /// which variable held what.
    #[test]
    fn a_rex_block_that_is_not_a_pane_is_an_error_naming_it() {
        let message = format!(
            "{:#}",
            Terminal::detect(None, Some("session:01a1"), "investigation").unwrap_err()
        );
        assert!(message.contains("REX_BLOCK"), "{message}");
        assert!(message.contains("session:01a1"), "{message}");
    }
}
