//! Default audio output mute switch with crash-recovery file and reconnect watcher.

use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock, PoisonError};

use super::sys;

pub const RECORD_NAME: &str = "muted-output";

struct State {
    next_token: u32,
    tokens: HashMap<u32, String>,
    watcher_record: Option<PathBuf>,
    watcher_armed: bool,
}

impl Default for State {
    fn default() -> Self {
        Self {
            next_token: 1,
            tokens: HashMap::new(),
            watcher_record: None,
            watcher_armed: false,
        }
    }
}

fn state() -> &'static Mutex<State> {
    static STATE: OnceLock<Mutex<State>> = OnceLock::new();
    STATE.get_or_init(|| Mutex::new(State::default()))
}

fn lock() -> std::sync::MutexGuard<'static, State> {
    state().lock().unwrap_or_else(PoisonError::into_inner)
}

extern "C" fn devices_changed(
    _: sys::AudioObjectID,
    _: u32,
    _: *const sys::AudioObjectPropertyAddress,
    _: *mut c_void,
) -> sys::OSStatus {
    let record = lock().watcher_record.clone();
    if let Some(record) = record {
        restore(&record);
    }
    sys::NO_ERR
}

fn devices_address() -> sys::AudioObjectPropertyAddress {
    address(
        sys::K_AUDIO_HARDWARE_PROPERTY_DEVICES,
        sys::K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL,
        sys::K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN,
    )
}

fn arm_watcher_locked(st: &mut State, record: &Path) -> bool {
    st.watcher_record = Some(record.to_path_buf());
    if st.watcher_armed {
        return false;
    }
    let addr = devices_address();
    let status = unsafe {
        sys::AudioObjectAddPropertyListener(
            sys::K_AUDIO_OBJECT_SYSTEM_OBJECT,
            &addr,
            devices_changed,
            std::ptr::null_mut(),
        )
    };
    if status == sys::NO_ERR {
        st.watcher_armed = true;
        true
    } else {
        tracing::warn!(status, "could not install output reconnect listener");
        false
    }
}

fn stop_watcher_locked(st: &mut State) {
    st.watcher_record = None;
    if !st.watcher_armed {
        return;
    }
    st.watcher_armed = false;
    let addr = devices_address();
    unsafe {
        sys::AudioObjectRemovePropertyListener(
            sys::K_AUDIO_OBJECT_SYSTEM_OBJECT,
            &addr,
            devices_changed,
            std::ptr::null_mut(),
        );
    }
}

pub fn restore(record: &Path) {
    let mut st = lock();
    let active: HashSet<String> = st.tokens.values().cloned().collect();
    let pending = reconcile_pending(record, &active);
    if !pending.iter().any(|uid| !active.contains(uid)) {
        stop_watcher_locked(&mut st);
        return;
    }
    if arm_watcher_locked(&mut st, record) {
        let rechecked = reconcile_pending(record, &active);
        if !rechecked.iter().any(|uid| !active.contains(uid)) {
            stop_watcher_locked(&mut st);
        }
    }
}

fn reconcile_pending(record: &Path, active: &HashSet<String>) -> Vec<String> {
    let pending: Vec<String> = recorded(record)
        .into_iter()
        .filter(|uid| active.contains(uid) || !restore_device(uid))
        .collect();
    if let Err(error) = remember(&pending, record) {
        tracing::warn!(%error, "could not update the muted-output record");
    }
    pending
}

fn restore_device(uid: &str) -> bool {
    let Some(device) = device_by_uid(uid) else {
        tracing::info!(
            uid,
            "audio output left muted by an earlier run is not available"
        );
        return false;
    };
    let Some(muted) = is_muted(device) else {
        return false;
    };
    if !muted {
        return true;
    }
    if !set_muted(device, false) {
        tracing::warn!(
            uid,
            "could not unmute audio output left muted by an earlier run"
        );
        return false;
    }
    tracing::info!(uid, "unmuted audio output that an earlier run left muted");
    true
}

pub fn mute_if_audible(record: &Path) -> Option<u32> {
    let mut st = lock();
    let device = get_scalar::<sys::AudioObjectID>(
        sys::K_AUDIO_OBJECT_SYSTEM_OBJECT,
        sys::K_AUDIO_HARDWARE_PROPERTY_DEFAULT_OUTPUT_DEVICE,
        sys::K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL,
        sys::K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN,
    )?;
    if device == sys::K_AUDIO_OBJECT_UNKNOWN {
        return None;
    }
    let player = playing_process(device)?;
    if is_muted(device) != Some(false) {
        return None;
    }
    let uid = device_uid(device)?;
    let before = recorded(record);
    let mut next = before.clone();
    if !next.contains(&uid) {
        next.push(uid.clone());
    }
    if let Err(error) = remember(&next, record) {
        tracing::warn!(%error, "could not remember the muted output, so not muting");
        return None;
    }
    if !set_muted(device, true) {
        tracing::warn!(device, "could not mute audio output");
        if let Err(error) = remember(&before, record) {
            tracing::warn!(%error, "could not restore the muted-output record");
        }
        return None;
    }
    let token = insert_token(&mut st, uid);
    tracing::info!(device, player, "muted audio output");
    Some(token)
}

