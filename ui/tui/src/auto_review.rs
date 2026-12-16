//! When the TUI starts review sessions on its own, and what the status bar says about it
//! (decision 036).

use domain::profile::Profile;

/// Whether this TUI starts review sessions on its own: the installed hub's `default` profile does,
/// and a development TUI only with `HUB_AUTO_REVIEW=1`, so a `just tui` beside the installed hub
/// does not start a second session for the same request.
pub(crate) fn allowed(profile: Profile, hub_auto_review: Option<&str>) -> bool {
    match profile {
        Profile::Default => true,
        Profile::Dev => hub_auto_review == Some("1"),
    }
}

/// What the status bar says after the first run skipped `count` requests already waiting.
pub(crate) fn skipped_notice(count: usize) -> Option<String> {
    let skipped = match count {
        0 => return None,
        1 => "1 request that was already waiting".to_string(),
        many => format!("{many} requests that were already waiting"),
    };
    Some(format!(
        "Automatic reviews on: skipped {skipped}. New requests will start a session."
    ))
}

/// What the status bar says after starting sessions for `started`, with `held_back` more waiting
/// on the session limit `max`.
pub(crate) fn started_notice(started: &[String], held_back: usize, max: usize) -> Option<String> {
    let limit = format!("[prs] auto_review_max_sessions = {max}");
    match (started.is_empty(), held_back) {
        (true, 0) => None,
        (true, 1) => Some(format!("1 review request waits for {limit}")),
        (true, many) => Some(format!("{many} review requests wait for {limit}")),
        (false, 0) => Some(format!("Started review-code on {}", started.join(", "))),
        (false, more) => Some(format!(
            "Started review-code on {} · {more} more wait for {limit}",
            started.join(", ")
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::{allowed, skipped_notice, started_notice};
    use domain::profile::Profile;
    use rstest::rstest;

    #[rstest]
    #[case::the_installed_hub(Profile::Default, None, true)]
    #[case::a_development_tui(Profile::Dev, None, false)]
    #[case::a_development_tui_asked_to(Profile::Dev, Some("1"), true)]
    #[case::a_development_tui_given_another_value(Profile::Dev, Some("yes"), false)]
    fn only_the_installed_hub_starts_sessions_unless_asked_to(
        #[case] profile: Profile,
        #[case] hub_auto_review: Option<&str>,
        #[case] expected: bool,
    ) {
        assert_eq!(allowed(profile, hub_auto_review), expected);
    }

    #[rstest]
    #[case(0, None)]
    #[case(1, Some("Automatic reviews on: skipped 1 request that was already waiting. New requests will start a session."))]
    #[case(3, Some("Automatic reviews on: skipped 3 requests that were already waiting. New requests will start a session."))]
    fn a_first_run_says_how_many_waiting_requests_it_skipped(
        #[case] count: usize,
        #[case] expected: Option<&str>,
    ) {
        assert_eq!(skipped_notice(count).as_deref(), expected);
    }

    #[rstest]
    #[case(&[], 0, None)]
    #[case(&["hub#205"], 0, Some("Started review-code on hub#205"))]
    #[case(&["hub#205", "hub#12"], 0, Some("Started review-code on hub#205, hub#12"))]
    #[case(&["hub#12"], 2, Some("Started review-code on hub#12 · 2 more wait for [prs] auto_review_max_sessions = 3"))]
    #[case(&[], 1, Some("1 review request waits for [prs] auto_review_max_sessions = 3"))]
    fn starting_sessions_names_them_and_any_the_limit_holds_back(
        #[case] started: &[&str],
        #[case] held_back: usize,
        #[case] expected: Option<&str>,
    ) {
        let started: Vec<String> = started.iter().map(|s| (*s).to_string()).collect();
        assert_eq!(started_notice(&started, held_back, 3).as_deref(), expected);
    }
}
