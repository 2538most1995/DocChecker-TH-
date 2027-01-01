//! Native Windows System Tray (Notification Area) & Startup Registry Helper
//!
//! 100% Pure Rust + Built-in Win32 DLLs (`user32.dll`, `shell32.dll`, `kernel32.dll`, `advapi32.dll`)
//! - โหลดไอคอนจาก PE Resource #1 (`icons/icon.ico`) ด้วยขนาด DPI จริงของระบบ
//! - กดปิดหน้าต่าง (`X`) แล้วซ่อนลงถาดมุมขวาล่าง ทำงานเบื้องหลังกิน CPU 0.0%
//! - คลิกซ้ายไอคอนถาดเพื่อเปิด/ซ่อนหน้าต่างทันที · คลิกขวาเพื่อเปิดเมนูภาษาไทย + ตั้งค่าเปิดพร้อม Windows

#![cfg(target_os = "windows")]

use crate::shortcuts::{ShortcutAction, ShortcutConfig};
use iced::futures::channel::mpsc::UnboundedSender;
use std::ffi::c_void;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::{Mutex, OnceLock};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayCommand {
    ToggleShowHide,
    DetectActiveApp,
    ClipboardCheck,
    StartupToggled(bool),
    Quit,
}

static TRAY_SENDER: OnceLock<UnboundedSender<TrayCommand>> = OnceLock::new();
static TRAY_HWND: AtomicIsize = AtomicIsize::new(0);
static TRAY_STARTED: AtomicBool = AtomicBool::new(false);
static TRAY_BALLOON_SHOWN: AtomicBool = AtomicBool::new(false);
static TASKBAR_CREATED_MSG: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
static HOTKEY_CONFIG: OnceLock<Mutex<ShortcutConfig>> = OnceLock::new();
static HOTKEY_WARNINGS: OnceLock<Mutex<Vec<String>>> = OnceLock::new();

const WM_DESTROY: u32 = 0x0002;
const WM_COMMAND: u32 = 0x0111;
const WM_HOTKEY: u32 = 0x0312;
const WM_APP: u32 = 0x8000;
const WM_TRAYICON: u32 = WM_APP + 1;
const WM_RELOAD_HOTKEYS: u32 = WM_APP + 2;
const WM_LBUTTONUP: u32 = 0x0202;
const WM_LBUTTONDBLCLK: u32 = 0x0203;
const WM_RBUTTONUP: u32 = 0x0205;
const WM_CONTEXTMENU: u32 = 0x007B;

const IDH_TOGGLE: i32 = 2001;
const IDH_DETECT: i32 = 2002;
const IDH_CLIPBOARD: i32 = 2003;

const NIM_ADD: u32 = 0x0000_0000;
const NIM_MODIFY: u32 = 0x0000_0001;
const NIM_DELETE: u32 = 0x0000_0002;
const NIF_MESSAGE: u32 = 0x0000_0001;
const NIF_ICON: u32 = 0x0000_0002;
const NIF_TIP: u32 = 0x0000_0004;
const NIF_INFO: u32 = 0x0000_0010;
const NIIF_INFO: u32 = 0x0000_0001;

const IMAGE_ICON: u32 = 1;
const LR_DEFAULTCOLOR: u32 = 0x0000;
const SM_CXSMICON: i32 = 49;
const SM_CYSMICON: i32 = 50;

const MF_STRING: u32 = 0x0000_0000;
const MF_CHECKED: u32 = 0x0000_0008;
const MF_SEPARATOR: u32 = 0x0000_0800;
const TPM_RIGHTALIGN: u32 = 0x0008;
const TPM_BOTTOMALIGN: u32 = 0x0020;
const TPM_RETURNCMD: u32 = 0x0100;
const TPM_NONOTIFY: u32 = 0x0080;

const IDM_TOGGLE: usize = 1001;
const IDM_DETECT: usize = 1002;
const IDM_CLIPBOARD: usize = 1003;
const IDM_STARTUP: usize = 1004;
const IDM_QUIT: usize = 1005;

const HKEY_CURRENT_USER: isize = 0x8000_0001u32 as i32 as isize;
const KEY_READ: u32 = 0x20019;
const KEY_SET_VALUE: u32 = 0x0002;
const REG_SZ: u32 = 1;
const ERROR_SUCCESS: i32 = 0;