pub fn unmute(token: u32, record: &Path) -> bool {
    let mut st = lock();
    let Some(uid) = st.tokens.remove(&token) else {
        tracing::warn!(token, "unknown mute token");
        return false;
    };
    let active: HashSet<String> = st.tokens.values().cloned().collect();
    let finish = |st: &mut State| {
        let remaining: Vec<String> = recorded(record)
            .into_iter()
            .filter(|item| item != &uid || active.contains(item))
            .collect();
        if let Err(error) = remember(&remaining, record) {
            tracing::warn!(%error, "could not update the muted-output record");
        }
        if !remaining.iter().any(|item| !active.contains(item)) {
            stop_watcher_locked(st);
        }
    };
    if let Some(device) = device_by_uid(&uid)
        && set_muted(device, false)
    {
        finish(&mut st);
        return true;
    }
    tracing::warn!(uid, "could not unmute audio output; watching for reconnect");
    if arm_watcher_locked(&mut st, record) && restore_device(&uid) {
        finish(&mut st);
        return true;
    }
    false
}

fn insert_token(st: &mut State, uid: String) -> u32 {
    let mut token = st.next_token;
    while token == 0 || st.tokens.contains_key(&token) {
        token = token.wrapping_add(1);
    }
    st.next_token = token.wrapping_add(1);
    if st.next_token == 0 {
        st.next_token = 1;
    }
    st.tokens.insert(token, uid);
    token
}

