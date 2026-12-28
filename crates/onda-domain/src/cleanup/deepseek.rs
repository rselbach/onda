//! DeepSeek's catalog and authenticated model listing.
//!
//! API contract: <https://api-docs.deepseek.com/api/create-chat-completion/>.

use serde_json::Value;

use crate::blood::languages_providers as lp;

use super::catalog::CleanupModel;
use super::openrouter::CleanupError;

pub(super) const ENDPOINT: &str = "https://api.deepseek.com/chat/completions";
pub(super) const MODELS_ENDPOINT: &str = "https://api.deepseek.com/models";

/// Curated DeepSeek models, with Flash as the default.
pub static DEEPSEEK_MODELS: [CleanupModel; 2] = [
    CleanupModel::curated("deepseek-flash", "DeepSeek Flash"),
    CleanupModel::curated("deepseek-v4-pro", "DeepSeek V4 Pro"),
];

pub(super) fn resolve_model(stored: Option<&str>) -> CleanupModel {
    lp::lp_resolve_model("deepseek", stored.unwrap_or_default(), &DEEPSEEK_MODELS)
}

pub(super) fn parse_models(json: &Value) -> Result<Vec<CleanupModel>, CleanupError> {
    lp::lp_parse_models("deepseek", json, &DEEPSEEK_MODELS)
        .map(|(models, _)| models)
        .ok_or(CleanupError::Malformed)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn saved_models_resolve_without_losing_custom_ids() {
        for stored in [None, Some("  "), Some(" deepseek-flash ")] {
            assert_eq!(resolve_model(stored), DEEPSEEK_MODELS[0]);
        }
        assert_eq!(resolve_model(Some("deepseek-v4-pro")), DEEPSEEK_MODELS[1]);
        assert_eq!(
            resolve_model(Some(" greendale-model ")).slug,
            "greendale-model"
        );
    }

    #[test]
    fn listing_uses_names_when_available_and_skips_missing_ids() {
        let models = parse_models(&json!({"data": [
            {"id": "deepseek-flash"},
            {"id": "greendale-model", "name": "Greendale Model"},
            {"id": "troy-model", "name": "  "},
            {"id": " "},
            {"name": "No ID"}
        ]}))
        .expect("models");
        let names: Vec<_> = models
            .iter()
            .map(|model| model.display_name.as_ref())
            .collect();
        assert_eq!(names, ["DeepSeek Flash", "Greendale Model", "troy-model"]);
        assert_eq!(parse_models(&json!({})), Err(CleanupError::Malformed));
        assert_eq!(
            parse_models(&json!({"data": {}})),
            Err(CleanupError::Malformed)
        );
    }
}
