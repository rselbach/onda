//! macOS status-bar menu reconciled by item key from `onda_domain::status_menu::StatusMenu`.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, Weak};

use objc2::rc::Retained;
use objc2::runtime::{ProtocolObject, Sel};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSApplication, NSControlStateValueOff, NSControlStateValueOn, NSMenu, NSMenuDelegate,
    NSMenuItem,
};
use objc2_foundation::{
    NSDate, NSDateFormatter, NSDateFormatterStyle, NSObject, NSObjectProtocol, NSString,
};
use onda_app::App;
use onda_domain::languages::LanguageSetting;
use onda_domain::status_menu::{RecentTranscriptItem, StatusMenu as StatusMenuModel};
use onda_host::runtime::with_app_weak;

type Handler = Box<dyn Fn()>;

pub struct ActionItemIvars {
    handler: RefCell<Option<Handler>>,
}

define_class!(
    #[unsafe(super(NSMenuItem))]
    #[thread_kind = MainThreadOnly]
    #[ivars = ActionItemIvars]
    pub struct ActionMenuItem;

    impl ActionMenuItem {
        #[unsafe(method(fire))]
        fn fire(&self) {
            if let Some(handler) = self.ivars().handler.borrow().as_ref() {
                handler();
            }
        }
    }
);

impl ActionMenuItem {
    pub fn new(
        mtm: MainThreadMarker,
        title: &str,
        key_equiv: &str,
        handler: Handler,
    ) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(ActionItemIvars {
            handler: RefCell::new(Some(handler)),
        });
        let title = NSString::from_str(title);
        let equiv = NSString::from_str(key_equiv);
        let item: Retained<Self> = unsafe {
            msg_send![super(this), initWithTitle: &*title, action: sel!(fire), keyEquivalent: &*equiv]
        };
        unsafe { item.setTarget(Some(&item)) };
        item
    }

    pub fn set_handler(&self, handler: Handler) {
        *self.ivars().handler.borrow_mut() = Some(handler);
    }
}

pub struct DelegateIvars {
    controller: RefCell<Option<*mut StatusMenu>>,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = DelegateIvars]
    struct StatusMenuDelegate;

    unsafe impl NSObjectProtocol for StatusMenuDelegate {}

    unsafe impl NSMenuDelegate for StatusMenuDelegate {
        #[unsafe(method(menuNeedsUpdate:))]
        fn menu_needs_update(&self, _menu: &NSMenu) {
            if let Some(ptr) = *self.ivars().controller.borrow() {
                unsafe { (*ptr).rebuild() };
            }
        }

        #[unsafe(method(menuWillOpen:))]
        fn menu_will_open(&self, _menu: &NSMenu) {
            if let Some(ptr) = *self.ivars().controller.borrow() {
                unsafe { (*ptr).will_open() };
            }
        }

        #[unsafe(method(menuDidClose:))]
        fn menu_did_close(&self, _menu: &NSMenu) {
            if let Some(ptr) = *self.ivars().controller.borrow() {
                unsafe { (*ptr).did_close() };
            }
        }
    }
);

impl StatusMenuDelegate {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(DelegateIvars {
            controller: RefCell::new(None),
        });
        unsafe { msg_send![super(this), init] }
    }
}

enum Entry {
    Separator {
        key: String,
    },
    Header {
        key: String,
        title: String,
    },
    Action {
        key: String,
        title: String,
        subtitle: Option<String>,
        enabled: bool,
        checked: bool,
        key_equiv: String,
        action: Handler,
    },
    Submenu {
        key: String,
        title: String,
        subtitle: Option<String>,
        items: Vec<Entry>,
    },
    Quit {
        key: String,
        title: String,
    },
}

impl Entry {
    fn key(&self) -> &str {
        match self {
            Self::Separator { key }
            | Self::Header { key, .. }
            | Self::Action { key, .. }
            | Self::Submenu { key, .. }
            | Self::Quit { key, .. } => key,
        }
    }
}

/// Owned macOS status menu attached to `NSStatusItem`.
pub struct StatusMenu {
    mtm: MainThreadMarker,
    pub menu: Retained<NSMenu>,
    delegate: Retained<StatusMenuDelegate>,
    app: Weak<Mutex<Option<App>>>,
    state: Option<StatusMenuModel>,
    is_open: bool,
}

