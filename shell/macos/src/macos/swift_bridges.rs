//! Minimal safe wrappers over the two Swift `@_cdecl` bridges
//! (`Speech` and `FoundationModels`).

use std::collections::HashMap;
use std::ffi::{CStr, CString, c_char, c_void};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError, mpsc};
use std::thread;

use onda_app::ports::{OnDeviceModel, SystemSpeech, SystemSpeechError};
use onda_domain::cleanup::OnDeviceStatus;
use onda_domain::models::SystemSpeechInfo;

type ProgressCallback = extern "C" fn(*mut c_void, f64);

unsafe extern "C" {
    fn onda_swift_free_string(ptr: *mut c_char);
    fn onda_on_device_availability() -> i32;
    fn onda_on_device_respond(
        instructions: *const c_char,
        prompt: *const c_char,
        out_err: *mut *mut c_char,
    ) -> *mut c_char;
    fn onda_system_speech_current_locale() -> *mut c_char;
    fn onda_system_speech_prepare(
        locale: *const c_char,
        progress_ctx: *mut c_void,
        progress_cb: Option<ProgressCallback>,
        out_kind: *mut i32,
        out_err: *mut *mut c_char,
    ) -> i32;
    fn onda_system_speech_transcribe(
        samples: *const f32,
        count: usize,
        locale: *const c_char,
        out_json: *mut *mut c_char,
        out_kind: *mut i32,
        out_err: *mut *mut c_char,
    ) -> i32;
}

struct SwiftString(*mut c_char);

impl SwiftString {
    fn into_string(self) -> Option<String> {
        if self.0.is_null() {
            return None;
        }
        // SAFETY: Swift allocates valid NUL-terminated UTF-8 via `strdup`.
        let value = unsafe { CStr::from_ptr(self.0) }
            .to_string_lossy()
            .into_owned();
        Some(value)
    }
}

impl Drop for SwiftString {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: Allocated by Swift `strdup`, freed once by `onda_swift_free_string`.
            unsafe { onda_swift_free_string(self.0) };
        }
    }
}

/// Apple Intelligence on-device cleanup model.
pub struct OnDeviceCleanup;

impl OnDeviceModel for OnDeviceCleanup {
    fn status(&self) -> OnDeviceStatus {
        match unsafe { onda_on_device_availability() } {
            0 => OnDeviceStatus::Available,
            2 => OnDeviceStatus::NotEnabled,
            3 => OnDeviceStatus::NotReady,
            _ => OnDeviceStatus::DeviceNotEligible,
        }
    }

    fn respond(&self, instructions: &str, prompt: &str) -> Result<String, String> {
        let instructions = CString::new(instructions).map_err(|e| e.to_string())?;
        let prompt = CString::new(prompt).map_err(|e| e.to_string())?;
        let mut err_ptr: *mut c_char = std::ptr::null_mut();
        let text_ptr =
            unsafe { onda_on_device_respond(instructions.as_ptr(), prompt.as_ptr(), &mut err_ptr) };
        let err = SwiftString(err_ptr).into_string();
        if let Some(text) = SwiftString(text_ptr).into_string() {
            return Ok(text);
        }
        Err(err.unwrap_or_else(|| "the on-device model finished without a result".to_owned()))
    }
}

/// Built-in macOS Speech framework recognizer.
pub struct MacSystemSpeech;

const LANGUAGES: &[&str] = &[
    "ar", "bn", "ca", "cs", "da", "de", "el", "en", "es", "fi", "fr", "gu", "he", "hi", "hr", "hu",
    "id", "it", "ja", "kn", "ko", "ks", "mai", "ml", "mr", "ms", "nb", "ne", "nl", "or", "pa",
    "pl", "pt", "ro", "ru", "sk", "sv", "ta", "te", "th", "tr", "uk", "ur", "vi", "yue", "zh",
];

static NEXT_PROGRESS_ID: AtomicU64 = AtomicU64::new(1);

fn progress_senders() -> &'static Mutex<HashMap<u64, mpsc::Sender<f64>>> {
    static SENDERS: OnceLock<Mutex<HashMap<u64, mpsc::Sender<f64>>>> = OnceLock::new();
    SENDERS.get_or_init(|| Mutex::new(HashMap::new()))
}

