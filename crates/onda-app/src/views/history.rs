//! The History page (HIS-17..HIS-27).

use std::time::SystemTime;

use jiff::Timestamp;
use jiff::tz::TimeZone;
use onda_domain::history::{
    Confirmation, ContextMenuItem, HistoryEntry, context_menu, filter_entries, format_duration,
    original_transcript, row_transcript, settings_caption,
};
use onda_domain::platform::Platform;
use onda_domain::types::HistoryRetention;
use serde_json::json;
use uuid::Uuid;

use super::blood_main::{View, render_json};
use super::{AlertView, ButtonView, ToggleView};

/// One "Keep for" option (HIS-13).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct RetentionOption {
    /// The option.
    pub retention: HistoryRetention,
    /// "1 Week", "1 Month", or "Forever".
    pub title: String,
}

/// A section header (HIS-21). The shell localizes dates.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "kind")]
pub enum DayHeading {
    /// "Today" or "Yesterday".
    Relative {
        /// The text.
        text: String,
    },
    /// Any other local day: weekday, month, and day within the current year
    /// ("Monday, October 27"), month, day, and year otherwise ("December 3,
    /// 2025").
    Date {
        /// Year.
        year: i32,
        /// Month, 1..=12.
        month: u8,
        /// Day of month, 1..=31.
        day: u8,
        /// The date falls in the current year: show the weekday, not the
        /// year.
        in_current_year: bool,
    },
}

#[derive(serde::Deserialize)]
#[serde(remote = "ContextMenuItem")]
enum MenuAction {
    Copy,
    CopyOriginal,
    PlayRecording,
    ShowRecording,
    Divider,
    Delete,
}

/// A context menu item (HIS-24); dividers have an empty title.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct HistoryMenuItem {
    /// What it does.
    #[serde(deserialize_with = "MenuAction::deserialize")]
    pub item: ContextMenuItem,
    /// Title; empty for a divider.
    pub title: String,
}

fn local_time<S: serde::Serializer>(time: &SystemTime, serializer: S) -> Result<S::Ok, S::Error> {
    let text = Timestamp::try_from(*time)
        .map(|stamp| {
            stamp
                .to_zoned(TimeZone::system())
                .strftime("%H:%M")
                .to_string()
        })
        .unwrap_or_default();
    serializer.serialize_str(&text)
}

// The shell gets only HH:MM. The internal reply preserves the exact instant,
// including subsecond precision and dates before the Unix epoch.
fn instant<'de, D: serde::Deserializer<'de>>(d: D) -> Result<SystemTime, D::Error> {
    let (seconds, nanos) = serde::Deserialize::deserialize(d)?;
    Timestamp::new(seconds, nanos)
        .map(SystemTime::from)
        .map_err(serde::de::Error::custom)
}

/// One entry row (HIS-22, HIS-23).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct HistoryRow {
    /// Pass to the entry commands.
    pub id: String,
    /// When it was saved; the shell shows the localized short time.
    #[serde(serialize_with = "local_time", deserialize_with = "instant")]
    pub time: SystemTime,
    /// The rest of the details line after the time: "<app> · <m:ss> ·
    /// Recording", the app and "Recording" only when present.
    pub details: String,
    /// The app identifier for the row icon.
    pub app_id: Option<String>,
    /// The trimmed transcript, or `None` to show `no_text_label` in italics.
    pub transcript: Option<String>,
    /// The raw transcript for the "Original" section (HIS-23).
    pub original: Option<String>,
    /// The entry has a recording.
    pub has_audio: bool,
    /// Context menu, top to bottom.
    pub menu: Vec<HistoryMenuItem>,
}

/// One day of entries, newest first.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct HistorySection {
    /// Header.
    pub heading: DayHeading,
    /// Rows.
    pub rows: Vec<HistoryRow>,
}

/// The page body (HIS-21, HIS-26).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "kind")]
pub enum HistoryContent {
    /// An empty state with its copy.
    Empty {
        /// Headline.
        title: String,
        /// Description.
        message: String,
        /// "Turn On History" (`set_history_enabled(true)`), when offered.
        action: Option<String>,
    },
    /// Nothing matches: the platform's standard "no results for
    /// '<query>'" view.
    NoSearchResults {
        /// The query.
        query: String,
    },
    /// Matching entries by day.
    Sections {
        /// Sections, newest day first.
        sections: Vec<HistorySection>,
    },
}

