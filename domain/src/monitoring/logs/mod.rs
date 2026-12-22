//! How the entries a log query returned become kinds of error, step by step.

/// Occurrences a capped read cut through, which are left out of the tally.
pub mod cut_off;
/// The entries a query returned, and whether they were all it matched.
pub mod entries;
/// The lines naming a traceback's exception, which some platforms log apart from it.
pub mod exception_lines;
/// What makes two occurrences the same kind: a name, and a signature with its values removed.
pub mod kinds;
/// Entries joined back into the occurrences they were written as.
pub mod occurrences;
/// Occurrences counted by kind, with their recent times and examples.
pub mod tally;
