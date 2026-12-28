//! The Post-Processing page (CLN-24..CLN-27) and its model sheet.

use std::fmt;

use onda_domain::cleanup::{
    CleanupError, CleanupModel, CleanupPrompt, CleanupProvider, LocalModelStatus, ModelListing,
    SYSTEM_PROMPT, TEST_FAILED_TITLE,
};
use onda_domain::platform::Platform;

use super::{AlertView, ButtonView, ToggleView};

/// The caption under the model picker (CLN-26).
fn caption(provider: CleanupProvider, platform: Platform) -> String {
    let store = platform.secret_store_term;
    let computer = platform.computer_term;
    match provider {
        CleanupProvider::Local => format!(
            "Post-processing runs locally on this {computer} with Coot Scribe 0.8B \
             (English only); your transcript never leaves it. Falls back to the raw transcript \
             if the model isn't downloaded or fails."
        ),
        CleanupProvider::OpenRouter => format!(
            "Cloud post-processing sends your transcript to OpenRouter and the selected model \
             provider for processing. Onda asks OpenRouter to use only providers that don't \
             retain your transcript. The API key is stored in your {store}, not in \
             preferences. Falls back to the raw transcript if the request fails."
        ),
        CleanupProvider::AppleIntelligence => format!(
            "Post-processing runs on this {computer} with Apple Intelligence; your transcript \
             never leaves it. Falls back to the raw transcript if the model is unavailable or \
             the request fails."
        ),
        CleanupProvider::DeepSeek => format!(
            "Cloud post-processing sends your transcript to DeepSeek for processing. \
             The API key is stored in your {store}, not in preferences. Falls back to the raw \
             transcript if the request fails."
        ),
        CleanupProvider::Fireworks => format!(
            "Cloud post-processing sends your transcript to Fireworks AI for processing. \
             Fireworks says it doesn't retain prompts or outputs from its serverless models. \
             The API key is stored in your {store}, not in preferences. Falls back to the raw \
             transcript if the request fails."
        ),
    }
}

/// The line under the provider's name in the sheet: where the transcript
/// goes.
fn privacy_note(provider: CleanupProvider, platform: Platform) -> String {
    match provider {
        CleanupProvider::Local => format!(
            "Runs locally on this {} with Coot Scribe 0.8B (English only · ~535MB). \
             Your transcript never leaves it.",
            platform.computer_term
        ),
        CleanupProvider::OpenRouter => {
            "Your transcript goes to OpenRouter and the model's provider. Onda asks for \
             providers that don't retain it."
                .to_owned()
        }
        CleanupProvider::DeepSeek => "Your transcript goes to DeepSeek for processing.".to_owned(),
        CleanupProvider::Fireworks => {
            "Your transcript goes to Fireworks AI, which says it doesn't retain prompts or \
             outputs."
                .to_owned()
        }
        CleanupProvider::AppleIntelligence => format!(
            "Runs on this {} with Apple Intelligence. Your transcript never leaves it.",
            platform.computer_term
        ),
    }
}

/// Why the provider's list is not showing, in the sheet.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(tag = "kind")]
pub enum ModelsNotice {
    /// The provider lists only with a key and none is stored. A request,
    /// not a failure: show it plainly.
    NeedsKey {
        /// "Enter your Fireworks AI API key to see its models."
        text: String,
    },
    /// The listing failed; show it in red.
    Failed {
        /// "Couldn't load OpenRouter models: OpenRouter returned HTTP 503."
        text: String,
    },
}

/// What a failed listing shows in the sheet. A provider that lists only
/// with a key asks for one instead of reporting an error.
pub fn models_notice(provider: CleanupProvider, error: &CleanupError) -> ModelsNotice {
    let name = provider.display_name();
    match error {
        CleanupError::MissingKey => ModelsNotice::NeedsKey {
            text: format!("Enter your {name} API key to see its models."),
        },
        _ => ModelsNotice::Failed {
            text: format!("Couldn't load {name} models: {}", error.describe(provider)),
        },
    }
}

/// The API key field (CLN-25). `Debug` never prints the key (CLN-8).
#[derive(Clone, PartialEq, Eq, serde::Serialize)]
pub struct ApiKeyFieldView {
    /// "API key", beside the field.
    pub label: String,
    /// "OpenRouter API key".
    pub placeholder: String,
    /// The field text as the core knows it. Replace the field's contents
    /// only when `revision` changes (the stored key finished loading), so
    /// typing is never overwritten.
    #[serde(skip_serializing)]
    pub text: String,
    /// Bumped when the core replaces `text`.
    pub revision: u64,
    /// The stored key is loading.
    pub loading: bool,
    /// Inline Keychain error in red, e.g. "Keychain read failed (OSStatus
    /// -25293)." (CLN-24).
    pub error: Option<String>,
    /// "Stored in your system keychain.", under the field.
    pub note: String,
    /// "Get a key": opens `get_key_url` in the browser.
    pub get_key_title: String,
    /// The provider's page for creating a key.
    pub get_key_url: String,
}

impl ApiKeyFieldView {
    /// `provider`'s key field, empty and idle; `None` for a provider that
    /// uses no key. The note names `platform`'s secret store.
    pub fn for_provider(provider: CleanupProvider, platform: Platform) -> Option<Self> {
        let url = provider.key_url()?;
        Some(Self {
            label: "API key".to_owned(),
            placeholder: format!("{} API key", provider.display_name()),
            text: String::new(),
            revision: 0,
            loading: false,
            error: None,
            note: format!("Stored in your {}.", platform.secret_store_term),
            get_key_title: "Get a key".to_owned(),
            get_key_url: url.to_owned(),
        })
    }
}

impl fmt::Debug for ApiKeyFieldView {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ApiKeyFieldView")
            .field("text", &"<redacted>")
            .field("revision", &self.revision)
            .field("loading", &self.loading)
            .field("error", &self.error)
            .finish_non_exhaustive()
    }
}

/// One provider entry in the sheet's sidebar.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct CleanupProviderOption {
    /// Value for `select_dialog_provider`; also names its bundled logo,
    /// `<id>.svg` or `<id>-light.svg` and `<id>-dark.svg`.
    pub id: String,
    /// Display name.
    pub name: String,
    /// An SF Symbol to show when the provider has no bundled logo.
    pub system_symbol: Option<String>,
    /// The provider cleanup uses now; mark it.
    pub in_use: bool,
}

