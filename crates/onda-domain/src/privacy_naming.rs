//! What copy calls the permission that lets Onda type into other apps.
//! macOS 27.0–27.2 renamed the Accessibility privacy pane to
//! "Device Control and Data Access", and macOS 27.3 renamed it to
//! "System & App Protection Override"; copy uses the name the running OS shows.

/// One step in the floating System Settings guide for macOS 27.3+.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SettingsGuideStep {
    /// Step instruction; `**…**` marks the exact macOS button or menu labels.
    pub text: &'static str,
    /// Optional clarifying sub-line shown while this step is active.
    pub note: Option<&'static str>,
}

/// The compact floating step-by-step guide parked beside System Settings on
/// macOS 27.3+ (ONB-6).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SettingsStepGuide {
    /// Short panel title ("Typing Access").
    pub title: &'static str,
    /// System Settings pane subtitle ("System & App Protection Override").
    pub subtitle: &'static str,
    /// Ordered steps for the user to follow.
    pub steps: &'static [SettingsGuideStep],
    /// Calm one-line privacy reassurance shown in the panel footer.
    pub privacy_note: &'static str,
}

const MACOS_27_3_STEPS: &[SettingsGuideStep] = &[
    SettingsGuideStep {
        text: "Click **+** below the app list",
        note: None,
    },
    SettingsGuideStep {
        text: "Choose **Onda** under **Recently Requested**",
        note: None,
    },
    SettingsGuideStep {
        text: "Click **Override System Protections**",
        note: Some("Skip “Choose Apps” — full access is needed to type into any app."),
    },
    SettingsGuideStep {
        text: "Read and click **OK** for each warning, then click **Allow System & App Protection Override**",
        note: None,
    },
    SettingsGuideStep {
        text: "Use **Touch ID**, or click **Use Password…**, enter your password, and click **Modify Settings**",
        note: None,
    },
];

/// The name the running OS gives the typing permission. The shell reports
/// it at start.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PrivacyNaming {
    /// "Accessibility" (macOS 26).
    Accessibility,
    /// "Device Control and Data Access" (macOS 27.0–27.2).
    DeviceControlAndDataAccess,
    /// "System & App Protection Override" (macOS 27.3 and later).
    SystemAndAppProtectionOverride,
    /// "Paste Access" (Linux Wayland RemoteDesktop keyboard portal).
    PasteAccess,
}

impl PrivacyNaming {
    /// Whether the OS asks for this permission via an in-place prompt rather
    /// than a settings pane the user toggles separately.
    pub fn prompts_in_place(self) -> bool {
        matches!(self, Self::PasteAccess)
    }

    /// Whether the pane's app list accepts Onda dragged onto it. macOS 27.3
    /// removed drag-and-drop from System & App Protection Override.
    pub fn accepts_dropped_app(self) -> bool {
        matches!(self, Self::Accessibility | Self::DeviceControlAndDataAccess)
    }

