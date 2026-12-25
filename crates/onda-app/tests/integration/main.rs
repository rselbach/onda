//! Consolidated integration tests for `onda-app`.
//!
//! `preview_errors` and `timing_log` remain separate binaries because
//! `tracing` caches log-site interest process-wide.

#[path = "../common/mod.rs"]
mod common;

mod dictate_once;
mod hotkeys;
mod key_names;
mod platform_copy;
mod session;
mod start;
mod system_speech;
mod windows;