/// A destructive confirmation (HIS-17, HIS-20). Confirm with
/// `confirm_history_dialog`, cancel with `cancel_history_dialog`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct HistoryDialog {
    /// Title.
    pub title: String,
    /// Note.
    pub message: String,
    /// Destructive button.
    pub confirm_title: String,
    /// "Cancel".
    pub cancel_title: String,
}

impl From<&Confirmation> for HistoryDialog {
    fn from(confirmation: &Confirmation) -> Self {
        Self {
            title: confirmation.title.clone(),
            message: confirmation.message.to_owned(),
            confirm_title: confirmation.confirm_label.to_owned(),
            cancel_title: "Cancel".to_owned(),
        }
    }
}

/// The History page view model.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct HistoryPage {
    /// "Save transcripts".
    pub save_transcripts: ToggleView,
    /// "Keep for".
    pub retention_label: String,
    /// The options.
    pub retention_options: Vec<RetentionOption>,
    /// The selected option.
    pub retention: HistoryRetention,
    /// The picker is enabled (history on and the latest entries are loaded).
    pub retention_enabled: bool,
    /// "Keep audio recordings".
    pub keep_audio: ToggleView,
    /// Caption under the bar (HIS-18).
    pub caption: String,
    /// "Search transcripts".
    pub search_prompt: String,
    /// The current query.
    pub query: String,
    /// "Clear History…", disabled when empty.
    pub clear_button: ButtonView,
    /// Its tooltip.
    pub clear_tooltip: String,
    /// The body.
    pub content: HistoryContent,
    /// A confirmation to show.
    pub dialog: Option<HistoryDialog>,
    /// "History Error" alert; dismiss with `dismiss_history_error`.
    pub error: Option<AlertView>,
    /// The entry whose copy button shows the checkmark (for 1.5 s).
    pub copied_entry: Option<String>,
    /// "Copy".
    pub copy_label: String,
    /// "Copied".
    pub copied_label: String,
    /// "No text".
    pub no_text_label: String,
    /// "Original".
    pub original_label: String,
}

/// What the History page is built from.
#[derive(Debug, Clone, Copy)]
pub struct HistoryInputs<'a> {
    /// Entries, newest first.
    pub entries: &'a [HistoryEntry],
    /// The latest history read succeeded without an intervening mutation.
    pub entries_current: bool,
    /// Search query.
    pub query: &'a str,
    /// Save transcripts.
    pub history_enabled: bool,
    /// Keep audio recordings.
    pub keep_audio: bool,
    /// Keep for.
    pub retention: HistoryRetention,
    /// Now, for Today and Yesterday.
    pub now: Timestamp,
    /// The local time zone that decides days.
    pub tz: &'a TimeZone,
    /// A pending confirmation.
    pub dialog: Option<&'a Confirmation>,
    /// The last error message.
    pub error: Option<&'a str>,
    /// The entry just copied.
    pub copied: Option<Uuid>,
    /// The system Onda runs on, for the copy that names it.
    pub platform: Platform,
}

/// Builds the History page.
pub fn history_page(i: HistoryInputs<'_>) -> HistoryPage {
    let date = |d: jiff::civil::Date| json!({"year": d.year(), "month": d.month(), "day": d.day()});
    let today = i.tz.to_datetime(i.now).date();
    let entries = filter_entries(i.entries, i.query).into_iter().map(|e| json!({
        "id": e.id.to_string(), "time": [e.timestamp.as_second(), e.timestamp.subsec_nanosecond()],
        "date": date(i.tz.to_datetime(e.timestamp).date()), "duration": format_duration(e.duration),
        "app": e.app_name, "app_id": e.app_bundle_id, "transcript": row_transcript(e),
        "original": original_transcript(e), "audio": e.has_audio(), "menu": context_menu(e),
    })).collect::<Vec<_>>();
    render_json(
        View::History,
        json!({
            "entries": entries, "today": date(today), "yesterday": today.yesterday().ok().map(date),
            "stored": !i.entries.is_empty(), "current": i.entries_current, "query": i.query,
            "enabled": i.history_enabled, "audio": i.keep_audio, "retention": i.retention,
            "caption": settings_caption(i.history_enabled, i.keep_audio, i.platform),
            "dialog": i.dialog.map(HistoryDialog::from), "error": i.error,
            "copied": i.copied.map(|id| id.to_string()), "manager": i.platform.file_manager_term,
        }),
    )
}
