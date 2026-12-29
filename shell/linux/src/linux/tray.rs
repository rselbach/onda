//! Optional StatusNotifierItem that renders the core's status menu. The
//! launcher remains usable without a tray.

use std::sync::LazyLock;

use ksni::blocking::TrayMethods;
use ksni::menu::{CheckmarkItem, StandardItem, SubMenu};
use onda_domain::languages::LanguageSetting;
use onda_domain::status_menu::{DictationMenuAction, StatusMenu};
use onda_domain::tray::{TrayIcon, TrayView};
use onda_domain::updates::UpdateAction;

use super::{Message, send};

/// What a tray choice asks for. `host::Host::tray` maps each to its core call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    /// A click on the icon itself.
    ToggleWindow,
    MenuWillOpen,
    FixPermissions,
    ToggleDictation,
    CancelDictation,
    DeliverLastTranscript,
    DeliverTranscript(String),
    ShowAllHistory,
    RetryFailedDictation,
    DiscardFailedDictation,
    RetryModelLoad,
    RedownloadModel,
    SelectLanguage(LanguageSetting),
    ChooseOtherLanguage,
    OpenApp,
    OpenSettings,
    Update(UpdateAction),
    Quit,
}

pub struct Tray {
    events: async_channel::Sender<Message>,
    pub view: TrayView,
    /// `None` until the core sends its first menu.
    pub menu: Option<StatusMenu>,
}

const APP_ICON_32: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/tray-icon-32.argb32"));
const APP_ICON_64: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/tray-icon-64.argb32"));
const APP_ICON_128: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/tray-icon-128.argb32"));

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Badge {
    None,
    Recording,
    Transcribing,
    Preparing,
    Warning,
}

fn badge_for(icon: TrayIcon) -> Badge {
    match icon {
        TrayIcon::Ready => Badge::None,
        TrayIcon::Recording => Badge::Recording,
        TrayIcon::Transcribing => Badge::Transcribing,
        // a small corner badge cannot draw a ring; the title carries the percentage
        TrayIcon::Preparing | TrayIcon::ProgressRing { .. } => Badge::Preparing,
        TrayIcon::Warning => Badge::Warning,
    }
}

fn badge_fill(badge: Badge) -> Option<[u8; 3]> {
    match badge {
        Badge::None => None,
        Badge::Recording => Some([239, 68, 68]),
        Badge::Transcribing => Some([56, 189, 248]),
        Badge::Preparing => Some([37, 99, 235]),
        Badge::Warning => Some([245, 158, 11]),
    }
}

fn composite_over(dst: &mut [u8], src_a: f32, src_rgb: [u8; 3]) {
    if src_a <= 0.0 {
        return;
    }
    let dst_a = f32::from(dst[0]) / 255.0;
    let out_a = src_a + dst_a * (1.0 - src_a);
    if out_a <= 0.0 {
        return;
    }
    for i in 0..3 {
        let s = f32::from(src_rgb[i]) / 255.0;
        let d = f32::from(dst[i + 1]) / 255.0;
        let c = (s * src_a + d * dst_a * (1.0 - src_a)) / out_a;
        dst[i + 1] = (c * 255.0).round().clamp(0.0, 255.0) as u8;
    }
    dst[0] = (out_a * 255.0).round().clamp(0.0, 255.0) as u8;
}

fn render_icon(size: i32, base: &[u8], badge: Badge) -> ksni::Icon {
    let mut data = base.to_vec();
    if let Some(fill) = badge_fill(badge) {
        let dim = size as f32;
        let cx = dim * 0.79;
        let cy = dim * 0.79;
        let outer_r = dim * 0.18;
        let inner_r = dim * 0.135;
        let ring = [15, 23, 42];
        for y in 0..size {
            let dy = (y as f32 + 0.5) - cy;
            for x in 0..size {
                let dx = (x as f32 + 0.5) - cx;
                let dist = dx.hypot(dy);
                if dist >= outer_r + 1.0 {
                    continue;
                }
                let idx = ((y * size + x) * 4) as usize;
                let outer_cov = (outer_r + 0.5 - dist).clamp(0.0, 1.0);
                composite_over(&mut data[idx..idx + 4], outer_cov, ring);
                let inner_cov = (inner_r + 0.5 - dist).clamp(0.0, 1.0);
                composite_over(&mut data[idx..idx + 4], inner_cov, fill);
            }
        }
    }
    ksni::Icon {
        width: size,
        height: size,
        data,
    }
}

