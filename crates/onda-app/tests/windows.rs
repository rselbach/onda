//! Window flows: onboarding, the update notice, the main window pages, and
//! the status menu items that open them (M7, M8). Paused clock, fake ports.

mod common;

use std::sync::Arc;
use std::sync::atomic::Ordering;

use common::{EngineCall, Harness, download, eventually, lock, sleep};
use jiff::{Timestamp, ToSpan};
use onda_app::seams::DownloadUpdateKind;
use onda_app::views::{
    DayHeading, GeneralPage, HistoryContent, HistoryPage, ModelRowControl, ModelsNotice,
    OnboardingContent, OnboardingView, PostProcessingPage, ReplacementsPage, SpeechPage,
};
use onda_app::{Event, MainWindowSection};
use onda_domain::history::{HistoryEntry, NewEntry};
use onda_domain::hotkey::HotkeyPreset;
use onda_domain::languages::{Language, LanguageSetting};
use onda_domain::messages::LoginItemRegistryStatus;
use onda_domain::migration::NoticeChoice;
use onda_domain::models::ModelId;
use onda_domain::onboarding::{OnboardingFlags, OnboardingStep};
use onda_domain::platform::Platform;
use onda_domain::privacy_naming::PrivacyNaming;
use onda_domain::setup::{PermissionFix, SetupStepId};
use onda_domain::tray::TrayIcon;
use onda_domain::types::{HistoryRetention, MicrophonePermission};
use onda_domain::updates::{UpdateAction, UpdateStatus};
use uuid::Uuid;

const V2: ModelId = ModelId::ParakeetTdtV2;
const ULTRA: ModelId = ModelId::ParakeetUltra;
const UNIFIED: ModelId = ModelId::ParakeetUnified;

fn en() -> LanguageSetting {
    LanguageSetting::parse("en").expect("en is offered")
}

fn language(code: &str) -> LanguageSetting {
    LanguageSetting::parse(code).expect("offered language")
}

fn onboarding(h: &Harness) -> OnboardingView {
    h.last(|e| match e {
        Event::OnboardingChanged(view) => Some(*view),
        _ => None,
    })
    .expect("an onboarding view")
}

fn speech(h: &Harness) -> SpeechPage {
    h.last(|e| match e {
        Event::SpeechChanged(page) => Some(*page),
        _ => None,
    })
    .expect("a Speech page")
}

fn general(h: &Harness) -> GeneralPage {
    h.last(|e| match e {
        Event::GeneralChanged(page) => Some(*page),
        _ => None,
    })
    .expect("a General page")
}

fn history(h: &Harness) -> HistoryPage {
    h.last(|e| match e {
        Event::HistoryPageChanged(page) => Some(*page),
        _ => None,
    })
    .expect("a History page")
}

fn post_processing(h: &Harness) -> PostProcessingPage {
    h.last(|e| match e {
        Event::PostProcessingChanged(page) => Some(*page),
        _ => None,
    })
    .expect("a Post-Processing page")
}

fn replacements(h: &Harness) -> ReplacementsPage {
    h.last(|e| match e {
        Event::ReplacementsChanged(page) => Some(*page),
        _ => None,
    })
    .expect("a Replacements page")
}

fn opened_sections(h: &Harness) -> Vec<MainWindowSection> {
    h.events()
        .into_iter()
        .filter_map(|e| match e {
            Event::OpenMainWindow(section) => Some(section),
            _ => None,
        })
        .collect()
}

fn first_run(s: &mut onda_app::seams::Settings) {
    s.onboarding = OnboardingFlags::default();
    s.language = en();
}

fn settings_log(h: &Harness, prefix: &str) -> Vec<String> {
    h.log.with(&format!("settings:{prefix}"))
}

fn entry(text: &str, raw: Option<&str>, app: Option<&str>, age: jiff::Span) -> HistoryEntry {
    NewEntry {
        id: Uuid::new_v4(),
        timestamp: Timestamp::now()
            .checked_sub(age)
            .expect("a representable time"),
        sample_count: 112_000,
        model_id: V2.as_str().to_owned(),
        model_name: Some("Parakeet TDT v2".to_owned()),
        language: "en".to_owned(),
        transcript: text.to_owned(),
        raw_transcript: raw.map(str::to_owned),
        was_post_processed: raw.is_some(),
        post_processing_error_description: None,
        app_name: app.map(str::to_owned),
        app_bundle_id: app.map(|a| format!("edu.greendale.{}", a.to_lowercase())),
        audio_byte_count: None,
    }
    .into_entry()
}

// ---------------------------------------------------------------------------
// onboarding (ONB-1..ONB-13)

#[tokio::test(start_paused = true)]
async fn onb_13_first_run_onboarding_appears_750_ms_after_launch() {
    let h = Harness::unstarted(first_run);
    h.app.ui_ready();
    sleep(700).await;
    assert_eq!(h.count(|e| matches!(e, Event::OpenOnboarding)), 0);
    sleep(100).await;
    assert_eq!(h.count(|e| matches!(e, Event::OpenOnboarding)), 1);
    let view = onboarding(&h);
    assert_eq!(view.step, OnboardingStep::Welcome);
    assert_eq!(view.primary_title, "Get Started");
    assert!(!view.back_visible);
    assert!(
        h.script.calls().is_empty(),
        "ASR-1: onboarding owns the load"
    );
    assert!(
        h.log.with("notifications:").is_empty(),
        "ONB-12: never on top of the welcome screen"
    );
    assert_eq!(
        h.last(|e| match e {
            Event::AppPresenceChanged { regular } => Some(regular),
            _ => None,
        }),
        Some(true),
        "UI-2: the onboarding window makes Onda a regular app"
    );
}

#[tokio::test(start_paused = true)]
async fn onb_12_completed_users_get_the_notification_request_at_launch() {
    let h = Harness::new().await;
    assert_eq!(h.log.with("notifications:"), vec!["notifications:request"]);
    sleep(1_000).await;
    assert_eq!(h.count(|e| matches!(e, Event::OpenOnboarding)), 0);
}

#[tokio::test(start_paused = true)]
async fn onb_1_to_10_first_run_from_welcome_to_finish_setup() {
    let h = Harness::unstarted(|s| {
        first_run(s);
        s.language = LanguageSetting::Auto;
        s.selected_model = ULTRA;
        s.stored_model = ULTRA.as_str().to_owned();
    });
    lock(&h.models.downloaded).clear();
    *lock(&h.permissions.microphone) = MicrophonePermission::NotDetermined;
    h.permissions.accessibility.store(false, Ordering::SeqCst);
    h.app.ui_ready();
    sleep(800).await;

    h.app.onboarding_continue();
    sleep(1).await;
    let view = onboarding(&h);
    assert_eq!(view.step, OnboardingStep::Language);
    let OnboardingContent::Language {
        cards,
        toggle_title,
        ..
    } = view.content
    else {
        panic!("the language step");
    };
    let supported_popular = Language::popular()
        .filter(|language| {
            !onda_domain::routing::routes(
                &onda_domain::models::Catalog::new(None),
                LanguageSetting::Specific(*language),
            )
            .is_empty()
        })
        .count();
    assert_eq!(cards.len(), supported_popular);
    assert_eq!(toggle_title.as_deref(), Some("Show All"));

    h.app.onboarding_search_languages("ger");
    sleep(1).await;
    let OnboardingContent::Language {
        cards,
        toggle_title,
        ..
    } = onboarding(&h).content
    else {
        panic!("the language step");
    };
    let names: Vec<&str> = cards.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names, vec!["German"]);
    assert_eq!(toggle_title, None, "hidden while searching");

    h.app.onboarding_select_language(en());
    sleep(1).await;
    assert_eq!(
        settings_log(&h, ""),
        vec![
            "settings:Language(Specific(Language(10)))".to_owned(),
            "settings:SelectedModel(ParakeetUnified)".to_owned(),
        ]
    );
    h.app.onboarding_select_language(en());
    sleep(1).await;
    assert_eq!(settings_log(&h, "").len(), 2, "re-picking changes nothing");

    // ONB-5: leaving Language starts the recommended download
    h.app.onboarding_continue();
    sleep(1).await;
    assert_eq!(h.log.with("download:"), vec!["download:parakeet-unified"]);
    h.app
        .download_event(download(UNIFIED, DownloadUpdateKind::Progress(0.42)));
    sleep(1).await;
    let view = onboarding(&h);
    assert_eq!(view.step, OnboardingStep::Permissions);
    assert_eq!(
        view.download.map(|d| (d.progress, d.label)),
        Some((0.42, "Downloading Parakeet Unified... 42%".to_owned()))
    );
    assert_eq!(
        view.hint.as_deref(),
        Some("Microphone access is required for dictation")
    );
    h.app.onboarding_continue();
    sleep(1).await;
    assert_eq!(onboarding(&h).step, OnboardingStep::Permissions, "blocked");

    h.app.fix_permission(PermissionFix::RequestMicrophone);
    sleep(10).await;
    let view = onboarding(&h);
    assert_eq!(
        view.hint.as_deref(),
        Some("Enable Accessibility or choose clipboard output")
    );
    let OnboardingContent::Permissions { clipboard_link, .. } = view.content else {
        panic!("the permissions step");
    };
    assert_eq!(clipboard_link.as_deref(), Some("Use the clipboard instead"));
    h.app.onboarding_use_clipboard();
    sleep(1).await;
    assert_eq!(onboarding(&h).hint, None);

    h.app.onboarding_continue();
    sleep(1).await;
    let view = onboarding(&h);
    assert_eq!(view.step, OnboardingStep::Hotkey);
    let OnboardingContent::Hotkey { presets, .. } = view.content else {
        panic!("the hotkey step");
    };
    let enabled: Vec<bool> = presets.iter().map(|p| p.enabled).collect();
    assert_eq!(
        enabled,
        vec![true, false, false],
        "lone modifiers need Typing Access"
    );
    h.app.onboarding_select_hotkey(HotkeyPreset::RightOption);
    sleep(1).await;
    assert!(
        h.log.with("settings:hotkey").is_empty(),
        "a disabled preset"
    );
    assert!(onboarding(&h).download.is_some());

    lock(&h.models.downloaded).push(UNIFIED);
    h.app
        .download_event(download(UNIFIED, DownloadUpdateKind::Finished));
    sleep(10).await;
    assert_eq!(onboarding(&h).download, None);
    assert!(
        h.script.calls().contains(&EngineCall::Load(UNIFIED)),
        "ASR-9"
    );

    h.app.onboarding_continue();
    sleep(1).await;
    let view = onboarding(&h);
    assert_eq!(view.step, OnboardingStep::Ready);
    assert_eq!(view.primary_title, "Finish Setup");
    let OnboardingContent::Ready {
        retention_note,
        try_it_placeholder,
        ..
    } = view.content
    else {
        panic!("the ready step");
    };
    assert_eq!(
        retention_note.as_deref(),
        Some("Transcripts are saved on this Mac for 1 month.")
    );
    assert_eq!(
        try_it_placeholder,
        "Click here, dictate, then paste with ⌘V."
    );

    assert!(
        opened_sections(&h).is_empty(),
        "main window stays closed while onboarding runs"
    );
    h.app.onboarding_continue();
    sleep(10).await;
    assert_eq!(h.count(|e| matches!(e, Event::CloseOnboarding)), 1);
    assert_eq!(
        opened_sections(&h),
        vec![MainWindowSection::GettingStarted],
        "ONB-10: finishing onboarding opens the main window"
    );
    assert!(settings_log(&h, "Onboarding").contains(
        &"settings:Onboarding(OnboardingFlags { onboarding_completed: true, did_show_first_run_setup: true })"
            .to_owned()
    ));
    assert_eq!(h.log.with("notifications:"), vec!["notifications:request"]);
    assert_eq!(h.tray().icon, TrayIcon::Ready);
}

#[tokio::test(start_paused = true)]
async fn onb_9_ready_reached_mid_download_loads_once_the_download_finishes() {
    let h = Harness::unstarted(first_run);
    lock(&h.models.downloaded).clear();
    h.app.ui_ready();
    sleep(800).await;
    for _ in 1..OnboardingStep::ALL.len() {
        h.app.onboarding_continue();
        sleep(1).await;
        h.app
            .download_event(download(V2, DownloadUpdateKind::Progress(0.6)));
        sleep(1).await;
    }
    let view = onboarding(&h);
    assert_eq!(view.step, OnboardingStep::Ready, "no step waited for it");
    assert_eq!(
        view.download.map(|d| d.label).as_deref(),
        Some("Downloading Parakeet TDT v2... 60%")
    );
    assert!(view.primary_enabled);
    assert_eq!(view.primary_title, "Finish Setup");
    assert!(
        matches!(view.content, OnboardingContent::ModelUnavailable { title } if title == "Preparing your speech model…")
    );
    assert!(h.script.calls().is_empty(), "nothing to load yet");

    lock(&h.models.downloaded).push(V2);
    h.app
        .download_event(download(V2, DownloadUpdateKind::Finished));
    sleep(10).await;
    let view = onboarding(&h);
    assert_eq!(view.download, None);
    assert_eq!(view.primary_title, "Finish Setup");
    assert!(matches!(view.content, OnboardingContent::Ready { .. }));
    assert_eq!(h.script.calls(), vec![EngineCall::Load(V2)]);
}

#[tokio::test(start_paused = true)]
async fn rerunning_setup_keeps_a_compatible_model_without_downloading_the_default() {
    let h = Harness::unstarted(|s| {
        s.language = en();
        s.selected_model = UNIFIED;
        s.stored_model = UNIFIED.as_str().to_owned();
    });
    *lock(&h.models.downloaded) = vec![UNIFIED];
    h.app.ui_ready();
    sleep(800).await;
    h.app.run_setup_again();
    sleep(1).await;
    h.app.onboarding_continue();
    sleep(1).await;
    h.app.onboarding_continue();
    sleep(10).await;
    assert_eq!(onboarding(&h).step, OnboardingStep::Permissions);
    assert_eq!(lock(&h.settings.settings).selected_model, UNIFIED);
    assert!(h.log.with("download:").is_empty());
}

#[tokio::test(start_paused = true)]
async fn onboarding_select_language_clears_pending_download_selection() {
    let h = Harness::unstarted(first_run);
    *lock(&h.models.downloaded) = vec![V2, ULTRA];
    h.app.ui_ready();
    sleep(800).await;
    h.app.onboarding_continue();
    sleep(1).await;
    h.app.download_and_use(UNIFIED);
    h.app
        .download_event(download(UNIFIED, DownloadUpdateKind::Started));
    sleep(1).await;
    h.app.onboarding_select_language(language("es"));
    sleep(1).await;
    lock(&h.models.downloaded).push(UNIFIED);
    h.app
        .download_event(download(UNIFIED, DownloadUpdateKind::Finished));
    sleep(1).await;
    assert_eq!(
        lock(&h.settings.settings).selected_model,
        ULTRA,
        "finished pending download does not overwrite the language recommendation"
    );
}

#[tokio::test(start_paused = true)]
async fn onb_1_the_wizard_has_a_permissions_step_only_where_permissions_exist() {
    use OnboardingStep::{Hotkey, Language, Permissions, Ready, Welcome};
    struct Case {
        name: &'static str,
        platform: Platform,
        want: Vec<(OnboardingStep, Option<(u32, u32)>)>,
    }
    let cases = [
        Case {
            name: "macOS",
            platform: Platform::macos(PrivacyNaming::Accessibility),
            want: vec![
                (Welcome, None),
                (Language, Some((4, 1))),
                (Permissions, Some((4, 2))),
                (Hotkey, Some((4, 3))),
                (Ready, Some((4, 4))),
            ],
        },
        Case {
            name: "Linux",
            platform: Platform::linux(),
            want: vec![
                (Welcome, None),
                (Language, Some((3, 1))),
                (Hotkey, Some((3, 2))),
                (Ready, Some((3, 3))),
            ],
        },
    ];
    for tc in cases {
        let h = Harness::on_platform(tc.platform, first_run).await;
        sleep(800).await;
        let mut got = Vec::new();
        for _ in 0..tc.want.len() {
            let view = onboarding(&h);
            got.push((view.step, view.progress.map(|p| (p.total, p.filled))));
            h.app.onboarding_continue();
            sleep(1).await;
        }
        assert_eq!(got, tc.want, "{}", tc.name);
        assert_eq!(
            h.count(|e| matches!(e, Event::CloseOnboarding)),
            1,
            "{}: the last step finishes",
            tc.name
        );
    }
}

#[tokio::test(start_paused = true)]
async fn onb_7_linux_offers_presets_it_can_register() {
    let linux = Platform::linux();
    let h = Harness::on_platform(linux, |s| {
        first_run(s);
        s.hotkey = linux.default_shortcut.clone();
    })
    .await;
    // the presets must not depend on what the port answers for a
    // permission the system does not have
    h.permissions.accessibility.store(false, Ordering::SeqCst);
    sleep(800).await;
    for _ in 0..2 {
        h.app.onboarding_continue();
        sleep(1).await;
    }
    let view = onboarding(&h);
    assert_eq!(view.step, OnboardingStep::Hotkey);
    let OnboardingContent::Hotkey { presets, .. } = view.content else {
        panic!("the hotkey step");
    };
    let shown: Vec<(HotkeyPreset, Vec<&str>, bool, bool)> = presets
        .iter()
        .map(|p| {
            let keycaps = p.keycaps.iter().map(String::as_str).collect();
            (p.preset, keycaps, p.enabled, p.selected)
        })
        .collect();
    assert_eq!(
        shown,
        vec![
            (
                HotkeyPreset::ControlAltSpace,
                vec!["Ctrl", "Alt", "Space"],
                true,
                true
            ),
            (HotkeyPreset::RightOption, vec!["Right Alt"], true, false),
            (
                HotkeyPreset::AltSuperSpace,
                vec!["Alt", "Super", "Space"],
                true,
                false
            ),
            (
                HotkeyPreset::ControlSuperSpace,
                vec!["Ctrl", "Super", "Space"],
                true,
                false
            ),
        ]
    );
    for card in &presets {
        assert!(
            !card.preset.shortcut().needs_accessibility(linux),
            "{card:?}"
        );
        assert!(!card.detail.contains("Typing Access"), "{card:?}");
        assert_eq!(card.warning, None, "{card:?}");
    }

    h.app.onboarding_select_hotkey(HotkeyPreset::AltSuperSpace);
    sleep(1).await;
    let view = h.hotkey_view();
    assert_eq!(view.display, "Alt+Super+Space");
    assert!(!view.needs_accessibility);
    assert_eq!(onboarding(&h).hint, None);
    let OnboardingContent::Hotkey { presets, .. } = onboarding(&h).content else {
        panic!("the hotkey step");
    };
    let selected: Vec<bool> = presets.iter().map(|p| p.selected).collect();
    assert_eq!(selected, vec![false, false, true, false]);
}

#[tokio::test(start_paused = true)]
async fn onb_7_a_preset_the_platform_does_not_offer_selects_nothing() {
    let cases = [
        (
            Platform::linux(),
            [HotkeyPreset::OptionSpace, HotkeyPreset::Fn],
        ),
        (
            Platform::macos(PrivacyNaming::Accessibility),
            [HotkeyPreset::AltSuperSpace, HotkeyPreset::ControlSuperSpace],
        ),
    ];
    for (platform, not_offered) in cases {
        let h = Harness::on_platform(platform, first_run).await;
        sleep(800).await;
        for preset in not_offered {
            h.app.onboarding_select_hotkey(preset);
            sleep(1).await;
        }
        assert!(
            h.log.with("settings:hotkey").is_empty(),
            "{}",
            platform.os_name
        );
    }
}

#[tokio::test(start_paused = true)]
async fn onb_11_an_abandoned_first_run_stays_pending_and_downloads_nothing() {
    let h = Harness::unstarted(first_run);
    lock(&h.models.downloaded).clear();
    h.app.ui_ready();
    sleep(800).await;
    h.app.onboarding_closed();
    sleep(10).await;
    assert!(
        opened_sections(&h).is_empty(),
        "closing onboarding early does not open the main window"
    );
    assert!(settings_log(&h, "Onboarding").is_empty(), "still pending");
    assert!(h.log.with("download:").is_empty());
    assert!(h.script.calls().is_empty());
    assert_eq!(h.log.with("notifications:"), vec!["notifications:request"]);
    assert_eq!(
        h.tray().accessibility_label,
        "Onda, finish setup to dictate"
    );
}

