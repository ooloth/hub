//! The windows hub opens beside the TUI, in whichever of tmux or Rex encloses it.

mod detect;
mod process;
mod rex;
mod tmux;
mod window;

pub(crate) use window::{
    claim, claim_quietly, launch_notice, show, show_notice, tabs, window_name, QuietClaim,
    VacantWindow, WindowClaim, WindowPlace,
};
