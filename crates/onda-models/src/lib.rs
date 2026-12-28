//! Model manager: downloads, validates, and deletes model folders under
//! `<data>/Models/<model-id>/` (DL-1..DL-15).
//!
//! The manager knows nothing about inference runtimes. Each backend owns the
//! file list of its models (MOD-1, DL-6) and injects it as an
//! [`onda_domain::manifest::ModelManifest`] lookup.

mod error;
mod event;
mod integrity;
mod manager;
mod remove;
mod validate;

#[cfg(test)]
mod tests;

pub use error::Error;
pub use event::{DownloadEvent, DownloadEventKind};
pub use integrity::VERIFIED_MARKER;
pub use manager::{DownloadOutcome, ManagedModelId, ModelManager};
pub use validate::validate_folder;
