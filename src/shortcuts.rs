//! Cross-Platform Global Shortcut Configuration (Windows & macOS)
//!
//! เก็บค่าปุ่มลัดเรียกใช้งาน DocChecker TH จากทุกแอป (Word / Excel / PowerPoint / PDF / Browser)
//! แยกบันทึกไว้ใน `shortcuts.json` ข้าง `master_profile.json`

use serde::{Deserialize, Serialize};
use std::fs;
use std::path::Path;

/// ลำดับคำสั่งของคีย์ลัดระบบ (Global Hotkeys)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ShortcutAction {
    ToggleWindow,
    DetectActiveDoc,
    CheckClipboard,
}

impl ShortcutAction {
    pub fn all() -> [Self; 3] {
        [
            Self::ToggleWindow,
            Self::DetectActiveDoc,
            Self::CheckClipboard,
        ]
    }

    pub fn title_th(self) -> &'static str {
        match self {
            Self::ToggleWindow => "เปิด / ซ่อนหน้าต่าง DocChecker TH",
            Self::DetectActiveDoc => "ตรวจเอกสารที่เปิดอยู่ทันที",
            Self::CheckClipboard => "ตรวจข้อความจากคลิปบอร์ดทันที",
        }
    }

    pub fn subtitle_th(self) -> &'static str {
        match self {
            Self::ToggleWindow => "เรียกหน้าต่างแอปขึ้นมาจากถาดระบบ (หรือซ่อนลงถาด) ได้จากทุกโปรแกรม",
            Self::DetectActiveDoc => "เปิดแอปพร้อมดึงและตรวจไฟล์ Word / Excel / PowerPoint ที่กำลังเปิดอยู่ทันที",
            Self::CheckClipboard => "เปิดแอปพร้อมตรวจข้อความที่เพิ่งคัดลอกไว้ในคลิปบอร์ดทันที",
        }
    }
}

/// ข้อมูลปุ่มลัด 1 รายการ (ใช้ชื่อปุ่มกายภาพเพื่อให้ทำงานได้ทั้งแป้นพิมพ์ไทยและอังกฤษ)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HotkeySpec {
    pub enabled: bool,
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub meta: bool,
    /// ชื่อปุ่มมาตรฐาน: "A".."Z", "0".."9", "F1".."F12", "Space"
    pub key: String,
}

impl HotkeySpec {
    pub fn new(ctrl: bool, alt: bool, shift: bool, meta: bool, key: &str) -> Self {
        Self {
            enabled: true,
            ctrl,
            alt,
            shift,
            meta,
            key: key.to_string(),
        }
    }

    /// ตรวจสอบว่าชุดปุ่มปลอดภัยพอสำหรับเป็น Global Hotkey (ป้องกันการจับตัวอักษรเดี่ยวๆ)
    pub fn is_valid_global(&self) -> bool {
        if self.key.is_empty() {
            return false;
        }
        let is_fn_key = matches!(
            self.key.as_str(),
            "F1" | "F2"
                | "F3"
                | "F4"
                | "F5"
                | "F6"
                | "F7"
                | "F8"
                | "F9"
                | "F10"
                | "F11"
                | "F12"
        );
        if is_fn_key {
            return true;
        }
        self.ctrl || self.alt || self.meta
    }

    /// แสดงชื่อคีย์ลัดตามแพลตฟอร์ม (Windows: `Ctrl + Alt + D` / macOS: `⌘ + ⌥ + D`)
    pub fn display_label(&self) -> String {
        if !self.enabled || self.key.is_empty() {
            return "ปิดใช้งาน".to_string();
        }
        #[cfg(target_os = "macos")]
        {
            self.display_label_macos()
        }
        #[cfg(not(target_os = "macos"))]
        {
            self.display_label_windows()
        }
    }