struct ProgressGuard(u64);

impl Drop for ProgressGuard {
    fn drop(&mut self) {
        progress_senders()
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&self.0);
    }
}

extern "C" fn forward_progress(ctx: *mut c_void, fraction: f64) {
    let id = ctx as usize as u64;
    if id == 0 {
        return;
    }
    let senders = progress_senders()
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    if let Some(tx) = senders.get(&id) {
        let _ = tx.send(fraction);
    }
}

fn decode_error(code: i32, message: Option<String>) -> SystemSpeechError {
    let detail = message.unwrap_or_else(|| "system speech failed".to_owned());
    match code {
        1 => SystemSpeechError::UnsupportedLocale {
            display_name: detail,
        },
        2 => SystemSpeechError::Cancelled,
        _ => SystemSpeechError::Failed { detail },
    }
}

impl SystemSpeech for MacSystemSpeech {
    fn info(&self) -> SystemSpeechInfo {
        SystemSpeechInfo {
            description: "Built-in macOS speech recognition — no download required".to_owned(),
            languages: LANGUAGES.iter().map(|s| (*s).to_owned()).collect(),
            license_name: "Apple System".to_owned(),
            license_url: "https://www.apple.com/legal/sla/".to_owned(),
            attribution: "Apple Speech Framework".to_owned(),
        }
    }

    fn os_locale(&self) -> String {
        SwiftString(unsafe { onda_system_speech_current_locale() })
            .into_string()
            .unwrap_or_else(|| "en_US".to_owned())
    }

    fn prepare(
        &self,
        locale: &str,
        progress: &mut dyn FnMut(f64),
    ) -> Result<(), SystemSpeechError> {
        let locale = CString::new(locale).map_err(|e| SystemSpeechError::Failed {
            detail: e.to_string(),
        })?;
        let id = NEXT_PROGRESS_ID.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = mpsc::channel::<f64>();
        progress_senders()
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(id, tx);
        let worker = match thread::Builder::new()
            .name("onda-system-speech-prepare".to_owned())
            .spawn(move || {
                let _guard = ProgressGuard(id);
                let mut kind: i32 = 0;
                let mut err_ptr: *mut c_char = std::ptr::null_mut();
                let status = unsafe {
                    onda_system_speech_prepare(
                        locale.as_ptr(),
                        id as usize as *mut c_void,
                        Some(forward_progress),
                        &mut kind,
                        &mut err_ptr,
                    )
                };
                let err = SwiftString(err_ptr).into_string();
                if status == 0 {
                    Ok(())
                } else {
                    Err(decode_error(kind, err))
                }
            }) {
            Ok(worker) => worker,
            Err(error) => {
                progress_senders()
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .remove(&id);
                return Err(SystemSpeechError::Failed {
                    detail: error.to_string(),
                });
            }
        };
        for fraction in rx {
            progress(fraction);
        }
        worker.join().map_err(|_| SystemSpeechError::Failed {
            detail: "system speech prepare panicked".to_owned(),
        })?
    }

    fn transcribe(&self, samples: &[f32], locale: &str) -> Result<Vec<String>, SystemSpeechError> {
        let locale = CString::new(locale).map_err(|e| SystemSpeechError::Failed {
            detail: e.to_string(),
        })?;
        let mut json_ptr: *mut c_char = std::ptr::null_mut();
        let mut kind: i32 = 0;
        let mut err_ptr: *mut c_char = std::ptr::null_mut();
        let status = unsafe {
            onda_system_speech_transcribe(
                samples.as_ptr(),
                samples.len(),
                locale.as_ptr(),
                &mut json_ptr,
                &mut kind,
                &mut err_ptr,
            )
        };
        let json = SwiftString(json_ptr).into_string();
        let err = SwiftString(err_ptr).into_string();
        if status != 0 {
            return Err(decode_error(kind, err));
        }
        let payload = json.ok_or_else(|| SystemSpeechError::Failed {
            detail: "system speech returned no transcript".to_owned(),
        })?;
        serde_json::from_str::<Vec<String>>(&payload).map_err(|error| SystemSpeechError::Failed {
            detail: format!("invalid speech payload: {error}"),
        })
    }
}
