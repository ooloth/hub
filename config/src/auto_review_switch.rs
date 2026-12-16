//! Reads `HUB_AUTO_REVIEW` from the environment.
//!
//! This is the only place hub reads that variable. `hub-tui` resolves it beside the profile at
//! startup and passes the switch down, so no deeper caller reaches for the environment.

use anyhow::{anyhow, Result};
use domain::profile::Profile;
use domain::AutoReviewSwitch;

/// The environment variable that lets a development TUI start review sessions on its own.
pub const HUB_AUTO_REVIEW: &str = "HUB_AUTO_REVIEW";

/// Whether this process starts review sessions on its own, from `profile` and `HUB_AUTO_REVIEW`.
///
/// # Errors
/// Returns an error naming the variable when it is set to anything but `1`, so a typo stops hub
/// instead of silently meaning off.
pub fn from_env(profile: Profile) -> Result<AutoReviewSwitch> {
    let raw = std::env::var(HUB_AUTO_REVIEW).ok();
    AutoReviewSwitch::parse(profile, raw.as_deref())
        .map_err(|reason| anyhow!("invalid {HUB_AUTO_REVIEW}: {reason}"))
}