    pub fn display_label_windows(&self) -> String {
        if !self.enabled || self.key.is_empty() {
            return "ปิดใช้งาน".to_string();
        }
        let mut parts: Vec<&str> = Vec::new();
        if self.ctrl {
            parts.push("Ctrl");
        }
        if self.alt {
            parts.push("Alt");
        }
        if self.shift {
            parts.push("Shift");
        }
        if self.meta {
            parts.push("Win");
        }
        parts.push(&self.key);
        parts.join(" + ")
    }

    pub fn display_label_macos(&self) -> String {
        if !self.enabled || self.key.is_empty() {
            return "ปิดใช้งาน".to_string();
        }
        let mut parts: Vec<&str> = Vec::new();
        if self.ctrl {
            parts.push("⌃");
        }
        if self.alt {
            parts.push("⌥");
        }
        if self.shift {
            parts.push("⇧");
        }
        if self.meta {
            parts.push("⌘");
        }
        parts.push(&self.key);
        parts.join(" ")
    }

    /// แปลงเป็น `(fsModifiers, vk)` สำหรับ Win32 `RegisterHotKey`
    pub fn to_win32_hotkey(&self) -> Option<(u32, u32)> {
        if !self.enabled || !self.is_valid_global() {
            return None;
        }
        let vk = key_name_to_win32_vk(&self.key)?;
        const MOD_ALT: u32 = 0x0001;
        const MOD_CONTROL: u32 = 0x0002;
        const MOD_SHIFT: u32 = 0x0004;
        const MOD_WIN: u32 = 0x0008;
        const MOD_NOREPEAT: u32 = 0x4000;

        let mut mods = MOD_NOREPEAT;
        if self.alt {
            mods |= MOD_ALT;
        }
        if self.ctrl {
            mods |= MOD_CONTROL;
        }
        if self.shift {
            mods |= MOD_SHIFT;
        }
        if self.meta {
            mods |= MOD_WIN;
        }
        Some((mods, vk))
    }

    /// แปลงเป็น `(carbon_modifiers, keycode)` สำหรับ macOS Carbon `RegisterEventHotKey`
    pub fn to_macos_carbon_hotkey(&self) -> Option<(u32, u32)> {
        if !self.enabled || !self.is_valid_global() {
            return None;
        }
        let kc = key_name_to_macos_keycode(&self.key)?;
        const CMD_KEY: u32 = 1 << 8;
        const SHIFT_KEY: u32 = 1 << 9;
        const OPTION_KEY: u32 = 1 << 11;
        const CONTROL_KEY: u32 = 1 << 12;

        let mut mods = 0u32;
        if self.meta {
            mods |= CMD_KEY;
        }
        if self.shift {
            mods |= SHIFT_KEY;
        }
        if self.alt {
            mods |= OPTION_KEY;
        }
        if self.ctrl {
            mods |= CONTROL_KEY;
        }
        Some((mods, kc))
    }
}

/// ชุดตั้งค่าคีย์ลัดทั้งหมดของ DocChecker TH
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShortcutConfig {
    pub toggle_window: HotkeySpec,
    pub detect_active_doc: HotkeySpec,
    pub check_clipboard: HotkeySpec,
}

impl Default for ShortcutConfig {
    fn default() -> Self {
        #[cfg(target_os = "macos")]
        {
            Self::default_macos()
        }
        #[cfg(not(target_os = "macos"))]
        {
            Self::default_windows()
        }
    }
}

impl ShortcutConfig {
    pub fn default_windows() -> Self {
        Self {
            toggle_window: HotkeySpec::new(true, true, false, false, "D"),
            detect_active_doc: HotkeySpec::new(true, true, false, false, "R"),
            check_clipboard: HotkeySpec::new(true, true, false, false, "C"),
        }
    }

    pub fn default_macos() -> Self {
        Self {
            toggle_window: HotkeySpec::new(false, true, false, true, "D"),
            detect_active_doc: HotkeySpec::new(false, true, false, true, "R"),
            check_clipboard: HotkeySpec::new(false, true, false, true, "C"),
        }
    }

