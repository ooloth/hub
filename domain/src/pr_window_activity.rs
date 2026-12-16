//! What a window hub opens on a pull request does there.

use crate::ReviewSkill;

/// What a window on a pull request is for.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PrWindowActivity {
    /// A Claude session with no skill, opened ready for a question.
    Investigate,
    /// A Claude session running one review skill.
    Review(ReviewSkill),
    /// lazygit in the pull request's worktree.
    Lazygit,
    /// neovim's Octo on the pull request.
    Octo,
    /// The pull request's diff.
    Diff,
}

impl PrWindowActivity {
    /// The sessions on a pull request that `s` brings into view, in the order it looks for them:
    /// the review hub starts on its own first, since that is the one a row's status is about, then
    /// the other reviews, then an investigation.
    pub const SESSIONS_TO_SHOW: [Self; 4] = [
        Self::Review(ReviewSkill::ReviewCode),
        Self::Review(ReviewSkill::ReviewPrCommentsConverge),
        Self::Review(ReviewSkill::ReviewConverge),
        Self::Investigate,
    ];

    /// The kind segment of the tmux name.
    ///
    /// An investigation and a review open separate windows, so a review starts while an
    /// investigation is open and neither is read as the other's session. Every review skill shares
    /// `review`; Rex tells them apart through [`Self::label`].
    #[must_use]
    pub(crate) const fn tmux_kind(self) -> &'static str {
        match self {
            Self::Investigate => "pr",
            Self::Review(_) => "review",
            Self::Lazygit => "git",
            Self::Octo => "octo",
            Self::Diff => "diff",
        }
    }

    /// The activity a Rex label ends in.
    #[must_use]
    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Investigate => "investigate",
            Self::Review(skill) => skill.name(),
            Self::Lazygit => "lazygit",
            Self::Octo => "octo",
            Self::Diff => "diff",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::PrWindowActivity;
    use crate::ReviewSkill;

    #[test]
    fn s_looks_for_the_automatic_review_first_and_an_investigation_last() {
        assert_eq!(
            PrWindowActivity::SESSIONS_TO_SHOW,
            [
                PrWindowActivity::Review(ReviewSkill::ReviewCode),
                PrWindowActivity::Review(ReviewSkill::ReviewPrCommentsConverge),
                PrWindowActivity::Review(ReviewSkill::ReviewConverge),
                PrWindowActivity::Investigate,
            ]
        );
    }
}