/// One model row in the sheet.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct CleanupModelOption {
    /// Value for `select_cleanup_model`.
    pub slug: String,
    /// Display name.
    pub name: String,
    /// The ID to show beside the name: the slug without the part every
    /// model of the provider shares. Absent when it would repeat the name,
    /// and for a provider with one fixed model.
    pub short_id: Option<String>,
}

/// A titled run of model rows.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct CleanupModelGroup {
    /// "Recommended", "Custom", or "All models".
    pub title: String,
    /// The rows, in display order.
    pub models: Vec<CleanupModelOption>,
}

/// Status and controls for Onda's downloadable local cleanup model.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct LocalModelView {
    /// Display name, e.g. "Coot Scribe 0.8B".
    pub name: String,
    /// Size and language summary, e.g. "English only · ~535MB".
    pub detail: String,
    /// `"not_downloaded"`, `"downloading"`, or `"ready"`.
    pub status: String,
    /// Whole percentage (`0..=100`) while downloading.
    pub progress_percent: Option<u8>,
    /// Inline error from the last download or delete failure.
    pub error: Option<String>,
    /// Whether the delete confirmation controls are visible.
    pub confirming_delete: bool,
}

/// The model sheet: pick a provider, set its key, and click the model to
/// use.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ProvidersDialog {
    /// "Choose Model".
    pub title: String,
    /// The sidebar, in order: every provider this Mac offers.
    pub providers: Vec<CleanupProviderOption>,
    /// The provider whose pane shows.
    pub selected_provider: String,
    /// Its name, heading the pane.
    pub provider_name: String,
    /// Where the transcript goes with this provider, under its name.
    pub privacy_note: String,
    /// The provider's API key field; absent for a provider that uses no
    /// key.
    pub key: Option<ApiKeyFieldView>,
    /// Download / delete controls when the Local Model pane is open.
    pub local_model: Option<LocalModelView>,
    /// Why the provider cannot run now, e.g. "Turn on Apple Intelligence in
    /// System Settings…"; shown above its models.
    pub status_message: Option<String>,
    /// The provider's models: curated, then the model in use when it is a
    /// typed ID, then the rest of the provider's list by name. Empty groups
    /// are left out.
    pub model_groups: Vec<CleanupModelGroup>,
    /// The model in use, when it belongs to this provider; clicking a row
    /// sends `select_cleanup_model`.
    pub selected_model: Option<String>,
    /// Placeholder for the one field above the list. Its text filters rows
    /// by name or slug in the shell; text that matches no slug offers a
    /// row that sends it to `select_cleanup_model`.
    pub search_placeholder: String,
    /// Caption on that row, under the typed ID.
    pub use_id_caption: String,
    /// "Refresh Models"; absent for a provider with one fixed model, which
    /// also hides the search field; disabled while a listing runs.
    pub refresh_models: Option<ButtonView>,
    /// A listing is running: show a spinner next to the refresh button and,
    /// with `loading_title`, a row above the list.
    pub models_loading: bool,
    /// "Loading models…".
    pub loading_title: String,
    /// Why the list is missing, under the search field.
    pub models_notice: Option<ModelsNotice>,
    /// "In use", before the model and provider cleanup uses now.
    pub in_use_label: String,
    /// That model, by name; it may belong to another provider's pane.
    pub in_use_model: String,
    /// That provider, by name.
    pub in_use_provider: String,
    /// "Done"; sends `close_providers_dialog`.
    pub done_title: String,
}

/// A finished test (CLN-27), selectable.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct CleanupTestResult {
    /// "Said: <sample>".
    pub said: String,
    /// "Result: <output>".
    pub result: String,
}

/// The prompt sheet: the whole prompt as an editable draft. Nothing is
/// saved until "Save"; "Cancel" discards the draft.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct PromptEditorView {
    /// "Post-processing prompt".
    pub title: String,
    /// What a custom prompt does, under the title.
    pub intro: String,
    /// "Prompt instructions", above the editor.
    pub label: String,
    /// What the draft is: "Onda default" or "Custom".
    pub badge: String,
    /// The draft as the core knows it. Replace the editor's contents only
    /// when `revision` changes (the sheet opened, or "Restore Default"), so
    /// typing is never overwritten.
    pub text: String,
    /// Bumped when the core replaces `text`.
    pub revision: u64,
    /// Under the editor: "No changes", "Unsaved changes", what to do about
    /// a blank draft, or why a save failed.
    pub status: String,
    /// `status` is a problem; show it in red.
    pub status_is_error: bool,
    /// "4,216 characters".
    pub character_count: String,
    /// "What the model receives"; discloses `help`.
    pub help_title: String,
    /// How the transcript and app name reach the model.
    pub help: String,
    /// "Restore Default": sends `restore_default_prompt`, which puts Onda's
    /// prompt in the draft. Disabled while the draft is that prompt.
    pub restore: ButtonView,
    /// "Cancel"; sends `cancel_prompt_editor`.
    pub cancel_title: String,
    /// "Save": sends `save_prompt`. Disabled while the draft is blank or is
    /// the prompt in use.
    pub save: ButtonView,
}

/// The "Prompt" section: the one prompt every provider and model gets.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct PromptSummaryView {
    /// "Prompt".
    pub title: String,
    /// "Onda default" or "Custom prompt"; clicking the row sends
    /// `open_prompt_editor`.
    pub name: String,
    /// "Instructions for cleaning up your dictation".
    pub subtitle: String,
    /// The start of the prompt in use, as one line; show up to three lines.
    pub preview: String,
    /// "Used for all post-processing models."
    pub caption: String,
    /// What the last save did, e.g. "Custom prompt saved. Applies to your
    /// next dictation."
    pub status: Option<String>,
    /// The prompt sheet, while open.
    pub editor: Option<PromptEditorView>,
}