const CF_UNICODETEXT: u32 = 13;
const GMEM_MOVEABLE: u32 = 0x0002;

#[repr(C)]
#[derive(Clone, Copy)]
struct Point {
    x: i32,
    y: i32,
}

#[repr(C)]
struct Msg {
    hwnd: *mut c_void,
    message: u32,
    w_param: usize,
    l_param: isize,
    time: u32,
    pt: Point,
}

#[repr(C)]
struct WndClassExW {
    cb_size: u32,
    style: u32,
    lpfn_wnd_proc: unsafe extern "system" fn(*mut c_void, u32, usize, isize) -> isize,
    cb_cls_extra: i32,
    cb_wnd_extra: i32,
    h_instance: *mut c_void,
    h_icon: *mut c_void,
    h_cursor: *mut c_void,
    hbr_background: *mut c_void,
    lpsz_menu_name: *const u16,
    lpsz_class_name: *const u16,
    h_icon_sm: *mut c_void,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Guid {
    data1: u32,
    data2: u16,
    data3: u16,
    data4: [u8; 8],
}

#[repr(C)]
struct NotifyIconDataW {
    cb_size: u32,
    hwnd: *mut c_void,
    u_id: u32,
    u_flags: u32,
    u_callback_message: u32,
    h_icon: *mut c_void,
    sz_tip: [u16; 128],
    dw_state: u32,
    dw_state_mask: u32,
    sz_info: [u16; 256],
    u_timeout_or_version: u32,
    sz_info_title: [u16; 64],
    dw_info_flags: u32,
    guid_item: Guid,
    h_balloon_icon: *mut c_void,
}

#[link(name = "kernel32")]
extern "system" {
    fn GetModuleHandleW(lp_module_name: *const u16) -> *mut c_void;
    fn GlobalAlloc(u_flags: u32, dw_bytes: usize) -> *mut c_void;
    fn GlobalLock(h_mem: *mut c_void) -> *mut c_void;
    fn GlobalUnlock(h_mem: *mut c_void) -> i32;
    fn GlobalFree(h_mem: *mut c_void) -> *mut c_void;
}

#[link(name = "user32")]
extern "system" {
    fn RegisterClassExW(wnd_class: *const WndClassExW) -> u16;
    fn CreateWindowExW(
        dw_ex_style: u32,
        lp_class_name: *const u16,
        lp_window_name: *const u16,
        dw_style: u32,
        x: i32,
        y: i32,
        n_width: i32,
        n_height: i32,
        hwnd_parent: *mut c_void,
        h_menu: *mut c_void,
        h_instance: *mut c_void,
        lp_param: *mut c_void,
    ) -> *mut c_void;
    fn DefWindowProcW(hwnd: *mut c_void, msg: u32, w_param: usize, l_param: isize) -> isize;
    fn GetMessageW(
        lp_msg: *mut Msg,
        hwnd: *mut c_void,
        w_msg_filter_min: u32,
        w_msg_filter_max: u32,
    ) -> i32;
    fn TranslateMessage(lp_msg: *const Msg) -> i32;
    fn DispatchMessageW(lp_msg: *const Msg) -> isize;
    fn PostQuitMessage(n_exit_code: i32);
    fn PostMessageW(hwnd: *mut c_void, msg: u32, w_param: usize, l_param: isize) -> i32;
    fn SendMessageW(hwnd: *mut c_void, msg: u32, w_param: usize, l_param: isize) -> isize;
    fn RegisterHotKey(hwnd: *mut c_void, id: i32, fs_modifiers: u32, vk: u32) -> i32;
    fn UnregisterHotKey(hwnd: *mut c_void, id: i32) -> i32;
    fn DestroyWindow(hwnd: *mut c_void) -> i32;
    fn RegisterWindowMessageW(lp_string: *const u16) -> u32;
    fn GetSystemMetrics(n_index: i32) -> i32;
    fn LoadImageW(
        h_inst: *mut c_void,
        name: *const u16,
        r#type: u32,
        cx: i32,
        cy: i32,
        fu_load: u32,
    ) -> *mut c_void;
    fn LoadIconW(h_inst: *mut c_void, lp_icon_name: *const u16) -> *mut c_void;
    fn CreatePopupMenu() -> *mut c_void;
    fn AppendMenuW(
        h_menu: *mut c_void,
        u_flags: u32,
        u_id_new_item: usize,
        lp_new_item: *const u16,
    ) -> i32;
    fn TrackPopupMenu(
        h_menu: *mut c_void,
        u_flags: u32,
        x: i32,
        y: i32,
        n_reserved: i32,
        hwnd: *mut c_void,
        prc_rect: *const c_void,
    ) -> i32;
    fn DestroyMenu(h_menu: *mut c_void) -> i32;
    fn GetCursorPos(lp_point: *mut Point) -> i32;
    fn SetForegroundWindow(hwnd: *mut c_void) -> i32;
    fn OpenClipboard(h_wnd_new_owner: *mut c_void) -> i32;
    fn CloseClipboard() -> i32;
    fn EmptyClipboard() -> i32;
    fn GetClipboardData(u_format: u32) -> *mut c_void;
    fn SetClipboardData(u_format: u32, h_mem: *mut c_void) -> *mut c_void;
}

#[link(name = "shell32")]
extern "system" {
    fn Shell_NotifyIconW(dw_message: u32, lp_data: *const NotifyIconDataW) -> i32;
}

#[link(name = "advapi32")]
extern "system" {
    fn RegOpenKeyExW(
        h_key: isize,
        lp_sub_key: *const u16,
        ul_options: u32,
        sam_desired: u32,
        phk_result: *mut isize,
    ) -> i32;
    fn RegQueryValueExW(
        h_key: isize,
        lp_value_name: *const u16,
        lp_reserved: *mut u32,
        lp_type: *mut u32,
        lp_data: *mut u8,
        lpcb_data: *mut u32,
    ) -> i32;
    fn RegSetValueExW(
        h_key: isize,
        lp_value_name: *const u16,
        reserved: u32,
        dw_type: u32,
        lp_data: *const u8,
        cb_data: u32,
    ) -> i32;
    fn RegDeleteValueW(h_key: isize, lp_value_name: *const u16) -> i32;
    fn RegCloseKey(h_key: isize) -> i32;
}

fn to_wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn copy_wide_buf<const N: usize>(s: &str) -> [u16; N] {
    let mut buf = [0u16; N];
    for (dst, src) in buf.iter_mut().take(N - 1).zip(s.encode_utf16()) {
        *dst = src;
    }
    buf
}

fn load_tray_icon_handle(h_inst: *mut c_void) -> *mut c_void {
    unsafe {
        let cx = GetSystemMetrics(SM_CXSMICON).max(16);
        let cy = GetSystemMetrics(SM_CYSMICON).max(16);
        let icon = LoadImageW(h_inst, 1usize as *const u16, IMAGE_ICON, cx, cy, LR_DEFAULTCOLOR);
        if !icon.is_null() {
            return icon;
        }
        LoadIconW(null_mut(), 32512usize as *const u16)
    }
}

fn make_base_nid(hwnd: *mut c_void, h_icon: *mut c_void) -> NotifyIconDataW {
    NotifyIconDataW {
        cb_size: std::mem::size_of::<NotifyIconDataW>() as u32,
        hwnd,
        u_id: 1,
        u_flags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
        u_callback_message: WM_TRAYICON,
        h_icon,
        sz_tip: copy_wide_buf("DocChecker TH — คลิกเพื่อเปิด/ซ่อน (ทำงานเบื้องหลัง)"),
        dw_state: 0,
        dw_state_mask: 0,
        sz_info: [0u16; 256],
        u_timeout_or_version: 0,
        sz_info_title: [0u16; 64],
        dw_info_flags: 0,
        guid_item: Guid {
            data1: 0,
            data2: 0,
            data3: 0,
            data4: [0u8; 8],
        },
        h_balloon_icon: null_mut(),
    }
}

/// เริ่มการทำงานของ Windows System Tray + Global Hotkeys บนเธรด Win32 แยก (กิน CPU 0.0% ตอนสแตนด์บาย)
pub fn start_windows_tray(sender: UnboundedSender<TrayCommand>) {
    let _ = TRAY_SENDER.set(sender);
    let _ = HOTKEY_CONFIG.get_or_init(|| Mutex::new(ShortcutConfig::default_windows()));
    let _ = HOTKEY_WARNINGS.get_or_init(|| Mutex::new(Vec::new()));
    if TRAY_STARTED
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return;
    }