impl StatusMenu {
    pub fn new(mtm: MainThreadMarker, app: Weak<Mutex<Option<App>>>) -> Box<Self> {
        let menu = NSMenu::new(mtm);
        menu.setAutoenablesItems(false);
        let delegate = StatusMenuDelegate::new(mtm);
        let mut controller = Box::new(Self {
            mtm,
            menu,
            delegate,
            app,
            state: None,
            is_open: false,
        });
        let ptr: *mut Self = &mut *controller;
        *controller.delegate.ivars().controller.borrow_mut() = Some(ptr);
        let proto: &ProtocolObject<dyn NSMenuDelegate> =
            ProtocolObject::from_ref(&*controller.delegate);
        controller.menu.setDelegate(Some(proto));
        controller
    }

    pub fn render(&mut self, state: StatusMenuModel) {
        if self.state.as_ref() == Some(&state) {
            return;
        }
        self.state = Some(state);
        if self.is_open {
            self.rebuild();
        }
    }

    fn will_open(&mut self) {
        self.is_open = true;
        with_app_weak(&self.app, App::menu_will_open);
    }

    fn did_close(&mut self) {
        self.is_open = false;
    }

    fn rebuild(&mut self) {
        let Some(state) = self.state.clone() else {
            self.reconcile(
                &self.menu.clone(),
                vec![Entry::Quit {
                    key: "quit".to_owned(),
                    title: "Quit Onda".to_owned(),
                }],
            );
            return;
        };
        let app = self.app.clone();
        let make = move |f: fn(&App)| {
            let app = app.clone();
            Box::new(move || with_app_weak(&app, f)) as Handler
        };

        let mut entries = vec![Entry::Header {
            key: "header".to_owned(),
            title: state.header,
        }];
        if let Some(fix) = state.fix_permissions {
            entries.push(Entry::Action {
                key: "fixPermissions".to_owned(),
                title: fix.title.to_owned(),
                subtitle: None,
                enabled: fix.enabled,
                checked: false,
                key_equiv: String::new(),
                action: make(App::fix_permissions),
            });
        }
        entries.push(Entry::Action {
            key: "dictation".to_owned(),
            title: state.dictation.title.to_owned(),
            subtitle: None,
            enabled: true,
            checked: false,
            key_equiv: String::new(),
            action: make(App::toggle_dictation_from_menu),
        });
        entries.push(Entry::Action {
            key: "lastTranscript".to_owned(),
            title: state.last_transcript.title.to_owned(),
            subtitle: state.last_transcript.subtitle,
            enabled: state.last_transcript.enabled,
            checked: false,
            key_equiv: String::new(),
            action: make(App::deliver_last_transcript),
        });

        if let Some(recent) = state.recent_transcripts {
            let mut children: Vec<Entry> = recent
                .items
                .into_iter()
                .enumerate()
                .map(|(idx, item)| {
                    let app = self.app.clone();
                    let subtitle = Some(recent_subtitle(&item));
                    let text = item.text;
                    Entry::Action {
                        key: format!("recent-{idx}"),
                        title: item.title,
                        subtitle,
                        enabled: recent.items_enabled,
                        checked: false,
                        key_equiv: String::new(),
                        action: Box::new(move || {
                            with_app_weak(&app, |a| a.deliver_transcript(text.clone()));
                        }),
                    }
                })
                .collect();
            children.push(Entry::Separator {
                key: "recent-sep".to_owned(),
            });
            children.push(Entry::Action {
                key: "recent-showAll".to_owned(),
                title: recent.show_all_title.to_owned(),
                subtitle: None,
                enabled: true,
                checked: false,
                key_equiv: String::new(),
                action: make(App::show_all_history),
            });
            entries.push(Entry::Submenu {
                key: "recentTranscripts".to_owned(),
                title: recent.title.to_owned(),
                subtitle: None,
                items: children,
            });
        }
        if let Some(retry) = state.retry_failed_dictation {
            entries.push(Entry::Action {
                key: "retryFailedDictation".to_owned(),
                title: retry.title.to_owned(),
                subtitle: None,
                enabled: retry.enabled,
                checked: false,
                key_equiv: String::new(),
                action: make(App::retry_failed_dictation),
            });
        }
        if let Some(discard) = state.discard_failed_recording {
            entries.push(Entry::Action {
                key: "discardFailedRecording".to_owned(),
                title: discard.title.to_owned(),
                subtitle: None,
                enabled: discard.enabled,
                checked: false,
                key_equiv: String::new(),
                action: make(App::discard_failed_dictation),
            });
        }
        if let Some(reload) = state.retry_model_load {
            entries.push(Entry::Action {
                key: "retryModelLoad".to_owned(),
                title: reload.title.to_owned(),
                subtitle: None,
                enabled: reload.enabled,
                checked: false,
                key_equiv: String::new(),
                action: make(App::retry_model_load),
            });
        }
        if let Some(redownload) = state.redownload_model {
            entries.push(Entry::Action {
                key: "redownloadModel".to_owned(),
                title: redownload.title.to_owned(),
                subtitle: None,
                enabled: redownload.enabled,
                checked: false,
                key_equiv: String::new(),
                action: make(App::redownload_model),
            });
        }

        entries.push(Entry::Separator {
            key: "sep-lang".to_owned(),
        });
        let mut lang_children: Vec<Entry> = state
            .language
            .items
            .into_iter()
            .map(|entry| {
                let app = self.app.clone();
                let code = entry.code;
                Entry::Action {
                    key: format!("lang-{code}"),
                    title: entry.name,
                    subtitle: None,
                    enabled: state.language.items_enabled,
                    checked: entry.checked,
                    key_equiv: String::new(),
                    action: Box::new(move || {
                        if let Some(language) = LanguageSetting::parse(&code) {
                            with_app_weak(&app, |a| a.select_language_from_menu(language));
                        }
                    }),
                }
            })
            .collect();
        lang_children.push(Entry::Separator {
            key: "lang-sep".to_owned(),
        });
        lang_children.push(Entry::Action {
            key: "lang-other".to_owned(),
            title: state.language.other_title.to_owned(),
            subtitle: None,
            enabled: true,
            checked: false,
            key_equiv: String::new(),
            action: make(App::choose_other_language),
        });
        entries.push(Entry::Submenu {
            key: "language".to_owned(),
            title: state.language.title.to_owned(),
            subtitle: Some(state.language.subtitle),
            items: lang_children,
        });

        entries.push(Entry::Separator {
            key: "sep-app".to_owned(),
        });
        entries.push(Entry::Action {
            key: "openApp".to_owned(),
            title: state.open_app.title.to_owned(),
            subtitle: None,
            enabled: state.open_app.enabled,
            checked: false,
            key_equiv: String::new(),
            action: make(App::open_app),
        });
        entries.push(Entry::Action {
            key: "settings".to_owned(),
            title: state.settings.title.to_owned(),
            subtitle: None,
            enabled: state.settings.enabled,
            checked: false,
            key_equiv: ",".to_owned(),
            action: make(App::open_settings),
        });

        entries.push(Entry::Separator {
            key: "sep-update".to_owned(),
        });
        let update_action = state.update.action;
        let update_app = self.app.clone();
        entries.push(Entry::Action {
            key: "update".to_owned(),
            title: state.update.title.to_owned(),
            subtitle: None,
            enabled: state.update.enabled,
            checked: false,
            key_equiv: String::new(),
            action: Box::new(move || {
                with_app_weak(&update_app, |a| a.update_action(update_action))
            }),
        });

        entries.push(Entry::Separator {
            key: "sep-quit".to_owned(),
        });
        entries.push(Entry::Quit {
            key: "quit".to_owned(),
            title: state.quit.title.to_owned(),
        });

        self.reconcile(&self.menu.clone(), entries);
    }