    pub fn get(&self, action: ShortcutAction) -> &HotkeySpec {
        match action {
            ShortcutAction::ToggleWindow => &self.toggle_window,
            ShortcutAction::DetectActiveDoc => &self.detect_active_doc,
            ShortcutAction::CheckClipboard => &self.check_clipboard,
        }
    }

    pub fn get_mut(&mut self, action: ShortcutAction) -> &mut HotkeySpec {
        match action {
            ShortcutAction::ToggleWindow => &mut self.toggle_window,
            ShortcutAction::DetectActiveDoc => &mut self.detect_active_doc,
            ShortcutAction::CheckClipboard => &mut self.check_clipboard,
        }
    }

    pub fn from_file(path: &Path) -> Result<Self, String> {
        let raw = fs::read_to_string(path).map_err(|e| e.to_string())?;
        serde_json::from_str(&raw).map_err(|e| e.to_string())
    }

    pub fn save_to_file(&self, path: &Path) -> Result<(), String> {
        let pretty = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        fs::write(path, pretty).map_err(|e| e.to_string())
    }
}

/// แปลงชื่อปุ่มมาตรฐานเป็น Win32 Virtual-Key Code
pub fn key_name_to_win32_vk(key: &str) -> Option<u32> {
    let up = key.trim().to_ascii_uppercase();
    if up.len() == 1 {
        let b = up.as_bytes()[0];
        if b.is_ascii_uppercase() || b.is_ascii_digit() {
            return Some(b as u32);
        }
    }
    match up.as_str() {
        "SPACE" => Some(0x20),
        "F1" => Some(0x70),
        "F2" => Some(0x71),
        "F3" => Some(0x72),
        "F4" => Some(0x73),
        "F5" => Some(0x74),
        "F6" => Some(0x75),
        "F7" => Some(0x76),
        "F8" => Some(0x77),
        "F9" => Some(0x78),
        "F10" => Some(0x79),
        "F11" => Some(0x7A),
        "F12" => Some(0x7B),
        _ => None,
    }
}

/// แปลงชื่อปุ่มมาตรฐานเป็น macOS ANSI Virtual KeyCode (`HIToolbox/Events.h`)
pub fn key_name_to_macos_keycode(key: &str) -> Option<u32> {
    match key.trim().to_ascii_uppercase().as_str() {
        "A" => Some(0x00),
        "S" => Some(0x01),
        "D" => Some(0x02),
        "F" => Some(0x03),
        "H" => Some(0x04),
        "G" => Some(0x05),
        "Z" => Some(0x06),
        "X" => Some(0x07),
        "C" => Some(0x08),
        "V" => Some(0x09),
        "B" => Some(0x0B),
        "Q" => Some(0x0C),
        "W" => Some(0x0D),
        "E" => Some(0x0E),
        "R" => Some(0x0F),
        "Y" => Some(0x10),
        "T" => Some(0x11),
        "1" => Some(0x12),
        "2" => Some(0x13),
        "3" => Some(0x14),
        "4" => Some(0x15),
        "6" => Some(0x16),
        "5" => Some(0x17),
        "9" => Some(0x19),
        "7" => Some(0x1A),
        "8" => Some(0x1C),
        "0" => Some(0x1D),
        "O" => Some(0x1F),
        "U" => Some(0x20),
        "I" => Some(0x22),
        "P" => Some(0x23),
        "L" => Some(0x25),
        "J" => Some(0x26),
        "K" => Some(0x28),
        "N" => Some(0x2D),
        "M" => Some(0x2E),
        "SPACE" => Some(0x31),
        "F1" => Some(0x7A),
        "F2" => Some(0x78),
        "F3" => Some(0x63),
        "F4" => Some(0x76),
        "F5" => Some(0x60),
        "F6" => Some(0x61),
        "F7" => Some(0x62),
        "F8" => Some(0x64),
        "F9" => Some(0x65),
        "F10" => Some(0x6D),
        "F11" => Some(0x67),
        "F12" => Some(0x6F),
        _ => None,
    }
}

