//! macOS system ports: permissions, power assertion, notifications, files,
//! login item, and self-updater integration.

use std::ffi::CString;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, PoisonError, Weak, mpsc};
use std::time::Duration;

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Bool, ProtocolObject};
use objc2_app_kit::{NSApplication, NSWorkspace};
use objc2_av_foundation::{AVAuthorizationStatus, AVCaptureDevice, AVMediaTypeAudio};
use objc2_foundation::{
    NSActivityOptions, NSBundle, NSError, NSObjectProtocol, NSProcessInfo, NSString, NSURL,
    NSUserDefaults,
};
use objc2_service_management::{SMAppService, SMAppServiceStatus};
use objc2_user_notifications::{
    UNAuthorizationOptions, UNMutableNotificationContent, UNNotificationRequest,
    UNNotificationSettings, UNNotificationSound, UNUserNotificationCenter,
};
use onda_app::App;
use onda_app::ports::{Files, LoginItem, Notifier, Permissions, Power, PrivacyPane, Updater};
use onda_app::views::UpdaterState;
use onda_domain::messages::{LoginItemRegistryStatus, NotificationAuthorization};
use onda_domain::types::MicrophonePermission;
use onda_host::runtime::with_app_weak;
use onda_update::feed::{self, Origins, OsVersion};
use onda_update::{Config, Host, MacInstaller, Schedule};
use tokio::runtime::Handle;
use uuid::Uuid;

use super::sys;

/// Opens a System Settings URL on the main queue with an optional fallback.
pub fn open_system_settings(link: &str, fallback: Option<&str>) {
    let link = link.to_owned();
    let fallback = fallback.map(str::to_owned);
    sys::dispatch_main(move || {
        let workspace = NSWorkspace::sharedWorkspace();
        let primary = NSURL::URLWithString(&NSString::from_str(&link));
        if let Some(url) = primary
            && workspace.openURL(&url)
        {
            return;
        }
        if let Some(fb) = fallback
            && let Some(url) = NSURL::URLWithString(&NSString::from_str(&fb))
        {
            let _ = workspace.openURL(&url);
        }
    });
}

/// Resolves Apple's macOS 27.3+ global accessibility check key/value dynamically.
pub fn all_applications_option() -> Option<(&'static str, &'static str)> {
    static OPTION: OnceLock<Option<(String, String)>> = OnceLock::new();
    let cached = OPTION.get_or_init(|| {
        let path = CString::new(
            "/System/Library/Frameworks/ApplicationServices.framework/ApplicationServices",
        )
        .ok()?;
        let handle = unsafe { sys::dlopen(path.as_ptr(), sys::RTLD_LAZY) };
        if handle.is_null() {
            return None;
        }
        let key_sym = CString::new("kAXTrustedCheckOptionTargetBundleIdentifier").ok()?;
        let val_sym = CString::new("kAXTrustedCheckTargetAllApplications").ok()?;
        let key_ptr = unsafe { sys::dlsym(handle, key_sym.as_ptr()) };
        let val_ptr = unsafe { sys::dlsym(handle, val_sym.as_ptr()) };
        if key_ptr.is_null() || val_ptr.is_null() {
            return None;
        }
        let key = unsafe { *(key_ptr.cast::<sys::CFStringRef>()) };
        let val = unsafe { *(val_ptr.cast::<sys::CFStringRef>()) };
        Some((sys::cf_string_to_rust(key)?, sys::cf_string_to_rust(val)?))
    });
    cached.as_ref().map(|(k, v)| (k.as_str(), v.as_str()))
}

pub fn is_accessibility_trusted_for_all_apps() -> bool {
    if let Some((key, value)) = all_applications_option() {
        let k = sys::cf_string(key);
        let v = sys::cf_string(value);
        let keys = [k.0];
        let vals = [v.0];
        let dict = sys::CFHandle(unsafe {
            sys::CFDictionaryCreate(
                std::ptr::null(),
                keys.as_ptr(),
                vals.as_ptr(),
                1,
                &sys::kCFTypeDictionaryKeyCallBacks,
                &sys::kCFTypeDictionaryValueCallBacks,
            )
        });
        return unsafe { sys::AXIsProcessTrustedWithOptions(dict.0) };
    }
    unsafe { sys::AXIsProcessTrusted() }
}

