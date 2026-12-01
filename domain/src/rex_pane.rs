//! The Rex pane the TUI runs in.

/// The id of the Rex pane the TUI runs in, as Rex sets it in `REX_BLOCK`, such as
/// `block:01a1…`.
///
/// `rex block inspect` takes a pane's id and prints the session that holds the pane now. A pane
/// keeps its id when its tab moves to another session, so looking the session up from the pane
/// leads to the session the TUI is in now (decision 035).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RexPane(String);

impl RexPane {
    const PREFIX: &'static str = "block:";

    /// The pane in `raw`, or why it is not a Rex pane id.
    ///
    /// # Errors
    /// Returns why `raw` is not `block:` followed by an id.
    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw.strip_prefix(Self::PREFIX) {
            Some(id) if !id.is_empty() => Ok(Self(raw.to_string())),
            _ => Err(format!(
                "{raw:?} is not a Rex pane id: {} followed by an id",
                Self::PREFIX
            )),
        }
    }

    /// The id as Rex prints and accepts it.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for RexPane {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::RexPane;
    use rstest::rstest;

    #[test]
    fn a_pane_id_rex_sets_is_accepted() {
        let raw = "block:01a1947a-6cfa-7213-a3ee-008e1e8db22b";
        assert_eq!(RexPane::parse(raw).unwrap().as_str(), raw);
    }

    /// A session id would name the right session today and the wrong one after the tab moves, so
    /// hub holds the pane and looks its session up on each launch.
    #[rstest]
    #[case::empty("")]
    #[case::prefix_only("block:")]
    #[case::session("session:01a1947a-6cb7-7a41-8705-cc758ca2c81f")]
    #[case::bare_id("01a1947a-6cfa-7213-a3ee-008e1e8db22b")]
    #[case::leading_dash("-block:x")]
    fn anything_else_is_refused(#[case] raw: &str) {
        let reason = RexPane::parse(raw).unwrap_err();
        assert!(reason.contains("is not a Rex pane id"), "{reason}");
    }
}
