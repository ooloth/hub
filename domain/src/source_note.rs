//! A fault a source recovered from while still answering.

use std::fmt;

/// A fault `source` recovered from while still answering a refresh, such as a done issue it left
/// out. It prints as `<source>: <note>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceNote {
    /// The source's name, as the report names it.
    pub source: String,
    /// What it recovered from, in a few words.
    pub note: String,
}

impl fmt::Display for SourceNote {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.source, self.note)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_note_prints_its_source_then_what_happened() {
        let note = SourceNote {
            source: "jira issues (PROJ)".to_string(),
            note: "1 issue done, left out".to_string(),
        };
        assert_eq!(
            note.to_string(),
            "jira issues (PROJ): 1 issue done, left out"
        );
    }
}