pub struct MacPermissions;

impl MacPermissions {
    pub fn log_summary(&self) -> String {
        let trusted = is_accessibility_trusted_for_all_apps();
        let ax = unsafe { sys::AXIsProcessTrusted() };
        format!(
            "accessibility {trusted} (ax {ax}, allAppsCheck {})",
            all_applications_option().is_some()
        )
    }
}

impl Permissions for MacPermissions {
    fn microphone(&self) -> MicrophonePermission {
        let Some(media_type) = (unsafe { AVMediaTypeAudio }) else {
            return MicrophonePermission::Denied;
        };
        match unsafe { AVCaptureDevice::authorizationStatusForMediaType(media_type) } {
            AVAuthorizationStatus::Authorized => MicrophonePermission::Granted,
            AVAuthorizationStatus::NotDetermined => MicrophonePermission::NotDetermined,
            AVAuthorizationStatus::Denied => MicrophonePermission::Denied,
            AVAuthorizationStatus::Restricted => MicrophonePermission::Restricted,
            _ => MicrophonePermission::Denied,
        }
    }

    fn request_microphone(&self) -> bool {
        let Some(media_type) = (unsafe { AVMediaTypeAudio }) else {
            return false;
        };
        let (tx, rx) = mpsc::channel();
        let handler = RcBlock::new(move |granted: Bool| {
            let _ = tx.send(granted.as_bool());
        });
        unsafe {
            AVCaptureDevice::requestAccessForMediaType_completionHandler(media_type, &handler);
        }
        rx.recv().unwrap_or(false)
    }

    fn accessibility_trusted(&self) -> bool {
        is_accessibility_trusted_for_all_apps()
    }

    fn open_settings(&self, pane: PrivacyPane) {
        if pane == PrivacyPane::Accessibility && !self.accessibility_trusted() {
            let mut keys = vec![unsafe { sys::kAXTrustedCheckOptionPrompt }];
            let mut vals = vec![unsafe { sys::kCFBooleanTrue }];
            let _extra = all_applications_option().map(|(k, v)| {
                let k = sys::cf_string(k);
                let v = sys::cf_string(v);
                keys.push(k.0);
                vals.push(v.0);
                (k, v)
            });
            let dict = sys::CFHandle(unsafe {
                sys::CFDictionaryCreate(
                    std::ptr::null(),
                    keys.as_ptr(),
                    vals.as_ptr(),
                    keys.len() as sys::CFIndex,
                    &sys::kCFTypeDictionaryKeyCallBacks,
                    &sys::kCFTypeDictionaryValueCallBacks,
                )
            });
            let _ = unsafe { sys::AXIsProcessTrustedWithOptions(dict.0) };
        }
        let anchor = match pane {
            PrivacyPane::Microphone => "Privacy_Microphone",
            PrivacyPane::Accessibility => "Privacy_Accessibility",
        };
        let specific = format!("x-apple.systempreferences:com.apple.preference.security?{anchor}");
        open_system_settings(
            &specific,
            Some("x-apple.systempreferences:com.apple.preference.security?Privacy"),
        );
    }
}

struct RetainedActivity(Retained<ProtocolObject<dyn NSObjectProtocol>>);
unsafe impl Send for RetainedActivity {}

pub struct MacPower {
    activity: Mutex<Option<RetainedActivity>>,
}

impl Default for MacPower {
    fn default() -> Self {
        Self {
            activity: Mutex::new(None),
        }
    }
}

impl Power for MacPower {
    fn begin_prevent_idle_sleep(&self, reason: &str) {
        let info = NSProcessInfo::processInfo();
        let token = info.beginActivityWithOptions_reason(
            NSActivityOptions::IdleSystemSleepDisabled,
            &NSString::from_str(reason),
        );
        let previous = self
            .activity
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .replace(RetainedActivity(token));
        if let Some(previous) = previous {
            unsafe { info.endActivity(&previous.0) };
        }
    }