/// What shows while post-processing is on (CLN-26).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct PostProcessingDetails {
    /// "Model"; clicking the row sends `open_providers_dialog`.
    pub model_label: String,
    /// The provider in use, e.g. "Local Model" or "OpenRouter".
    pub provider_name: String,
    /// The model in use (CLN-21), by name.
    pub model_name: String,
    /// The model sheet, while open.
    pub dialog: Option<ProvidersDialog>,
    /// The privacy caption.
    pub caption: String,
    /// Download status and action block when `Local Model` is active.
    pub local_model: Option<LocalModelView>,
    /// The prompt in use and its sheet; hidden for providers with a fixed
    /// trained prompt (such as Local Model).
    pub prompt: Option<PromptSummaryView>,
    /// "Test with Sample Text"; disabled while a test runs or while the
    /// local model is not downloaded.
    pub test_button: ButtonView,
    /// Show a small spinner next to the button.
    pub test_running: bool,
    /// The last finished test.
    pub test_result: Option<CleanupTestResult>,
    /// "Test Failed" alert; dismiss with `dismiss_cleanup_test_error`.
    pub test_error: Option<AlertView>,
}

/// The Post-Processing page view model.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct PostProcessingPage {
    /// "Post-process transcripts".
    pub enabled: ToggleView,
    /// Shown only while the toggle is on.
    pub details: Option<PostProcessingDetails>,
}

/// What the page is built from.
#[derive(Debug, Clone, Copy)]
pub struct PostProcessingInputs<'a> {
    /// `postProcessingEnabled`.
    pub enabled: bool,
    /// No provider when the stored selection cannot be read.
    pub provider: Option<CleanupProvider>,
    /// The model actually used.
    pub model: &'a CleanupModel,
    /// The models the provider listed, for the model's name; empty until a
    /// listing finishes.
    pub listed_models: &'a [CleanupModel],
    /// The model sheet, while open.
    pub dialog: Option<ProvidersDialogInputs<'a>>,
    /// `cleanupPrompt`: the prompt in use.
    pub prompt: &'a CleanupPrompt,
    /// The prompt sheet's draft, while open.
    pub prompt_draft: Option<PromptDraftInputs<'a>>,
    /// What the last prompt save did.
    pub prompt_status: Option<&'a str>,
    /// A test is running.
    pub test_running: bool,
    /// The last finished test.
    pub test_result: Option<&'a CleanupTestResult>,
    /// The last test error message.
    pub test_error: Option<&'a str>,
    /// Availability of the downloadable local cleanup model.
    pub local_status: LocalModelStatus,
    /// Download progress in `[0, 1]` while the local model is downloading.
    pub local_progress: Option<f64>,
    /// Inline error from the last local model download or delete failure.
    pub local_error: Option<&'a str>,
    /// Whether the user is confirming deletion of the local model.
    pub local_confirm_delete: bool,
    /// The system Onda runs on, for the copy that names it.
    pub platform: Platform,
}

/// What the prompt sheet is built from.
#[derive(Debug, Clone, Copy)]
pub struct PromptDraftInputs<'a> {
    /// The unsaved text, exactly as typed.
    pub text: &'a str,
    /// Bumped when the core replaced the text.
    pub revision: u64,
    /// Why the last "Save" failed, until the draft changes.
    pub save_error: Option<&'a str>,
}

/// What the model sheet is built from.
#[derive(Debug, Clone, Copy)]
pub struct ProvidersDialogInputs<'a> {
    /// The provider whose pane shows.
    pub provider: CleanupProvider,
    /// The providers the sidebar lists, in order.
    pub offered: &'a [CleanupProvider],
    /// Why the provider cannot run now.
    pub status_message: Option<&'a str>,
    /// The models it listed; empty until a listing finishes.
    pub listed_models: &'a [CleanupModel],
    /// A listing is running.
    pub models_loading: bool,
    /// Why its list is missing.
    pub models_notice: Option<&'a ModelsNotice>,
    /// The key field, for a provider that uses a key.
    pub key: Option<&'a ApiKeyFieldView>,
}

// a typed ID takes the provider's name for it once listed
fn model_name<'a>(model: &'a CleanupModel, listed: &'a [CleanupModel]) -> &'a str {
    let named = listed.iter().find(|listed| listed.slug == model.slug);
    &named.unwrap_or(model).display_name
}

fn option(provider: CleanupProvider, model: &CleanupModel) -> CleanupModelOption {
    let short_id = provider.short_model_id(&model.slug);
    let shows_id = provider.model_listing() != ModelListing::None && short_id != model.display_name;
    CleanupModelOption {
        slug: model.slug.clone().into_owned(),
        name: model.display_name.clone().into_owned(),
        short_id: shows_id.then(|| short_id.to_owned()),
    }
}

fn model_groups(
    inputs: &ProvidersDialogInputs<'_>,
    selected: Option<&CleanupModel>,
) -> Vec<CleanupModelGroup> {
    let provider = inputs.provider;
    let listed = inputs.listed_models;
    let option = |model| option(provider, model);
    // a typed ID the provider does not list still shows, so it stays visible
    // as the selection
    let custom = selected
        .filter(|model| {
            !provider.is_curated(&model.slug) && !listed.iter().any(|m| m.slug == model.slug)
        })
        .map(option)
        .into_iter()
        .collect();
    let rest = listed
        .iter()
        .filter(|model| !provider.is_curated(&model.slug))
        .map(option)
        .collect();
    let groups = [
        (
            "Recommended",
            provider.curated_models().iter().map(option).collect(),
        ),
        ("Custom", custom),
        ("All models", rest),
    ];
    groups
        .into_iter()
        .filter(|(_, models): &(&str, Vec<CleanupModelOption>)| !models.is_empty())
        .map(|(title, models)| CleanupModelGroup {
            title: title.to_owned(),
            models,
        })
        .collect()
}

fn local_model_view(inputs: &PostProcessingInputs<'_>) -> LocalModelView {
    let status = match inputs.local_status {
        LocalModelStatus::NotDownloaded => "not_downloaded",
        LocalModelStatus::Downloading => "downloading",
        LocalModelStatus::Ready => "ready",
    };
    let progress_percent = (inputs.local_status == LocalModelStatus::Downloading).then(|| {
        let fraction = inputs.local_progress.unwrap_or(0.0).clamp(0.0, 1.0);
        (fraction * 100.0).round() as u8
    });
    LocalModelView {
        name: CleanupProvider::Local
            .default_model()
            .display_name
            .clone()
            .into_owned(),
        detail: "English only · ~535MB".to_owned(),
        status: status.to_owned(),
        progress_percent,
        error: inputs.local_error.map(str::to_owned),
        confirming_delete: inputs.local_confirm_delete,
    }
}

