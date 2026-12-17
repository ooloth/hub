use chrono::Duration;
use serde::{Deserialize, Serialize};

use crate::pr_activity::{Opinion, PrActivity};

/// A validated `owner/repo` identifier for a GitHub repository.
///
/// Deserializing validates exactly as parsing does, so a slug read from
/// `hub.toml` or the cache is as trustworthy as one parsed in code.
///
/// GitHub matches owner and repository names without regard to ASCII case (read 2026-12-16:
/// `gh api repos/OOLOTH/HUB` and the GraphQL `repository(owner: "OOLOTH", name: "HUB")` both
/// answer `ooloth/hub`), so two slugs that
/// differ only in case are one repository: equality, hashing and ordering all compare the
/// lowercased slug, while display keeps the spelling it was given.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct RepoSlug(String);

impl RepoSlug {
    /// What equality, hashing and ordering compare: the slug with ASCII letters lowercased.
    fn key(&self) -> String {
        self.0.to_ascii_lowercase()
    }
}

impl PartialEq for RepoSlug {
    fn eq(&self, other: &Self) -> bool {
        self.0.eq_ignore_ascii_case(&other.0)
    }
}

impl Eq for RepoSlug {}

impl std::hash::Hash for RepoSlug {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.key().hash(state);
    }
}

impl Ord for RepoSlug {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.key().cmp(&other.key())
    }
}

impl PartialOrd for RepoSlug {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl RepoSlug {
    /// # Panics
    /// Panics if `owner` or `repo` is empty, or if `repo` is `.` or `..`,
    /// which parsing also refuses.
    #[must_use]
    pub fn new(owner: &str, repo: &str) -> Self {
        assert!(!owner.is_empty(), "owner must not be empty");
        assert!(!repo.is_empty(), "repo must not be empty");
        assert!(repo != "." && repo != "..", "repo must not be {repo:?}");
        Self(format!("{owner}/{repo}"))
    }
}

impl std::fmt::Display for RepoSlug {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// How a pull request relates to the current user — used for filtering and urgency.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum PrKind {
    /// Authored by the current user, whether or not it is a draft.
    Mine,
    /// Opened by someone else and awaiting the current user's review.
    ToReview,
    /// Not directly involving the current user.
    External,
}

/// The aggregate review decision on a pull request from GitHub's GraphQL API.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum ReviewDecision {
    /// At least one reviewer approved and no pending change requests remain.
    Approved,
    /// One or more reviewers requested changes.
    ChangesRequested,
    /// Branch protection requires more approvals than it has.
    ReviewRequired,
}

/// The review state of a pull request, resolved from each reviewer's latest verdict and
/// `review_decision` into one consistent value.
///
/// Counts are trusted first since `review_decision` can be `null` even when
/// reviews exist (e.g. no branch-protection policy requires one).
/// `review_decision` is used only as a fallback when both counts are zero,
/// so a real GitHub decision is never silently dropped.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReviewStatus {
    /// Nobody has reviewed it, and GitHub's decision neither approves it nor asks for changes.
    NoReviews,
    /// Someone left comment reviews, nobody gave a verdict, and GitHub's decision neither
    /// approves it nor asks for changes.
    Commented,
    /// At least one reviewer's latest verdict approved it and no one's asks for changes, or
    /// `review_decision` says approved when no verdict was counted (the fallback case).
    Approved,
    /// At least one changes-requested review exists (or is trusted from
    /// `review_decision` as a fallback). Carries no count.
    ChangesRequested,
}

impl PullRequest {
    /// Resolves this PR's review state, preferring counted reviews over the
    /// aggregate `review_decision`, which can be `null` even when reviews exist.
    #[must_use]
    pub fn review_status(&self) -> ReviewStatus {
        if self.activity.count(Opinion::ChangesRequested) > 0 {
            return ReviewStatus::ChangesRequested;
        }
        let approvals = self.activity.count(Opinion::Approved);
        if approvals > 0 {
            return ReviewStatus::Approved;
        }
        match self.review_decision {
            Some(ReviewDecision::ChangesRequested) => ReviewStatus::ChangesRequested,
            Some(ReviewDecision::Approved) => ReviewStatus::Approved,
            Some(ReviewDecision::ReviewRequired) | None if self.activity.commenters.is_empty() => {
                ReviewStatus::NoReviews
            }
            Some(ReviewDecision::ReviewRequired) | None => ReviewStatus::Commented,
        }
    }
}