    fn end_prevent_idle_sleep(&self) {
        let token = self
            .activity
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(token) = token {
            unsafe { NSProcessInfo::processInfo().endActivity(&token.0) };
        }
    }
}

pub struct MacNotifier {
    bundled: bool,
}

impl MacNotifier {
    const WAIT_TIMEOUT: Duration = Duration::from_secs(5);

    pub fn new() -> Self {
        let bundle = NSBundle::mainBundle();
        let bundled = bundle
            .bundleURL()
            .pathExtension()
            .is_some_and(|ext| ext.to_string() == "app")
            && bundle.bundleIdentifier().is_some();
        Self { bundled }
    }
}

impl Notifier for MacNotifier {
    fn authorization(&self) -> NotificationAuthorization {
        if !self.bundled {
            return NotificationAuthorization::Unsupported;
        }
        let center = UNUserNotificationCenter::currentNotificationCenter();
        let (tx, rx) = mpsc::channel();
        let block = RcBlock::new(move |settings: std::ptr::NonNull<UNNotificationSettings>| {
            let status = unsafe { settings.as_ref().authorizationStatus() };
            let _ = tx.send(status.0);
        });
        center.getNotificationSettingsWithCompletionHandler(&block);
        match rx.recv_timeout(Self::WAIT_TIMEOUT) {
            Ok(2) => NotificationAuthorization::Authorized,
            Ok(3) => NotificationAuthorization::Provisional,
            Ok(4) => NotificationAuthorization::Ephemeral,
            Ok(1) => NotificationAuthorization::Denied,
            Ok(0) => NotificationAuthorization::NotDetermined,
            Ok(_) => NotificationAuthorization::Denied,
            Err(_) => {
                tracing::warn!("timed out reading notification authorization");
                NotificationAuthorization::NotDetermined
            }
        }
    }

    fn post(&self, title: &str, body: &str) -> Result<(), String> {
        if !self.bundled {
            return Err("no notification center outside an app bundle".to_owned());
        }
        let center = UNUserNotificationCenter::currentNotificationCenter();
        let content = UNMutableNotificationContent::new();
        content.setTitle(&NSString::from_str(title));
        content.setBody(&NSString::from_str(body));
        content.setSound(Some(&UNNotificationSound::defaultSound()));
        let id = NSString::from_str(&Uuid::new_v4().to_string());
        let request =
            UNNotificationRequest::requestWithIdentifier_content_trigger(&id, &content, None);
        let (tx, rx) = mpsc::channel();
        let block = RcBlock::new(move |error: *mut NSError| {
            let msg = if error.is_null() {
                None
            } else {
                Some(unsafe { (*error).localizedDescription().to_string() })
            };
            let _ = tx.send(msg);
        });
        center.addNotificationRequest_withCompletionHandler(&request, Some(&block));
        match rx.recv_timeout(Self::WAIT_TIMEOUT) {
            Ok(None) => Ok(()),
            Ok(Some(message)) => Err(message),
            Err(_) => Err("Timed out posting notification".to_owned()),
        }
    }

    fn request_authorization(&self) {
        if !self.bundled {
            return;
        }
        let center = UNUserNotificationCenter::currentNotificationCenter();
        let options = UNAuthorizationOptions::Alert | UNAuthorizationOptions::Sound;
        let block = RcBlock::new(|granted: Bool, error: *mut NSError| {
            if !error.is_null() {
                let message = unsafe { (*error).localizedDescription().to_string() };
                tracing::error!(%message, "notification authorization failed");
            } else {
                tracing::info!(
                    granted = granted.as_bool(),
                    "notification authorization updated"
                );
            }
        });
        center.requestAuthorizationWithOptions_completionHandler(options, &block);
    }
}

pub struct MacFiles;

impl MacFiles {
    pub fn exclude_from_backup(path: &Path) {
        let url =
            NSURL::fileURLWithPath_isDirectory(&NSString::from_str(&path.to_string_lossy()), true);
        let value = objc2_foundation::NSNumber::numberWithBool(true);
        let ok = unsafe {
            let obj: &AnyObject = &value;
            url.setResourceValue_forKey_error(
                Some(obj),
                objc2_foundation::NSURLIsExcludedFromBackupKey,
            )
        };
        if let Err(error) = ok {
            tracing::error!(error = %error.localizedDescription(), "could not exclude path from backups");
        }
    }
}

