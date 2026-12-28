//! Minimal C FFI declarations for Apple system frameworks not covered by
//! `objc2-app-kit` / `objc2-foundation` (Carbon hotkeys, CGEvent taps, AX,
//! CoreAudio properties, CFPreferences, and libdispatch main-queue hop).

use std::ffi::{c_char, c_int, c_void};

pub type CFTypeRef = *const c_void;
pub type CFStringRef = *const c_void;
pub type CFDataRef = *const c_void;
pub type CFDictionaryRef = *const c_void;
pub type CFArrayRef = *const c_void;
pub type CFNumberRef = *const c_void;
pub type CFAllocatorRef = *const c_void;
pub type CFMachPortRef = *mut c_void;
pub type CFRunLoopRef = *mut c_void;
pub type CFRunLoopSourceRef = *mut c_void;
pub type CFIndex = isize;
pub type CFTypeID = usize;
pub type CFStringEncoding = u32;
pub type CFNumberType = isize;

pub type OSStatus = i32;
pub type OSType = u32;
pub type OptionBits = u32;
pub type Boolean = u8;

pub type CGEventRef = *mut c_void;
pub type CGEventSourceRef = *mut c_void;
pub type CGEventTapProxy = *mut c_void;
pub type CGEventType = u32;
pub type CGEventFlags = u64;
pub type CGEventMask = u64;
pub type CGKeyCode = u16;
pub type CGEventField = u32;

pub type AXUIElementRef = *mut c_void;
pub type AXValueRef = *mut c_void;
pub type AXError = i32;

pub type EventHandlerRef = *mut c_void;
pub type EventHotKeyRef = *mut c_void;
pub type EventTargetRef = *mut c_void;
pub type EventRef = *mut c_void;
pub type EventHandlerCallRef = *mut c_void;
pub type TISInputSourceRef = *mut c_void;

pub type AudioObjectID = u32;
pub type AudioObjectPropertySelector = u32;
pub type AudioObjectPropertyScope = u32;
pub type AudioObjectPropertyElement = u32;
pub type DispatchQueueRef = *mut c_void;

pub const K_CF_STRING_ENCODING_UTF8: CFStringEncoding = 0x0800_0100;
pub const K_CF_NUMBER_SINT64_TYPE: CFNumberType = 4;

pub const NO_ERR: OSStatus = 0;
pub const PARAM_ERR: OSStatus = -50;
pub const EVENT_NOT_HANDLED_ERR: OSStatus = -9874;