#[tokio::test(start_paused = true)]
async fn present_and_toggle_prefer_onboarding_until_setup_completes() {
    let h = Harness::on_platform(Platform::linux(), first_run).await;

    // Activating before the 750 ms timer opens onboarding instead of the main window.
    h.app.present();
    sleep(10).await;
    assert_eq!(h.count(|e| matches!(e, Event::OpenOnboarding)), 1);
    assert!(opened_sections(&h).is_empty());

    // Activating or toggling while onboarding is open raises onboarding without opening main.
    h.app.present();
    h.app.toggle_main_window();
    sleep(10).await;
    assert_eq!(h.count(|e| matches!(e, Event::OpenOnboarding)), 3);
    assert!(opened_sections(&h).is_empty());

    // Abandoning keeps first-run pending: toggling reopens onboarding rather than main.
    h.app.onboarding_closed();
    sleep(10).await;
    assert!(opened_sections(&h).is_empty());
    h.app.toggle_main_window();
    sleep(10).await;
    assert_eq!(h.count(|e| matches!(e, Event::OpenOnboarding)), 4);
    assert!(opened_sections(&h).is_empty());

    // Completing setup closes onboarding and opens Getting Started.
    for _ in 0..4 {
        h.app.onboarding_continue();
        sleep(1).await;
    }
    sleep(10).await;
    assert_eq!(h.count(|e| matches!(e, Event::CloseOnboarding)), 1);
    assert_eq!(opened_sections(&h), vec![MainWindowSection::GettingStarted]);

    // After onboarding completes, present() and toggle_main_window() target the main window.
    h.app.main_window_appeared();
    sleep(1).await;
    h.app.toggle_main_window();
    sleep(1).await;
    assert_eq!(h.count(|e| matches!(e, Event::CloseMainWindow)), 1);
    h.app.main_window_closed();
    sleep(1).await;
    h.app.present();
    sleep(1).await;
    assert_eq!(
        opened_sections(&h),
        vec![
            MainWindowSection::GettingStarted,
            MainWindowSection::GettingStarted,
        ]
    );
    assert_eq!(h.count(|e| matches!(e, Event::OpenOnboarding)), 4);
}

#[tokio::test(start_paused = true)]
async fn onb_11_an_abandoned_first_run_loads_an_installed_model() {
    let h = Harness::unstarted(first_run);
    h.app.ui_ready();
    sleep(800).await;
    assert!(h.script.calls().is_empty());
    h.app.onboarding_closed();
    sleep(10).await;
    assert_eq!(h.script.calls(), vec![EngineCall::Load(V2)]);
}

#[tokio::test(start_paused = true)]
async fn win_4_run_setup_again_closed_early_stays_complete() {
    let h = Harness::new().await;
    h.app.run_setup_again();
    sleep(10).await;
    assert_eq!(h.count(|e| matches!(e, Event::OpenOnboarding)), 1);
    assert_eq!(
        settings_log(&h, "Onboarding"),
        vec![
            "settings:Onboarding(OnboardingFlags { onboarding_completed: false, did_show_first_run_setup: true })"
        ]
    );
    assert_eq!(
        h.tray().icon,
        TrayIcon::Ready,
        "rerunning setup is not first run"
    );
    h.app.onboarding_closed();
    sleep(10).await;
    assert_eq!(
        settings_log(&h, "Onboarding").last().map(String::as_str),
        Some(
            "settings:Onboarding(OnboardingFlags { onboarding_completed: true, did_show_first_run_setup: true })"
        )
    );
    assert_eq!(
        h.script.calls(),
        vec![EngineCall::Load(V2)],
        "the loaded model is not loaded again"
    );
}

#[tokio::test(start_paused = true)]
async fn onb_2_onboarding_rereads_permissions_every_second() {
    let h = Harness::unstarted(first_run);
    *lock(&h.permissions.microphone) = MicrophonePermission::NotDetermined;
    h.app.ui_ready();
    sleep(800).await;
    for _ in 0..2 {
        h.app.onboarding_continue();
    }
    sleep(1).await;
    assert_eq!(onboarding(&h).step, OnboardingStep::Permissions);
    assert_eq!(
        onboarding(&h).hint.as_deref(),
        Some("Microphone access is required for dictation")
    );
    // granted in System Settings, outside Onda
    *lock(&h.permissions.microphone) = MicrophonePermission::Granted;
    sleep(1_100).await;
    assert_eq!(onboarding(&h).hint, None);
}

// ---------------------------------------------------------------------------
// the update notice (DL-14)

fn migrated(s: &mut onda_app::seams::Settings) {
    s.stored_model = "whisper-greendale".to_owned();
    s.selected_model = UNIFIED;
    s.language = LanguageSetting::Auto;
}

#[tokio::test(start_paused = true)]
async fn dl_14_not_now_declines_and_loads_the_fallback() {
    let h = Harness::unstarted(migrated);
    *lock(&h.models.downloaded) = vec![ULTRA];
    h.app.ui_ready();
    sleep(700).await;
    assert!(h.script.calls().is_empty(), "no load until answered");
    assert_eq!(h.count(|e| matches!(e, Event::ShowUpdateNotice(_))), 0);
    sleep(100).await;
    let notice = h
        .last(|e| match e {
            Event::ShowUpdateNotice(notice) => Some(*notice),
            _ => None,
        })
        .expect("the notice");
    assert_eq!(notice.title, "Onda was updated");
    assert!(
        notice.body.contains("**Parakeet Unified**"),
        "{}",
        notice.body
    );
    let titles: Vec<&str> = notice.buttons.iter().map(|b| b.title.as_str()).collect();
    assert_eq!(titles, vec!["Not Now", "Choose Another", "Download"]);

    h.app.update_notice_choice(NoticeChoice::NotNow);
    sleep(10).await;
    assert_eq!(
        settings_log(&h, ""),
        vec![
            "settings:LastNoticeKey(\"whisper-greendale->parakeet-unified\")",
            "settings:DeclinedNoticeKey(\"whisper-greendale->parakeet-unified\")",
        ]
    );
    assert_eq!(h.count(|e| matches!(e, Event::CloseUpdateNotice)), 1);
    assert_eq!(h.script.calls(), vec![EngineCall::Load(ULTRA)]);
    assert_eq!(h.tray().icon, TrayIcon::Ready);
}

#[tokio::test(start_paused = true)]
async fn dl_14_the_declined_state_persists_across_launches() {
    let h = Harness::unstarted(|s| {
        migrated(s);
        s.last_notice_key = "whisper-greendale->parakeet-unified".to_owned();
        s.declined_notice_key = "whisper-greendale->parakeet-unified".to_owned();
    });
    *lock(&h.models.downloaded) = vec![ULTRA];
    h.app.ui_ready();
    sleep(1_000).await;
    assert_eq!(h.count(|e| matches!(e, Event::ShowUpdateNotice(_))), 0);
    assert_eq!(h.script.calls(), vec![EngineCall::Load(ULTRA)]);

    // any download start ends the declined state
    h.app.download_and_use(V2);
    sleep(10).await;
    assert_eq!(
        settings_log(&h, "DeclinedNoticeKey"),
        vec!["settings:DeclinedNoticeKey(\"\")"]
    );
}

#[tokio::test(start_paused = true)]
async fn dl_14_declined_without_a_fallback_opens_speech_and_says_not_downloaded() {
    let h = Harness::unstarted(|s| {
        migrated(s);
        s.declined_notice_key = "whisper-greendale->parakeet-unified".to_owned();
        s.last_notice_key = "whisper-greendale->parakeet-unified".to_owned();
    });
    lock(&h.models.downloaded).clear();
    h.app.ui_ready();
    sleep(100).await;
    assert_eq!(opened_sections(&h), vec![MainWindowSection::Speech]);
    h.press();
    sleep(10).await;
    assert_eq!(h.notices(), vec!["Model Not Downloaded"]);
    assert_eq!(
        opened_sections(&h),
        vec![MainWindowSection::Speech, MainWindowSection::Speech],
        "DICT-5: a declined download sends setup guidance to Speech"
    );
}

#[tokio::test(start_paused = true)]
async fn dl_14_download_and_choose_another() {
    struct Case {
        name: &'static str,
        choice: NoticeChoice,
        want_downloads: Vec<&'static str>,
        want_sections: Vec<MainWindowSection>,
        want_selected: bool,
    }
    let cases = [
        Case {
            name: "download selects the replacement and downloads it",
            choice: NoticeChoice::Download,
            want_downloads: vec!["download:parakeet-unified"],
            want_sections: Vec::new(),
            want_selected: true,
        },
        Case {
            name: "choose another opens Speech",
            choice: NoticeChoice::ChooseAnother,
            want_downloads: Vec::new(),
            want_sections: vec![MainWindowSection::Speech],
            want_selected: false,
        },
    ];
    for tc in cases {
        let h = Harness::unstarted(migrated);
        *lock(&h.models.downloaded) = vec![ULTRA];
        h.app.ui_ready();
        sleep(800).await;
        h.app.update_notice_choice(tc.choice);
        sleep(10).await;
        assert_eq!(h.log.with("download:"), tc.want_downloads, "{}", tc.name);
        assert_eq!(opened_sections(&h), tc.want_sections, "{}", tc.name);
        assert_eq!(
            settings_log(&h, "SelectedModel") == vec!["settings:SelectedModel(ParakeetUnified)"],
            tc.want_selected,
            "{}",
            tc.name
        );
        assert_eq!(
            settings_log(&h, "DeclinedNoticeKey"),
            vec!["settings:DeclinedNoticeKey(\"\")"],
            "{}",
            tc.name
        );
        assert!(h.script.calls().is_empty(), "{}", tc.name);
    }
}

// ---------------------------------------------------------------------------
// downloads end to end (DL-1..DL-4, DL-8, ASR-2, ASR-9)

#[tokio::test(start_paused = true)]
async fn asr_2_a_missing_model_downloads_before_it_loads() {
    let h = Harness::unstarted(|_| {});
    lock(&h.models.downloaded).clear();
    h.app.ui_ready();
    sleep(10).await;
    assert_eq!(h.log.with("download:"), vec!["download:parakeet-tdt-v2"]);
    assert!(h.script.calls().is_empty());
    h.app
        .download_event(download(V2, DownloadUpdateKind::Progress(0.25)));
    sleep(10).await;
    assert_eq!(h.tray().icon, TrayIcon::ProgressRing { progress: 0.25 });
    assert_eq!(h.menu().header, "Preparing Speech Model… 25%");
    assert_eq!(
        h.download_overlay(),
        onda_domain::non_dictation_ui::DownloadOverlayView::Shown {
            status: "Downloading Parakeet TDT v2... 25%".to_owned(),
            progress: onda_domain::non_dictation_ui::OverlayProgress::Determinate(0.25),
        }
    );
    h.app.retry_model_load();
    sleep(10).await;
    assert_eq!(
        h.log.with("download:").len(),
        1,
        "ASR-10: ignored while loading"
    );
    lock(&h.models.downloaded).push(V2);
    h.app
        .download_event(download(V2, DownloadUpdateKind::Finished));
    sleep(10).await;
    assert_eq!(h.script.calls(), vec![EngineCall::Load(V2)]);
    assert_eq!(h.tray().icon, TrayIcon::Ready);
}

#[tokio::test(start_paused = true)]
async fn asr_2_a_failed_load_download_is_a_load_failure() {
    let h = Harness::unstarted(|_| {});
    lock(&h.models.downloaded).clear();
    h.app.ui_ready();
    sleep(10).await;
    h.app.download_event(download(
        V2,
        DownloadUpdateKind::Failed {
            error: "The Internet is closed for the summer.".to_owned(),
        },
    ));
    sleep(10).await;
    assert_eq!(h.notifications(), vec!["Couldn't Load Speech Model"]);
    assert_eq!(h.tray().icon, TrayIcon::Warning);
    assert!(h.menu().retry_model_load.is_some());
}

#[tokio::test(start_paused = true)]
async fn dl_8_download_and_use_shows_progress_on_the_speech_page() {
    let h = Harness::new().await;
    h.app.page_appeared(MainWindowSection::Speech);
    h.app.download_and_use(UNIFIED);
    sleep(10).await;
    h.app
        .download_event(download(UNIFIED, DownloadUpdateKind::Started));
    h.app
        .download_event(download(UNIFIED, DownloadUpdateKind::Progress(0.5)));
    sleep(10).await;
    let row = |page: &SpeechPage| {
        page.models
            .iter()
            .find(|row| row.id == UNIFIED.as_str())
            .map(|row| row.control.clone())
    };
    assert_eq!(
        row(&speech(&h)),
        Some(ModelRowControl::Downloading {
            progress: 0.5,
            percent: "50%".to_owned(),
            cancel_title: "Cancel".to_owned(),
        })
    );
    lock(&h.models.downloaded).push(UNIFIED);
    h.app
        .download_event(download(UNIFIED, DownloadUpdateKind::Finished));
    sleep(10).await;
    assert_eq!(row(&speech(&h)), Some(ModelRowControl::Selected));
    assert_eq!(
        h.log.with("settings:selected"),
        vec!["settings:selected parakeet-unified"]
    );
}

#[tokio::test(start_paused = true)]
async fn dl_4_failures_alert_on_the_speech_page_else_notify() {
    struct Case {
        name: &'static str,
        speech_visible: bool,
        want_alert: Option<&'static str>,
        want_notifications: Vec<&'static str>,
    }
    let cases = [
        Case {
            name: "speech page visible",
            speech_visible: true,
            want_alert: Some("Failed to download Parakeet Ultra: disk full at Greendale"),
            want_notifications: Vec::new(),
        },
        Case {
            name: "another page visible",
            speech_visible: false,
            want_alert: None,
            want_notifications: vec!["Model Download Failed"],
        },
    ];
    for tc in cases {
        let h = Harness::new().await;
        h.app.page_appeared(match tc.speech_visible {
            true => MainWindowSection::Speech,
            false => MainWindowSection::History,
        });
        h.app.download_and_use(ULTRA);
        h.app.download_event(download(
            ULTRA,
            DownloadUpdateKind::Failed {
                error: "disk full at Greendale".to_owned(),
            },
        ));
        sleep(10).await;
        let alert = h.last(|e| match e {
            Event::SpeechChanged(page) => page.alert.map(|a| a.message),
            _ => None,
        });
        assert_eq!(alert.as_deref(), tc.want_alert, "{}", tc.name);
        assert_eq!(h.notifications(), tc.want_notifications, "{}", tc.name);
        // the pending "Download & Use" is cleared (DL-8)
        lock(&h.models.downloaded).push(ULTRA);
        h.app
            .download_event(download(ULTRA, DownloadUpdateKind::Finished));
        sleep(10).await;
        assert!(h.log.with("settings:selected").is_empty(), "{}", tc.name);
    }
}

#[tokio::test(start_paused = true)]
async fn win_19_cancel_download_and_compatibility_note() {
    let h = Harness::with(|s| s.language = language("de")).await;
    h.app.page_appeared(MainWindowSection::Speech);
    sleep(10).await;
    let page = speech(&h);
    let note = page.compatibility.expect("a note");
    assert!(note.warning);
    assert_eq!(
        note.text,
        "Parakeet TDT v2 can't transcribe German, so dictation will come out garbled."
    );
    let action = note.action.expect("a fix button");
    assert_eq!(action.model_id, ULTRA.as_str());
    assert!(
        action.title.starts_with("Download & Use Parakeet Ultra ("),
        "{}",
        action.title
    );
    let v2 = page
        .models
        .iter()
        .find(|r| r.id == V2.as_str())
        .expect("v2");
    assert_eq!(v2.unsupported.as_deref(), Some("Doesn't support German"));
    let ultra = page
        .models
        .iter()
        .find(|r| r.id == ULTRA.as_str())
        .expect("ultra");
    assert_eq!(ultra.recommended.as_deref(), Some("Recommended"));

    h.app.download_and_use(ULTRA);
    h.app.cancel_download(ULTRA);
    sleep(10).await;
    assert_eq!(
        h.log.with("download-cancel:"),
        vec!["download-cancel:parakeet-ultra"]
    );
}

// ---------------------------------------------------------------------------
// select and delete (DL-7, DL-9, DL-10)

#[tokio::test(start_paused = true)]
async fn dl_9_dl_10_delete_rules() {
    struct Case {
        name: &'static str,
        downloaded: Vec<ModelId>,
        delete: ModelId,
        delete_error: Option<&'static str>,
        want_deleted: bool,
        want_alert: Option<&'static str>,
        want_selected: Option<&'static str>,
    }
    let cases = [
        Case {
            name: "deleting the selected model selects another",
            downloaded: vec![V2, ULTRA],
            delete: V2,
            delete_error: None,
            want_deleted: true,
            want_alert: None,
            want_selected: Some("settings:selected parakeet-ultra"),
        },
        Case {
            name: "the only model while selected cannot be deleted",
            downloaded: vec![V2],
            delete: V2,
            delete_error: None,
            want_deleted: false,
            want_alert: Some(
                "Failed to delete Parakeet TDT v2: Cannot delete the currently active model. Please select a different model first.",
            ),
            want_selected: None,
        },
        Case {
            name: "a failed delete alerts",
            downloaded: vec![V2, ULTRA],
            delete: ULTRA,
            delete_error: Some("permission denied in the study room"),
            want_deleted: true,
            want_alert: Some(
                "Failed to delete Parakeet Ultra: permission denied in the study room",
            ),
            want_selected: None,
        },
    ];
    for tc in cases {
        let h = Harness::new().await;
        *lock(&h.models.downloaded) = tc.downloaded.clone();
        *lock(&h.models.delete_error) = tc.delete_error.map(str::to_owned);
        h.app.page_appeared(MainWindowSection::Speech);
        sleep(10).await;
        h.app.request_delete_model(tc.delete);
        sleep(1).await;
        let alert = speech(&h).alert.expect("the confirmation");
        assert_eq!(alert.title, "Delete model", "{}", tc.name);
        assert_eq!(alert.confirm.as_deref(), Some("Delete"), "{}", tc.name);
        assert_eq!(alert.dismiss, "Cancel", "{}", tc.name);
        h.app.confirm_speech_alert(alert.id);
        sleep(10).await;
        assert_eq!(
            !h.log.with("delete:").is_empty(),
            tc.want_deleted,
            "{}",
            tc.name
        );
        let shown = speech(&h).alert.map(|a| a.message);
        assert_eq!(shown.as_deref(), tc.want_alert, "{}", tc.name);
        assert_eq!(
            h.log.with("settings:selected").first().map(String::as_str),
            tc.want_selected,
            "{}",
            tc.name
        );
    }
}

#[tokio::test(start_paused = true)]
async fn dl_9_cancelling_the_confirmation_deletes_nothing() {
    let h = Harness::new().await;
    *lock(&h.models.downloaded) = vec![V2, ULTRA];
    h.app.page_appeared(MainWindowSection::Speech);
    sleep(10).await;
    h.app.request_delete_model(ULTRA);
    sleep(1).await;
    let alert = speech(&h).alert.expect("the confirmation");
    h.app.dismiss_speech_alert(alert.id);
    sleep(10).await;
    assert!(h.log.with("delete:").is_empty());
    assert_eq!(speech(&h).alert, None);
}