impl Files for MacFiles {
    fn reveal(&self, path: &Path) -> Result<(), String> {
        if !path.exists() {
            return Err(format!("File not found: {}", path.display()));
        }
        let owned = path.to_string_lossy().into_owned();
        sys::dispatch_main(move || {
            let url = NSURL::fileURLWithPath(&NSString::from_str(&owned));
            let urls = objc2_foundation::NSArray::from_retained_slice(&[url]);
            NSWorkspace::sharedWorkspace().activateFileViewerSelectingURLs(&urls);
        });
        Ok(())
    }

    fn open(&self, path: &Path) -> Result<(), String> {
        if !path.exists() {
            return Err(format!("File not found: {}", path.display()));
        }
        let status = std::process::Command::new("/usr/bin/open")
            .arg(path)
            .status()
            .map_err(|e| e.to_string())?;
        if status.success() {
            Ok(())
        } else {
            Err(format!("Could not open {}", path.display()))
        }
    }
}

pub struct MacLoginItem;

impl LoginItem for MacLoginItem {
    fn status(&self) -> Option<LoginItemRegistryStatus> {
        let is_app = NSBundle::mainBundle()
            .bundleURL()
            .pathExtension()
            .is_some_and(|ext| ext.to_string() == "app");
        if !is_app {
            return None;
        }
        let status = unsafe { SMAppService::mainAppService().status() };
        Some(match status {
            SMAppServiceStatus::Enabled => LoginItemRegistryStatus::Enabled,
            SMAppServiceStatus::NotRegistered => LoginItemRegistryStatus::NotRegistered,
            SMAppServiceStatus::RequiresApproval => LoginItemRegistryStatus::RequiresApproval,
            _ => LoginItemRegistryStatus::NotFound,
        })
    }

    fn set_enabled(&self, enabled: bool) -> Result<(), String> {
        let service = unsafe { SMAppService::mainAppService() };
        let result = unsafe {
            if enabled {
                service.registerAndReturnError()
            } else {
                service.unregisterAndReturnError()
            }
        };
        result.map_err(|error| error.localizedDescription().to_string())
    }

    fn open_settings(&self) {
        sys::dispatch_main(|| unsafe {
            SMAppService::openSystemSettingsLoginItems();
        });
    }
}

const SPARKLE_AUTOMATIC_CHECKS_KEY: &str = "SUEnableAutomaticChecks";

pub struct MacUpdater(Option<onda_update::Updater>);

impl MacUpdater {
    pub fn start(
        isolated: bool,
        app: Weak<Mutex<Option<App>>>,
        data_dir: &Path,
        app_version: &str,
        runtime: &Handle,
    ) -> Self {
        let Some(bundle_path) = bundle_app_path() else {
            tracing::info!("no app bundle; updates are off");
            return Self(None);
        };
        let Some(build) = bundle_info_string("CFBundleVersion").and_then(|s| s.parse::<u64>().ok())
        else {
            tracing::info!("no numeric CFBundleVersion; updates are off");
            return Self(None);
        };
        let os = NSProcessInfo::processInfo().operatingSystemVersion();
        let Some(os_version) = OsVersion::parse(&format!(
            "{}.{}.{}",
            os.majorVersion, os.minorVersion, os.patchVersion
        )) else {
            tracing::error!("invalid macOS version");
            return Self(None);
        };
        let legacy = if isolated {
            None
        } else {
            let defaults = NSUserDefaults::standardUserDefaults();
            let key = NSString::from_str(SPARKLE_AUTOMATIC_CHECKS_KEY);
            defaults
                .objectForKey(&key)
                .map(|_| defaults.boolForKey(&key))
        };
        let public_key = match feed::verifying_key(onda_update::PUBLIC_KEY) {
            Ok(key) => key,
            Err(error) => {
                tracing::error!(%error, "invalid update public key");
                return Self(None);
            }
        };
        let config = Config {
            feed_url: onda_update::FEED_URL.to_owned(),
            origins: Origins::github(),
            public_key,
            build,
            os_version,
            state_dir: data_dir.join("updates"),
            background_checks: !isolated,
            automatic_default: legacy.unwrap_or(true),
            schedule: Schedule::default(),
            user_agent: format!("Onda/{app_version}"),
        };
        let open_args = open_args(isolated, data_dir);
        let installer = Arc::new(MacInstaller::new(bundle_path, build, os_version, open_args));
        let host = Arc::new(ShellHost { app });
        match onda_update::Updater::start(config, installer, host, runtime) {
            Ok(updater) => Self(Some(updater)),
            Err(error) => {
                tracing::error!(%error, "could not start the updater");
                Self(None)
            }
        }
    }
}

