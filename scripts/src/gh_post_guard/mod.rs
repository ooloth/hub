//! Refuses `gh` calls that would publish a term banned from hub.

/// Where the text a publishing call would post comes from.
mod body_source;
/// Reading the hook's request and phrasing its decision.
mod hook_io;
/// The guard as a whole: request in, decision out.
mod respond;
/// Whether a call may run, and why not.
mod verdict;

pub(crate) use respond::run;
