use domain::{InvestigationPrompt, VulnerablePackage};

use super::LaunchConfig;

/// A session that runs `/discuss` on a vulnerable package's alerts, so it recommends how to fix
/// them before anything changes.
///
/// A vulnerability an obvious upgrade fixes usually already has Dependabot's pull request, so
/// these often need a decision. The prompt carries only links hub builds from the repository and
/// the alert numbers, so hub hands the session no text from outside hub. The session still reads
/// each advisory with its own tools, which the fencing invariant does not cover. The package's name
/// stays out of the prompt for the same reason.
pub(crate) fn config(package: &VulnerablePackage) -> LaunchConfig {
    let repo = package.repo();
    let links: Vec<String> = package
        .alerts()
        .iter()
        .map(|alert| alert.number.link(repo))
        .collect();
    LaunchConfig {
        system_prompt: format!(
            "Dependabot security alerts on {repo}. Recommend how to fix them; make no changes until the user approves an approach."
        ),
        prompt: InvestigationPrompt::new().instruction(format!("/discuss {}", links.join(" "))),
        supporting_data: None,
        model: "opus".to_string(),
        allowed_tools: "Bash,Read,Edit,Write,Glob,Grep".to_string(),
        env: vec![],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_session_discusses_every_alert_by_its_link() {
        let config = config(&crate::test_support::cross_spawn_package(
            &domain::RepoSlug::new("ooloth", "michaeluloth.com"),
        ));

        assert_eq!(
            config.prompt.render(None),
            "/discuss https://github.com/ooloth/michaeluloth.com/security/dependabot/200 \
             https://github.com/ooloth/michaeluloth.com/security/dependabot/196"
        );
    }
}
