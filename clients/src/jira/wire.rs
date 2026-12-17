//! Jira's answers as they arrive, before hub reads them into domain types.

use std::collections::HashMap;

use serde::Deserialize;

/// One page of a search.
#[derive(Deserialize)]
pub(super) struct WirePage<Item> {
    #[serde(default = "Vec::new")]
    pub(super) issues: Vec<Item>,
    #[serde(rename = "nextPageToken")]
    pub(super) next_page_token: Option<String>,
    #[serde(rename = "isLast")]
    pub(super) is_last: Option<bool>,
}

/// An issue from a search that asked only for keys.
#[derive(Deserialize)]
pub(super) struct WireKey {
    pub(super) key: String,
}

/// An issue from the details search.
#[derive(Deserialize)]
pub(super) struct WireIssue {
    pub(super) key: String,
    pub(super) fields: WireFields,
}

#[derive(Deserialize)]
pub(super) struct WireFields {
    pub(super) summary: String,
    pub(super) status: WireStatus,
    pub(super) issuetype: WireNamed,
    pub(super) priority: Option<WireNamed>,
    #[serde(default)]
    pub(super) labels: Vec<String>,
    pub(super) parent: Option<WireParent>,
    pub(super) duedate: Option<String>,
    pub(super) created: String,
    pub(super) assignee: Option<WireUser>,
}

#[derive(Deserialize)]
pub(super) struct WireStatus {
    pub(super) name: String,
    #[serde(rename = "statusCategory")]
    pub(super) status_category: WireCategory,
}

#[derive(Deserialize)]
pub(super) struct WireCategory {
    pub(super) key: String,
}

#[derive(Deserialize)]
pub(super) struct WireNamed {
    pub(super) name: String,
}

#[derive(Deserialize)]
pub(super) struct WireParent {
    pub(super) key: String,
    pub(super) fields: WireParentFields,
}

#[derive(Deserialize)]
pub(super) struct WireParentFields {
    pub(super) summary: String,
}

#[derive(Deserialize)]
pub(super) struct WireUser {
    #[serde(rename = "displayName")]
    pub(super) display_name: String,
}

/// A refusal's body.
#[derive(Deserialize)]
pub(super) struct WireError {
    #[serde(rename = "errorMessages", default)]
    pub(super) error_messages: Vec<String>,
    #[serde(default)]
    pub(super) errors: HashMap<String, String>,
}

/// The site's `tenant_info` answer.
#[derive(Deserialize)]
pub(super) struct WireTenant {
    #[serde(rename = "cloudId")]
    pub(super) cloud_id: String,
}
