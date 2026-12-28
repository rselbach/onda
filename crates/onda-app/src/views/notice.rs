//! The model update notice window (DL-14).

use onda_domain::migration::{Migration, NoticeChoice, NoticeShortcut};
use onda_domain::models::Catalog;
use serde::Deserialize;

use super::blood_secondary;

fn de_notice_shortcut<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<NoticeShortcut>, D::Error> {
    match Option::<String>::deserialize(d)?.as_deref() {
        None => Ok(None),
        Some("Escape") => Ok(Some(NoticeShortcut::Escape)),
        Some("Return") => Ok(Some(NoticeShortcut::Return)),
        Some(other) => Err(serde::de::Error::unknown_variant(
            other,
            &["Escape", "Return"],
        )),
    }
}

/// One notice button, left to right.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct NoticeButtonView {
    /// Title.
    pub title: String,
    /// Pass to `update_notice_choice`.
    pub choice: NoticeChoice,
    /// Escape or Return; Return is also the default, prominent button.
    #[serde(deserialize_with = "de_notice_shortcut")]
    pub shortcut: Option<NoticeShortcut>,
}

/// The update notice view model. Closing the window counts as "Not Now".
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct UpdateNotice {
    /// "Onda was updated".
    pub title: String,
    /// Selectable body; the new model name is Markdown bold (`**...**`).
    pub body: String,
    /// "Not Now", "Choose Another", "Download".
    pub buttons: Vec<NoticeButtonView>,
}

/// Builds the notice for `migration`.
pub fn update_notice(catalog: &Catalog, migration: &Migration) -> UpdateNotice {
    blood_secondary::call_json(
        &serde_json::json!({ "model_name": catalog.name(migration.to) }),
        1024,
        blood_secondary::onda_vs_notice,
    )
}
