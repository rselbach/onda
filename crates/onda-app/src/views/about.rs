//! The About page (WIN-21).

use onda_domain::models::Catalog;
use onda_domain::platform::Platform;

use super::blood_secondary;

/// The one-line description under the version (WIN-21).
pub const ABOUT_TAGLINE: &str = "Local speech-to-text. Audio is processed on-device; optional \
                                 transcript refinement runs locally or through a cloud provider.";

/// A catalog model's credit (WIN-21).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct AboutModel {
    /// Display name.
    pub name: String,
    /// Attribution line.
    pub attribution: String,
    /// License name, the link's title.
    pub license_name: String,
    /// License URL.
    pub license_url: String,
}

/// A third-party component (WIN-21).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct AboutLibrary {
    /// Name.
    pub name: String,
    /// License.
    pub license: String,
    /// Project URL.
    pub url: String,
}

/// The About page view model.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct AboutPage {
    /// "Onda".
    pub app_name: String,
    /// "Version <x.y.z>".
    pub version: String,
    /// The tagline.
    pub tagline: String,
    /// "Models".
    pub models_title: String,
    /// Every catalog model.
    pub models: Vec<AboutModel>,
    /// "Libraries".
    pub libraries_title: String,
    /// Third-party components.
    pub libraries: Vec<AboutLibrary>,
}

/// Builds the About page for `version` and `platform`.
pub fn about_page(catalog: &Catalog, version: &str, platform: Platform) -> AboutPage {
    let models: Vec<AboutModel> = catalog
        .models()
        .into_iter()
        .map(|model| AboutModel {
            name: model.name.to_owned(),
            attribution: model.attribution.to_owned(),
            license_name: model.license_name.to_owned(),
            license_url: model.license_url.to_owned(),
        })
        .collect();
    blood_secondary::call_json(
        &serde_json::json!({ "version": version, "is_linux": platform.os_name == "Linux", "models": models }),
        4096,
        blood_secondary::onda_vs_about,
    )
}

#[cfg(test)]
mod tests {
    use onda_domain::privacy_naming::PrivacyNaming;

    use super::*;

    #[test]
    fn about_page_copy_models_and_libraries_win_21() {
        let page = about_page(
            &Catalog::new(None),
            "1.2.3",
            Platform::macos(PrivacyNaming::Accessibility),
        );
        assert_eq!(page.app_name, "Onda");
        assert_eq!(page.version, "Version 1.2.3");
        assert_eq!(
            page.tagline,
            "Local speech-to-text. Audio is processed on-device; optional transcript \
             refinement runs locally or through a cloud provider."
        );
        // MOD-1: every conversion is credited
        for model in &page.models {
            assert!(
                model.attribution.contains("GGUF conversion by "),
                "{}: {}",
                model.name,
                model.attribution
            );
            assert!(
                !model.attribution.contains("CoreML"),
                "{}: {}",
                model.name,
                model.attribution
            );
        }

        let libraries: Vec<(&str, &str)> = page
            .libraries
            .iter()
            .map(|library| (library.name.as_str(), library.license.as_str()))
            .collect();
        let want = [
            ("aws-lc-rs", "ISC and (Apache-2.0 or ISC)"),
            ("aws-lc-sys", "ISC, Apache-2.0, MIT, and BSD-3-Clause"),
            ("cpal", "Apache-2.0"),
            ("ed25519-dalek", "BSD-3-Clause"),
            ("jiff", "MIT or Unlicense"),
            ("keyring", "MIT or Apache-2.0"),
            ("llama.cpp", "MIT"),
            ("mediaremote-adapter", "BSD-3-Clause"),
            ("objc2", "MIT"),
            ("reqwest", "MIT or Apache-2.0"),
            ("rtrb", "MIT or Apache-2.0"),
            ("rubato", "MIT or Apache-2.0"),
            ("rustls", "Apache-2.0, ISC, or MIT"),
            ("security-framework", "MIT or Apache-2.0"),
            ("serde", "MIT or Apache-2.0"),
            ("serde_json", "MIT or Apache-2.0"),
            ("sha2", "MIT or Apache-2.0"),
            ("tempfile", "MIT or Apache-2.0"),
            ("tokio", "MIT"),
            ("tracing", "MIT"),
            ("tracing-oslog", "Zlib"),
            ("transcribe.cpp", "MIT"),
            (
                "unicode-normalization",
                "(MIT or Apache-2.0) and Unicode-3.0",
            ),
            ("unicode-segmentation", "MIT or Apache-2.0"),
            ("uuid", "MIT or Apache-2.0"),
        ];
        assert_eq!(libraries, want);
        assert!(
            page.libraries
                .iter()
                .all(|library| library.url.starts_with("https://")),
            "every library links to its project"
        );
    }

    #[test]
    fn linux_about_page_uses_linux_libraries_and_gguf_credits() {
        let page = about_page(&Catalog::new(None), "1.2.3", Platform::linux());
        let names: Vec<&str> = page.libraries.iter().map(|l| l.name.as_str()).collect();
        for linux_lib in ["Hex desktop integration", "transcribe.cpp"] {
            assert!(names.contains(&linux_lib), "missing {linux_lib}: {names:?}");
        }
        for removed_or_mac_lib in [
            "gtk4-rs",
            "libadwaita-rs",
            "FluidAudio",
            "keyring",
            "mediaremote-adapter",
            "objc2",
            "security-framework",
            "tracing-oslog",
        ] {
            assert!(
                !names.contains(&removed_or_mac_lib),
                "unexpected lib {removed_or_mac_lib}: {names:?}"
            );
        }
        for model in &page.models {
            assert!(
                !model.attribution.contains("CoreML"),
                "GGUF attribution leaked CoreML: {}",
                model.attribution
            );
            assert!(
                model.attribution.contains("GGUF"),
                "expected GGUF attribution: {}",
                model.attribution
            );
        }
    }
}