#[tokio::test(start_paused = true)]
async fn dl_10_a_completed_delete_preserves_a_newer_selection() {
    let h = Harness::new().await;
    *lock(&h.models.downloaded) = vec![V2, ULTRA, UNIFIED];
    h.app.page_appeared(MainWindowSection::Speech);
    sleep(10).await;
    h.app.request_delete_model(V2);
    sleep(1).await;
    let alert = speech(&h).alert.expect("the confirmation");
    let hold = common::Hold::new();
    *lock(&h.models.hold_delete) = Some(hold.clone());
    h.app.confirm_speech_alert(alert.id);
    eventually("deletion started", || hold.started()).await;
    h.app.select_model(UNIFIED);
    eventually("the newer selection", || {
        h.log.count("settings:selected parakeet-unified") == 1
    })
    .await;
    hold.release();
    eventually("deletion finished", || {
        !lock(&h.models.downloaded).contains(&V2)
    })
    .await;
    sleep(10).await;
    assert_eq!(
        h.log.with("settings:selected"),
        vec!["settings:selected parakeet-unified"]
    );
    assert!(
        h.log
            .with("delete:")
            .contains(&"delete:parakeet-tdt-v2".to_owned())
    );
}

// ---------------------------------------------------------------------------
// status menu (UI-6..UI-11, LANG-8..LANG-10, DL-11, HIS-28)

#[tokio::test(start_paused = true)]
async fn ui_8_ui_11_menu_items_open_the_right_sections() {
    let h = Harness::new().await;
    h.app.fix_permissions();
    h.app.open_app();
    h.app.open_settings();
    h.app.show_all_history();
    h.app.choose_other_language();
    sleep(1).await;
    assert_eq!(
        opened_sections(&h),
        vec![
            MainWindowSection::General,
            MainWindowSection::GettingStarted,
            MainWindowSection::General,
            MainWindowSection::History,
            MainWindowSection::Speech,
        ]
    );
}

#[tokio::test(start_paused = true)]
async fn status_menu_has_every_item_with_its_rules() {
    let h = Harness::unstarted(|_| {});
    *lock(&h.history.stored) = vec![entry(
        "Troy Barnes studies at Greendale Community College",
        None,
        Some("Slack"),
        1.hours(),
    )];
    *lock(&h.permissions.microphone) = MicrophonePermission::Denied;
    lock(&h.system.updater).status = UpdateStatus::UpToDate;
    h.app.ui_ready();
    sleep(10).await;
    assert!(
        h.menu().update.enabled,
        "read at launch, before the menu opens"
    );
    h.app.menu_will_open();
    sleep(10).await;
    let menu = h.menu();
    assert_eq!(menu.header, "Microphone Access Needed");
    assert_eq!(
        menu.fix_permissions.map(|i| i.title),
        Some("Fix Permissions…")
    );
    assert_eq!(menu.dictation.title, "Start Dictation");
    let recent = menu.recent_transcripts.expect("recent transcripts");
    assert_eq!(recent.items.len(), 1);
    assert_eq!(
        recent.items[0].title,
        "Troy Barnes studies at Greendale Commun…"
    );
    assert_eq!(recent.show_all_title, "Show All History…");
    assert_eq!(menu.language.title, "Language");
    assert_eq!(menu.language.subtitle, "Automatic");
    assert_eq!(menu.language.other_title, "Other Language…");
    assert_eq!(menu.open_app.title, "Open Onda");
    assert_eq!(menu.settings.title, "Settings…");
    assert!(menu.update.enabled, "follows the updater");
    assert_eq!(menu.update.title, "Check for Updates…");
    assert_eq!(menu.quit.title, "Quit Onda");
    assert_eq!(menu.redownload_model, None);

    h.app.update_action(menu.update.action);
    sleep(10).await;
    assert_eq!(h.log.with("updater:"), vec!["updater:check"]);
}

#[tokio::test(start_paused = true)]
async fn upd_8_the_update_restart_waits_for_dictation() {
    let h = Harness::new().await;
    lock(&h.system.updater).status = UpdateStatus::Ready {
        version: "2.0.0".to_owned(),
    };
    h.app.updater_changed();
    sleep(10).await;
    let ready = h.menu().update;
    assert_eq!(ready.title, "Restart to Update");
    assert!(ready.enabled);

    h.app.toggle_dictation_from_menu();
    sleep(100).await;
    assert!(!h.menu().update.enabled, "disabled while recording");
    h.app.update_action(UpdateAction::Restart);
    sleep(10).await;
    assert!(
        h.log.with("updater:").is_empty(),
        "no restart while recording"
    );

    h.app.cancel_dictation();
    sleep(100).await;
    assert!(h.idle());
    assert!(h.menu().update.enabled);
    h.app.update_action(UpdateAction::Restart);
    h.app.update_action(UpdateAction::Download);
    // the restart runs on a blocking thread and the download on the effects
    // queue, so either may log first
    eventually("both updater calls", || h.log.with("updater:").len() >= 2).await;
    let mut calls = h.log.with("updater:");
    calls.sort();
    assert_eq!(calls, vec!["updater:download", "updater:restart"]);
}

#[tokio::test(start_paused = true)]
async fn upd_8_an_accepted_restart_blocks_dictation_until_it_is_declined() {
    let h = Harness::new().await;
    lock(&h.system.updater).status = UpdateStatus::Ready {
        version: "2.0.0".to_owned(),
    };
    h.app.updater_changed();
    sleep(10).await;
    let (answer, answered) = std::sync::mpsc::channel();
    *lock(&h.system.restart_answer) = Some(answered);

    // the paused clock stands still while the fake blocks, so this part
    // polls in real time
    h.app.update_action(UpdateAction::Restart);
    eventually("the restart starts", || {
        h.log.with("updater:") == ["updater:restart"]
    })
    .await;
    eventually("the control disables", || !h.menu().update.enabled).await;

    // the install is still running: neither the menu nor the hotkey starts
    // a capture
    h.app.toggle_dictation_from_menu();
    catch_up(&h, 1).await;
    assert_eq!(h.audio.starts.load(Ordering::SeqCst), 0);
    h.press();
    catch_up(&h, 2).await;
    assert_eq!(h.audio.starts.load(Ordering::SeqCst), 0);
    h.release();
    h.app.update_action(UpdateAction::Restart);
    catch_up(&h, 3).await;
    assert!(h.idle());
    assert_eq!(
        h.log.count("updater:restart"),
        1,
        "a second restart is ignored while one runs"
    );

    // the install failed: dictation works again
    answer.send(false).unwrap();
    eventually("the restart ends", || h.menu().update.enabled).await;
    h.app.toggle_dictation_from_menu();
    sleep(100).await;
    assert_eq!(h.audio.starts.load(Ordering::SeqCst), 1);
    assert!(!h.idle());
    h.app.update_action(UpdateAction::Restart);
    sleep(10).await;
    assert_eq!(h.log.count("updater:restart"), 1, "refused while dictating");
}

#[tokio::test(start_paused = true)]
async fn upd_8_a_restart_that_relaunches_keeps_dictation_blocked() {
    let h = Harness::new().await;
    lock(&h.system.updater).status = UpdateStatus::Ready {
        version: "2.0.0".to_owned(),
    };
    h.app.updater_changed();
    sleep(10).await;
    h.app.update_action(UpdateAction::Restart);
    sleep(10).await;
    h.app.toggle_dictation_from_menu();
    sleep(100).await;
    h.press();
    sleep(1_000).await;
    h.release();
    sleep(100).await;
    assert_eq!(h.log.with("updater:"), vec!["updater:restart"]);
    assert_eq!(h.audio.starts.load(Ordering::SeqCst), 0);
}

