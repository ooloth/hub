//! Running what a key starts off the loop, so the TUI keeps drawing and reading keys while it
//! waits on git, a terminal or the database (#446).

use std::future::Future;
use std::sync::Arc;

use tokio::sync::mpsc;

use crate::state::key_launch::{
    already_opening_notice, key_launch_start, opening_notice, KeyLaunchReport, KeyLaunchStart,
};
use crate::state::App;

/// What work the loop starts off itself needs from it: where each kind reports, and the
/// configuration.
pub(crate) struct Keys<'a> {
    /// Where a launch reports what became of it.
    pub(crate) launched: &'a mpsc::Sender<KeyLaunchReport>,
    /// Where `s` reports what the status bar says.
    pub(crate) shown: &'a mpsc::Sender<Option<String>>,
    /// Where an update of the repository clones reports what it found.
    pub(crate) clones: &'a mpsc::Sender<crate::ClonesUpdated>,
    /// The configuration, shared with the tasks.
    pub(crate) config: &'a Arc<config::Config>,
}

/// Starts `work`, which opens the window labelled `label` and returns what the status bar says,
/// off the loop, unless a key is already opening that window. It reports back however it ends,
/// a panic included, so the window never stays marked as opening.
pub(crate) fn spawn(
    app: &mut App,
    launched: &mpsc::Sender<KeyLaunchReport>,
    label: String,
    work: impl Future<Output = Option<String>> + Send + 'static,
) {
    match key_launch_start(&app.data.opening, &label) {
        KeyLaunchStart::AlreadyOpening => app.ui.flash = Some(already_opening_notice(&label)),
        KeyLaunchStart::Start => {
            let _ = app.data.opening.insert(label.clone());
            app.ui.flash = Some(opening_notice(&label));
            let launched = launched.clone();
            drop(tokio::spawn(async move {
                let notice = match tokio::spawn(work).await {
                    Ok(notice) => notice,
                    Err(err) => Some(format!("opening {label} stopped: {err}")),
                };
                let _ = launched.send(KeyLaunchReport { label, notice }).await;
            }));
        }
    }
}
