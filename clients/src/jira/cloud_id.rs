//! The ID Atlassian gives a Jira site, which names it in gateway URLs.

use anyhow::{bail, Context, Result};
use tokio::time::Instant;

use super::wire::WireTenant;

/// A site's cloud ID. Only the UUID form is accepted, so an odd answer cannot change the path the
/// token is sent to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct CloudId(String);

impl CloudId {
    fn parse(raw: &str) -> Result<Self> {
        let groups: Vec<&str> = raw.split('-').collect();
        let lengths: Vec<usize> = groups.iter().map(|group| group.len()).collect();
        let uuid = lengths == [8, 4, 4, 4, 12]
            && groups
                .iter()
                .all(|group| group.bytes().all(|b| b.is_ascii_hexdigit()));
        if !uuid {
            bail!("the site answered with a cloud ID that is not a UUID: {raw:?}");
        }
        Ok(Self(raw.to_ascii_lowercase()))
    }

    /// The ID as it goes in a gateway path.
    pub(super) fn as_str(&self) -> &str {
        &self.0
    }
}

/// The site's cloud ID, asked for without credentials, so the token goes only to the gateway.
/// `tenant_info` answers without them, as seen on 2026-12-17.
pub(super) async fn cloud_id(
    client: &reqwest::Client,
    tenant: &str,
    deadline: Instant,
) -> Result<CloudId> {
    let read = async {
        let response = client
            .get(format!("{tenant}/_edge/tenant_info"))
            .send()
            .await
            .context("failed to reach the Jira site")?;
        let status = response.status();
        if !status.is_success() {
            bail!("the Jira site refused the cloud ID lookup ({status})");
        }
        let tenant: WireTenant = response
            .json()
            .await
            .context("the Jira site's tenant_info is not what hub reads")?;
        CloudId::parse(&tenant.cloud_id)
    };
    tokio::time::timeout_at(deadline, read)
        .await
        .context("the cloud ID lookup did not answer in time")?
}
