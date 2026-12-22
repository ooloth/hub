use std::fmt;

/// What one check of a worktree found.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Check {
    /// It ran and found nothing.
    Clear,
    /// It ran and found something.
    Found,
    /// It could not run, with why, so what it would have found is unknown.
    CannotTell(String),
}

/// What hub checked about a worktree before removing it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WorktreeEvidence {
    /// Whether it holds a change git has not committed, an untracked file included.
    pub uncommitted: Check,
    /// Whether it holds a commit no remote holds.
    pub unpushed: Check,
    /// Whether a process is working inside it, such as an agent session still running there.
    pub in_use: Check,
}

/// Whether hub removes a worktree, and if not, why.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum KeepOrRemove {
    /// Nothing git counts as uncommitted or unpushed is in it, and nothing runs in it. Files git
    /// ignores are not checked.
    Remove,
    /// It stays, for this reason.
    Keep(WhyKept),
}

/// Why hub keeps a worktree.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum WhyKept {
    /// It holds a change git has not committed.
    Uncommitted,
    /// It holds a commit no remote holds.
    Unpushed,
    /// A process is working inside it.
    InUse,
    /// A check could not run, with why.
    CannotTell(String),
    /// Every check came back clear, but git would not remove it, such as a locked worktree or one
    /// with submodules, with git's reason.
    GitRefused(String),
}

impl fmt::Display for WhyKept {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Uncommitted => write!(f, "it holds changes that are not committed"),
            Self::Unpushed => write!(f, "it holds commits that are not pushed"),
            Self::InUse => write!(f, "a process is still working in it"),
            Self::CannotTell(reason) => write!(f, "hub could not tell what it holds: {reason}"),
            Self::GitRefused(reason) => write!(f, "git would not remove it: {reason}"),
        }
    }
}

/// Whether hub removes a worktree, given what its checks found
/// (`docs/invariants/a-worktree-is-kept-while-it-holds-work-or-a-session.md`).
#[must_use]
pub fn keep_or_remove(evidence: &WorktreeEvidence) -> KeepOrRemove {
    let checks = [
        (&evidence.uncommitted, WhyKept::Uncommitted),
        (&evidence.unpushed, WhyKept::Unpushed),
        (&evidence.in_use, WhyKept::InUse),
    ];
    // Work that was found is the reason to give, ahead of a check that could not run.
    if let Some((_, why)) = checks.iter().find(|(check, _)| **check == Check::Found) {
        return KeepOrRemove::Keep(why.clone());
    }
    for (check, _) in &checks {
        if let Check::CannotTell(reason) = check {
            return KeepOrRemove::Keep(WhyKept::CannotTell(reason.clone()));
        }
    }
    KeepOrRemove::Remove
}

/// Whether commits no remote holds are the only reason [`keep_or_remove`] would keep a worktree.
///
/// That is so when unpushed work was found and the other checks ran and found nothing. Only then
/// can a further look at what origin holds, such as a merged pull request's final head, change the
/// verdict, so only then is that look worth its fetch.
#[must_use]
pub fn only_unpushed_keeps(evidence: &WorktreeEvidence) -> bool {
    evidence.unpushed == Check::Found
        && evidence.uncommitted == Check::Clear
        && evidence.in_use == Check::Clear
}

#[cfg(test)]
mod tests {
    use rstest::rstest;

    use super::{
        keep_or_remove, only_unpushed_keeps, Check, KeepOrRemove, WhyKept, WorktreeEvidence,
    };

    fn cannot(reason: &str) -> Check {
        Check::CannotTell(reason.to_string())
    }

    #[rstest]
    #[case::nothing_in_it(Check::Clear, Check::Clear, Check::Clear, KeepOrRemove::Remove)]
    #[case::uncommitted(
        Check::Found,
        Check::Clear,
        Check::Clear,
        KeepOrRemove::Keep(WhyKept::Uncommitted)
    )]
    #[case::unpushed(
        Check::Clear,
        Check::Found,
        Check::Clear,
        KeepOrRemove::Keep(WhyKept::Unpushed)
    )]
    #[case::in_use(
        Check::Clear,
        Check::Clear,
        Check::Found,
        KeepOrRemove::Keep(WhyKept::InUse)
    )]
    #[case::status_failed(cannot("git status failed"), Check::Clear, Check::Clear, KeepOrRemove::Keep(WhyKept::CannotTell("git status failed".to_string())))]
    #[case::rev_list_failed(Check::Clear, cannot("git rev-list failed"), Check::Clear, KeepOrRemove::Keep(WhyKept::CannotTell("git rev-list failed".to_string())))]
    #[case::processes_unlisted(Check::Clear, Check::Clear, cannot("lsof failed"), KeepOrRemove::Keep(WhyKept::CannotTell("lsof failed".to_string())))]
    #[case::work_found_outranks_a_failed_check(
        Check::Found,
        Check::Clear,
        cannot("lsof failed"),
        KeepOrRemove::Keep(WhyKept::Uncommitted)
    )]
    fn a_worktree_is_removed_only_when_every_check_ran_and_found_nothing(
        #[case] uncommitted: Check,
        #[case] unpushed: Check,
        #[case] in_use: Check,
        #[case] expected: KeepOrRemove,
    ) {
        let evidence = WorktreeEvidence {
            uncommitted,
            unpushed,
            in_use,
        };
        assert_eq!(keep_or_remove(&evidence), expected);
    }

    #[rstest]
    #[case::only_unpushed(Check::Clear, Check::Found, Check::Clear, true)]
    #[case::nothing_found(Check::Clear, Check::Clear, Check::Clear, false)]
    #[case::unpushed_could_not_be_checked(Check::Clear, cannot("rev-list"), Check::Clear, false)]
    #[case::uncommitted_too(Check::Found, Check::Found, Check::Clear, false)]
    #[case::in_use_too(Check::Clear, Check::Found, Check::Found, false)]
    #[case::status_failed(cannot("status"), Check::Found, Check::Clear, false)]
    #[case::processes_unlisted(Check::Clear, Check::Found, cannot("lsof"), false)]
    #[case::only_uncommitted(Check::Found, Check::Clear, Check::Clear, false)]
    fn only_unpushed_commits_found_beside_clear_checks_leave_the_verdict_to_what_origin_holds(
        #[case] uncommitted: Check,
        #[case] unpushed: Check,
        #[case] in_use: Check,
        #[case] expected: bool,
    ) {
        let evidence = WorktreeEvidence {
            uncommitted,
            unpushed,
            in_use,
        };
        assert_eq!(only_unpushed_keeps(&evidence), expected);
    }
}