/// Waits in real time until the actor has handled everything sent before
/// this call (it handles messages in order, and the `n`th check marks the
/// spot), then gives any start it began time to reach the microphone.
async fn catch_up(h: &Harness, n: usize) {
    h.app.update_action(UpdateAction::Check);
    eventually("the actor catches up", || h.log.count("updater:check") == n).await;
    for _ in 0..200 {
        tokio::task::yield_now().await;
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
}

#[tokio::test(start_paused = true)]
async fn dl_11_redownload_replaces_the_files_then_loads() {
    let h = Harness::unstarted(|_| {});
    h.script.fail_load.store(true, Ordering::SeqCst);
    h.app.ui_ready();
    sleep(10).await;
    assert!(
        h.menu().redownload_model.is_some(),
        "files on disk, load failed"
    );
    h.script.fail_load.store(false, Ordering::SeqCst);
    h.app.redownload_model();
    sleep(10).await;
    assert_eq!(
        h.log.with("redownload:"),
        vec!["redownload:parakeet-tdt-v2"]
    );
    h.app.redownload_model();
    sleep(10).await;
    assert_eq!(h.log.with("redownload:").len(), 1, "ignored while it runs");
    h.app
        .download_event(download(V2, DownloadUpdateKind::Finished));
    sleep(10).await;
    assert_eq!(h.tray().icon, TrayIcon::Ready);
}

#[tokio::test(start_paused = true)]
async fn dl_11_redownloading_and_deleting_a_fallback_override_model() {
    let h = Harness::unstarted(|s| {
        migrated(s);
        s.last_notice_key = "whisper-greendale->parakeet-unified".to_owned();
        s.declined_notice_key = "whisper-greendale->parakeet-unified".to_owned();
    });
    *lock(&h.models.downloaded) = vec![ULTRA];
    h.script.fail_load.store(true, Ordering::SeqCst);
    h.app.ui_ready();
    sleep(10).await;
    assert!(
        h.menu().redownload_model.is_some(),
        "override model files are on disk, so redownload is offered"
    );

    h.script.fail_load.store(false, Ordering::SeqCst);
    h.app.page_appeared(MainWindowSection::Speech);
    h.app.redownload_model();
    h.app
        .download_event(download(ULTRA, DownloadUpdateKind::Progress(0.5)));
    sleep(10).await;
    let ultra_row = speech(&h)
        .models
        .into_iter()
        .find(|row| row.id == ULTRA.as_str())
        .unwrap();
    assert_eq!(ultra_row.delete_tooltip, None);

    h.app
        .download_event(download(ULTRA, DownloadUpdateKind::Finished));
    sleep(10).await;
    assert_eq!(h.tray().icon, TrayIcon::Ready);
    assert_eq!(
        h.script.calls(),
        vec![EngineCall::Load(ULTRA), EngineCall::Load(ULTRA)]
    );

    h.app.request_delete_model(ULTRA);
    sleep(1).await;
    let alert = speech(&h).alert.expect("delete confirmation");
    h.app.confirm_speech_alert(alert.id);
    sleep(10).await;
    assert_eq!(h.tray().icon, TrayIcon::Warning);
    assert!(h.menu().redownload_model.is_none());
}

#[tokio::test(start_paused = true)]
async fn lang_8_to_10_menu_language_switch() {
    let h = Harness::with(|s| s.language = en()).await;
    *lock(&h.models.downloaded) = vec![V2, ULTRA];
    h.app.menu_will_open();
    sleep(10).await;
    assert_eq!(
        settings_log(&h, "RecentLanguages"),
        vec!["settings:RecentLanguages([Specific(Language(10))])"],
        "LANG-8: opening records the current language"
    );

    h.app.select_language_from_menu(language("de"));
    sleep(10).await;
    assert_eq!(
        h.log.with("settings:selected"),
        vec!["settings:selected parakeet-ultra"]
    );
    let menu = h.menu();
    let names: Vec<&str> = menu
        .language
        .items
        .iter()
        .map(|i| i.name.as_str())
        .collect();
    assert_eq!(names, vec!["English", "German"], "sorted by name");
    assert_eq!(menu.language.subtitle, "German");

    // Ultra supports French: kept
    h.app.select_language_from_menu(language("fr"));
    sleep(10).await;
    assert_eq!(h.log.with("settings:selected").len(), 1);

    // nothing installed transcribes Japanese
    h.app.select_language_from_menu(language("ja"));
    sleep(10).await;
    assert_eq!(opened_sections(&h), vec![MainWindowSection::Speech]);

    // disabled while a session runs
    h.press();
    sleep(400).await;
    h.app.select_language_from_menu(en());
    sleep(10).await;
    assert!(!h.menu().language.items_enabled);
    assert_eq!(h.menu().language.subtitle, "Japanese");
}

// ---------------------------------------------------------------------------
// General (WIN-8..WIN-15, LOGIN-1..LOGIN-3)

#[tokio::test(start_paused = true)]
async fn win_9_input_picker_and_live_device_list() {
    let h = Harness::with(|s| s.input_device_uid = "troy-podcast-mic".to_owned()).await;
    *lock(&h.audio.devices) = vec![onda_app::seams::InputDeviceInfo {
        uid: "built-in".to_owned(),
        name: "MacBook Pro Microphone".to_owned(),
        is_default: true,
    }];
    h.app.page_appeared(MainWindowSection::General);
    sleep(10).await;
    let input = general(&h).input;
    let names: Vec<&str> = input.options.iter().map(|o| o.name.as_str()).collect();
    assert_eq!(
        names,
        vec![
            "System Default",
            "MacBook Pro Microphone",
            "Unavailable Microphone"
        ]
    );
    assert!(input.warning.is_some());

    lock(&h.audio.devices).push(onda_app::seams::InputDeviceInfo {
        uid: "troy-podcast-mic".to_owned(),
        name: "Troy's Podcast Mic".to_owned(),
        is_default: false,
    });
    h.app.input_devices_changed();
    sleep(10).await;
    let input = general(&h).input;
    assert_eq!(input.warning, None);
    assert_eq!(
        input.caption.as_deref(),
        Some("Onda will keep using Troy's Podcast Mic when the system default changes.")
    );

    h.app.select_input_device("");
    sleep(10).await;
    assert_eq!(*lock(&h.audio.selected), vec![String::new()]);
    assert_eq!(
        general(&h).input.caption.as_deref(),
        Some("Follows the input selected in macOS. Currently using MacBook Pro Microphone.")
    );
}

#[tokio::test(start_paused = true)]
async fn win_9_the_system_default_caption_names_the_platform() {
    struct Case {
        name: &'static str,
        platform: Platform,
        want: &'static str,
    }
    let cases = [
        Case {
            name: "macOS",
            platform: Platform::macos(PrivacyNaming::Accessibility),
            want: "Follows the input selected in macOS. Currently using Troy's Podcast Mic.",
        },
        Case {
            name: "Linux",
            platform: Platform::linux(),
            want: "Follows the input selected in Linux. Currently using Troy's Podcast Mic.",
        },
    ];
    for tc in cases {
        let h = Harness::on_platform(tc.platform, |_| {}).await;
        *lock(&h.audio.devices) = vec![onda_app::seams::InputDeviceInfo {
            uid: "troy-podcast-mic".to_owned(),
            name: "Troy's Podcast Mic".to_owned(),
            is_default: true,
        }];
        h.app.page_appeared(MainWindowSection::General);
        sleep(10).await;
        assert_eq!(
            general(&h).input.caption.as_deref(),
            Some(tc.want),
            "{}",
            tc.name
        );
    }
}

#[tokio::test(start_paused = true)]
async fn login_1_to_3_launch_at_login_state_and_errors() {
    let h = Harness::new().await;
    h.app.page_appeared(MainWindowSection::General);
    sleep(10).await;
    let page = general(&h);
    assert!(!page.launch_at_login.on);
    assert!(page.launch_at_login.enabled);
    assert_eq!(page.version_footer, "Current version: 1.2.3");
    assert!(!page.update.enabled, "the updater is off in this build");
    assert!(!page.automatic_updates.enabled);
    assert_eq!(
        page.update_caption.map(|caption| caption.text).as_deref(),
        Some("Updates are off in development builds.")
    );

    *lock(&h.system.login_error) = Some("Operation not permitted".to_owned());
    h.app.set_launch_at_login(true);
    sleep(10).await;
    let caption = general(&h)
        .launch_at_login_caption
        .expect("an error caption");
    assert_eq!(
        caption.text,
        "Couldn't add Onda to Login Items: Operation not permitted"
    );

    *lock(&h.system.login_error) = None;
    h.app.set_launch_at_login(true);
    sleep(10).await;
    let page = general(&h);
    assert!(page.launch_at_login.on);
    assert_eq!(
        page.launch_at_login_caption, None,
        "a success clears the error"
    );

    *lock(&h.system.login) = Some(LoginItemRegistryStatus::RequiresApproval);
    h.app.app_became_active();
    sleep(10).await;
    let caption = general(&h)
        .launch_at_login_caption
        .expect("approval caption");
    assert_eq!(caption.button.as_deref(), Some("Open Login Items"));
    h.app.open_login_items();
    sleep(10).await;
    assert_eq!(h.log.with("login:open"), vec!["login:open-settings"]);

    *lock(&h.system.login) = None;
    h.app.page_appeared(MainWindowSection::General);
    sleep(10).await;
    assert!(
        !general(&h).launch_at_login.enabled,
        "unbundled: unavailable"
    );
}

#[tokio::test(start_paused = true)]
async fn ui_2_window_presence_follows_open_windows() {
    let h = Harness::new().await;
    let presence = |h: &Harness| {
        h.events()
            .into_iter()
            .filter_map(|e| match e {
                Event::AppPresenceChanged { regular } => Some(regular),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    h.app.main_window_appeared();
    h.app.page_appeared(MainWindowSection::About);
    sleep(1).await;
    h.app.main_window_closed();
    sleep(1).await;
    assert_eq!(presence(&h), vec![true, false]);
    let about = h
        .last(|e| match e {
            Event::AboutChanged(page) => Some(*page),
            _ => None,
        })
        .expect("the About page");
    assert_eq!(about.version, "Version 1.2.3");
    assert_eq!(about.models.len(), 6);
}

#[tokio::test(start_paused = true)]
async fn toggle_main_window_switches_visibility_and_persists_state() {
    let h = Harness::new().await;

    // Closed -> toggle opens Getting Started.
    h.app.toggle_main_window();
    sleep(1).await;
    assert_eq!(opened_sections(&h), vec![MainWindowSection::GettingStarted]);
    assert_eq!(h.count(|e| matches!(e, Event::CloseMainWindow)), 0);

    // Appearing persists mainWindowOpen = true.
    h.app.main_window_appeared();
    sleep(1).await;
    assert_eq!(
        settings_log(&h, "MainWindowOpen"),
        vec!["settings:MainWindowOpen(true)"]
    );

    // Open -> toggle asks the desktop to close the main window.
    h.app.toggle_main_window();
    sleep(1).await;
    assert_eq!(h.count(|e| matches!(e, Event::CloseMainWindow)), 1);

    // Closing persists mainWindowOpen = false.
    h.app.main_window_closed();
    sleep(1).await;
    assert_eq!(
        settings_log(&h, "MainWindowOpen"),
        vec![
            "settings:MainWindowOpen(true)",
            "settings:MainWindowOpen(false)",
        ]
    );

    // Closed again -> toggle reopens Getting Started.
    h.app.toggle_main_window();
    sleep(1).await;
    assert_eq!(
        opened_sections(&h),
        vec![
            MainWindowSection::GettingStarted,
            MainWindowSection::GettingStarted,
        ]
    );
}

// ---------------------------------------------------------------------------
// Post-Processing (CLN-24..CLN-27)

#[tokio::test(start_paused = true)]
async fn cln_25_the_key_field_loads_and_saves_by_the_rules() {
    let h = Harness::with(|s| s.cleanup_enabled = true).await;
    h.app.page_appeared(MainWindowSection::PostProcessing);
    h.app.open_providers_dialog();
    sleep(10).await;
    let key = post_processing(&h)
        .details
        .expect("details")
        .dialog
        .expect("sheet")
        .key
        .expect("key field");
    assert_eq!(key.text, "sk-or-greendale");
    assert_eq!(key.revision, 1);
    assert!(!key.loading);
    assert_eq!(h.count(|e| matches!(e, Event::ActivateApp)), 1);

    // unchanged: no write; changed: saved on commit
    h.app.api_key_commit();
    h.app.api_key_edited("  sk-or-dean-pelton  ");
    sleep(1).await;
    assert_eq!(
        post_processing(&h)
            .details
            .expect("details")
            .dialog
            .expect("sheet")
            .key
            .expect("key field")
            .revision,
        1,
        "typing never replaces the field"
    );
    h.app.api_key_commit();
    sleep(10).await;
    assert_eq!(h.secrets.stored().as_deref(), Some("sk-or-dean-pelton"));

    // saved again when the page disappears; blank deletes
    h.app.api_key_edited("");
    h.app.page_disappeared(MainWindowSection::PostProcessing);
    sleep(10).await;
    assert_eq!(h.secrets.stored(), None);
}

#[tokio::test(start_paused = true)]
async fn cln_24_a_failed_load_shows_inline_and_blank_never_deletes() {
    let h = Harness::with(|s| s.cleanup_enabled = true).await;
    h.secrets.set(
        onda_domain::cleanup::CleanupProvider::OpenRouter,
        Err("Keychain read failed (OSStatus -25293).".to_owned()),
    );
    h.app.page_appeared(MainWindowSection::PostProcessing);
    h.app.open_providers_dialog();
    sleep(10).await;
    let key = post_processing(&h)
        .details
        .expect("details")
        .dialog
        .expect("sheet")
        .key
        .expect("key field");
    assert_eq!(
        key.error.as_deref(),
        Some("Keychain read failed (OSStatus -25293).")
    );
    h.app.api_key_commit();
    h.app.page_disappeared(MainWindowSection::PostProcessing);
    sleep(10).await;
    assert!(
        h.secrets
            .is_err(onda_domain::cleanup::CleanupProvider::OpenRouter),
        "the unknown stored key survives"
    );

    h.app.page_appeared(MainWindowSection::PostProcessing);
    h.app.open_providers_dialog();
    sleep(10).await;
    h.app.api_key_edited("sk-or-britta");
    h.app.api_key_commit();
    sleep(10).await;
    assert_eq!(h.secrets.stored().as_deref(), Some("sk-or-britta"));
    assert_eq!(
        post_processing(&h)
            .details
            .expect("details")
            .dialog
            .expect("sheet")
            .key
            .expect("key field")
            .error,
        None
    );
}

#[tokio::test(start_paused = true)]
async fn cln_27_the_test_runs_resets_and_cancels_silently() {
    let h = Harness::with(|s| s.cleanup_enabled = true).await;
    h.app.page_appeared(MainWindowSection::PostProcessing);
    h.app.open_providers_dialog();
    sleep(10).await;
    h.cleanup.respond(vec![Ok(
        "Tell Troy and Abed that the study group meets at 4 in the library. Thanks!".to_owned(),
    )]);
    h.app.api_key_edited("sk-or-annie");
    h.app.test_cleanup();
    sleep(10).await;
    assert_eq!(
        h.secrets.stored().as_deref(),
        Some("sk-or-annie"),
        "saved first"
    );
    let details = post_processing(&h).details.expect("details");
    let result = details.test_result.expect("a result");
    assert_eq!(
        result.said,
        "Said: um so tell troy and abed that the study group meets at three no wait four in the library thanks"
    );
    assert_eq!(
        result.result,
        "Result: Tell Troy and Abed that the study group meets at 4 in the library. Thanks!"
    );
    assert_eq!(h.cleanup.user_messages().len(), 1);
    assert!(
        !h.cleanup.user_messages()[0].contains("Dictating into"),
        "no app name"
    );

    h.app.select_cleanup_model(
        onda_domain::cleanup::CleanupProvider::OpenRouter,
        onda_domain::cleanup::CLEANUP_MODELS[1].slug.as_ref(),
    );
    sleep(1).await;
    assert_eq!(
        post_processing(&h).details.expect("details").test_result,
        None
    );

    // an error alerts
    h.cleanup
        .respond(vec![Err(onda_domain::cleanup::CleanupError::Http {
            status: 429,
            message: None,
        })]);
    h.app.test_cleanup();
    sleep(10).await;
    let error = post_processing(&h)
        .details
        .expect("details")
        .test_error
        .expect("an alert");
    assert_eq!(error.title, "Test Failed");
    assert_eq!(error.message, "OpenRouter returned HTTP 429.");
    h.app.dismiss_cleanup_test_error();

    // leaving cancels a running test silently
    let hold = Arc::new(tokio::sync::Notify::new());
    *lock(&h.cleanup.hold) = Some(hold.clone());
    h.cleanup.respond(vec![Ok("Cool cool cool.".to_owned())]);
    h.app.test_cleanup();
    sleep(10).await;
    assert!(post_processing(&h).details.expect("details").test_running);
    h.app.page_disappeared(MainWindowSection::PostProcessing);
    hold.notify_waiters();
    sleep(10).await;
    h.app.page_appeared(MainWindowSection::PostProcessing);
    h.app.open_providers_dialog();
    sleep(10).await;
    let details = post_processing(&h).details.expect("details");
    assert!(!details.test_running);
    assert_eq!(details.test_result, None);
    assert_eq!(details.test_error, None);
}

#[tokio::test(start_paused = true)]
async fn cln_27_model_changes_cancel_running_tests_and_discard_their_results() {
    use onda_domain::cleanup::{CleanupError, CleanupProvider, TEST_SAMPLE};

    let cases = [
        (CleanupProvider::OpenRouter, Ok(TEST_SAMPLE.to_owned())),
        (
            CleanupProvider::Fireworks,
            Err(CleanupError::Http {
                status: 429,
                message: None,
            }),
        ),
    ];
    for (provider, result) in cases {
        let h = Harness::with(|s| s.cleanup_enabled = true).await;
        h.app.page_appeared(MainWindowSection::PostProcessing);
        let held = Arc::new(tokio::sync::Notify::new());
        *lock(&h.cleanup.hold) = Some(held.clone());
        h.cleanup.respond(vec![result]);
        h.app.test_cleanup();
        sleep(10).await;
        assert!(post_processing(&h).details.expect("details").test_running);
        h.app.select_cleanup_model(provider, "greendale/new-model");
        sleep(1).await;
        let details = post_processing(&h).details.expect("details");
        assert!(!details.test_running, "{provider:?}");
        assert!(details.test_button.enabled, "{provider:?}");
        held.notify_waiters();
        sleep(10).await;
        let details = post_processing(&h).details.expect("details");
        assert_eq!(details.test_result, None, "{provider:?}");
        assert_eq!(details.test_error, None, "{provider:?}");
        *lock(&h.cleanup.hold) = None;
        h.cleanup.respond(vec![Ok(TEST_SAMPLE.to_owned())]);
        h.app.test_cleanup();
        sleep(10).await;
        let details = post_processing(&h).details.expect("details");
        assert!(details.test_result.is_some(), "{provider:?}");
        assert_eq!(h.cleanup.calls(), 2);
        assert_eq!(lock(&h.cleanup.requests)[1]["model"], "greendale/new-model");
    }
}

#[tokio::test(start_paused = true)]
async fn sample_test_does_not_send_after_the_shown_configuration_changes() {
    use onda_domain::cleanup::CleanupProvider::{Fireworks, OpenRouter};

    for (name, enabled, provider) in [
        ("switched", true, Fireworks),
        ("disabled", false, OpenRouter),
    ] {
        let h = Harness::with(|s| s.cleanup_enabled = true).await;
        h.app.page_appeared(MainWindowSection::PostProcessing);
        sleep(10).await;
        let details = post_processing(&h).details.expect("details");
        assert!(details.test_button.enabled);

        h.update(|s| {
            s.cleanup_enabled = enabled;
            s.cleanup_provider = Some(provider);
        });
        h.app.test_cleanup();
        sleep(10).await;

        assert_eq!(h.cleanup.calls(), 0, "{name}");
        let details = post_processing(&h).details.expect("stale details");
        assert_eq!(details.test_result, None, "{name}");
        assert_eq!(
            details.test_error.expect("settings error").message,
            "Post-processing settings changed. Check them before testing again.",
            "{name}"
        );
    }
}

const CUSTOM_PROMPT: &str = "Fix punctuation only.\n\nKeep every word Troy said.";

#[tokio::test(start_paused = true)]
async fn custom_prompt_transformations_match_in_samples_and_dictation() {
    use onda_domain::cleanup::{CleanupPrompt, CleanupProvider, OnDeviceStatus, TEST_SAMPLE};

    let expanded = "Troy and Abed meet at Greendale Community College. ".repeat(12);
    let cases = [
        ("Use bullet points.", "- Troy and Abed\n- Greendale"),
        ("Summarize in two words.", "Study group."),
        ("Expand into a detailed explanation.", expanded.trim()),
        ("Remove all text.", ""),
    ];
    for provider in CleanupProvider::ALL
        .into_iter()
        .filter(|provider| provider.supports_custom_prompt())
    {
        for (instructions, output) in cases {
            let h = Harness::with(|s| {
                s.cleanup_enabled = true;
                s.cleanup_provider = Some(provider);
                s.cleanup_model = provider.default_model().clone();
                s.cleanup_prompt = CleanupPrompt::from_text(instructions).expect("custom prompt");
            })
            .await;
            *lock(&h.cleanup.on_device) = Some(OnDeviceStatus::Available);
            *lock(&h.script.final_default) = TEST_SAMPLE.to_owned();
            h.cleanup.respond(vec![Ok(output.to_owned())]);
            h.dictate().await;
            assert_eq!(h.history.entries()[0].transcript, output, "{provider:?}");
            assert!(h.history.entries()[0].was_post_processed);
            let want_typed = if output.is_empty() {
                vec![]
            } else {
                vec![output]
            };
            assert_eq!(h.typed(), want_typed, "{provider:?}");
            assert!(h.notices().is_empty());
            assert_eq!(h.cleanup.calls(), 1, "custom output is not retried");

            h.app.page_appeared(MainWindowSection::PostProcessing);
            h.cleanup.respond(vec![Ok(output.to_owned())]);
            h.app.test_cleanup();
            sleep(10).await;
            let details = post_processing(&h).details.expect("details");
            assert_eq!(details.test_error, None, "{provider:?}");
            assert_eq!(
                details.test_result.expect("accepted sample output").result,
                onda_domain::cleanup::test_result_line(output),
                "{provider:?}: the sample accepts the same transformation"
            );
            assert_eq!(h.cleanup.calls(), 2);
            assert_eq!(h.cleanup.instructions(), [instructions, instructions]);
        }
    }
}

#[tokio::test(start_paused = true)]
async fn samples_report_default_guardrail_rejections_and_custom_transport_errors() {
    use onda_domain::cleanup::{CleanupError, CleanupPrompt};

    let h = Harness::with(|s| s.cleanup_enabled = true).await;
    h.app.page_appeared(MainWindowSection::PostProcessing);
    h.cleanup.respond(vec![Ok("# Study group".to_owned()); 2]);
    h.app.test_cleanup();
    sleep(10).await;
    let details = post_processing(&h).details.expect("details");
    assert_eq!(details.test_result, None);
    assert!(
        details
            .test_error
            .expect("rejected sample")
            .message
            .contains("unexpected Markdown")
    );
    assert_eq!(h.cleanup.calls(), 2, "default rejection gets one retry");

    h.app.dismiss_cleanup_test_error();
    h.cleanup.respond(vec![
        Ok("# Study group".to_owned()),
        Ok("The study group meets at four.".to_owned()),
    ]);
    h.app.test_cleanup();
    sleep(10).await;
    let details = post_processing(&h).details.expect("details");
    assert_eq!(details.test_error, None);
    assert_eq!(
        details.test_result.expect("accepted retry").result,
        "Result: The study group meets at four."
    );

    let h = Harness::with(|s| {
        s.cleanup_enabled = true;
        s.cleanup_prompt = CleanupPrompt::from_text("Use bullet points.").expect("custom prompt");
    })
    .await;
    let error = CleanupError::Http {
        status: 503,
        message: None,
    };
    h.cleanup.respond(vec![Err(error.clone())]);
    h.dictate().await;
    assert_eq!(h.typed(), ["hello world"]);
    assert!(!h.history.entries()[0].was_post_processed);
    h.app.page_appeared(MainWindowSection::PostProcessing);
    h.cleanup.respond(vec![Err(error)]);
    h.app.test_cleanup();
    sleep(10).await;
    let details = post_processing(&h).details.expect("details");
    assert_eq!(details.test_result, None);
    assert_eq!(
        details.test_error.expect("provider failure").message,
        "OpenRouter returned HTTP 503."
    );
    assert_eq!(h.cleanup.calls(), 2, "transport failures are not retried");
}

fn saved_prompt(h: &Harness) -> onda_domain::cleanup::CleanupPrompt {
    lock(&h.settings.settings).cleanup_prompt.clone()
}

fn prompt_summary(h: &Harness) -> onda_app::views::PromptSummaryView {
    post_processing(h)
        .details
        .expect("details")
        .prompt
        .expect("prompt summary")
}

fn prompt_editor(h: &Harness) -> onda_app::views::PromptEditorView {
    prompt_summary(h).editor.expect("the prompt sheet")
}

#[tokio::test(start_paused = true)]
async fn the_prompt_changes_only_on_save() {
    use onda_domain::cleanup::{CleanupPrompt, SYSTEM_PROMPT};

    let h = Harness::with(|s| s.cleanup_enabled = true).await;
    h.app.page_appeared(MainWindowSection::PostProcessing);
    sleep(1).await;
    assert_eq!(prompt_summary(&h).name, "Onda default");
    assert_eq!(prompt_summary(&h).editor, None);

    h.app.open_prompt_editor();
    sleep(1).await;
    let opened = prompt_editor(&h);
    assert_eq!(opened.text, SYSTEM_PROMPT);
    assert_eq!(opened.status, "No changes");
    assert!(!opened.save.enabled);

    h.app.prompt_edited(CUSTOM_PROMPT);
    sleep(1).await;
    let typed = prompt_editor(&h);
    assert_eq!(typed.status, "Unsaved changes");
    assert!(typed.save.enabled);
    assert_eq!(typed.revision, opened.revision);
    assert_eq!(saved_prompt(&h), CleanupPrompt::default());

    h.app.cancel_prompt_editor();
    sleep(1).await;
    assert_eq!(prompt_summary(&h).editor, None);
    assert_eq!(prompt_summary(&h).status, None);
    assert_eq!(saved_prompt(&h), CleanupPrompt::default());
    h.app.open_prompt_editor();
    sleep(1).await;
    let reopened = prompt_editor(&h);
    assert_eq!(reopened.text, SYSTEM_PROMPT, "the cancelled draft is gone");
    assert!(reopened.revision > opened.revision, "the editor reloads");

    h.app.prompt_edited(CUSTOM_PROMPT);
    h.app.save_prompt();
    sleep(1).await;
    assert_eq!(saved_prompt(&h).custom(), Some(CUSTOM_PROMPT));
    let summary = prompt_summary(&h);
    assert_eq!(summary.editor, None);
    assert_eq!(summary.name, "Custom prompt");
    assert_eq!(
        summary.preview,
        "Fix punctuation only. Keep every word Troy said."
    );
    assert_eq!(
        summary.status.as_deref(),
        Some("Custom prompt saved. Applies to your next dictation.")
    );

    h.app.page_disappeared(MainWindowSection::PostProcessing);
    h.app.page_appeared(MainWindowSection::PostProcessing);
    sleep(1).await;
    assert_eq!(prompt_summary(&h).status, None);
    assert_eq!(prompt_summary(&h).name, "Custom prompt");

    h.app.open_prompt_editor();
    sleep(1).await;
    let custom = prompt_editor(&h);
    assert_eq!(custom.text, CUSTOM_PROMPT);
    h.app.restore_default_prompt();
    sleep(1).await;
    let restored = prompt_editor(&h);
    assert_eq!(restored.text, SYSTEM_PROMPT);
    assert_eq!(restored.badge, "Onda default");
    assert_eq!(restored.status, "Unsaved changes");
    assert!(restored.revision > custom.revision, "the editor reloads");
    assert_eq!(saved_prompt(&h).custom(), Some(CUSTOM_PROMPT));
    h.app.cancel_prompt_editor();
    sleep(1).await;
    assert_eq!(saved_prompt(&h).custom(), Some(CUSTOM_PROMPT));
    assert_eq!(prompt_summary(&h).name, "Custom prompt");

    h.app.set_cleanup_enabled(false);
    sleep(1).await;
    assert_eq!(post_processing(&h).details, None);
    assert_eq!(saved_prompt(&h).custom(), Some(CUSTOM_PROMPT));
    h.app.set_cleanup_enabled(true);
    sleep(1).await;
    assert_eq!(prompt_summary(&h).name, "Custom prompt");

    h.app.open_prompt_editor();
    h.app.restore_default_prompt();
    h.app.save_prompt();
    sleep(1).await;
    assert_eq!(saved_prompt(&h), CleanupPrompt::default());
    let summary = prompt_summary(&h);
    assert_eq!(summary.editor, None);
    assert_eq!(summary.name, "Onda default");
    assert_eq!(summary.status.as_deref(), Some("Default prompt restored."));

    h.app.open_prompt_editor();
    sleep(1).await;
    assert_eq!(prompt_summary(&h).status, None);
    assert_eq!(
        settings_log(&h, "CleanupPrompt").len(),
        2,
        "one write per save: {:?}",
        settings_log(&h, "CleanupPrompt")
    );
}

#[tokio::test(start_paused = true)]
async fn a_blank_or_unchanged_prompt_is_never_saved() {
    use onda_domain::cleanup::{CleanupPrompt, SYSTEM_PROMPT};

    struct Case {
        name: &'static str,
        saved: CleanupPrompt,
        draft: &'static str,
        want_status: &'static str,
        want_error: bool,
    }
    let custom = CleanupPrompt::from_text(CUSTOM_PROMPT).expect("a prompt with text");
    let cases = [
        Case {
            name: "empty",
            saved: CleanupPrompt::default(),
            draft: "",
            want_status: "Enter a prompt or restore the default.",
            want_error: true,
        },
        Case {
            name: "whitespace over a custom prompt",
            saved: custom.clone(),
            draft: " \n\t ",
            want_status: "Enter a prompt or restore the default.",
            want_error: true,
        },
        Case {
            name: "the default over the default",
            saved: CleanupPrompt::default(),
            draft: SYSTEM_PROMPT,
            want_status: "No changes",
            want_error: false,
        },
        Case {
            name: "the custom prompt over itself",
            saved: custom.clone(),
            draft: CUSTOM_PROMPT,
            want_status: "No changes",
            want_error: false,
        },
    ];
    for tc in cases {
        let saved = tc.saved.clone();
        let h = Harness::with(move |s| {
            s.cleanup_enabled = true;
            s.cleanup_prompt = saved;
        })
        .await;
        h.app.page_appeared(MainWindowSection::PostProcessing);
        h.app.open_prompt_editor();
        h.app.prompt_edited(tc.draft);
        h.app.save_prompt();
        sleep(1).await;
        let editor = prompt_editor(&h);
        assert_eq!(editor.status, tc.want_status, "{}", tc.name);
        assert_eq!(editor.status_is_error, tc.want_error, "{}", tc.name);
        assert!(!editor.save.enabled, "{}", tc.name);
        assert_eq!(saved_prompt(&h), tc.saved, "{}", tc.name);
        assert!(settings_log(&h, "CleanupPrompt").is_empty(), "{}", tc.name);
    }
}

#[tokio::test(start_paused = true)]
async fn a_prompt_that_cannot_be_stored_stays_in_the_sheet() {
    use onda_domain::cleanup::CleanupPrompt;

    let h = Harness::with(|s| s.cleanup_enabled = true).await;
    h.app.page_appeared(MainWindowSection::PostProcessing);
    h.app.open_prompt_editor();
    h.app.prompt_edited(CUSTOM_PROMPT);
    *lock(&h.settings.fail_apply) =
        Some("couldn't write settings: No space left on device".to_owned());
    h.app.save_prompt();
    sleep(1).await;
    let failed = prompt_editor(&h);
    assert_eq!(
        failed.status,
        "Couldn't save the prompt: couldn't write settings: No space left on device"
    );
    assert!(failed.status_is_error);
    assert!(failed.save.enabled, "the save can be retried");
    assert_eq!(saved_prompt(&h), CleanupPrompt::default());
    assert_eq!(prompt_summary(&h).name, "Onda default");
    assert_eq!(prompt_summary(&h).status, None);

    h.app.prompt_edited(format!("{CUSTOM_PROMPT}!"));
    sleep(1).await;
    assert_eq!(prompt_editor(&h).status, "Unsaved changes");
    h.app.prompt_edited(CUSTOM_PROMPT);
    h.app.save_prompt();
    sleep(1).await;
    assert_eq!(prompt_summary(&h).editor, None);
    assert_eq!(saved_prompt(&h).custom(), Some(CUSTOM_PROMPT));
}

#[tokio::test(start_paused = true)]
async fn the_prompt_draft_is_discarded_with_its_sheet() {
    use onda_domain::cleanup::CleanupPrompt;

    let h = Harness::with(|s| s.cleanup_enabled = true).await;
    h.app.page_appeared(MainWindowSection::PostProcessing);

    h.app.open_prompt_editor();
    h.app.prompt_edited(CUSTOM_PROMPT);
    h.app.page_disappeared(MainWindowSection::PostProcessing);
    h.app.page_appeared(MainWindowSection::PostProcessing);
    sleep(1).await;
    assert_eq!(prompt_summary(&h).editor, None);

    h.app.open_prompt_editor();
    h.app.prompt_edited(CUSTOM_PROMPT);
    h.app.set_cleanup_enabled(false);
    h.app.set_cleanup_enabled(true);
    sleep(1).await;
    assert_eq!(prompt_summary(&h).editor, None);
    assert_eq!(saved_prompt(&h), CleanupPrompt::default());

    h.app.prompt_edited(CUSTOM_PROMPT);
    h.app.restore_default_prompt();
    h.app.save_prompt();
    sleep(1).await;
    assert_eq!(prompt_summary(&h).editor, None);
    assert!(settings_log(&h, "CleanupPrompt").is_empty());

    h.app.open_providers_dialog();
    h.app.open_prompt_editor();
    sleep(10).await;
    let details = post_processing(&h).details.expect("details");
    assert!(details.dialog.is_some());
    assert_eq!(details.prompt.expect("prompt").editor, None);
    h.app.close_providers_dialog();
    h.app.open_prompt_editor();
    h.app.open_providers_dialog();
    sleep(10).await;
    let details = post_processing(&h).details.expect("details");
    assert_eq!(details.dialog, None);
    assert!(details.prompt.expect("prompt").editor.is_some());

    h.app.cancel_prompt_editor();
    h.app.set_cleanup_enabled(false);
    h.app.open_prompt_editor();
    h.app.set_cleanup_enabled(true);
    sleep(1).await;
    assert_eq!(prompt_summary(&h).editor, None);
}

#[tokio::test(start_paused = true)]
async fn the_sample_test_sends_the_saved_prompt() {
    use onda_domain::cleanup::SYSTEM_PROMPT;

    let h = Harness::with(|s| s.cleanup_enabled = true).await;
    h.app.page_appeared(MainWindowSection::PostProcessing);
    let sample = "<transcript>\num so tell troy and abed that the study group meets at three no wait four in the library thanks\n</transcript>";

    h.cleanup.respond(vec![Ok("Cool.".to_owned())]);
    h.app.test_cleanup();
    sleep(10).await;
    assert_eq!(h.cleanup.instructions(), [SYSTEM_PROMPT]);

    h.app.open_prompt_editor();
    h.app.prompt_edited(CUSTOM_PROMPT);
    h.cleanup.respond(vec![Ok("Cool cool.".to_owned())]);
    h.app.test_cleanup();
    sleep(10).await;
    assert_eq!(h.cleanup.instructions()[1], SYSTEM_PROMPT);
    assert!(
        post_processing(&h)
            .details
            .expect("details")
            .test_result
            .is_some()
    );

    h.app.save_prompt();
    sleep(1).await;
    assert_eq!(
        post_processing(&h).details.expect("details").test_result,
        None
    );
    h.cleanup.respond(vec![Ok("Cool cool cool.".to_owned())]);
    h.app.test_cleanup();
    sleep(10).await;
    assert_eq!(h.cleanup.instructions()[2], CUSTOM_PROMPT);
    assert_eq!(
        h.cleanup.user_messages(),
        [sample, sample, sample],
        "the sample is framed the same way"
    );

    let hold = Arc::new(tokio::sync::Notify::new());
    *lock(&h.cleanup.hold) = Some(hold.clone());
    h.cleanup.respond(vec![Ok("Streets ahead.".to_owned())]);
    h.app.test_cleanup();
    sleep(10).await;
    assert!(post_processing(&h).details.expect("details").test_running);
    h.app.open_prompt_editor();
    h.app.restore_default_prompt();
    h.app.save_prompt();
    hold.notify_waiters();
    sleep(10).await;
    let details = post_processing(&h).details.expect("details");
    assert!(!details.test_running);
    assert_eq!(details.test_result, None);
    assert_eq!(details.test_error, None);
}

// ---------------------------------------------------------------------------
// Replacements (REP-8..REP-12)

#[tokio::test(start_paused = true)]
async fn rep_12_debounced_writes_flush_on_disappear_and_skip_unchanged() {
    let h = Harness::new().await;
    h.app.page_appeared(MainWindowSection::Replacements);
    sleep(1).await;
    let page = replacements(&h);
    assert_eq!(
        page.empty_caption.as_deref(),
        Some(
            "No rules yet. Add a phrase Onda keeps getting wrong and what it should type instead."
        )
    );
    h.app.add_replacement_rule();
    sleep(1).await;
    let page = replacements(&h);
    let id = page.rows[0].id.clone();
    let revision = page.revision;
    h.app.set_replacement_triggers(id.clone(), "troy, ");
    h.app.set_replacement_text(id.clone(), "Troy Barnes");
    sleep(400).await;
    assert!(
        settings_log(&h, "ReplacementRules").is_empty(),
        "still debouncing"
    );
    let page = replacements(&h);
    assert_eq!(
        page.rows[0].triggers, "troy, ",
        "raw text kept while typing"
    );
    assert_eq!(page.revision, revision, "typing never bumps the revision");
    sleep(200).await;
    let writes = settings_log(&h, "ReplacementRules");
    assert_eq!(writes.len(), 1);
    assert!(writes[0].contains("triggers: [\"troy\"]"), "{}", writes[0]);

    // a blank row is dropped, so nothing changed and nothing is written
    h.app.add_replacement_rule();
    sleep(600).await;
    assert_eq!(settings_log(&h, "ReplacementRules").len(), 1);

    // disappearing flushes at once
    h.app.set_replacement_text(id.clone(), "Troy and Abed");
    h.app.page_disappeared(MainWindowSection::Replacements);
    sleep(1).await;
    assert_eq!(settings_log(&h, "ReplacementRules").len(), 2);

    // reloading and leaving without edits writes nothing
    h.app.page_appeared(MainWindowSection::Replacements);
    sleep(1).await;
    assert_eq!(replacements(&h).rows[0].triggers, "troy");
    h.app.main_window_closed();
    sleep(600).await;
    assert_eq!(settings_log(&h, "ReplacementRules").len(), 2);

    h.app.page_appeared(MainWindowSection::Replacements);
    sleep(1).await;
    h.app.delete_replacement_rule(id);
    sleep(600).await;
    assert_eq!(
        settings_log(&h, "ReplacementRules")
            .last()
            .map(String::as_str),
        Some("settings:ReplacementRules([])")
    );
}

#[tokio::test(start_paused = true)]
async fn rep_12_failed_save_is_retried_when_the_page_disappears() {
    let h = Harness::new().await;
    h.app.page_appeared(MainWindowSection::Replacements);
    h.app.add_replacement_rule();
    sleep(1).await;
    let id = replacements(&h).rows[0].id.clone();
    h.app.set_replacement_triggers(id.clone(), "troy");
    h.app.set_replacement_text(id, "Troy Barnes");
    *lock(&h.settings.fail_apply) = Some("Greendale disk is full".to_owned());
    sleep(600).await;
    assert!(lock(&h.settings.settings).replacement_rules.is_empty());
    h.app.page_disappeared(MainWindowSection::Replacements);
    sleep(1).await;
    let saved = lock(&h.settings.settings).replacement_rules.clone();
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0].triggers, ["troy"]);
    assert_eq!(saved[0].replacement, "Troy Barnes");
    h.app.page_appeared(MainWindowSection::Replacements);
    sleep(1).await;
    assert_eq!(replacements(&h).rows[0].replacement, "Troy Barnes");
}

#[tokio::test(start_paused = true)]
async fn rep_12_failed_reload_preserves_the_draft_until_a_successful_flush() {
    let h = Harness::new().await;
    h.app.page_appeared(MainWindowSection::Replacements);
    h.app.add_replacement_rule();
    sleep(1).await;
    let id = replacements(&h).rows[0].id.clone();
    h.app.set_replacement_triggers(id.clone(), "troy, ");
    h.app.set_replacement_text(id, "Troy Barnes");
    *lock(&h.settings.fail_apply) = Some("Greendale disk is full".to_owned());
    h.app.page_disappeared(MainWindowSection::Replacements);
    sleep(1).await;
    *lock(&h.settings.fail_apply) = Some("Greendale disk is still full".to_owned());
    h.app.page_appeared(MainWindowSection::Replacements);
    sleep(1).await;
    assert!(lock(&h.settings.settings).replacement_rules.is_empty());
    assert_eq!(replacements(&h).rows[0].triggers, "troy, ");
    assert_eq!(replacements(&h).rows[0].replacement, "Troy Barnes");
    h.app.shutdown_async().await;
    let saved = lock(&h.settings.settings).replacement_rules.clone();
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0].replacement, "Troy Barnes");
}

