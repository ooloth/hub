use domain::{InvestigationPrompt, UntrustedText, VulnerablePackage};

use super::{LaunchConfig, SupportingData};

/// A session that runs `/discuss` on a vulnerable package's alerts, so it recommends how to fix
/// them before anything changes. That procedure is the skill's, so the system prompt names only
/// the repository (`docs/standards/agent-prompts.md`).
///
/// The prompt names each alert by a link hub builds from the repository and the alert number.
/// What each advisory says, written by the vulnerability's reporters and the package's
/// maintainers, reaches the session in a supporting-data file, fenced as text hub did not write
/// (decision 023). The package's name, which also comes from outside hub, stays out of the prompt.
pub(crate) fn config(package: &VulnerablePackage) -> LaunchConfig {
    let repo = package.repo();
    let links: Vec<String> = package
        .alerts()
        .iter()
        .map(|alert| alert.number.link(repo))
        .collect();
    LaunchConfig {
        system_prompt: format!("Dependabot security alerts on {repo}."),
        prompt: InvestigationPrompt::new()
            .instruction(format!("/discuss {}", links.join(" ")))
            .instruction("What each alert's advisory says, read with the Read tool:")
            .supporting_data_path(),
        supporting_data: Some(SupportingData {
            source: "dependabot advisories".to_string(),
            body: advisories(package),
        }),
        model: "opus".to_string(),
        allowed_tools: "Bash,Read,Edit,Write,Glob,Grep".to_string(),
        env: vec![],
    }
}

/// Each alert's link, then its advisory's summary and description, one alert after another.
///
/// The whole body is fenced, so the advisories' own words, which may hold anything, cannot pass
/// for hub's instructions.
fn advisories(package: &VulnerablePackage) -> UntrustedText {
    let repo = package.repo();
    let sections: Vec<String> = package
        .alerts()
        .iter()
        .map(|alert| {
            format!(
                "{}\n{}\n\n{}",
                alert.number.link(repo),
                // expose: joined back into one `UntrustedText`, which the file fences whole.
                alert.advisory.summary.expose(),
                // expose: joined back into one `UntrustedText`, which the file fences whole.
                alert.advisory.description.expose()
            )
        })
        .collect();
    UntrustedText::new(sections.join("\n\n---\n\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cross_spawn() -> VulnerablePackage {
        crate::test_support::cross_spawn_package(&domain::RepoSlug::new(
            "ooloth",
            "michaeluloth.com",
        ))
    }

    #[test]
    fn the_session_discusses_every_alert_by_its_link_and_reads_the_advisories_from_a_file() {
        let config = config(&cross_spawn());

        assert_eq!(
            config
                .prompt
                .render(Some(std::path::Path::new("/tmp/advisories.json"))),
            "/discuss https://github.com/ooloth/michaeluloth.com/security/dependabot/200 \
             https://github.com/ooloth/michaeluloth.com/security/dependabot/196\n\
             What each alert's advisory says, read with the Read tool:\n\
             /tmp/advisories.json"
        );
    }

    /// The system prompt says only what the session is about; how to work and what it may change
    /// belong to `/discuss` (`docs/standards/agent-prompts.md`).
    #[test]
    fn the_system_prompt_is_only_which_repository_the_alerts_are_on() {
        assert_eq!(
            config(&cross_spawn()).system_prompt,
            "Dependabot security alerts on ooloth/michaeluloth.com."
        );
    }

    /// The file holds each advisory under its alert's link, inside one fence.
    #[test]
    fn the_supporting_data_holds_each_advisory_fenced_under_its_link() {
        let config = config(&cross_spawn());
        let data = config.supporting_data.unwrap();

        assert_eq!(
            data.file_contents(),
            domain::fenced(
                "dependabot advisories",
                &UntrustedText::new(
                    "https://github.com/ooloth/michaeluloth.com/security/dependabot/200\n\
                     cross-spawn 200 summary\n\ncross-spawn 200 description\n\n---\n\n\
                     https://github.com/ooloth/michaeluloth.com/security/dependabot/196\n\
                     cross-spawn 196 summary\n\ncross-spawn 196 description"
                )
            )
        );
    }
}