// Carbon virtual key codes
pub const KVK_ANSI_A: u16 = 0x00;
pub const KVK_ANSI_S: u16 = 0x01;
pub const KVK_ANSI_D: u16 = 0x02;
pub const KVK_ANSI_F: u16 = 0x03;
pub const KVK_ANSI_H: u16 = 0x04;
pub const KVK_ANSI_G: u16 = 0x05;
pub const KVK_ANSI_Z: u16 = 0x06;
pub const KVK_ANSI_X: u16 = 0x07;
pub const KVK_ANSI_C: u16 = 0x08;
pub const KVK_ANSI_V: u16 = 0x09;
pub const KVK_ISO_SECTION: u16 = 0x0A;
pub const KVK_ANSI_B: u16 = 0x0B;
pub const KVK_ANSI_Q: u16 = 0x0C;
pub const KVK_ANSI_W: u16 = 0x0D;
pub const KVK_ANSI_E: u16 = 0x0E;
pub const KVK_ANSI_R: u16 = 0x0F;
pub const KVK_ANSI_Y: u16 = 0x10;
pub const KVK_ANSI_T: u16 = 0x11;
pub const KVK_ANSI_1: u16 = 0x12;
pub const KVK_ANSI_2: u16 = 0x13;
pub const KVK_ANSI_3: u16 = 0x14;
pub const KVK_ANSI_4: u16 = 0x15;
pub const KVK_ANSI_6: u16 = 0x16;
pub const KVK_ANSI_5: u16 = 0x17;
pub const KVK_ANSI_EQUAL: u16 = 0x18;
pub const KVK_ANSI_9: u16 = 0x19;
pub const KVK_ANSI_7: u16 = 0x1A;
pub const KVK_ANSI_MINUS: u16 = 0x1B;
pub const KVK_ANSI_8: u16 = 0x1C;
pub const KVK_ANSI_0: u16 = 0x1D;
pub const KVK_ANSI_RIGHT_BRACKET: u16 = 0x1E;
pub const KVK_ANSI_O: u16 = 0x1F;
pub const KVK_ANSI_U: u16 = 0x20;
pub const KVK_ANSI_LEFT_BRACKET: u16 = 0x21;
pub const KVK_ANSI_I: u16 = 0x22;
pub const KVK_ANSI_P: u16 = 0x23;
pub const KVK_RETURN: u16 = 0x24;
pub const KVK_ANSI_L: u16 = 0x25;
pub const KVK_ANSI_J: u16 = 0x26;
pub const KVK_ANSI_QUOTE: u16 = 0x27;
pub const KVK_ANSI_K: u16 = 0x28;
pub const KVK_ANSI_SEMICOLON: u16 = 0x29;
pub const KVK_ANSI_BACKSLASH: u16 = 0x2A;
pub const KVK_ANSI_COMMA: u16 = 0x2B;
pub const KVK_ANSI_SLASH: u16 = 0x2C;
pub const KVK_ANSI_N: u16 = 0x2D;
pub const KVK_ANSI_M: u16 = 0x2E;
pub const KVK_ANSI_PERIOD: u16 = 0x2F;
pub const KVK_TAB: u16 = 0x30;
pub const KVK_SPACE: u16 = 0x31;
pub const KVK_ANSI_GRAVE: u16 = 0x32;
pub const KVK_DELETE: u16 = 0x33;
pub const KVK_ESCAPE: u16 = 0x35;
pub const KVK_RIGHT_COMMAND: u16 = 0x36;
pub const KVK_COMMAND: u16 = 0x37;
pub const KVK_SHIFT: u16 = 0x38;
pub const KVK_CAPS_LOCK: u16 = 0x39;
pub const KVK_OPTION: u16 = 0x3A;
pub const KVK_CONTROL: u16 = 0x3B;
pub const KVK_RIGHT_SHIFT: u16 = 0x3C;
pub const KVK_RIGHT_OPTION: u16 = 0x3D;
pub const KVK_RIGHT_CONTROL: u16 = 0x3E;
pub const KVK_FUNCTION: u16 = 0x3F;
pub const KVK_F17: u16 = 0x40;
pub const KVK_ANSI_KEYPAD_DECIMAL: u16 = 0x41;
pub const KVK_ANSI_KEYPAD_MULTIPLY: u16 = 0x43;
pub const KVK_ANSI_KEYPAD_PLUS: u16 = 0x45;
pub const KVK_ANSI_KEYPAD_CLEAR: u16 = 0x47;
pub const KVK_ANSI_KEYPAD_DIVIDE: u16 = 0x4B;
pub const KVK_ANSI_KEYPAD_ENTER: u16 = 0x4C;
pub const KVK_ANSI_KEYPAD_MINUS: u16 = 0x4E;
pub const KVK_F18: u16 = 0x4F;
pub const KVK_F19: u16 = 0x50;
pub const KVK_ANSI_KEYPAD_EQUALS: u16 = 0x51;
pub const KVK_ANSI_KEYPAD_0: u16 = 0x52;
pub const KVK_ANSI_KEYPAD_1: u16 = 0x53;
pub const KVK_ANSI_KEYPAD_2: u16 = 0x54;
pub const KVK_ANSI_KEYPAD_3: u16 = 0x55;
pub const KVK_ANSI_KEYPAD_4: u16 = 0x56;
pub const KVK_ANSI_KEYPAD_5: u16 = 0x57;
pub const KVK_ANSI_KEYPAD_6: u16 = 0x58;
pub const KVK_ANSI_KEYPAD_7: u16 = 0x59;
pub const KVK_F20: u16 = 0x5A;
pub const KVK_ANSI_KEYPAD_8: u16 = 0x5B;
pub const KVK_ANSI_KEYPAD_9: u16 = 0x5C;
pub const KVK_F5: u16 = 0x60;
pub const KVK_F6: u16 = 0x61;
pub const KVK_F7: u16 = 0x62;
pub const KVK_F3: u16 = 0x63;
pub const KVK_F8: u16 = 0x64;
pub const KVK_F9: u16 = 0x65;
pub const KVK_F11: u16 = 0x67;
pub const KVK_F13: u16 = 0x69;
pub const KVK_F16: u16 = 0x6A;
pub const KVK_F14: u16 = 0x6B;
pub const KVK_F10: u16 = 0x6D;
pub const KVK_F12: u16 = 0x6F;
pub const KVK_F15: u16 = 0x71;
pub const KVK_HELP: u16 = 0x72;
pub const KVK_HOME: u16 = 0x73;
pub const KVK_PAGE_UP: u16 = 0x74;
pub const KVK_FORWARD_DELETE: u16 = 0x75;
pub const KVK_F4: u16 = 0x76;
pub const KVK_END: u16 = 0x77;
pub const KVK_F2: u16 = 0x78;
pub const KVK_PAGE_DOWN: u16 = 0x79;
pub const KVK_F1: u16 = 0x7A;
pub const KVK_LEFT_ARROW: u16 = 0x7B;
pub const KVK_RIGHT_ARROW: u16 = 0x7C;
pub const KVK_DOWN_ARROW: u16 = 0x7D;
pub const KVK_UP_ARROW: u16 = 0x7E;

