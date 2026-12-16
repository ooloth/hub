use domain::InvestigationPrompt;

use crate::state::{PrOwnership, PrReview, PrReviewTarget};

use super::LaunchConfig;

/// A session opened on a PR with no task prompt and no skill.
///
/// `i` deliberately chooses nothing. Routing it by PR kind is too prescriptive, so
/// the picker behind `v` is the only place a person selects a skill; the review sessions hub
/// starts on its own always run `review-code` (decision 036). An empty
/// `prompt` is what makes `compose` omit the positional argument entirely, so the
/// session opens ready for a question.
pub(crate) fn ask_config(
    number: u64,
    repo: &str,
    ownership: PrOwnership,
    author: &str,
) -> LaunchConfig {
    LaunchConfig {
        system_prompt: pr_context(number, repo, ownership, author),
        prompt: InvestigationPrompt::new(),
        supporting_data: None,
        model: "opus".to_string(),
        allowed_tools: "Bash,Read,Edit,Write,Glob,Grep".to_string(),
        env: vec![],
        session_id: None,
    }
}

/// Where a PR session is: which pull request, in which repository, and who opened it.
///
/// Nothing about how to do the work or what the agent may change: a review's skill decides that,
/// and `i` asks nothing of the agent (#424).
fn pr_context(number: u64, repo: &str, ownership: PrOwnership, author: &str) -> String {
    let opened_by = match ownership {
        PrOwnership::Mine => "you",
        PrOwnership::Peer => author,
    };
    format!("PR #{number} in {repo}, opened by {opened_by}.")
}

pub(crate) fn review_config(target: &PrReviewTarget, review: PrReview) -> LaunchConfig {
    LaunchConfig {
        system_prompt: pr_context(
            target.number,
            &target.repo,
            target.ownership,
            &target.author,
        ),
        prompt: InvestigationPrompt::new().instruction(format!(
            "{} PR #{} ({})",
            review.slash_command(),
            target.number,
            target.repo
        )),
        supporting_data: None,
        model: "opus".to_string(),
        allowed_tools: "Bash,Read,Edit,Write,Glob,Grep".to_string(),
        env: vec![],
        session_id: None,
    }
}

/// The record a review started `by` a keypress or by hub leaves (decision 037), or `None` for a
/// review hub does not record.
///
/// Only `review-code` is recorded, because it is the review hub starts on its own
/// (decision 036), so a review started by hand stands for the same request and keeps hub from
/// starting a second.
pub(crate) fn review_record(
    target: &PrReviewTarget,
    review: PrReview,
    by: domain::StartedBy,
    session: domain::AgentSessionId,
    window_label: &str,
) -> Option<domain::AgentSessionRecord> {
    match review.skill() {
        domain::ReviewSkill::ReviewCode => {}
        domain::ReviewSkill::ReviewConverge | domain::ReviewSkill::ReviewPrCommentsConverge => {
            return None;
        }
    }
    let repo: domain::RepoSlug = target.repo.parse().ok()?;
    Some(domain::AgentSessionRecord {
        key: domain::SessionKey {
            signal: domain::pr_id::PrId {
                repo,
                number: target.number,
            },
            step: domain::AgentStep::Review,
            trigger: domain::SessionTrigger::for_review(target.review_request.as_ref(), session),
        },
        origin: domain::SessionOrigin::Started {
            by,
            session,
            agent: domain::AgentKind::ClaudeCode,
            instructions: format!("skill:{}", review.skill().name()),
            window_label: window_label.to_string(),
        },
    })
}

#[cfg(test)]
mod tests {
    use rstest::rstest;

    use super::{ask_config, review_config, InvestigationPrompt};
    use crate::state::{PrOwnership, PrReview, PrReviewTarget};

    fn target(ownership: PrOwnership) -> PrReviewTarget {
        PrReviewTarget {
            repo: "ooloth/hub".to_string(),
            number: 7,
            head_branch: "feature".to_string(),
            ownership,
            author: "alice".to_string(),
            review_request: None,
        }
    }

    #[rstest]
    #[case::review_mine(PrReview::ReviewMine, "/review-code")]
    #[case::review_peer(PrReview::ReviewPeer, "/review-code")]
    #[case::fix_mine(PrReview::FixMine, "/review-converge")]
    #[case::answer_reviewers(PrReview::AnswerReviewers, "/review-pr-comments-converge")]
    fn review_config_prompt_leads_with_the_slash_command(
        #[case] review: PrReview,
        #[case] expected: &str,
    ) {
        let config = review_config(&target(review.ownership()), review);
        let prompt = config.prompt.render(None);
        assert!(prompt.starts_with(expected), "{prompt}");
    }

    #[test]
    fn review_config_prompt_names_the_pr_and_repo() {
        let config = review_config(&target(PrOwnership::Peer), PrReview::ReviewPeer);
        assert!(config.prompt.render(None).contains("#7"));
        assert!(config.prompt.render(None).contains("ooloth/hub"));
    }