    fn reconcile(&self, target: &NSMenu, entries: Vec<Entry>) {
        let wanted: HashSet<String> = entries.iter().map(|e| e.key().to_owned()).collect();
        let mut existing_by_key: HashMap<String, Retained<NSMenuItem>> = HashMap::new();
        for item in target.itemArray() {
            let key = item
                .representedObject()
                .and_then(|obj| obj.downcast::<NSString>().ok())
                .map(|s| s.to_string());
            if let Some(key) = key
                && wanted.contains(&key)
            {
                existing_by_key.insert(key, item);
            } else {
                target.removeItem(&item);
            }
        }
        let count = entries.len() as isize;
        for (index, entry) in entries.into_iter().enumerate() {
            if let Some(existing) = existing_by_key.remove(entry.key()) {
                let current_index = target.indexOfItem(&existing);
                if current_index != index as isize {
                    target.removeItem(&existing);
                    target.insertItem_atIndex(&existing, index as isize);
                }
                self.apply(entry, &existing);
            } else {
                let created = self.make_item(entry);
                target.insertItem_atIndex(&created, index as isize);
            }
        }
        while target.numberOfItems() > count {
            target.removeItemAtIndex(target.numberOfItems() - 1);
        }
    }

    fn make_item(&self, entry: Entry) -> Retained<NSMenuItem> {
        let key_str = entry.key().to_owned();
        let item: Retained<NSMenuItem> = match entry {
            Entry::Separator { .. } => NSMenuItem::separatorItem(self.mtm),
            Entry::Header { title, .. } => {
                let item = unsafe {
                    NSMenuItem::initWithTitle_action_keyEquivalent(
                        NSMenuItem::alloc(self.mtm),
                        &NSString::from_str(&title),
                        None,
                        &NSString::from_str(""),
                    )
                };
                item.setEnabled(false);
                item
            }
            Entry::Action {
                title,
                subtitle,
                enabled,
                checked,
                key_equiv,
                action,
                ..
            } => {
                let action_item = ActionMenuItem::new(self.mtm, &title, &key_equiv, action);
                set_subtitle(&action_item, subtitle.as_deref());
                action_item.setEnabled(enabled);
                action_item.setState(if checked {
                    NSControlStateValueOn
                } else {
                    NSControlStateValueOff
                });
                action_item.into_super()
            }
            Entry::Submenu {
                title,
                subtitle,
                items,
                ..
            } => {
                let parent = unsafe {
                    NSMenuItem::initWithTitle_action_keyEquivalent(
                        NSMenuItem::alloc(self.mtm),
                        &NSString::from_str(&title),
                        None,
                        &NSString::from_str(""),
                    )
                };
                set_subtitle(&parent, subtitle.as_deref());
                let submenu = NSMenu::new(self.mtm);
                submenu.setAutoenablesItems(false);
                self.reconcile(&submenu, items);
                parent.setSubmenu(Some(&submenu));
                parent
            }
            Entry::Quit { title, .. } => unsafe {
                NSMenuItem::initWithTitle_action_keyEquivalent(
                    NSMenuItem::alloc(self.mtm),
                    &NSString::from_str(&title),
                    Some(sel!(terminate:)),
                    &NSString::from_str("q"),
                )
            },
        };
        let key_obj = NSString::from_str(&key_str);
        unsafe { item.setRepresentedObject(Some(&key_obj)) };
        item
    }

