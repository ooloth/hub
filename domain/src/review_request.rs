//! One request for my review by name, as GitHub recorded it.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::ReviewRequestId;

/// A request for my review by name: GitHub's id for it, and when GitHub recorded it, so the
/// requests waiting for an automatic review are taken oldest first, without a second lookup.
#[derive(Clone, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
pub struct ReviewRequest {
    /// GitHub's id for the request.
    pub id: ReviewRequestId,
    /// When GitHub recorded it, the event's `createdAt`.
    pub requested_at: DateTime<Utc>,
}