// Carbon modifier bits
pub const CMD_KEY: u32 = 1 << 8;
pub const SHIFT_KEY: u32 = 1 << 9;
pub const OPTION_KEY: u32 = 1 << 11;
pub const CONTROL_KEY: u32 = 1 << 12;

pub const K_EVENT_CLASS_KEYBOARD: OSType = u32::from_be_bytes(*b"keyb");
pub const K_EVENT_HOT_KEY_PRESSED: u32 = 5;
pub const K_EVENT_HOT_KEY_RELEASED: u32 = 6;
pub const K_EVENT_PARAM_DIRECT_OBJECT: OSType = u32::from_be_bytes(*b"----");
pub const TYPE_EVENT_HOT_KEY_ID: OSType = u32::from_be_bytes(*b"hkid");
pub const K_UC_KEY_ACTION_DISPLAY: u16 = 3;
pub const K_UC_KEY_TRANSLATE_NO_DEAD_KEYS_BIT: OptionBits = 1 << 0;

// CGEvent constants
pub const K_CG_EVENT_KEY_DOWN: CGEventType = 10;
pub const K_CG_EVENT_FLAGS_CHANGED: CGEventType = 12;
pub const K_CG_EVENT_TAP_DISABLED_BY_TIMEOUT: CGEventType = 0xFFFF_FFFE;
pub const K_CG_EVENT_TAP_DISABLED_BY_USER_INPUT: CGEventType = 0xFFFF_FFFF;
pub const K_CG_EVENT_MASK_KEY_DOWN: CGEventMask = 1 << 10;
pub const K_CG_EVENT_MASK_FLAGS_CHANGED: CGEventMask = 1 << 12;

pub const K_CG_EVENT_FLAG_MASK_ALPHA_SHIFT: CGEventFlags = 0x0001_0000;
pub const K_CG_EVENT_FLAG_MASK_SHIFT: CGEventFlags = 0x0002_0000;
pub const K_CG_EVENT_FLAG_MASK_CONTROL: CGEventFlags = 0x0004_0000;
pub const K_CG_EVENT_FLAG_MASK_ALTERNATE: CGEventFlags = 0x0008_0000;
pub const K_CG_EVENT_FLAG_MASK_COMMAND: CGEventFlags = 0x0010_0000;
pub const K_CG_EVENT_FLAG_MASK_SECONDARY_FN: CGEventFlags = 0x0080_0000;

