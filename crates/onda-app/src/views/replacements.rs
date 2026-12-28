//! The Replacements page (REP-8..REP-11).

use super::blood_secondary;

/// One rule row (REP-9), with the trigger text exactly as typed.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ReplacementRowView {
    /// Pass to the row commands.
    pub id: String,
    /// Comma-separated triggers, raw.
    pub triggers: String,
    /// Replacement text.
    pub replacement: String,
}

/// The Replacements page view model.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ReplacementsPage {
    /// "Instant Replacement".
    pub title: String,
    /// The empty-state caption when there are no rows (REP-8).
    pub empty_caption: Option<String>,
    /// Rows in order.
    pub rows: Vec<ReplacementRowView>,
    /// Bumped when rows are reloaded, added, or deleted, never on typing:
    /// rebind text fields only when it changes.
    pub revision: u64,
    /// "Replace".
    pub replace_label: String,
    /// "With".
    pub with_label: String,
    /// "greendale, greendale cc".
    pub triggers_placeholder: String,
    /// "Greendale Community College".
    pub replacement_placeholder: String,
    /// "Delete Rule".
    pub delete_title: String,
    /// "Add Rule".
    pub add_title: String,
    /// Footer.
    pub footer: String,
}

/// Builds the page.
pub fn replacements_page(rows: Vec<ReplacementRowView>, revision: u64) -> ReplacementsPage {
    blood_secondary::call_json(
        &serde_json::json!({ "rows": rows, "revision": revision }),
        2048,
        blood_secondary::onda_vs_replacements,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rep_11_footer_copy() {
        assert_eq!(
            replacements_page(Vec::new(), 0).footer,
            "Runs after transcription and post-processing, right before Onda types. Matching \
             ignores case and only hits whole words. Separate several phrases with commas. \
             Leave With empty to delete the phrase, such as \"um\" or \"you know\"."
        );
    }
}