    /// A review's system prompt says where the session is and nothing about how to work, which
    /// its skill decides (#424).
    #[rstest]
    #[case::review_mine(PrReview::ReviewMine, "PR #7 in ooloth/hub, opened by you.")]
    #[case::fix_mine(PrReview::FixMine, "PR #7 in ooloth/hub, opened by you.")]
    #[case::answer_reviewers(PrReview::AnswerReviewers, "PR #7 in ooloth/hub, opened by you.")]
    #[case::review_peer(PrReview::ReviewPeer, "PR #7 in ooloth/hub, opened by alice.")]
    fn a_reviews_system_prompt_is_only_which_pr_it_is(
        #[case] review: PrReview,
        #[case] expected: &str,
    ) {
        let config = review_config(&target(review.ownership()), review);
        assert_eq!(config.system_prompt, expected);
    }

    /// `i` chooses no skill, whatever the PR's kind.
    #[rstest]
    #[case::mine(PrOwnership::Mine)]
    #[case::a_peers(PrOwnership::Peer)]
    fn ask_config_launches_no_skill(#[case] ownership: PrOwnership) {
        let config = ask_config(7, "ooloth/hub", ownership, "alice");
        assert_eq!(
            config.prompt,
            InvestigationPrompt::new(),
            "expected no task prompt, got {:?}",
            config.prompt
        );
        assert!(
            !config.system_prompt.contains("/review-"),
            "{}",
            config.system_prompt
        );
    }

    /// `i`'s system prompt says where the session is and nothing about what to do (#424).
    #[rstest]
    #[case::mine(PrOwnership::Mine, "PR #7 in ooloth/hub, opened by you.")]
    #[case::a_peers(PrOwnership::Peer, "PR #7 in ooloth/hub, opened by alice.")]
    fn an_asks_system_prompt_is_only_which_pr_it_is(
        #[case] ownership: PrOwnership,
        #[case] expected: &str,
    ) {
        let config = ask_config(7, "ooloth/hub", ownership, "alice");
        assert_eq!(config.system_prompt, expected);
    }

    fn session() -> domain::AgentSessionId {
        domain::AgentSessionId::parse("6f1c1f6e-3b1e-4c6a-9a51-2f8a3c1d9e70").unwrap()
    }

    #[test]
    fn a_review_started_by_hand_on_a_pending_request_is_recorded_against_that_request() {
        let target = PrReviewTarget {
            review_request: domain::ReviewRequestId::parse("RRE_abc"),
            ..target(PrOwnership::Peer)
        };
        let record = super::review_record(
            &target,
            PrReview::ReviewPeer,
            domain::StartedBy::Manual,
            session(),
            "hub#7 (alice): review-code",
        )
        .unwrap();
        assert_eq!(record.key.signal_text(), "pr:ooloth/hub#7");
        assert_eq!(record.key.step, domain::AgentStep::Review);
        assert_eq!(record.key.trigger.kind(), "review_request");
        assert_eq!(record.key.trigger.id(), "RRE_abc");
        assert_eq!(
            record.origin,
            domain::SessionOrigin::Started {
                by: domain::StartedBy::Manual,
                session: session(),
                agent: domain::AgentKind::ClaudeCode,
                instructions: "skill:review-code".to_string(),
                window_label: "hub#7 (alice): review-code".to_string(),
            }
        );
    }

    #[test]
    fn a_review_of_my_own_pull_request_is_recorded_against_its_keypress() {
        let record = super::review_record(
            &target(PrOwnership::Mine),
            PrReview::ReviewMine,
            domain::StartedBy::Manual,
            session(),
            "hub#7: review-code",
        )
        .unwrap();
        assert_eq!(record.key.trigger.kind(), "keypress");
        assert_eq!(record.key.trigger.id(), session().to_string());
    }

    #[rstest::rstest]
    #[case(PrReview::FixMine)]
    #[case(PrReview::AnswerReviewers)]
    fn a_review_hub_never_starts_on_its_own_is_not_recorded(#[case] review: PrReview) {
        assert_eq!(
            super::review_record(
                &target(PrOwnership::Mine),
                review,
                domain::StartedBy::Manual,
                session(),
                "hub#7: x"
            ),
            None
        );
    }

    #[test]
    fn a_review_hub_starts_is_recorded_as_automatic() {
        let target = PrReviewTarget {
            review_request: domain::ReviewRequestId::parse("RRE_abc"),
            ..target(PrOwnership::Peer)
        };
        let record = super::review_record(
            &target,
            PrReview::ReviewPeer,
            domain::StartedBy::Auto,
            session(),
            "hub#7 (alice): review-code",
        )
        .unwrap();
        assert!(matches!(
            record.origin,
            domain::SessionOrigin::Started {
                by: domain::StartedBy::Auto,
                ..
            }
        ));
    }
}
