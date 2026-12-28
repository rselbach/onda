//! The services cleanup can run through.

use super::catalog::{self, APPLE_MODELS, CLEANUP_MODELS, CleanupModel, LOCAL_MODELS};
use super::deepseek::{self, DEEPSEEK_MODELS};
use super::fireworks::{self, FIREWORKS_MODELS};
use super::openrouter;

/// A cleanup provider: where requests go and which models it offers.
///
/// Adding a provider means a variant here, its request body and model
/// listing, its settings key, and its credential-store account.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum CleanupProvider {
    /// Local downloadable GGUF cleanup model running in an isolated helper
    /// process on macOS and Linux.
    #[default]
    Local,
    /// OpenRouter's chat-completions API.
    OpenRouter,
    /// Fireworks AI's serverless chat-completions API.
    Fireworks,
    /// DeepSeek's chat-completions API.
    DeepSeek,
    /// Apple Intelligence's on-device model, through the shell; offered
    /// only when the Mac supports it.
    AppleIntelligence,
}

/// Availability of the downloadable local cleanup model on disk.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LocalModelStatus {
    /// The model file has not been downloaded yet.
    NotDownloaded,
    /// The model is currently downloading.
    Downloading,
    /// The model file is present and valid on disk.
    Ready,
}

/// Whether Apple Intelligence's on-device model can run now, as the OS
/// reports it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OnDeviceStatus {
    /// Ready to use.
    Available,
    /// This Mac cannot run Apple Intelligence, or the OS has no model API;
    /// the provider is not offered.
    DeviceNotEligible,
    /// Apple Intelligence is turned off in System Settings.
    NotEnabled,
    /// The model is still downloading or otherwise not ready.
    NotReady,
}

impl OnDeviceStatus {
    /// What the model sheet says when the model cannot run; `None` when it
    /// can. `computer_term` is what the platform calls the computer. Every
    /// system can show it, because a settings file brought from a Mac
    /// keeps this provider selected.
    pub fn message(self, computer_term: &str) -> Option<String> {
        match self {
            Self::Available => None,
            Self::DeviceNotEligible => Some(format!(
                "This {computer_term} doesn't support Apple Intelligence."
            )),
            // only a system with Apple Intelligence reports it switched off
            Self::NotEnabled => Some(
                "Turn on Apple Intelligence in System Settings to use it for post-processing."
                    .to_owned(),
            ),
            Self::NotReady => Some(
                "Apple Intelligence is still getting ready. Try again in a few minutes.".to_owned(),
            ),
        }
    }
}

/// Whether, and how, a provider lists its models.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModelListing {
    /// One fixed model; nothing to list.
    None,
    /// A public list.
    Public,
    /// A list that needs the API key, so it is read only while the model
    /// sheet shows, which has already read the key.
    WithKey,
}

impl CleanupProvider {
    /// Every provider, in picker order.
    pub const ALL: [CleanupProvider; 5] = [
        CleanupProvider::Local,
        CleanupProvider::OpenRouter,
        CleanupProvider::Fireworks,
        CleanupProvider::DeepSeek,
        CleanupProvider::AppleIntelligence,
    ];

