//! The onboarding window (ONB-1..ONB-9). The recorder on the Hotkey step
//! renders from `HotkeyChanged`.

use onda_domain::hotkey::{GlobeKeyAction, HotkeyPreset, Shortcut, fn_key_warning};
use onda_domain::models::Catalog;
use onda_domain::onboarding::{
    Onboarding, OnboardingEnv, OnboardingStep, PERMISSION_READY_LABEL, PermissionCard,
    language_step, retention_note,
};
use onda_domain::platform::Platform;
use onda_domain::privacy_naming::PrivacyNaming;
use onda_domain::setup::try_it_placeholder;
use onda_domain::types::{ActivationMode, HistoryRetention, OutputMode};
use serde_json::json;

use super::PermissionFixButton;
use super::blood_main::{View, render_json};

/// The segmented progress bar (ONB-1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct OnboardingProgress {
    /// Capsules.
    pub total: u32,
    /// Capsules filled, up to and including the current step.
    pub filled: u32,
}

/// The selected model's running download in the wizard footer (ONB-1).
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct OnboardingDownload {
    /// Fraction in `[0, 1]`.
    pub progress: f64,
    /// "Downloading Parakeet TDT v2... 37%".
    pub label: String,
}

/// One language card (ONB-4).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct LanguageCardView {
    /// Pass to `onboarding_select_language`.
    pub code: String,
    /// Display name.
    pub name: String,
    /// Code in capitals.
    pub code_label: String,
    /// Flag emoji, or 🌐.
    pub flag: String,
    /// Check mark and accent border.
    pub selected: bool,
}

/// One permission card (ONB-6).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PermissionCardView {
    /// Title.
    pub title: String,
    /// Detail line; none once granted.
    pub detail: Option<String>,
    /// Show `ready_label` in green.
    pub granted: bool,
    /// "Ready".
    pub ready_label: String,
    /// Fix button (`fix_permission`).
    pub button: Option<PermissionFixButton>,
}

impl PermissionCardView {
    /// Builds a permission card using the running OS's typing permission guide.
    pub fn from_card(card: PermissionCard, naming: PrivacyNaming) -> Self {
        Self {
            title: card.title.to_owned(),
            detail: card.detail.map(str::to_owned),
            granted: card.granted,
            ready_label: PERMISSION_READY_LABEL.to_owned(),
            button: card.button.map(|fix| PermissionFixButton::new(fix, naming)),
        }
    }
}

/// One hotkey preset card (ONB-7).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PresetCardView {
    /// Pass to `onboarding_select_hotkey`.
    pub preset: HotkeyPreset,
    /// Keycaps.
    pub keycaps: Vec<String>,
    /// Detail, or why the preset is unavailable.
    pub detail: String,
    /// Clickable; dimmed when not.
    pub enabled: bool,
    /// Check mark and accent border.
    pub selected: bool,
    /// The Fn warning while selected (HOT-35).
    pub warning: Option<String>,
}

/// The current step's content.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "kind")]
pub enum OnboardingContent {
    /// ONB-3.
    Welcome {
        /// "Welcome to Onda".
        title: String,
        /// "On-device dictation for any app."
        subtitle: String,
    },
    /// ONB-4.
    Language {
        /// "What language do you speak?"
        title: String,
        /// "Search languages".
        search_placeholder: String,
        /// The search query (`onboarding_search_languages`).
        query: String,
        /// "Show All" / "Popular Only"
        /// (`onboarding_toggle_all_languages`); hidden while searching.
        toggle_title: Option<String>,
        /// Cards, three columns.
        cards: Vec<LanguageCardView>,
    },
    /// ONB-6.
    Permissions {
        /// "Allow access".
        title: String,
        /// Microphone card.
        microphone: PermissionCardView,
        /// Typing Access card.
        typing_access: PermissionCardView,
        /// "Use the clipboard instead" (`onboarding_use_clipboard`).
        clipboard_link: Option<String>,
    },
    /// ONB-7.
    Hotkey {
        /// "Choose a hotkey".
        title: String,
        /// The activation mode's description.
        subtitle: String,
        /// Preset cards.
        presets: Vec<PresetCardView>,
        /// The "Another shortcut" card is selected.
        custom_selected: bool,
        /// The current shortcut's keycaps when it is not a preset.
        custom_keycaps: Option<Vec<String>>,
        /// "Another shortcut" when it is a preset.
        custom_label: Option<String>,
        /// "Open Keyboard Settings" next to the Fn warning.
        open_keyboard_settings_title: String,
    },
    /// The final step while the speech engine is unavailable.
    ModelUnavailable {
        /// Current status or recovery instructions.
        title: String,
    },
    /// ONB-9.
    Ready {
        /// "You're all set".
        title: String,
        /// "Press".
        prompt_prefix: String,
        /// The hotkey's keycaps.
        keycaps: Vec<String>,
        /// "and start talking."
        prompt_suffix: String,
        /// Try-it placeholder.
        try_it_placeholder: String,
        /// "Transcripts are saved on this Mac for 1 month." when history is
        /// on.
        retention_note: Option<String>,
    },
}