/// แปลง macOS ANSI keycode กลับเป็นชื่อปุ่มมาตรฐาน (ใช้ตอนบันทึกปุ่มลัดบน macOS)
pub fn macos_keycode_to_key_name(kc: u16) -> Option<&'static str> {
    match kc {
        0x00 => Some("A"),
        0x01 => Some("S"),
        0x02 => Some("D"),
        0x03 => Some("F"),
        0x04 => Some("H"),
        0x05 => Some("G"),
        0x06 => Some("Z"),
        0x07 => Some("X"),
        0x08 => Some("C"),
        0x09 => Some("V"),
        0x0B => Some("B"),
        0x0C => Some("Q"),
        0x0D => Some("W"),
        0x0E => Some("E"),
        0x0F => Some("R"),
        0x10 => Some("Y"),
        0x11 => Some("T"),
        0x12 => Some("1"),
        0x13 => Some("2"),
        0x14 => Some("3"),
        0x15 => Some("4"),
        0x16 => Some("6"),
        0x17 => Some("5"),
        0x19 => Some("9"),
        0x1A => Some("7"),
        0x1C => Some("8"),
        0x1D => Some("0"),
        0x1F => Some("O"),
        0x20 => Some("U"),
        0x22 => Some("I"),
        0x23 => Some("P"),
        0x25 => Some("L"),
        0x26 => Some("J"),
        0x28 => Some("K"),
        0x2D => Some("N"),
        0x2E => Some("M"),
        0x31 => Some("Space"),
        0x7A => Some("F1"),
        0x78 => Some("F2"),
        0x63 => Some("F3"),
        0x76 => Some("F4"),
        0x60 => Some("F5"),
        0x61 => Some("F6"),
        0x62 => Some("F7"),
        0x64 => Some("F8"),
        0x65 => Some("F9"),
        0x6D => Some("F10"),
        0x67 => Some("F11"),
        0x6F => Some("F12"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_windows_and_macos_hotkeys_and_validates_modifiers() {
        let win_cfg = ShortcutConfig::default_windows();
        assert_eq!(win_cfg.toggle_window.display_label_windows(), "Ctrl + Alt + D");
        assert_eq!(win_cfg.toggle_window.to_win32_hotkey(), Some((0x4003, 0x44)));

        let mac_cfg = ShortcutConfig::default_macos();
        assert_eq!(mac_cfg.toggle_window.display_label_macos(), "⌥ ⌘ D");
        assert_eq!(
            mac_cfg.toggle_window.to_macos_carbon_hotkey(),
            Some(((1 << 8) | (1 << 11), 0x02))
        );

        // Single letter without modifier is rejected as global hotkey
        let unsafe_key = HotkeySpec::new(false, false, false, false, "D");
        assert!(!unsafe_key.is_valid_global());
        assert_eq!(unsafe_key.to_win32_hotkey(), None);

        // Function key without modifier is allowed
        let f9 = HotkeySpec::new(false, false, false, false, "F9");
        assert!(f9.is_valid_global());
        assert_eq!(f9.to_win32_hotkey(), Some((0x4000, 0x78)));
        assert_eq!(macos_keycode_to_key_name(0x02), Some("D"));
    }

    #[test]
    fn round_trips_shortcut_config_json() {
        let mut cfg = ShortcutConfig::default_windows();
        cfg.check_clipboard.enabled = false;
        let json = serde_json::to_string(&cfg).expect("serialize");
        let parsed: ShortcutConfig = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(cfg, parsed);
        assert_eq!(parsed.check_clipboard.display_label_windows(), "ปิดใช้งาน");
    }
}