fn open_args(isolated: bool, data_dir: &Path) -> Vec<std::ffi::OsString> {
    if isolated {
        vec![
            std::ffi::OsString::from("-n"),
            std::ffi::OsString::from("--env"),
            std::ffi::OsString::from(format!("ONDA_DATA_DIR={}", data_dir.display())),
        ]
    } else {
        Vec::new()
    }
}

pub fn bundle_info_string(key: &str) -> Option<String> {
    let bundle = NSBundle::mainBundle();
    let info = bundle.infoDictionary()?;
    let val = info.objectForKey(&NSString::from_str(key))?;
    let s: Option<&NSString> = val.downcast_ref();
    s.map(NSString::to_string)
}

fn bundle_app_path() -> Option<PathBuf> {
    let bundle = NSBundle::mainBundle();
    bundle.bundleIdentifier()?;
    let url = bundle.bundleURL();
    if url
        .pathExtension()
        .is_none_or(|ext| ext.to_string() != "app")
    {
        return None;
    }
    url.path().map(|p| PathBuf::from(p.to_string()))
}

impl Updater for MacUpdater {
    fn state(&self) -> UpdaterState {
        let Some(updater) = &self.0 else {
            return UpdaterState::default();
        };
        let snapshot = updater.snapshot();
        UpdaterState {
            status: snapshot.status,
            automatic: snapshot.automatic,
            last_check: snapshot.last_check,
        }
    }

    fn check_now(&self) {
        if let Some(updater) = &self.0 {
            updater.check_now();
        }
    }

    fn set_automatic_checks(&self, enabled: bool) {
        if let Some(updater) = &self.0 {
            updater.set_automatic_checks(enabled);
        }
    }

    fn restart_to_update(&self) -> bool {
        self.0
            .as_ref()
            .is_some_and(onda_update::Updater::restart_to_update)
    }

    fn open_download(&self) {
        if let Some(updater) = &self.0 {
            updater.open_download();
        }
    }
}

struct ShellHost {
    app: Weak<Mutex<Option<App>>>,
}

impl Host for ShellHost {
    fn changed(&self) {
        with_app_weak(&self.app, App::updater_changed);
    }

    fn open_url(&self, url: &str) {
        open_system_settings(url, None);
    }

    fn terminate(&self) {
        sys::dispatch_main(|| {
            tracing::info!("quitting to finish the update");
            if let Some(mtm) = objc2::MainThreadMarker::new() {
                NSApplication::sharedApplication(mtm).terminate(None);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn isolated_relaunch_passes_new_instance_flag() {
        let dir = Path::new("/tmp/onda-verify");
        assert_eq!(
            open_args(true, dir),
            vec![
                std::ffi::OsString::from("-n"),
                std::ffi::OsString::from("--env"),
                std::ffi::OsString::from("ONDA_DATA_DIR=/tmp/onda-verify"),
            ]
        );
        assert!(open_args(false, dir).is_empty());
    }

    #[test]
    fn macos_27_3_resolves_all_applications_accessibility_option() {
        let os = NSProcessInfo::processInfo().operatingSystemVersion();
        if os.majorVersion > 27 || (os.majorVersion == 27 && os.minorVersion >= 3) {
            assert!(all_applications_option().is_some());
        }
    }
}
