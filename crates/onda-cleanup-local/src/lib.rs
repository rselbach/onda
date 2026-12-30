//! Local GGUF transcript cleanup: pinned model manifest, prompt framing,
//! wire protocol, and subprocess client for `onda-cleanup-helper`.
//!
//! Inference runs in a separate helper binary (`onda-cleanup-helper`) so its
//! `llama.cpp` / `ggml` copy never collides with `transcribe-cpp`'s vendored
//! `ggml` inside the main Onda executable.

#[allow(unsafe_code)]
mod blood;
mod client;
mod manifest;
mod protocol;

pub use client::{
    DEFAULT_IDLE_UNLOAD, HELPER_BINARY_NAME, HELPER_ENV_VAR, LOCAL_REQUEST_TIMEOUT,
    LocalCleanupClient, resolve_helper_path,
};
pub use manifest::{CleanupModelId, manifest, model_file};
pub use protocol::{
    HelperRequest, HelperResponse, WordTagRow, render_tagged, sanitize_app_name,
};