/// The rolled-up CI status for a pull request's head commit.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum CiStatus {
    /// All required checks passed.
    Success,
    /// At least one required check failed.
    Failure,
    /// Checks are still running.
    Pending,
    /// No required checks are configured or all checks were skipped.
    Neutral,
}

/// Why a pull request cannot be merged right now.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum MergeBlocker {
    /// Branch has a merge conflict (mergeStateStatus: DIRTY).
    Conflict,
    /// Branch is behind the base branch (mergeStateStatus: BEHIND).
    Behind,
    /// Merge is blocked by a branch protection rule (mergeStateStatus: BLOCKED).
    Blocked,
}

/// Whether GitHub would let a pull request merge now, as far as it has worked it out.
///
/// GitHub computes this lazily: a search often reports `UNKNOWN` for a pull request nobody has
/// looked at recently, and the real state a few seconds later (measured 2026-10-17). So "nothing
/// blocks the merge" is only known once it says so.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub enum MergeReadiness {
    /// Nothing stops the merge, though checks that are not required may be failing.
    Ready,
    /// Something stops the merge.
    Blocked(MergeBlocker),
    /// GitHub has not worked it out yet, or reported a state hub does not know.
    #[default]
    NotYetKnown,
}

impl MergeReadiness {
    /// What stops the merge, when something is known to.
    #[must_use]
    pub const fn blocker(self) -> Option<MergeBlocker> {
        match self {
            Self::Blocked(blocker) => Some(blocker),
            Self::Ready | Self::NotYetKnown => None,
        }
    }
}

impl std::str::FromStr for RepoSlug {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.split_once('/') {
            // `.` and `..` are names GitHub refuses, and a clone named after
            // either would land outside `~/.hub/repos`.
            Some((owner, repo))
                if !owner.is_empty()
                    && !repo.is_empty()
                    && !repo.contains('/')
                    && repo != "."
                    && repo != ".." =>
            {
                Ok(Self(s.to_string()))
            }
            _ => Err(format!(
                "invalid repo slug {s:?}: expected \"owner/repo\" with non-empty parts, no extra slashes, and a repo name other than \".\" or \"..\""
            )),
        }
    }
}

impl TryFrom<String> for RepoSlug {
    type Error = String;

    fn try_from(raw: String) -> Result<Self, Self::Error> {
        raw.parse()
    }
}

impl From<RepoSlug> for String {
    fn from(slug: RepoSlug) -> Self {
        slug.0
    }
}

impl RepoSlug {
    /// Returns the repository name portion of the slug (everything after the `/`).
    #[must_use]
    pub fn repo_name(&self) -> &str {
        match self.0.split_once('/') {
            Some((_, repo)) => repo,
            None => &self.0,
        }
    }
}

/// A file changed by a pull request, with diff statistics.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ChangedFile {
    /// File path relative to the repository root.
    pub path: String,
    /// Number of lines added.
    pub additions: u32,
    /// Number of lines deleted.
    pub deletions: u32,
    /// How much of this file's diff hub could read.
    pub patch: crate::file_patch::FilePatch,
}

/// A single review comment left on a pull request or review thread.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ReviewComment {
    /// GitHub username of the comment author.
    pub author: String,
    /// How long ago the comment was posted.
    #[serde(with = "crate::serde_helpers::duration_secs")]
    pub age: Duration,
    /// Comment body text.
    pub body: String,
}

/// A review thread anchored to a specific location in a pull request diff.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ReviewThread {
    /// File path the thread is anchored to.
    pub path: String,
    /// Line number within the file, if the thread is on a specific line.
    pub line: Option<u32>,
    /// Comments in this thread, oldest first.
    pub comments: Vec<ReviewComment>,
}