#[tokio::test(start_paused = true)]
async fn rep_12_quitting_flushes_pending_edits() {
    let h = Harness::new().await;
    h.app.page_appeared(MainWindowSection::Replacements);
    sleep(1).await;
    h.app.add_replacement_rule();
    sleep(1).await;
    let id = replacements(&h).rows[0].id.clone();
    h.app.set_replacement_triggers(id, "greendale");
    let log = h.log.clone();
    h.app.shutdown_async().await;
    assert_eq!(log.with("settings:ReplacementRules").len(), 1);
}

// ---------------------------------------------------------------------------
// History (HIS-16..HIS-27)

#[tokio::test(start_paused = true)]
async fn his_19_his_21_his_26_search_sections_and_empty_states() {
    let h = Harness::new().await;
    *lock(&h.history.stored) = vec![
        entry(
            "Troy Barnes studies at Greendale",
            None,
            Some("Slack"),
            1.minutes(),
        ),
        entry(
            "Abed Nadir films the study group",
            Some("abed nadir films um the study group"),
            Some("Notes"),
            25.hours(),
        ),
        entry("   ", None, None, 26.hours()),
    ];
    h.app.page_appeared(MainWindowSection::History);
    sleep(10).await;
    let page = history(&h);
    let HistoryContent::Sections { sections } = page.content else {
        panic!("sections");
    };
    let headings: Vec<DayHeading> = sections.iter().map(|s| s.heading.clone()).collect();
    assert_eq!(
        headings[0],
        DayHeading::Relative {
            text: "Today".to_owned()
        }
    );
    let first = &sections[0].rows[0];
    assert!(
        first.details.starts_with("Slack · 0:07"),
        "{}",
        first.details
    );
    assert_eq!(
        first.transcript.as_deref(),
        Some("Troy Barnes studies at Greendale")
    );
    let rows: Vec<_> = sections.iter().flat_map(|s| s.rows.iter()).collect();
    assert_eq!(
        rows[1].original.as_deref(),
        Some("abed nadir films um the study group")
    );
    assert_eq!(rows[2].transcript, None, "shows No text");
    let menu: Vec<&str> = rows[1].menu.iter().map(|m| m.title.as_str()).collect();
    assert_eq!(menu, vec!["Copy", "Copy Original", "", "Delete"]);
    assert!(page.clear_button.enabled);

    h.app.search_history("TROY greendale");
    sleep(1).await;
    let HistoryContent::Sections { sections } = history(&h).content else {
        panic!("sections");
    };
    assert_eq!(sections.len(), 1);
    assert_eq!(sections[0].rows.len(), 1);

    h.app.search_history("pierce");
    sleep(1).await;
    assert_eq!(
        history(&h).content,
        HistoryContent::NoSearchResults {
            query: "pierce".to_owned()
        }
    );

    lock(&h.history.stored).clear();
    h.app.set_history_enabled(false);
    h.app.page_appeared(MainWindowSection::History);
    sleep(10).await;
    let page = history(&h);
    assert_eq!(
        page.content,
        HistoryContent::Empty {
            title: "History Is Off".to_owned(),
            message: "Turn it on to keep your transcripts on this computer.".to_owned(),
            action: Some("Turn On History".to_owned()),
        }
    );
    assert!(!page.retention_enabled);
    assert!(!page.keep_audio.enabled);
    assert!(!page.clear_button.enabled);
}

#[tokio::test(start_paused = true)]
async fn his_17_retention_waits_for_the_initial_history_read() {
    let h = Harness::new().await;
    *lock(&h.history.stored) = vec![entry("Troy Barnes", None, None, 240.hours())];
    let held = h.history.hold_next_entries();
    h.app.page_appeared(MainWindowSection::History);
    eventually("the initial history read", || held.started()).await;
    let loading = history(&h);
    h.app.set_history_retention(HistoryRetention::Week);
    h.app.search_history("Troy");
    eventually("the retention request", || history(&h).query == "Troy").await;
    held.release();
    sleep(10).await;

    assert!(!loading.retention_enabled);
    assert_eq!(history(&h).retention, HistoryRetention::Month);
    assert!(settings_log(&h, "HistoryRetention").is_empty());
    assert_eq!(lock(&h.history.stored).len(), 1);
    assert!(!lock(&h.history.ops).contains(&"retention Week".to_owned()));
    assert!(history(&h).retention_enabled);
    h.app.set_history_retention(HistoryRetention::Week);
    sleep(1).await;
    assert!(history(&h).dialog.is_some());
}

#[tokio::test(start_paused = true)]
async fn his_17_retention_waits_for_a_refresh_of_cached_history() {
    let h = Harness::new().await;
    h.app.page_appeared(MainWindowSection::History);
    sleep(10).await;
    assert!(history(&h).retention_enabled);
    *lock(&h.history.stored) = vec![entry("Troy Barnes", None, None, 240.hours())];
    let held = h.history.hold_next_entries();
    h.app.page_appeared(MainWindowSection::History);
    eventually("the refreshed history read", || held.started()).await;
    let loading = history(&h);
    h.app.set_history_retention(HistoryRetention::Week);
    h.app.search_history("Troy");
    eventually("the retention request", || history(&h).query == "Troy").await;
    held.release();
    sleep(10).await;

    assert!(!loading.retention_enabled);
    assert_eq!(history(&h).retention, HistoryRetention::Month);
    assert!(settings_log(&h, "HistoryRetention").is_empty());
    assert_eq!(lock(&h.history.stored).len(), 1);
    h.app.set_history_retention(HistoryRetention::Week);
    sleep(1).await;
    assert!(history(&h).dialog.is_some());
}

#[tokio::test(start_paused = true)]
async fn his_17_retention_stays_disabled_after_a_failed_history_read() {
    let h = Harness::new().await;
    h.app.page_appeared(MainWindowSection::History);
    sleep(10).await;
    *lock(&h.history.stored) = vec![entry("Troy Barnes", None, None, 240.hours())];
    *lock(&h.history.entries_error) = Some("Greendale disk is unavailable".to_owned());
    h.app.page_appeared(MainWindowSection::History);
    eventually("the failed history read", || history(&h).error.is_some()).await;
    assert!(!history(&h).retention_enabled);
    h.app.dismiss_history_error();
    h.app.set_history_retention(HistoryRetention::Week);
    sleep(10).await;
    assert!(!history(&h).retention_enabled);
    assert_eq!(history(&h).retention, HistoryRetention::Month);
    assert!(settings_log(&h, "HistoryRetention").is_empty());
    assert_eq!(lock(&h.history.stored).len(), 1);

    *lock(&h.history.entries_error) = None;
    h.app.page_appeared(MainWindowSection::History);
    eventually("the recovered history read", || {
        history(&h).retention_enabled
    })
    .await;
    h.app.set_history_retention(HistoryRetention::Week);
    sleep(1).await;
    assert!(history(&h).dialog.is_some());
}

#[tokio::test(start_paused = true)]
async fn his_17_a_retention_confirmation_does_not_survive_a_history_refresh() {
    let h = Harness::new().await;
    *lock(&h.history.stored) = vec![entry("Troy Barnes", None, None, 240.hours())];
    h.app.page_appeared(MainWindowSection::History);
    sleep(10).await;
    h.app.set_history_retention(HistoryRetention::Week);
    sleep(1).await;
    assert!(history(&h).dialog.is_some());

    lock(&h.history.stored).push(entry("Abed Nadir", None, None, 250.hours()));
    let held = h.history.hold_next_entries();
    h.app.page_appeared(MainWindowSection::History);
    eventually("the changed history read", || held.started()).await;
    let loading = history(&h);
    h.app.confirm_history_dialog();
    h.app.search_history("Troy");
    eventually("the stale confirmation", || history(&h).query == "Troy").await;
    held.release();
    sleep(10).await;

    assert!(!loading.retention_enabled);
    assert!(loading.dialog.is_none());
    assert_eq!(history(&h).retention, HistoryRetention::Month);
    assert!(settings_log(&h, "HistoryRetention").is_empty());
    assert_eq!(lock(&h.history.stored).len(), 2);
    h.app.set_history_retention(HistoryRetention::Week);
    sleep(1).await;
    assert_eq!(
        history(&h).dialog.expect("a current confirmation").title,
        "Delete 2 transcripts older than 1 week?"
    );
}

#[tokio::test(start_paused = true)]
async fn his_17_retention_does_not_delete_when_the_setting_cannot_be_saved() {
    for needs_confirmation in [true, false] {
        let h = Harness::new().await;
        let age = if needs_confirmation {
            240.hours()
        } else {
            1.hours()
        };
        *lock(&h.history.stored) = vec![entry("Troy Barnes", None, None, age)];
        h.app.page_appeared(MainWindowSection::History);
        sleep(10).await;
        *lock(&h.settings.fail_apply) = Some("Greendale disk is full".to_owned());
        h.app.set_history_retention(HistoryRetention::Week);
        if needs_confirmation {
            sleep(1).await;
            assert!(history(&h).dialog.is_some());
            h.app.confirm_history_dialog();
        }
        sleep(10).await;

        let page = history(&h);
        assert_eq!(page.retention, HistoryRetention::Month);
        assert!(page.dialog.is_none());
        assert_eq!(
            lock(&h.settings.settings).history_retention,
            HistoryRetention::Month
        );
        assert!(settings_log(&h, "HistoryRetention").is_empty());
        assert_eq!(lock(&h.history.stored).len(), 1);
        assert!(!lock(&h.history.ops).contains(&"retention Week".to_owned()));
        let error = page.error.expect("the setting failure");
        assert_eq!(error.title, "History Error");
        assert_eq!(error.message, "Greendale disk is full");
    }
}

#[tokio::test(start_paused = true)]
async fn his_17_shortening_retention_asks_first() {
    let h = Harness::new().await;
    *lock(&h.history.stored) = vec![
        entry("Señor Chang teaches Spanish", None, None, 1.hours()),
        entry("Pierce Hawthorne moist towelettes", None, None, 240.hours()),
        entry("Shirley's sandwiches", None, None, 250.hours()),
    ];
    h.app.page_appeared(MainWindowSection::History);
    sleep(10).await;
    h.app.set_history_retention(HistoryRetention::Week);
    sleep(1).await;
    let dialog = history(&h).dialog.expect("a confirmation");
    assert_eq!(dialog.title, "Delete 2 transcripts older than 1 week?");
    assert_eq!(dialog.confirm_title, "Delete Older Transcripts");
    h.app.cancel_history_dialog();
    sleep(1).await;
    let page = history(&h);
    assert_eq!(page.dialog, None);
    assert_eq!(page.retention, HistoryRetention::Month, "unchanged");

    h.app.set_history_retention(HistoryRetention::Week);
    h.app.confirm_history_dialog();
    sleep(10).await;
    assert_eq!(
        settings_log(&h, "HistoryRetention"),
        vec!["settings:HistoryRetention(Week)"]
    );
    let page = history(&h);
    assert_eq!(page.retention, HistoryRetention::Week);
    let HistoryContent::Sections { sections } = page.content else {
        panic!("sections");
    };
    assert_eq!(sections.iter().map(|s| s.rows.len()).sum::<usize>(), 1);

    // lengthening never asks
    h.app.set_history_retention(HistoryRetention::Forever);
    sleep(10).await;
    assert_eq!(history(&h).dialog, None);
    assert_eq!(history(&h).retention, HistoryRetention::Forever);
}