    /// The hint shown beside System Settings while the user grants the
    /// permission there (ONB-6).
    pub fn settings_guide_hint(self) -> &'static str {
        match self {
            Self::Accessibility | Self::DeviceControlAndDataAccess => {
                "Drag the Onda icon into the list in System Settings, or turn on Onda if it's listed."
            }
            Self::SystemAndAppProtectionOverride => {
                "Click +, choose Onda, and turn on “Control Your Entire Mac and All Apps”."
            }
            Self::PasteAccess => "",
        }
    }

    /// Compact floating step-by-step guide beside System Settings. Only
    /// macOS 27.3+ needs a multi-sheet walkthrough.
    pub fn settings_step_guide(self) -> Option<SettingsStepGuide> {
        match self {
            Self::SystemAndAppProtectionOverride => Some(SettingsStepGuide {
                title: "Typing Access",
                subtitle: self.name(),
                steps: MACOS_27_3_STEPS,
                privacy_note: "Onda never reads your data. macOS requires this permission to type into apps and watch hotkeys.",
            }),
            Self::Accessibility | Self::DeviceControlAndDataAccess | Self::PasteAccess => None,
        }
    }

    /// The permission's name: the setup checklist row and the General page
    /// permission row title (WIN-5, WIN-8).
    pub fn name(self) -> &'static str {
        match self {
            Self::Accessibility => "Accessibility",
            Self::DeviceControlAndDataAccess => "Device Control and Data Access",
            Self::SystemAndAppProtectionOverride => "System & App Protection Override",
            Self::PasteAccess => "Paste Access",
        }
    }

    /// The setup checklist row's message while the permission is missing
    /// (WIN-5).
    pub fn allow_message(self) -> &'static str {
        match self {
            Self::Accessibility => "Allow Accessibility so Onda can type into other apps.",
            Self::DeviceControlAndDataAccess => {
                "Allow Device Control and Data Access so Onda can type into other apps."
            }
            Self::SystemAndAppProtectionOverride => {
                "Allow System & App Protection Override so Onda can type into other apps."
            }
            Self::PasteAccess => {
                "Allow paste access so Onda can paste into other apps. Your desktop will show a Remote Desktop prompt."
            }
        }
    }

    /// Title of the message shown when typing needs the permission.
    pub fn required_title(self) -> &'static str {
        match self {
            Self::Accessibility => "Accessibility Permission Required",
            Self::DeviceControlAndDataAccess => "Device Control and Data Access Required",
            Self::SystemAndAppProtectionOverride => "System & App Protection Override Required",
            Self::PasteAccess => "Paste Access Required",
        }
    }

    /// Body of the message shown when typing needs the permission.
    pub fn required_body(self) -> &'static str {
        match self {
            Self::Accessibility => {
                "Grant accessibility permission before dictating into the active app, or switch output to Copy to clipboard in Settings."
            }
            Self::DeviceControlAndDataAccess => {
                "Grant Device Control and Data Access before dictating into the active app, or switch output to Copy to clipboard in Settings."
            }
            Self::SystemAndAppProtectionOverride => {
                "Grant System & App Protection Override before dictating into the active app, or switch output to Copy to clipboard in Settings."
            }
            Self::PasteAccess => {
                "Allow paste access before dictating into the active app, or switch output to Copy to clipboard in Settings."
            }
        }
    }

    /// Body of the notice after a transcript was copied because the
    /// permission is missing (OUT-1).
    pub fn copied_to_clipboard_body(self) -> &'static str {
        match self {
            Self::Accessibility => {
                "Grant Accessibility permission in Privacy & Security to enable direct typing into apps."
            }
            Self::DeviceControlAndDataAccess => {
                "Grant Device Control and Data Access in Privacy & Security to enable direct typing into apps."
            }
            Self::SystemAndAppProtectionOverride => {
                "Grant System & App Protection Override in Privacy & Security to enable direct typing into apps."
            }
            Self::PasteAccess => {
                "Allow paste access in General settings to paste directly into apps."
            }
        }
    }

    /// The sentence a lone-modifier registration failure ends with, before
    /// the OS status (HOT-19).
    pub fn lone_modifier_requirement(self) -> &'static str {
        match self {
            Self::Accessibility => {
                "Lone modifier keys require Accessibility permission in System Settings."
            }
            Self::DeviceControlAndDataAccess => {
                "Lone modifier keys require Device Control and Data Access in System Settings."
            }
            Self::SystemAndAppProtectionOverride => {
                "Lone modifier keys require System & App Protection Override in System Settings."
            }
            Self::PasteAccess => "Lone modifier keys require paste access.",
        }
    }

    /// Onboarding's Continue hint while the permission is missing (ONB-6).
    pub fn onboarding_hint(self) -> &'static str {
        match self {
            Self::Accessibility => "Enable Accessibility or choose clipboard output",
            Self::DeviceControlAndDataAccess => {
                "Enable Device Control and Data Access or choose clipboard output"
            }
            Self::SystemAndAppProtectionOverride => {
                "Enable System & App Protection Override or choose clipboard output"
            }
            Self::PasteAccess => "Allow paste access or choose clipboard output",
        }
    }

    /// The status menu header while the permission is missing (UI-7).
    pub fn needed_header(self) -> &'static str {
        match self {
            Self::Accessibility => "Accessibility Access Needed",
            Self::DeviceControlAndDataAccess => "Device Control and Data Access Needed",
            Self::SystemAndAppProtectionOverride => "System & App Protection Override Needed",
            Self::PasteAccess => "Paste Access Needed",
        }
    }

    /// The tray icon's accessibility label while the permission is missing
    /// (UI-5).
    pub fn needed_label(self) -> &'static str {
        match self {
            Self::Accessibility => "Onda, accessibility access needed",
            Self::DeviceControlAndDataAccess => "Onda, device control and data access needed",
            Self::SystemAndAppProtectionOverride => {
                "Onda, system and app protection override needed"
            }
            Self::PasteAccess => "Onda, paste access needed",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phrases_follow_the_os_naming() {
        type Phrase = fn(PrivacyNaming) -> &'static str;
        struct Case {
            name: &'static str,
            phrase: Phrase,
            want_accessibility: &'static str,
            want_device_control: &'static str,
            want_protection_override: &'static str,
            want_paste_access: &'static str,
        }
        let cases = [
            Case {
                name: "name",
                phrase: PrivacyNaming::name,
                want_accessibility: "Accessibility",
                want_device_control: "Device Control and Data Access",
                want_protection_override: "System & App Protection Override",
                want_paste_access: "Paste Access",
            },
            Case {
                name: "allow message",
                phrase: PrivacyNaming::allow_message,
                want_accessibility: "Allow Accessibility so Onda can type into other apps.",
                want_device_control: "Allow Device Control and Data Access so Onda can type into other apps.",
                want_protection_override: "Allow System & App Protection Override so Onda can type into other apps.",
                want_paste_access: "Allow paste access so Onda can paste into other apps. Your desktop will show a Remote Desktop prompt.",
            },
            Case {
                name: "required title",
                phrase: PrivacyNaming::required_title,
                want_accessibility: "Accessibility Permission Required",
                want_device_control: "Device Control and Data Access Required",
                want_protection_override: "System & App Protection Override Required",
                want_paste_access: "Paste Access Required",
            },
            Case {
                name: "required body",
                phrase: PrivacyNaming::required_body,
                want_accessibility: "Grant accessibility permission before dictating into the active app, or switch output to Copy to clipboard in Settings.",
                want_device_control: "Grant Device Control and Data Access before dictating into the active app, or switch output to Copy to clipboard in Settings.",
                want_protection_override: "Grant System & App Protection Override before dictating into the active app, or switch output to Copy to clipboard in Settings.",
                want_paste_access: "Allow paste access before dictating into the active app, or switch output to Copy to clipboard in Settings.",
            },
            Case {
                name: "OUT-1 copied to clipboard body",
                phrase: PrivacyNaming::copied_to_clipboard_body,
                want_accessibility: "Grant Accessibility permission in Privacy & Security to enable direct typing into apps.",
                want_device_control: "Grant Device Control and Data Access in Privacy & Security to enable direct typing into apps.",
                want_protection_override: "Grant System & App Protection Override in Privacy & Security to enable direct typing into apps.",
                want_paste_access: "Allow paste access in General settings to paste directly into apps.",
            },
            Case {
                name: "HOT-19 lone modifier requirement",
                phrase: PrivacyNaming::lone_modifier_requirement,
                want_accessibility: "Lone modifier keys require Accessibility permission in System Settings.",
                want_device_control: "Lone modifier keys require Device Control and Data Access in System Settings.",
                want_protection_override: "Lone modifier keys require System & App Protection Override in System Settings.",
                want_paste_access: "Lone modifier keys require paste access.",
            },
            Case {
                name: "onboarding hint",
                phrase: PrivacyNaming::onboarding_hint,
                want_accessibility: "Enable Accessibility or choose clipboard output",
                want_device_control: "Enable Device Control and Data Access or choose clipboard output",
                want_protection_override: "Enable System & App Protection Override or choose clipboard output",
                want_paste_access: "Allow paste access or choose clipboard output",
            },
            Case {
                name: "status menu header",
                phrase: PrivacyNaming::needed_header,
                want_accessibility: "Accessibility Access Needed",
                want_device_control: "Device Control and Data Access Needed",
                want_protection_override: "System & App Protection Override Needed",
                want_paste_access: "Paste Access Needed",
            },
            Case {
                name: "tray label",
                phrase: PrivacyNaming::needed_label,
                want_accessibility: "Onda, accessibility access needed",
                want_device_control: "Onda, device control and data access needed",
                want_protection_override: "Onda, system and app protection override needed",
                want_paste_access: "Onda, paste access needed",
            },
        ];
        for tc in cases {
            assert_eq!(
                (tc.phrase)(PrivacyNaming::Accessibility),
                tc.want_accessibility,
                "{}",
                tc.name
            );
            let got = (tc.phrase)(PrivacyNaming::DeviceControlAndDataAccess);
            assert_eq!(got, tc.want_device_control, "{}", tc.name);
            assert!(!got.contains("Access Access"), "{}: {got}", tc.name);
            assert_eq!(
                (tc.phrase)(PrivacyNaming::SystemAndAppProtectionOverride),
                tc.want_protection_override,
                "{}",
                tc.name
            );
            assert_eq!(
                (tc.phrase)(PrivacyNaming::PasteAccess),
                tc.want_paste_access,
                "{}",
                tc.name
            );
        }
        assert!(!PrivacyNaming::Accessibility.prompts_in_place());
        assert!(!PrivacyNaming::DeviceControlAndDataAccess.prompts_in_place());
        assert!(!PrivacyNaming::SystemAndAppProtectionOverride.prompts_in_place());
        assert!(PrivacyNaming::PasteAccess.prompts_in_place());
        assert!(PrivacyNaming::Accessibility.accepts_dropped_app());
        assert!(PrivacyNaming::DeviceControlAndDataAccess.accepts_dropped_app());
        assert!(!PrivacyNaming::SystemAndAppProtectionOverride.accepts_dropped_app());
        assert!(!PrivacyNaming::PasteAccess.accepts_dropped_app());
        assert!(
            PrivacyNaming::SystemAndAppProtectionOverride
                .settings_guide_hint()
                .contains("Control Your Entire Mac and All Apps")
        );
        assert!(PrivacyNaming::Accessibility.settings_step_guide().is_none());
        assert!(
            PrivacyNaming::DeviceControlAndDataAccess
                .settings_step_guide()
                .is_none()
        );
        assert!(PrivacyNaming::PasteAccess.settings_step_guide().is_none());
        let step_guide = PrivacyNaming::SystemAndAppProtectionOverride
            .settings_step_guide()
            .expect("macOS 27.3+ step guide");
        assert_eq!(step_guide.title, "Typing Access");
        assert_eq!(step_guide.subtitle, "System & App Protection Override");
        assert_eq!(step_guide.steps.len(), 5);
        assert!(
            step_guide.steps[2]
                .text
                .contains("Override System Protections")
        );
        assert!(step_guide.steps[2].note.is_some());
        assert!(
            step_guide.steps[3]
                .text
                .contains("Allow System & App Protection Override")
        );
    }
}