pub const K_CG_KEYBOARD_EVENT_KEYCODE: CGEventField = 9;
pub const K_CG_EVENT_TARGET_UNIX_PROCESS_ID: CGEventField = 40;

pub const K_CG_HID_EVENT_TAP: u32 = 0;
pub const K_CG_ANNOTATED_SESSION_EVENT_TAP: u32 = 2;
pub const K_CG_TAIL_APPEND_EVENT_TAP: u32 = 1;
pub const K_CG_EVENT_TAP_OPTION_DEFAULT: u32 = 0;
pub const K_CG_EVENT_SOURCE_STATE_HID_SYSTEM_STATE: i32 = 1;

pub const K_CG_WINDOW_LIST_OPTION_ON_SCREEN_ONLY: u32 = 1 << 0;
pub const K_CG_WINDOW_LIST_EXCLUDE_DESKTOP_ELEMENTS: u32 = 1 << 4;
pub const K_CG_NULL_WINDOW_ID: u32 = 0;

// AX constants
pub const K_AX_ERROR_SUCCESS: AXError = 0;
pub const K_AX_ERROR_ATTRIBUTE_UNSUPPORTED: AXError = -25205;
pub const K_AX_ERROR_NO_VALUE: AXError = -25212;
pub const K_AX_VALUE_TYPE_CF_RANGE: u32 = 4;

// CoreAudio constants
pub const K_AUDIO_OBJECT_SYSTEM_OBJECT: AudioObjectID = 1;
pub const K_AUDIO_OBJECT_UNKNOWN: AudioObjectID = 0;
pub const K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL: AudioObjectPropertyScope =
    u32::from_be_bytes(*b"glob");
pub const K_AUDIO_OBJECT_PROPERTY_SCOPE_OUTPUT: AudioObjectPropertyScope =
    u32::from_be_bytes(*b"outp");
pub const K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN: AudioObjectPropertyElement = 0;
pub const K_AUDIO_HARDWARE_PROPERTY_DEVICES: AudioObjectPropertySelector =
    u32::from_be_bytes(*b"dev#");
pub const K_AUDIO_HARDWARE_PROPERTY_DEFAULT_OUTPUT_DEVICE: AudioObjectPropertySelector =
    u32::from_be_bytes(*b"dOut");
pub const K_AUDIO_HARDWARE_PROPERTY_TRANSLATE_UID_TO_DEVICE: AudioObjectPropertySelector =
    u32::from_be_bytes(*b"uidd");
pub const K_AUDIO_HARDWARE_PROPERTY_PROCESS_OBJECT_LIST: AudioObjectPropertySelector =
    u32::from_be_bytes(*b"prs#");
pub const K_AUDIO_DEVICE_PROPERTY_DEVICE_UID: AudioObjectPropertySelector =
    u32::from_be_bytes(*b"uid ");
pub const K_AUDIO_DEVICE_PROPERTY_MUTE: AudioObjectPropertySelector = u32::from_be_bytes(*b"mute");
pub const K_AUDIO_PROCESS_PROPERTY_PID: AudioObjectPropertySelector = u32::from_be_bytes(*b"ppid");
pub const K_AUDIO_PROCESS_PROPERTY_IS_RUNNING_OUTPUT: AudioObjectPropertySelector =
    u32::from_be_bytes(*b"piro");
pub const K_AUDIO_PROCESS_PROPERTY_IS_RUNNING_INPUT: AudioObjectPropertySelector =
    u32::from_be_bytes(*b"piri");
pub const K_AUDIO_PROCESS_PROPERTY_DEVICES: AudioObjectPropertySelector =
    u32::from_be_bytes(*b"pdv#");