    /// The stable id stored in `cleanupProvider`.
    pub const fn id(self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::OpenRouter => "openrouter",
            Self::Fireworks => "fireworks",
            Self::DeepSeek => "deepseek",
            Self::AppleIntelligence => "apple-intelligence",
        }
    }

    /// The provider with this id.
    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|provider| provider.id() == id)
    }

    /// The name shown in the "Provider" picker and in copy.
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Local => "Local Model",
            Self::OpenRouter => "OpenRouter",
            Self::Fireworks => "Fireworks AI",
            Self::DeepSeek => "DeepSeek",
            Self::AppleIntelligence => "Apple Intelligence",
        }
    }

    /// The chat endpoint cleanup requests are posted to; `None` for on-device
    /// providers.
    pub const fn chat_endpoint(self) -> Option<&'static str> {
        match self {
            Self::OpenRouter => Some(openrouter::ENDPOINT),
            Self::Fireworks => Some(fireworks::ENDPOINT),
            Self::DeepSeek => Some(deepseek::ENDPOINT),
            Self::Local | Self::AppleIntelligence => None,
        }
    }

    /// Whether requests need an API key from the credential store.
    pub const fn uses_key(self) -> bool {
        match self {
            Self::OpenRouter | Self::Fireworks | Self::DeepSeek => true,
            Self::Local | Self::AppleIntelligence => false,
        }
    }

    /// The page where the user creates an API key; `None` for a provider
    /// that uses no key.
    pub const fn key_url(self) -> Option<&'static str> {
        match self {
            Self::OpenRouter => Some("https://openrouter.ai/workspaces/default/keys"),
            Self::Fireworks => Some("https://app.fireworks.ai/settings/users/api-keys"),
            Self::DeepSeek => Some("https://platform.deepseek.com/api_keys"),
            Self::Local | Self::AppleIntelligence => None,
        }
    }

    /// A model's ID as shown beside its name: the slug without the part
    /// every model of the provider shares.
    pub fn short_model_id(self, slug: &str) -> &str {
        match self {
            Self::Fireworks => fireworks::short_id(slug),
            Self::Local | Self::OpenRouter | Self::DeepSeek | Self::AppleIntelligence => slug,
        }
    }

    /// Whether the model runs on this computer rather than over the network.
    pub const fn on_device(self) -> bool {
        matches!(self, Self::Local | Self::AppleIntelligence)
    }

    /// Whether this provider uses Onda's downloadable local GGUF model.
    pub const fn is_local_model(self) -> bool {
        matches!(self, Self::Local)
    }

    /// Whether this provider uses macOS Apple Intelligence.
    pub const fn is_apple_intelligence(self) -> bool {
        matches!(self, Self::AppleIntelligence)
    }

    /// Whether the user can customize the system prompt for this provider.
    pub const fn supports_custom_prompt(self) -> bool {
        !matches!(self, Self::Local)
    }

    /// Whether a guardrail violation should retry the same request once.
    /// Local greedy decoding is deterministic, so repeating the same request
    /// only doubles latency.
    pub const fn retries_on_guardrail(self) -> bool {
        !matches!(self, Self::Local)
    }

    /// How the provider's models are listed.
    pub const fn model_listing(self) -> ModelListing {
        match self {
            Self::OpenRouter => ModelListing::Public,
            Self::Fireworks | Self::DeepSeek => ModelListing::WithKey,
            Self::Local | Self::AppleIntelligence => ModelListing::None,
        }
    }

    /// The curated models, in picker order; the first is the default.
    pub fn curated_models(self) -> &'static [CleanupModel] {
        match self {
            Self::Local => &LOCAL_MODELS,
            Self::OpenRouter => &CLEANUP_MODELS,
            Self::Fireworks => &FIREWORKS_MODELS,
            Self::DeepSeek => &DEEPSEEK_MODELS,
            Self::AppleIntelligence => &APPLE_MODELS,
        }
    }

    /// The model used when none is stored.
    pub fn default_model(self) -> &'static CleanupModel {
        &self.curated_models()[0]
    }

    /// The model a stored slug actually uses (CLN-21).
    pub fn resolve_model(self, stored: Option<&str>) -> CleanupModel {
        match self {
            Self::Local => LOCAL_MODELS[0].clone(),
            Self::OpenRouter => catalog::resolve_model(stored),
            Self::Fireworks => fireworks::resolve_model(stored),
            Self::DeepSeek => deepseek::resolve_model(stored),
            // one model; any stored value means it
            Self::AppleIntelligence => APPLE_MODELS[0].clone(),
        }
    }

    /// Whether `slug` is one of the curated models.
    pub fn is_curated(self, slug: &str) -> bool {
        self.curated_models().iter().any(|model| model.slug == slug)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unavailable_on_device_model_says_why() {
        use OnDeviceStatus::*;
        let cases = [
            ("available", Available, "Mac", None),
            (
                "not eligible on a Mac",
                DeviceNotEligible,
                "Mac",
                Some("This Mac doesn't support Apple Intelligence."),
            ),
            (
                "not eligible on Linux",
                DeviceNotEligible,
                "computer",
                Some("This computer doesn't support Apple Intelligence."),
            ),
            (
                "not enabled",
                NotEnabled,
                "Mac",
                Some(
                    "Turn on Apple Intelligence in System Settings to use it for post-processing.",
                ),
            ),
            (
                "not ready",
                NotReady,
                "Mac",
                Some("Apple Intelligence is still getting ready. Try again in a few minutes."),
            ),
        ];
        for (name, status, computer_term, want) in cases {
            assert_eq!(status.message(computer_term).as_deref(), want, "{name}");
        }
    }

    #[test]
    fn ids_round_trip() {
        for provider in CleanupProvider::ALL {
            assert_eq!(CleanupProvider::from_id(provider.id()), Some(provider));
        }
        assert_eq!(CleanupProvider::from_id("greendale"), None);
        assert_eq!(CleanupProvider::default(), CleanupProvider::Local);
    }

    #[test]
    fn openrouter_offers_the_catalog_and_a_model_list() {
        let provider = CleanupProvider::OpenRouter;
        assert_eq!(provider.default_model(), &CLEANUP_MODELS[0]);
        assert!(provider.is_curated("~anthropic/claude-haiku-latest"));
        assert!(!provider.is_curated("openai/gpt-4o"));
        assert_eq!(provider.model_listing(), ModelListing::Public);
        assert!(provider.uses_key());
        let fireworks = CleanupProvider::Fireworks;
        assert_eq!(fireworks.id(), "fireworks");
        assert_eq!(fireworks.display_name(), "Fireworks AI");
        assert_eq!(fireworks.default_model(), &FIREWORKS_MODELS[0]);
        assert_eq!(fireworks.model_listing(), ModelListing::WithKey);

        let apple = CleanupProvider::AppleIntelligence;
        assert_eq!(apple.id(), "apple-intelligence");
        assert_eq!(apple.chat_endpoint(), None);
        assert!(!apple.uses_key());
        assert!(apple.on_device());
        assert_eq!(apple.model_listing(), ModelListing::None);
        assert_eq!(
            apple.resolve_model(Some("anything")).slug,
            "on-device",
            "one fixed model"
        );
    }

    #[test]
    fn a_provider_has_a_key_page_exactly_when_it_uses_a_key() {
        for provider in CleanupProvider::ALL {
            assert_eq!(
                provider.key_url().is_some(),
                provider.uses_key(),
                "{}",
                provider.id()
            );
        }
        assert_eq!(
            CleanupProvider::OpenRouter.key_url(),
            Some("https://openrouter.ai/workspaces/default/keys")
        );
        assert_eq!(
            CleanupProvider::Fireworks.key_url(),
            Some("https://app.fireworks.ai/settings/users/api-keys")
        );
    }

    #[test]
    fn short_model_ids_drop_only_the_shared_path() {
        let cases = [
            (
                CleanupProvider::Fireworks,
                "accounts/fireworks/models/deepseek-v4p1-flash",
                "deepseek-v4p1-flash",
            ),
            (
                CleanupProvider::Fireworks,
                "accounts/greendale/models/human-being",
                "accounts/greendale/models/human-being",
            ),
            (
                CleanupProvider::OpenRouter,
                "~anthropic/claude-haiku-latest",
                "~anthropic/claude-haiku-latest",
            ),
        ];
        for (provider, slug, want) in cases {
            assert_eq!(provider.short_model_id(slug), want, "{slug}");
        }
    }
}
