//! Reads `HUB_AUTO_REVIEW` from the environment.
//!
//! This is the only place hub reads that variable. `hub-tui` resolves it beside the profile at
//! startup and passes the switch down, so no deeper caller reaches for the environment.

use anyhow::{anyhow, Result};
use domain::profile::Profile;
use domain::AutoReviewSwitch;

/// The environment variable that lets a development TUI start review sessions on its own, or
/// stops any TUI from starting them.
pub const HUB_AUTO_REVIEW: &str = "HUB_AUTO_REVIEW";

/// Whether this process starts review sessions on its own, from `profile` and `HUB_AUTO_REVIEW`.
///
/// # Errors
/// Returns an error naming the variable when it is set to anything but `0` or `1`, so a typo stops hub
/// instead of silently meaning off.
pub fn from_env(profile: Profile) -> Result<AutoReviewSwitch> {
    let raw = value(std::env::var(HUB_AUTO_REVIEW))?;
    AutoReviewSwitch::parse(profile, raw.as_deref())
        .map_err(|reason| anyhow!("invalid {HUB_AUTO_REVIEW}: {reason}"))
}

/// The variable's value from what reading it returned: unset when it is not present, and an
/// error naming it when its value is not Unicode.
fn value(read: Result<String, std::env::VarError>) -> Result<Option<String>> {
    match read {
        Ok(value) => Ok(Some(value)),
        Err(std::env::VarError::NotPresent) => Ok(None),
        Err(std::env::VarError::NotUnicode(_)) => Err(anyhow!(
            "invalid {HUB_AUTO_REVIEW}: its value is not Unicode"
        )),
    }
}

#[cfg(test)]
mod tests {
    use std::env::VarError;
    use std::os::unix::ffi::OsStringExt as _;

    use super::value;

    #[test]
    fn a_value_that_is_not_unicode_stops_hub_naming_the_variable() {
        let read = Err(VarError::NotUnicode(std::ffi::OsString::from_vec(vec![
            0x31, 0xff,
        ])));
        assert_eq!(
            value(read).unwrap_err().to_string(),
            "invalid HUB_AUTO_REVIEW: its value is not Unicode"
        );
    }

    #[test]
    fn an_unset_variable_is_no_value_and_a_set_one_is_its_value() {
        assert_eq!(value(Err(VarError::NotPresent)).unwrap(), None);
        assert_eq!(value(Ok("1".to_string())).unwrap(), Some("1".to_string()));
    }
}
