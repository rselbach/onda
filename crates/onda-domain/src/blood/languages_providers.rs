//! FFI for languages, locale copy, and cleanup provider model rules.
use std::sync::OnceLock;

use super::render;
use crate::cleanup::CleanupModel;

unsafe extern "C" {
    fn onda_lp_render(
        op: u8,
        a: *const u8,
        an: usize,
        b: *const u8,
        bn: usize,
        out: *mut u8,
        on: usize,
    ) -> u64;
    fn onda_lp_query(op: u8, a: *const u8, an: usize, b: *const u8, bn: usize, index: u8) -> u64;
    fn onda_lp_popular(out: *mut u8, len: usize) -> u64;
}

fn render_op(op: u8, a: &[u8], b: &[u8]) -> Option<String> {
    // SAFETY: Inputs are borrowed and the output has separate storage.
    render(64, |out| unsafe {
        onda_lp_render(
            op,
            a.as_ptr(),
            a.len(),
            b.as_ptr(),
            b.len(),
            out.as_mut_ptr(),
            out.len(),
        )
    })
}

fn query(op: u8, a: &[u8], b: &[u8], index: u8) -> u64 {
    // SAFETY: Inputs are borrowed for this synchronous call.
    unsafe { onda_lp_query(op, a.as_ptr(), a.len(), b.as_ptr(), b.len(), index) }
}

pub(crate) fn lp_language_count() -> u8 {
    query(0, &[], &[], 0) as u8
}

pub(crate) fn lp_language_text(index: u8, field: u8) -> &'static str {
    static CACHE: [[OnceLock<String>; 5]; 64] = [const { [const { OnceLock::new() }; 5] }; 64];
    CACHE[usize::from(index)][usize::from(field)]
        .get_or_init(|| render_op(0, &[index, field], &[]).unwrap_or_default())
        .as_str()
}

pub(crate) fn lp_language_alternates(index: u8) -> &'static [&'static str] {
    static CACHE: [OnceLock<Vec<&'static str>>; 64] = [const { OnceLock::new() }; 64];
    CACHE[usize::from(index)]
        .get_or_init(|| {
            let raw = lp_language_text(index, 4);
            if raw.is_empty() {
                Vec::new()
            } else {
                raw.split('\n').collect()
            }
        })
        .as_slice()
}

pub(crate) fn lp_language_from_code(code: &str) -> Option<u8> {
    query(1, code.as_bytes(), &[], 0)
        .checked_sub(1)
        .map(|index| index as u8)
}

pub(crate) fn lp_language_popular(index: u8) -> bool {
    query(2, &[], &[], index) != 0
}

pub(crate) fn lp_language_matches(index: u8, query_text: &str) -> bool {
    query(3, query_text.as_bytes(), &[], index) != 0
}

pub(crate) fn lp_popular(out: &mut [u8]) -> usize {
    // SAFETY: The output slice is exclusively borrowed for this call.
    unsafe { onda_lp_popular(out.as_mut_ptr(), out.len()) as usize }
}

pub(crate) fn lp_system_locale(language: &str, os_locale: &str) -> String {
    render_op(1, language.as_bytes(), os_locale.as_bytes()).unwrap_or_default()
}

pub(crate) fn lp_unsupported_locale(name: &str) -> String {
    render_op(2, name.as_bytes(), &[]).unwrap_or_default()
}

#[derive(serde::Deserialize)]
struct LpModel {
    slug: String,
    name: String,
    curated: u8,
}

#[derive(serde::Deserialize)]
struct LpModels {
    models: Vec<LpModel>,
    next: Option<String>,
}

fn decode_model(model: LpModel, curated: &[CleanupModel]) -> CleanupModel {
    curated
        .get(usize::from(model.curated).wrapping_sub(1))
        .cloned()
        .unwrap_or_else(|| CleanupModel::listed(model.slug, model.name))
}

fn decode_models(models: Vec<LpModel>, curated: &[CleanupModel]) -> Vec<CleanupModel> {
    models
        .into_iter()
        .map(|model| decode_model(model, curated))
        .collect()
}

pub(crate) fn lp_parse_models(
    provider: &str,
    json: &serde_json::Value,
    curated: &[CleanupModel],
) -> Option<(Vec<CleanupModel>, Option<String>)> {
    let input = serde_json::to_vec(json).ok()?;
    let text = render_op(5, provider.as_bytes(), &input)?;
    let page: LpModels = serde_json::from_str(&text).ok()?;
    Some((decode_models(page.models, curated), page.next))
}

pub(crate) fn lp_resolve_model(
    provider: &str,
    stored: &str,
    curated: &[CleanupModel],
) -> CleanupModel {
    render_op(4, provider.as_bytes(), stored.as_bytes())
        .and_then(|text| serde_json::from_str::<LpModel>(&text).ok())
        .map(|model| decode_model(model, curated))
        .unwrap_or_else(|| curated[0].clone())
}

pub(crate) fn lp_fireworks_models_url(page_token: Option<&str>) -> String {
    let token = page_token.unwrap_or_default();
    let flag = [u8::from(page_token.is_some())];
    render_op(3, &flag, token.as_bytes()).unwrap_or_default()
}

pub(crate) fn lp_provider_from_id(id: &str) -> Option<usize> {
    query(4, id.as_bytes(), &[], 0)
        .checked_sub(1)
        .map(|index| index as usize)
}

pub(crate) fn lp_short_start(provider: &str, slug: &str) -> usize {
    query(5, provider.as_bytes(), slug.as_bytes(), 0) as usize
}

pub(crate) fn lp_on_device_message(status: u8, computer_term: &str) -> Option<String> {
    render_op(6, &[status], computer_term.as_bytes())
}
