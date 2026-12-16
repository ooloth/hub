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
pub(crate) fn ask_config(number: u64, repo: &str, ownership: PrOwnership) -> LaunchConfig {
    LaunchConfig {
        system_prompt: ask_prompt(number, repo, ownership),
        prompt: InvestigationPrompt::new(),
        supporting_data: None,
        model: "opus".to_string(),
        allowed_tools: "Bash,Read,Edit,Write,Glob,Grep".to_string(),
        env: vec![],
        session_id: None,
    }
}

fn ask_prompt(number: u64, repo: &str, ownership: PrOwnership) -> String {
    let hint = match ownership {
        PrOwnership::Mine => "This is your PR. You can make local changes.",
        PrOwnership::Peer => {
            "This PR was authored by someone else. Post comments; do not make local changes."
        }
    };
    format!("PR #{number} ({repo}). {hint}")
}

pub(crate) fn review_config(target: &PrReviewTarget, review: PrReview) -> LaunchConfig {
    LaunchConfig {
        system_prompt: review_prompt(target.number, &target.repo, review),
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

fn review_prompt(number: u64, repo: &str, review: PrReview) -> String {
    let hint = match review {
        PrReview::ReviewMine => "This is your PR. Identify issues; make no local changes.",
        PrReview::FixMine => "This is your PR. Review and improve it by making local changes.",
        PrReview::AnswerReviewers => {
            "This is your PR. Reviewers have requested changes. Address their feedback with local changes."
        }
        PrReview::ReviewPeer => {
            "This PR was authored by someone else. Identify issues and post comments; make no local changes."
        }
    };
    format!("PR #{number} ({repo}). {hint}")
}

#[cfg(test)]
mod tests {
    use rstest::rstest;

    use super::{ask_config, ask_prompt, review_config, review_prompt, InvestigationPrompt};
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

    #[test]
    fn reviewing_a_peer_pr_forbids_local_changes() {
        let prompt = review_prompt(1, "r", PrReview::ReviewPeer);
        assert!(prompt.contains("someone else"));
        assert!(prompt.contains("no local changes"));
    }

    #[test]
    fn reading_my_own_pr_forbids_local_changes() {
        let prompt = review_prompt(1, "r", PrReview::ReviewMine);
        assert!(prompt.contains("your PR"));
        assert!(prompt.contains("no local changes"));
    }

    #[test]
    fn fixing_my_own_pr_invites_local_changes() {
        let prompt = review_prompt(1, "r", PrReview::FixMine);
        assert!(prompt.contains("your PR"));
        assert!(prompt.contains("making local changes"));
    }

    #[test]
    fn answering_reviewers_names_their_requested_changes() {
        let prompt = review_prompt(1, "r", PrReview::AnswerReviewers);
        assert!(prompt.contains("Reviewers have requested changes"));
    }

    /// `i` chooses no skill, whatever the PR's kind.
    #[rstest]
    #[case::mine(PrOwnership::Mine)]
    #[case::a_peers(PrOwnership::Peer)]
    fn ask_config_launches_no_skill(#[case] ownership: PrOwnership) {
        let config = ask_config(7, "ooloth/hub", ownership);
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

    #[rstest]
    #[case::mine(PrOwnership::Mine)]
    #[case::a_peers(PrOwnership::Peer)]
    fn ask_prompt_names_the_pr_and_repo(#[case] ownership: PrOwnership) {
        let prompt = ask_prompt(7, "ooloth/hub", ownership);
        assert!(prompt.contains("#7"));
        assert!(prompt.contains("ooloth/hub"));
    }

    #[test]
    fn asking_about_a_peer_pr_forbids_local_changes() {
        let prompt = ask_prompt(7, "ooloth/hub", PrOwnership::Peer);
        assert!(prompt.contains("someone else"));
        assert!(prompt.contains("do not make local changes"));
    }

    #[rstest]
    #[case::review_mine(PrReview::ReviewMine)]
    #[case::fix_mine(PrReview::FixMine)]
    #[case::answer_reviewers(PrReview::AnswerReviewers)]
    #[case::review_peer(PrReview::ReviewPeer)]
    fn every_review_prompt_names_the_pr_number_and_repo(#[case] review: PrReview) {
        let prompt = review_prompt(42, "ooloth/hub", review);
        assert!(prompt.contains("#42"), "{prompt}");
        assert!(prompt.contains("ooloth/hub"), "{prompt}");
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
