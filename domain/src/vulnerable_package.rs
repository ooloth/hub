use std::collections::BTreeMap;

use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};

use crate::dependabot_alert::{
    AlertSeverity, DependabotAlert, DependencyScope, VulnerablePackageName,
};
use crate::pr::RepoSlug;
use crate::urgency::Urgency;

/// One vulnerable package in one repository, with every open alert about it: the unit one
/// upgrade fixes, surfaced as a hub signal.
///
/// Built by [`vulnerable_packages`], or read back from the cache through the same two checks, so
/// a row always holds at least one alert and every alert in it is about its package.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "StoredVulnerablePackage")]
pub struct VulnerablePackage {
    repo: RepoSlug,
    package: VulnerablePackageName,
    alerts: Vec<DependabotAlert>,
    urgency: Urgency,
    #[serde(with = "crate::serde_helpers::duration_secs")]
    age: Duration,
    url: String,
}

/// A row as the cache holds it, before [`VulnerablePackage`]'s checks have run on it.
#[derive(Deserialize)]
struct StoredVulnerablePackage {
    repo: RepoSlug,
    package: VulnerablePackageName,
    alerts: Vec<DependabotAlert>,
    urgency: Urgency,
    #[serde(with = "crate::serde_helpers::duration_secs")]
    age: Duration,
    url: String,
}

impl TryFrom<StoredVulnerablePackage> for VulnerablePackage {
    type Error = String;

    /// Refuses a cached row with no alerts, or with an alert about another package, which only a
    /// corrupted or hand-edited cache holds, so it never reaches the code that assumes neither.
    fn try_from(stored: StoredVulnerablePackage) -> Result<Self, Self::Error> {
        let package = stored.package;
        if stored.alerts.is_empty() {
            return Err(format!(
                "the cached row for {} {} holds no alerts, and a row holds at least one",
                package.ecosystem(),
                package.name()
            ));
        }
        if let Some(stray) = stored.alerts.iter().find(|alert| alert.package != package) {
            return Err(format!(
                "the cached row for {} {} holds alert {} about {} {}, and every alert in a row is \
                 about its package",
                package.ecosystem(),
                package.name(),
                stray.number.get(),
                stray.package.ecosystem(),
                stray.package.name()
            ));
        }
        Ok(Self {
            repo: stored.repo,
            package,
            alerts: stored.alerts,
            urgency: stored.urgency,
            age: stored.age,
            url: stored.url,
        })
    }
}

impl VulnerablePackage {
    /// The repository the package is a dependency of.
    #[must_use]
    pub const fn repo(&self) -> &RepoSlug {
        &self.repo
    }

    /// The vulnerable package.
    #[must_use]
    pub const fn package(&self) -> &VulnerablePackageName {
        &self.package
    }

    /// Every open alert about the package, most urgent first, and among those equally urgent, the
    /// most severe as GitHub states it.
    #[must_use]
    pub fn alerts(&self) -> &[DependabotAlert] {
        &self.alerts
    }

    /// The most urgent alert, which sets the row's rank, severity and link.
    #[must_use]
    pub fn most_urgent(&self) -> &DependabotAlert {
        self.alerts
            .first()
            .unwrap_or_else(|| unreachable!("a vulnerable package holds at least one alert"))
    }

    /// Where the row ranks: as its most urgent alert does.
    #[must_use]
    pub const fn urgency(&self) -> Urgency {
        self.urgency
    }

    /// How long the oldest alert has been open.
    #[must_use]
    pub const fn age(&self) -> Duration {
        self.age
    }

    /// The most urgent alert's page on GitHub.
    #[must_use]
    pub fn url(&self) -> &str {
        &self.url
    }

    /// The severity the row shows: the most urgent alert's, as GitHub states it.
    #[must_use]
    pub fn severity(&self) -> AlertSeverity {
        self.most_urgent().severity
    }

    /// The severity the row ranks by: its most urgent alert's, lowered one level when that alert is
    /// about a development-only dependency.
    #[must_use]
    pub fn ranking_severity(&self) -> AlertSeverity {
        self.most_urgent().ranking_severity()
    }