/// A GitHub pull request surfaced as a hub signal.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PullRequest {
    /// Pull request number within the repository.
    pub number: u64,
    /// Pull request title.
    pub title: String,
    /// Repository the pull request belongs to.
    pub repo: RepoSlug,
    /// Link to the pull request on GitHub.
    pub url: String,
    /// How long ago the pull request was opened.
    #[serde(with = "crate::serde_helpers::duration_secs")]
    pub age: Duration,
    /// Computed urgency for ranking this PR against other signals.
    pub urgency: crate::urgency::Urgency,
    /// How this PR relates to the current user.
    pub kind: PrKind,
    /// Whether it is still a draft.
    #[serde(default)]
    pub draft: bool,
    /// GitHub login of the PR author, as GraphQL spells it: an app's login has no `[bot]`, so
    /// Renovate is `renovate`.
    pub author: String,
    /// How far hub trusts the author to start a review on its own. A cache written before hub
    /// read it holds none, and reads as untrusted until the next refresh.
    #[serde(default)]
    pub author_trust: crate::AuthorTrust,
    /// Aggregate review decision, if any reviewers have responded.
    pub review_decision: Option<ReviewDecision>,
    /// Number of comments on the PR: those in review threads and top-level ones together.
    #[serde(default)]
    pub comment_count: u32,
    /// Name of the source branch being merged.
    pub head_branch: String,
    /// Name of the target branch the PR merges into.
    pub base_branch: String,
    /// PR body text, if fetched.
    #[serde(default)]
    pub body: Option<String>,
    /// Rolled-up CI status for the head commit, if available.
    #[serde(default)]
    pub ci_status: Option<CiStatus>,
    /// Subset of changed files fetched for context (may be partial).
    #[serde(default)]
    pub changed_files: Vec<ChangedFile>,
    /// Total number of files changed, including any not in `changed_files`.
    #[serde(default)]
    pub total_changed_files: u32,
    /// Inline review threads on the PR diff.
    #[serde(default)]
    pub review_threads: Vec<ReviewThread>,
    /// Top-level (non-diff) comments on the PR.
    #[serde(default)]
    pub pr_comments: Vec<ReviewComment>,
    /// Whether the PR can be merged right now, as far as GitHub has worked it out.
    #[serde(default)]
    pub merge_readiness: MergeReadiness,
    /// Who is asked to review it, who spoke last in its open threads, each reviewer's latest
    /// verdict, and who left only comment reviews, as one refresh read them. Required, so a pull request whose activity was
    /// never read cannot be mistaken for one with none.
    pub activity: PrActivity,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pr_activity::Participant;
    use rstest::rstest;

    /// Flips the case of every ASCII letter in `slug` that `flips` marks, cycling through it.
    fn recased(slug: &str, flips: &[bool]) -> String {
        slug.chars()
            .zip(flips.iter().cycle())
            .map(|(c, &flip)| match (flip, c.is_ascii_lowercase()) {
                (false, _) => c,
                (true, true) => c.to_ascii_uppercase(),
                (true, false) => c.to_ascii_lowercase(),
            })
            .collect()
    }

    proptest::proptest! {
        /// GitHub matches repository names without regard to case, so `Ooloth/Hub` in `hub.toml`
        /// is the repository GitHub calls `ooloth/hub`: equal, hashed alike and sorted alike, while
        /// each keeps its own spelling for display.
        #[test]
        fn slugs_differing_only_in_case_are_one_repository(
            owner in "[a-zA-Z0-9-]{1,10}",
            repo in "[a-zA-Z0-9_.-]{1,10}",
            flips in proptest::collection::vec(proptest::bool::ANY, 1..8),
        ) {
            let Ok(written) = format!("{owner}/{repo}").parse::<RepoSlug>() else {
                return Ok(());
            };
            let other: RepoSlug = recased(&written.to_string(), &flips).parse().unwrap();
            proptest::prop_assert_eq!(&written, &other);
            proptest::prop_assert_eq!(written.cmp(&other), std::cmp::Ordering::Equal);
            let set: std::collections::HashSet<RepoSlug> = [written.clone(), other.clone()].into();
            proptest::prop_assert_eq!(set.len(), 1);
            proptest::prop_assert_eq!(other.to_string(), recased(&written.to_string(), &flips));
        }
    }

    #[test]
    fn different_repositories_stay_different() {
        let hub: RepoSlug = "ooloth/hub".parse().unwrap();
        let other: RepoSlug = "ooloth/hubs".parse().unwrap();
        assert_ne!(hub, other);
        assert_ne!(hub.cmp(&other), std::cmp::Ordering::Equal);
    }

    #[rstest]
    #[case("ooloth/hub", "hub")]
    #[case("org/my-app", "my-app")]
    #[case("a/b", "b")]
    fn repo_name_returns_last_segment(#[case] slug: &str, #[case] expected: &str) {
        let s: RepoSlug = slug.parse().unwrap();
        assert_eq!(s.repo_name(), expected);
    }

    #[test]
    fn from_str_roundtrips_valid_slug() {
        let s: RepoSlug = "ooloth/hub".parse().unwrap();
        assert_eq!(s.to_string(), "ooloth/hub");
    }

    #[rstest]
    #[case::no_slash("hub")]
    #[case::empty_owner("/hub")]
    #[case::empty_repo("ooloth/")]
    #[case::empty_string("")]
    #[case::extra_slash("a/b/c")]
    #[case::repo_name_github_forbids("ooloth/.")]
    #[case::repo_name_that_would_leave_the_clone_directory("ooloth/..")]
    fn from_str_rejects_invalid_slugs(#[case] input: &str) {
        assert!(
            input.parse::<RepoSlug>().is_err(),
            "expected error for {input:?}"
        );
    }

    proptest::proptest! {
        /// Deserializing is the other way a slug enters the system, from
        /// `hub.toml` and the cache, so it must accept exactly what parsing does.
        #[test]
        fn deserializing_accepts_exactly_what_parsing_accepts(raw in "[a-z./]{0,8}") {
            let parsed = raw.parse::<RepoSlug>();
            let deserialized = serde_json::from_value::<RepoSlug>(serde_json::Value::String(raw));
            proptest::prop_assert_eq!(parsed.ok(), deserialized.ok());
        }
    }

    // ── review_status ─────────────────────────────────────────────────────────

    fn pr_with_review_state(
        review_decision: Option<ReviewDecision>,
        approval_count: u32,
        changes_requested_count: u32,
    ) -> PullRequest {
        PullRequest {
            number: 1,
            title: "title".to_string(),
            repo: RepoSlug::new("owner", "repo"),
            url: "https://github.com/owner/repo/pull/1".to_string(),
            age: Duration::zero(),
            urgency: crate::urgency::Urgency::Medium,
            kind: PrKind::ToReview,
            author: "alice".to_string(),
            author_trust: crate::AuthorTrust::default(),
            draft: false,
            review_decision,
            comment_count: 0,
            head_branch: "feat/thing".to_string(),
            base_branch: "main".to_string(),
            body: None,
            ci_status: None,
            changed_files: vec![],
            total_changed_files: 0,
            review_threads: vec![],
            pr_comments: vec![],
            merge_readiness: MergeReadiness::NotYetKnown,
            activity: PrActivity {
                verdicts: verdicts(Opinion::Approved, approval_count)
                    .chain(verdicts(Opinion::ChangesRequested, changes_requested_count))
                    .collect(),
                ..PrActivity::default()
            },
        }
    }

    fn verdicts(
        opinion: Opinion,
        count: u32,
    ) -> impl Iterator<Item = crate::pr_activity::LatestVerdict> {
        (0..count).map(move |n| crate::pr_activity::LatestVerdict {
            by: crate::pr_activity::Participant::Person(format!("{opinion:?}-{n}")),
            opinion,
            at: chrono::DateTime::UNIX_EPOCH,
        })
    }

    /// Someone who only left comment reviews reviewed it without a verdict, unless GitHub's
    /// decision says otherwise.
    #[rstest]
    #[case::nobody(None, vec![], ReviewStatus::NoReviews)]
    #[case::only_comment_reviews(None, vec![Participant::Me], ReviewStatus::Commented)]
    #[case::comment_reviews_under_review_required(
        Some(ReviewDecision::ReviewRequired),
        vec![Participant::Me],
        ReviewStatus::Commented
    )]
    #[case::a_decision_beside_comment_reviews(
        Some(ReviewDecision::ChangesRequested),
        vec![Participant::Me],
        ReviewStatus::ChangesRequested
    )]
    fn comment_reviews_alone_leave_it_reviewed_without_a_verdict(
        #[case] decision: Option<ReviewDecision>,
        #[case] commenters: Vec<Participant>,
        #[case] expected: ReviewStatus,
    ) {
        let pr = PullRequest {
            activity: PrActivity {
                commenters,
                ..PrActivity::default()
            },
            ..pr_with_review_state(decision, 0, 0)
        };
        assert_eq!(pr.review_status(), expected);
    }

    #[rstest]
    #[case::no_reviews_when_no_decision_and_no_counts(None, 0, 0, ReviewStatus::NoReviews)]
    // Regression: GitHub's reviewDecision can be null (e.g. no required-review
    // branch protection) even when a raw APPROVED review exists.
    #[case::approval_counted_even_when_decision_is_null(None, 1, 0, ReviewStatus::Approved)]
    #[case::changes_requested_even_when_decision_is_null(
        None,
        0,
        1,
        ReviewStatus::ChangesRequested
    )]
    #[case::changes_requested_trumps_approvals(None, 2, 1, ReviewStatus::ChangesRequested)]
    // Fallback for the (rare) case where reviewDecision reports a real
    // decision but the counted reviews found nothing.
    #[case::approved_decision_trusted_when_counts_are_zero(
        Some(ReviewDecision::Approved),
        0,
        0,
        ReviewStatus::Approved
    )]
    #[case::changes_requested_decision_trusted_when_counts_are_zero(
        Some(ReviewDecision::ChangesRequested),
        0,
        0,
        ReviewStatus::ChangesRequested
    )]
    #[case::counted_approvals_when_branch_protection_wants_more(
        Some(ReviewDecision::ReviewRequired),
        1,
        0,
        ReviewStatus::Approved
    )]
    #[case::approval_count_used_when_decision_agrees(
        Some(ReviewDecision::Approved),
        3,
        0,
        ReviewStatus::Approved
    )]
    fn review_status_combines_the_decision_with_the_counted_reviews(
        #[case] decision: Option<ReviewDecision>,
        #[case] approvals: u32,
        #[case] changes_requested: u32,
        #[case] expected: ReviewStatus,
    ) {
        let pr = pr_with_review_state(decision, approvals, changes_requested);
        assert_eq!(pr.review_status(), expected);
    }

    // ── repo_slug ─────────────────────────────────────────────────────────────

    #[test]
    fn repo_slug_new_formats_owner_and_repo() {
        let slug = RepoSlug::new("ooloth", "hub");
        assert_eq!(slug.to_string(), "ooloth/hub");
    }

    #[test]
    #[should_panic(expected = "owner must not be empty")]
    fn repo_slug_new_panics_on_empty_owner() {
        let _ = RepoSlug::new("", "hub");
    }

    #[test]
    #[should_panic(expected = "repo must not be empty")]
    fn repo_slug_new_panics_on_empty_repo() {
        let _ = RepoSlug::new("ooloth", "");
    }

    // ── merge_readiness serde default ─────────────────────────────────────────

    #[rstest]
    #[case(
        Some(r#"{"Blocked":"Conflict"}"#),
        MergeReadiness::Blocked(MergeBlocker::Conflict)
    )]
    #[case(Some(r#""Ready""#), MergeReadiness::Ready)]
    #[case(Some(r#""NotYetKnown""#), MergeReadiness::NotYetKnown)]
    #[case(None, MergeReadiness::NotYetKnown)]
    fn merge_readiness_deserializes_with_default(
        #[case] field_value: Option<&str>,
        #[case] expected: MergeReadiness,
    ) {
        let blocker_field = match field_value {
            Some(v) => format!(r#","merge_readiness":{v}"#),
            None => String::new(),
        };
        let json = format!(
            r#"{{"number":1,"title":"t","repo":"o/r","url":"u","age":0,"urgency":"Low","kind":"Mine","author":"a","head_branch":"h","base_branch":"b","activity":{{"requests":[],"open_threads":[],"verdicts":[],"commenters":[],"bodies":[],"my_latest":null}}{blocker_field}}}"#
        );
        let pr: PullRequest = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(pr.merge_readiness, expected);
    }
}
