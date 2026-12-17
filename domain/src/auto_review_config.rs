//! Where and how many review sessions hub starts on its own, and whether this process starts any
//! (decision 036).

use std::collections::BTreeSet;
use std::num::NonZeroU8;

use crate::profile::Profile;
use crate::RepoSlug;

/// How many automatic review sessions may be open at once, from `[prs] auto_review_max_sessions`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AutoReviewMaxSessions(NonZeroU8);

impl AutoReviewMaxSessions {
    /// The limit `hub.toml` gives, or why it cannot be one: it is at least 1 and at most 255.
    ///
    /// # Errors
    /// Returns why `raw` is not a limit.
    pub fn parse(raw: u64) -> Result<Self, String> {
        match u8::try_from(raw).ok().and_then(NonZeroU8::new) {
            Some(limit) => Ok(Self(limit)),
            None => Err(format!("must be from 1 to 255, got {raw}")),
        }
    }

    /// The limit as a count.
    #[must_use]
    pub const fn get(self) -> usize {
        self.0.get() as usize
    }
}

impl Default for AutoReviewMaxSessions {
    /// 3, the limit decision 036 sets.
    fn default() -> Self {
        Self(NonZeroU8::MIN.saturating_add(2))
    }
}

/// Where hub starts review sessions on its own, and how many may be open at once.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct AutoReviewRules {
    repos: BTreeSet<RepoSlug>,
    max_sessions: AutoReviewMaxSessions,
}

impl AutoReviewRules {
    /// Automatic reviews in `repos`, with at most `max_sessions` open at once.
    #[must_use]
    pub const fn new(repos: BTreeSet<RepoSlug>, max_sessions: AutoReviewMaxSessions) -> Self {
        Self {
            repos,
            max_sessions,
        }
    }

    /// Whether any repository has automatic reviews on.
    #[must_use]
    pub fn is_on_anywhere(&self) -> bool {
        !self.repos.is_empty()
    }

    /// Whether `repo` has automatic reviews on.
    #[must_use]
    pub fn covers(&self, repo: &RepoSlug) -> bool {
        self.repos.contains(repo)
    }

    /// How many automatic review sessions may be open at once.
    #[must_use]
    pub const fn max_sessions(&self) -> AutoReviewMaxSessions {
        self.max_sessions
    }
}

/// Whether this process starts review sessions on its own at all.
///
/// The `default` profile does. The `dev` profile, which every `just` recipe uses, does only with
/// `HUB_AUTO_REVIEW=1`, so a `just tui` beside the installed hub does not start a second session
/// for the same request. `HUB_AUTO_REVIEW=0` turns them off on either profile.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum AutoReviewSwitch {
    /// This process starts them.
    Enabled,
    /// A development TUI not asked to.
    #[default]
    DevProfile,
    /// `HUB_AUTO_REVIEW=0`, on either profile.
    TurnedOff,
}

impl AutoReviewSwitch {
    /// The switch for `profile`, given `HUB_AUTO_REVIEW`'s value, or why that value is not one hub
    /// reads: only unset, `0` and `1` are.
    ///
    /// # Errors
    /// Returns why `hub_auto_review` is not unset, `0` or `1`.
    pub fn parse(profile: Profile, hub_auto_review: Option<&str>) -> Result<Self, String> {
        match (profile, hub_auto_review) {
            (_, Some("1")) | (Profile::Default, None) => Ok(Self::Enabled),
            (_, Some("0")) => Ok(Self::TurnedOff),
            (Profile::Dev, None) => Ok(Self::DevProfile),
            (_, Some(other)) => Err(format!("must be unset, 0 or 1, got {other:?}")),
        }
    }
}

/// Everything automatic reviews are configured by: whether this process starts any, where, and
/// how many at once.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct AutoReviewConfig {
    /// Whether this process starts any.
    pub switch: AutoReviewSwitch,
    /// Where, and how many at once.
    pub rules: AutoReviewRules,
}

#[cfg(test)]
mod tests {
    use super::{AutoReviewMaxSessions, AutoReviewRules, AutoReviewSwitch};
    use crate::profile::Profile;
    use rstest::rstest;

    #[rstest]
    #[case::the_installed_hub(Profile::Default, None, Ok(AutoReviewSwitch::Enabled))]
    #[case::the_installed_hub_asked_to(Profile::Default, Some("1"), Ok(AutoReviewSwitch::Enabled))]
    #[case::a_development_tui(Profile::Dev, None, Ok(AutoReviewSwitch::DevProfile))]
    #[case::a_development_tui_asked_to(Profile::Dev, Some("1"), Ok(AutoReviewSwitch::Enabled))]
    #[case::the_installed_hub_turned_off(
        Profile::Default,
        Some("0"),
        Ok(AutoReviewSwitch::TurnedOff)
    )]
    #[case::a_development_tui_turned_off(Profile::Dev, Some("0"), Ok(AutoReviewSwitch::TurnedOff))]
    #[case::another_value(Profile::Dev, Some("yes"), Err("must be unset, 0 or 1, got \"yes\"".to_string()))]
    #[case::empty(Profile::Dev, Some(""), Err("must be unset, 0 or 1, got \"\"".to_string()))]
    fn hub_auto_review_accepts_unset_0_and_1_and_refuses_anything_else(
        #[case] profile: Profile,
        #[case] raw: Option<&str>,
        #[case] expected: Result<AutoReviewSwitch, String>,
    ) {
        assert_eq!(AutoReviewSwitch::parse(profile, raw), expected);
    }

    /// A repository `hub.toml` opts in under one casing gets automatic reviews when GitHub lists
    /// its pull requests under another.
    #[test]
    fn automatic_reviews_cover_a_repository_whatever_case_either_spells_it_in() {
        let rules = AutoReviewRules::new(
            std::collections::BTreeSet::from(["Ooloth/Hub".parse().unwrap()]),
            AutoReviewMaxSessions::parse(3).unwrap(),
        );
        assert!(rules.covers(&"ooloth/hub".parse().unwrap()));
        assert!(!rules.covers(&"ooloth/hubs".parse().unwrap()));
    }
}