    std::thread::spawn(|| unsafe {
        let h_inst = GetModuleHandleW(null());
        let class_name = to_wide_null("DocCheckerTH_TrayWndClass");
        let wnd_title = to_wide_null("DocChecker TH Tray");

        let tb_msg = RegisterWindowMessageW(to_wide_null("TaskbarCreated").as_ptr());
        TASKBAR_CREATED_MSG.store(tb_msg, Ordering::Relaxed);

        let wc = WndClassExW {
            cb_size: std::mem::size_of::<WndClassExW>() as u32,
            style: 0,
            lpfn_wnd_proc: tray_wnd_proc,
            cb_cls_extra: 0,
            cb_wnd_extra: 0,
            h_instance: h_inst,
            h_icon: null_mut(),
            h_cursor: null_mut(),
            hbr_background: null_mut(),
            lpsz_menu_name: null(),
            lpsz_class_name: class_name.as_ptr(),
            h_icon_sm: null_mut(),
        };
        RegisterClassExW(&wc);

        let hwnd = CreateWindowExW(
            0,
            class_name.as_ptr(),
            wnd_title.as_ptr(),
            0,
            0,
            0,
            0,
            0,
            null_mut(),
            null_mut(),
            h_inst,
            null_mut(),
        );
        if hwnd.is_null() {
            return;
        }
        TRAY_HWND.store(hwnd as isize, Ordering::SeqCst);

        let h_icon = load_tray_icon_handle(h_inst);
        let nid = make_base_nid(hwnd, h_icon);
        Shell_NotifyIconW(NIM_ADD, &nid);

        // ลงทะเบียน Global Hotkeys ทันทีหลังสร้างหน้าต่าง Win32
        reregister_hotkeys_on_hwnd(hwnd);

        let mut msg = Msg {
            hwnd: null_mut(),
            message: 0,
            w_param: 0,
            l_param: 0,
            time: 0,
            pt: Point { x: 0, y: 0 },
        };
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        unregister_all_hotkeys_on_hwnd(hwnd);
        let del_nid = make_base_nid(hwnd, null_mut());
        Shell_NotifyIconW(NIM_DELETE, &del_nid);
    });
}