fn recorded(record: &Path) -> Vec<String> {
    fs::read_to_string(record)
        .ok()
        .map(|text| {
            text.lines()
                .filter(|line| !line.is_empty())
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

fn remember(uids: &[String], record: &Path) -> std::io::Result<()> {
    if uids.is_empty() {
        return match fs::remove_file(record) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error),
        };
    }
    let tmp = record.with_extension("tmp");
    fs::write(&tmp, uids.join("\n"))?;
    fs::rename(tmp, record)
}

fn device_uid(device: sys::AudioObjectID) -> Option<String> {
    let mut cf: sys::CFStringRef = std::ptr::null();
    let addr = address(
        sys::K_AUDIO_DEVICE_PROPERTY_DEVICE_UID,
        sys::K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL,
        sys::K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN,
    );
    let mut size = std::mem::size_of::<sys::CFStringRef>() as u32;
    let status = unsafe {
        sys::AudioObjectGetPropertyData(
            device,
            &addr,
            0,
            std::ptr::null(),
            &mut size,
            (&mut cf as *mut sys::CFStringRef).cast::<c_void>(),
        )
    };
    if status != sys::NO_ERR || cf.is_null() {
        return None;
    }
    let _guard = sys::CFHandle(cf);
    sys::cf_string_to_rust(cf)
}

fn device_by_uid(uid: &str) -> Option<sys::AudioObjectID> {
    let cf = sys::cf_string(uid);
    let mut qualifier = cf.0;
    let mut device: sys::AudioObjectID = sys::K_AUDIO_OBJECT_UNKNOWN;
    let addr = address(
        sys::K_AUDIO_HARDWARE_PROPERTY_TRANSLATE_UID_TO_DEVICE,
        sys::K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL,
        sys::K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN,
    );
    let mut size = std::mem::size_of::<sys::AudioObjectID>() as u32;
    let status = unsafe {
        sys::AudioObjectGetPropertyData(
            sys::K_AUDIO_OBJECT_SYSTEM_OBJECT,
            &addr,
            std::mem::size_of::<sys::CFStringRef>() as u32,
            (&mut qualifier as *mut sys::CFStringRef).cast::<c_void>(),
            &mut size,
            (&mut device as *mut sys::AudioObjectID).cast::<c_void>(),
        )
    };
    (status == sys::NO_ERR && device != sys::K_AUDIO_OBJECT_UNKNOWN).then_some(device)
}

fn playing_process(device: sys::AudioObjectID) -> Option<String> {
    let self_pid = unsafe { sys::getpid() };
    let others: Vec<sys::AudioObjectID> = get_objects(
        sys::K_AUDIO_OBJECT_SYSTEM_OBJECT,
        sys::K_AUDIO_HARDWARE_PROPERTY_PROCESS_OBJECT_LIST,
        sys::K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL,
    )
    .into_iter()
    .filter(|&proc_id| {
        get_scalar::<i32>(
            proc_id,
            sys::K_AUDIO_PROCESS_PROPERTY_PID,
            sys::K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL,
            sys::K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN,
        ) != Some(self_pid)
            && get_scalar::<u32>(
                proc_id,
                sys::K_AUDIO_PROCESS_PROPERTY_IS_RUNNING_OUTPUT,
                sys::K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL,
                sys::K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN,
            ) == Some(1)
    })
    .collect();

    if let Some(&caller) = others.iter().find(|&&proc_id| {
        get_scalar::<u32>(
            proc_id,
            sys::K_AUDIO_PROCESS_PROPERTY_IS_RUNNING_INPUT,
            sys::K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL,
            sys::K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN,
        ) == Some(1)
    }) {
        tracing::info!(
            bundle_id = bundle_id(caller),
            "not muting: another process is recording and playing"
        );
        return None;
    }

    let &playing = others.iter().find(|&&proc_id| {
        get_objects(
            proc_id,
            sys::K_AUDIO_PROCESS_PROPERTY_DEVICES,
            sys::K_AUDIO_OBJECT_PROPERTY_SCOPE_OUTPUT,
        )
        .contains(&device)
    })?;
    Some(bundle_id(playing))
}

fn bundle_id(process: sys::AudioObjectID) -> String {
    let mut cf: sys::CFStringRef = std::ptr::null();
    let addr = address(
        sys::K_AUDIO_PROCESS_PROPERTY_BUNDLE_ID,
        sys::K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL,
        sys::K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN,
    );
    let mut size = std::mem::size_of::<sys::CFStringRef>() as u32;
    let status = unsafe {
        sys::AudioObjectGetPropertyData(
            process,
            &addr,
            0,
            std::ptr::null(),
            &mut size,
            (&mut cf as *mut sys::CFStringRef).cast::<c_void>(),
        )
    };
    if status != sys::NO_ERR || cf.is_null() {
        return "unknown".to_owned();
    }
    let _guard = sys::CFHandle(cf);
    sys::cf_string_to_rust(cf).unwrap_or_else(|| "unknown".to_owned())
}

fn get_objects(
    object: sys::AudioObjectID,
    selector: sys::AudioObjectPropertySelector,
    scope: sys::AudioObjectPropertyScope,
) -> Vec<sys::AudioObjectID> {
    let addr = address(selector, scope, sys::K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN);
    let mut size: u32 = 0;
    if unsafe { sys::AudioObjectGetPropertyDataSize(object, &addr, 0, std::ptr::null(), &mut size) }
        != sys::NO_ERR
    {
        return Vec::new();
    }
    let count = size as usize / std::mem::size_of::<sys::AudioObjectID>();
    let mut items = vec![0u32; count];
    if unsafe {
        sys::AudioObjectGetPropertyData(
            object,
            &addr,
            0,
            std::ptr::null(),
            &mut size,
            items.as_mut_ptr().cast::<c_void>(),
        )
    } != sys::NO_ERR
    {
        return Vec::new();
    }
    items.truncate(size as usize / std::mem::size_of::<sys::AudioObjectID>());
    items
}

fn is_muted(device: sys::AudioObjectID) -> Option<bool> {
    if has_settable_mute(device, sys::K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN)
        && let Some(main) = get_scalar::<u32>(
            device,
            sys::K_AUDIO_DEVICE_PROPERTY_MUTE,
            sys::K_AUDIO_OBJECT_PROPERTY_SCOPE_OUTPUT,
            sys::K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN,
        )
    {
        return Some(main == 1);
    }
    let channels: Vec<u32> = [1u32, 2u32]
        .into_iter()
        .filter_map(|elem| {
            get_scalar::<u32>(
                device,
                sys::K_AUDIO_DEVICE_PROPERTY_MUTE,
                sys::K_AUDIO_OBJECT_PROPERTY_SCOPE_OUTPUT,
                elem,
            )
        })
        .collect();
    (!channels.is_empty()).then(|| channels.contains(&1))
}

fn set_muted(device: sys::AudioObjectID, muted: bool) -> bool {
    if has_settable_mute(device, sys::K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN)
        && set_mute_element(device, muted, sys::K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN)
    {
        return true;
    }
    let channels: Vec<u32> = [1u32, 2u32]
        .into_iter()
        .filter(|&elem| has_settable_mute(device, elem))
        .collect();
    if channels.is_empty() {
        return false;
    }
    let mut changed = Vec::new();
    for channel in channels {
        if !set_mute_element(device, muted, channel) {
            if muted {
                for previous in changed {
                    let _ = set_mute_element(device, false, previous);
                }
            }
            return false;
        }
        changed.push(channel);
    }
    true
}

fn has_settable_mute(device: sys::AudioObjectID, element: sys::AudioObjectPropertyElement) -> bool {
    let addr = address(
        sys::K_AUDIO_DEVICE_PROPERTY_MUTE,
        sys::K_AUDIO_OBJECT_PROPERTY_SCOPE_OUTPUT,
        element,
    );
    if unsafe { sys::AudioObjectHasProperty(device, &addr) } == 0 {
        return false;
    }
    let mut settable: sys::Boolean = 0;
    let status = unsafe { sys::AudioObjectIsPropertySettable(device, &addr, &mut settable) };
    status == sys::NO_ERR && settable != 0
}

fn set_mute_element(
    device: sys::AudioObjectID,
    muted: bool,
    element: sys::AudioObjectPropertyElement,
) -> bool {
    let addr = address(
        sys::K_AUDIO_DEVICE_PROPERTY_MUTE,
        sys::K_AUDIO_OBJECT_PROPERTY_SCOPE_OUTPUT,
        element,
    );
    let value: u32 = u32::from(muted);
    unsafe {
        sys::AudioObjectSetPropertyData(
            device,
            &addr,
            0,
            std::ptr::null(),
            std::mem::size_of::<u32>() as u32,
            (&value as *const u32).cast::<c_void>(),
        ) == sys::NO_ERR
    }
}

fn get_scalar<T: Copy + Default>(
    object: sys::AudioObjectID,
    selector: sys::AudioObjectPropertySelector,
    scope: sys::AudioObjectPropertyScope,
    element: sys::AudioObjectPropertyElement,
) -> Option<T> {
    let addr = address(selector, scope, element);
    let mut value = T::default();
    let mut size = std::mem::size_of::<T>() as u32;
    let status = unsafe {
        sys::AudioObjectGetPropertyData(
            object,
            &addr,
            0,
            std::ptr::null(),
            &mut size,
            (&mut value as *mut T).cast::<c_void>(),
        )
    };
    (status == sys::NO_ERR).then_some(value)
}

fn address(
    selector: sys::AudioObjectPropertySelector,
    scope: sys::AudioObjectPropertyScope,
    element: sys::AudioObjectPropertyElement,
) -> sys::AudioObjectPropertyAddress {
    sys::AudioObjectPropertyAddress {
        selector,
        scope,
        element,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    static TEST_LOCK: OnceLock<Mutex<()>> = OnceLock::new();

    fn guard() -> std::sync::MutexGuard<'static, ()> {
        TEST_LOCK
            .get_or_init(|| Mutex::new(()))
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    #[test]
    fn recorded_device_not_connected_stays_recorded() {
        let _g = guard();
        let dir = tempfile::tempdir().unwrap();
        let record = dir.path().join(RECORD_NAME);
        fs::write(&record, "GreendaleStudyRoomF\nGreendaleLibrary").unwrap();
        restore(&record);
        stop_watcher_locked(&mut lock());
        assert_eq!(
            fs::read_to_string(&record).unwrap(),
            "GreendaleStudyRoomF\nGreendaleLibrary"
        );
    }

    #[test]
    fn unknown_mute_token_fails_without_removing_recorded_devices() {
        let _g = guard();
        let dir = tempfile::tempdir().unwrap();
        let record = dir.path().join(RECORD_NAME);
        fs::write(&record, "GreendaleStudyRoomF").unwrap();
        assert!(!unmute(999, &record));
        stop_watcher_locked(&mut lock());
        assert_eq!(fs::read_to_string(&record).unwrap(), "GreendaleStudyRoomF");
    }

    #[test]
    fn restore_preserves_active_session_mute_uid_without_arming_watcher() {
        let _g = guard();
        let dir = tempfile::tempdir().unwrap();
        let record = dir.path().join(RECORD_NAME);
        let token = insert_token(&mut lock(), "GreendaleActiveAudio".to_owned());
        fs::write(&record, "GreendaleActiveAudio").unwrap();
        restore(&record);
        let armed = lock().watcher_armed;
        lock().tokens.remove(&token);
        stop_watcher_locked(&mut lock());
        assert!(!armed);
        assert_eq!(fs::read_to_string(&record).unwrap(), "GreendaleActiveAudio");
    }
}
