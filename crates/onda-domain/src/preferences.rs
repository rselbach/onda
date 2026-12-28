//! Typed settings snapshot interpreted by the shared Blood core.
use crate::{
    cleanup::CleanupProvider,
    types::{ActivationMode, HistoryRetention, OutputMode},
};

/// Immutable until the store replaces the cached document.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct Preferences {
    /// Pause media during recording.
    pub pause: bool,
    /// Use the terminal paste shortcut.
    pub terminal: bool,
    /// Play feedback sounds.
    pub sounds: bool,
    /// Save transcripts.
    pub save: bool,
    /// Keep recordings alongside saved transcripts.
    pub audio: bool,
    /// Enable post-processing.
    pub cleanup: bool,
    /// The user completed the wizard.
    pub completed: bool,
    /// First-run setup was shown.
    pub shown: bool,
    /// A first-run wizard is due.
    pub pending: bool,
    clipboard: bool,
    /// Whether the main window was open when Onda last ran.
    pub main_window_open: bool,
    activation: u8,
    retention: u8,
    provider: u8,
}

impl Preferences {
    /// Resolve stored scalar values once per read of the file.
    pub fn resolve(document: &[u8], readable: bool) -> Self {
        crate::blood::preferences(document, readable)
    }
    /// Where a successful dictation goes.
    pub fn output(self) -> OutputMode {
        if self.clipboard {
            OutputMode::Clipboard
        } else {
            OutputMode::Type
        }
    }
    /// Shortcut gesture.
    pub fn activation(self) -> ActivationMode {
        match self.activation {
            1 => ActivationMode::Toggle,
            2 => ActivationMode::Automatic,
            _ => ActivationMode::Hold,
        }
    }
    /// Maximum age for transcripts.
    pub fn retention(self) -> HistoryRetention {
        match self.retention {
            1 => HistoryRetention::Week,
            2 => HistoryRetention::Month,
            _ => HistoryRetention::Forever,
        }
    }
    /// An invalid or unreadable provider authorizes no requests.
    pub fn provider(self) -> Option<CleanupProvider> {
        match self.provider {
            1 => Some(CleanupProvider::OpenRouter),
            2 => Some(CleanupProvider::Fireworks),
            3 => Some(CleanupProvider::DeepSeek),
            4 => Some(CleanupProvider::AppleIntelligence),
            5 => Some(CleanupProvider::Local),
            _ => None,
        }
    }
}
