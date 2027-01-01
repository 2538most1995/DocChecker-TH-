//! Native macOS Global Hotkeys via Carbon HIToolbox (`RegisterEventHotKey`)
//!
//! ข้อดีเหนือ NSEvent global monitor:
//! - ไม่ต้องขอสิทธิ์ Accessibility หรือ Input Monitoring
//! - กิน CPU 0.0% ตอนสแตนด์บาย (ระบบ macOS ปลุกเมื่อผู้ใช้กดชุดปุ่มลัดเท่านั้น)
//! - ทำงานได้แม้แป้นพิมพ์จะอยู่ภาษาไทย (ใช้ physical ANSI keycode)

#![cfg(target_os = "macos")]

use crate::shortcuts::{ShortcutAction, ShortcutConfig};
use std::ffi::c_void;
use std::ptr::null_mut;
use std::sync::Mutex;

type OSStatus = i32;
type EventTargetRef = *mut c_void;
type EventHandlerCallRef = *mut c_void;
type EventRef = *mut c_void;
type EventHandlerRef = *mut c_void;
type EventHotKeyRef = *mut c_void;

#[repr(C)]
#[derive(Clone, Copy)]
struct EventTypeSpec {
    event_class: u32,
    event_kind: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct EventHotKeyID {
    signature: u32,
    id: u32,
}

const K_EVENT_CLASS_KEYBOARD: u32 = u32::from_be_bytes(*b"keyb");
const K_EVENT_HOT_KEY_PRESSED: u32 = 5;
const K_EVENT_PARAM_DIRECT_OBJECT: u32 = u32::from_be_bytes(*b"----");
const TYPE_EVENT_HOT_KEY_ID: u32 = u32::from_be_bytes(*b"hkid");
const HOTKEY_SIGNATURE: u32 = u32::from_be_bytes(*b"DCHK");

#[link(name = "Carbon", kind = "framework")]
extern "C" {
    fn GetApplicationEventTarget() -> EventTargetRef;
    fn InstallEventHandler(
        in_target: EventTargetRef,
        in_handler: unsafe extern "C" fn(EventHandlerCallRef, EventRef, *mut c_void) -> OSStatus,
        in_num_types: u32,
        in_list: *const EventTypeSpec,
        in_user_data: *mut c_void,
        out_ref: *mut EventHandlerRef,
    ) -> OSStatus;
    fn GetEventParameter(
        in_event: EventRef,
        in_name: u32,
        in_desired_type: u32,
        out_actual_type: *mut u32,
        in_buffer_size: usize,
        out_actual_size: *mut usize,
        out_data: *mut c_void,
    ) -> OSStatus;
    fn RegisterEventHotKey(
        in_hot_key_code: u32,
        in_hot_key_modifiers: u32,
        in_hot_key_id: EventHotKeyID,
        in_target: EventTargetRef,
        in_options: u32,
        out_ref: *mut EventHotKeyRef,
    ) -> OSStatus;
    fn UnregisterEventHotKey(in_hot_key: EventHotKeyRef) -> OSStatus;
}

struct HotkeyState {
    handler_installed: bool,
    refs: Vec<usize>,
    callback: Option<Box<dyn Fn(ShortcutAction) + Send + Sync>>,
}

static STATE: Mutex<HotkeyState> = Mutex::new(HotkeyState {
    handler_installed: false,
    refs: Vec::new(),
    callback: None,
});

unsafe extern "C" fn hotkey_handler(
    _next_handler: EventHandlerCallRef,
    the_event: EventRef,
    _user_data: *mut c_void,
) -> OSStatus {
    let mut hk_id = EventHotKeyID {
        signature: 0,
        id: 0,
    };
    let status = GetEventParameter(
        the_event,
        K_EVENT_PARAM_DIRECT_OBJECT,
        TYPE_EVENT_HOT_KEY_ID,
        null_mut(),
        std::mem::size_of::<EventHotKeyID>(),
        null_mut(),
        &mut hk_id as *mut _ as *mut c_void,
    );
    if status == 0 && hk_id.signature == HOTKEY_SIGNATURE {
        let action = match hk_id.id {
            1 => Some(ShortcutAction::ToggleWindow),
            2 => Some(ShortcutAction::DetectActiveDoc),
            3 => Some(ShortcutAction::CheckClipboard),
            _ => None,
        };
        if let Some(act) = action {
            if let Ok(guard) = STATE.lock() {
                if let Some(cb) = guard.callback.as_ref() {
                    cb(act);
                }
            }
        }
    }
    0
}

/// ติดตั้ง handler และลงทะเบียน Global Hotkeys ตามค่าที่กำหนด (เรียกจาก Main Thread)
pub fn install_and_apply_macos_hotkeys(
    cfg: &ShortcutConfig,
    callback: impl Fn(ShortcutAction) + Send + Sync + 'static,
) -> Vec<String> {
    if let Ok(mut guard) = STATE.lock() {
        guard.callback = Some(Box::new(callback));
    }
    apply_macos_hotkeys(cfg)
}

/// อัปเดต Global Hotkeys แบบเรียลไทม์ไม่ต้องรีสตาร์ตแอป
pub fn apply_macos_hotkeys(cfg: &ShortcutConfig) -> Vec<String> {
    let mut warnings = Vec::new();
    let Ok(mut guard) = STATE.lock() else {
        return warnings;
    };

    unsafe {
        let target = GetApplicationEventTarget();
        if !guard.handler_installed {
            let spec = EventTypeSpec {
                event_class: K_EVENT_CLASS_KEYBOARD,
                event_kind: K_EVENT_HOT_KEY_PRESSED,
            };
            let mut out_handler: EventHandlerRef = null_mut();
            if InstallEventHandler(target, hotkey_handler, 1, &spec, null_mut(), &mut out_handler)
                == 0
            {
                guard.handler_installed = true;
            }
        }

        // ยกเลิกคีย์ลัดชุดเดิมก่อนลงทะเบียนใหม่
        for ptr in guard.refs.drain(..) {
            if ptr != 0 {
                let _ = UnregisterEventHotKey(ptr as EventHotKeyRef);
            }
        }

        let entries = [
            (1u32, ShortcutAction::ToggleWindow, &cfg.toggle_window),
            (2u32, ShortcutAction::DetectActiveDoc, &cfg.detect_active_doc),
            (3u32, ShortcutAction::CheckClipboard, &cfg.check_clipboard),
        ];

        for (id, action, spec) in entries {
            if !spec.enabled {
                continue;
            }
            if let Some((mods, kc)) = spec.to_macos_carbon_hotkey() {
                let mut out_ref: EventHotKeyRef = null_mut();
                let hk_id = EventHotKeyID {
                    signature: HOTKEY_SIGNATURE,
                    id,
                };
                let st = RegisterEventHotKey(kc, mods, hk_id, target, 0, &mut out_ref);
                if st == 0 && !out_ref.is_null() {
                    guard.refs.push(out_ref as usize);
                } else {
                    warnings.push(format!(
                        "คีย์ลัด \"{}\" ({}) ซ้ำกับระบบหรือแอปอื่น",
                        action.title_th(),
                        spec.display_label_macos()
                    ));
                }
            }
        }
    }

    warnings
}