fn build_pixmaps(badge: Badge) -> Vec<ksni::Icon> {
    [(32, APP_ICON_32), (64, APP_ICON_64), (128, APP_ICON_128)]
        .into_iter()
        .map(|(size, bytes)| render_icon(size, bytes, badge))
        .collect()
}

fn icon_pixmaps(icon: TrayIcon) -> Vec<ksni::Icon> {
    static READY: LazyLock<Vec<ksni::Icon>> = LazyLock::new(|| build_pixmaps(Badge::None));
    static RECORDING: LazyLock<Vec<ksni::Icon>> = LazyLock::new(|| build_pixmaps(Badge::Recording));
    static TRANSCRIBING: LazyLock<Vec<ksni::Icon>> =
        LazyLock::new(|| build_pixmaps(Badge::Transcribing));
    static PREPARING: LazyLock<Vec<ksni::Icon>> = LazyLock::new(|| build_pixmaps(Badge::Preparing));
    static WARNING: LazyLock<Vec<ksni::Icon>> = LazyLock::new(|| build_pixmaps(Badge::Warning));

    match badge_for(icon) {
        Badge::None => READY.clone(),
        Badge::Recording => RECORDING.clone(),
        Badge::Transcribing => TRANSCRIBING.clone(),
        Badge::Preparing => PREPARING.clone(),
        Badge::Warning => WARNING.clone(),
    }
}

/// DBusMenu reads a single underscore as an access-key marker and hides it.
fn label(text: &str) -> String {
    text.replace('_', "__")
}

fn item(title: &str, enabled: bool, command: Command) -> ksni::MenuItem<Tray> {
    StandardItem {
        label: label(title),
        enabled,
        activate: Box::new(move |tray: &mut Tray| {
            send(&tray.events, Message::Tray(command.clone()))
        }),
        ..Default::default()
    }
    .into()
}

fn submenu(title: &str, submenu: Vec<ksni::MenuItem<Tray>>) -> ksni::MenuItem<Tray> {
    SubMenu {
        label: label(title),
        submenu,
        ..Default::default()
    }
    .into()
}

