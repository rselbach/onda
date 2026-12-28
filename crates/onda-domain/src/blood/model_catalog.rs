use super::render;
use crate::manifest::ManifestFile;
use crate::models::{ModelId, ModelInfo, ModelSource};
use std::sync::OnceLock;

unsafe extern "C" {
    fn onda_mc_catalog(out: *mut u8, len: usize) -> u64;
    fn onda_mc_format(spec: u8, input: *const u8, n: usize, out: *mut u8, m: usize) -> u64;
    fn onda_mc_manifest_total(sizes: *const u64, len: usize) -> u64;
}

fn catalog() -> &'static [Vec<String>] {
    static MODELS: OnceLock<Vec<Vec<String>>> = OnceLock::new();
    MODELS.get_or_init(|| {
        // SAFETY: the output slice is exclusively borrowed for this call.
        let json = render(2048, |out| unsafe {
            onda_mc_catalog(out.as_mut_ptr(), out.len())
        })
        .unwrap_or_default();
        serde_json::from_str(&json).unwrap_or_default()
    })
}

pub(crate) fn static_model(id: ModelId) -> Option<ModelInfo<'static>> {
    let row = catalog().get(id as usize).filter(|row| row.len() >= 7)?;
    Some(ModelInfo {
        id,
        family: id.family(),
        name: &row[0],
        description: &row[1],
        size_hint: &row[2],
        live_preview: row[3] == "1",
        license_name: &row[4],
        license_url: &row[5],
        attribution: &row[6],
        source: ModelSource::Downloaded,
        languages: &row[7..],
    })
}

pub(crate) fn format(kind: u8, flags: u8, a: &str, b: &str) -> Option<String> {
    let input = serde_json::to_string(&[a, b]).ok()?;
    let spec = kind | (flags << 4);
    // SAFETY: the input is borrowed and the output is exclusively borrowed.
    render(input.len() + 128, |out| unsafe {
        onda_mc_format(
            spec,
            input.as_ptr(),
            input.len(),
            out.as_mut_ptr(),
            out.len(),
        )
    })
}

pub(crate) fn manifest_total(files: &[ManifestFile]) -> u64 {
    let sizes: Vec<u64> = files.iter().map(|file| file.size).collect();
    // SAFETY: the sizes are borrowed for this call only.
    unsafe { onda_mc_manifest_total(sizes.as_ptr(), sizes.len()) }
}
