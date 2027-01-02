//! Common design values for the AppKit and iced front ends. Keep sizes in logical points.
use crate::consistency::AuditMode;

pub const WINDOW_WIDTH: f32 = 450.0;
pub const WINDOW_HEIGHT: f32 = 740.0;
pub const EMPTY_TITLE: &str = "ลากเอกสารมาวางที่นี่";
pub const EMPTY_HINT: &str = "วางไฟล์เดียวเพื่อตรวจคำผิดและข้อมูล\nหรือวางหลายไฟล์เพื่อเปรียบเทียบเอกสาร";
pub const TEXT_HINT: &str = "พิมพ์หรือวางข้อความที่ต้องการตรวจ แล้วกด “ตรวจข้อความนี้”";

pub fn mode_title(mode: AuditMode) -> &'static str {
    match mode {
        AuditMode::AgencyMaster => "หน่วยงานเรา",
        AuditMode::ExternalMajority => "หน่วยงานอื่น",
        AuditMode::General => "ทั่วไป",
    }
}

pub fn tab_titles(c: usize, s: usize, l4: usize) -> [String; 4] {
    let title = |name: &str, n| match n {
        0 => name.to_string(),
        1..=99 => format!("{name} {n}"),
        _ => format!("{name} 99+"),
    };
    [
        title("สอดคล้อง", c),
        title("คำผิด", s),
        title("ชุด L4", l4),
        "ข้อความ".to_string(),
    ]
}

#[derive(Clone, Copy)]
pub struct Palette<T> {
    pub window_bg: T,
    pub header_bg: T,
    pub footer_bg: T,
    pub seg_track: T,
    pub card_bg: T,
    pub card_border: T,
    pub hairline: T,
    pub border_strong: T,
    pub primary_bg: T,
    pub primary_fg: T,
    pub ink_primary: T,
    pub ink_secondary: T,
    pub ink_muted: T,
    pub accent: T,
    pub accent_soft: T,
    pub danger: T,
    pub danger_soft: T,
    pub warning: T,
    pub warn_soft: T,
    pub ok_soft: T,
    pub ok_border: T,
    pub ok_ink: T,
    pub ai_ink: T,
    pub ai_soft: T,
    pub ai_border: T,
}

impl<T> Palette<T> {
    pub fn new(is_dark: bool, rgba: impl Fn(f32, f32, f32, f32) -> T) -> Self {
        // Opaque sRGB pairs prevent the selected text losing contrast over a material.
        let pair = |light: u32, dark: u32| {
            let hex = if is_dark { dark } else { light };
            let channel = |shift: u32| ((hex >> shift) & 255) as f32 / 255.0;
            rgba(channel(16), channel(8), channel(0), 1.0)
        };
        Self {
            window_bg: pair(0xf3f6fb, 0x131820),
            header_bg: pair(0xffffff, 0x1a202a),
            footer_bg: pair(0xffffff, 0x1a202a),
            seg_track: pair(0xe6ebf3, 0x283240),
            card_bg: pair(0xffffff, 0x1d2530),
            card_border: pair(0xdce3ee, 0x333e4f),
            hairline: pair(0xe0e6ef, 0x303b4b),
            border_strong: pair(0xbac8db, 0x52617a),
            primary_bg: pair(0x1959c7, 0x94bfff),
            primary_fg: pair(0xffffff, 0x0e2241),
            ink_primary: pair(0x15253d, 0xf3f6fc),
            ink_secondary: pair(0x43536c, 0xc6d1e2),
            ink_muted: pair(0x58697e, 0xa6b4c9),
            accent: pair(0x144fb5, 0xa3c8ff),
            accent_soft: pair(0xdce9ff, 0x243e62),
            danger: pair(0xaf293e, 0xff95a1),
            danger_soft: pair(0xffedf0, 0x442632),
            warning: pair(0x925000, 0xffcb78),
            warn_soft: pair(0xfff4dd, 0x423322),
            ok_soft: pair(0xe5f7f0, 0x153832),
            ok_border: pair(0xb5e6d3, 0x28594c),
            ok_ink: pair(0x08664b, 0x77e2c2),
            ai_ink: pair(0x144fb5, 0xa3c8ff),
            ai_soft: pair(0xeef4ff, 0x1c304b),
            ai_border: pair(0xc5d9fa, 0x354e70),
        }
    }
}