#[derive(serde::Deserialize)]
#[serde(remote = "OnboardingStep")]
enum Step {
    Welcome,
    Language,
    Permissions,
    Hotkey,
    Ready,
}

/// The onboarding window view model.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct OnboardingView {
    /// Current step.
    #[serde(deserialize_with = "Step::deserialize")]
    pub step: OnboardingStep,
    /// Slide in from the trailing edge (forward) or the leading edge.
    pub forward: bool,
    /// Segmented progress; hidden on the first step.
    pub progress: Option<OnboardingProgress>,
    /// The selected model's running download.
    pub download: Option<OnboardingDownload>,
    /// "Back" is shown (`onboarding_back`).
    pub back_visible: bool,
    /// "Back".
    pub back_title: String,
    /// Why the primary button is disabled.
    pub hint: Option<String>,
    /// "Get Started", "Continue", "Finish Setup", or "Done"
    /// (`onboarding_continue`); the default action on Return.
    pub primary_title: String,
    /// The primary button is enabled.
    pub primary_enabled: bool,
    /// The step's content.
    pub content: OnboardingContent,
}

/// What the onboarding view is built from.
#[derive(Debug, Clone, Copy)]
pub struct OnboardingInputs<'a> {
    /// The wizard.
    pub wizard: &'a Onboarding,
    /// What prevents trying dictation on the final step.
    pub model_unavailable: Option<&'a str>,
    /// Download progress for the selected model.
    pub download: Option<&'a onda_domain::non_dictation_ui::ModelDownload>,
    /// Model catalog for filtering offered onboarding languages.
    pub catalog: &'a Catalog,
    /// What it reads from the app.
    pub env: &'a OnboardingEnv<'a>,
    /// The system the shell runs on: it lists the hotkey presets and says
    /// which of them need Accessibility.
    pub platform: Platform,
    /// Language search query.
    pub language_query: &'a str,
    /// "Show All" languages.
    pub show_all_languages: bool,
    /// Activation mode.
    pub activation: ActivationMode,
    /// The current shortcut.
    pub shortcut: &'a Shortcut,
    /// macOS's "Press 🌐 key to".
    pub globe: GlobeKeyAction,
    /// Save transcripts.
    pub history_enabled: bool,
    /// Keep for.
    pub retention: HistoryRetention,
    /// Output mode.
    pub output_mode: OutputMode,
}

/// Builds the onboarding view.
pub fn onboarding_view(i: OnboardingInputs<'_>) -> OnboardingView {
    let f = i.wizard.frame(i.env);
    let names = i.platform.key_names;
    let data = match f.step {
        OnboardingStep::Welcome => json!({}),
        OnboardingStep::Language => {
            let step = language_step(
                i.catalog,
                i.language_query,
                i.show_all_languages,
                i.wizard.language(),
            );
            json!({"query": i.language_query, "toggle": step.toggle_title,
                "cards": step.cards.iter().map(|c| json!({
                    "code": c.code, "name": c.name, "code_label": c.code_label,
                    "flag": c.flag, "selected": c.selected,
                })).collect::<Vec<_>>()})
        }
        OnboardingStep::Permissions => {
            let step = i.wizard.permissions(i.env);
            let naming = i.platform.privacy_naming();
            json!({"microphone": PermissionCardView::from_card(step.microphone, naming),
                "typing_access": PermissionCardView::from_card(step.typing_access, naming),
                "clipboard_link": step.clipboard_link})
        }
        OnboardingStep::Hotkey => json!({
            "subtitle": i.activation.description(), "keycaps": i.shortcut.keycaps(names),
            "access": i.env.accessibility_granted,
            "choices": i.platform.hotkey_presets.iter().map(|preset| {
                let shortcut = preset.shortcut();
                json!({"preset": preset, "keycaps": shortcut.keycaps(names), "detail": preset.detail(names),
                    "requires_access": shortcut.needs_accessibility(i.platform), "selected": shortcut == *i.shortcut,
                    "warning": fn_key_warning(&shortcut, i.globe, i.platform)})
            }).collect::<Vec<_>>(),
        }),
        OnboardingStep::Ready => json!({
            "unavailable": i.model_unavailable, "keycaps": i.shortcut.keycaps(names),
            "placeholder": try_it_placeholder(i.output_mode, names),
            "retention": retention_note(i.history_enabled, i.retention, i.platform.computer_term),
        }),
    };
    render_json(
        View::Onboarding,
        json!({
            "step": f.step, "forward": f.navigating_forward, "hint": f.hint, "primary_title": f.primary_title,
            "progress": f.progress.map(|p| json!({"total": p.total, "filled": p.filled})),
            "download": i.download.map(|d| json!({"progress": d.progress, "label": d.status})),
            "data": data,
        }),
    )
}