impl ksni::Tray for Tray {
    fn id(&self) -> String {
        super::application_id()
    }
    fn title(&self) -> String {
        self.view.accessibility_label.clone()
    }
    fn icon_name(&self) -> String {
        // Leave IconName empty so StatusNotifierItem hosts always render our
        // embedded ARGB32 IconPixmap rather than trying theme lookups (which
        // fail on some shells and draw a blank fallback box).
        String::new()
    }
    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        icon_pixmaps(self.view.icon)
    }
    fn tool_tip(&self) -> ksni::ToolTip {
        ksni::ToolTip {
            title: self.view.accessibility_label.clone(),
            ..Default::default()
        }
    }
    fn activate(&mut self, _: i32, _: i32) {
        send(&self.events, Message::Tray(Command::ToggleWindow));
    }
    fn menu_about_to_show(&mut self) {
        send(&self.events, Message::Tray(Command::MenuWillOpen));
    }
    fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
        use ksni::MenuItem::Separator;
        let header = |text: &str| {
            StandardItem {
                label: label(text),
                enabled: false,
                ..Default::default()
            }
            .into()
        };
        // the core has sent no menu yet, so the tray's own label stands in
        let Some(menu) = &self.menu else {
            return vec![
                header(&self.view.accessibility_label),
                item("Quit Onda", true, Command::Quit),
            ];
        };
        let mut items = vec![header(&menu.header)];
        if let Some(fix) = &menu.fix_permissions {
            items.push(item(fix.title, fix.enabled, Command::FixPermissions));
        }
        items.push(item(menu.dictation.title, true, Command::ToggleDictation));
        if menu.dictation.action == DictationMenuAction::Stop {
            // Escape is claimed on X11 only, so the tray always offers the
            // cancel
            items.push(item("Cancel Dictation", true, Command::CancelDictation));
        }
        items.push(item(
            menu.last_transcript.title,
            menu.last_transcript.enabled,
            Command::DeliverLastTranscript,
        ));
        if let Some(recent) = &menu.recent_transcripts {
            let mut entries: Vec<_> = recent
                .items
                .iter()
                .map(|entry| {
                    item(
                        &entry.title,
                        recent.items_enabled,
                        Command::DeliverTranscript(entry.text.clone()),
                    )
                })
                .collect();
            entries.push(Separator);
            entries.push(item(recent.show_all_title, true, Command::ShowAllHistory));
            items.push(submenu(recent.title, entries));
        }
        for (entry, command) in [
            (&menu.retry_failed_dictation, Command::RetryFailedDictation),
            (
                &menu.discard_failed_recording,
                Command::DiscardFailedDictation,
            ),
            (&menu.retry_model_load, Command::RetryModelLoad),
            (&menu.redownload_model, Command::RedownloadModel),
        ] {
            if let Some(entry) = entry {
                items.push(item(entry.title, entry.enabled, command));
            }
        }
        items.push(Separator);
        let language = &menu.language;
        let mut languages: Vec<_> = language
            .items
            .iter()
            .filter_map(|entry| {
                let command = Command::SelectLanguage(LanguageSetting::parse(&entry.code)?);
                Some(
                    CheckmarkItem {
                        label: label(&entry.name),
                        enabled: language.items_enabled,
                        checked: entry.checked,
                        activate: Box::new(move |tray: &mut Tray| {
                            send(&tray.events, Message::Tray(command.clone()))
                        }),
                        ..Default::default()
                    }
                    .into(),
                )
            })
            .collect();
        languages.push(Separator);
        languages.push(item(
            language.other_title,
            true,
            Command::ChooseOtherLanguage,
        ));
        // DBusMenu has no subtitles, so the parent names the current language
        items.push(submenu(
            &format!("{}: {}", language.title, language.subtitle),
            languages,
        ));
        items.push(Separator);
        items.push(item(
            menu.open_app.title,
            menu.open_app.enabled,
            Command::OpenApp,
        ));
        items.push(item(
            menu.settings.title,
            menu.settings.enabled,
            Command::OpenSettings,
        ));
        items.push(Separator);
        items.push(item(
            &menu.update.title,
            menu.update.enabled,
            Command::Update(menu.update.action),
        ));
        items.push(Separator);
        items.push(item(menu.quit.title, menu.quit.enabled, Command::Quit));
        items
    }
}

enum TrayUpdate {
    View(TrayView),
    Menu(Box<StatusMenu>),
    Shutdown,
}

/// Non-blocking handle to the StatusNotifierItem tray. Updates are coalesced
/// and applied on a background thread so D-Bus stalls never block GTK; drop
/// shuts the tray down cleanly.
pub struct TrayHandle {
    tx: std::sync::mpsc::Sender<TrayUpdate>,
    done: std::sync::Arc<(std::sync::Mutex<bool>, std::sync::Condvar)>,
}

impl TrayHandle {
    pub fn set_view(&self, view: TrayView) {
        let _ = self.tx.send(TrayUpdate::View(view));
    }

    pub fn set_menu(&self, menu: StatusMenu) {
        let _ = self.tx.send(TrayUpdate::Menu(Box::new(menu)));
    }
}

impl Drop for TrayHandle {
    fn drop(&mut self) {
        let _ = self.tx.send(TrayUpdate::Shutdown);
        let (lock, cv) = &*self.done;
        let mut finished = lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while !*finished {
            let remaining = deadline.saturating_duration_since(std::time::Instant::now());
            if remaining.is_zero() {
                break;
            }
            let (guard, timeout) = cv
                .wait_timeout(finished, remaining)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            finished = guard;
            if timeout.timed_out() {
                break;
            }
        }
    }
}