#[tokio::test(start_paused = true)]
async fn his_22_copy_feedback_waits_for_the_clipboard_result() {
    for copy_ok in [true, false] {
        let h = Harness::new().await;
        let troy = entry("Troy Barnes", None, None, 1.hours());
        let id = troy.id;
        *lock(&h.history.stored) = vec![troy];
        h.app.page_appeared(MainWindowSection::History);
        sleep(10).await;
        h.text.copy_ok.store(copy_ok, Ordering::SeqCst);
        let hold = common::Hold::new();
        *lock(&h.text.hold_commit) = Some(hold.clone());
        h.app.copy_history_entry(id);
        eventually("clipboard copy started", || hold.started()).await;
        let pending = history(&h);
        hold.release();
        eventually("clipboard result", || {
            let page = history(&h);
            page.copied_entry.is_some() || page.error.is_some()
        })
        .await;
        assert_eq!(pending.copied_entry, None, "copy is still pending");
        let page = history(&h);
        assert_eq!(page.copied_entry, copy_ok.then(|| id.to_string()));
        assert_eq!(
            page.error.map(|error| error.message),
            (!copy_ok).then(|| "Could not copy transcription to clipboard.".to_owned())
        );
    }
}

#[tokio::test(start_paused = true)]
async fn his_22_an_older_copy_result_does_not_replace_the_latest_feedback() {
    let h = Harness::new().await;
    let troy = entry("Troy Barnes", None, None, 1.hours());
    let abed = entry("Abed Nadir", None, None, 2.hours());
    let (troy_id, abed_id) = (troy.id, abed.id);
    *lock(&h.history.stored) = vec![troy, abed];
    h.app.page_appeared(MainWindowSection::History);
    sleep(10).await;
    let hold = common::Hold::new();
    *lock(&h.text.hold_commit) = Some(hold.clone());
    h.app.copy_history_entry(troy_id);
    eventually("first copy started", || hold.started()).await;
    h.app.copy_history_entry(abed_id);
    eventually("second copy finished", || {
        history(&h).copied_entry == Some(abed_id.to_string())
    })
    .await;
    hold.release();
    eventually("first copy finished", || lock(&h.text.copied).len() == 2).await;
    sleep(10).await;
    assert_eq!(history(&h).copied_entry, Some(abed_id.to_string()));
}

#[tokio::test(start_paused = true)]
async fn his_20_his_22_his_24_clear_copy_and_missing_recordings() {
    let h = Harness::new().await;
    let troy = entry("  Troy Barnes  ", None, None, 1.hours());
    let id = troy.id;
    *lock(&h.history.stored) = vec![troy];
    h.app.page_appeared(MainWindowSection::History);
    sleep(10).await;

    h.app.copy_history_entry(id);
    sleep(10).await;
    assert_eq!(
        *lock(&h.text.copied),
        vec!["Troy Barnes"],
        "HIS-25: trimmed"
    );
    assert_eq!(history(&h).copied_entry, Some(id.to_string()));
    sleep(1_500).await;
    assert_eq!(history(&h).copied_entry, None);

    h.app.play_history_recording(id);
    sleep(10).await;
    let error = history(&h).error.expect("an error");
    assert_eq!(error.title, "History Error");
    assert_eq!(
        error.message,
        "The recording for this dictation is missing."
    );
    h.app.dismiss_history_error();

    h.app.request_clear_history();
    sleep(1).await;
    let dialog = history(&h).dialog.expect("a confirmation");
    assert_eq!(dialog.title, "Delete all 1 saved transcripts?");
    h.app.confirm_history_dialog();
    sleep(10).await;
    assert_eq!(*lock(&h.history.ops).last().expect("an op"), "delete all");
    assert_eq!(
        history(&h).content,
        HistoryContent::Empty {
            title: "No Dictations Yet".to_owned(),
            message: "Your transcripts appear here after you dictate.".to_owned(),
            action: None,
        }
    );
}

fn page_texts(h: &Harness) -> Vec<String> {
    match history(h).content {
        HistoryContent::Sections { sections } => sections
            .into_iter()
            .flat_map(|section| section.rows)
            .filter_map(|row| row.transcript)
            .collect(),
        _ => Vec::new(),
    }
}

fn menu_texts(h: &Harness) -> Vec<String> {
    h.menu()
        .recent_transcripts
        .map(|recent| recent.items.into_iter().map(|item| item.text).collect())
        .unwrap_or_default()
}

#[tokio::test(start_paused = true)]
async fn his_10_a_page_read_older_than_a_delete_does_not_bring_it_back() {
    let h = Harness::new().await;
    let troy = entry("Troy Barnes", None, None, 1.hours());
    let id = troy.id;
    *lock(&h.history.stored) = vec![troy, entry("Abed Nadir", None, None, 2.hours())];
    h.app.page_appeared(MainWindowSection::History);
    sleep(10).await;
    assert_eq!(page_texts(&h), vec!["Troy Barnes", "Abed Nadir"]);

    let held = h.history.hold_next_entries();
    h.app.page_appeared(MainWindowSection::History);
    eventually("the old read", || held.started()).await;
    h.app.delete_history_entry(id);
    eventually("the page after the delete", || {
        page_texts(&h) == vec!["Abed Nadir"]
    })
    .await;

    held.release();
    sleep(10).await;
    assert_eq!(
        page_texts(&h),
        vec!["Abed Nadir"],
        "the old read is dropped"
    );
    h.app.copy_history_entry(id);
    sleep(10).await;
    assert!(
        lock(&h.text.copied).is_empty(),
        "nothing copies a deleted entry"
    );
}

#[tokio::test(start_paused = true)]
async fn his_27_a_failed_read_older_than_a_newer_one_shows_no_error() {
    let h = Harness::new().await;
    let troy = entry("Troy Barnes", None, None, 1.hours());
    let id = troy.id;
    *lock(&h.history.stored) = vec![troy, entry("Abed Nadir", None, None, 2.hours())];
    h.app.page_appeared(MainWindowSection::History);
    sleep(10).await;

    *lock(&h.history.entries_error) = Some("Greendale's server is down".to_owned());
    let held = h.history.hold_next_entries();
    h.app.page_appeared(MainWindowSection::History);
    eventually("the failing read", || held.started()).await;
    *lock(&h.history.entries_error) = None;
    h.app.delete_history_entry(id);
    eventually("the page after the delete", || {
        page_texts(&h) == vec!["Abed Nadir"]
    })
    .await;

    held.release();
    sleep(10).await;
    let page = history(&h);
    assert_eq!(page.error, None, "the old failure is dropped");
    assert_eq!(page_texts(&h), vec!["Abed Nadir"]);
}

#[tokio::test(start_paused = true)]
async fn his_27_a_failed_page_read_older_than_a_successful_one_shows_no_error() {
    let h = Harness::new().await;
    *lock(&h.history.stored) = vec![entry("Troy Barnes", None, None, 1.hours())];
    *lock(&h.history.entries_error) = Some("Greendale's server is down".to_owned());
    let held = h.history.hold_next_entries();
    h.app.page_appeared(MainWindowSection::History);
    eventually("the failing read", || held.started()).await;

    *lock(&h.history.entries_error) = None;
    h.app.page_appeared(MainWindowSection::History);
    eventually("the newer read", || page_texts(&h) == vec!["Troy Barnes"]).await;

    held.release();
    sleep(10).await;
    let page = history(&h);
    assert_eq!(page.error, None, "the old failure is dropped");
    assert_eq!(page_texts(&h), vec!["Troy Barnes"]);
}

#[tokio::test(start_paused = true)]
async fn his_27_a_page_read_older_than_a_failed_one_keeps_the_error() {
    let h = Harness::new().await;
    *lock(&h.history.stored) = vec![entry("Troy Barnes", None, None, 1.hours())];
    let held = h.history.hold_next_entries();
    h.app.page_appeared(MainWindowSection::History);
    eventually("the old read", || held.started()).await;

    *lock(&h.history.entries_error) = Some("Greendale's server is down".to_owned());
    h.app.page_appeared(MainWindowSection::History);
    eventually("the newer failure", || history(&h).error.is_some()).await;

    held.release();
    sleep(10).await;
    let page = history(&h);
    assert!(!page.retention_enabled);
    assert_eq!(
        page.error.map(|alert| alert.message).as_deref(),
        Some("Greendale's server is down"),
        "the newest read decides"
    );
    assert!(page_texts(&h).is_empty(), "the old entries are dropped");
}

#[tokio::test(start_paused = true)]
async fn reopening_the_menu_hides_recents_after_an_external_opt_out() {
    let h = Harness::unstarted(|_| {});
    *lock(&h.history.stored) = vec![entry("Troy Barnes", None, None, 1.hours())];
    h.app.ui_ready();
    sleep(10).await;
    assert_eq!(menu_texts(&h), ["Troy Barnes"]);

    let held = h.history.hold_next_recent();
    h.app.menu_will_open();
    eventually("the old menu read", || held.started()).await;
    lock(&h.settings.settings).history_enabled = false;
    h.app.menu_will_open();
    eventually("the menu after the opt-out", || menu_texts(&h).is_empty()).await;

    held.release();
    sleep(10).await;
    assert!(menu_texts(&h).is_empty());
}

#[tokio::test(start_paused = true)]
async fn his_10_a_menu_read_older_than_a_delete_does_not_bring_it_back() {
    let h = Harness::unstarted(|_| {});
    let troy = entry("Troy Barnes", None, None, 1.hours());
    let id = troy.id;
    *lock(&h.history.stored) = vec![troy, entry("Abed Nadir", None, None, 2.hours())];
    let held = h.history.hold_next_recent();
    h.app.ui_ready();
    eventually("the old menu read", || held.started()).await;
    h.app.delete_history_entry(id);
    eventually("the menu after the delete", || {
        menu_texts(&h) == vec!["Abed Nadir"]
    })
    .await;

    held.release();
    sleep(10).await;
    assert_eq!(
        menu_texts(&h),
        vec!["Abed Nadir"],
        "the old read is dropped"
    );
}

#[tokio::test(start_paused = true)]
async fn his_10_a_new_dictation_refreshes_a_visible_history_page() {
    let h = Harness::new().await;
    h.app.page_appeared(MainWindowSection::History);
    sleep(10).await;
    let before = h.count(|e| matches!(e, Event::HistoryPageChanged(_)));
    lock(&h.history.stored).push(entry("Cool. Cool cool cool.", None, None, 1.minutes()));
    h.dictate().await;
    assert!(h.count(|e| matches!(e, Event::HistoryPageChanged(_))) > before);
}

// ---------------------------------------------------------------------------
// Getting Started and Hotkey (WIN-4..WIN-7, WIN-16, WIN-17, HOT-8)

#[tokio::test(start_paused = true)]
async fn win_5_checklist_and_download_base_model() {
    let h = Harness::new().await;
    lock(&h.models.downloaded).clear();
    *lock(&h.permissions.microphone) = MicrophonePermission::Denied;
    h.app.page_appeared(MainWindowSection::GettingStarted);
    sleep(10).await;
    let page = h
        .last(|e| match e {
            Event::GettingStartedChanged(page) => Some(*page),
            _ => None,
        })
        .expect("Getting Started");
    assert_eq!(page.ready_line, None);
    let titles: Vec<Option<String>> = page
        .steps
        .iter()
        .map(|s| s.button.as_ref().map(|b| b.title.clone()))
        .collect();
    assert_eq!(
        titles,
        vec![
            Some("Grant Access".to_owned()),
            None,
            Some("Download Base Model".to_owned()),
        ]
    );
    assert_eq!(page.keycaps, vec!["⌥", "Space"]);

    h.app
        .setup_action(onda_domain::setup::SetupAction::DownloadBaseModel);
    h.app
        .setup_action(onda_domain::setup::SetupAction::RequestMicrophone);
    sleep(10).await;
    assert_eq!(h.log.with("download:"), vec!["download:parakeet-tdt-v2"]);
    assert_eq!(
        h.log.with("permissions:open-settings"),
        vec!["permissions:open-settings Microphone"],
        "a denied microphone opens the pane"
    );
}

#[tokio::test(start_paused = true)]
async fn win_5_the_checklist_has_a_row_per_permission_the_platform_has() {
    use onda_domain::setup::SetupStepId::{Accessibility, Microphone, SpeechModel};
    struct Case {
        name: &'static str,
        platform: Platform,
        want_rows: Vec<onda_domain::setup::SetupStepId>,
        want_titles: Vec<&'static str>,
    }
    let cases = [
        Case {
            name: "macOS 26",
            platform: Platform::macos(PrivacyNaming::Accessibility),
            want_rows: vec![Microphone, Accessibility, SpeechModel],
            want_titles: vec!["Microphone", "Accessibility", "Speech Model"],
        },
        Case {
            name: "macOS 27.0-27.2",
            platform: Platform::macos(PrivacyNaming::DeviceControlAndDataAccess),
            want_rows: vec![Microphone, Accessibility, SpeechModel],
            want_titles: vec![
                "Microphone",
                "Device Control and Data Access",
                "Speech Model",
            ],
        },
        Case {
            name: "macOS 27.3+",
            platform: Platform::macos(PrivacyNaming::SystemAndAppProtectionOverride),
            want_rows: vec![Microphone, Accessibility, SpeechModel],
            want_titles: vec![
                "Microphone",
                "System & App Protection Override",
                "Speech Model",
            ],
        },
        Case {
            name: "Linux",
            platform: Platform::linux(),
            want_rows: vec![SpeechModel],
            want_titles: vec!["Speech Model"],
        },
        Case {
            name: "Linux with paste portal",
            platform: Platform::linux_with_paste_permission(),
            want_rows: vec![Accessibility, SpeechModel],
            want_titles: vec!["Paste Access", "Speech Model"],
        },
    ];
    for tc in cases {
        let h = Harness::on_platform(tc.platform, |_| {}).await;
        h.app.page_appeared(MainWindowSection::GettingStarted);
        sleep(10).await;
        let page = h
            .last(|e| match e {
                Event::GettingStartedChanged(page) => Some(*page),
                _ => None,
            })
            .expect("Getting Started");
        let rows: Vec<_> = page.steps.iter().map(|s| s.step).collect();
        assert_eq!(rows, tc.want_rows, "{}", tc.name);
        let titles: Vec<&str> = page.steps.iter().map(|s| s.title.as_str()).collect();
        assert_eq!(titles, tc.want_titles, "{}", tc.name);
        assert_eq!(
            page.ready_line.as_deref(),
            Some("Onda is ready"),
            "{}",
            tc.name
        );
    }
}

#[tokio::test(start_paused = true)]
async fn hot_8_leaving_the_hotkey_page_ends_a_capture() {
    let h = Harness::new().await;
    h.app.page_appeared(MainWindowSection::Hotkey);
    h.app.begin_hotkey_capture();
    sleep(10).await;
    assert!(h.hotkey_view().recording);
    let page = h
        .last(|e| match e {
            Event::HotkeyPageChanged(page) => Some(*page),
            _ => None,
        })
        .expect("Hotkey page");
    assert!(!page.reset.enabled);
    h.app.page_disappeared(MainWindowSection::Hotkey);
    sleep(10).await;
    assert!(!h.hotkey_view().recording);
    assert!(
        !h.hotkey_view().listening,
        "the shell drops its key monitor"
    );
    assert_eq!(
        h.log.with("hotkey:register").last().map(String::as_str),
        Some("hotkey:register ⌥ Space")
    );

    h.app
        .set_activation_mode(onda_domain::types::ActivationMode::Automatic);
    h.app.page_appeared(MainWindowSection::Hotkey);
    sleep(10).await;
    let page = h
        .last(|e| match e {
            Event::HotkeyPageChanged(page) => Some(*page),
            _ => None,
        })
        .expect("Hotkey page");
    assert_eq!(
        page.activation_description,
        "Quick tap toggles recording; holding behaves like push-to-talk."
    );
}

#[tokio::test(start_paused = true)]
async fn his_16_retention_applies_at_launch_and_preloads_the_menu() {
    let h = Harness::unstarted(|_| {});
    *lock(&h.history.stored) = vec![
        entry("Britta's in the study group", None, None, 1.hours()),
        entry("Expired at Greendale", None, None, (31 * 24).hours()),
    ];
    h.app.ui_ready();
    sleep(10).await;
    assert_eq!(*lock(&h.history.ops), vec!["retention Month"]);
    let recent = h.menu().recent_transcripts.expect("recent transcripts");
    let titles: Vec<&str> = recent.items.iter().map(|i| i.title.as_str()).collect();
    assert_eq!(titles, vec!["Britta's in the study group"]);
}

#[tokio::test(start_paused = true)]
async fn cln_25_typing_during_the_load_cancels_it() {
    let h = Harness::with(|s| s.cleanup_enabled = true).await;
    h.app.page_appeared(MainWindowSection::PostProcessing);
    h.app.open_providers_dialog();
    h.app.api_key_edited("sk-or-chang");
    sleep(10).await;
    let key = post_processing(&h)
        .details
        .expect("details")
        .dialog
        .expect("sheet")
        .key
        .expect("key field");
    assert_eq!(key.revision, 0, "the late load never replaces the field");
    assert!(!key.loading);
    assert_eq!(h.count(|e| matches!(e, Event::ActivateApp)), 0);
    h.app.api_key_commit();
    sleep(10).await;
    assert_eq!(h.secrets.stored().as_deref(), Some("sk-or-chang"));
}

#[tokio::test(start_paused = true)]
async fn cln_25_a_failed_reload_blanks_the_field_and_saves_nothing() {
    let h = Harness::with(|s| s.cleanup_enabled = true).await;
    h.app.page_appeared(MainWindowSection::PostProcessing);
    h.app.open_providers_dialog();
    sleep(10).await;
    assert_eq!(
        post_processing(&h)
            .details
            .expect("details")
            .dialog
            .expect("sheet")
            .key
            .expect("key field")
            .text,
        "sk-or-greendale"
    );
    h.app.page_disappeared(MainWindowSection::PostProcessing);

    h.secrets.set(
        onda_domain::cleanup::CleanupProvider::OpenRouter,
        Err("Keychain read failed (OSStatus -25293).".to_owned()),
    );
    h.app.page_appeared(MainWindowSection::PostProcessing);
    h.app.open_providers_dialog();
    sleep(10).await;
    let key = post_processing(&h)
        .details
        .expect("details")
        .dialog
        .expect("sheet")
        .key
        .expect("key field");
    assert_eq!(key.text, "", "the earlier key is never shown again");
    assert_eq!(key.revision, 2, "the field rebinds to the blank text");
    assert!(key.error.is_some());
    h.app.api_key_commit();
    h.app.page_disappeared(MainWindowSection::PostProcessing);
    sleep(10).await;
    assert!(
        h.secrets
            .is_err(onda_domain::cleanup::CleanupProvider::OpenRouter),
        "the stale key is never saved again"
    );
}

#[tokio::test(start_paused = true)]
async fn switching_provider_clears_the_key_field_before_the_new_load_completes() {
    let h = Harness::with(|s| s.cleanup_enabled = true).await;
    h.app.page_appeared(MainWindowSection::PostProcessing);
    h.app.open_providers_dialog();
    sleep(10).await;
    let field = || {
        post_processing(&h)
            .details
            .unwrap()
            .dialog
            .unwrap()
            .key
            .unwrap()
    };
    struct ReleaseOnDrop(Arc<common::Hold>);
    impl Drop for ReleaseOnDrop {
        fn drop(&mut self) {
            self.0.release();
        }
    }
    let old_revision = field().revision;
    let hold = ReleaseOnDrop(h.secrets.hold_save());
    h.app.api_key_edited("key-for-troy");
    h.app
        .select_dialog_provider(onda_domain::cleanup::CleanupProvider::DeepSeek);
    eventually("new key field", || hold.0.started() && field().loading).await;
    let pending = field();
    assert!(pending.text.is_empty());
    assert!(pending.revision > old_revision);

    h.app
        .select_dialog_provider(onda_domain::cleanup::CleanupProvider::OpenRouter);
    h.app.close_providers_dialog();
    eventually("closed provider sheet", || {
        post_processing(&h).details.unwrap().dialog.is_none()
    })
    .await;
    drop(hold);
    sleep(10).await;
    h.app.api_key_commit();
    sleep(10).await;
    assert_eq!(h.secrets.stored().as_deref(), Some("key-for-troy"));
}

