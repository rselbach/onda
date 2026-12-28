//! Optional transcript cleanup through OpenRouter, Fireworks AI, DeepSeek, or Apple
//! Intelligence's on-device model.
//!
//! Everything here is pure: the prompt, the model catalog, request building,
//! response parsing, guardrails, the attempt/retry decisions, notice copy,
//! and the settings page's API key save rules. The HTTP client and the
//! credential store live outside the domain.

mod api_key_field;
mod catalog;
mod deepseek;
mod fireworks;
mod guardrails;
mod listing;
mod openrouter;
mod outcome;
mod prompt;
mod provider;

pub use api_key_field::{KeyBaseline, KeyWrite, key_write};
pub use catalog::{
    APPLE_MODELS, CLEANUP_MODELS, CleanupModel, LOCAL_MODELS, ReasoningEffort, custom_model_slug,
    default_model, model_for_slug, resolve_model,
};
pub use deepseek::DEEPSEEK_MODELS;
pub use fireworks::FIREWORKS_MODELS;
pub use guardrails::{GuardrailViolation, check_guardrails};
pub use listing::{
    MAX_MODEL_PAGES, ModelsPage, ModelsRequest, finish_models, models_request, parse_models_page,
    parse_models_page_redacting,
};
pub use openrouter::{
    ApiKey, CleanupError, CleanupRequest, ENDPOINT, HttpCleanupRequest, LocalPrompt,
    MODELS_ENDPOINT, OnDevicePrompt, REQUEST_TIMEOUT, RequestBody, build_request,
    on_device_content, parse_response, parse_response_redacting, user_message,
};
pub use outcome::{
    CleanupNotice, CleanupOutcome, CleanupStart, CleanupStep, TEST_FAILED_TITLE, TEST_SAMPLE,
    after_first_attempt, after_retry, key_unreadable, start, test_result_line, test_said_line,
    unavailable, unavailable_error,
};
pub use prompt::{BlankPrompt, CleanupPrompt, SYSTEM_PROMPT};
pub use provider::{CleanupProvider, LocalModelStatus, ModelListing, OnDeviceStatus};