    fn apply(&self, entry: Entry, item: &NSMenuItem) {
        match entry {
            Entry::Separator { .. } => {}
            Entry::Header { title, .. } => {
                item.setTitle(&NSString::from_str(&title));
                item.setEnabled(false);
            }
            Entry::Action {
                title,
                subtitle,
                enabled,
                checked,
                key_equiv,
                action,
                ..
            } => {
                item.setTitle(&NSString::from_str(&title));
                set_subtitle(item, subtitle.as_deref());
                item.setEnabled(enabled);
                item.setState(if checked {
                    NSControlStateValueOn
                } else {
                    NSControlStateValueOff
                });
                item.setKeyEquivalent(&NSString::from_str(&key_equiv));
                if let Some(action_item) = item.downcast_ref::<ActionMenuItem>() {
                    action_item.set_handler(action);
                }
            }
            Entry::Submenu {
                title,
                subtitle,
                items,
                ..
            } => {
                item.setTitle(&NSString::from_str(&title));
                set_subtitle(item, subtitle.as_deref());
                let submenu = item.submenu().unwrap_or_else(|| {
                    let created = NSMenu::new(self.mtm);
                    created.setAutoenablesItems(false);
                    item.setSubmenu(Some(&created));
                    created
                });
                self.reconcile(&submenu, items);
            }
            Entry::Quit { title, .. } => {
                item.setTitle(&NSString::from_str(&title));
            }
        }
    }
}

impl Drop for StatusMenu {
    fn drop(&mut self) {
        *self.delegate.ivars().controller.borrow_mut() = None;
        self.menu.setDelegate(None);
    }
}

fn set_subtitle(item: &NSMenuItem, subtitle: Option<&str>) {
    let ns = subtitle.map(NSString::from_str);
    unsafe {
        let _: () = msg_send![item, setSubtitle: ns.as_deref()];
    }
}