#[tokio::test(start_paused = true)]
async fn cln_25_a_reload_waits_for_the_save_in_flight() {
    let h = Harness::with(|s| s.cleanup_enabled = true).await;
    h.app.page_appeared(MainWindowSection::PostProcessing);
    h.app.open_providers_dialog();
    sleep(10).await;
    let hold = h.secrets.hold_save();
    h.app.api_key_edited("  sk-or-dean-pelton  ");
    h.app.page_disappeared(MainWindowSection::PostProcessing);
    common::eventually("the save", || hold.started()).await;

    // a quick revisit: the load queues behind the save (the paused clock
    // cannot advance while the save blocks, so poll in real time)
    h.app.page_appeared(MainWindowSection::PostProcessing);
    h.app.open_providers_dialog();
    common::eventually("the revisit", || {
        post_processing(&h)
            .details
            .and_then(|details| details.dialog)
            .is_some_and(|dialog| dialog.key.is_some_and(|key| key.loading))
    })
    .await;
    hold.release();
    sleep(10).await;
    let key = post_processing(&h)
        .details
        .expect("details")
        .dialog
        .expect("sheet")
        .key
        .expect("key field");
    assert_eq!(key.text, "sk-or-dean-pelton", "never the older key");
    assert!(!key.loading);
    assert_eq!(h.secrets.stored().as_deref(), Some("sk-or-dean-pelton"));
}

#[tokio::test(start_paused = true)]
async fn cln_24_a_save_shows_the_trimmed_value() {
    let h = Harness::with(|s| s.cleanup_enabled = true).await;
    h.app.page_appeared(MainWindowSection::PostProcessing);
    h.app.open_providers_dialog();
    sleep(10).await;
    h.app.api_key_edited("  sk-or-annie  ");
    h.app.api_key_commit();
    sleep(10).await;
    let key = post_processing(&h)
        .details
        .expect("details")
        .dialog
        .expect("sheet")
        .key
        .expect("key field");
    assert_eq!(key.text, "sk-or-annie");
    assert_eq!(key.revision, 2);
}

#[tokio::test(start_paused = true)]
async fn cln_25_the_key_loads_only_while_the_sheet_shows() {
    let h = Harness::new().await;
    h.app.page_appeared(MainWindowSection::PostProcessing);
    h.app.open_providers_dialog();
    sleep(10).await;
    assert!(post_processing(&h).details.is_none(), "cleanup is off");
    assert_eq!(
        h.count(|e| matches!(e, Event::ActivateApp)),
        0,
        "no sheet, no keychain read, nothing pulled forward"
    );

    // turning it on shows the page, not the key field
    h.app.set_cleanup_enabled(true);
    sleep(10).await;
    let details = post_processing(&h).details.expect("details");
    assert_eq!(details.dialog, None);
    assert_eq!(h.count(|e| matches!(e, Event::ActivateApp)), 0);

    // opening the sheet loads the key
    h.app.open_providers_dialog();
    sleep(10).await;
    let key = post_processing(&h)
        .details
        .expect("details")
        .dialog
        .expect("sheet")
        .key
        .expect("key field");
    assert_eq!(key.text, "sk-or-greendale");
    assert_eq!(h.count(|e| matches!(e, Event::ActivateApp)), 1);

    // "Done" saves what was typed and closes the sheet
    h.app.api_key_edited("sk-or-shirley");
    h.app.close_providers_dialog();
    sleep(10).await;
    assert_eq!(h.secrets.stored().as_deref(), Some("sk-or-shirley"));
    assert_eq!(post_processing(&h).details.expect("details").dialog, None);

    // every keychain call names the provider whose key it is
    let openrouter = onda_domain::cleanup::CleanupProvider::OpenRouter;
    assert_eq!(
        *lock(&h.secrets.calls),
        [("read", openrouter), ("save", openrouter)]
    );

    // turning cleanup off closes the sheet and abandons a load in flight
    h.app.open_providers_dialog();
    h.app.set_cleanup_enabled(false);
    sleep(10).await;
    assert_eq!(h.count(|e| matches!(e, Event::ActivateApp)), 1);

    // leaving the page closes the sheet and saves
    h.app.set_cleanup_enabled(true);
    h.app.open_providers_dialog();
    sleep(10).await;
    h.app.api_key_edited("sk-or-pierce");
    h.app.page_disappeared(MainWindowSection::PostProcessing);
    sleep(10).await;
    assert_eq!(h.secrets.stored().as_deref(), Some("sk-or-pierce"));
    h.app.page_appeared(MainWindowSection::PostProcessing);
    sleep(10).await;
    assert_eq!(post_processing(&h).details.expect("details").dialog, None);
}

#[tokio::test(start_paused = true)]
async fn unknown_provider_delivers_raw_until_a_model_is_chosen() {
    let h = Harness::with(|s| {
        s.cleanup_enabled = true;
        s.cleanup_provider = None;
    })
    .await;
    h.dictate().await;
    h.app.page_appeared(MainWindowSection::PostProcessing);
    h.app.test_cleanup();
    sleep(10).await;
    assert_eq!(h.typed(), ["hello world"]);
    assert!(lock(&h.secrets.calls).is_empty());
    assert_eq!(h.cleanup.calls(), 0);
    let details = post_processing(&h).details.expect("enabled");
    assert!(!details.test_button.enabled);
    assert_eq!(details.model_name, "Choose a model");

    let provider = onda_domain::cleanup::CleanupProvider::OpenRouter;
    h.app.open_providers_dialog();
    h.app
        .select_cleanup_model(provider, provider.default_model().slug.as_ref());
    sleep(10).await;
    h.dictate().await;
    assert_eq!(h.cleanup.calls(), 1);
}

#[tokio::test(start_paused = true)]
async fn the_model_sheet_picks_the_model_in_one_click() {
    use onda_domain::cleanup::{CleanupError, CleanupModel, CleanupProvider};

    let openrouter = CleanupProvider::OpenRouter;
    let in_use = |h: &Harness| {
        let settings = lock(&h.settings.settings);
        (
            settings.cleanup_provider.expect("selected provider"),
            settings.cleanup_model.slug.clone().into_owned(),
        )
    };
    let sheet = |h: &Harness| {
        post_processing(h)
            .details
            .expect("details")
            .dialog
            .expect("sheet")
    };
    let h = Harness::with(|s| s.cleanup_enabled = true).await;
    *lock(&h.cleanup.listed) = Some(Err(CleanupError::Transport("offline".to_owned())));
    h.app.page_appeared(MainWindowSection::PostProcessing);
    h.app.open_providers_dialog();
    sleep(10).await;
    assert_eq!(
        h.cleanup.list_calls.load(Ordering::SeqCst),
        1,
        "page and sheet share one listing"
    );
    let dialog = sheet(&h);
    assert_eq!(
        dialog.models_notice,
        Some(ModelsNotice::Failed {
            text: "Couldn't load OpenRouter models: OpenRouter request failed: offline".to_owned()
        })
    );
    assert_eq!(
        dialog.selected_model.as_deref(),
        Some("~openai/gpt-luna-latest")
    );

    // refreshing replaces the error with the list
    *lock(&h.cleanup.listed) = Some(Ok(vec![
        CleanupModel::listed("openai/gpt-4o", "OpenAI: GPT-4o"),
        CleanupModel::listed("x-ai/grok", "xAI: Grok"),
    ]));
    h.app.refresh_cleanup_models();
    sleep(10).await;
    let dialog = sheet(&h);
    assert_eq!(dialog.models_notice, None);
    let titles: Vec<&str> = dialog
        .model_groups
        .iter()
        .map(|g| g.title.as_str())
        .collect();
    assert_eq!(titles, ["Recommended", "All models"]);

    // clicking a listed model uses it at once
    h.app.select_cleanup_model(openrouter, "openai/gpt-4o");
    sleep(1).await;
    assert_eq!(in_use(&h), (openrouter, "openai/gpt-4o".to_owned()));
    assert_eq!(sheet(&h).selected_model.as_deref(), Some("openai/gpt-4o"));
    let details = post_processing(&h).details.expect("details");
    assert_eq!(details.provider_name, "OpenRouter");
    assert_eq!(details.model_name, "OpenAI: GPT-4o");

    // a typed ID is trimmed and used; a blank one is ignored
    h.app
        .select_cleanup_model(openrouter, "  greendale/human-being ");
    h.app.select_cleanup_model(openrouter, "   ");
    sleep(1).await;
    assert_eq!(in_use(&h), (openrouter, "greendale/human-being".to_owned()));
    let dialog = sheet(&h);
    assert_eq!(dialog.model_groups[1].title, "Custom");
    assert_eq!(
        post_processing(&h).details.expect("details").model_name,
        "greendale/human-being"
    );

    // "Done" closes the sheet; the choice stays
    h.app.close_providers_dialog();
    sleep(1).await;
    assert_eq!(post_processing(&h).details.expect("details").dialog, None);
    assert_eq!(in_use(&h), (openrouter, "greendale/human-being".to_owned()));

    // the list is fetched once; showing the page again reuses it
    h.app.page_disappeared(MainWindowSection::PostProcessing);
    h.app.page_appeared(MainWindowSection::PostProcessing);
    h.app.open_providers_dialog();
    sleep(10).await;
    assert_eq!(h.cleanup.list_calls.load(Ordering::SeqCst), 2);
}

#[tokio::test(start_paused = true)]
async fn keyed_providers_list_models_only_with_their_key() {
    use onda_domain::cleanup::{CleanupModel, CleanupProvider};

    for provider in [CleanupProvider::Fireworks, CleanupProvider::DeepSeek] {
        let sheet = |h: &Harness| {
            post_processing(h)
                .details
                .expect("details")
                .dialog
                .expect("sheet")
        };
        let h = Harness::with(|s| {
            s.cleanup_enabled = true;
            s.cleanup_provider = Some(provider);
            s.cleanup_model = provider.default_model().clone();
        })
        .await;
        *lock(&h.cleanup.listed) = Some(Ok(vec![CleanupModel::listed(
            "greendale-model",
            "Greendale Model",
        )]));

        h.app.page_appeared(MainWindowSection::PostProcessing);
        sleep(10).await;
        let details = post_processing(&h).details.expect("details");
        assert_eq!(details.provider_name, provider.display_name());
        assert_eq!(details.model_name, provider.default_model().display_name);
        assert!(lock(&h.secrets.calls).is_empty(), "no keychain read");
        assert_eq!(h.cleanup.list_calls.load(Ordering::SeqCst), 0);

        h.app.open_providers_dialog();
        sleep(10).await;
        assert_eq!(
            *lock(&h.cleanup.list_requests),
            [(provider, Some("sk-or-greendale".to_owned()))]
        );
        let dialog = sheet(&h);
        assert_eq!(
            dialog.key.map(|key| key.placeholder).as_deref(),
            Some(format!("{} API key", provider.display_name()).as_str())
        );
        assert_eq!(
            dialog.model_groups.last().map(|g| g.title.as_str()),
            Some("All models")
        );
        assert!(
            lock(&h.secrets.calls).iter().all(|(_, p)| *p == provider),
            "every keychain call is for {provider:?}"
        );

        h.app.api_key_edited("sk-annie-edison");
        h.app.api_key_commit();
        sleep(10).await;
        assert_eq!(
            lock(&h.cleanup.list_requests).last(),
            Some(&(provider, Some("sk-annie-edison".to_owned())))
        );

        h.app.api_key_edited("");
        h.app.api_key_commit();
        sleep(10).await;
        assert_eq!(
            sheet(&h).models_notice,
            Some(ModelsNotice::NeedsKey {
                text: format!(
                    "Enter your {} API key to see its models.",
                    provider.display_name()
                )
            })
        );
    }
}

#[tokio::test(start_paused = true)]
async fn picking_another_providers_model_switches_the_provider() {
    use onda_domain::cleanup::CleanupProvider;

    let h = Harness::with(|s| s.cleanup_enabled = true).await;
    h.app.page_appeared(MainWindowSection::PostProcessing);
    h.app.open_providers_dialog();
    sleep(10).await;
    h.app.select_dialog_provider(CleanupProvider::Fireworks);
    sleep(10).await;
    let dialog = post_processing(&h)
        .details
        .expect("details")
        .dialog
        .expect("sheet");
    assert_eq!(dialog.selected_provider, "fireworks");
    assert_eq!(dialog.selected_model, None, "OpenRouter is still in use");
    assert_eq!(dialog.in_use_provider, "OpenRouter");
    assert_eq!(dialog.in_use_model, "GPT Luna (latest)");

    h.app.select_cleanup_model(
        CleanupProvider::Fireworks,
        "accounts/fireworks/models/deepseek-v4p1-flash",
    );
    sleep(1).await;
    let settings = lock(&h.settings.settings).clone();
    assert_eq!(settings.cleanup_provider, Some(CleanupProvider::Fireworks));
    assert_eq!(
        settings.cleanup_model.slug,
        "accounts/fireworks/models/deepseek-v4p1-flash"
    );
    let details = post_processing(&h).details.expect("details");
    assert_eq!(details.provider_name, "Fireworks AI");
    assert_eq!(details.model_name, "DeepSeek V4.1 Flash");
}

#[tokio::test(start_paused = true)]
async fn apple_intelligence_shows_only_where_it_can_run() {
    use onda_domain::cleanup::{CleanupProvider, OnDeviceStatus};

    let apple = CleanupProvider::AppleIntelligence;
    let sheet = |h: &Harness| {
        post_processing(h)
            .details
            .expect("details")
            .dialog
            .expect("sheet")
    };
    let sidebar =
        |h: &Harness| -> Vec<String> { sheet(h).providers.into_iter().map(|p| p.id).collect() };

    // a Mac that cannot run it never lists it
    let h = Harness::with(|s| s.cleanup_enabled = true).await;
    h.app.page_appeared(MainWindowSection::PostProcessing);
    h.app.open_providers_dialog();
    sleep(10).await;
    assert_eq!(
        sidebar(&h),
        ["local", "openrouter", "fireworks", "deepseek"]
    );

    // turned off: listed, with the way to turn it on, and no key field
    *lock(&h.cleanup.on_device) = Some(OnDeviceStatus::NotEnabled);
    h.app.select_dialog_provider(apple);
    sleep(10).await;
    assert_eq!(
        sidebar(&h),
        [
            "local",
            "openrouter",
            "fireworks",
            "deepseek",
            "apple-intelligence"
        ]
    );
    let dialog = sheet(&h);
    assert_eq!(dialog.key, None);
    assert_eq!(dialog.refresh_models, None);
    assert_eq!(
        dialog.status_message.as_deref(),
        Some("Turn on Apple Intelligence in System Settings to use it for post-processing.")
    );
    assert_eq!(
        h.cleanup.list_calls.load(Ordering::SeqCst),
        1,
        "only OpenRouter's"
    );

    // picking its model makes it the provider in use
    h.app.select_cleanup_model(apple, "on-device");
    sleep(1).await;
    let details = post_processing(&h).details.expect("details");
    assert_eq!(details.provider_name, "Apple Intelligence");
    assert_eq!(details.model_name, "On-Device Model");
    assert_eq!(sheet(&h).selected_model.as_deref(), Some("on-device"));

    // the test says why it cannot run, and reads no key
    h.app.close_providers_dialog();
    let reads = lock(&h.secrets.calls).len();
    h.app.test_cleanup();
    sleep(10).await;
    let error = post_processing(&h)
        .details
        .expect("details")
        .test_error
        .expect("an alert");
    assert_eq!(
        error.message,
        "Turn on Apple Intelligence in System Settings to use it for post-processing."
    );
    assert_eq!(lock(&h.secrets.calls).len(), reads, "no keychain read");
    assert_eq!(h.cleanup.calls(), 0);
}

#[tokio::test(start_paused = true)]
async fn cln_25_quitting_saves_the_typed_key() {
    let h = Harness::with(|s| s.cleanup_enabled = true).await;
    h.app.page_appeared(MainWindowSection::PostProcessing);
    h.app.open_providers_dialog();
    sleep(10).await;
    h.app.api_key_edited("sk-or-ben-chang");
    let secrets = h.secrets.clone();
    h.app.shutdown_async().await;
    assert_eq!(secrets.stored().as_deref(), Some("sk-or-ben-chang"));
}

#[tokio::test(start_paused = true)]
async fn his_10_his_16_retention_on_page_appear_refreshes_the_menu() {
    let h = Harness::new().await;
    *lock(&h.history.stored) = vec![
        entry("Britta's in the study group", None, None, 1.hours()),
        entry("Expired at Greendale", None, None, (31 * 24).hours()),
    ];
    h.clear_events();
    let ops_before = lock(&h.history.ops).len();
    let reads_before = h.history.entries_reads.load(Ordering::SeqCst);
    h.app.page_appeared(MainWindowSection::History);
    sleep(10).await;
    assert_eq!(
        lock(&h.history.ops)[ops_before..],
        ["retention Month".to_owned()],
        "the page applies retention as it appears (HIS-16)"
    );
    assert_eq!(
        h.history.entries_reads.load(Ordering::SeqCst) - reads_before,
        1,
        "retention refresh reuses the post-retention entries read without a second read"
    );
    assert_eq!(h.count(|e| matches!(e, Event::HistoryChanged)), 1);
    let HistoryContent::Sections { sections } = history(&h).content else {
        panic!("expected history list on page appear");
    };
    assert_eq!(sections.len(), 1);
    assert_eq!(
        sections[0].rows[0].transcript.as_deref(),
        Some("Britta's in the study group")
    );
    let recent = h.menu().recent_transcripts.expect("recent transcripts");
    let titles: Vec<&str> = recent.items.iter().map(|i| i.title.as_str()).collect();
    assert_eq!(titles, vec!["Britta's in the study group"]);

    h.app.page_disappeared(MainWindowSection::History);
    h.clear_events();
    h.app.page_appeared(MainWindowSection::History);
    sleep(10).await;
    assert_eq!(
        h.count(|e| matches!(e, Event::HistoryChanged)),
        0,
        "nothing expired"
    );
}

#[tokio::test(start_paused = true)]
async fn his_10_retention_at_launch_announces_what_expired() {
    struct Case {
        name: &'static str,
        oldest: jiff::Span,
        want: usize,
    }
    let cases = [
        Case {
            name: "an entry expired",
            oldest: (31 * 24).hours(),
            want: 1,
        },
        Case {
            name: "nothing expired",
            oldest: 2.hours(),
            want: 0,
        },
    ];
    for tc in cases {
        let h = Harness::unstarted(|_| {});
        *lock(&h.history.stored) = vec![
            entry("Britta's in the study group", None, None, 1.hours()),
            entry("Pierce at Greendale", None, None, tc.oldest),
        ];
        h.app.ui_ready();
        sleep(10).await;
        assert_eq!(
            h.count(|e| matches!(e, Event::HistoryChanged)),
            tc.want,
            "{}",
            tc.name
        );
        assert!(h.menu().recent_transcripts.is_some(), "{}", tc.name);
    }
}

#[tokio::test(start_paused = true)]
async fn his_28_recent_items_carry_the_time_and_known_app() {
    let h = Harness::unstarted(|_| {});
    let slack = entry(
        "Troy and Abed in the morning",
        None,
        Some("Slack"),
        1.minutes(),
    );
    let unknown = entry("Cool. Cool cool cool.", None, None, 2.minutes());
    let want_times = [slack.timestamp, unknown.timestamp];
    *lock(&h.history.stored) = vec![slack, unknown];
    h.app.ui_ready();
    sleep(10).await;
    let recent = h.menu().recent_transcripts.expect("recent transcripts");
    let got: Vec<(Timestamp, Option<&str>)> = recent
        .items
        .iter()
        .map(|item| (item.time, item.app_name.as_deref()))
        .collect();
    assert_eq!(
        got,
        vec![(want_times[0], Some("Slack")), (want_times[1], None)],
        "the shell formats the date; the app is omitted when unknown"
    );
}