unsafe fn unregister_all_hotkeys_on_hwnd(hwnd: *mut c_void) {
    let _ = UnregisterHotKey(hwnd, IDH_TOGGLE);
    let _ = UnregisterHotKey(hwnd, IDH_DETECT);
    let _ = UnregisterHotKey(hwnd, IDH_CLIPBOARD);
}

unsafe fn reregister_hotkeys_on_hwnd(hwnd: *mut c_void) {
    unregister_all_hotkeys_on_hwnd(hwnd);
    let cfg = HOTKEY_CONFIG
        .get()
        .and_then(|m| m.lock().ok().map(|g| g.clone()))
        .unwrap_or_else(ShortcutConfig::default_windows);

    let mut warnings = Vec::new();
    let entries = [
        (IDH_TOGGLE, ShortcutAction::ToggleWindow, &cfg.toggle_window),
        (IDH_DETECT, ShortcutAction::DetectActiveDoc, &cfg.detect_active_doc),
        (IDH_CLIPBOARD, ShortcutAction::CheckClipboard, &cfg.check_clipboard),
    ];
    for (id, action, spec) in entries {
        if !spec.enabled {
            continue;
        }
        if let Some((mods, vk)) = spec.to_win32_hotkey() {
            if RegisterHotKey(hwnd, id, mods, vk) == 0 {
                warnings.push(format!(
                    "คีย์ลัด \"{}\" ({}) ถูกแอปอื่นใช้งานอยู่",
                    action.title_th(),
                    spec.display_label_windows()
                ));
            }
        }
    }
    if let Some(w_lock) = HOTKEY_WARNINGS.get() {
        if let Ok(mut wg) = w_lock.lock() {
            *wg = warnings;
        }
    }
}