fn recent_subtitle(entry: &RecentTranscriptItem) -> String {
    let formatter = NSDateFormatter::new();
    formatter.setDateStyle(NSDateFormatterStyle::MediumStyle);
    formatter.setTimeStyle(NSDateFormatterStyle::ShortStyle);
    let secs = entry.time.as_second() as f64 + f64::from(entry.time.subsec_nanosecond()) * 1e-9;
    let date = NSDate::dateWithTimeIntervalSince1970(secs);
    let formatted = formatter.stringFromDate(&date).to_string();
    match &entry.app_name {
        Some(app) => format!("{formatted} · {app}"),
        None => formatted,
    }
}

pub fn make_app_menu(mtm: MainThreadMarker, app: Weak<Mutex<Option<App>>>) -> Retained<NSMenu> {
    let main = NSMenu::new(mtm);
    let settings_app = app.clone();
    let settings = ActionMenuItem::new(
        mtm,
        "Settings…",
        ",",
        Box::new(move || {
            with_app_weak(&settings_app, App::open_settings);
        }),
    )
    .into_super();
    let hide_others = menu_item(mtm, "Hide Others", sel!(hideOtherApplications:), "h");
    hide_others.setKeyEquivalentModifierMask(
        objc2_app_kit::NSEventModifierFlags::Command | objc2_app_kit::NSEventModifierFlags::Option,
    );
    main.addItem(&submenu(
        mtm,
        "Onda",
        vec![
            settings,
            NSMenuItem::separatorItem(mtm),
            menu_item(mtm, "Hide Onda", sel!(hide:), "h"),
            hide_others,
            menu_item(mtm, "Show All", sel!(unhideAllApplications:), ""),
            NSMenuItem::separatorItem(mtm),
            menu_item(mtm, "Quit Onda", sel!(terminate:), "q"),
        ],
    ));

    let redo = menu_item(mtm, "Redo", sel!(redo:), "z");
    redo.setKeyEquivalentModifierMask(
        objc2_app_kit::NSEventModifierFlags::Command | objc2_app_kit::NSEventModifierFlags::Shift,
    );
    main.addItem(&submenu(
        mtm,
        "Edit",
        vec![
            menu_item(mtm, "Undo", sel!(undo:), "z"),
            redo,
            NSMenuItem::separatorItem(mtm),
            menu_item(mtm, "Cut", sel!(cut:), "x"),
            menu_item(mtm, "Copy", sel!(copy:), "c"),
            menu_item(mtm, "Paste", sel!(paste:), "v"),
            menu_item(mtm, "Delete", sel!(delete:), ""),
            menu_item(mtm, "Select All", sel!(selectAll:), "a"),
        ],
    ));

    let window = submenu(
        mtm,
        "Window",
        vec![
            menu_item(mtm, "Minimize", sel!(performMiniaturize:), "m"),
            menu_item(mtm, "Zoom", sel!(performZoom:), ""),
            menu_item(mtm, "Close", sel!(performClose:), "w"),
            NSMenuItem::separatorItem(mtm),
            menu_item(mtm, "Bring All to Front", sel!(arrangeInFront:), ""),
        ],
    );
    let window_menu = window.submenu();
    main.addItem(&window);
    NSApplication::sharedApplication(mtm).setWindowsMenu(window_menu.as_deref());
    main
}

fn submenu(
    mtm: MainThreadMarker,
    title: &str,
    items: Vec<Retained<NSMenuItem>>,
) -> Retained<NSMenuItem> {
    let parent = unsafe {
        NSMenuItem::initWithTitle_action_keyEquivalent(
            NSMenuItem::alloc(mtm),
            &NSString::from_str(title),
            None,
            &NSString::from_str(""),
        )
    };
    let menu = NSMenu::initWithTitle(NSMenu::alloc(mtm), &NSString::from_str(title));
    for item in items {
        menu.addItem(&item);
    }
    parent.setSubmenu(Some(&menu));
    parent
}

fn menu_item(mtm: MainThreadMarker, title: &str, action: Sel, key: &str) -> Retained<NSMenuItem> {
    unsafe {
        NSMenuItem::initWithTitle_action_keyEquivalent(
            NSMenuItem::alloc(mtm),
            &NSString::from_str(title),
            Some(action),
            &NSString::from_str(key),
        )
    }
}