fn providers_dialog(
    page: &PostProcessingInputs<'_>,
    inputs: &ProvidersDialogInputs<'_>,
) -> ProvidersDialog {
    let provider = inputs.provider;
    // the model in use shows as the selection only in its provider's pane
    let selected = (Some(provider) == page.provider).then_some(page.model);
    ProvidersDialog {
        title: "Choose Model".to_owned(),
        providers: inputs
            .offered
            .iter()
            .map(|offered| CleanupProviderOption {
                id: offered.id().to_owned(),
                name: offered.display_name().to_owned(),
                // Apple's mark ships with the OS as a symbol
                system_symbol: offered
                    .is_apple_intelligence()
                    .then(|| "apple.intelligence".to_owned()),
                in_use: Some(*offered) == page.provider,
            })
            .collect(),
        selected_provider: provider.id().to_owned(),
        provider_name: provider.display_name().to_owned(),
        privacy_note: privacy_note(provider, page.platform),
        key: inputs.key.cloned(),
        local_model: provider.is_local_model().then(|| local_model_view(page)),
        status_message: inputs.status_message.map(str::to_owned),
        model_groups: model_groups(inputs, selected),
        selected_model: selected.map(|model| model.slug.clone().into_owned()),
        search_placeholder: "Search or enter a model ID".to_owned(),
        use_id_caption: "Use as model ID".to_owned(),
        refresh_models: (provider.model_listing() != ModelListing::None)
            .then(|| ButtonView::new("Refresh Models", !inputs.models_loading)),
        models_loading: inputs.models_loading,
        loading_title: "Loading models…".to_owned(),
        models_notice: inputs.models_notice.cloned(),
        in_use_label: "In use".to_owned(),
        in_use_model: page
            .provider
            .map_or("None", |_| model_name(page.model, page.listed_models))
            .to_owned(),
        in_use_provider: page
            .provider
            .map_or("Unknown provider", CleanupProvider::display_name)
            .to_owned(),
        done_title: "Done".to_owned(),
    }
}

/// Most characters of the prompt the page shows as its preview.
const PROMPT_PREVIEW_CHARS: usize = 400;

/// What a prompt save did, for the line it leaves on the page.
pub fn prompt_saved_text(saved: &CleanupPrompt) -> &'static str {
    match saved.custom() {
        Some(_) => "Custom prompt saved. Applies to your next dictation.",
        None => "Default prompt restored.",
    }
}

// one line: runs of whitespace collapse, and a long prompt is cut
fn prompt_preview(prompt: &str) -> String {
    let one_line = prompt.split_whitespace().collect::<Vec<_>>().join(" ");
    match one_line.char_indices().nth(PROMPT_PREVIEW_CHARS) {
        Some((cut, _)) => format!("{}…", &one_line[..cut]),
        None => one_line,
    }
}

// "4,216 characters"
fn character_count(text: &str) -> String {
    let count = text.chars().count();
    let digits = count.to_string();
    let mut grouped = String::new();
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(digit);
    }
    match count {
        1 => "1 character".to_owned(),
        _ => format!("{grouped} characters"),
    }
}

fn prompt_editor(saved: &CleanupPrompt, draft: &PromptDraftInputs<'_>) -> PromptEditorView {
    let blank = draft.text.trim().is_empty();
    let changed = draft.text != saved.text();
    let is_default = draft.text == SYSTEM_PROMPT;
    let (status, status_is_error) = match draft.save_error {
        _ if blank => ("Enter a prompt or restore the default.".to_owned(), true),
        Some(error) => (error.to_owned(), true),
        None if changed => ("Unsaved changes".to_owned(), false),
        None => ("No changes".to_owned(), false),
    };
    PromptEditorView {
        title: "Post-processing prompt".to_owned(),
        intro: "Control how Onda cleans up your dictation. Your prompt replaces the default \
                instructions for every post-processing model."
            .to_owned(),
        label: "Prompt instructions".to_owned(),
        badge: if is_default { "Onda default" } else { "Custom" }.to_owned(),
        text: draft.text.to_owned(),
        revision: draft.revision,
        status,
        status_is_error,
        character_count: character_count(draft.text),
        help_title: "What the model receives".to_owned(),
        help: "Onda sends your instructions with the dictated text inside <transcript> tags. \
               It may also include a \"Dictating into:\" line naming the app. Tell the model to \
               return only the text you want to insert."
            .to_owned(),
        restore: ButtonView::new("Restore Default", !is_default),
        cancel_title: "Cancel".to_owned(),
        save: ButtonView::new("Save", !blank && changed),
    }
}

fn prompt_summary(inputs: &PostProcessingInputs<'_>) -> PromptSummaryView {
    let prompt = inputs.prompt;
    PromptSummaryView {
        title: "Prompt".to_owned(),
        name: match prompt.custom() {
            Some(_) => "Custom prompt",
            None => "Onda default",
        }
        .to_owned(),
        subtitle: "Instructions for cleaning up your dictation".to_owned(),
        preview: prompt_preview(prompt.text()),
        caption: "Used for all post-processing models.".to_owned(),
        status: inputs.prompt_status.map(str::to_owned),
        editor: inputs
            .prompt_draft
            .as_ref()
            .map(|draft| prompt_editor(prompt, draft)),
    }
}

/// Builds the page.
pub fn post_processing_page(inputs: PostProcessingInputs<'_>) -> PostProcessingPage {
    let provider = inputs.provider;
    let local_active = provider.is_some_and(CleanupProvider::is_local_model);
    let can_test = provider.is_some()
        && !inputs.test_running
        && (!local_active || inputs.local_status == LocalModelStatus::Ready);
    PostProcessingPage {
        enabled: ToggleView::new("Post-process transcripts", inputs.enabled, true),
        details: inputs.enabled.then(|| PostProcessingDetails {
            model_label: "Model".to_owned(),
            provider_name: provider
                .map_or("Unknown provider", CleanupProvider::display_name)
                .to_owned(),
            model_name: provider
                .map_or("Choose a model", |_| {
                    model_name(inputs.model, inputs.listed_models)
                })
                .to_owned(),
            dialog: inputs
                .dialog
                .as_ref()
                .map(|dialog| providers_dialog(&inputs, dialog)),
            caption: provider.map_or_else(
                || {
                    "Onda doesn't recognize the saved provider. Choose a model to resume post-processing."
                        .to_owned()
                },
                |provider| caption(provider, inputs.platform),
            ),
            local_model: local_active.then(|| local_model_view(&inputs)),
            prompt: provider
                .is_none_or(CleanupProvider::supports_custom_prompt)
                .then(|| prompt_summary(&inputs)),
            test_button: ButtonView::new("Test with Sample Text", can_test),
            test_running: inputs.test_running,
            test_result: inputs.test_result.cloned(),
            test_error: inputs.test_error.map(|message| AlertView {
                title: TEST_FAILED_TITLE.to_owned(),
                message: message.to_owned(),
            }),
        }),
    }
}