/// อัปเดต Global Hotkeys บน Windows แบบเรียลไทม์ (คืนรายการคำเตือนหากชนกับแอปอื่น)
pub fn apply_windows_hotkeys(cfg: ShortcutConfig) -> Vec<String> {
    let cfg_lock = HOTKEY_CONFIG.get_or_init(|| Mutex::new(cfg.clone()));
    if let Ok(mut g) = cfg_lock.lock() {
        *g = cfg;
    }
    let _ = HOTKEY_WARNINGS.get_or_init(|| Mutex::new(Vec::new()));
    let raw = TRAY_HWND.load(Ordering::SeqCst);
    if raw != 0 {
        unsafe {
            SendMessageW(raw as *mut c_void, WM_RELOAD_HOTKEYS, 0, 0);
        }
    }
    HOTKEY_WARNINGS
        .get()
        .and_then(|m| m.lock().ok().map(|g| g.clone()))
        .unwrap_or_default()
}

/// อ่านคำเตือนคีย์ลัดล่าสุด (กรณีคีย์เริ่มต้นชนกับโปรแกรมอื่น)
pub fn last_windows_hotkey_warnings() -> Vec<String> {
    HOTKEY_WARNINGS
        .get()
        .and_then(|m| m.lock().ok().map(|g| g.clone()))
        .unwrap_or_default()
}

/// แสดงแจ้งเตือนครั้งแรกเมื่อซ่อนแอปลง System Tray
pub fn notify_hidden_to_tray_once() {
    if TRAY_BALLOON_SHOWN
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return;
    }
    let raw = TRAY_HWND.load(Ordering::SeqCst);
    if raw == 0 {
        return;
    }
    unsafe {
        let hwnd = raw as *mut c_void;
        let mut nid = make_base_nid(hwnd, null_mut());
        nid.u_flags = NIF_INFO;
        nid.sz_info_title = copy_wide_buf("DocChecker TH ทำงานเบื้องหลังอยู่");
        nid.sz_info = copy_wide_buf(
            "ซ่อนลง System Tray มุมขวาล่างแล้ว — คลิกไอคอนเพื่อเปิดกลับมา หรือคลิกขวาเพื่อออกจากโปรแกรม",
        );
        nid.dw_info_flags = NIIF_INFO;
        Shell_NotifyIconW(NIM_MODIFY, &nid);
    }
}

/// ลบไอคอนออกจาก System Tray อย่างสะอาดก่อนออกจากโปรแกรม
pub fn remove_windows_tray() {
    let raw = TRAY_HWND.swap(0, Ordering::SeqCst);
    if raw == 0 {
        return;
    }
    unsafe {
        let hwnd = raw as *mut c_void;
        let del_nid = make_base_nid(hwnd, null_mut());
        Shell_NotifyIconW(NIM_DELETE, &del_nid);
        PostMessageW(hwnd, WM_DESTROY, 0, 0);
    }
}