pub const K_AUDIO_PROCESS_PROPERTY_BUNDLE_ID: AudioObjectPropertySelector =
    u32::from_be_bytes(*b"pbid");

// Media key constants (IOKit/hidsystem/ev_keymap.h)
pub const NX_KEYTYPE_PLAY: i32 = 16;
pub const NX_KEYDOWN: i32 = 0x0A;
pub const NX_KEYUP: i32 = 0x0B;
pub const NX_SUBTYPE_AUX_CONTROL_BUTTONS: i16 = 8;

pub const RTLD_LAZY: c_int = 1;

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct EventTypeSpec {
    pub event_class: OSType,
    pub event_kind: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct EventHotKeyID {
    pub signature: OSType,
    pub id: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CFRange {
    pub location: CFIndex,
    pub length: CFIndex,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CGPoint {
    pub x: f64,
    pub y: f64,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CGSize {
    pub width: f64,
    pub height: f64,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CGRect {
    pub origin: CGPoint,
    pub size: CGSize,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AudioObjectPropertyAddress {
    pub selector: AudioObjectPropertySelector,
    pub scope: AudioObjectPropertyScope,
    pub element: AudioObjectPropertyElement,
}

#[repr(C)]
pub struct CFDictionaryKeyCallBacks([u8; 0]);
#[repr(C)]
pub struct CFDictionaryValueCallBacks([u8; 0]);
#[repr(C)]
pub struct DispatchObjectS([u8; 0]);

pub type EventHandlerUPP = extern "C" fn(EventHandlerCallRef, EventRef, *mut c_void) -> OSStatus;
pub type CGEventTapCallBack =
    extern "C" fn(CGEventTapProxy, CGEventType, CGEventRef, *mut c_void) -> CGEventRef;
pub type AudioObjectPropertyListenerProc =
    extern "C" fn(AudioObjectID, u32, *const AudioObjectPropertyAddress, *mut c_void) -> OSStatus;

unsafe extern "C" {
    // CoreFoundation
    pub static kCFTypeDictionaryKeyCallBacks: CFDictionaryKeyCallBacks;
    pub static kCFTypeDictionaryValueCallBacks: CFDictionaryValueCallBacks;
    pub static kCFBooleanTrue: CFTypeRef;
    pub static kCFRunLoopCommonModes: CFStringRef;

    pub fn CFRelease(cf: CFTypeRef);
    pub fn CFGetTypeID(cf: CFTypeRef) -> CFTypeID;
    pub fn CFStringCreateWithBytes(
        alloc: CFAllocatorRef,
        bytes: *const u8,
        num_bytes: CFIndex,
        encoding: CFStringEncoding,
        is_external_representation: Boolean,
    ) -> CFStringRef;
    pub fn CFStringGetLength(the_string: CFStringRef) -> CFIndex;
    pub fn CFStringGetMaximumSizeForEncoding(
        length: CFIndex,
        encoding: CFStringEncoding,
    ) -> CFIndex;
    pub fn CFStringGetCString(
        the_string: CFStringRef,
        buffer: *mut c_char,
        buffer_size: CFIndex,
        encoding: CFStringEncoding,
    ) -> Boolean;
    pub fn CFStringGetTypeID() -> CFTypeID;
    pub fn CFNumberGetValue(
        number: CFNumberRef,
        the_type: CFNumberType,
        value_ptr: *mut c_void,
    ) -> Boolean;
    pub fn CFNumberGetTypeID() -> CFTypeID;
    pub fn CFDataGetBytePtr(the_data: CFDataRef) -> *const u8;
    pub fn CFArrayGetCount(the_array: CFArrayRef) -> CFIndex;
    pub fn CFArrayGetValueAtIndex(the_array: CFArrayRef, idx: CFIndex) -> CFTypeRef;
    pub fn CFDictionaryCreate(
        allocator: CFAllocatorRef,
        keys: *const CFTypeRef,
        values: *const CFTypeRef,
        num_values: CFIndex,
        key_callbacks: *const CFDictionaryKeyCallBacks,
        value_callbacks: *const CFDictionaryValueCallBacks,
    ) -> CFDictionaryRef;
    pub fn CFDictionaryGetValue(the_dict: CFDictionaryRef, key: CFTypeRef) -> CFTypeRef;
    pub fn CFPreferencesAppSynchronize(application_id: CFStringRef) -> Boolean;
    pub fn CFPreferencesCopyAppValue(key: CFStringRef, application_id: CFStringRef) -> CFTypeRef;
    pub fn CFMachPortCreateRunLoopSource(
        allocator: CFAllocatorRef,
        port: CFMachPortRef,
        order: CFIndex,
    ) -> CFRunLoopSourceRef;
    pub fn CFMachPortInvalidate(port: CFMachPortRef);
    pub fn CFRunLoopGetMain() -> CFRunLoopRef;
    pub fn CFRunLoopAddSource(rl: CFRunLoopRef, source: CFRunLoopSourceRef, mode: CFStringRef);
    pub fn CFRunLoopRemoveSource(rl: CFRunLoopRef, source: CFRunLoopSourceRef, mode: CFStringRef);

    // CoreGraphics
    pub fn CGEventTapCreate(
        tap: u32,
        place: u32,
        options: u32,
        events_of_interest: CGEventMask,
        callback: CGEventTapCallBack,
        user_info: *mut c_void,
    ) -> CFMachPortRef;
    pub fn CGEventTapEnable(tap: CFMachPortRef, enable: bool);
    pub fn CGEventTapIsEnabled(tap: CFMachPortRef) -> bool;
    pub fn CGEventCreateKeyboardEvent(
        source: CGEventSourceRef,
        virtual_key: CGKeyCode,
        key_down: bool,
    ) -> CGEventRef;
    pub fn CGEventSourceCreate(state_id: i32) -> CGEventSourceRef;
    pub fn CGEventGetFlags(event: CGEventRef) -> CGEventFlags;
    pub fn CGEventSetFlags(event: CGEventRef, flags: CGEventFlags);
    pub fn CGEventGetIntegerValueField(event: CGEventRef, field: CGEventField) -> i64;
    pub fn CGEventKeyboardSetUnicodeString(
        event: CGEventRef,
        string_length: usize,
        unicode_string: *const u16,
    );
    #[cfg(test)]
    pub fn CGEventKeyboardGetUnicodeString(
        event: CGEventRef,
        max_string_length: usize,
        actual_string_length: *mut usize,
        unicode_string: *mut u16,
    );
    pub fn CGEventPost(tap: u32, event: CGEventRef);
    pub fn CGEventPostToPid(pid: i32, event: CGEventRef);
    pub fn CGWindowListCopyWindowInfo(option: u32, relative_to_window: u32) -> CFArrayRef;
    pub fn CGRectMakeWithDictionaryRepresentation(dict: CFDictionaryRef, rect: *mut CGRect)
    -> bool;

    // ApplicationServices / AX
    pub static kAXTrustedCheckOptionPrompt: CFStringRef;
    pub fn AXIsProcessTrusted() -> bool;
    pub fn AXIsProcessTrustedWithOptions(options: CFDictionaryRef) -> bool;
    pub fn AXUIElementGetTypeID() -> CFTypeID;
    pub fn AXUIElementCreateSystemWide() -> AXUIElementRef;
    pub fn AXUIElementCreateApplication(pid: i32) -> AXUIElementRef;
    pub fn AXUIElementSetMessagingTimeout(
        element: AXUIElementRef,
        timeout_in_seconds: f32,
    ) -> AXError;
    pub fn AXUIElementCopyAttributeValue(
        element: AXUIElementRef,
        attribute: CFStringRef,
        value: *mut CFTypeRef,
    ) -> AXError;
    pub fn AXUIElementIsAttributeSettable(
        element: AXUIElementRef,
        attribute: CFStringRef,
        settable: *mut Boolean,
    ) -> AXError;
    pub fn AXUIElementSetAttributeValue(
        element: AXUIElementRef,
        attribute: CFStringRef,
        value: CFTypeRef,
    ) -> AXError;
    pub fn AXUIElementGetPid(element: AXUIElementRef, pid: *mut i32) -> AXError;
    pub fn AXValueGetTypeID() -> CFTypeID;
    pub fn AXValueCreate(the_type: u32, value_ptr: *const c_void) -> AXValueRef;
    pub fn AXValueGetValue(value: AXValueRef, the_type: u32, value_ptr: *mut c_void) -> bool;

    // Carbon HIToolbox
    pub static kTISPropertyUnicodeKeyLayoutData: CFStringRef;
    #[cfg(test)]
    pub static kTISPropertyInputSourceID: CFStringRef;
    pub fn GetApplicationEventTarget() -> EventTargetRef;
    pub fn InstallEventHandler(
        target: EventTargetRef,
        handler: EventHandlerUPP,
        num_types: usize,
        list: *const EventTypeSpec,
        user_data: *mut c_void,
        out_ref: *mut EventHandlerRef,
    ) -> OSStatus;
    pub fn RemoveEventHandler(handler_ref: EventHandlerRef) -> OSStatus;
    pub fn RegisterEventHotKey(
        hot_key_code: u32,
        hot_key_modifiers: u32,
        hot_key_id: EventHotKeyID,
        target: EventTargetRef,
        options: OptionBits,
        out_ref: *mut EventHotKeyRef,
    ) -> OSStatus;
    pub fn UnregisterEventHotKey(hot_key: EventHotKeyRef) -> OSStatus;
    pub fn GetEventParameter(
        event: EventRef,
        name: OSType,
        desired_type: OSType,
        actual_type: *mut OSType,
        buffer_size: usize,
        actual_size: *mut usize,
        out_data: *mut c_void,
    ) -> OSStatus;
    pub fn GetEventKind(event: EventRef) -> u32;
    pub fn LMGetKbdType() -> u8;
    pub fn TISCopyCurrentKeyboardLayoutInputSource() -> TISInputSourceRef;
    pub fn TISCopyCurrentASCIICapableKeyboardLayoutInputSource() -> TISInputSourceRef;
    #[cfg(test)]
    pub fn TISCreateInputSourceList(
        properties: CFDictionaryRef,
        include_all_installed: Boolean,
    ) -> CFArrayRef;
    pub fn TISGetInputSourceProperty(
        source: TISInputSourceRef,
        property_key: CFStringRef,
    ) -> *const c_void;
    pub fn UCKeyTranslate(
        key_layout_ptr: *const c_void,
        virtual_key_code: u16,
        key_action: u16,
        modifier_key_state: u32,
        keyboard_type: u32,
        key_translate_options: OptionBits,
        dead_key_state: *mut u32,
        max_string_length: usize,
        actual_string_length: *mut usize,
        unicode_string: *mut u16,
    ) -> OSStatus;

    // CoreAudio
    pub fn AudioObjectHasProperty(
        object_id: AudioObjectID,
        address: *const AudioObjectPropertyAddress,
    ) -> Boolean;
    pub fn AudioObjectIsPropertySettable(
        object_id: AudioObjectID,
        address: *const AudioObjectPropertyAddress,
        is_settable: *mut Boolean,
    ) -> OSStatus;
    pub fn AudioObjectGetPropertyDataSize(
        object_id: AudioObjectID,
        address: *const AudioObjectPropertyAddress,
        qualifier_data_size: u32,
        qualifier_data: *const c_void,
        out_data_size: *mut u32,
    ) -> OSStatus;
    pub fn AudioObjectGetPropertyData(
        object_id: AudioObjectID,
        address: *const AudioObjectPropertyAddress,
        qualifier_data_size: u32,
        qualifier_data: *const c_void,
        io_data_size: *mut u32,
        out_data: *mut c_void,
    ) -> OSStatus;
    pub fn AudioObjectSetPropertyData(
        object_id: AudioObjectID,
        address: *const AudioObjectPropertyAddress,
        qualifier_data_size: u32,
        qualifier_data: *const c_void,
        data_size: u32,
        data: *const c_void,
    ) -> OSStatus;
    pub fn AudioObjectAddPropertyListener(
        object_id: AudioObjectID,
        address: *const AudioObjectPropertyAddress,
        listener: AudioObjectPropertyListenerProc,
        client_data: *mut c_void,
    ) -> OSStatus;
    pub fn AudioObjectRemovePropertyListener(
        object_id: AudioObjectID,
        address: *const AudioObjectPropertyAddress,
        listener: AudioObjectPropertyListenerProc,
        client_data: *mut c_void,
    ) -> OSStatus;

    // libdispatch / dlfcn / POSIX
    pub static _dispatch_main_q: DispatchObjectS;
    pub fn dispatch_async_f(
        queue: DispatchQueueRef,
        context: *mut c_void,
        work: extern "C" fn(*mut c_void),
    );
    pub fn dlopen(filename: *const c_char, flag: c_int) -> *mut c_void;
    pub fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
    pub fn kill(pid: c_int, sig: c_int) -> c_int;
    pub fn getpid() -> c_int;
}

/// Owned wrapper for a CoreFoundation object released on drop.
pub struct CFHandle(pub CFTypeRef);

impl Drop for CFHandle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { CFRelease(self.0) };
        }
    }
}

pub fn cf_string(s: &str) -> CFHandle {
    let ptr = unsafe {
        CFStringCreateWithBytes(
            std::ptr::null(),
            s.as_ptr(),
            s.len() as CFIndex,
            K_CF_STRING_ENCODING_UTF8,
            0,
        )
    };
    CFHandle(ptr)
}

pub fn cf_string_to_rust(cf: CFTypeRef) -> Option<String> {
    if cf.is_null() || unsafe { CFGetTypeID(cf) != CFStringGetTypeID() } {
        return None;
    }
    let len = unsafe { CFStringGetLength(cf) };
    let cap = unsafe { CFStringGetMaximumSizeForEncoding(len, K_CF_STRING_ENCODING_UTF8) } + 1;
    let mut buf = vec![0u8; cap.max(1) as usize];
    let ok = unsafe {
        CFStringGetCString(
            cf,
            buf.as_mut_ptr().cast::<c_char>(),
            buf.len() as CFIndex,
            K_CF_STRING_ENCODING_UTF8,
        )
    };
    if ok == 0 {
        return None;
    }
    let end = buf.iter().position(|b| *b == 0).unwrap_or(buf.len());
    String::from_utf8(buf[..end].to_vec()).ok()
}

pub fn cf_number_to_i64(cf: CFTypeRef) -> Option<i64> {
    if cf.is_null() || unsafe { CFGetTypeID(cf) != CFNumberGetTypeID() } {
        return None;
    }
    let mut val: i64 = 0;
    let ok = unsafe {
        CFNumberGetValue(
            cf,
            K_CF_NUMBER_SINT64_TYPE,
            (&mut val as *mut i64).cast::<c_void>(),
        )
    };
    (ok != 0).then_some(val)
}

/// Schedules a Rust closure on macOS's main dispatch queue.
pub fn dispatch_main(task: impl FnOnce() + Send + 'static) {
    extern "C" fn trampoline(ctx: *mut c_void) {
        let task = unsafe { Box::from_raw(ctx.cast::<Box<dyn FnOnce() + Send>>()) };
        task();
    }
    let boxed: Box<Box<dyn FnOnce() + Send>> = Box::new(Box::new(task));
    let ctx = Box::into_raw(boxed).cast::<c_void>();
    unsafe {
        let queue = std::ptr::addr_of!(_dispatch_main_q)
            .cast_mut()
            .cast::<c_void>();
        dispatch_async_f(queue, ctx, trampoline);
    }
}