#[cfg(test)]
mod tests {
    use onda_domain::cleanup::CLEANUP_MODELS;
    use onda_domain::privacy_naming::PrivacyNaming;

    use super::*;

    fn macos() -> Platform {
        Platform::macos(PrivacyNaming::Accessibility)
    }

    static DEFAULT_PROMPT: std::sync::LazyLock<CleanupPrompt> =
        std::sync::LazyLock::new(CleanupPrompt::default);

    fn custom(text: &str) -> CleanupPrompt {
        CleanupPrompt::from_text(text).expect("a prompt with text")
    }

    fn key() -> ApiKeyFieldView {
        ApiKeyFieldView::for_provider(CleanupProvider::OpenRouter, macos())
            .expect("OpenRouter uses a key")
    }

    fn inputs<'a>(model: &'a CleanupModel, listed: &'a [CleanupModel]) -> PostProcessingInputs<'a> {
        PostProcessingInputs {
            enabled: true,
            provider: Some(CleanupProvider::OpenRouter),
            model,
            listed_models: listed,
            dialog: None,
            prompt: &DEFAULT_PROMPT,
            prompt_draft: None,
            prompt_status: None,
            test_running: false,
            test_result: None,
            test_error: None,
            local_status: LocalModelStatus::NotDownloaded,
            local_progress: None,
            local_error: None,
            local_confirm_delete: false,
            platform: macos(),
        }
    }

