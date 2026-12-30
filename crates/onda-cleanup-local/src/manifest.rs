//! Pinned download manifest for the local GGUF cleanup model.

use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use onda_domain::manifest::ModelManifest;
use onda_models::ManagedModelId;

/// Identifier for a downloadable local cleanup model.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CleanupModelId {
    /// `Ettin-68M` (ModernBERT encoder) fine-tuned as a factored edit tagger (`Q4_0`, English only, MIT).
    OndaCleanup68m,
}

impl CleanupModelId {
    /// Every downloadable local cleanup model.
    pub const ALL: [Self; 1] = [Self::OndaCleanup68m];

    /// Stable folder-name identifier under `<data>/Models/`.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::OndaCleanup68m => "onda-cleanup-68m",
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

static MANIFEST: LazyLock<ModelManifest> = LazyLock::new(|| ModelManifest {
    base_url: crate::blood::manifest_base_url(),
    files: Box::leak(Box::new([crate::blood::manifest_file()])),
});

/// Download manifest for `model`.
pub fn manifest(model: CleanupModelId) -> Option<&'static ModelManifest> {
    match model {
        CleanupModelId::OndaCleanup68m => Some(&MANIFEST),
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