    /// Whether the most urgent alert is about a development-only dependency.
    #[must_use]
    pub fn is_development_only(&self) -> bool {
        self.most_urgent().scope == DependencyScope::Development
    }

    /// Each alert's first fixed version, without repeats, most urgent alert first. Version
    /// schemes differ between ecosystems, so hub does not pick the highest.
    #[must_use]
    pub fn fixed_in(&self) -> Vec<String> {
        self.alerts
            .iter()
            .filter_map(|alert| alert.fixed_in.clone())
            .fold(Vec::new(), |mut versions, version| {
                if !versions.contains(&version) {
                    versions.push(version);
                }
                versions
            })
    }
}

/// Groups one repository's open alerts into one row per package, ordered by package.
///
/// Each row ranks as its most urgent alert and ages as its oldest, measured from `now`.
///
/// # Panics
/// If grouping builds a row with no alerts, or a row holding an alert about another package.
/// Only a bug here can do either.
#[must_use]
pub fn vulnerable_packages(
    repo: &RepoSlug,
    alerts: Vec<DependabotAlert>,
    now: DateTime<Utc>,
) -> Vec<VulnerablePackage> {
    let mut by_package: BTreeMap<VulnerablePackageName, Vec<DependabotAlert>> = BTreeMap::new();
    for alert in alerts {
        by_package
            .entry(alert.package.clone())
            .or_default()
            .push(alert);
    }
    by_package
        .into_iter()
        .map(|(package, alerts)| package_row(repo, package, alerts, now))
        .collect()
}

