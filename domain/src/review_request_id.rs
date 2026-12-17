//! The id GitHub gives one request for a review.

use serde::{Deserialize, Serialize};

/// The node id of one `ReviewRequestedEvent` on a pull request's timeline, such as
/// `RRE_lADOEPXv…`.
///
/// GitHub records each request as its own event, so asking again makes a new id while a push does
/// not (a GraphQL read of `timelineItems(itemTypes: [REVIEW_REQUESTED_EVENT])` on ooloth/hub PRs,
/// 2026-12-15). That makes it the trigger a review session is recorded against
/// (decision 037). hub relies on no format beyond its being non-empty, and never makes one up: each
/// comes from GitHub's answer or a stored copy of it.
#[derive(Clone, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct ReviewRequestId(String);

impl ReviewRequestId {
    /// Reads an id GitHub returned, or `None` when it is empty.
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        (!raw.is_empty()).then(|| Self(raw.to_string()))
    }

    /// The id as GitHub returned it.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for ReviewRequestId {
    type Error = String;

    fn try_from(raw: String) -> Result<Self, Self::Error> {
        Self::parse(&raw).ok_or_else(|| "a review request id is empty".to_string())
    }
}

impl From<ReviewRequestId> for String {
    fn from(id: ReviewRequestId) -> Self {
        id.0
    }
}

#[cfg(test)]
mod tests {
    use super::ReviewRequestId;

    #[test]
    fn an_id_is_kept_as_github_returned_it() {
        let id = ReviewRequestId::parse("RRE_lADOEPXvoM8AAAABn7bhRs8AAAAJHojxew").unwrap();
        assert_eq!(id.as_str(), "RRE_lADOEPXvoM8AAAABn7bhRs8AAAAJHojxew");
    }

    #[test]
    fn an_empty_value_is_no_request() {
        assert_eq!(ReviewRequestId::parse(""), None);
    }

    #[test]
    fn a_cached_id_reads_back_as_the_same_request() {
        let id = ReviewRequestId::parse("RRE_lADOEPXvoM8AAAABn7bhRs8AAAAJHojxew").unwrap();
        let json = serde_json::to_string(&id).unwrap();
        assert_eq!(json, "\"RRE_lADOEPXvoM8AAAABn7bhRs8AAAAJHojxew\"");
        assert_eq!(serde_json::from_str::<ReviewRequestId>(&json).unwrap(), id);
    }

    #[test]
    fn an_empty_cached_id_is_refused() {
        assert!(serde_json::from_str::<ReviewRequestId>("\"\"").is_err());
    }
}
