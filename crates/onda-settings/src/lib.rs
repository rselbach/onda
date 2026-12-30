//! Typed Onda settings.
//!
//! [`Settings`] owns `<data>/settings.json` (SET-1): one JSON object, one key
//! per setting ([`Key`]), written atomically. Reads are total (SET-2) and
//! computed defaults are never written back (SET-2a).

mod key;
mod store;

pub use key::Key;
pub use store::{SettingEnum, Settings, SettingsError, SettingsRead};