pub fn start(events: async_channel::Sender<Message>) -> Option<TrayHandle> {
    let (tx, rx) = std::sync::mpsc::channel();
    let done = std::sync::Arc::new((std::sync::Mutex::new(false), std::sync::Condvar::new()));
    let worker_done = std::sync::Arc::clone(&done);
    std::thread::Builder::new()
        .name("onda-tray".into())
        .spawn(move || {
            struct DoneGuard(std::sync::Arc<(std::sync::Mutex<bool>, std::sync::Condvar)>);
            impl Drop for DoneGuard {
                fn drop(&mut self) {
                    let (lock, cv) = &*self.0;
                    *lock
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner) = true;
                    cv.notify_all();
                }
            }
            let _done_guard = DoneGuard(worker_done);
            let mut tray = Tray {
                events,
                view: TrayView {
                    icon: TrayIcon::Preparing,
                    red_tint: false,
                    accessibility_label: "Onda".into(),
                },
                menu: None,
            };
            let mut shutdown = false;
            while let Ok(msg) = rx.try_recv() {
                match msg {
                    TrayUpdate::View(view) => tray.view = view,
                    TrayUpdate::Menu(menu) => tray.menu = Some(*menu),
                    TrayUpdate::Shutdown => shutdown = true,
                }
            }
            if shutdown {
                return;
            }
            let handle = match tray.assume_sni_available(true).spawn() {
                Ok(handle) => handle,
                Err(error) => {
                    tracing::debug!(%error, "tray unavailable");
                    return;
                }
            };
            while let Ok(first) = rx.recv() {
                let mut latest_view = None;
                let mut latest_menu = None;
                let mut shutdown = false;
                let mut absorb = |msg: TrayUpdate| match msg {
                    TrayUpdate::View(view) => latest_view = Some(view),
                    TrayUpdate::Menu(menu) => latest_menu = Some(menu),
                    TrayUpdate::Shutdown => shutdown = true,
                };
                absorb(first);
                while let Ok(next) = rx.try_recv() {
                    absorb(next);
                }
                if shutdown {
                    handle.shutdown();
                    return;
                }
                if latest_view.is_some() || latest_menu.is_some() {
                    handle.update(|tray| {
                        if let Some(view) = latest_view {
                            tray.view = view;
                        }
                        if let Some(menu) = latest_menu {
                            tray.menu = Some(*menu);
                        }
                    });
                }
            }
            handle.shutdown();
        })
        .ok()?;
    Some(TrayHandle { tx, done })
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::time::SystemTime;

    use onda_domain::privacy_naming::PrivacyNaming;
    use onda_domain::setup::MissingPermission;
    use onda_domain::status_menu::{LanguageMenuItem, RecentTranscriptItem, StatusMenuInput};
    use onda_domain::tray::{AppStatus, tray_view};
    use onda_domain::types::{ModelState, OutputMode, SessionPhase};
    use onda_domain::updates::{UpdateStatus, update_control};

    use super::*;

    fn input(model_state: &ModelState) -> StatusMenuInput<'_> {
        StatusMenuInput {
            status: AppStatus::Ready,
            hotkey_display: "Ctrl+Alt+Space",
            first_run_pending: false,
            missing_permission: None,
            privacy_naming: PrivacyNaming::Accessibility,
            phase: SessionPhase::Idle,
            output_mode: OutputMode::Type,
            last_transcript_preview: Some("Troy Barnes joined the study group.".into()),
            recent_transcripts: [
                "Troy Barnes joined the study group.",
                "save it as troy_barnes",
            ]
            .into_iter()
            .map(|text| RecentTranscriptItem {
                title: text.into(),
                time: SystemTime::UNIX_EPOCH.try_into().unwrap(),
                app_name: Some("Greendale Messenger".into()),
                text: text.into(),
            })
            .collect(),
            has_failed_dictation: false,
            can_start_session: true,
            model_state,
            load_in_flight: false,
            selected_model_on_disk: false,
            current_language_name: "English".into(),
            languages: [("auto", "Automatic", false), ("en", "English", true)]
                .into_iter()
                .map(|(code, name, checked)| LanguageMenuItem {
                    code: code.into(),
                    name: name.into(),
                    checked,
                })
                .collect(),
            update: update_control(&UpdateStatus::Idle, false),
        }
    }

    /// Activates every item of the tray's menu and writes one line per row:
    /// the label, in brackets when disabled, then the command it sent.
    fn rows(tray: &mut Tray, sent: &async_channel::Receiver<Message>) -> Vec<String> {
        fn walk(
            items: Vec<ksni::MenuItem<Tray>>,
            indent: &str,
            tray: &mut Tray,
            sent: &async_channel::Receiver<Message>,
            rows: &mut Vec<String>,
        ) {
            for item in items {
                let (label, enabled) = match item {
                    ksni::MenuItem::Separator => {
                        rows.push(format!("{indent}---"));
                        continue;
                    }
                    ksni::MenuItem::SubMenu(menu) => {
                        rows.push(format!("{indent}{}", menu.label));
                        walk(menu.submenu, &format!("{indent}  "), tray, sent, rows);
                        continue;
                    }
                    ksni::MenuItem::Standard(item) => {
                        (item.activate)(tray);
                        (item.label, item.enabled)
                    }
                    ksni::MenuItem::Checkmark(item) => {
                        (item.activate)(tray);
                        let mark = if item.checked { "✓" } else { "·" };
                        (format!("{mark} {}", item.label), item.enabled)
                    }
                    ksni::MenuItem::RadioGroup(_) => panic!("the tray builds no radio groups"),
                };
                let label = if enabled { label } else { format!("[{label}]") };
                rows.push(match sent.try_recv() {
                    // a language's `Debug` output is its index in the catalog
                    Ok(Message::Tray(Command::SelectLanguage(language))) => {
                        format!("{indent}{label} => SelectLanguage({})", language.code())
                    }
                    Ok(Message::Tray(command)) => format!("{indent}{label} => {command:?}"),
                    Ok(_) => panic!("{label} sent something other than a tray command"),
                    Err(_) => format!("{indent}{label}"),
                });
            }
        }
        let mut rows = Vec::new();
        walk(ksni::Tray::menu(tray), "", tray, sent, &mut rows);
        rows
    }

    #[test]
    fn every_item_sends_its_command() {
        struct Case {
            status: AppStatus,
            adjust: fn(&mut StatusMenuInput),
            want: &'static [&'static str],
        }
        let failed = ModelState::Error {
            message: "Failed to load the transcription model".into(),
        };
        let cases = BTreeMap::from([
            (
                "idle, with every optional item",
                Case {
                    status: AppStatus::Ready,
                    adjust: |input| {
                        input.missing_permission = Some(MissingPermission::Microphone);
                        input.has_failed_dictation = true;
                        input.selected_model_on_disk = true;
                        input.update = update_control(
                            &UpdateStatus::Ready {
                                version: "3.3.0".into(),
                            },
                            false,
                        );
                    },
                    want: &[
                        "[Microphone Access Needed]",
                        "Fix Permissions… => FixPermissions",
                        "Start Dictation => ToggleDictation",
                        "Paste Last Transcript => DeliverLastTranscript",
                        "Recent Transcripts",
                        "  Troy Barnes joined the study group. => \
                         DeliverTranscript(\"Troy Barnes joined the study group.\")",
                        "  save it as troy__barnes => DeliverTranscript(\"save it as troy_barnes\")",
                        "  ---",
                        "  Show All History… => ShowAllHistory",
                        "Retry Failed Dictation => RetryFailedDictation",
                        "Discard Failed Recording => DiscardFailedDictation",
                        "Retry Loading Model => RetryModelLoad",
                        "Re-download Model => RedownloadModel",
                        "---",
                        "Language: English",
                        "  · Automatic => SelectLanguage(auto)",
                        "  ✓ English => SelectLanguage(en)",
                        "  ---",
                        "  Other Language… => ChooseOtherLanguage",
                        "---",
                        "Open Onda => OpenApp",
                        "Settings… => OpenSettings",
                        "---",
                        "Restart to Update => Update(Restart)",
                        "---",
                        "Quit Onda => Quit",
                    ],
                },
            ),
            (
                "recording",
                Case {
                    status: AppStatus::Recording,
                    adjust: |input| {
                        input.phase = SessionPhase::Recording { provisional: false };
                        input.output_mode = OutputMode::Clipboard;
                        input.has_failed_dictation = true;
                        input.can_start_session = false;
                    },
                    want: &[
                        "[Recording…]",
                        "Stop Dictation => ToggleDictation",
                        "Cancel Dictation => CancelDictation",
                        "[Copy Last Transcript] => DeliverLastTranscript",
                        "Recent Transcripts",
                        "  [Troy Barnes joined the study group.] => \
                         DeliverTranscript(\"Troy Barnes joined the study group.\")",
                        "  [save it as troy__barnes] => \
                         DeliverTranscript(\"save it as troy_barnes\")",
                        "  ---",
                        "  Show All History… => ShowAllHistory",
                        "[Retry Failed Dictation] => RetryFailedDictation",
                        "[Discard Failed Recording] => DiscardFailedDictation",
                        "---",
                        "Language: English",
                        "  [· Automatic] => SelectLanguage(auto)",
                        "  [✓ English] => SelectLanguage(en)",
                        "  ---",
                        "  Other Language… => ChooseOtherLanguage",
                        "---",
                        "Open Onda => OpenApp",
                        "Settings… => OpenSettings",
                        "---",
                        "Check for Updates… => Update(Check)",
                        "---",
                        "Quit Onda => Quit",
                    ],
                },
            ),
            (
                "transcribing, with nothing optional",
                Case {
                    status: AppStatus::Transcribing,
                    adjust: |input| {
                        input.phase = SessionPhase::Transcribing;
                        input.last_transcript_preview = None;
                        input.recent_transcripts.clear();
                        input.languages.clear();
                    },
                    want: &[
                        "[Transcribing…]",
                        "Cancel Dictation => ToggleDictation",
                        "[Paste Last Transcript] => DeliverLastTranscript",
                        "---",
                        "Language: English",
                        "  ---",
                        "  Other Language… => ChooseOtherLanguage",
                        "---",
                        "Open Onda => OpenApp",
                        "Settings… => OpenSettings",
                        "---",
                        "Check for Updates… => Update(Check)",
                        "---",
                        "Quit Onda => Quit",
                    ],
                },
            ),
        ]);
        for (name, tc) in cases {
            let ready = ModelState::Ready;
            let mut input = input(if tc.status == AppStatus::Ready {
                &failed
            } else {
                &ready
            });
            input.status = tc.status;
            (tc.adjust)(&mut input);
            let (events, sent) = async_channel::unbounded();
            let mut tray = Tray {
                events,
                view: tray_view(
                    input.status,
                    input.missing_permission,
                    input.first_run_pending,
                    input.privacy_naming,
                ),
                menu: Some(StatusMenu::resolve(input)),
            };
            assert_eq!(rows(&mut tray, &sent), tc.want, "{name}");
        }
    }

    #[test]
    fn the_first_row_is_the_cores_header() {
        let (events, sent) = async_channel::unbounded();
        let ready = ModelState::Ready;
        let input = input(&ready);
        let mut tray = Tray {
            events,
            view: tray_view(
                input.status,
                input.missing_permission,
                input.first_run_pending,
                input.privacy_naming,
            ),
            menu: Some(StatusMenu::resolve(input)),
        };
        assert_eq!(
            rows(&mut tray, &sent).first().map(String::as_str),
            Some("[Ready to Dictate — Ctrl+Alt+Space]")
        );
    }

    #[test]
    fn offers_only_quit_before_the_first_menu() {
        let (events, sent) = async_channel::unbounded();
        let mut tray = Tray {
            events,
            view: tray_view(
                AppStatus::Preparing { progress: None },
                None,
                false,
                PrivacyNaming::Accessibility,
            ),
            menu: None,
        };
        assert_eq!(
            rows(&mut tray, &sent),
            ["[Onda, preparing speech model]", "Quit Onda => Quit"]
        );
    }

    #[test]
    fn icon_click_and_menu_opening_reach_the_shell() {
        let (events, sent) = async_channel::unbounded();
        let mut tray = Tray {
            events,
            view: tray_view(AppStatus::Ready, None, false, PrivacyNaming::Accessibility),
            menu: None,
        };
        ksni::Tray::activate(&mut tray, 0, 0);
        ksni::Tray::menu_about_to_show(&mut tray);
        let mut got = Vec::new();
        while let Ok(Message::Tray(command)) = sent.try_recv() {
            got.push(command);
        }
        assert_eq!(got, [Command::ToggleWindow, Command::MenuWillOpen]);
    }

    #[test]
    fn icon_and_tooltip_follow_the_app_status() {
        let cases = BTreeMap::from([
            (
                "ready",
                (
                    AppStatus::Ready,
                    None,
                    Badge::None,
                    "Onda, ready to dictate",
                ),
            ),
            (
                "recording",
                (
                    AppStatus::Recording,
                    None,
                    Badge::Recording,
                    "Onda, recording",
                ),
            ),
            (
                "transcribing",
                (
                    AppStatus::Transcribing,
                    None,
                    Badge::Transcribing,
                    "Onda, transcribing",
                ),
            ),
            (
                "loading a model",
                (
                    AppStatus::Preparing { progress: None },
                    None,
                    Badge::Preparing,
                    "Onda, preparing speech model",
                ),
            ),
            (
                "downloading a model",
                (
                    AppStatus::Preparing {
                        progress: Some(0.426),
                    },
                    None,
                    Badge::Preparing,
                    "Onda, preparing speech model, 42 percent",
                ),
            ),
            (
                "no model",
                (
                    AppStatus::Unavailable,
                    None,
                    Badge::Warning,
                    "Onda, model unavailable",
                ),
            ),
            (
                "microphone access missing",
                (
                    AppStatus::Ready,
                    Some(MissingPermission::Microphone),
                    Badge::Warning,
                    "Onda, microphone access needed",
                ),
            ),
        ]);
        let mut seen_by_badge: Vec<(Badge, Vec<u8>)> = Vec::new();
        for (name, (status, missing, want_badge, want_label)) in cases {
            let (events, _sent) = async_channel::unbounded();
            let tray = Tray {
                events,
                view: tray_view(status, missing, false, PrivacyNaming::Accessibility),
                menu: None,
            };
            assert_eq!(ksni::Tray::icon_name(&tray), "", "{name}");
            let pixmaps = ksni::Tray::icon_pixmap(&tray);
            let dims: Vec<(i32, i32)> = pixmaps.iter().map(|p| (p.width, p.height)).collect();
            assert_eq!(dims, [(32, 32), (64, 64), (128, 128)], "{name}");
            for pixmap in &pixmaps {
                assert_eq!(
                    pixmap.data.len(),
                    (pixmap.width * pixmap.height * 4) as usize,
                    "{name}"
                );
                // Top-left corner stays transparent (rounded icon, not a solid box).
                assert_eq!(pixmap.data[0], 0, "{name}");
                // Center pixel is opaque app artwork.
                let mid = ((pixmap.height / 2) * pixmap.width + (pixmap.width / 2)) as usize * 4;
                assert_eq!(pixmap.data[mid], 255, "{name}");
            }
            if want_badge == Badge::None {
                assert_eq!(pixmaps[1].data.as_slice(), APP_ICON_64, "{name}");
            } else {
                assert_ne!(pixmaps[1].data.as_slice(), APP_ICON_64, "{name}");
            }
            if let Some((_, prev)) = seen_by_badge.iter().find(|(b, _)| *b == want_badge) {
                assert_eq!(&pixmaps[1].data, prev, "{name}");
            } else {
                for (other_badge, other_data) in &seen_by_badge {
                    assert_ne!(
                        &pixmaps[1].data, other_data,
                        "{name}: {want_badge:?} matched {other_badge:?}"
                    );
                }
                seen_by_badge.push((want_badge, pixmaps[1].data.clone()));
            }
            assert_eq!(ksni::Tray::tool_tip(&tray).title, want_label, "{name}");
            assert_eq!(ksni::Tray::title(&tray), want_label, "{name}");
        }
    }

    #[test]
    #[ignore = "needs a private session bus"]
    fn dbus_publishes_app_icon_pixmaps_with_empty_icon_name() {
        use std::sync::{Arc, Mutex};
        use std::time::{Duration, Instant};

        use gio::prelude::*;

        const WATCHER_XML: &str = r#"<node>
          <interface name="org.kde.StatusNotifierWatcher">
            <method name="RegisterStatusNotifierItem">
              <arg name="service" type="s" direction="in"/>
            </method>
            <property name="IsStatusNotifierHostRegistered" type="b" access="read"/>
            <property name="ProtocolVersion" type="i" access="read"/>
            <property name="RegisteredStatusNotifierItems" type="as" access="read"/>
          </interface>
        </node>"#;

        let conn = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE)
            .expect("private session bus");
        let node = gio::DBusNodeInfo::for_xml(WATCHER_XML).expect("watcher XML");
        let iface = node.interfaces()[0].clone();
        let registered: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
        let registered_cb = Arc::clone(&registered);
        let reg_id = conn
            .register_object("/StatusNotifierWatcher", &iface)
            .method_call(move |_conn, sender, _path, _iface, method, params, inv| {
                if method == "RegisterStatusNotifierItem" {
                    let arg: String = params.child_value(0).get().unwrap_or_default();
                    let service = if arg.starts_with('/') {
                        sender.map(str::to_owned).unwrap_or(arg)
                    } else {
                        arg
                    };
                    *registered_cb.lock().unwrap() = Some(service);
                }
                inv.return_value(None);
            })
            .property(|_conn, _sender, _path, _iface, prop| match prop {
                "IsStatusNotifierHostRegistered" => true.to_variant(),
                "ProtocolVersion" => 0i32.to_variant(),
                _ => Vec::<String>::new().to_variant(),
            })
            .build()
            .expect("register watcher object");
        let _owner = gio::bus_own_name_on_connection(
            &conn,
            "org.kde.StatusNotifierWatcher",
            gio::BusNameOwnerFlags::NONE,
            |_, _| {},
            |_, _| {},
        );

        let ctx = glib::MainContext::default();
        let (events, _rx) = async_channel::unbounded();
        let handle = start(events).expect("tray thread");

        let deadline = Instant::now() + Duration::from_secs(5);
        let service = loop {
            while ctx.iteration(false) {}
            if let Some(svc) = registered.lock().unwrap().clone() {
                break svc;
            }
            assert!(
                Instant::now() < deadline,
                "tray did not register with StatusNotifierWatcher"
            );
            std::thread::sleep(Duration::from_millis(20));
        };

        let fetch_icon = || -> (String, Vec<(i32, i32, Vec<u8>)>) {
            let reply = conn
                .call_sync(
                    Some(&service),
                    "/StatusNotifierItem",
                    "org.freedesktop.DBus.Properties",
                    "GetAll",
                    Some(&("org.kde.StatusNotifierItem",).to_variant()),
                    Some(glib::VariantTy::new("(a{sv})").unwrap()),
                    gio::DBusCallFlags::NONE,
                    5000,
                    gio::Cancellable::NONE,
                )
                .expect("GetAll StatusNotifierItem");
            let dict = reply.child_value(0);
            let mut icon_name = String::new();
            let mut pixmaps = Vec::new();
            for i in 0..dict.n_children() {
                let entry = dict.child_value(i);
                let key: String = entry.child_value(0).get().unwrap();
                let val = entry.child_value(1).child_value(0);
                if key == "IconName" {
                    icon_name = val.get().unwrap();
                } else if key == "IconPixmap" {
                    for j in 0..val.n_children() {
                        let item = val.child_value(j);
                        let w: i32 = item.child_value(0).get().unwrap();
                        let h: i32 = item.child_value(1).get().unwrap();
                        let data: Vec<u8> = item.child_value(2).get().unwrap();
                        pixmaps.push((w, h, data));
                    }
                }
            }
            (icon_name, pixmaps)
        };

        handle.set_view(tray_view(
            AppStatus::Ready,
            None,
            false,
            PrivacyNaming::Accessibility,
        ));
        let ready_pixmaps = loop {
            let (name, pixmaps) = fetch_icon();
            assert_eq!(name, "");
            if pixmaps.len() == 3 && pixmaps[1].2 == APP_ICON_64 {
                break pixmaps;
            }
            assert!(
                Instant::now() < deadline,
                "tray did not publish Ready app icon pixmap"
            );
            std::thread::sleep(Duration::from_millis(20));
        };
        let dims: Vec<(i32, i32)> = ready_pixmaps.iter().map(|(w, h, _)| (*w, *h)).collect();
        assert_eq!(dims, [(32, 32), (64, 64), (128, 128)]);

        handle.set_view(tray_view(
            AppStatus::Recording,
            None,
            false,
            PrivacyNaming::Accessibility,
        ));
        let recording_deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let (name, pixmaps) = fetch_icon();
            assert_eq!(name, "");
            if pixmaps.len() == 3 && pixmaps[1].2 != ready_pixmaps[1].2 {
                break;
            }
            assert!(
                Instant::now() < recording_deadline,
                "tray did not update IconPixmap on Recording"
            );
            std::thread::sleep(Duration::from_millis(20));
        }

        drop(handle);
        let _ = conn.unregister_object(reg_id);
    }
}