fn package_row(
    repo: &RepoSlug,
    package: VulnerablePackageName,
    mut alerts: Vec<DependabotAlert>,
    now: DateTime<Utc>,
) -> VulnerablePackage {
    assert!(
        !alerts.is_empty(),
        "a vulnerable package holds at least one alert"
    );
    assert!(
        alerts.iter().all(|alert| alert.package == package),
        "every alert in a row is about the row's package"
    );
    // GitHub's own severity breaks a tie in ranking severity, so a critical development-only
    // alert leads a high runtime one, which ranks the same, whatever their numbers.
    alerts.sort_by_key(|alert| {
        (
            alert.urgency(),
            alert.ranking_severity(),
            alert.severity,
            alert.number,
        )
    });
    let (urgency, url) = match alerts.first() {
        Some(most_urgent) => (most_urgent.urgency(), most_urgent.number.link(repo)),
        None => unreachable!("a vulnerable package holds at least one alert"),
    };
    let oldest = alerts
        .iter()
        .map(|alert| alert.opened_at)
        .min()
        .unwrap_or_else(|| unreachable!("a vulnerable package holds at least one alert"));
    let age = (now - oldest).max(Duration::zero());
    VulnerablePackage {
        repo: repo.clone(),
        package,
        alerts,
        urgency,
        age,
        url,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dependabot_alert::AlertNumber;
    use proptest::prelude::*;

    const PACKAGES: [&str; 3] = ["glob", "minimatch", "cross-spawn"];

    fn now() -> DateTime<Utc> {
        DateTime::parse_from_rfc3339("2026-12-15T00:00:00Z")
            .unwrap()
            .to_utc()
    }

    fn repo() -> RepoSlug {
        RepoSlug::new("ooloth", "michaeluloth.com")
    }

    fn severity() -> impl Strategy<Value = AlertSeverity> {
        prop_oneof![
            Just(AlertSeverity::Critical),
            Just(AlertSeverity::High),
            Just(AlertSeverity::Medium),
            Just(AlertSeverity::Low),
        ]
    }

    fn scope() -> impl Strategy<Value = DependencyScope> {
        prop_oneof![
            Just(DependencyScope::Runtime),
            Just(DependencyScope::Development)
        ]
    }

    /// Alerts drawn from three package names, so most cases put several alerts in one row.
    fn alerts() -> impl Strategy<Value = Vec<DependabotAlert>> {
        prop::collection::vec((0..PACKAGES.len(), severity(), scope(), 0..400i64), 0..12).prop_map(
            |drawn| {
                drawn
                    .into_iter()
                    .enumerate()
                    .map(
                        |(index, (package, severity, scope, days_open))| DependabotAlert {
                            number: AlertNumber::new(u64::try_from(index).unwrap() + 1),
                            package: VulnerablePackageName::new("npm", PACKAGES[package]).unwrap(),
                            severity,
                            scope,
                            fixed_in: None,
                            opened_at: now() - Duration::days(days_open),
                            advisory: crate::Advisory {
                                summary: crate::untrusted::UntrustedText::new("summary"),
                                description: crate::untrusted::UntrustedText::new("description"),
                            },
                        },
                    )
                    .collect()
            },
        )
    }

    proptest! {
        #[test]
        fn every_alert_lands_in_exactly_one_row(alerts in alerts()) {
            let mut numbers: Vec<AlertNumber> = alerts.iter().map(|a| a.number).collect();
            numbers.sort();
            let rows = vulnerable_packages(&repo(), alerts, now());
            let mut grouped: Vec<AlertNumber> = rows
                .iter()
                .flat_map(|row| row.alerts().iter().map(|a| a.number))
                .collect();
            grouped.sort();
            prop_assert_eq!(grouped, numbers);
        }

        #[test]
        fn there_is_one_row_per_package(alerts in alerts()) {
            let mut packages: Vec<String> =
                alerts.iter().map(|a| a.package.name().to_string()).collect();
            packages.sort();
            packages.dedup();
            let rows = vulnerable_packages(&repo(), alerts, now());
            let mut row_packages: Vec<String> =
                rows.iter().map(|row| row.package().name().to_string()).collect();
            row_packages.sort();
            prop_assert_eq!(row_packages, packages);
        }

        #[test]
        fn a_row_ranks_as_its_most_urgent_alert(alerts in alerts()) {
            for row in vulnerable_packages(&repo(), alerts, now()) {
                let most_urgent = row.alerts().iter().map(DependabotAlert::urgency).min();
                prop_assert_eq!(Some(row.urgency()), most_urgent);
            }
        }

        #[test]
        fn a_row_leads_with_its_most_severe_alert_among_the_most_urgent(alerts in alerts()) {
            for row in vulnerable_packages(&repo(), alerts, now()) {
                let lead = row.most_urgent();
                let most_severe = row
                    .alerts()
                    .iter()
                    .filter(|a| a.urgency() == lead.urgency())
                    .map(|a| a.severity)
                    .min();
                prop_assert_eq!(Some(lead.severity), most_severe);
            }
        }

        #[test]
        fn a_row_ages_as_its_oldest_alert(alerts in alerts()) {
            for row in vulnerable_packages(&repo(), alerts, now()) {
                let oldest = row.alerts().iter().map(|a| now() - a.opened_at).max();
                prop_assert_eq!(Some(row.age()), oldest);
            }
        }
    }

    #[test]
    fn no_alerts_make_no_rows() {
        assert_eq!(
            vulnerable_packages(&repo(), vec![], now()),
            Vec::<VulnerablePackage>::new()
        );
    }

    #[test]
    fn a_row_links_to_its_most_urgent_alert_and_lists_each_fix_once() {
        let opened_at = now() - Duration::days(3);
        let alert = |number: u64, severity, fixed_in: &str| DependabotAlert {
            number: AlertNumber::new(number),
            package: VulnerablePackageName::new("npm", "cross-spawn").unwrap(),
            severity,
            scope: DependencyScope::Runtime,
            fixed_in: Some(fixed_in.to_string()),
            opened_at,
            advisory: crate::Advisory {
                summary: crate::untrusted::UntrustedText::new("summary"),
                description: crate::untrusted::UntrustedText::new("description"),
            },
        };
        let rows = vulnerable_packages(
            &repo(),
            vec![
                alert(196, AlertSeverity::Medium, "7.1.0"),
                alert(200, AlertSeverity::High, "7.1.1"),
                alert(201, AlertSeverity::Low, "7.1.0"),
            ],
            now(),
        );
        assert_eq!(
            rows[0].url(),
            "https://github.com/ooloth/michaeluloth.com/security/dependabot/200"
        );
        assert_eq!(rows[0].fixed_in(), vec!["7.1.1", "7.1.0"]);
    }

    fn alert_in(
        name: &str,
        number: u64,
        severity: AlertSeverity,
        scope: DependencyScope,
    ) -> DependabotAlert {
        DependabotAlert {
            number: AlertNumber::new(number),
            package: VulnerablePackageName::new("npm", name).unwrap(),
            severity,
            scope,
            fixed_in: None,
            opened_at: now() - Duration::days(3),
            advisory: crate::Advisory {
                summary: crate::untrusted::UntrustedText::new("summary"),
                description: crate::untrusted::UntrustedText::new("description"),
            },
        }
    }

    /// A critical development-only alert and a high runtime alert rank the same, so GitHub's
    /// severity decides which leads, whichever is numbered lower.
    #[rstest::rstest]
    #[case::the_critical_alert_numbered_higher(10, 20)]
    #[case::the_critical_alert_numbered_lower(20, 10)]
    fn a_critical_development_alert_leads_a_high_runtime_one(
        #[case] high_runtime: u64,
        #[case] critical_development: u64,
    ) {
        let rows = vulnerable_packages(
            &repo(),
            vec![
                alert_in(
                    "glob",
                    high_runtime,
                    AlertSeverity::High,
                    DependencyScope::Runtime,
                ),
                alert_in(
                    "glob",
                    critical_development,
                    AlertSeverity::Critical,
                    DependencyScope::Development,
                ),
            ],
            now(),
        );

        assert_eq!(rows[0].most_urgent().number.get(), critical_development);
        assert_eq!(rows[0].severity(), AlertSeverity::Critical);
    }

    /// Medium and low alerts share the `Low` tier, where the medium one leads.
    #[test]
    fn a_medium_alert_leads_a_low_one_in_the_low_tier() {
        let rows = vulnerable_packages(
            &repo(),
            vec![
                alert_in("glob", 5, AlertSeverity::Low, DependencyScope::Runtime),
                alert_in("glob", 9, AlertSeverity::Medium, DependencyScope::Runtime),
            ],
            now(),
        );

        assert_eq!(rows[0].severity(), AlertSeverity::Medium);
        assert_eq!(
            rows[0].url(),
            "https://github.com/ooloth/michaeluloth.com/security/dependabot/9"
        );
    }

    fn cached_row() -> serde_json::Value {
        let rows = vulnerable_packages(
            &repo(),
            vec![
                alert_in("glob", 1, AlertSeverity::High, DependencyScope::Runtime),
                alert_in("glob", 2, AlertSeverity::Low, DependencyScope::Runtime),
            ],
            now(),
        );
        serde_json::to_value(&rows[0]).unwrap()
    }

    #[test]
    fn a_cached_row_reads_back_as_it_was_written() {
        let row: VulnerablePackage = serde_json::from_value(cached_row()).unwrap();

        assert_eq!(serde_json::to_value(&row).unwrap(), cached_row());
    }

    #[test]
    fn a_cached_row_with_no_alerts_is_refused_naming_the_rule() {
        let mut stored = cached_row();
        stored["alerts"] = serde_json::json!([]);

        let error = serde_json::from_value::<VulnerablePackage>(stored).unwrap_err();

        assert!(
            error.to_string().contains("npm glob holds no alerts"),
            "{error}"
        );
    }

    #[test]
    fn a_cached_row_with_another_packages_alert_is_refused_naming_it() {
        let mut stored = cached_row();
        stored["alerts"][1]["package"] =
            serde_json::to_value(VulnerablePackageName::new("npm", "minimatch").unwrap()).unwrap();

        let error = serde_json::from_value::<VulnerablePackage>(stored).unwrap_err();

        assert!(
            error.to_string().contains("alert 2 about npm minimatch"),
            "{error}"
        );
    }
}