#[tokio::test(start_paused = true)]
async fn cln_25_rapid_revert_duplicate_save_and_error_retry() {
    use onda_domain::cleanup::CleanupProvider;

    let h = Harness::with(|s| s.cleanup_enabled = true).await;
    h.app.page_appeared(MainWindowSection::PostProcessing);
    h.app.open_providers_dialog();
    sleep(10).await;

    let hold = h.secrets.hold_save();
    h.app.api_key_edited("sk-temp-abed");
    h.app.api_key_commit();
    eventually("first save blocked", || hold.started()).await;

    h.app.api_key_edited("sk-or-greendale");
    h.app.api_key_commit();
    h.app.api_key_commit();
    hold.release();
    sleep(10).await;

    assert_eq!(h.secrets.stored().as_deref(), Some("sk-or-greendale"));
    let saves: Vec<_> = lock(&h.secrets.calls)
        .iter()
        .filter(|(op, provider)| *op == "save" && *provider == CleanupProvider::OpenRouter)
        .copied()
        .collect();
    assert_eq!(
        saves.len(),
        2,
        "revert must save and duplicate commit must skip"
    );

    *lock(&h.secrets.fail_save) = Some("keychain write refused".to_owned());
    h.app.api_key_edited("sk-retry-britta");
    h.app.api_key_commit();
    sleep(10).await;
    let key = post_processing(&h)
        .details
        .expect("details")
        .dialog
        .expect("sheet")
        .key
        .expect("key field");
    assert_eq!(key.error.as_deref(), Some("keychain write refused"));
    assert_eq!(h.secrets.stored().as_deref(), Some("sk-or-greendale"));

    h.app.api_key_commit();
    sleep(10).await;
    let key = post_processing(&h)
        .details
        .expect("details")
        .dialog
        .expect("sheet")
        .key
        .expect("key field");
    assert_eq!(key.error, None);
    assert_eq!(h.secrets.stored().as_deref(), Some("sk-retry-britta"));
}

#[tokio::test(start_paused = true)]
async fn cln_25_switching_to_apple_intelligence_clears_key_field() {
    use onda_domain::cleanup::{CleanupProvider, OnDeviceStatus};

    let h = Harness::with(|s| s.cleanup_enabled = true).await;
    *lock(&h.cleanup.on_device) = Some(OnDeviceStatus::Available);
    h.app.page_appeared(MainWindowSection::PostProcessing);
    h.app.open_providers_dialog();
    sleep(10).await;

    h.app.api_key_edited("sk-unfinished-troy");
    h.app
        .select_dialog_provider(CleanupProvider::AppleIntelligence);
    sleep(10).await;
    let dialog = post_processing(&h)
        .details
        .expect("details")
        .dialog
        .expect("sheet");
    assert_eq!(dialog.key, None);

    h.app.api_key_edited("sk-leak-pierce");
    h.app.close_providers_dialog();
    sleep(10).await;
    assert_eq!(
        h.secrets.stored_for(CleanupProvider::AppleIntelligence),
        None
    );
    assert!(
        !lock(&h.secrets.calls)
            .iter()
            .any(|(_, p)| *p == CleanupProvider::AppleIntelligence)
    );
    assert_eq!(h.secrets.stored().as_deref(), Some("sk-unfinished-troy"));

    h.app.open_providers_dialog();
    sleep(10).await;
    h.app.select_dialog_provider(CleanupProvider::OpenRouter);
    sleep(10).await;
    let key = post_processing(&h)
        .details
        .expect("details")
        .dialog
        .expect("sheet")
        .key
        .expect("key field");
    assert_eq!(key.text, "sk-unfinished-troy");
}

#[tokio::test(start_paused = true)]
async fn cleanup_disabled_mid_session_skips_keychain_and_refining() {
    let h = Harness::with(|s| s.cleanup_enabled = true).await;
    lock(&h.secrets.calls).clear();
    h.cleanup.respond(vec![Ok("Hello world.".to_owned())]);
    h.press();
    sleep(500).await;
    assert!(h.audio.is_open());

    h.app.set_cleanup_enabled(false);
    h.release();
    sleep(1_000).await;

    assert_eq!(h.typed(), ["hello world"]);
    assert!(
        lock(&h.secrets.calls).is_empty(),
        "no keychain read when disabled"
    );
    assert_eq!(h.cleanup.calls(), 0);
    assert!(!h.processing_labels().contains(&"Refining..."));
}

#[tokio::test(start_paused = true)]
async fn app_1_onboarding_switch_during_download_wait_loads_chosen_model() {
    let h = Harness::unstarted(first_run);
    *lock(&h.models.downloaded) = vec![ULTRA];
    h.app.ui_ready();
    sleep(800).await;

    h.app.onboarding_continue();
    sleep(1).await;
    h.app.onboarding_select_language(en());
    sleep(1).await;
    h.app.onboarding_continue();
    h.app
        .download_event(download(V2, DownloadUpdateKind::Started));
    sleep(1).await;
    for _ in 0..2 {
        h.app.onboarding_continue();
        sleep(1).await;
    }
    assert_eq!(onboarding(&h).step, OnboardingStep::Ready);
    assert_eq!(h.tray().icon, TrayIcon::ProgressRing { progress: 0.0 });

    for _ in 0..3 {
        h.app.onboarding_back();
        sleep(1).await;
    }
    assert_eq!(onboarding(&h).step, OnboardingStep::Language);
    h.app.onboarding_select_language(language("es"));
    sleep(1).await;
    for _ in 0..3 {
        h.app.onboarding_continue();
        sleep(1).await;
    }
    assert_eq!(onboarding(&h).step, OnboardingStep::Ready);
    h.app.onboarding_continue();
    sleep(10).await;

    lock(&h.models.downloaded).push(V2);
    h.app
        .download_event(download(V2, DownloadUpdateKind::Finished));
    sleep(10).await;
    assert_eq!(h.tray().icon, TrayIcon::Ready);
    assert!(h.script.calls().contains(&EngineCall::Load(ULTRA)));
}

#[tokio::test(start_paused = true)]
async fn app_2_switching_back_to_resident_model_after_failed_download_restores_ready() {
    let h = Harness::unstarted(|s| {
        s.selected_model = UNIFIED;
        s.stored_model = UNIFIED.as_str().to_owned();
    });
    *lock(&h.models.downloaded) = vec![UNIFIED];
    h.app.ui_ready();
    sleep(10).await;
    assert_eq!(h.tray().icon, TrayIcon::Ready);
    assert_eq!(h.script.calls(), vec![EngineCall::Load(UNIFIED)]);

    h.app.run_setup_again();
    sleep(1).await;
    h.app.onboarding_continue();
    sleep(1).await;
    h.app.onboarding_select_language(language("es"));
    sleep(1).await;
    h.app.onboarding_continue();
    h.app
        .download_event(download(ULTRA, DownloadUpdateKind::Started));
    sleep(1).await;
    for _ in 0..2 {
        h.app.onboarding_continue();
        sleep(1).await;
    }
    assert_eq!(onboarding(&h).step, OnboardingStep::Ready);

    h.app.download_event(download(
        ULTRA,
        DownloadUpdateKind::Failed {
            error: "network error".to_owned(),
        },
    ));
    sleep(1).await;
    assert_eq!(h.tray().icon, TrayIcon::Warning);
    assert!(
        matches!(onboarding(&h).content, OnboardingContent::ModelUnavailable { title } if title.contains("retry"))
    );

    for _ in 0..3 {
        h.app.onboarding_back();
        sleep(1).await;
    }
    assert_eq!(onboarding(&h).step, OnboardingStep::Language);
    h.app.onboarding_select_language(en());
    sleep(1).await;
    h.app.onboarding_continue();
    sleep(1).await;
    assert_eq!(onboarding(&h).step, OnboardingStep::Permissions);
    sleep(1).await;
    for _ in 0..2 {
        h.app.onboarding_continue();
        sleep(1).await;
    }
    h.app.onboarding_continue();
    sleep(10).await;
    assert_eq!(h.tray().icon, TrayIcon::Ready);
}

#[tokio::test(start_paused = true)]
async fn app_4_shutdown_flushes_already_queued_api_key_save() {
    let h = Harness::with(|s| s.cleanup_enabled = true).await;
    h.app.page_appeared(MainWindowSection::PostProcessing);
    h.app.open_providers_dialog();
    sleep(10).await;

    let hold = common::Hold::new();
    *lock(&h.secrets.hold) = Some(hold.clone());
    h.app.api_key_edited("sk-or-troy-barnes");
    h.app.close_providers_dialog();
    eventually("save queued and blocked", || hold.started()).await;

    let shutdown = h.app.shutdown_async();
    tokio::pin!(shutdown);
    let wait_real_time = async {
        for _ in 0..20 {
            tokio::task::yield_now().await;
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    };
    tokio::select! {
        _ = &mut shutdown => panic!("shutdown must wait for queued key_queue save"),
        _ = wait_real_time => {}
    }
    hold.release();
    shutdown.await;
    assert_eq!(h.secrets.stored().as_deref(), Some("sk-or-troy-barnes"));
}

#[tokio::test(start_paused = true)]
async fn app_5_and_app_6_dialog_close_clears_secret_and_disable_cancels_test() {
    let h = Harness::with(|s| s.cleanup_enabled = true).await;
    h.app.page_appeared(MainWindowSection::PostProcessing);
    h.app.open_providers_dialog();
    sleep(10).await;
    h.app.close_providers_dialog();
    h.app.api_key_edited("");
    h.app.page_disappeared(MainWindowSection::PostProcessing);
    sleep(10).await;
    assert_eq!(h.secrets.stored().as_deref(), Some("sk-or-greendale"));

    h.app.page_appeared(MainWindowSection::PostProcessing);
    let hold = Arc::new(tokio::sync::Notify::new());
    *lock(&h.cleanup.hold) = Some(hold.clone());
    h.cleanup.respond(vec![Ok("clean".to_owned())]);
    h.app.test_cleanup();
    sleep(1).await;
    h.app.set_cleanup_enabled(false);
    hold.notify_one();
    sleep(10).await;
    h.app.set_cleanup_enabled(true);
    sleep(1).await;
    assert_eq!(
        post_processing(&h).details.expect("details").test_error,
        None
    );
}

#[tokio::test(start_paused = true)]
async fn app_11_disabling_history_cancels_pending_retention_dialog() {
    let h = Harness::new().await;
    *lock(&h.history.stored) = vec![entry("Troy Barnes", None, None, 240.hours())];
    h.app.page_appeared(MainWindowSection::History);
    sleep(10).await;

    h.app.set_history_retention(HistoryRetention::Week);
    sleep(1).await;
    assert!(history(&h).dialog.is_some());

    h.app.set_history_enabled(false);
    sleep(1).await;
    assert!(history(&h).dialog.is_none());
    h.app.confirm_history_dialog();
    sleep(10).await;
    assert_eq!(
        lock(&h.settings.settings).history_retention,
        HistoryRetention::Month
    );
}

#[tokio::test(start_paused = true)]
async fn linux_paste_portal_onboarding_and_getting_started_request_in_place() {
    use onda_app::views::OnboardingContent;
    use onda_domain::onboarding::{OnboardingFlags, OnboardingStep};
    use onda_domain::setup::{PermissionFix, SetupAction, SetupStepId, SetupStepStatus};

    let h = Harness::build_on(None, Platform::linux_with_paste_permission(), |s| {
        s.onboarding = OnboardingFlags::default();
    });
    *lock(&h.models.downloaded) = vec![V2];
    h.permissions
        .accessibility
        .store(false, std::sync::atomic::Ordering::SeqCst);
    h.app.ui_ready();
    sleep(800).await;

    h.app.onboarding_continue();
    sleep(10).await;
    h.app.onboarding_select_language(en());
    sleep(10).await;
    h.app.onboarding_continue();
    sleep(10).await;
    h.app.onboarding_continue();
    sleep(10).await;
    let view = onboarding(&h);
    assert_eq!(view.step, OnboardingStep::Permissions);
    assert!(!view.primary_enabled);
    assert_eq!(
        view.hint.as_deref(),
        Some("Allow paste access or choose clipboard output")
    );
    let OnboardingContent::Permissions {
        typing_access,
        clipboard_link,
        ..
    } = view.content
    else {
        panic!("expected Permissions step");
    };
    assert_eq!(typing_access.title, "Paste Access");
    assert!(!typing_access.granted);
    assert_eq!(
        typing_access
            .button
            .as_ref()
            .map(|b| (b.title.as_str(), b.fix)),
        Some(("Allow", PermissionFix::RequestTypingAccess))
    );
    assert_eq!(clipboard_link.as_deref(), Some("Use the clipboard instead"));

    // Blocked while Paste Access is missing.
    h.app.onboarding_continue();
    sleep(1).await;
    assert_eq!(onboarding(&h).step, OnboardingStep::Permissions);

    // Hold the prompt while a concurrent permission refresh runs so we verify
    // that the post-prompt grant is not dropped as stale.
    struct ReleaseOnDrop(Arc<common::Hold>);
    impl Drop for ReleaseOnDrop {
        fn drop(&mut self) {
            self.0.release();
        }
    }
    let hold = common::Hold::new();
    let release = ReleaseOnDrop(hold.clone());
    *lock(&h.permissions.hold_request) = Some(hold.clone());
    h.app.fix_permission(PermissionFix::RequestTypingAccess);
    common::eventually("paste access prompt started", || hold.started()).await;
    let reads_before = h
        .permissions
        .trust_reads
        .load(std::sync::atomic::Ordering::SeqCst);
    h.app.app_became_active();
    common::eventually("concurrent permission refresh ran", || {
        h.permissions
            .trust_reads
            .load(std::sync::atomic::Ordering::SeqCst)
            > reads_before
    })
    .await;
    drop(release);
    common::eventually("paste access granted", || onboarding(&h).primary_enabled).await;

    assert_eq!(
        h.log.with("permissions:request-typing-access").len(),
        1,
        "RequestTypingAccess invokes Permissions::request_typing_access"
    );
    let view = onboarding(&h);
    assert!(view.primary_enabled);
    assert_eq!(view.hint, None);
    let OnboardingContent::Permissions {
        typing_access,
        clipboard_link,
        ..
    } = view.content
    else {
        panic!("expected Permissions step");
    };
    assert!(typing_access.granted);
    assert_eq!(typing_access.button, None);
    assert_eq!(clipboard_link, None);

    h.app.onboarding_continue();
    sleep(10).await;
    assert_eq!(onboarding(&h).step, OnboardingStep::Hotkey);
    h.app.onboarding_continue();
    sleep(10).await;
    assert_eq!(onboarding(&h).step, OnboardingStep::Ready);

    // Also verify Getting Started SetupAction::RequestTypingAccess.
    h.permissions
        .accessibility
        .store(false, std::sync::atomic::Ordering::SeqCst);
    h.app.page_appeared(MainWindowSection::GettingStarted);
    sleep(10).await;
    let getting_started = || {
        h.last(|e| match e {
            Event::GettingStartedChanged(page) => Some(*page),
            _ => None,
        })
        .expect("Getting Started")
    };
    let page = getting_started();
    let paste_row = page
        .steps
        .iter()
        .find(|s| s.step == SetupStepId::Accessibility)
        .expect("Paste Access checklist row");
    assert_eq!(paste_row.status, SetupStepStatus::NeedsAction);
    assert_eq!(
        paste_row
            .button
            .as_ref()
            .map(|b| (b.title.as_str(), b.action)),
        Some(("Allow", SetupAction::RequestTypingAccess))
    );

    h.app.setup_action(SetupAction::RequestTypingAccess);
    common::eventually("setup action requested typing access", || {
        h.log.with("permissions:request-typing-access").len() == 2
    })
    .await;
    common::eventually("setup checklist marked Paste Access complete", || {
        getting_started()
            .steps
            .iter()
            .any(|s| s.step == SetupStepId::Accessibility && s.status == SetupStepStatus::Complete)
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn onb_6_macos_27_3_settings_guide_omits_drag_and_names_global_toggle() {
    let h = Harness::build_on(
        None,
        Platform::macos(PrivacyNaming::SystemAndAppProtectionOverride),
        |s| {
            s.onboarding = OnboardingFlags::default();
        },
    );
    *lock(&h.models.downloaded) = vec![V2];
    h.permissions
        .accessibility
        .store(false, std::sync::atomic::Ordering::SeqCst);
    h.app.ui_ready();
    sleep(800).await;
    // Welcome -> Language -> Permissions
    h.app.onboarding_continue();
    sleep(10).await;
    h.app.onboarding_select_language(en());
    sleep(10).await;
    h.app.onboarding_continue();
    sleep(10).await;
    let view = onboarding(&h);
    assert_eq!(view.step, OnboardingStep::Permissions);
    assert_eq!(
        view.hint.as_deref(),
        Some("Enable System & App Protection Override or choose clipboard output")
    );
    let OnboardingContent::Permissions { typing_access, .. } = view.content else {
        panic!("expected Permissions step");
    };
    let button = typing_access.button.expect("Open Settings button");
    assert_eq!(button.fix, PermissionFix::OpenAccessibilitySettings);
    let guide = button.guide.expect("settings guide");
    assert!(!guide.accepts_dropped_app);
    assert!(guide.hint.contains("Control Your Entire Mac and All Apps"));
    let step_guide = guide.step_guide.expect("macOS 27.3+ step guide");
    assert_eq!(step_guide.title, "Typing Access");
    assert_eq!(step_guide.subtitle, "System & App Protection Override");
    assert_eq!(step_guide.steps.len(), 5);
    assert!(
        step_guide.steps[2]
            .text
            .contains("Override System Protections")
    );

    // Getting Started and General carry the same step guide on macOS 27.3+
    h.app.open_app();
    sleep(10).await;
    h.app.main_window_appeared();
    h.app.page_appeared(MainWindowSection::GettingStarted);
    sleep(10).await;
    let gs = h
        .last(|e| match e {
            Event::GettingStartedChanged(page) => Some(*page),
            _ => None,
        })
        .expect("Getting Started page");
    let gs_step_guide = gs
        .steps
        .iter()
        .find(|s| s.step == SetupStepId::Accessibility)
        .and_then(|s| s.button.as_ref())
        .and_then(|b| b.guide.as_ref())
        .and_then(|g| g.step_guide.as_ref())
        .expect("Getting Started step guide");
    assert_eq!(gs_step_guide, &step_guide);

    h.app.page_appeared(MainWindowSection::General);
    sleep(10).await;
    let general_page = general(&h);
    let general_step_guide = general_page
        .accessibility
        .as_ref()
        .and_then(|row| row.fix.as_ref())
        .and_then(|b| b.guide.as_ref())
        .and_then(|g| g.step_guide.as_ref())
        .expect("General step guide");
    assert_eq!(general_step_guide, &step_guide);
}

#[tokio::test(start_paused = true)]
async fn download_and_use_local_selects_local_over_active_cloud_provider() {
    use onda_domain::cleanup::CleanupProvider;

    let h = Harness::with(|s| {
        s.cleanup_enabled = true;
        s.cleanup_provider = Some(CleanupProvider::OpenRouter);
        s.cleanup_model = CleanupProvider::OpenRouter.default_model().clone();
    })
    .await;
    h.app.page_appeared(MainWindowSection::PostProcessing);
    h.app.open_providers_dialog();
    h.app.select_dialog_provider(CleanupProvider::Local);
    h.app.download_local_model();
    sleep(10).await;

    let details = post_processing(&h).details.expect("details");
    assert_eq!(details.provider_name, "Local Model");
    assert_eq!(details.model_name, "Onda Cleanup 0.6B");
    assert_eq!(details.prompt, None);
    assert_eq!(
        lock(&h.settings.settings).cleanup_provider,
        Some(CleanupProvider::Local)
    );
}
