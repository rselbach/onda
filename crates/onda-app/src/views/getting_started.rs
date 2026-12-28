//! The Getting Started page (WIN-4..WIN-7).

use super::{SettingsGuideView, blood_secondary};
use onda_domain::hotkey::KeyNames;
use onda_domain::privacy_naming::PrivacyNaming;
use onda_domain::setup::{
    SetupAction, SetupChecklist, SetupStepId, SetupStepStatus, try_it_placeholder,
};
use onda_domain::types::OutputMode;

fn de_step_id<'de, D: serde::Deserializer<'de>>(d: D) -> Result<SetupStepId, D::Error> {
    blood_secondary::de_variant(
        d,
        &["Microphone", "Accessibility", "SpeechModel"],
        |s| match s {
            "Microphone" => Some(SetupStepId::Microphone),
            "Accessibility" => Some(SetupStepId::Accessibility),
            "SpeechModel" => Some(SetupStepId::SpeechModel),
            _ => None,
        },
    )
}

fn de_step_status<'de, D: serde::Deserializer<'de>>(d: D) -> Result<SetupStepStatus, D::Error> {
    blood_secondary::de_variant(d, &["Complete", "NeedsAction", "InProgress"], |s| match s {
        "Complete" => Some(SetupStepStatus::Complete),
        "NeedsAction" => Some(SetupStepStatus::NeedsAction),
        "InProgress" => Some(SetupStepStatus::InProgress),
        _ => None,
    })
}

/// One checklist row (WIN-5).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ChecklistRow {
    /// Which requirement.
    #[serde(deserialize_with = "de_step_id")]
    pub step: SetupStepId,
    /// Row title.
    pub title: String,
    /// Status, which also picks the icon: green check, orange exclamation,
    /// blue down-arrow.
    #[serde(deserialize_with = "de_step_status")]
    pub status: SetupStepStatus,
    /// Message, shown only while not complete.
    pub message: Option<String>,
    /// Button, only when the row needs action.
    pub button: Option<ChecklistButton>,
}

/// A checklist row's button; pass `action` to `setup_action`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ChecklistButton {
    /// Title.
    pub title: String,
    /// What it does.
    pub action: SetupAction,
    /// How to walk the user through System Settings once it opens.
    pub guide: Option<SettingsGuideView>,
}

/// The Getting Started page view model.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct GettingStartedPage {
    /// Green "Onda is ready" line on top, when every row is complete.
    pub ready_line: Option<String>,
    /// Microphone, Accessibility, Speech Model. A permission the system
    /// does not have has no row.
    pub steps: Vec<ChecklistRow>,
    /// "Run Setup Again".
    pub run_setup_again_title: String,
    /// "Press", before the keycaps (WIN-6).
    pub try_it_prefix: String,
    /// The hotkey's keycaps.
    pub keycaps: Vec<String>,
    /// "and speak.", after the keycaps.
    pub try_it_suffix: String,
    /// The try-it field's placeholder for the output mode.
    pub try_it_placeholder: String,
}

/// Builds the page from the resolved checklist.
pub fn getting_started_page(
    checklist: &SetupChecklist,
    keycaps: Vec<String>,
    output_mode: OutputMode,
    names: &KeyNames,
    naming: PrivacyNaming,
) -> GettingStartedPage {
    let steps: Vec<_> = checklist
        .steps
        .iter()
        .map(|step| {
            serde_json::json!({
                "step": step.id,
                "title": step.title,
                "status": step.status,
                "message": step.message,
                "button": step.button.map(|button| ChecklistButton {
                    title: button.title.to_owned(),
                    action: button.action,
                    guide: button
                        .action
                        .permission_fix()
                        .and_then(|fix| fix.settings_guide(naming))
                        .map(SettingsGuideView::from_guide),
                }),
            })
        })
        .collect();
    blood_secondary::call_json(
        &serde_json::json!({
            "steps": steps,
            "keycaps": keycaps,
            "try_it_placeholder": try_it_placeholder(output_mode, names),
        }),
        4096,
        blood_secondary::onda_vs_getting_started,
    )
}
