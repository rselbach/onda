//! History entry metadata, path, timestamp, and WAV rules in Blood.
use super::{render, render_bytes};
use crate::history::{EntryAudio, HistoryEntry, MetadataError, PathComponent};
use {
    jiff::Timestamp,
    serde::{Deserialize, Serialize},
    uuid::Uuid,
};

unsafe extern "C" {
    fn onda_he_safe_name(name: *const u8, len: usize) -> bool;
    fn onda_he_directory_name(_: i64, _: i32, _: *const u8, _: usize, _: *mut u8, _: usize) -> u64;
    pub(crate) safe fn onda_he_wav_data_len(sample_count: u64) -> u64;
    fn onda_he_encode_wav(samples: *const f32, len: usize, out: *mut u8, size: usize) -> u64;
    fn onda_he_encode_metadata(data: *const u8, len: usize, out: *mut u8, size: usize) -> u64;
    fn onda_he_decode_metadata(data: *const u8, len: usize, out: *mut u8, size: usize) -> u64;
}

pub(crate) fn safe_name(name: &str) -> bool {
    // SAFETY: The UTF-8 bytes are borrowed only for this synchronous call.
    unsafe { onda_he_safe_name(name.as_ptr(), name.len()) }
}
pub(crate) fn directory_name(s: i64, n: i32, id: &[u8; 16]) -> String {
    // SAFETY: The id has 16 bytes and the output buffer is exclusively borrowed.
    render(64, |out| unsafe {
        onda_he_directory_name(s, n, id.as_ptr(), id.len(), out.as_mut_ptr(), out.len())
    })
    .unwrap_or_default()
}
pub(crate) fn wav_data_len(sample_count: usize) -> Option<u32> {
    let encoded = onda_he_wav_data_len(sample_count as u64);
    (encoded != 0).then(|| (encoded - 1) as u32)
}
pub(crate) fn encode_wav(samples: &[f32], capacity: usize) -> Option<Vec<u8>> {
    // SAFETY: The input and output buffers are live and disjoint for this call.
    render_bytes(capacity, |out| unsafe {
        onda_he_encode_wav(samples.as_ptr(), samples.len(), out.as_mut_ptr(), out.len())
    })
}

#[derive(Serialize, Deserialize)]
struct Wire {
    id: [u8; 16],
    seconds: i64,
    nanos: i32,
    duration: f64,
    sample_rate: u32,
    audio_byte_count: u64,
    was_post_processed: bool,
    model_id: String,
    model_name: String,
    language: String,
    transcript: String,
    directory_name: String,
    audio_filename: Option<String>,
    raw_transcript: Option<String>,
    post_processing_error_description: Option<String>,
    app_name: Option<String>,
    app_bundle_id: Option<String>,
}

fn component(name: String) -> Result<PathComponent, MetadataError> {
    PathComponent::new(name.as_str()).ok_or(MetadataError::UnsafeName(name))
}
fn malformed(reason: &str) -> MetadataError {
    MetadataError::Malformed(reason.into())
}
fn entry(wire: Wire) -> Result<HistoryEntry, MetadataError> {
    let audio = match wire.audio_filename {
        Some(filename) => Some(EntryAudio {
            filename: component(filename)?,
            byte_count: wire.audio_byte_count,
        }),
        None => None,
    };
    let timestamp = Timestamp::new(wire.seconds, wire.nanos)
        .map_err(|err| malformed(&format!("timestamp: {err}")))?;
    Ok(HistoryEntry {
        id: Uuid::from_bytes(wire.id),
        timestamp,
        duration: wire.duration,
        sample_rate: wire.sample_rate,
        model_id: wire.model_id,
        model_name: wire.model_name,
        language: wire.language,
        transcript: wire.transcript,
        raw_transcript: wire.raw_transcript,
        was_post_processed: wire.was_post_processed,
        post_processing_error_description: wire.post_processing_error_description,
        app_name: wire.app_name,
        app_bundle_id: wire.app_bundle_id,
        directory_name: component(wire.directory_name)?,
        audio,
    })
}

pub(crate) fn encode_metadata(entry: &HistoryEntry) -> serde_json::Result<Vec<u8>> {
    let data = serde_json::to_vec(&Wire {
        id: *entry.id.as_bytes(),
        seconds: entry.timestamp.as_second(),
        nanos: entry.timestamp.subsec_nanosecond(),
        duration: entry.duration,
        sample_rate: entry.sample_rate,
        audio_byte_count: entry.audio_byte_count(),
        was_post_processed: entry.was_post_processed,
        model_id: entry.model_id.clone(),
        model_name: entry.model_name.clone(),
        language: entry.language.clone(),
        transcript: entry.transcript.clone(),
        directory_name: entry.directory_name.as_str().to_owned(),
        audio_filename: entry
            .audio
            .as_ref()
            .map(|audio| audio.filename.as_str().to_owned()),
        raw_transcript: entry.raw_transcript.clone(),
        post_processing_error_description: entry.post_processing_error_description.clone(),
        app_name: entry.app_name.clone(),
        app_bundle_id: entry.app_bundle_id.clone(),
    })?;
    // SAFETY: The input and output buffers are live and disjoint for this call.
    render_bytes(data.len() + 512, |out| unsafe {
        onda_he_encode_metadata(data.as_ptr(), data.len(), out.as_mut_ptr(), out.len())
    })
    .ok_or_else(|| serde_json::Error::io(std::io::Error::other("metadata encoding failed")))
}

pub(crate) fn decode_metadata(bytes: &[u8]) -> Result<HistoryEntry, MetadataError> {
    // SAFETY: The input is borrowed and the output buffer is exclusively borrowed.
    let raw = render_bytes(bytes.len() + 128, |out| unsafe {
        onda_he_decode_metadata(bytes.as_ptr(), bytes.len(), out.as_mut_ptr(), out.len())
    })
    .ok_or_else(|| malformed("metadata decoding failed"))?;
    let (&status, payload) = raw.split_first().ok_or_else(|| malformed("empty result"))?;
    match status {
        0 => entry(serde_json::from_slice(payload).map_err(|err| malformed(&err.to_string()))?),
        1 => Err(malformed(&String::from_utf8_lossy(payload))),
        2 => Err(MetadataError::UnsafeName(
            String::from_utf8_lossy(payload).into_owned(),
        )),
        _ => Err(malformed("unknown metadata error")),
    }
}
