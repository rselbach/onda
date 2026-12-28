//! Pinned download manifest for the local GGUF cleanup model.

use std::fmt;
use std::path::{Path, PathBuf};

use onda_domain::manifest::{ManifestFile, ModelManifest};
use onda_models::ManagedModelId;

/// Identifier for a downloadable local cleanup model.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CleanupModelId {
    /// `Coot-AI/coot-scribe-0.8b` (`Q4_K_M`, English only, MIT).
    CootScribe08b,
}

impl CleanupModelId {
    /// Every downloadable local cleanup model.
    pub const ALL: [Self; 1] = [Self::CootScribe08b];

    /// Stable folder-name identifier under `<data>/Models/`.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::CootScribe08b => "coot-scribe-0.8b",
        }
    }
}

impl fmt::Display for CleanupModelId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl ManagedModelId for CleanupModelId {
    fn as_str(self) -> &'static str {
        CleanupModelId::as_str(self)
    }
}

const COOT_SCRIBE_08B_FILES: [ManifestFile; 1] = [ManifestFile {
    path: "coot-scribe-0.8b-Q4_K_M.gguf",
    size: 534_701_696,
    sha256: Some("1793963f204f8a48ad712afe02f2ff90e957e010006654800a142cf4a1095175"),
}];

static COOT_SCRIBE_08B: ModelManifest = ModelManifest {
    base_url: "https://huggingface.co/Coot-AI/coot-scribe-0.8b/resolve/fb05e2951ee266c854aa1a1c1e5ea4757e17a87a",
    files: &COOT_SCRIBE_08B_FILES,
};

/// Download manifest for `model`.
pub fn manifest(model: CleanupModelId) -> Option<&'static ModelManifest> {
    match model {
        CleanupModelId::CootScribe08b => Some(&COOT_SCRIBE_08B),
    }
}

/// Path to the GGUF weight file inside `folder`.
pub fn model_file(model: CleanupModelId, folder: &Path) -> PathBuf {
    let file = manifest(model)
        .expect("local cleanup model has a manifest")
        .files[0]
        .path;
    folder.join(file)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_local_cleanup_model_has_a_pinned_verified_download() {
        for model in CleanupModelId::ALL {
            let manifest = manifest(model).expect("manifest");
            let revision = manifest.base_url.rsplit('/').next().expect("revision");
            assert_eq!(revision.len(), 40);
            assert!(revision.bytes().all(|byte| byte.is_ascii_hexdigit()));
            assert_eq!(manifest.files.len(), 1);
            let file = &manifest.files[0];
            assert!(file.path.ends_with(".gguf"));
            let digest = file.sha256.expect("sha256");
            assert_eq!(digest.len(), 64);
            assert!(digest.bytes().all(|byte| byte.is_ascii_hexdigit()));
        }
    }
}