/// ตรวจสอบว่าตั้งค่าเปิดอัตโนมัติพร้อม Windows (`HKCU\...\Run`) ไว้หรือไม่
pub fn is_windows_startup_enabled() -> bool {
    let subkey = to_wide_null("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
    let val_name = to_wide_null("DocCheckerTH");
    let mut hkey: isize = 0;
    unsafe {
        if RegOpenKeyExW(HKEY_CURRENT_USER, subkey.as_ptr(), 0, KEY_READ, &mut hkey)
            != ERROR_SUCCESS
        {
            return false;
        }
        let mut data_len: u32 = 0;
        let res = RegQueryValueExW(
            hkey,
            val_name.as_ptr(),
            null_mut(),
            null_mut(),
            null_mut(),
            &mut data_len,
        );
        RegCloseKey(hkey);
        res == ERROR_SUCCESS && data_len > 0
    }
}

/// สลับการเปิดโปรแกรมอัตโนมัติพร้อม Windows (ไม่ต้องใช้สิทธิ์ Administrator)
pub fn set_windows_startup(enable: bool) -> Result<bool, String> {
    let subkey = to_wide_null("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
    let val_name = to_wide_null("DocCheckerTH");
    let mut hkey: isize = 0;
    unsafe {
        if RegOpenKeyExW(
            HKEY_CURRENT_USER,
            subkey.as_ptr(),
            0,
            KEY_SET_VALUE,
            &mut hkey,
        ) != ERROR_SUCCESS
        {
            return Err("ไม่สามารถเข้าถึง Registry Startup ของผู้ใช้ได้".to_string());
        }
        let res = if enable {
            let exe_path = std::env::current_exe()
                .map_err(|e| e.to_string())?
                .display()
                .to_string();
            let quoted = to_wide_null(&format!("\"{exe_path}\""));
            let byte_len = (quoted.len() * 2) as u32;
            RegSetValueExW(
                hkey,
                val_name.as_ptr(),
                0,
                REG_SZ,
                quoted.as_ptr() as *const u8,
                byte_len,
            )
        } else {
            RegDeleteValueW(hkey, val_name.as_ptr())
        };
        RegCloseKey(hkey);
        if res == ERROR_SUCCESS || (!enable && res == 2) {
            Ok(enable)
        } else {
            Err(format!("ปรับค่า Startup ไม่สำเร็จ (รหัส {res})"))
        }
    }
}

fn send_cmd(cmd: TrayCommand) {
    if let Some(tx) = TRAY_SENDER.get() {
        let _ = tx.unbounded_send(cmd);
    }
}

unsafe extern "system" fn tray_wnd_proc(
    hwnd: *mut c_void,
    msg: u32,
    w_param: usize,
    l_param: isize,
) -> isize {
    let tb_msg = TASKBAR_CREATED_MSG.load(Ordering::Relaxed);
    if tb_msg != 0 && msg == tb_msg {
        let h_inst = GetModuleHandleW(null());
        let h_icon = load_tray_icon_handle(h_inst);
        let nid = make_base_nid(hwnd, h_icon);
        Shell_NotifyIconW(NIM_ADD, &nid);
        return 0;
    }

    match msg {
        WM_TRAYICON => {
            let ev = (l_param as u32) & 0xFFFF;
            match ev {
                WM_LBUTTONUP | WM_LBUTTONDBLCLK => {
                    send_cmd(TrayCommand::ToggleShowHide);
                }
                WM_RBUTTONUP | WM_CONTEXTMENU => {
                    show_tray_context_menu(hwnd);
                }
                _ => {}
            }
            0
        }
        WM_HOTKEY => {
            match w_param as i32 {
                IDH_TOGGLE => send_cmd(TrayCommand::ToggleShowHide),
                IDH_DETECT => send_cmd(TrayCommand::DetectActiveApp),
                IDH_CLIPBOARD => send_cmd(TrayCommand::ClipboardCheck),
                _ => {}
            }
            0
        }
        WM_RELOAD_HOTKEYS => {
            reregister_hotkeys_on_hwnd(hwnd);
            0
        }
        WM_COMMAND => {
            handle_menu_choice(w_param & 0xFFFF, hwnd);
            0
        }
        WM_DESTROY => {
            unregister_all_hotkeys_on_hwnd(hwnd);
            PostQuitMessage(0);
            0
        }
        _ => DefWindowProcW(hwnd, msg, w_param, l_param),
    }
}

unsafe fn show_tray_context_menu(hwnd: *mut c_void) {
    let h_menu = CreatePopupMenu();
    if h_menu.is_null() {
        return;
    }
    let startup_on = is_windows_startup_enabled();
    let sc = HOTKEY_CONFIG
        .get()
        .and_then(|m| m.lock().ok().map(|g| g.clone()))
        .unwrap_or_else(ShortcutConfig::default_windows);
    let fmt_item = |base: &str, spec: &crate::shortcuts::HotkeySpec| -> String {
        if spec.enabled && !spec.key.is_empty() {
            format!("{base}\t{}", spec.display_label_windows())
        } else {
            base.to_string()
        }
    };
    let add = |flags: u32, id: usize, text: &str| {
        let w = to_wide_null(text);
        AppendMenuW(h_menu, flags, id, w.as_ptr());
    };
    add(
        MF_STRING,
        IDM_TOGGLE,
        &fmt_item("แสดง / ซ่อนหน้าต่าง DocChecker TH", &sc.toggle_window),
    );
    add(
        MF_STRING,
        IDM_DETECT,
        &fmt_item("ตรวจเอกสารที่เปิดอยู่ (Word / Excel / PPT)", &sc.detect_active_doc),
    );
    add(
        MF_STRING,
        IDM_CLIPBOARD,
        &fmt_item("ตรวจข้อความจากคลิปบอร์ดทันที", &sc.check_clipboard),
    );
    AppendMenuW(h_menu, MF_SEPARATOR, 0, null());
    add(
        MF_STRING | if startup_on { MF_CHECKED } else { 0 },
        IDM_STARTUP,
        "เปิดพร้อม Windows อัตโนมัติ",
    );
    AppendMenuW(h_menu, MF_SEPARATOR, 0, null());
    add(MF_STRING, IDM_QUIT, "ออกจาก DocChecker TH");

    let mut pt = Point { x: 0, y: 0 };
    GetCursorPos(&mut pt);
    SetForegroundWindow(hwnd);
    let selected = TrackPopupMenu(
        h_menu,
        TPM_RIGHTALIGN | TPM_BOTTOMALIGN | TPM_RETURNCMD | TPM_NONOTIFY,
        pt.x,
        pt.y,
        0,
        hwnd,
        null(),
    );
    DestroyMenu(h_menu);
    if selected > 0 {
        handle_menu_choice(selected as usize, hwnd);
    }
}

unsafe fn handle_menu_choice(id: usize, hwnd: *mut c_void) {
    match id {
        IDM_TOGGLE => send_cmd(TrayCommand::ToggleShowHide),
        IDM_DETECT => send_cmd(TrayCommand::DetectActiveApp),
        IDM_CLIPBOARD => send_cmd(TrayCommand::ClipboardCheck),
        IDM_STARTUP => {
            let next = !is_windows_startup_enabled();
            if let Ok(state) = set_windows_startup(next) {
                send_cmd(TrayCommand::StartupToggled(state));
            }
        }
        IDM_QUIT => {
            let del_nid = make_base_nid(hwnd, null_mut());
            Shell_NotifyIconW(NIM_DELETE, &del_nid);
            TRAY_HWND.store(0, Ordering::SeqCst);
            send_cmd(TrayCommand::Quit);
            DestroyWindow(hwnd);
        }
        _ => {}
    }
}

/// อ่านข้อความ Unicode จากคลิปบอร์ด Windows โดยตรง (รองรับการลองซ้ำเมื่อแอปอื่นล็อกคลิปบอร์ดชั่วคราว)
pub fn read_win_clipboard_text() -> Option<String> {
    unsafe {
        let mut opened = false;
        for _ in 0..10 {
            if OpenClipboard(null_mut()) != 0 {
                opened = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(8));
        }
        if !opened {
            return None;
        }
        let result = (|| {
            let h_data = GetClipboardData(CF_UNICODETEXT);
            if h_data.is_null() {
                return None;
            }
            let ptr = GlobalLock(h_data) as *const u16;
            if ptr.is_null() {
                return None;
            }
            let mut len = 0usize;
            const MAX_UNITS: usize = 4 * 1024 * 1024;
            while len < MAX_UNITS && *ptr.add(len) != 0 {
                len += 1;
            }
            let slice = std::slice::from_raw_parts(ptr, len);
            let s = String::from_utf16_lossy(slice);
            GlobalUnlock(h_data);
            Some(s)
        })();
        CloseClipboard();
        result
    }
}

/// คัดลอกข้อความ Unicode ลงคลิปบอร์ด Windows โดยตรง (รองรับการลองซ้ำ 10 ครั้ง)
pub fn write_win_clipboard_text(text: &str) -> bool {
    let normalized = text.replace("\r\n", "\n").replace('\n', "\r\n");
    let wide = to_wide_null(&normalized);
    let byte_len = wide.len().saturating_mul(std::mem::size_of::<u16>());
    unsafe {
        let mut opened = false;
        for _ in 0..10 {
            if OpenClipboard(null_mut()) != 0 {
                opened = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(8));
        }
        if !opened {
            return false;
        }
        EmptyClipboard();
        let h_mem = GlobalAlloc(GMEM_MOVEABLE, byte_len);
        if h_mem.is_null() {
            CloseClipboard();
            return false;
        }
        let dst = GlobalLock(h_mem) as *mut u16;
        if dst.is_null() {
            GlobalFree(h_mem);
            CloseClipboard();
            return false;
        }
        std::ptr::copy_nonoverlapping(wide.as_ptr(), dst, wide.len());
        GlobalUnlock(h_mem);
        if SetClipboardData(CF_UNICODETEXT, h_mem).is_null() {
            GlobalFree(h_mem);
            CloseClipboard();
            return false;
        }
        // Windows takes ownership of h_mem after SetClipboardData succeeds
        CloseClipboard();
        true
    }
}