    fn dialog_inputs<'a>(
        listed: &'a [CleanupModel],
        key: &'a ApiKeyFieldView,
    ) -> ProvidersDialogInputs<'a> {
        ProvidersDialogInputs {
            provider: CleanupProvider::OpenRouter,
            offered: &CleanupProvider::ALL,
            status_message: None,
            listed_models: listed,
            models_loading: false,
            models_notice: None,
            key: Some(key),
        }
    }

    fn titles_and_slugs(dialog: &ProvidersDialog) -> Vec<(&str, Vec<&str>)> {
        dialog
            .model_groups
            .iter()
            .map(|group| {
                (
                    group.title.as_str(),
                    group.models.iter().map(|m| m.slug.as_str()).collect(),
                )
            })
            .collect()
    }

    #[test]
    fn cln_26_copy_and_what_shows_when_on() {
        let off = post_processing_page(PostProcessingInputs {
            enabled: false,
            ..inputs(&CLEANUP_MODELS[0], &[])
        });
        assert_eq!(off.enabled.label, "Post-process transcripts");
        assert!(off.details.is_none(), "nothing else shows while off");

        let details = post_processing_page(inputs(&CLEANUP_MODELS[0], &[]))
            .details
            .expect("details when on");
        assert_eq!(details.model_label, "Model");
        assert_eq!(details.provider_name, "OpenRouter");
        assert_eq!(details.model_name, "GPT Luna (latest)");
        assert_eq!(details.dialog, None, "the sheet starts closed");
        assert_eq!(details.test_button.title, "Test with Sample Text");
    }

    #[test]
    fn cln_26_the_caption_names_the_platforms_key_store_and_computer() {
        struct Case {
            name: &'static str,
            provider: CleanupProvider,
            platform: Platform,
            want: &'static str,
        }
        let cases = [
            Case {
                name: "OpenRouter on macOS",
                provider: CleanupProvider::OpenRouter,
                platform: macos(),
                want: "Cloud post-processing sends your transcript to OpenRouter and the \
                       selected model provider for processing. Onda asks OpenRouter to use only \
                       providers that don't retain your transcript. The API key is stored in \
                       your system keychain, not in preferences. Falls back to the raw \
                       transcript if the request fails.",
            },
            Case {
                name: "OpenRouter on Linux",
                provider: CleanupProvider::OpenRouter,
                platform: Platform::linux(),
                want: "Cloud post-processing sends your transcript to OpenRouter and the \
                       selected model provider for processing. Onda asks OpenRouter to use only \
                       providers that don't retain your transcript. The API key is stored in \
                       your desktop keyring, not in preferences. Falls back to the raw \
                       transcript if the request fails.",
            },
            Case {
                name: "Fireworks on macOS",
                provider: CleanupProvider::Fireworks,
                platform: macos(),
                want: "Cloud post-processing sends your transcript to Fireworks AI for \
                       processing. Fireworks says it doesn't retain prompts or outputs from its \
                       serverless models. The API key is stored in your system keychain, not in \
                       preferences. Falls back to the raw transcript if the request fails.",
            },
            Case {
                name: "Fireworks on Linux",
                provider: CleanupProvider::Fireworks,
                platform: Platform::linux(),
                want: "Cloud post-processing sends your transcript to Fireworks AI for \
                       processing. Fireworks says it doesn't retain prompts or outputs from its \
                       serverless models. The API key is stored in your desktop keyring, not in \
                       preferences. Falls back to the raw transcript if the request fails.",
            },
            Case {
                name: "Apple Intelligence on macOS",
                provider: CleanupProvider::AppleIntelligence,
                platform: macos(),
                want: "Post-processing runs on this Mac with Apple Intelligence; your \
                       transcript never leaves it. Falls back to the raw transcript if the \
                       model is unavailable or the request fails.",
            },
            Case {
                name: "Apple Intelligence carried over to Linux",
                provider: CleanupProvider::AppleIntelligence,
                platform: Platform::linux(),
                want: "Post-processing runs on this computer with Apple Intelligence; your \
                       transcript never leaves it. Falls back to the raw transcript if the \
                       model is unavailable or the request fails.",
            },
        ];
        for tc in cases {
            let model = tc.provider.default_model();
            let details = post_processing_page(PostProcessingInputs {
                provider: Some(tc.provider),
                platform: tc.platform,
                ..inputs(model, &[])
            })
            .details
            .expect("details when on");
            assert_eq!(details.caption, tc.want, "{}", tc.name);
        }
    }

    #[test]
    fn the_sheet_says_where_the_transcript_goes() {
        struct Case {
            name: &'static str,
            provider: CleanupProvider,
            platform: Platform,
            want: &'static str,
        }
        let cases = [
            Case {
                name: "Fireworks",
                provider: CleanupProvider::Fireworks,
                platform: macos(),
                want: "Your transcript goes to Fireworks AI, which says it doesn't retain \
                       prompts or outputs.",
            },
            Case {
                name: "Apple Intelligence on macOS",
                provider: CleanupProvider::AppleIntelligence,
                platform: macos(),
                want: "Runs on this Mac with Apple Intelligence. Your transcript never leaves it.",
            },
            Case {
                name: "Apple Intelligence carried over to Linux",
                provider: CleanupProvider::AppleIntelligence,
                platform: Platform::linux(),
                want: "Runs on this computer with Apple Intelligence. Your transcript never \
                       leaves it.",
            },
        ];
        for tc in cases {
            let model = tc.provider.default_model();
            let dialog = providers_dialog(
                &PostProcessingInputs {
                    provider: Some(tc.provider),
                    platform: tc.platform,
                    ..inputs(model, &[])
                },
                &ProvidersDialogInputs {
                    provider: tc.provider,
                    key: None,
                    ..dialog_inputs(&[], &key())
                },
            );
            assert_eq!(dialog.privacy_note, tc.want, "{}", tc.name);
        }
    }

    #[test]
    fn the_key_field_names_its_provider_and_where_to_get_a_key() {
        let cases = [
            (
                CleanupProvider::OpenRouter,
                macos(),
                "OpenRouter API key",
                "Stored in your system keychain.",
                "https://openrouter.ai/workspaces/default/keys",
            ),
            (
                CleanupProvider::Fireworks,
                macos(),
                "Fireworks AI API key",
                "Stored in your system keychain.",
                "https://app.fireworks.ai/settings/users/api-keys",
            ),
            (
                CleanupProvider::OpenRouter,
                Platform::linux(),
                "OpenRouter API key",
                "Stored in your desktop keyring.",
                "https://openrouter.ai/workspaces/default/keys",
            ),
        ];
        for (provider, platform, want_placeholder, want_note, want_url) in cases {
            let field = ApiKeyFieldView::for_provider(provider, platform).expect(want_placeholder);
            assert_eq!(field.label, "API key");
            assert_eq!(field.placeholder, want_placeholder);
            assert_eq!(field.note, want_note);
            assert_eq!(field.get_key_title, "Get a key");
            assert_eq!(field.get_key_url, want_url);
            assert_eq!(field.text, "", "empty until the stored key loads");
        }
        assert_eq!(
            ApiKeyFieldView::for_provider(CleanupProvider::AppleIntelligence, macos()),
            None,
            "no key to enter"
        );
    }

    #[test]
    fn the_prompt_row_names_and_previews_the_prompt_in_use() {
        let details = post_processing_page(inputs(&CLEANUP_MODELS[0], &[]))
            .details
            .expect("details");
        let prompt = details.prompt.expect("prompt for OpenRouter");
        assert_eq!(prompt.title, "Prompt");
        assert_eq!(prompt.name, "Onda default");
        assert_eq!(
            prompt.subtitle,
            "Instructions for cleaning up your dictation"
        );
        assert_eq!(prompt.caption, "Used for all post-processing models.");
        assert_eq!(prompt.status, None);
        assert_eq!(prompt.editor, None, "the sheet starts closed");
        assert!(
            prompt.preview.starts_with(
                "You are a voice-to-text dictation cleaner. Your role is to clean and format"
            ),
            "{}",
            prompt.preview
        );
        assert!(
            prompt
                .preview
                .contains("anything else. ## HIGHEST PRIORITY"),
            "line breaks read as spaces: {}",
            prompt.preview
        );
        assert!(prompt.preview.ends_with('…'), "a long prompt is cut");
        assert_eq!(prompt.preview.chars().count(), PROMPT_PREVIEW_CHARS + 1);

        let saved = custom("Fix punctuation only.\n\n  Keep every word Troy said.");
        let details = post_processing_page(PostProcessingInputs {
            prompt: &saved,
            prompt_status: Some(prompt_saved_text(&saved)),
            ..inputs(&CLEANUP_MODELS[0], &[])
        })
        .details
        .expect("details");
        let prompt = details.prompt.expect("prompt for OpenRouter");
        assert_eq!(prompt.name, "Custom prompt");
        assert_eq!(
            prompt.preview,
            "Fix punctuation only. Keep every word Troy said."
        );
        assert_eq!(
            prompt.status.as_deref(),
            Some("Custom prompt saved. Applies to your next dictation.")
        );
        assert_eq!(
            prompt_saved_text(&CleanupPrompt::default()),
            "Default prompt restored."
        );

        let local = post_processing_page(PostProcessingInputs {
            provider: Some(CleanupProvider::Local),
            local_status: LocalModelStatus::NotDownloaded,
            ..inputs(CleanupProvider::Local.default_model(), &[])
        })
        .details
        .expect("details");
        assert_eq!(local.prompt, None, "prompt is hidden for Local Model");
        assert!(!local.test_button.enabled, "test disabled until downloaded");
        let local_view = local.local_model.expect("local model block");
        assert_eq!(local_view.status, "not_downloaded");

        let local_ready = post_processing_page(PostProcessingInputs {
            provider: Some(CleanupProvider::Local),
            local_status: LocalModelStatus::Ready,
            ..inputs(CleanupProvider::Local.default_model(), &[])
        })
        .details
        .expect("details");
        assert_eq!(local_ready.prompt, None);
        assert!(local_ready.test_button.enabled);
    }

    #[test]
    fn the_prompt_sheet_follows_its_draft() {
        struct Case {
            name: &'static str,
            saved: CleanupPrompt,
            draft: &'static str,
            save_error: Option<&'static str>,
            want_badge: &'static str,
            want_status: &'static str,
            want_error: bool,
            want_save: bool,
            want_restore: bool,
            want_count: &'static str,
        }
        let cases = [
            Case {
                name: "the default, untouched",
                saved: CleanupPrompt::default(),
                draft: SYSTEM_PROMPT,
                save_error: None,
                want_badge: "Onda default",
                want_status: "No changes",
                want_error: false,
                want_save: false,
                want_restore: false,
                want_count: "4,216 characters",
            },
            Case {
                name: "an edit to the default",
                saved: CleanupPrompt::default(),
                draft: "Fix punctuation only.",
                save_error: None,
                want_badge: "Custom",
                want_status: "Unsaved changes",
                want_error: false,
                want_save: true,
                want_restore: true,
                want_count: "21 characters",
            },
            Case {
                name: "a saved custom prompt, untouched",
                saved: custom("Fix punctuation only."),
                draft: "Fix punctuation only.",
                save_error: None,
                want_badge: "Custom",
                want_status: "No changes",
                want_error: false,
                want_save: false,
                want_restore: true,
                want_count: "21 characters",
            },
            Case {
                name: "the default restored over a custom prompt",
                saved: custom("Fix punctuation only."),
                draft: SYSTEM_PROMPT,
                save_error: None,
                want_badge: "Onda default",
                want_status: "Unsaved changes",
                want_error: false,
                want_save: true,
                want_restore: false,
                want_count: "4,216 characters",
            },
            Case {
                name: "an empty draft cannot be saved",
                saved: CleanupPrompt::default(),
                draft: "",
                save_error: None,
                want_badge: "Custom",
                want_status: "Enter a prompt or restore the default.",
                want_error: true,
                want_save: false,
                want_restore: true,
                want_count: "0 characters",
            },
            Case {
                name: "a whitespace draft cannot be saved",
                saved: custom("Fix punctuation only."),
                draft: " \n\t",
                save_error: None,
                want_badge: "Custom",
                want_status: "Enter a prompt or restore the default.",
                want_error: true,
                want_save: false,
                want_restore: true,
                want_count: "3 characters",
            },
            Case {
                name: "a failed save says why and can be retried",
                saved: CleanupPrompt::default(),
                draft: "é",
                save_error: Some("Couldn't save the prompt: the disk is full"),
                want_badge: "Custom",
                want_status: "Couldn't save the prompt: the disk is full",
                want_error: true,
                want_save: true,
                want_restore: true,
                want_count: "1 character",
            },
        ];
        for tc in cases {
            let editor = post_processing_page(PostProcessingInputs {
                prompt: &tc.saved,
                prompt_draft: Some(PromptDraftInputs {
                    text: tc.draft,
                    revision: 7,
                    save_error: tc.save_error,
                }),
                ..inputs(&CLEANUP_MODELS[0], &[])
            })
            .details
            .expect("details")
            .prompt
            .expect("prompt for OpenRouter")
            .editor
            .expect(tc.name);
            assert_eq!(editor.text, tc.draft, "{}", tc.name);
            assert_eq!(editor.revision, 7, "{}", tc.name);
            assert_eq!(editor.badge, tc.want_badge, "{}", tc.name);
            assert_eq!(editor.status, tc.want_status, "{}", tc.name);
            assert_eq!(editor.status_is_error, tc.want_error, "{}", tc.name);
            assert_eq!(editor.save.enabled, tc.want_save, "{}", tc.name);
            assert_eq!(editor.restore.enabled, tc.want_restore, "{}", tc.name);
            assert_eq!(editor.character_count, tc.want_count, "{}", tc.name);
            assert_eq!(editor.title, "Post-processing prompt", "{}", tc.name);
            assert_eq!(editor.save.title, "Save", "{}", tc.name);
            assert_eq!(editor.restore.title, "Restore Default", "{}", tc.name);
            assert_eq!(editor.cancel_title, "Cancel", "{}", tc.name);
        }
    }

    #[test]
    fn the_page_names_a_listed_model_and_falls_back_to_its_id() {
        let listed = vec![CleanupModel::listed("openai/gpt-4o", "OpenAI: GPT-4o")];
        let cases = [
            ("openai/gpt-4o", "OpenAI: GPT-4o"),
            ("greendale/human-being", "greendale/human-being"),
        ];
        for (slug, want) in cases {
            let model = CleanupModel::custom(slug);
            let details = post_processing_page(inputs(&model, &listed))
                .details
                .expect("details");
            assert_eq!(details.model_name, want, "{slug}");
        }
    }

    #[test]
    fn the_sheet_lists_curated_custom_then_the_rest() {
        let listed = vec![
            CleanupModel::listed("~anthropic/claude-haiku-latest", "Anthropic: Haiku"),
            CleanupModel::listed("openai/gpt-4o", "OpenAI: GPT-4o"),
            CleanupModel::listed("x-ai/grok", "xAI: Grok"),
        ];
        let typed = CleanupModel::custom("greendale/human-being");
        let key = key();
        let dialog = providers_dialog(&inputs(&typed, &listed), &dialog_inputs(&listed, &key));
        assert_eq!(
            titles_and_slugs(&dialog),
            [
                (
                    "Recommended",
                    vec![
                        "~openai/gpt-luna-latest",
                        "~anthropic/claude-haiku-latest",
                        "google/gemini-3.1-flash-lite"
                    ]
                ),
                ("Custom", vec!["greendale/human-being"]),
                ("All models", vec!["openai/gpt-4o", "x-ai/grok"]),
            ]
        );
        assert_eq!(
            dialog.selected_model.as_deref(),
            Some("greendale/human-being")
        );
        assert_eq!(dialog.title, "Choose Model");
        assert_eq!(dialog.selected_provider, "openrouter");
        assert_eq!(dialog.provider_name, "OpenRouter");
        assert_eq!(
            dialog.privacy_note,
            "Your transcript goes to OpenRouter and the model's provider. Onda asks for \
             providers that don't retain it."
        );
        assert_eq!(
            dialog.key.map(|key| key.placeholder).as_deref(),
            Some("OpenRouter API key")
        );
        assert_eq!(dialog.search_placeholder, "Search or enter a model ID");
        assert_eq!(dialog.use_id_caption, "Use as model ID");
        assert_eq!(dialog.done_title, "Done");

        // a listed selection needs no Custom group
        let listed_pick = CleanupModel::custom("x-ai/grok");
        let dialog = providers_dialog(
            &inputs(&listed_pick, &listed),
            &dialog_inputs(&listed, &key),
        );
        let titles: Vec<&str> = dialog
            .model_groups
            .iter()
            .map(|g| g.title.as_str())
            .collect();
        assert_eq!(titles, ["Recommended", "All models"]);
    }

    #[test]
    fn the_sheet_names_what_is_in_use_from_any_pane() {
        let listed = vec![CleanupModel::listed("openai/gpt-4o", "OpenAI: GPT-4o")];
        let model = CleanupModel::custom("openai/gpt-4o");
        let key = key();
        let cases = [
            (CleanupProvider::OpenRouter, Some("openai/gpt-4o")),
            (CleanupProvider::Fireworks, None),
        ];
        for (shown, want_selected) in cases {
            let dialog = providers_dialog(
                &inputs(&model, &listed),
                &ProvidersDialogInputs {
                    provider: shown,
                    listed_models: &[],
                    ..dialog_inputs(&listed, &key)
                },
            );
            assert_eq!(dialog.in_use_label, "In use", "{shown:?}");
            assert_eq!(dialog.in_use_model, "OpenAI: GPT-4o", "{shown:?}");
            assert_eq!(dialog.in_use_provider, "OpenRouter", "{shown:?}");
            assert_eq!(dialog.selected_model.as_deref(), want_selected, "{shown:?}");
            let marked: Vec<&str> = dialog
                .providers
                .iter()
                .filter(|provider| provider.in_use)
                .map(|provider| provider.id.as_str())
                .collect();
            assert_eq!(marked, ["openrouter"], "{shown:?}");
        }
    }

    #[test]
    fn a_row_shows_its_id_without_the_part_every_model_shares() {
        struct Case {
            name: &'static str,
            provider: CleanupProvider,
            model: CleanupModel,
            want: Option<&'static str>,
        }
        let cases = [
            Case {
                name: "Fireworks drops its account path",
                provider: CleanupProvider::Fireworks,
                model: CleanupModel::listed("accounts/fireworks/models/kimi-k3", "Kimi K3"),
                want: Some("kimi-k3"),
            },
            Case {
                name: "OpenRouter keeps the vendor",
                provider: CleanupProvider::OpenRouter,
                model: CleanupModel::listed("openai/gpt-4o", "OpenAI: GPT-4o"),
                want: Some("openai/gpt-4o"),
            },
            Case {
                name: "a typed ID is already its own name",
                provider: CleanupProvider::OpenRouter,
                model: CleanupModel::custom("greendale/human-being"),
                want: None,
            },
            Case {
                name: "an unlisted Fireworks ID is named by its short ID",
                provider: CleanupProvider::Fireworks,
                model: CleanupProvider::Fireworks
                    .resolve_model(Some("accounts/fireworks/models/human-being")),
                want: None,
            },
            Case {
                name: "one fixed model has no ID worth showing",
                provider: CleanupProvider::AppleIntelligence,
                model: CleanupProvider::AppleIntelligence.default_model().clone(),
                want: None,
            },
        ];
        for tc in cases {
            let got = option(tc.provider, &tc.model);
            assert_eq!(got.short_id.as_deref(), tc.want, "{}", tc.name);
            assert_eq!(got.slug, tc.model.slug, "{}", tc.name);
        }
    }

    #[test]
    fn the_on_device_pane_has_no_key_list_or_refresh() {
        let model = CleanupProvider::AppleIntelligence.default_model();
        let dialog = providers_dialog(
            &PostProcessingInputs {
                provider: Some(CleanupProvider::AppleIntelligence),
                ..inputs(model, &[])
            },
            &ProvidersDialogInputs {
                provider: CleanupProvider::AppleIntelligence,
                offered: &CleanupProvider::ALL,
                status_message: Some("Turn on Apple Intelligence."),
                listed_models: &[],
                models_loading: false,
                models_notice: None,
                key: None,
            },
        );
        assert_eq!(dialog.key, None);
        assert_eq!(dialog.refresh_models, None, "nothing to list or search");
        assert_eq!(
            dialog.status_message.as_deref(),
            Some("Turn on Apple Intelligence.")
        );
        assert_eq!(
            titles_and_slugs(&dialog),
            [("Recommended", vec!["on-device"])]
        );
        assert_eq!(dialog.selected_model.as_deref(), Some("on-device"));
    }

    #[test]
    fn the_sheet_shows_why_the_list_is_missing_while_it_reloads() {
        let key = key();
        let notice = ModelsNotice::Failed {
            text: "Couldn't load OpenRouter models: OpenRouter returned HTTP 503.".to_owned(),
        };
        let dialog = providers_dialog(
            &PostProcessingInputs {
                provider: Some(CleanupProvider::Fireworks),
                ..inputs(&CLEANUP_MODELS[0], &[])
            },
            &ProvidersDialogInputs {
                models_loading: true,
                models_notice: Some(&notice),
                ..dialog_inputs(&[], &key)
            },
        );
        assert_eq!(dialog.models_notice, Some(notice));
        assert_eq!(dialog.refresh_models.map(|b| b.enabled), Some(false));
        assert_eq!(dialog.loading_title, "Loading models…");
        assert_eq!(dialog.selected_model, None, "another provider is in use");
    }

    #[test]
    fn a_missing_key_is_a_request_and_a_failed_listing_an_error() {
        assert_eq!(
            models_notice(CleanupProvider::Fireworks, &CleanupError::MissingKey),
            ModelsNotice::NeedsKey {
                text: "Enter your Fireworks AI API key to see its models.".to_owned()
            }
        );
        assert_eq!(
            models_notice(
                CleanupProvider::OpenRouter,
                &CleanupError::Http {
                    status: 503,
                    message: None
                }
            ),
            ModelsNotice::Failed {
                text: "Couldn't load OpenRouter models: OpenRouter returned HTTP 503.".to_owned()
            }
        );
    }

    #[test]
    fn cln_8_debug_and_desktop_snapshots_never_include_the_key() {
        let field = ApiKeyFieldView {
            text: "sk-or-troy-barnes".to_owned(),
            revision: 1,
            ..key()
        };
        let printed = format!("{field:?}");
        assert!(!printed.contains("troy"), "{printed}");
        let snapshot = serde_json::to_value(&field).unwrap();
        assert!(snapshot.get("text").is_none());
        assert!(!snapshot.to_string().contains("troy"));
    }
}
