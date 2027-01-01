//! 100% Pure Rust Native Windows UI v5.1 (iced 0.13 + cosmic-text HarfBuzz Thai Shaping + tiny-skia)
//!
//! ออกแบบสำหรับ Windows 10 / 11 (x86_64) โดยเฉพาะ:
//! - ใช้ `tiny-skia` software renderer (รันได้ลื่นบนเครื่องสำนักงานทุกสเปก แม้ไม่มีการ์ดจอแยกหรือไดรเวอร์ Vulkan/DX12)
//! - ใช้ `cosmic-text` + `Leelawadee UI` จัดวางสระและวรรณยุกต์ภาษาไทยสมบูรณ์แบบไม่ซ้อนทับ
//! - ความสามารถครบเท่า macOS v5.1.0: ตรวจเอกสาร 4 ชั้น (L1–L4), คำนวณเงิน/วันไป-กลับ, ดึงเอกสารที่เปิดอยู่สดใน
//!   Microsoft Word / Excel / PowerPoint ผ่าน COM Automation, ลากไฟล์/โฟลเดอร์วาง, ปักหมุดทับหน้าต่างอื่น,
//!   ส่งออกรายงาน `.md`, และเชื่อมต่อ AI API เสริม (Gemini / OpenAI / Claude / Custom–Ollama)

use crate::ai_auditor::{test_ai_connection, AiConfig, AiProvider};
use crate::consistency::{
    AuditMode, ConsistencyIssue, CustomMasterRule, ExecutiveProfile, IssueCategory, MasterProfile,
    PersonnelMember, Severity,
};
use crate::docx_parser::SectionType;
use crate::gov_rules::CrossDocumentReport;
use crate::shortcuts::{HotkeySpec, ShortcutAction, ShortcutConfig};
use crate::spellcheck::SpellErrorKind;
use crate::universal_parser::{
    detect_format_from_path, human_location_label, DocumentFormat, SUPPORTED_EXTENSIONS,
};
use crate::watcher::DocxWatcherHandle;
use crate::win_icons::{win_icon, WinIconKind};
use crate::win_tray::{
    apply_windows_hotkeys, is_windows_startup_enabled, last_windows_hotkey_warnings,
    notify_hidden_to_tray_once, read_win_clipboard_text, remove_windows_tray, set_windows_startup,
    start_windows_tray, write_win_clipboard_text, TrayCommand,
};
use crate::word_bridge::{
    extract_live_blocks_for_named_doc, extract_live_blocks_from_app, get_active_office_document,
    jump_to_target_with_path, list_all_open_office_documents, replace_in_target, ActiveAppKind,
    ActiveOfficeDocument, JumpStatus,
};
use crate::{
    expand_paths_with_folders, ActionableFixSummary, CrossDocEntry, DocCheckerEngine, FixPriority,
    FullAnalysisResult, GroupedSpellingIssue, HEADER_ICON_BYTES,
};
use iced::advanced::widget as adv_widget;
use iced::widget::{
    button, column, container, horizontal_space, image as iced_image, row, scrollable, stack, text,
    text_editor, text_input, tooltip, Column, Row,
};
use iced::{
    alignment, clipboard, event, keyboard, time, window, Alignment, Background, Border, Color,
    Element, Font, Length, Padding, Shadow, Subscription, Task, Theme, Vector,
};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const THAI_FONT: Font = Font::with_name("Leelawadee UI");

pub fn run_app() {
    let icon = load_window_icon();
    let settings = window::Settings {
        size: iced::Size::new(424.0, 748.0),
        min_size: Some(iced::Size::new(360.0, 540.0)),
        level: window::Level::AlwaysOnTop,
        exit_on_close_request: false,
        icon,
        ..window::Settings::default()
    };

    let _ = iced::application(DocCheckerWin::title, DocCheckerWin::update, DocCheckerWin::view)
        .subscription(DocCheckerWin::subscription)
        .theme(DocCheckerWin::theme)
        .default_font(THAI_FONT)
        .window(settings)
        .run_with(DocCheckerWin::new);
}

fn load_window_icon() -> Option<window::Icon> {
    let img = image::load_from_memory(HEADER_ICON_BYTES).ok()?.to_rgba8();
    let (w, h) = img.dimensions();
    window::icon::from_rgba(img.into_raw(), w, h).ok()
}

fn load_header_logo_handle() -> Option<iced_image::Handle> {
    let img = image::load_from_memory(HEADER_ICON_BYTES).ok()?.to_rgba8();
    let (w, h) = img.dimensions();
    Some(iced_image::Handle::from_rgba(w, h, img.into_raw()))
}

fn win_tray_stream() -> impl iced::futures::Stream<Item = Msg> {
    iced::stream::channel(32, |mut output| async move {
        use iced::futures::SinkExt;
        use iced::futures::StreamExt;
        let (tx, mut rx) = iced::futures::channel::mpsc::unbounded();
        start_windows_tray(tx);
        while let Some(cmd) = rx.next().await {
            let _ = output.send(Msg::TrayEvent(cmd)).await;
        }
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ToastTone {
    Success,
    Warning,
    Error,
    Info,
    Ai,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WinShortcut {
    Paste,
    Copy { native_en: bool },
    Cut { native_en: bool },
    SelectAll,
}

const INPUT_IDS: [&str; 19] = [
    "s_org",
    "s_agency_code",
    "s_deprecated",
    "s_address",
    "s_fiscal",
    "s_academic",
    "s_semester",
    "s_rule_topic",
    "s_rule_expected",
    "s_rule_forbidden",
    "s_executives",
    "s_staff_role",
    "s_staff_name",
    "s_staff_pos",
    "s_new_word",
    "s_ai_key",
    "s_ai_model",
    "s_ai_endpoint",
    "s_ai_extra",
];

fn match_input_widget_id(id: &adv_widget::Id) -> Option<&'static str> {
    INPUT_IDS
        .iter()
        .copied()
        .find(|name| *id == adv_widget::Id::new(*name))
}

fn find_focused_opt() -> impl adv_widget::Operation<Option<adv_widget::Id>> {
    struct FindFocusedOpt(Option<adv_widget::Id>);
    impl adv_widget::Operation<Option<adv_widget::Id>> for FindFocusedOpt {
        fn focusable(
            &mut self,
            state: &mut dyn adv_widget::operation::Focusable,
            id: Option<&adv_widget::Id>,
        ) {
            if state.is_focused() && id.is_some() {
                self.0 = id.cloned();
            }
        }
        fn container(
            &mut self,
            _id: Option<&adv_widget::Id>,
            _bounds: iced::Rectangle,
            operate_on_children: &mut dyn FnMut(
                &mut dyn adv_widget::Operation<Option<adv_widget::Id>>,
            ),
        ) {
            operate_on_children(self);
        }
        fn finish(&self) -> adv_widget::operation::Outcome<Option<adv_widget::Id>> {
            adv_widget::operation::Outcome::Some(self.0.clone())
        }
    }
    FindFocusedOpt(None)
}

#[derive(Debug, Clone)]
enum BgEvent {
    AnalysisReady {
        result: FullAnalysisResult,
        mode_override: Option<String>,
        toast: Option<(String, ToastTone)>,
        trigger_auto_ai: bool,
    },
    CrossReportReady {
        report: CrossDocumentReport,
        toast: (String, ToastTone),
    },
    AiFinished {
        updated_single: Option<FullAnalysisResult>,
        updated_cross: Option<CrossDocumentReport>,
        toast: (String, ToastTone),
    },
    AiTestResult {
        message: String,
        ok: bool,
    },
    Toast(String, ToastTone),
    NoOp,
    FilesPicked {
        paths: Vec<PathBuf>,
        force_cross: bool,
    },
}

#[derive(Debug, Clone)]
enum Msg {
    PollBg,
    FileDropped(PathBuf),
    CloseRequested(window::Id),
    TrayEvent(TrayCommand),
    ToggleWindowsStartup,
    QuitApp,
    TogglePin,
    ToggleTheme,
    OpenSettings(usize),
    CloseSettings,
    DetectActiveApp,
    PickFiles(bool),
    PickFolderForL4,
    RefreshCurrent,
    QuickClipboardCheck,
    ClipboardRead(Option<String>),
    CopyReportMarkdown,
    SaveReportMarkdown,
    SelectMainTab(usize),
    SetCategoryFilter(Option<IssueCategory>),
    LoadMoreCards,
    SelectAuditModeQuick(AuditMode),
    OpenSummaryPopup,
    CloseSummaryPopup,
    SetSummaryPopupFilter(Option<FixPriority>),
    FreeTextAction(text_editor::Action),
    PasteIntoFreeText,
    ClearFreeText,
    RunFreeTextCheck,
    JumpTo {
        text: String,
        section: String,
        occurrence: usize,
        source_part: String,
        format: Option<DocumentFormat>,
    },
    ReplaceInApp {
        find: String,
        replace_with: String,
        section: String,
        occurrence: usize,
        source_part: String,
        format: Option<DocumentFormat>,
    },
    CopyText(String),
    AddCustomWord(String),
    RemoveCustomWord(String),
    // Layer 4
    L4PullAllOpen,
    L4AddActiveApp,
    L4RemoveEntry(usize),
    L4ClearAll,
    // AI
    RunAiSingleDoc,
    RunAiCrossDoc,
    // Toast
    DismissToast,
    // Settings tabs & inputs
    SelectSettingsTab(usize),
    SetSettingsAuditMode(AuditMode),
    SetOrgName(String),
    SetAgencyCode(String),
    SetDeprecatedOrgs(String),
    SetAgencyAddress(String),
    SetFiscalYear(String),
    SetAcademicYear(String),
    SetSemester(String),
    SetExecutives(String),
    SetRuleTopic(String),
    SetRuleExpected(String),
    SetRuleForbidden(String),
    AddCustomRule,
    RemoveCustomRule(usize),
    SetStaffRole(String),
    SetStaffName(String),
    SetStaffPos(String),
    AddStaffMember,
    RemoveStaffMember(usize),
    SetNewWord(String),
    AddNewWordFromSettings,
    // AI Settings
    ToggleAiEnabled,
    ToggleAiAuto,
    SelectAiProvider(AiProvider),
    SetAiKey(String),
    PasteAiKey,
    CopyAiKey,
    ToggleShowAiKey,
    PasteAiEndpoint,
    SetAiModel(String),
    SetAiEndpoint(String),
    SetAiExtra(String),
    TestAiConnection,
    ClearAiKey,
    SaveAllSettings,
    // Global Thai-layout & secure-field Copy/Paste/Cut/SelectAll support
    NativeInputPasted(&'static str, String),
    WinShortcutTriggered(WinShortcut),
    WinShortcutOnFocused(WinShortcut, Option<adv_widget::Id>),
    // Responsive layout & customizable global hotkeys
    WindowResized(f32),
    StartRecordShortcut(ShortcutAction),
    CancelRecordShortcut,
    ShortcutKeyPressed {
        code: keyboard::key::Code,
        modifiers: keyboard::Modifiers,
    },
    ToggleShortcutEnabled(ShortcutAction),
    ApplyShortcutPreset(ShortcutConfig, &'static str),
    ResetShortcutsDefault,
}

struct DocCheckerWin {
    engine: Arc<DocCheckerEngine>,
    bg_tx: Sender<BgEvent>,
    bg_rx: Arc<Mutex<Receiver<BgEvent>>>,

    // View state
    is_dark: bool,
    always_on_top: bool,
    show_settings: bool,
    active_tab: usize, // 0=สอดคล้อง, 1=คำผิด, 2=ชุด L4, 3=อิสระ
    settings_tab: usize, // 0=หน่วยงาน/โหมด, 1=บุคลากร, 2=พจนานุกรม, 3=AI API
    category_filter: Option<IssueCategory>,
    visible_card_limit: usize,
    bg_pending: usize,
    sync_mode_label: String,
    is_ai_running: bool,
    pending_clip_target_freetext: bool,

    // Cached snapshots for fast rendering
    analysis: Option<FullAnalysisResult>,
    ai_summary: Option<String>,
    cross_entries: Vec<CrossDocEntry>,
    cross_report: Option<CrossDocumentReport>,
    profile: MasterProfile,
    ai_config: AiConfig,
    custom_words: Vec<String>,

    // Free text editor
    free_text: text_editor::Content,

    // Toast
    toast: Option<(String, ToastTone, Instant)>,
    // Full Summary Popup Modal
    show_summary_popup: bool,
    summary_popup_filter: Option<FixPriority>,
    // Native Windows Tray & Embedded Header Icon
    header_logo: Option<iced_image::Handle>,
    is_hidden_to_tray: bool,
    startup_enabled: bool,
    // Responsive layout & customizable global hotkeys
    window_width: f32,
    shortcuts: ShortcutConfig,
    recording_shortcut: Option<ShortcutAction>,
    shortcut_warnings: Vec<String>,

    // Settings form buffers
    s_audit_mode: AuditMode,
    s_org: String,
    s_agency_code: String,
    s_deprecated: String,
    s_address: String,
    s_fiscal: String,
    s_academic: String,
    s_semester: String,
    s_executives: String,
    s_rule_topic: String,
    s_rule_expected: String,
    s_rule_forbidden: String,
    s_staff_role: String,
    s_staff_name: String,
    s_staff_pos: String,
    s_new_word: String,
    // AI settings buffers
    s_ai_enabled: bool,
    s_ai_auto: bool,
    s_ai_provider: AiProvider,
    s_ai_key: String,
    s_ai_show_key: bool,
    s_ai_model: String,
    s_ai_endpoint: String,
    s_ai_extra: String,
    s_ai_test_status: String,
    // Thai-layout & secure clipboard shortcut helpers
    last_native_paste: Option<Instant>,
    last_select_all_id: Option<&'static str>,
}

impl DocCheckerWin {
    fn new() -> (Self, Task<Msg>) {
        let engine = Arc::new(DocCheckerEngine::initialize_fast());
        let (bg_tx, bg_rx) = mpsc::channel();
        let profile = engine.master_profile();
        let ai_config = engine.ai_config();
        let shortcuts = engine.shortcut_config();
        let shortcut_warnings = apply_windows_hotkeys(shortcuts.clone());

        // Warm up dictionary & auto-detect open Word/Excel in background
        let eng_warm = Arc::clone(&engine);
        let tx_warm = bg_tx.clone();
        std::thread::spawn(move || {
            eng_warm.ensure_dictionary_loaded();
            sync_active_office_bg(eng_warm, tx_warm.clone(), false);
            let _ = tx_warm.send(BgEvent::NoOp);
        });

        let mut app = Self {
            engine,
            bg_tx,
            bg_rx: Arc::new(Mutex::new(bg_rx)),
            is_dark: false,
            always_on_top: true,
            show_settings: false,
            active_tab: 0,
            settings_tab: 0,
            category_filter: None,
            visible_card_limit: 25,
            bg_pending: 1,
            sync_mode_label: "4-Layer Sync".to_string(),
            is_ai_running: false,
            pending_clip_target_freetext: false,
            analysis: None,
            ai_summary: None,
            cross_entries: Vec::new(),
            cross_report: None,
            profile,
            ai_config,
            custom_words: Vec::new(),
            free_text: text_editor::Content::new(),
            toast: None,
            show_summary_popup: false,
            summary_popup_filter: None,
            header_logo: load_header_logo_handle(),
            is_hidden_to_tray: false,
            startup_enabled: is_windows_startup_enabled(),
            window_width: 424.0,
            shortcuts,
            recording_shortcut: None,
            shortcut_warnings,
            s_audit_mode: AuditMode::AgencyMaster,
            s_org: String::new(),
            s_agency_code: String::new(),
            s_deprecated: String::new(),
            s_address: String::new(),
            s_fiscal: String::new(),
            s_academic: String::new(),
            s_semester: String::new(),
            s_executives: String::new(),
            s_rule_topic: String::new(),
            s_rule_expected: String::new(),
            s_rule_forbidden: String::new(),
            s_staff_role: String::new(),
            s_staff_name: String::new(),
            s_staff_pos: String::new(),
            s_new_word: String::new(),
            s_ai_enabled: false,
            s_ai_auto: false,
            s_ai_provider: AiProvider::Gemini,
            s_ai_key: String::new(),
            s_ai_show_key: false,
            s_ai_model: AiProvider::Gemini.default_model().to_string(),
            s_ai_endpoint: AiProvider::Gemini.default_endpoint().to_string(),
            s_ai_extra: String::new(),
            s_ai_test_status: "สถานะ: โหมดออฟไลน์ Pure Rust 100%".to_string(),
            last_native_paste: None,
            last_select_all_id: None,
        };
        app.load_settings_buffers();
        (app, Task::none())
    }

    fn title(&self) -> String {
        if let Some(a) = &self.analysis {
            format!("DocChecker TH — {}", a.file_name)
        } else {
            "DocChecker TH (Windows)".to_string()
        }
    }

    fn theme(&self) -> Theme {
        if self.is_dark {
            Theme::Dark
        } else {
            Theme::Light
        }
    }

    fn subscription(&self) -> Subscription<Msg> {
        let drops_and_keys = if self.recording_shortcut.is_some() {
            event::listen_with(|ev, _, _| match ev {
                iced::Event::Window(window::Event::FileDropped(path)) => {
                    Some(Msg::FileDropped(path))
                }
                iced::Event::Window(window::Event::Resized(size)) => {
                    Some(Msg::WindowResized(size.width))
                }
                iced::Event::Keyboard(keyboard::Event::KeyPressed {
                    physical_key: keyboard::key::Physical::Code(code),
                    modifiers,
                    ..
                }) => Some(Msg::ShortcutKeyPressed { code, modifiers }),
                _ => None,
            })
        } else {
            event::listen_with(|ev, _, _| match ev {
                iced::Event::Window(window::Event::FileDropped(path)) => {
                    Some(Msg::FileDropped(path))
                }
                iced::Event::Window(window::Event::Resized(size)) => {
                    Some(Msg::WindowResized(size.width))
                }
                iced::Event::Keyboard(keyboard::Event::KeyPressed {
                    key,
                    physical_key: keyboard::key::Physical::Code(code),
                    modifiers,
                    ..
                }) if modifiers.command() && !modifiers.alt() => match code {
                    keyboard::key::Code::KeyV => {
                        Some(Msg::WinShortcutTriggered(WinShortcut::Paste))
                    }
                    keyboard::key::Code::KeyC => {
                        Some(Msg::WinShortcutTriggered(WinShortcut::Copy {
                            native_en: matches!(key.as_ref(), keyboard::Key::Character("c")),
                        }))
                    }
                    keyboard::key::Code::KeyX => {
                        Some(Msg::WinShortcutTriggered(WinShortcut::Cut {
                            native_en: matches!(key.as_ref(), keyboard::Key::Character("x")),
                        }))
                    }
                    keyboard::key::Code::KeyA
                        if !matches!(key.as_ref(), keyboard::Key::Character("a")) =>
                    {
                        Some(Msg::WinShortcutTriggered(WinShortcut::SelectAll))
                    }
                    _ => None,
                },
                _ => None,
            })
        };
        let close_reqs = window::close_requests().map(Msg::CloseRequested);
        let tray_sub = Subscription::run(win_tray_stream);

        // ประหยัดพลังงานสูงสุดบน Windows:
        // - ตอนซ่อนลง System Tray และไม่มีงานค้าง: ไม่ตั้ง Timer เลย (0.0% CPU, ปลุกผ่าน Win32 Tray Event ทันที!)
        // - ตอนมีงานเบื้องหลัง/AI: เช็กเร็วทุก 120ms
        // - ตอนมี Toast แจ้งเตือน: เช็กทุก 600ms
        // - ตอนเฝ้าดูไฟล์บนดิสก์ (เมื่อเปิดหน้าต่างอยู่): เช็กทุก 1500ms
        let interval_ms = if self.bg_pending > 0 || self.is_ai_running {
            Some(120)
        } else if self.is_hidden_to_tray {
            None
        } else if self.toast.is_some() {
            Some(600)
        } else if self.engine.current_watched_path().is_some() {
            Some(1500)
        } else {
            None
        };
        if let Some(ms) = interval_ms {
            let timer = time::every(Duration::from_millis(ms)).map(|_| Msg::PollBg);
            Subscription::batch([timer, drops_and_keys, close_reqs, tray_sub])
        } else {
            Subscription::batch([drops_and_keys, close_reqs, tray_sub])
        }
    }

    fn set_toast(&mut self, msg: impl Into<String>, tone: ToastTone) {
        let dur = match tone {
            ToastTone::Warning | ToastTone::Error | ToastTone::Ai => Duration::from_millis(5500),
            ToastTone::Success | ToastTone::Info => Duration::from_millis(3800),
        };
        self.toast = Some((msg.into(), tone, Instant::now() + dur));
    }

    fn apply_and_save_shortcuts(&mut self, next: ShortcutConfig, ok_msg: &str) {
        let warnings = apply_windows_hotkeys(next.clone());
        self.shortcut_warnings = warnings.clone();
        self.shortcuts = next.clone();
        match self.engine.save_shortcut_config(next) {
            Ok(()) => {
                if warnings.is_empty() {
                    self.set_toast(ok_msg, ToastTone::Success);
                } else {
                    self.set_toast(warnings.join(" · "), ToastTone::Warning);
                }
            }
            Err(e) => self.set_toast(format!("บันทึกคีย์ลัดไม่สำเร็จ: {e}"), ToastTone::Error),
        }
    }

    fn get_input_field(&self, id: &str) -> Option<&str> {
        Some(match id {
            "s_org" => &self.s_org,
            "s_agency_code" => &self.s_agency_code,
            "s_deprecated" => &self.s_deprecated,
            "s_address" => &self.s_address,
            "s_fiscal" => &self.s_fiscal,
            "s_academic" => &self.s_academic,
            "s_semester" => &self.s_semester,
            "s_rule_topic" => &self.s_rule_topic,
            "s_rule_expected" => &self.s_rule_expected,
            "s_rule_forbidden" => &self.s_rule_forbidden,
            "s_executives" => &self.s_executives,
            "s_staff_role" => &self.s_staff_role,
            "s_staff_name" => &self.s_staff_name,
            "s_staff_pos" => &self.s_staff_pos,
            "s_new_word" => &self.s_new_word,
            "s_ai_key" => &self.s_ai_key,
            "s_ai_model" => &self.s_ai_model,
            "s_ai_endpoint" => &self.s_ai_endpoint,
            "s_ai_extra" => &self.s_ai_extra,
            _ => return None,
        })
    }

    fn set_input_field(&mut self, id: &str, val: String) {
        match id {
            "s_org" => self.s_org = val,
            "s_agency_code" => self.s_agency_code = val,
            "s_deprecated" => self.s_deprecated = val,
            "s_address" => self.s_address = val,
            "s_fiscal" => self.s_fiscal = val,
            "s_academic" => self.s_academic = val,
            "s_semester" => self.s_semester = val,
            "s_rule_topic" => self.s_rule_topic = val,
            "s_rule_expected" => self.s_rule_expected = val,
            "s_rule_forbidden" => self.s_rule_forbidden = val,
            "s_executives" => self.s_executives = val,
            "s_staff_role" => self.s_staff_role = val,
            "s_staff_name" => self.s_staff_name = val,
            "s_staff_pos" => self.s_staff_pos = val,
            "s_new_word" => self.s_new_word = val,
            "s_ai_key" => self.s_ai_key = val,
            "s_ai_model" => self.s_ai_model = val,
            "s_ai_endpoint" => self.s_ai_endpoint = val,
            "s_ai_extra" => self.s_ai_extra = val,
            _ => {}
        }
    }

    fn load_settings_buffers(&mut self) {
        let p = self.engine.master_profile();
        let ai = self.engine.ai_config();
        self.profile = p.clone();
        self.ai_config = ai.clone();
        self.custom_words = self.engine.custom_words_sorted();

        self.s_audit_mode = p.effective_audit_mode();
        self.s_org = p.official_organization.unwrap_or_default();
        self.s_agency_code = p.agency_code.unwrap_or_default();
        self.s_deprecated = p.deprecated_organizations.join(", ");
        self.s_address = p.agency_address.unwrap_or_default();
        self.s_fiscal = p.current_fiscal_year.map(|y| y.to_string()).unwrap_or_default();
        self.s_academic = p.current_academic_year.map(|y| y.to_string()).unwrap_or_default();
        self.s_semester = p.current_semester.unwrap_or_default();
        self.s_executives = p
            .executives
            .iter()
            .map(|e| {
                if e.title.is_empty() {
                    e.full_name.clone()
                } else {
                    format!("{} | {}", e.full_name, e.title)
                }
            })
            .collect::<Vec<_>>()
            .join("; ");

        self.s_ai_enabled = ai.enabled;
        self.s_ai_auto = ai.auto_run_after_local;
        self.s_ai_provider = ai.provider;
        self.s_ai_key = ai.api_key.clone();
        self.s_ai_model = ai.effective_model().to_string();
        self.s_ai_endpoint = ai.effective_endpoint().to_string();
        self.s_ai_extra = ai.extra_instructions.clone();
        self.s_ai_test_status = if ai.is_ready() {
            format!(
                "พร้อมใช้งาน: {} ({})",
                ai.provider.display_name(),
                ai.effective_model()
            )
        } else {
            "โหมดปัจจุบัน: ออฟไลน์ Pure Rust 100% (ใส่ API Key เพื่อเสริมด้วย AI)".to_string()
        };
    }

    fn build_profile_from_buffers(&self) -> MasterProfile {
        let mut p = self.engine.master_profile();
        p.set_audit_mode(self.s_audit_mode);
        p.official_organization = non_empty_opt(&self.s_org);
        p.agency_code = non_empty_opt(&self.s_agency_code);
        p.agency_address = non_empty_opt(&self.s_address);
        p.deprecated_organizations = self
            .s_deprecated
            .split([',', '\n', ';'])
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string)
            .collect();
        p.current_fiscal_year = self.s_fiscal.trim().parse::<u16>().ok();
        p.current_academic_year = self.s_academic.trim().parse::<u16>().ok();
        p.current_semester = non_empty_opt(&self.s_semester);
        p.executives = self
            .s_executives
            .split([';', '\n'])
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(|entry| {
                let mut parts = entry.splitn(2, '|');
                ExecutiveProfile {
                    full_name: parts.next().unwrap_or("").trim().to_string(),
                    title: parts.next().unwrap_or("").trim().to_string(),
                    aliases: Vec::new(),
                }
            })
            .collect();
        p
    }

    fn build_ai_config_from_buffers(&self) -> AiConfig {
        AiConfig {
            enabled: self.s_ai_enabled,
            auto_run_after_local: self.s_ai_auto,
            provider: self.s_ai_provider,
            api_key: self.s_ai_key.trim().to_string(),
            model: if self.s_ai_model.trim().is_empty() {
                self.s_ai_provider.default_model().to_string()
            } else {
                self.s_ai_model.trim().to_string()
            },
            custom_endpoint: self.s_ai_endpoint.trim().to_string(),
            extra_instructions: self.s_ai_extra.trim().to_string(),
        }
    }

    fn update(&mut self, msg: Msg) -> Task<Msg> {
        if matches!(
            &msg,
            Msg::DetectActiveApp
                | Msg::PickFiles(_)
                | Msg::PickFolderForL4
                | Msg::RefreshCurrent
                | Msg::SaveReportMarkdown
                | Msg::JumpTo { .. }
                | Msg::ReplaceInApp { .. }
                | Msg::L4PullAllOpen
                | Msg::L4AddActiveApp
                | Msg::L4RemoveEntry(_)
                | Msg::RunAiSingleDoc
                | Msg::RunAiCrossDoc
                | Msg::TestAiConnection
        ) {
            self.bg_pending = self.bg_pending.saturating_add(1);
        }
        match msg {
            Msg::PollBg => {
                if let Some((_, _, exp)) = &self.toast {
                    if Instant::now() >= *exp {
                        self.toast = None;
                    }
                }
                let mut drained = Vec::new();
                if let Ok(rx) = self.bg_rx.lock() {
                    while let Ok(ev) = rx.try_recv() {
                        drained.push(ev);
                    }
                }
                let mut should_auto_ai = false;
                for ev in drained {
                    self.bg_pending = self.bg_pending.saturating_sub(1);
                    match ev {
                        BgEvent::AnalysisReady {
                            result,
                            mode_override,
                            toast,
                            trigger_auto_ai,
                        } => {
                            if let Some(m) = mode_override {
                                self.sync_mode_label = m;
                            }
                            self.analysis = Some(result);
                            self.ai_summary = self.engine.last_ai_summary();
                            if self.active_tab >= 2 {
                                self.active_tab = 0;
                            }
                            if let Some((m, t)) = toast {
                                self.set_toast(m, t);
                            }
                            if trigger_auto_ai && self.ai_config.is_ready() && self.ai_config.auto_run_after_local {
                                should_auto_ai = true;
                            }
                        }
                        BgEvent::CrossReportReady { report, toast } => {
                            self.cross_entries = self.engine.cross_doc_entries();
                            self.cross_report = Some(report);
                            self.active_tab = 2;
                            self.set_toast(toast.0, toast.1);
                        }
                        BgEvent::AiFinished {
                            updated_single,
                            updated_cross,
                            toast,
                        } => {
                            self.is_ai_running = false;
                            if let Some(a) = updated_single {
                                self.analysis = Some(a);
                                self.ai_summary = self.engine.last_ai_summary();
                            }
                            if let Some(r) = updated_cross {
                                self.cross_report = Some(r);
                            }
                            self.set_toast(toast.0, toast.1);
                        }
                        BgEvent::AiTestResult { message, ok } => {
                            self.s_ai_test_status = message.clone();
                            self.set_toast(
                                message,
                                if ok { ToastTone::Success } else { ToastTone::Error },
                            );
                        }
                        BgEvent::Toast(m, t) => self.set_toast(m, t),
                        BgEvent::NoOp => {}
                        BgEvent::FilesPicked { paths, force_cross } => {
                            let has_dir = paths.iter().any(|p| p.is_dir());
                            if force_cross || has_dir || paths.len() > 1 {
                                self.spawn_add_cross_paths(paths);
                            } else if let Some(first) = paths.into_iter().next() {
                                self.spawn_open_single_file(first);
                            }
                        }
                    }
                }
                if should_auto_ai && !self.is_ai_running {
                    return self.update(Msg::RunAiSingleDoc);
                }
                Task::none()
            }

            Msg::FileDropped(path) => {
                if path.is_dir() || self.active_tab == 2 {
                    self.spawn_add_cross_paths(vec![path]);
                } else {
                    self.spawn_open_single_file(path);
                }
                Task::none()
            }

            Msg::CloseRequested(id) => {
                self.is_hidden_to_tray = true;
                notify_hidden_to_tray_once();
                window::change_mode(id, window::Mode::Hidden)
            }

            Msg::TrayEvent(cmd) => match cmd {
                TrayCommand::ToggleShowHide => {
                    if self.is_hidden_to_tray {
                        self.is_hidden_to_tray = false;
                        window::get_latest().and_then(|id| {
                            Task::batch([
                                window::change_mode(id, window::Mode::Windowed),
                                window::gain_focus(id),
                            ])
                        })
                    } else {
                        self.is_hidden_to_tray = true;
                        window::get_latest()
                            .and_then(|id| window::change_mode(id, window::Mode::Hidden))
                    }
                }
                TrayCommand::DetectActiveApp => {
                    self.is_hidden_to_tray = false;
                    let show_task = window::get_latest().and_then(|id| {
                        Task::batch([
                            window::change_mode(id, window::Mode::Windowed),
                            window::gain_focus(id),
                        ])
                    });
                    let detect_task = self.update(Msg::DetectActiveApp);
                    Task::batch([show_task, detect_task])
                }
                TrayCommand::ClipboardCheck => {
                    self.is_hidden_to_tray = false;
                    let show_task = window::get_latest().and_then(|id| {
                        Task::batch([
                            window::change_mode(id, window::Mode::Windowed),
                            window::gain_focus(id),
                        ])
                    });
                    let clip_task = self.update(Msg::QuickClipboardCheck);
                    Task::batch([show_task, clip_task])
                }
                TrayCommand::StartupToggled(enabled) => {
                    self.startup_enabled = enabled;
                    self.set_toast(
                        if enabled {
                            "เปิดทำงานอัตโนมัติพร้อม Windows แล้ว"
                        } else {
                            "ปิดการทำงานอัตโนมัติพร้อม Windows แล้ว"
                        },
                        ToastTone::Info,
                    );
                    Task::none()
                }
                TrayCommand::Quit => {
                    remove_windows_tray();
                    iced::exit()
                }
            },

            Msg::ToggleWindowsStartup => {
                let next = !self.startup_enabled;
                match set_windows_startup(next) {
                    Ok(state) => {
                        self.startup_enabled = state;
                        self.set_toast(
                            if state {
                                "เปิดทำงานอัตโนมัติพร้อม Windows แล้ว"
                            } else {
                                "ปิดการทำงานอัตโนมัติพร้อม Windows แล้ว"
                            },
                            ToastTone::Success,
                        );
                    }
                    Err(e) => self.set_toast(e, ToastTone::Error),
                }
                Task::none()
            }

            Msg::QuitApp => {
                remove_windows_tray();
                iced::exit()
            }

            Msg::TogglePin => {
                self.always_on_top = !self.always_on_top;
                let lvl = if self.always_on_top {
                    window::Level::AlwaysOnTop
                } else {
                    window::Level::Normal
                };
                self.set_toast(
                    if self.always_on_top {
                        "ปักหมุดให้อยู่ด้านบนตลอดเวลาแล้ว"
                    } else {
                        "ยกเลิกการปักหมุดด้านบนแล้ว"
                    },
                    ToastTone::Info,
                );
                window::get_latest().and_then(move |id| window::change_level(id, lvl))
            }

            Msg::ToggleTheme => {
                self.is_dark = !self.is_dark;
                Task::none()
            }

            Msg::OpenSettings(tab) => {
                self.load_settings_buffers();
                self.shortcuts = self.engine.shortcut_config();
                self.shortcut_warnings = last_windows_hotkey_warnings();
                self.recording_shortcut = None;
                self.settings_tab = tab.min(4);
                self.show_settings = true;
                Task::none()
            }

            Msg::CloseSettings => {
                self.recording_shortcut = None;
                self.show_settings = false;
                Task::none()
            }

            Msg::DetectActiveApp => {
                self.show_settings = false;
                self.set_toast(
                    "กำลังตรวจหาเอกสารที่เปิดใน Word / Excel / PowerPoint...",
                    ToastTone::Info,
                );
                let eng = Arc::clone(&self.engine);
                let tx = self.bg_tx.clone();
                std::thread::spawn(move || sync_active_office_bg(eng, tx, true));
                Task::none()
            }

            Msg::PickFiles(force_cross) => {
                let tx = self.bg_tx.clone();
                std::thread::spawn(move || {
                    let picked = rfd::FileDialog::new()
                        .set_title("เลือกไฟล์เอกสาร (เลือกหลายไฟล์พร้อมกันเพื่อตรวจชุด L4)")
                        .add_filter("เอกสารที่รองรับ", SUPPORTED_EXTENSIONS)
                        .pick_files();
                    if let Some(paths) = picked {
                        if !paths.is_empty() {
                            let _ = tx.send(BgEvent::FilesPicked { paths, force_cross });
                        }
                    }
                });
                Task::none()
            }

            Msg::PickFolderForL4 => {
                let tx = self.bg_tx.clone();
                std::thread::spawn(move || {
                    if let Some(folder) = rfd::FileDialog::new()
                        .set_title("เลือกโฟลเดอร์โครงการเพื่อตรวจข้ามเอกสาร (Layer 4)")
                        .pick_folder()
                    {
                        let _ = tx.send(BgEvent::FilesPicked {
                            paths: vec![folder],
                            force_cross: true,
                        });
                    }
                });
                Task::none()
            }

            Msg::RefreshCurrent => {
                if self.active_tab == 3 {
                    return self.update(Msg::RunFreeTextCheck);
                }
                if self.active_tab == 2 {
                    let eng = Arc::clone(&self.engine);
                    let tx = self.bg_tx.clone();
                    self.set_toast("กำลังรีเฟรชชุดเอกสาร Layer 4...", ToastTone::Info);
                    std::thread::spawn(move || match eng.refresh_cross_doc_bundle() {
                        Ok(report) => {
                            let msg = format!(
                                "อัปเดตชุดเอกสาร {} ฉบับแล้ว · พบ {} จุด",
                                report.document_count, report.issue_count
                            );
                            let _ = tx.send(BgEvent::CrossReportReady {
                                report,
                                toast: (msg, ToastTone::Success),
                            });
                        }
                        Err(e) => {
                            let _ = tx.send(BgEvent::Toast(e, ToastTone::Error));
                        }
                    });
                    return Task::none();
                }

                let eng = Arc::clone(&self.engine);
                let tx = self.bg_tx.clone();
                let last_fmt = self.analysis.as_ref().and_then(|a| a.format);
                self.set_toast("กำลังอัปเดตผลตรวจล่าสุด...", ToastTone::Info);
                std::thread::spawn(move || {
                    let live_app = match last_fmt {
                        Some(DocumentFormat::ExcelWorkbook) => Some(ActiveAppKind::MicrosoftExcel),
                        Some(DocumentFormat::WordDocx | DocumentFormat::WordLegacyDoc) => {
                            Some(ActiveAppKind::MicrosoftWord)
                        }
                        _ => None,
                    };
                    if let Some(app) = live_app {
                        if let Ok(blocks) = extract_live_blocks_from_app(app) {
                            if !blocks.is_empty() {
                                let (key, name) = eng
                                    .last_analysis()
                                    .map(|a| (a.file_path, a.file_name))
                                    .unwrap_or_else(|| {
                                        ("live".to_string(), app.display_name().to_string())
                                    });
                                if let Ok(updated) = eng.analyze_live_blocks(
                                    &blocks,
                                    key,
                                    name,
                                    app.default_format(),
                                ) {
                                    let ms = updated.elapsed_ms;
                                    let _ = tx.send(BgEvent::AnalysisReady {
                                        result: updated,
                                        mode_override: None,
                                        toast: Some((
                                            format!("อัปเดตสดเรียบร้อย ({ms} ms)"),
                                            ToastTone::Success,
                                        )),
                                        trigger_auto_ai: false,
                                    });
                                    return;
                                }
                            }
                        }
                    }
                    if let Some(p) = eng.current_watched_path() {
                        match eng.analyze_path(&p) {
                            Ok(updated) => {
                                let ms = updated.elapsed_ms;
                                let _ = tx.send(BgEvent::AnalysisReady {
                                    result: updated,
                                    mode_override: None,
                                    toast: Some((
                                        format!("ตรวจซ้ำเรียบร้อย ({ms} ms)"),
                                        ToastTone::Success,
                                    )),
                                    trigger_auto_ai: false,
                                });
                            }
                            Err(e) => {
                                let _ = tx.send(BgEvent::Toast(e, ToastTone::Error));
                            }
                        }
                    } else {
                        sync_active_office_bg(eng, tx, true);
                    }
                });
                Task::none()
            }

            Msg::QuickClipboardCheck => {
                self.pending_clip_target_freetext = false;
                if let Some(clip) = read_win_clipboard_text() {
                    return self.update(Msg::ClipboardRead(Some(clip)));
                }
                clipboard::read().map(Msg::ClipboardRead)
            }

            Msg::PasteIntoFreeText => {
                self.pending_clip_target_freetext = true;
                if let Some(clip) = read_win_clipboard_text() {
                    return self.update(Msg::ClipboardRead(Some(clip)));
                }
                clipboard::read().map(Msg::ClipboardRead)
            }

            Msg::ClipboardRead(maybe_text) => {
                let Some(clip) = maybe_text.filter(|t| !t.trim().is_empty()) else {
                    self.set_toast("ไม่พบข้อความในคลิปบอร์ด", ToastTone::Warning);
                    return Task::none();
                };
                self.free_text = text_editor::Content::with_text(&clip);
                self.spawn_analyze_free_text(clip, "ข้อความจากคลิปบอร์ด");
                Task::none()
            }

            Msg::CopyReportMarkdown => {
                let md = self.engine.export_current_report_markdown(self.active_tab);
                self.set_toast("คัดลอกรายงานสรุปผลตรวจไปยังคลิปบอร์ดแล้ว", ToastTone::Success);
                if write_win_clipboard_text(&md) {
                    Task::none()
                } else {
                    clipboard::write(md)
                }
            }

            Msg::SaveReportMarkdown => {
                let md = self.engine.export_current_report_markdown(self.active_tab);
                let default_name = if self.active_tab == 2 {
                    "รายงานตรวจชุดเอกสาร_L4.md".to_string()
                } else {
                    let stem = self
                        .analysis
                        .as_ref()
                        .map(|a| a.file_name.clone())
                        .unwrap_or_else(|| "เอกสาร".to_string());
                    format!("รายงานตรวจ_{stem}.md")
                };
                let tx = self.bg_tx.clone();
                std::thread::spawn(move || {
                    if let Some(path) = rfd::FileDialog::new()
                        .set_title("บันทึกรายงานผลตรวจเอกสาร")
                        .set_file_name(&default_name)
                        .add_filter("Markdown", &["md", "txt"])
                        .save_file()
                    {
                        match std::fs::write(&path, md) {
                            Ok(()) => {
                                let fname = path
                                    .file_name()
                                    .and_then(|n| n.to_str())
                                    .unwrap_or("report.md");
                                let _ = tx.send(BgEvent::Toast(
                                    format!("บันทึกรายงาน \"{fname}\" เรียบร้อยแล้ว"),
                                    ToastTone::Success,
                                ));
                            }
                            Err(e) => {
                                let _ = tx.send(BgEvent::Toast(
                                    format!("บันทึกรายงานไม่สำเร็จ: {e}"),
                                    ToastTone::Error,
                                ));
                            }
                        }
                    }
                });
                Task::none()
            }

            Msg::SelectMainTab(t) => {
                self.active_tab = t;
                self.visible_card_limit = 25;
                Task::none()
            }

            Msg::SetCategoryFilter(cat) => {
                self.category_filter = cat;
                self.visible_card_limit = 25;
                Task::none()
            }

            Msg::LoadMoreCards => {
                self.visible_card_limit = self.visible_card_limit.saturating_add(25);
                Task::none()
            }

            Msg::SelectAuditModeQuick(mode) => {
                if self.profile.effective_audit_mode() == mode {
                    return Task::none();
                }
                self.s_audit_mode = mode;
                if let Ok(updated) = self.engine.set_audit_mode(mode) {
                    self.profile = self.engine.master_profile();
                    self.ai_summary = self.engine.last_ai_summary();
                    if let Some(a) = updated {
                        self.analysis = Some(a);
                        self.visible_card_limit = 25;
                    }
                }
                self.set_toast(mode.toast_message(), ToastTone::Info);
                Task::none()
            }

            Msg::OpenSummaryPopup => {
                self.show_summary_popup = true;
                self.summary_popup_filter = None;
                Task::none()
            }

            Msg::CloseSummaryPopup => {
                self.show_summary_popup = false;
                Task::none()
            }

            Msg::SetSummaryPopupFilter(flt) => {
                self.summary_popup_filter = flt;
                Task::none()
            }

            Msg::FreeTextAction(action) => {
                if matches!(action, text_editor::Action::Edit(text_editor::Edit::Paste(_))) {
                    self.last_native_paste = Some(Instant::now());
                }
                self.free_text.perform(action);
                Task::none()
            }

            Msg::ClearFreeText => {
                self.free_text = text_editor::Content::new();
                self.set_toast("ล้างกล่องข้อความแล้ว", ToastTone::Info);
                Task::none()
            }

            Msg::RunFreeTextCheck => {
                let txt = self.free_text.text();
                if txt.trim().is_empty() {
                    self.set_toast("กรุณาพิมพ์หรือวางข้อความก่อนกดตรวจ", ToastTone::Warning);
                    return Task::none();
                }
                self.spawn_analyze_free_text(txt, "ข้อความอิสระ");
                Task::none()
            }

            Msg::JumpTo {
                text,
                section,
                occurrence,
                source_part,
                format,
            } => {
                let tx = self.bg_tx.clone();
                let current_path = self
                    .analysis
                    .as_ref()
                    .map(|a| PathBuf::from(&a.file_path));
                std::thread::spawn(move || {
                    let (msg, tone) = match jump_to_target_with_path(
                        &text,
                        Some(&section),
                        occurrence,
                        &source_part,
                        format,
                        current_path.as_deref(),
                    ) {
                        Ok(res) => {
                            let t = match res.status {
                                JumpStatus::Found | JumpStatus::Replaced => ToastTone::Success,
                                JumpStatus::NotFound
                                | JumpStatus::WordNotRunning
                                | JumpStatus::NoActiveDocument => ToastTone::Warning,
                                JumpStatus::UnsupportedPlatform => ToastTone::Error,
                            };
                            (res.message, t)
                        }
                        Err(e) => (e.to_string(), ToastTone::Error),
                    };
                    let _ = tx.send(BgEvent::Toast(msg, tone));
                });
                Task::none()
            }

            Msg::ReplaceInApp {
                find,
                replace_with,
                section,
                occurrence,
                source_part,
                format,
            } => {
                let eng = Arc::clone(&self.engine);
                let tx = self.bg_tx.clone();
                std::thread::spawn(move || {
                    match replace_in_target(
                        &find,
                        &replace_with,
                        Some(&section),
                        occurrence,
                        &source_part,
                        format,
                    ) {
                        Ok(res) => {
                            let msg = res.message.clone();
                            let replaced = res.status == JumpStatus::Replaced;
                            if replaced {
                                std::thread::sleep(Duration::from_millis(180));
                                let live_app = if source_part.starts_with("excel:")
                                    || format == Some(DocumentFormat::ExcelWorkbook)
                                {
                                    ActiveAppKind::MicrosoftExcel
                                } else {
                                    ActiveAppKind::MicrosoftWord
                                };
                                if let Ok(blocks) = extract_live_blocks_from_app(live_app) {
                                    if !blocks.is_empty() {
                                        let (key, name) = eng
                                            .last_analysis()
                                            .map(|a| (a.file_path, a.file_name))
                                            .unwrap_or_else(|| {
                                                ("live".to_string(), live_app.display_name().to_string())
                                            });
                                        if let Ok(updated) = eng.analyze_live_blocks(
                                            &blocks,
                                            key,
                                            name,
                                            format.unwrap_or_else(|| live_app.default_format()),
                                        ) {
                                            let _ = tx.send(BgEvent::AnalysisReady {
                                                result: updated,
                                                mode_override: None,
                                                toast: Some((
                                                    format!("{msg} · อัปเดตผลตรวจแล้ว"),
                                                    ToastTone::Success,
                                                )),
                                                trigger_auto_ai: false,
                                            });
                                            return;
                                        }
                                    }
                                }
                            }
                            let tone = if replaced {
                                ToastTone::Success
                            } else {
                                ToastTone::Warning
                            };
                            let _ = tx.send(BgEvent::Toast(msg, tone));
                        }
                        Err(e) => {
                            let _ = tx.send(BgEvent::Toast(e.to_string(), ToastTone::Error));
                        }
                    }
                });
                Task::none()
            }

            Msg::CopyText(s) => {
                self.set_toast(format!("คัดลอก \"{s}\" แล้ว"), ToastTone::Success);
                if write_win_clipboard_text(&s) {
                    Task::none()
                } else {
                    clipboard::write(s)
                }
            }

            Msg::AddCustomWord(w) => {
                match self.engine.add_custom_word(&w) {
                    Ok(maybe) => {
                        if let Some(a) = maybe {
                            self.analysis = Some(a);
                        }
                        self.custom_words = self.engine.custom_words_sorted();
                        self.set_toast(format!("เพิ่ม \"{w}\" เข้าพจนานุกรมแล้ว"), ToastTone::Success);
                    }
                    Err(e) => self.set_toast(e, ToastTone::Error),
                }
                Task::none()
            }

            Msg::RemoveCustomWord(w) => {
                if let Ok(maybe) = self.engine.remove_custom_word(&w) {
                    if let Some(a) = maybe {
                        self.analysis = Some(a);
                    }
                    self.custom_words = self.engine.custom_words_sorted();
                    self.set_toast(format!("ลบ \"{w}\" แล้ว"), ToastTone::Info);
                }
                Task::none()
            }

            // Layer 4
            Msg::L4PullAllOpen => {
                let eng = Arc::clone(&self.engine);
                let tx = self.bg_tx.clone();
                self.active_tab = 2;
                self.set_toast(
                    "กำลังสแกนทุกเอกสารที่เปิดอยู่ใน Word / Excel / PowerPoint...",
                    ToastTone::Info,
                );
                std::thread::spawn(move || {
                    let docs = list_all_open_office_documents();
                    if docs.is_empty() {
                        let _ = tx.send(BgEvent::Toast(
                            "ไม่พบเอกสารที่เปิดค้างอยู่ใน Word / Excel / PowerPoint".to_string(),
                            ToastTone::Warning,
                        ));
                        return;
                    }
                    let mut entries = Vec::new();
                    for doc in docs {
                        match doc {
                            ActiveOfficeDocument::LocalFile { path, .. } => {
                                entries.push(CrossDocEntry::File(path));
                            }
                            ActiveOfficeDocument::LiveUnsavedOrCloud {
                                app,
                                display_name,
                                source_key,
                            } => {
                                if let Ok(blocks) = extract_live_blocks_for_named_doc(app, &display_name) {
                                    if !blocks.is_empty() {
                                        entries.push(CrossDocEntry::LiveApp {
                                            app,
                                            source_key,
                                            display_name,
                                            blocks,
                                        });
                                    }
                                }
                            }
                        }
                    }
                    let pulled = entries.len();
                    match eng.add_cross_doc_entries(entries) {
                        Ok(report) => {
                            let tone = if report.issue_count > 0 {
                                ToastTone::Warning
                            } else {
                                ToastTone::Success
                            };
                            let msg = format!(
                                "ดึงไฟล์ที่เปิดอยู่ {pulled} ฉบับสำเร็จ (ชุด L4 รวม {} ฉบับ · พบ {} จุด)",
                                report.document_count, report.issue_count
                            );
                            let _ = tx.send(BgEvent::CrossReportReady {
                                report,
                                toast: (msg, tone),
                            });
                        }
                        Err(e) => {
                            let _ = tx.send(BgEvent::Toast(e, ToastTone::Error));
                        }
                    }
                });
                Task::none()
            }

            Msg::L4AddActiveApp => {
                let eng = Arc::clone(&self.engine);
                let tx = self.bg_tx.clone();
                self.active_tab = 2;
                self.set_toast("กำลังดึงเอกสารที่เปิดดูอยู่เข้าชุด L4...", ToastTone::Info);
                std::thread::spawn(move || {
                    let entry = match get_active_office_document(None) {
                        Ok(Some(ActiveOfficeDocument::LocalFile { path, .. })) => {
                            Some(CrossDocEntry::File(path))
                        }
                        Ok(Some(ActiveOfficeDocument::LiveUnsavedOrCloud {
                            app,
                            display_name,
                            source_key,
                        })) => extract_live_blocks_for_named_doc(app, &display_name)
                            .ok()
                            .filter(|b| !b.is_empty())
                            .map(|blocks| CrossDocEntry::LiveApp {
                                app,
                                source_key,
                                display_name,
                                blocks,
                            }),
                        _ => eng.current_watched_path().map(CrossDocEntry::File),
                    };
                    let Some(entry) = entry else {
                        let _ = tx.send(BgEvent::Toast(
                            "ไม่พบเอกสารที่เปิดอยู่ใน Word / Excel / PowerPoint".to_string(),
                            ToastTone::Warning,
                        ));
                        return;
                    };
                    let name = entry.display_name();
                    match eng.add_cross_doc_entries(vec![entry]) {
                        Ok(report) => {
                            let msg = format!(
                                "เพิ่ม \"{name}\" เข้าชุด L4 แล้ว (รวม {} ฉบับ · พบ {} จุด)",
                                report.document_count, report.issue_count
                            );
                            let _ = tx.send(BgEvent::CrossReportReady {
                                report,
                                toast: (msg, ToastTone::Success),
                            });
                        }
                        Err(e) => {
                            let _ = tx.send(BgEvent::Toast(e, ToastTone::Error));
                        }
                    }
                });
                Task::none()
            }

            Msg::L4RemoveEntry(idx) => {
                let eng = Arc::clone(&self.engine);
                let tx = self.bg_tx.clone();
                std::thread::spawn(move || {
                    if let Ok(report) = eng.remove_cross_doc_path(idx) {
                        let _ = tx.send(BgEvent::CrossReportReady {
                            report,
                            toast: ("ลบไฟล์ออกจากชุดเอกสารแล้ว".to_string(), ToastTone::Info),
                        });
                    }
                });
                Task::none()
            }

            Msg::L4ClearAll => {
                self.engine.clear_cross_doc_paths();
                self.cross_entries.clear();
                self.cross_report = None;
                self.set_toast("ล้างชุดเอกสาร Layer 4 แล้ว", ToastTone::Info);
                Task::none()
            }

            // AI Audit
            Msg::RunAiSingleDoc => {
                if !self.ai_config.is_ready() {
                    self.load_settings_buffers();
                    self.settings_tab = 3;
                    self.show_settings = true;
                    self.set_toast(
                        "กรุณาใส่ AI API Key และเปิดใช้งาน (หากไม่ใช้ แอปทำงานออฟไลน์ปกติ)",
                        ToastTone::Info,
                    );
                    return Task::none();
                }
                if self.is_ai_running {
                    return Task::none();
                }
                self.is_ai_running = true;
                self.set_toast(
                    format!("กำลังตรวจลึกด้วย AI ({})...", self.ai_config.effective_model()),
                    ToastTone::Ai,
                );
                let eng = Arc::clone(&self.engine);
                let tx = self.bg_tx.clone();
                std::thread::spawn(move || match eng.run_ai_audit_on_current() {
                    Ok((updated, summary)) => {
                        let _ = tx.send(BgEvent::AiFinished {
                            updated_single: Some(updated),
                            updated_cross: None,
                            toast: (summary, ToastTone::Ai),
                        });
                    }
                    Err(e) => {
                        let _ = tx.send(BgEvent::AiFinished {
                            updated_single: None,
                            updated_cross: None,
                            toast: (e, ToastTone::Error),
                        });
                    }
                });
                Task::none()
            }

            Msg::RunAiCrossDoc => {
                if !self.ai_config.is_ready() {
                    self.load_settings_buffers();
                    self.settings_tab = 3;
                    self.show_settings = true;
                    return Task::none();
                }
                if self.is_ai_running {
                    return Task::none();
                }
                self.is_ai_running = true;
                self.set_toast(
                    format!(
                        "กำลังตรวจข้ามเอกสาร L4 ด้วย AI ({})...",
                        self.ai_config.effective_model()
                    ),
                    ToastTone::Ai,
                );
                let eng = Arc::clone(&self.engine);
                let tx = self.bg_tx.clone();
                std::thread::spawn(move || match eng.run_ai_audit_on_cross_docs() {
                    Ok((rep, summary)) => {
                        let _ = tx.send(BgEvent::AiFinished {
                            updated_single: None,
                            updated_cross: Some(rep),
                            toast: (summary, ToastTone::Ai),
                        });
                    }
                    Err(e) => {
                        let _ = tx.send(BgEvent::AiFinished {
                            updated_single: None,
                            updated_cross: None,
                            toast: (e, ToastTone::Error),
                        });
                    }
                });
                Task::none()
            }

            Msg::DismissToast => {
                self.toast = None;
                Task::none()
            }

            // Settings handlers
            Msg::SelectSettingsTab(t) => {
                self.recording_shortcut = None;
                self.settings_tab = t.min(4);
                if self.settings_tab == 4 {
                    self.shortcut_warnings = last_windows_hotkey_warnings();
                }
                Task::none()
            }
            Msg::SetSettingsAuditMode(mode) => {
                self.s_audit_mode = mode;
                Task::none()
            }
            Msg::SetOrgName(v) => {
                self.s_org = v;
                Task::none()
            }
            Msg::SetAgencyCode(v) => {
                self.s_agency_code = v;
                Task::none()
            }
            Msg::SetDeprecatedOrgs(v) => {
                self.s_deprecated = v;
                Task::none()
            }
            Msg::SetAgencyAddress(v) => {
                self.s_address = v;
                Task::none()
            }
            Msg::SetFiscalYear(v) => {
                self.s_fiscal = v;
                Task::none()
            }
            Msg::SetAcademicYear(v) => {
                self.s_academic = v;
                Task::none()
            }
            Msg::SetSemester(v) => {
                self.s_semester = v;
                Task::none()
            }
            Msg::SetExecutives(v) => {
                self.s_executives = v;
                Task::none()
            }
            Msg::SetRuleTopic(v) => {
                self.s_rule_topic = v;
                Task::none()
            }
            Msg::SetRuleExpected(v) => {
                self.s_rule_expected = v;
                Task::none()
            }
            Msg::SetRuleForbidden(v) => {
                self.s_rule_forbidden = v;
                Task::none()
            }
            Msg::AddCustomRule => {
                let topic = self.s_rule_topic.trim().to_string();
                let expected = self.s_rule_expected.trim().to_string();
                if topic.is_empty() || expected.is_empty() {
                    self.set_toast("กรุณากรอกทั้งชื่อหัวข้อและค่าที่ถูกต้อง", ToastTone::Warning);
                    return Task::none();
                }
                let forbidden: Vec<String> = self
                    .s_rule_forbidden
                    .split([',', '\n', ';'])
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(ToString::to_string)
                    .collect();
                let mut profile = self.build_profile_from_buffers();
                profile.custom_rules.push(CustomMasterRule {
                    topic: topic.clone(),
                    expected_value: expected,
                    forbidden_variants: forbidden,
                    check_fuzzy: true,
                });
                self.s_rule_topic.clear();
                self.s_rule_expected.clear();
                self.s_rule_forbidden.clear();
                if let Ok(maybe) = self.engine.save_master_profile(profile.clone()) {
                    self.profile = profile;
                    if let Some(a) = maybe {
                        self.analysis = Some(a);
                    }
                    self.set_toast(format!("เพิ่มหัวข้อ \"{topic}\" แล้ว"), ToastTone::Success);
                }
                Task::none()
            }
            Msg::RemoveCustomRule(idx) => {
                if let Ok(maybe) = self.engine.remove_custom_rule(idx) {
                    self.profile = self.engine.master_profile();
                    if let Some(a) = maybe {
                        self.analysis = Some(a);
                    }
                    self.set_toast("ลบหัวข้อ Master แล้ว", ToastTone::Info);
                }
                Task::none()
            }
            Msg::SetStaffRole(v) => {
                self.s_staff_role = v;
                Task::none()
            }
            Msg::SetStaffName(v) => {
                self.s_staff_name = v;
                Task::none()
            }
            Msg::SetStaffPos(v) => {
                self.s_staff_pos = v;
                Task::none()
            }
            Msg::AddStaffMember => {
                let name = self.s_staff_name.trim().to_string();
                if name.is_empty() {
                    self.set_toast("กรุณากรอกชื่อ-นามสกุลบุคลากร", ToastTone::Warning);
                    return Task::none();
                }
                let role = if self.s_staff_role.trim().is_empty() {
                    "บุคลากร".to_string()
                } else {
                    self.s_staff_role.trim().to_string()
                };
                let pos = self.s_staff_pos.trim().to_string();
                let mut profile = self.build_profile_from_buffers();
                profile.staff_members.push(PersonnelMember {
                    role_group: role,
                    full_name: name.clone(),
                    position: pos,
                    department: String::new(),
                });
                self.s_staff_role.clear();
                self.s_staff_name.clear();
                self.s_staff_pos.clear();
                if let Ok(maybe) = self.engine.save_master_profile(profile.clone()) {
                    self.profile = profile;
                    if let Some(a) = maybe {
                        self.analysis = Some(a);
                    }
                    self.set_toast(format!("เพิ่ม \"{name}\" เข้าทำเนียบแล้ว"), ToastTone::Success);
                }
                Task::none()
            }
            Msg::RemoveStaffMember(idx) => {
                if let Ok(maybe) = self.engine.remove_staff_member(idx) {
                    self.profile = self.engine.master_profile();
                    if let Some(a) = maybe {
                        self.analysis = Some(a);
                    }
                    self.set_toast("ลบบุคลากรออกจากทำเนียบแล้ว", ToastTone::Info);
                }
                Task::none()
            }
            Msg::SetNewWord(v) => {
                self.s_new_word = v;
                Task::none()
            }
            Msg::AddNewWordFromSettings => {
                let w = self.s_new_word.trim().to_string();
                if !w.is_empty() {
                    self.s_new_word.clear();
                    return self.update(Msg::AddCustomWord(w));
                }
                Task::none()
            }
            // AI settings
            Msg::ToggleAiEnabled => {
                self.s_ai_enabled = !self.s_ai_enabled;
                Task::none()
            }
            Msg::ToggleAiAuto => {
                self.s_ai_auto = !self.s_ai_auto;
                Task::none()
            }
            Msg::SelectAiProvider(p) => {
                self.s_ai_provider = p;
                self.s_ai_model = p.default_model().to_string();
                self.s_ai_endpoint = p.default_endpoint().to_string();
                Task::none()
            }
            Msg::SetAiKey(v) => {
                self.s_ai_key = v;
                self.last_select_all_id = None;
                Task::none()
            }
            Msg::PasteAiKey => {
                let Some(raw) = read_win_clipboard_text() else {
                    self.set_toast(
                        "ไม่พบข้อความในคลิปบอร์ด กรุณาคัดลอก API Key ก่อนแล้วกดวางใหม่",
                        ToastTone::Warning,
                    );
                    return Task::none();
                };
                let cleaned: String = raw
                    .trim()
                    .chars()
                    .filter(|c| !c.is_control() && !c.is_whitespace())
                    .collect();
                if cleaned.is_empty() {
                    self.set_toast("คลิปบอร์ดว่างเปล่า", ToastTone::Warning);
                    return Task::none();
                }
                let len = cleaned.chars().count();
                let preview: String = cleaned.chars().take(6).collect();
                self.s_ai_key = cleaned;
                self.s_ai_enabled = true;
                self.last_select_all_id = None;
                self.s_ai_test_status = format!(
                    "วาง API Key แล้ว ({preview}... ความยาว {len} ตัวอักษร) — กด 'ทดสอบการเชื่อมต่อ API' หรือ 'บันทึกและตรวจใหม่'"
                );
                self.set_toast(
                    format!("วาง API Key แล้ว ({len} ตัวอักษร) และเปิดใช้งาน AI ให้อัตโนมัติ"),
                    ToastTone::Success,
                );
                text_input::move_cursor_to_end(text_input::Id::new("s_ai_key"))
            }
            Msg::CopyAiKey => {
                let key = self.s_ai_key.trim().to_string();
                if key.is_empty() {
                    self.set_toast("ยังไม่มี API Key ให้คัดลอก", ToastTone::Warning);
                    return Task::none();
                }
                self.set_toast("คัดลอก API Key ไปยังคลิปบอร์ดแล้ว", ToastTone::Success);
                if write_win_clipboard_text(&key) {
                    Task::none()
                } else {
                    clipboard::write(key)
                }
            }
            Msg::ToggleShowAiKey => {
                self.s_ai_show_key = !self.s_ai_show_key;
                Task::none()
            }
            Msg::PasteAiEndpoint => {
                let Some(raw) = read_win_clipboard_text() else {
                    self.set_toast("ไม่พบ URL ในคลิปบอร์ด", ToastTone::Warning);
                    return Task::none();
                };
                let cleaned = raw.trim().replace(['\r', '\n'], "");
                if cleaned.is_empty() {
                    self.set_toast("คลิปบอร์ดว่างเปล่า", ToastTone::Warning);
                    return Task::none();
                }
                self.s_ai_endpoint = cleaned;
                self.set_toast("วาง Endpoint URL แล้ว", ToastTone::Success);
                text_input::move_cursor_to_end(text_input::Id::new("s_ai_endpoint"))
            }
            Msg::NativeInputPasted(field_id, val) => {
                self.last_native_paste = Some(Instant::now());
                self.last_select_all_id = None;
                self.set_input_field(field_id, val);
                if field_id == "s_ai_key" && !self.s_ai_key.trim().is_empty() {
                    self.s_ai_key = self
                        .s_ai_key
                        .trim()
                        .chars()
                        .filter(|c| !c.is_control() && !c.is_whitespace())
                        .collect();
                    self.s_ai_enabled = true;
                }
                Task::none()
            }
            Msg::WinShortcutTriggered(sc) => {
                // หาก iced เพิ่งวางข้อความเองไปเมื่อไม่เกิน 150ms ให้ข้ามเพื่อไม่ให้วางซ้ำ 2 รอบ
                if matches!(sc, WinShortcut::Paste) {
                    if let Some(t) = self.last_native_paste {
                        if t.elapsed() < Duration::from_millis(150) {
                            return Task::none();
                        }
                    }
                }
                adv_widget::operate(find_focused_opt())
                    .map(move |focused| Msg::WinShortcutOnFocused(sc, focused))
            }
            Msg::WinShortcutOnFocused(sc, focused_id) => {
                // เช็กซ้ำอีกครั้งเผื่อ native paste เพิ่งรันในเฟรมเดียวกัน
                if matches!(sc, WinShortcut::Paste) {
                    if let Some(t) = self.last_native_paste {
                        if t.elapsed() < Duration::from_millis(150) {
                            return Task::none();
                        }
                    }
                }
                let matched_field = focused_id.as_ref().and_then(match_input_widget_id);

                // กรณีอยู่แท็บข้อความอิสระ (text_editor) และไม่มีช่อง text_input โฟกัส -> รองรับ Ctrl+V/C/X/A คีย์บอร์ดไทยด้วย!
                if matched_field.is_none() && !self.show_settings && self.active_tab == 3 {
                    match sc {
                        WinShortcut::Paste => {
                            if let Some(clip) = read_win_clipboard_text() {
                                if !clip.is_empty() {
                                    self.free_text.perform(text_editor::Action::Edit(
                                        text_editor::Edit::Paste(Arc::new(clip)),
                                    ));
                                }
                            }
                        }
                        WinShortcut::Copy { native_en: false } => {
                            let txt = self
                                .free_text
                                .selection()
                                .unwrap_or_else(|| self.free_text.text());
                            if !txt.is_empty() {
                                let _ = write_win_clipboard_text(&txt);
                            }
                        }
                        WinShortcut::Cut { native_en: false } => {
                            let txt = self.free_text.selection().unwrap_or_default();
                            if !txt.is_empty() {
                                let _ = write_win_clipboard_text(&txt);
                                self.free_text.perform(text_editor::Action::Edit(
                                    text_editor::Edit::Backspace,
                                ));
                            }
                        }
                        WinShortcut::SelectAll => {
                            self.free_text.perform(text_editor::Action::SelectAll);
                        }
                        _ => {}
                    }
                    return Task::none();
                }

                // กรณีอยู่หน้าตั้งค่า AI API แล้วผู้ใช้กด Ctrl+V โดยยังไม่ทันคลิกเข้ากล่อง API Key -> วางให้ทันที!
                let target_field = match matched_field {
                    Some(f) => Some(f),
                    None if self.show_settings && self.settings_tab == 3 => Some("s_ai_key"),
                    None => None,
                };
                let Some(field) = target_field else {
                    return Task::none();
                };

                match sc {
                    WinShortcut::Paste => {
                        let Some(raw) = read_win_clipboard_text() else {
                            return Task::none();
                        };
                        let cleaned: String = if field == "s_ai_key" {
                            raw.trim()
                                .chars()
                                .filter(|c| !c.is_control() && !c.is_whitespace())
                                .collect()
                        } else {
                            raw.chars()
                                .filter(|c| !c.is_control())
                                .collect::<String>()
                                .trim()
                                .to_string()
                        };
                        if cleaned.is_empty() {
                            return Task::none();
                        }
                        let should_replace = self.last_select_all_id == Some(field)
                            || (field == "s_ai_key" && cleaned.len() >= 12)
                            || (field == "s_ai_endpoint" && cleaned.starts_with("http"))
                            || self.get_input_field(field).map(|s| s.is_empty()).unwrap_or(true);
                        self.last_select_all_id = None;
                        if should_replace {
                            self.set_input_field(field, cleaned.clone());
                        } else if let Some(cur) = self.get_input_field(field) {
                            let merged = format!("{cur}{cleaned}");
                            self.set_input_field(field, merged);
                        }
                        if field == "s_ai_key" {
                            self.s_ai_enabled = true;
                            let len = self.s_ai_key.chars().count();
                            let preview: String = self.s_ai_key.chars().take(6).collect();
                            self.s_ai_test_status = format!(
                                "วาง API Key แล้ว ({preview}... ความยาว {len} ตัวอักษร) — กด 'ทดสอบการเชื่อมต่อ API' ได้เลย"
                            );
                            self.set_toast(
                                format!("วาง API Key แล้ว ({len} ตัวอักษร)"),
                                ToastTone::Success,
                            );
                        }
                        text_input::move_cursor_to_end(text_input::Id::new(field))
                    }
                    WinShortcut::Copy { native_en } => {
                        // โหมดอังกฤษปกติให้ iced คัดลอกเฉพาะข้อความที่เลือกเอง ยกเว้นช่อง API Key ที่ซ่อนอยู่ (iced บล็อก)
                        if native_en && !(field == "s_ai_key" && !self.s_ai_show_key) {
                            return Task::none();
                        }
                        if let Some(val) = self.get_input_field(field).map(|s| s.to_string()) {
                            if !val.is_empty() {
                                let _ = write_win_clipboard_text(&val);
                                if field == "s_ai_key" {
                                    self.set_toast(
                                        "คัดลอก API Key ไปยังคลิปบอร์ดแล้ว",
                                        ToastTone::Success,
                                    );
                                }
                            }
                        }
                        Task::none()
                    }
                    WinShortcut::Cut { native_en } => {
                        if native_en && !(field == "s_ai_key" && !self.s_ai_show_key) {
                            return Task::none();
                        }
                        if let Some(val) = self.get_input_field(field).map(|s| s.to_string()) {
                            if !val.is_empty() {
                                let _ = write_win_clipboard_text(&val);
                                self.set_input_field(field, String::new());
                                self.last_select_all_id = None;
                                if field == "s_ai_key" {
                                    self.set_toast("ตัด API Key ไปยังคลิปบอร์ดแล้ว", ToastTone::Info);
                                }
                            }
                        }
                        Task::none()
                    }
                    WinShortcut::SelectAll => {
                        self.last_select_all_id = Some(field);
                        text_input::select_all(text_input::Id::new(field))
                    }
                }
            }
            Msg::WindowResized(w) => {
                self.window_width = w;
                Task::none()
            }
            Msg::StartRecordShortcut(action) => {
                self.recording_shortcut = Some(action);
                self.set_toast(
                    "กดชุดปุ่มลัดที่ต้องการ (เช่น Ctrl+Alt+D หรือ F9) · กด Esc เพื่อยกเลิก",
                    ToastTone::Ai,
                );
                Task::none()
            }
            Msg::CancelRecordShortcut => {
                self.recording_shortcut = None;
                Task::none()
            }
            Msg::ShortcutKeyPressed { code, modifiers } => {
                let Some(action) = self.recording_shortcut else {
                    return Task::none();
                };
                if code == keyboard::key::Code::Escape {
                    self.recording_shortcut = None;
                    self.set_toast("ยกเลิกการตั้งคีย์ลัดแล้ว", ToastTone::Info);
                    return Task::none();
                }
                if is_modifier_key_code(code) {
                    return Task::none();
                }
                let Some(key_name) = code_to_canonical_key(code) else {
                    self.set_toast(
                        "รองรับปุ่ม A–Z, 0–9, F1–F12 และ Space เท่านั้น",
                        ToastTone::Warning,
                    );
                    return Task::none();
                };
                let spec = HotkeySpec::new(
                    modifiers.control(),
                    modifiers.alt(),
                    modifiers.shift(),
                    modifiers.logo(),
                    key_name,
                );
                if !spec.is_valid_global() {
                    self.set_toast(
                        "กรุณากดร่วมกับ Ctrl, Alt หรือ Win (หรือใช้ปุ่ม F1–F12)",
                        ToastTone::Warning,
                    );
                    return Task::none();
                }
                let mut next = self.shortcuts.clone();
                *next.get_mut(action) = spec.clone();
                self.recording_shortcut = None;
                self.apply_and_save_shortcuts(
                    next,
                    &format!("ตั้งคีย์ลัดใหม่เป็น {} เรียบร้อย", spec.display_label_windows()),
                );
                Task::none()
            }
            Msg::ToggleShortcutEnabled(action) => {
                let mut next = self.shortcuts.clone();
                let item = next.get_mut(action);
                item.enabled = !item.enabled;
                let msg = if item.enabled {
                    format!("เปิดใช้งานคีย์ลัด {} แล้ว", item.display_label_windows())
                } else {
                    format!("ปิดใช้งานคีย์ลัด \"{}\" แล้ว", action.title_th())
                };
                self.apply_and_save_shortcuts(next, &msg);
                Task::none()
            }
            Msg::ApplyShortcutPreset(preset, label) => {
                self.recording_shortcut = None;
                self.apply_and_save_shortcuts(preset, &format!("ใช้ชุดคีย์ลัด {label} แล้ว"));
                Task::none()
            }
            Msg::ResetShortcutsDefault => {
                self.recording_shortcut = None;
                self.apply_and_save_shortcuts(
                    ShortcutConfig::default_windows(),
                    "คืนค่าคีย์ลัดเริ่มต้น (Ctrl+Alt+D / R / C) แล้ว",
                );
                Task::none()
            }
            Msg::SetAiModel(v) => {
                self.s_ai_model = v;
                Task::none()
            }
            Msg::SetAiEndpoint(v) => {
                self.s_ai_endpoint = v;
                Task::none()
            }
            Msg::SetAiExtra(v) => {
                self.s_ai_extra = v;
                Task::none()
            }
            Msg::ClearAiKey => {
                self.s_ai_key.clear();
                self.s_ai_enabled = false;
                self.s_ai_auto = false;
                self.s_ai_test_status =
                    "ล้าง API Key แล้ว — แอปจะทำงานออฟไลน์ด้วยระบบ Pure Rust ปกติ".to_string();
                Task::none()
            }
            Msg::TestAiConnection => {
                let cfg = self.build_ai_config_from_buffers();
                let tx = self.bg_tx.clone();
                self.s_ai_test_status = "กำลังทดสอบการเชื่อมต่อ AI API...".to_string();
                std::thread::spawn(move || match test_ai_connection(&cfg) {
                    Ok(ok_msg) => {
                        let _ = tx.send(BgEvent::AiTestResult {
                            message: ok_msg,
                            ok: true,
                        });
                    }
                    Err(err_msg) => {
                        let _ = tx.send(BgEvent::AiTestResult {
                            message: err_msg,
                            ok: false,
                        });
                    }
                });
                Task::none()
            }
            Msg::SaveAllSettings => {
                let profile = self.build_profile_from_buffers();
                let ai_cfg = self.build_ai_config_from_buffers();
                let ai_res = self.engine.save_ai_config(ai_cfg.clone());
                let prof_res = self.engine.save_master_profile(profile.clone());
                self.profile = profile;
                self.ai_config = ai_cfg;
                self.show_settings = false;
                match (prof_res, ai_res) {
                    (Ok(Some(a)), Ok(())) => {
                        self.analysis = Some(a);
                        self.set_toast(
                            "บันทึกการตั้งค่าทั้งหมดและตรวจเอกสารใหม่แล้ว",
                            ToastTone::Success,
                        );
                    }
                    (Ok(None), Ok(())) => {
                        self.set_toast("บันทึกการตั้งค่าเรียบร้อยแล้ว", ToastTone::Success);
                    }
                    (Err(e), _) | (_, Err(e)) => self.set_toast(e, ToastTone::Error),
                }
                Task::none()
            }
        }
    }

    fn spawn_open_single_file(&mut self, path: PathBuf) {
        let Some(fmt) = detect_format_from_path(&path) else {
            self.set_toast(
                "ไม่รองรับไฟล์นามสกุลนี้ (รองรับ Word, Excel, CSV, PPTX, PDF, ODT, RTF, TXT)",
                ToastTone::Error,
            );
            return;
        };
        let mode = match fmt {
            DocumentFormat::ExcelWorkbook => "Excel Sync (Ctrl+S)",
            DocumentFormat::CsvSpreadsheet => "CSV Sync",
            DocumentFormat::PowerPointPptx => "PowerPoint Sync",
            DocumentFormat::PdfDocument => "PDF Pure Rust",
            DocumentFormat::WordDocx => "OOXML Sync (Ctrl+S)",
            DocumentFormat::WordLegacyDoc => "Word (.doc) Sync",
            _ => "Auto Sync (Ctrl+S)",
        }
        .to_string();

        self.bg_pending = self.bg_pending.saturating_add(1);
        self.visible_card_limit = 25;
        let eng = Arc::clone(&self.engine);
        let tx = self.bg_tx.clone();
        std::thread::spawn(move || match eng.analyze_path(&path) {
            Ok(analysis) => {
                let eng_w = Arc::clone(&eng);
                let tx_w = tx.clone();
                let mode_w = mode.clone();
                if let Ok(handle) = DocxWatcherHandle::start(path, move |changed| {
                    if let Ok(updated) = eng_w.analyze_path(&changed) {
                        let ms = updated.elapsed_ms;
                        let _ = tx_w.send(BgEvent::AnalysisReady {
                            result: updated,
                            mode_override: Some(mode_w.clone()),
                            toast: Some((
                                format!("ซิงก์เอกสารอัตโนมัติ ({ms} ms)"),
                                ToastTone::Success,
                            )),
                            trigger_auto_ai: false,
                        });
                    }
                }) {
                    eng.set_watcher(Some(handle));
                }
                let name = analysis.file_name.clone();
                let ms = analysis.elapsed_ms;
                let sum = analysis.summary_label.clone();
                let _ = tx.send(BgEvent::AnalysisReady {
                    result: analysis,
                    mode_override: Some(mode),
                    toast: Some((
                        format!("ตรวจ {name} ({sum}) เสร็จใน {ms} ms"),
                        ToastTone::Success,
                    )),
                    trigger_auto_ai: true,
                });
            }
            Err(e) => {
                let _ = tx.send(BgEvent::Toast(e, ToastTone::Error));
            }
        });
    }

    fn spawn_add_cross_paths(&mut self, paths: Vec<PathBuf>) {
        self.bg_pending = self.bg_pending.saturating_add(1);
        let expanded = expand_paths_with_folders(paths);
        if expanded.is_empty() {
            self.set_toast("ไม่พบไฟล์เอกสารที่รองรับในรายการที่เลือก", ToastTone::Warning);
            return;
        }
        let added = expanded.len();
        self.active_tab = 2;
        self.set_toast(format!("กำลังวิเคราะห์ชุดเอกสาร ({added} ไฟล์)..."), ToastTone::Info);
        let eng = Arc::clone(&self.engine);
        let tx = self.bg_tx.clone();
        std::thread::spawn(move || match eng.add_cross_doc_paths(expanded) {
            Ok(report) => {
                let tone = if report.issue_count > 0 {
                    ToastTone::Warning
                } else {
                    ToastTone::Success
                };
                let msg = format!(
                    "ตรวจชุดเอกสาร {} ฉบับเสร็จสิ้น · พบ {} จุด",
                    report.document_count, report.issue_count
                );
                let _ = tx.send(BgEvent::CrossReportReady {
                    report,
                    toast: (msg, tone),
                });
            }
            Err(e) => {
                let _ = tx.send(BgEvent::Toast(e, ToastTone::Error));
            }
        });
    }

    fn spawn_analyze_free_text(&mut self, txt: String, label: &str) {
        self.bg_pending = self.bg_pending.saturating_add(1);
        self.visible_card_limit = 25;
        let eng = Arc::clone(&self.engine);
        let tx = self.bg_tx.clone();
        let lbl = label.to_string();
        std::thread::spawn(move || match eng.analyze_free_text(&txt, &lbl) {
            Ok(res) => {
                let msg = format!(
                    "ตรวจแล้ว: สอดคล้อง {} · คำผิด {} ({} ms)",
                    res.consistency.issue_count, res.spelling.issue_count, res.elapsed_ms
                );
                let _ = tx.send(BgEvent::AnalysisReady {
                    result: res,
                    mode_override: Some("ตรวจข้อความอิสระ".to_string()),
                    toast: Some((msg, ToastTone::Success)),
                    trigger_auto_ai: true,
                });
            }
            Err(e) => {
                let _ = tx.send(BgEvent::Toast(e, ToastTone::Error));
            }
        });
    }

    // ========================================================================
    // Minimalist Studio View
    // ========================================================================

    fn view(&self) -> Element<'_, Msg> {
        let p = WinPalette::for_mode(self.is_dark);

        let header = self.view_header(&p);

        let body: Element<'_, Msg> = if self.show_settings {
            self.view_settings(&p)
        } else {
            let action_bar = self.view_action_bar(&p);
            let mode_bar = self.view_mode_bar(&p);
            let seg_bar = self.view_seg_tabs(&p);
            let main_area = match self.active_tab {
                0 => self.view_consistency_tab(&p),
                1 => self.view_spelling_tab(&p),
                2 => self.view_cross_doc_tab(&p),
                _ => self.view_freetext_tab(&p),
            };
            column![action_bar, mode_bar, seg_bar, main_area]
                .spacing(6)
                .height(Length::Fill)
                .into()
        };

        let mut root_col = column![header, body].spacing(0).height(Length::Fill);

        if let Some((msg, tone, _)) = &self.toast {
            root_col = root_col.push(self.view_toast_banner(msg, *tone, &p));
        }
        root_col = root_col.push(self.view_footer(&p));

        let base: Element<'_, Msg> = container(root_col)
            .width(Length::Fill)
            .height(Length::Fill)
            .style(move |_| container::Style {
                background: Some(Background::Color(p.window_bg)),
                ..Default::default()
            })
            .into();

        if self.show_summary_popup {
            stack![base, self.view_summary_popup_modal(&p)]
                .width(Length::Fill)
                .height(Length::Fill)
                .into()
        } else {
            base
        }
    }

    fn view_header(&self, p: &WinPalette) -> Element<'_, Msg> {
        let p = *p;
        let is_compact = self.window_width < 390.0;
        let mut left = Row::new().spacing(7).align_y(Alignment::Center);
        if let Some(logo) = &self.header_logo {
            left = left.push(
                container(
                    iced_image::Image::new(logo.clone())
                        .width(Length::Fixed(22.0))
                        .height(Length::Fixed(22.0)),
                )
                .style(|_| container::Style {
                    border: Border {
                        radius: 5.0.into(),
                        ..Default::default()
                    },
                    ..Default::default()
                }),
            );
        }
        left = left.push(
            text("DocChecker TH")
                .size(if is_compact { 13.5 } else { 14.5 })
                .color(p.ink_primary)
                .wrapping(text::Wrapping::None),
        );

        if let Some(fmt) = self.analysis.as_ref().and_then(|a| a.format) {
            let badge = container(
                text(fmt.short_badge())
                    .size(9.5)
                    .color(p.accent)
                    .wrapping(text::Wrapping::None),
            )
            .padding([2, 7])
            .style(move |_| container::Style {
                background: Some(Background::Color(p.accent_soft)),
                border: Border {
                    radius: 6.0.into(),
                    ..Default::default()
                },
                ..Default::default()
            });
            left = left.push(badge);
        }

        let pin_btn = icon_btn(
            if self.always_on_top {
                WinIconKind::Pin
            } else {
                WinIconKind::PinSlash
            },
            15.0,
            if self.always_on_top {
                "ปักหมุดทับหน้าต่างอื่นอยู่ (คลิกเพื่อยกเลิก)"
            } else {
                "ปักหมุดให้อยู่ด้านบนตลอดเวลา"
            },
            if self.always_on_top {
                p.accent_soft
            } else {
                Color::TRANSPARENT
            },
            if self.always_on_top {
                p.accent
            } else {
                p.ink_secondary
            },
            p.seg_track,
            Msg::TogglePin,
            p,
        );
        let export_btn = icon_btn(
            WinIconKind::Share,
            15.0,
            "ส่งออกรายงานสรุปผลตรวจ (.md)",
            Color::TRANSPARENT,
            p.ink_secondary,
            p.seg_track,
            Msg::SaveReportMarkdown,
            p,
        );
        let clip_btn = icon_btn(
            WinIconKind::Clipboard,
            15.0,
            "ตรวจข้อความจากคลิปบอร์ดทันที",
            Color::TRANSPARENT,
            p.ink_secondary,
            p.seg_track,
            Msg::QuickClipboardCheck,
            p,
        );
        let theme_btn = icon_btn(
            if self.is_dark {
                WinIconKind::Sun
            } else {
                WinIconKind::Moon
            },
            15.0,
            if self.is_dark {
                "สลับเป็นโหมดสว่าง"
            } else {
                "สลับเป็นโหมดมืด"
            },
            Color::TRANSPARENT,
            p.ink_secondary,
            p.seg_track,
            Msg::ToggleTheme,
            p,
        );
        let cfg_btn = icon_btn(
            if self.show_settings {
                WinIconKind::Back
            } else {
                WinIconKind::Gear
            },
            15.0,
            if self.show_settings {
                "กลับหน้าตรวจเอกสาร"
            } else {
                "ตั้งค่าหน่วยงาน / AI / คีย์ลัด"
            },
            if self.show_settings {
                p.primary_bg
            } else {
                Color::TRANSPARENT
            },
            if self.show_settings {
                p.primary_fg
            } else {
                p.ink_secondary
            },
            if self.show_settings {
                p.primary_bg
            } else {
                p.seg_track
            },
            if self.show_settings {
                Msg::CloseSettings
            } else {
                Msg::OpenSettings(0)
            },
            p,
        );

        let bar = row![
            left,
            horizontal_space(),
            pin_btn,
            export_btn,
            clip_btn,
            theme_btn,
            cfg_btn
        ]
        .spacing(3)
        .align_y(Alignment::Center);

        container(responsive_center(bar.into(), self.window_width, 980.0))
            .width(Length::Fill)
            .padding([9, 14])
            .style(move |_| container::Style {
                background: Some(Background::Color(p.header_bg)),
                border: Border {
                    color: p.hairline,
                    width: 1.0,
                    radius: 0.0.into(),
                },
                ..Default::default()
            })
            .into()
    }

    fn view_action_bar(&self, p: &WinPalette) -> Element<'_, Msg> {
        let p = *p;
        let detect = button(
            row![
                win_icon(WinIconKind::Sparkles, 14.0, p.primary_fg),
                text("ตรวจแอปที่เปิด")
                    .size(12.5)
                    .color(p.primary_fg)
                    .wrapping(text::Wrapping::None),
            ]
            .spacing(6)
            .align_y(Alignment::Center),
        )
        .width(Length::FillPortion(5))
        .padding([9, 12])
        .style(move |_, status| {
            let bg = match status {
                button::Status::Hovered => blend_color(p.primary_bg, p.accent, 0.14),
                button::Status::Pressed => blend_color(p.primary_bg, Color::BLACK, 0.12),
                _ => p.primary_bg,
            };
            button::Style {
                background: Some(Background::Color(bg)),
                text_color: p.primary_fg,
                border: Border {
                    radius: 10.0.into(),
                    ..Default::default()
                },
                shadow: Shadow {
                    color: Color::from_rgba(0.0, 0.0, 0.0, 0.10),
                    offset: Vector::new(0.0, 1.0),
                    blur_radius: 3.0,
                },
                ..Default::default()
            }
        })
        .on_press(Msg::DetectActiveApp);

        let pick = button(
            row![
                win_icon(WinIconKind::Folder, 14.0, p.ink_primary),
                text("เปิดไฟล์")
                    .size(12.5)
                    .color(p.ink_primary)
                    .wrapping(text::Wrapping::None),
            ]
            .spacing(6)
            .align_y(Alignment::Center),
        )
        .width(Length::FillPortion(4))
        .padding([9, 12])
        .style(move |_, status| {
            let bg = match status {
                button::Status::Hovered => p.seg_track,
                _ => p.card_bg,
            };
            button::Style {
                background: Some(Background::Color(bg)),
                text_color: p.ink_primary,
                border: Border {
                    color: p.card_border,
                    width: 1.0,
                    radius: 10.0.into(),
                },
                shadow: card_shadow(self.is_dark),
                ..Default::default()
            }
        })
        .on_press(Msg::PickFiles(false));

        let refresh_btn = button(
            container(win_icon(WinIconKind::Refresh, 15.0, p.ink_secondary))
                .width(Length::Fixed(18.0))
                .height(Length::Fixed(18.0))
                .align_x(alignment::Horizontal::Center)
                .align_y(alignment::Vertical::Center),
        )
        .padding([8, 9])
        .style(move |_, status| {
            let bg = match status {
                button::Status::Hovered => p.seg_track,
                _ => p.card_bg,
            };
            button::Style {
                background: Some(Background::Color(bg)),
                text_color: p.ink_secondary,
                border: Border {
                    color: p.card_border,
                    width: 1.0,
                    radius: 10.0.into(),
                },
                shadow: card_shadow(self.is_dark),
                ..Default::default()
            }
        })
        .on_press(Msg::RefreshCurrent);

        let refresh = tooltip(
            refresh_btn,
            container(text("ตรวจซ้ำไฟล์ปัจจุบัน").size(10.5).color(p.ink_primary))
                .padding([4, 8])
                .style(move |_| container::Style {
                    background: Some(Background::Color(p.card_bg)),
                    border: Border {
                        color: p.card_border,
                        width: 1.0,
                        radius: 6.0.into(),
                    },
                    shadow: Shadow {
                        color: Color::from_rgba(0.0, 0.0, 0.0, 0.14),
                        offset: Vector::new(0.0, 2.0),
                        blur_radius: 6.0,
                    },
                    ..Default::default()
                }),
            tooltip::Position::Bottom,
        );

        let content = row![detect, pick, refresh]
            .spacing(7)
            .align_y(Alignment::Center);
        container(responsive_center(content.into(), self.window_width, 980.0))
            .padding(pad4(10.0, 14.0, 2.0, 14.0))
            .width(Length::Fill)
            .into()
    }

    fn view_mode_bar(&self, p: &WinPalette) -> Element<'_, Msg> {
        let p = *p;
        let cur = self.profile.effective_audit_mode();
        let compact = self.window_width < 395.0;
        let modes = [
            (
                AuditMode::AgencyMaster,
                4u16,
                if compact { "Master" } else { "หน่วยงานเรา (Master)" },
            ),
            (
                AuditMode::ExternalMajority,
                4u16,
                if compact { "เสียงข้างมาก" } else { "ที่อื่น (เสียงข้างมาก)" },
            ),
            (AuditMode::General, 2u16, "ทั่วไป"),
        ];

        let mut mode_row = Row::new().spacing(3).padding(3);
        for (mode, portion, label) in modes {
            let active = cur == mode;
            let (bg, fg) = if active {
                match mode {
                    AuditMode::ExternalMajority => (p.accent, Color::WHITE),
                    _ => (p.primary_bg, p.primary_fg),
                }
            } else {
                (Color::TRANSPARENT, p.ink_secondary)
            };
            let btn = button(
                text(label)
                    .size(11.0)
                    .color(fg)
                    .wrapping(text::Wrapping::None)
                    .align_x(alignment::Horizontal::Center),
            )
            .width(Length::FillPortion(portion))
            .padding([6, 6])
            .style(move |_, status| {
                let b = if active {
                    bg
                } else if matches!(status, button::Status::Hovered) {
                    Color::from_rgba(0.5, 0.5, 0.5, 0.08)
                } else {
                    Color::TRANSPARENT
                };
                button::Style {
                    background: Some(Background::Color(b)),
                    text_color: fg,
                    border: Border {
                        radius: 7.5.into(),
                        ..Default::default()
                    },
                    shadow: if active {
                        Shadow {
                            color: Color::from_rgba(0.0, 0.0, 0.0, 0.12),
                            offset: Vector::new(0.0, 1.0),
                            blur_radius: 3.0,
                        }
                    } else {
                        Shadow::default()
                    },
                    ..Default::default()
                }
            })
            .on_press(Msg::SelectAuditModeQuick(mode));
            mode_row = mode_row.push(btn);
        }

        let track = container(mode_row)
            .width(Length::Fill)
            .style(move |_| container::Style {
                background: Some(Background::Color(p.seg_track)),
                border: Border {
                    radius: 10.0.into(),
                    ..Default::default()
                },
                ..Default::default()
            });

        container(responsive_center(track.into(), self.window_width, 980.0))
            .padding([0, 14])
            .width(Length::Fill)
            .into()
    }

    fn view_seg_tabs(&self, p: &WinPalette) -> Element<'_, Msg> {
        let p = *p;
        let (c_cnt, s_cnt) = self
            .analysis
            .as_ref()
            .map(|a| (a.consistency.issue_count, a.grouped_spelling_issues().len()))
            .unwrap_or((0, 0));
        let l4_cnt = self
            .cross_report
            .as_ref()
            .map(|r| r.issue_count)
            .unwrap_or(0);

        let items = [
            (0usize, format!("สอดคล้อง {c_cnt}")),
            (1usize, format!("คำผิด {s_cnt}")),
            (
                2usize,
                if l4_cnt > 0 {
                    format!("ชุด L4 · {l4_cnt}")
                } else {
                    "ชุด L4".to_string()
                },
            ),
            (3usize, "อิสระ".to_string()),
        ];

        let mut seg_row = Row::new().spacing(4).padding(3);
        for (idx, lbl) in items {
            let active = self.active_tab == idx;
            let btn = button(
                text(lbl)
                    .size(11.5)
                    .color(if active { p.ink_primary } else { p.ink_secondary })
                    .wrapping(text::Wrapping::None)
                    .align_x(alignment::Horizontal::Center),
            )
            .width(Length::Fill)
            .padding([6, 4])
            .style(move |_, status| button::Style {
                background: if active {
                    Some(Background::Color(p.card_bg))
                } else if matches!(status, button::Status::Hovered) {
                    Some(Background::Color(Color::from_rgba(0.5, 0.5, 0.5, 0.06)))
                } else {
                    None
                },
                text_color: if active { p.ink_primary } else { p.ink_secondary },
                border: Border {
                    color: if active { p.card_border } else { Color::TRANSPARENT },
                    width: if active { 1.0 } else { 0.0 },
                    radius: 8.0.into(),
                },
                shadow: if active {
                    Shadow {
                        color: Color::from_rgba(0.0, 0.0, 0.0, 0.07),
                        offset: Vector::new(0.0, 1.0),
                        blur_radius: 3.0,
                    }
                } else {
                    Shadow::default()
                },
                ..Default::default()
            })
            .on_press(Msg::SelectMainTab(idx));
            seg_row = seg_row.push(btn);
        }

        let track = container(seg_row)
            .width(Length::Fill)
            .style(move |_| container::Style {
                background: Some(Background::Color(p.seg_track)),
                border: Border {
                    radius: 10.0.into(),
                    ..Default::default()
                },
                ..Default::default()
            });

        container(responsive_center(track.into(), self.window_width, 980.0))
            .padding([0, 14])
            .width(Length::Fill)
            .into()
    }

    fn view_consistency_tab(&self, p: &WinPalette) -> Element<'_, Msg> {
        let p = *p;
        let is_wide = self.window_width >= 780.0;

        if let Some(report) = &self.analysis {
            let ai_bar = self.view_ai_bar(&p);
            let fix_sum = report.build_fix_summary();
            let summary_card = self.view_fix_summary_card(
                &fix_sum,
                &report.file_name,
                report.format,
                &p,
            );

            let mut detail_col = Column::new().spacing(10);
            let issues = &report.consistency.issues;
            if issues.is_empty() {
                let title = match self.profile.effective_audit_mode() {
                    AuditMode::AgencyMaster => {
                        "ผ่านครบ Master + 3 ชั้น (L1 สารบรรณ · L2 องค์ประกอบ · L3 คณิต/วันที่)"
                    }
                    AuditMode::ExternalMajority => {
                        "ผ่านเกณฑ์เสียงข้างมาก + ระเบียบ สกร. ทั่วไป ไม่พบจุดผิดปกติ"
                    }
                    AuditMode::General => "ไม่พบความขัดแย้งของข้อมูลและตัวเลข",
                };
                detail_col = detail_col.push(view_empty_card(
                    title,
                    &format!("ตรวจครบ {} ({}) เรียบร้อยแล้ว", report.file_name, report.summary_label),
                    true,
                    &p,
                ));
            } else {
                let mut cats: Vec<(IssueCategory, String)> = Vec::new();
                for item in issues {
                    if !cats.iter().any(|(c, _)| *c == item.category) {
                        cats.push((item.category, item.badge_label.clone()));
                    }
                }
                if cats.len() > 1 {
                    let mut chip_row = Row::new().spacing(5);
                    let all_active = self.category_filter.is_none();
                    chip_row = chip_row.push(flat_btn(
                        &format!("ทั้งหมด {}", issues.len()),
                        11.0,
                        if all_active { p.primary_bg } else { p.card_bg },
                        if all_active { p.primary_fg } else { p.ink_secondary },
                        Some(p.card_border),
                        Msg::SetCategoryFilter(None),
                    ));
                    for (cat, lbl) in cats {
                        let act = self.category_filter == Some(cat);
                        chip_row = chip_row.push(flat_btn(
                            &lbl,
                            11.0,
                            if act { p.primary_bg } else { p.card_bg },
                            if act { p.primary_fg } else { p.ink_secondary },
                            Some(p.card_border),
                            Msg::SetCategoryFilter(Some(cat)),
                        ));
                    }
                    detail_col = detail_col.push(chip_row.wrap());
                }

                for issue in issues
                    .iter()
                    .filter(|i| self.category_filter.map(|f| i.category == f).unwrap_or(true))
                    .take(self.visible_card_limit)
                {
                    detail_col = detail_col.push(self.view_consistency_card(issue, report.format, &p));
                }
                let total_filtered = issues
                    .iter()
                    .filter(|i| self.category_filter.map(|f| i.category == f).unwrap_or(true))
                    .count();
                if total_filtered > self.visible_card_limit {
                    let rem = total_filtered - self.visible_card_limit;
                    detail_col = detail_col.push(flat_btn(
                        &format!("แสดงเพิ่มเติม (+25 รายการ · เหลืออีก {rem})"),
                        11.5,
                        p.card_bg,
                        p.accent,
                        Some(p.card_border),
                        Msg::LoadMoreCards,
                    ));
                }
            }

            if is_wide {
                let left_col = scrollable(
                    column![ai_bar, summary_card]
                        .spacing(10)
                        .padding(pad4(4.0, 4.0, 14.0, 0.0)),
                )
                .width(Length::Fixed(348.0))
                .height(Length::Fill);

                let right_col = scrollable(detail_col.padding(pad4(4.0, 2.0, 14.0, 4.0)))
                    .width(Length::Fill)
                    .height(Length::Fill);

                let split = row![left_col, right_col]
                    .spacing(12)
                    .height(Length::Fill)
                    .width(Length::Fill);

                container(responsive_center(split.into(), self.window_width, 980.0))
                    .padding(pad4(0.0, 14.0, 0.0, 14.0))
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .into()
            } else {
                let col = column![ai_bar, summary_card, detail_col]
                    .spacing(10)
                    .padding(pad4(4.0, 14.0, 14.0, 14.0));
                scrollable(responsive_center(col.into(), self.window_width, 980.0))
                    .height(Length::Fill)
                    .width(Length::Fill)
                    .into()
            }
        } else {
            let col = column![view_empty_card(
                "พร้อมตรวจเอกสารทุกชนิด (L1–L4 + AI เสริม)",
                "ลาก 1 ไฟล์มาวางเพื่อตรวจทันที · ลากหลายไฟล์หรือโฟลเดอร์เพื่อตรวจข้ามเอกสาร (L4)\nรองรับ Word · Excel · PowerPoint · PDF · CSV · คลิปบอร์ด · ข้อความอิสระ",
                false,
                &p,
            )]
            .spacing(10)
            .padding(pad4(4.0, 14.0, 14.0, 14.0));
            scrollable(responsive_center(col.into(), self.window_width, 820.0))
                .height(Length::Fill)
                .width(Length::Fill)
                .into()
        }
    }

    fn view_fix_summary_card(
        &self,
        summary: &ActionableFixSummary,
        file_name: &str,
        doc_format: Option<DocumentFormat>,
        p: &WinPalette,
    ) -> Element<'_, Msg> {
        let p = *p;
        let checklist_text = summary.to_plain_checklist(file_name);
        let supports_jump = matches!(
            doc_format,
            None | Some(
                DocumentFormat::WordDocx
                    | DocumentFormat::WordLegacyDoc
                    | DocumentFormat::ExcelWorkbook
                    | DocumentFormat::PowerPointPptx
                    | DocumentFormat::PdfDocument
            )
        );

        let mut card = Column::new().spacing(6);
        let title_col = if summary.is_clean {
            p.ok_ink
        } else if summary.urgent_count > 0 {
            p.danger
        } else {
            p.ink_primary
        };

        let mut hdr_row = row![
            column![
                text("สรุปสิ่งที่ต้องแก้ไข").size(12.5).color(p.ink_primary),
                text(win_safe(&summary.headline)).size(11.5).color(title_col),
            ]
            .spacing(2)
            .width(Length::Fill),
        ]
        .spacing(6)
        .align_y(Alignment::Center);

        if !summary.is_clean {
            hdr_row = hdr_row.push(flat_btn(
                "ดูทั้งหมด",
                11.0,
                p.accent_soft,
                p.accent,
                Some(p.accent),
                Msg::OpenSummaryPopup,
            ));
        }
        hdr_row = hdr_row.push(flat_btn(
            "คัดลอกสรุป",
            11.0,
            p.card_bg,
            p.ink_primary,
            Some(p.card_border),
            Msg::CopyText(checklist_text),
        ));
        card = card.push(hdr_row);

        for item in summary.items.iter().take(6) {
            let (tag_bg, tag_fg) = match item.priority {
                FixPriority::Urgent | FixPriority::Spelling => (p.danger_soft, p.danger),
                FixPriority::Warning => (p.seg_track, p.warning),
                FixPriority::Info => (p.accent_soft, p.accent),
            };
            let line = if item.location_label.is_empty() {
                item.action_text.clone()
            } else {
                format!("{} ({})", item.action_text, item.location_label)
            };

            let mut item_row = row![
                container(text(item.tag.clone()).size(10.5).color(tag_fg))
                    .padding([3, 7])
                    .style(move |_| container::Style {
                        background: Some(Background::Color(tag_bg)),
                        border: Border {
                            radius: 5.0.into(),
                            ..Default::default()
                        },
                        ..Default::default()
                    }),
                text(win_safe(&line))
                    .size(11.2)
                    .color(p.ink_secondary)
                    .width(Length::Fill),
            ]
            .spacing(6)
            .align_y(Alignment::Center);

            if supports_jump && !item.jump_text.is_empty() {
                item_row = item_row.push(jump_btn(
                    None,
                    Msg::JumpTo {
                        text: item.jump_text.clone(),
                        section: item.jump_section.clone(),
                        occurrence: item.jump_occurrence,
                        source_part: item.jump_source_part.clone(),
                        format: doc_format,
                    },
                    p,
                ));
            }
            card = card.push(item_row);
        }

        if summary.items.len() > 6 {
            let more_lbl = format!(
                "ดูสรุปทั้งหมดครบทุกจุด (+{} รายการ)",
                summary.items.len() - 6
            );
            card = card.push(
                button(
                    row![
                        text(more_lbl)
                            .size(11.0)
                            .color(p.accent)
                            .wrapping(text::Wrapping::None),
                        win_icon(WinIconKind::ArrowUpRight, 12.0, p.accent),
                    ]
                    .spacing(4)
                    .align_y(Alignment::Center),
                )
                .width(Length::Fill)
                .padding([6, 10])
                .style(move |_, _| button::Style {
                    background: Some(Background::Color(p.seg_track)),
                    text_color: p.accent,
                    border: Border {
                        color: p.card_border,
                        width: 1.0,
                        radius: 8.0.into(),
                    },
                    ..Default::default()
                })
                .on_press(Msg::OpenSummaryPopup),
            );
        }

        let border_col = if summary.is_clean {
            p.ok_border
        } else if summary.urgent_count > 0 {
            p.danger
        } else {
            p.card_border
        };
        let bg_col = if summary.is_clean {
            p.ok_soft
        } else {
            p.card_bg
        };

        container(card)
            .padding(12)
            .width(Length::Fill)
            .style(move |_| container::Style {
                background: Some(Background::Color(bg_col)),
                border: Border {
                    color: border_col,
                    width: 1.2,
                    radius: 12.0.into(),
                },
                ..Default::default()
            })
            .into()
    }

    fn view_summary_popup_modal(&self, p: &WinPalette) -> Element<'_, Msg> {
        let p = *p;
        let cur_mode = self.profile.effective_audit_mode();
        let active_flt = self.summary_popup_filter;

        let (subtitle, checklist_txt, total_cnt, urgent_cnt, spell_cnt, warn_cnt, items_list): (
            String,
            String,
            usize,
            usize,
            usize,
            usize,
            Element<'_, Msg>,
        ) = if let Some(report) = &self.analysis {
            let summary = report.build_fix_summary();
            let doc_format = report.format;
            let checklist = summary.to_plain_checklist(&report.file_name);
            let supports_jump = matches!(
                doc_format,
                None | Some(
                    DocumentFormat::WordDocx
                        | DocumentFormat::WordLegacyDoc
                        | DocumentFormat::ExcelWorkbook
                        | DocumentFormat::PowerPointPptx
                        | DocumentFormat::PdfDocument
                )
            );

            let filtered: Vec<&crate::FixActionItem> = summary
                .items
                .iter()
                .filter(|item| match active_flt {
                    None => true,
                    Some(FixPriority::Warning) => {
                        matches!(item.priority, FixPriority::Warning | FixPriority::Info)
                    }
                    Some(pr) => item.priority == pr,
                })
                .collect();

            let mut list_col = Column::new().spacing(7).padding(pad4(2.0, 4.0, 8.0, 2.0));
            if filtered.is_empty() {
                list_col = list_col.push(view_empty_card(
                    if summary.is_clean {
                        "ผ่านเกณฑ์เรียบร้อย — ไม่พบจุดต้องแก้ไข"
                    } else {
                        "ไม่มีรายการในหมวดนี้"
                    },
                    "สามารถสลับหมวดด้านบนเพื่อดูรายการทั้งหมดได้",
                    true,
                    &p,
                ));
            } else {
                for (idx, item) in filtered.iter().enumerate() {
                    let (tag_bg, tag_fg) = match item.priority {
                        FixPriority::Urgent | FixPriority::Spelling => (p.danger_soft, p.danger),
                        FixPriority::Warning => (p.seg_track, p.warning),
                        FixPriority::Info => (p.accent_soft, p.accent),
                    };

                    let mut text_col = column![text(win_safe(&item.action_text))
                        .size(11.5)
                        .color(p.ink_primary)]
                    .spacing(2)
                    .width(Length::Fill);
                    if !item.location_label.is_empty() {
                        text_col = text_col.push(
                            text(item.location_label.clone())
                                .size(10.5)
                                .color(p.ink_muted),
                        );
                    }

                    let mut r = row![
                        text(format!("{}.", idx + 1)).size(11.0).color(p.ink_muted),
                        container(text(item.tag.clone()).size(10.5).color(tag_fg))
                            .padding([3, 7])
                            .style(move |_| container::Style {
                                background: Some(Background::Color(tag_bg)),
                                border: Border {
                                    radius: 5.0.into(),
                                    ..Default::default()
                                },
                                ..Default::default()
                            }),
                        text_col,
                    ]
                    .spacing(7)
                    .align_y(Alignment::Start);

                    if supports_jump && !item.jump_text.is_empty() {
                        r = r.push(jump_btn(
                            Some("ไปที่จุดนี้"),
                            Msg::JumpTo {
                                text: item.jump_text.clone(),
                                section: item.jump_section.clone(),
                                occurrence: item.jump_occurrence,
                                source_part: item.jump_source_part.clone(),
                                format: doc_format,
                            },
                            p,
                        ));
                    }

                    let row_card = container(r).padding([9, 10]).width(Length::Fill).style(
                        move |_| container::Style {
                            background: Some(Background::Color(p.card_bg)),
                            border: Border {
                                color: p.card_border,
                                width: 1.0,
                                radius: 10.0.into(),
                            },
                            ..Default::default()
                        },
                    );
                    list_col = list_col.push(row_card);
                }
            }

            let sub = format!(
                "{} · {} · {}",
                report.file_name,
                cur_mode.short_label(),
                summary.headline
            );
            (
                sub,
                checklist,
                summary.items.len(),
                summary.urgent_count,
                summary.spelling_unique_count,
                summary.warning_count + summary.info_count,
                scrollable(list_col)
                    .height(Length::Fill)
                    .width(Length::Fill)
                    .into(),
            )
        } else {
            (
                "ยังไม่ได้เลือกเอกสาร".to_string(),
                String::new(),
                0,
                0,
                0,
                0,
                view_empty_card(
                    "ยังไม่ได้เลือกเอกสาร",
                    "กรุณาเปิดไฟล์หรือตรวจเอกสารก่อน",
                    false,
                    &p,
                ),
            )
        };

        let filters = [
            (None, format!("ทั้งหมด ({total_cnt})")),
            (Some(FixPriority::Urgent), format!("ด่วน ({urgent_cnt})")),
            (Some(FixPriority::Spelling), format!("คำผิด ({spell_cnt})")),
            (Some(FixPriority::Warning), format!("ควรตรวจ ({warn_cnt})")),
        ];
        let mut flt_row = Row::new().spacing(3).padding(3);
        for (flt, lbl) in filters {
            let act = active_flt == flt;
            let btn = button(
                text(lbl)
                    .size(10.5)
                    .color(if act { p.ink_primary } else { p.ink_secondary })
                    .align_x(alignment::Horizontal::Center),
            )
            .width(Length::Fill)
            .padding([5, 4])
            .style(move |_, _| button::Style {
                background: Some(Background::Color(if act {
                    p.card_bg
                } else {
                    Color::TRANSPARENT
                })),
                text_color: if act { p.ink_primary } else { p.ink_secondary },
                border: Border {
                    color: if act { p.card_border } else { Color::TRANSPARENT },
                    width: if act { 1.0 } else { 0.0 },
                    radius: 6.5.into(),
                },
                ..Default::default()
            })
            .on_press(Msg::SetSummaryPopupFilter(flt));
            flt_row = flt_row.push(btn);
        }

        let flt_track = container(flt_row)
            .width(Length::Fill)
            .style(move |_| container::Style {
                background: Some(Background::Color(p.seg_track)),
                border: Border {
                    radius: 8.5.into(),
                    ..Default::default()
                },
                ..Default::default()
            });

        let top_bar = row![
            column![
                text("สรุปสิ่งที่ต้องแก้ไขทั้งหมด")
                    .size(14.5)
                    .color(p.ink_primary),
                text(subtitle).size(11.0).color(p.ink_secondary),
            ]
            .spacing(2)
            .width(Length::Fill),
            flat_btn(
                "×",
                14.0,
                p.seg_track,
                p.ink_secondary,
                None,
                Msg::CloseSummaryPopup,
            ),
        ]
        .spacing(8)
        .align_y(Alignment::Center);

        let bot_bar = row![
            flat_btn(
                "คัดลอกสรุปทั้งหมด",
                11.0,
                p.card_bg,
                p.ink_primary,
                Some(p.card_border),
                Msg::CopyText(checklist_txt),
            ),
            flat_btn(
                "บันทึก .md",
                11.0,
                p.card_bg,
                p.ink_secondary,
                Some(p.card_border),
                Msg::SaveReportMarkdown,
            ),
            horizontal_space(),
            flat_btn(
                "ปิด",
                11.5,
                p.primary_bg,
                p.primary_fg,
                None,
                Msg::CloseSummaryPopup,
            ),
        ]
        .spacing(6)
        .align_y(Alignment::Center);

        let modal_card = container(
            column![top_bar, flt_track, items_list, bot_bar]
                .spacing(10)
                .height(Length::Fill),
        )
        .padding(14)
        .width(Length::Fill)
        .height(Length::Fill)
        .style(move |_| container::Style {
            background: Some(Background::Color(p.window_bg)),
            border: Border {
                color: p.card_border,
                width: 1.2,
                radius: 14.0.into(),
            },
            shadow: Shadow {
                color: Color::from_rgba(0.0, 0.0, 0.0, 0.28),
                offset: Vector::new(0.0, 6.0),
                blur_radius: 18.0,
            },
            ..Default::default()
        });

        container(modal_card)
            .padding(12)
            .width(Length::Fill)
            .height(Length::Fill)
            .style(|_| container::Style {
                background: Some(Background::Color(Color::from_rgba(0.0, 0.0, 0.0, 0.48))),
                ..Default::default()
            })
            .into()
    }

    fn view_ai_bar(&self, p: &WinPalette) -> Element<'_, Msg> {
        let p = *p;
        let mode_hint = match self.profile.effective_audit_mode() {
            AuditMode::AgencyMaster => match self
                .profile
                .official_organization
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                Some(org) => {
                    let short: String = org.chars().take(24).collect();
                    if org.chars().count() > 24 {
                        format!("อิง Master: {short}…")
                    } else {
                        format!("อิง Master: {short}")
                    }
                }
                None => "อิง Master หน่วยงาน + 4 ชั้น".to_string(),
            },
            AuditMode::ExternalMajority => "เสียงข้างมาก (ไม่อิง Master เรา)".to_string(),
            AuditMode::General => "ตรวจทั่วไป + เสียงข้างมาก".to_string(),
        };

        if self.ai_config.is_ready() {
            let btn_lbl = if self.is_ai_running {
                "กำลังตรวจด้วย AI..."
            } else {
                "ตรวจลึกด้วย AI"
            };
            let ai_btn = button(
                row![
                    win_icon(WinIconKind::Sparkles, 12.5, Color::WHITE),
                    text(btn_lbl)
                        .size(11.5)
                        .color(Color::WHITE)
                        .wrapping(text::Wrapping::None),
                ]
                .spacing(5)
                .align_y(Alignment::Center),
            )
            .padding([6, 11])
            .style(move |_, status| {
                let bg = match status {
                    button::Status::Hovered => blend_color(p.ai_ink, Color::BLACK, 0.12),
                    _ => p.ai_ink,
                };
                button::Style {
                    background: Some(Background::Color(bg)),
                    text_color: Color::WHITE,
                    border: Border {
                        radius: 8.0.into(),
                        ..Default::default()
                    },
                    ..Default::default()
                }
            })
            .on_press(Msg::RunAiSingleDoc);

            let top = row![
                text(mode_hint).size(11.0).color(p.ai_ink),
                horizontal_space(),
                ai_btn
            ]
            .align_y(Alignment::Center);

            let mut c = column![top].spacing(6);
            if let Some(sum) = &self.ai_summary {
                c = c.push(text(win_safe(sum)).size(11.5).color(p.ink_primary));
            }
            container(c)
                .padding([8, 12])
                .width(Length::Fill)
                .style(move |_| container::Style {
                    background: Some(Background::Color(p.ai_soft)),
                    border: Border {
                        color: p.ai_border,
                        width: 1.0,
                        radius: 10.0.into(),
                    },
                    ..Default::default()
                })
                .into()
        } else {
            let bar = row![
                text(mode_hint).size(11.0).color(p.ink_secondary),
                horizontal_space(),
                flat_btn(
                    "เชื่อมต่อ AI API",
                    11.0,
                    p.ai_soft,
                    p.ai_ink,
                    Some(p.ai_border),
                    Msg::OpenSettings(3)
                )
            ]
            .align_y(Alignment::Center);

            container(bar)
                .padding([7, 12])
                .width(Length::Fill)
                .style(move |_| container::Style {
                    background: Some(Background::Color(p.card_bg)),
                    border: Border {
                        color: p.card_border,
                        width: 1.0,
                        radius: 10.0.into(),
                    },
                    ..Default::default()
                })
                .into()
        }
    }

    fn view_consistency_card<'a>(
        &self,
        issue: &'a ConsistencyIssue,
        doc_format: Option<DocumentFormat>,
        p: &WinPalette,
    ) -> Element<'a, Msg> {
        let p = *p;
        let is_ai = issue.category == IssueCategory::AiReview;
        let dot_col = if is_ai {
            p.ai_ink
        } else {
            match issue.severity {
                Severity::Error => p.danger,
                Severity::Warning => p.warning,
                Severity::Info => p.accent,
            }
        };

        let meta_lbl = if is_ai {
            format!("AI · {}", issue.badge_label)
        } else if issue.badge_label.starts_with('L') {
            issue.badge_label.clone()
        } else {
            format!("L{} · {}", issue.category.audit_layer(), issue.badge_label)
        };

        let mut card = Column::new().spacing(6);
        card = card.push(
            row![
                win_dot(7.0, dot_col),
                text(meta_lbl)
                    .size(11.5)
                    .color(if is_ai { p.ai_ink } else { p.ink_secondary }),
                horizontal_space(),
                text(
                    issue
                        .similarity_score
                        .map(|s| format!("คล้าย {}%", (s * 100.0).round() as u32))
                        .unwrap_or_default()
                )
                .size(10.5)
                .color(p.ink_muted)
            ]
            .spacing(6)
            .align_y(Alignment::Center),
        );

        card = card.push(text(win_safe(&issue.title)).size(13.5).color(p.ink_primary));
        card = card.push(text(win_safe(&issue.message)).size(12.0).color(p.ink_secondary));

        let can_live_replace = matches!(
            doc_format,
            None | Some(
                DocumentFormat::WordDocx
                    | DocumentFormat::WordLegacyDoc
                    | DocumentFormat::ExcelWorkbook
            )
        );
        let rep_label = if doc_format == Some(DocumentFormat::ExcelWorkbook) {
            "แก้ใน Excel"
        } else {
            "แก้ใน Word"
        };

        if let Some(expected) = &issue.expected {
            let mut fix_btns = Row::new().spacing(6).align_y(Alignment::Center);
            if can_live_replace {
                if let Some(target) = &issue.replace_target {
                    let first = issue.occurrences.first();
                    fix_btns = fix_btns.push(flat_btn(
                        rep_label,
                        11.5,
                        p.ok_ink,
                        Color::WHITE,
                        None,
                        Msg::ReplaceInApp {
                            find: target.clone(),
                            replace_with: expected.clone(),
                            section: first
                                .map(|o| section_key(o.section_type).to_string())
                                .unwrap_or_default(),
                            occurrence: first.map(|o| o.occurrence_index).unwrap_or(1),
                            source_part: first
                                .map(|o| o.source_part.clone())
                                .unwrap_or_default(),
                            format: doc_format,
                        },
                    ));
                }
            }
            fix_btns = fix_btns.push(flat_btn(
                "คัดลอก",
                11.5,
                p.card_bg,
                p.ok_ink,
                Some(p.ok_border),
                Msg::CopyText(expected.clone()),
            ));

            let fix_box = container(
                column![
                    text(format!("ควรเป็น: {expected}")).size(12.0).color(p.ok_ink),
                    fix_btns
                ]
                .spacing(6),
            )
            .padding([8, 10])
            .width(Length::Fill)
            .style(move |_| container::Style {
                background: Some(Background::Color(p.ok_soft)),
                border: Border {
                    color: p.ok_border,
                    width: 1.0,
                    radius: 8.0.into(),
                },
                ..Default::default()
            });
            card = card.push(fix_box);
        }

        let supports_jump = matches!(
            doc_format,
            None | Some(
                DocumentFormat::WordDocx
                    | DocumentFormat::WordLegacyDoc
                    | DocumentFormat::ExcelWorkbook
                    | DocumentFormat::PowerPointPptx
                    | DocumentFormat::PdfDocument
            )
        );
        let jump_lbl = match doc_format {
            Some(DocumentFormat::ExcelWorkbook) => "ไปที่เซลล์",
            Some(DocumentFormat::PowerPointPptx) => "ไปที่สไลด์",
            Some(DocumentFormat::PdfDocument) => "ไปที่หน้านี้",
            _ => "ไปที่จุดนี้",
        };

        for occ in issue.occurrences.iter().take(4) {
            let loc = human_location_label(occ.section_type, occ.block_index, &occ.source_part);
            let act_btn = if supports_jump && !occ.original_text.is_empty() {
                jump_btn(
                    Some(jump_lbl),
                    Msg::JumpTo {
                        text: occ.original_text.clone(),
                        section: section_key(occ.section_type).to_string(),
                        occurrence: occ.occurrence_index,
                        source_part: occ.source_part.clone(),
                        format: doc_format,
                    },
                    p,
                )
            } else {
                flat_btn(
                    "คัดลอก",
                    11.0,
                    p.seg_track,
                    p.ink_secondary,
                    None,
                    Msg::CopyText(occ.original_text.clone()),
                )
            };

            let occ_row = row![
                column![
                    text(format!("{loc} · {}", occ.matched_value))
                        .size(11.5)
                        .color(p.ink_primary),
                    text(win_safe(&occ.context_snippet)).size(11.0).color(p.ink_muted),
                ]
                .spacing(2)
                .width(Length::Fill),
                act_btn,
            ]
            .spacing(8)
            .align_y(Alignment::Center);

            card = card.push(
                container(occ_row)
                    .padding(Padding {
                        top: 6.0,
                        right: 0.0,
                        bottom: 0.0,
                        left: 0.0,
                    })
                    .width(Length::Fill),
            );
        }

        let is_dark = self.is_dark;
        container(card)
            .padding(13)
            .width(Length::Fill)
            .style(move |_| container::Style {
                background: Some(Background::Color(p.card_bg)),
                border: Border {
                    color: if is_ai { p.ai_border } else { p.card_border },
                    width: if is_ai { 1.4 } else { 1.0 },
                    radius: 12.0.into(),
                },
                shadow: card_shadow(is_dark),
                ..Default::default()
            })
            .into()
    }

    fn view_spelling_tab(&self, p: &WinPalette) -> Element<'_, Msg> {
        let p = *p;
        let mut col = Column::new().spacing(10).padding(pad4(4.0, 14.0, 14.0, 14.0));

        if let Some(report) = &self.analysis {
            let grouped = report.grouped_spelling_issues();
            if grouped.is_empty() {
                col = col.push(view_empty_card(
                    "ไม่พบคำผิดในเอกสาร (Layer 1)",
                    "ตรวจครบด้วยพจนานุกรมภาษาไทย 62,000+ คำ + พจนานุกรมหน่วยงานแล้ว",
                    true,
                    &p,
                ));
            } else {
                let total_g = grouped.len();
                for grp in grouped.into_iter().take(self.visible_card_limit) {
                    col = col.push(self.view_spelling_card(grp, report.format, &p));
                }
                if total_g > self.visible_card_limit {
                    let rem = total_g - self.visible_card_limit;
                    col = col.push(flat_btn(
                        &format!("แสดงเพิ่มเติม (+25 คำ · เหลืออีก {rem})"),
                        11.5,
                        p.card_bg,
                        p.accent,
                        Some(p.card_border),
                        Msg::LoadMoreCards,
                    ));
                }
            }
        } else {
            col = col.push(view_empty_card(
                "ยังไม่ได้เลือกเอกสาร",
                "กด 'ตรวจแอปที่เปิด' หรือลากไฟล์มาวางเพื่อตรวจคำผิดภาษาไทย",
                false,
                &p,
            ));
        }

        scrollable(responsive_center(col.into(), self.window_width, 860.0))
            .height(Length::Fill)
            .width(Length::Fill)
            .into()
    }

    fn view_spelling_card<'a>(
        &self,
        group: GroupedSpellingIssue<'a>,
        doc_format: Option<DocumentFormat>,
        p: &WinPalette,
    ) -> Element<'a, Msg> {
        let issue = group.primary;
        let p = *p;
        let dot_col = match issue.kind {
            SpellErrorKind::UnknownWord => p.warning,
            SpellErrorKind::AiSpelling => p.ai_ink,
            _ => p.danger,
        };
        let kind_lbl = match issue.kind {
            SpellErrorKind::UnicodeAnomaly => "L1 · สระ/วรรณยุกต์ผิดลำดับ",
            SpellErrorKind::CommonTypo => "L1 · คำที่มักเขียนผิด",
            SpellErrorKind::UnknownWord => "L1 · คำที่อาจพิมพ์ตก/เพี้ยน",
            SpellErrorKind::AiSpelling => "AI · คำสะกดผิด/ตกหล่น",
        };
        let base_loc = human_location_label(issue.section_type, issue.block_index, &issue.source_part);
        let loc = if group.all_occurrences.len() > 1 {
            format!("{base_loc} · พบ {} จุด", group.all_occurrences.len())
        } else {
            base_loc
        };

        let can_replace = matches!(
            doc_format,
            None | Some(
                DocumentFormat::WordDocx
                    | DocumentFormat::WordLegacyDoc
                    | DocumentFormat::ExcelWorkbook
            )
        );

        let mut sugg_row = Row::new().spacing(6);
        for sug in &issue.suggestions {
            let msg = if can_replace {
                Msg::ReplaceInApp {
                    find: issue.word.clone(),
                    replace_with: sug.clone(),
                    section: section_key(issue.section_type).to_string(),
                    occurrence: issue.occurrence_index,
                    source_part: issue.source_part.clone(),
                    format: doc_format,
                }
            } else {
                Msg::CopyText(sug.clone())
            };
            let lbl = if can_replace {
                format!("แก้เป็น \"{sug}\"")
            } else {
                format!("คัดลอก \"{sug}\"")
            };
            sugg_row = sugg_row.push(flat_btn(
                &lbl,
                11.5,
                p.ok_soft,
                p.ok_ink,
                Some(p.ok_border),
                msg,
            ));
        }

        let supports_jump = matches!(
            doc_format,
            None | Some(
                DocumentFormat::WordDocx
                    | DocumentFormat::WordLegacyDoc
                    | DocumentFormat::ExcelWorkbook
                    | DocumentFormat::PowerPointPptx
                    | DocumentFormat::PdfDocument
            )
        );
        let mut loc_chips = Row::new().spacing(5);
        if supports_jump && group.all_occurrences.len() > 1 {
            for occ in group.all_occurrences.iter().take(5) {
                let l = human_location_label(occ.section_type, occ.block_index, &occ.source_part);
                loc_chips = loc_chips.push(jump_btn(
                    Some(&l),
                    Msg::JumpTo {
                        text: occ.word.clone(),
                        section: section_key(occ.section_type).to_string(),
                        occurrence: occ.occurrence_index,
                        source_part: occ.source_part.clone(),
                        format: doc_format,
                    },
                    p,
                ));
            }
        }

        let mut footer_row = Row::new().spacing(6).align_y(Alignment::Center);
        if supports_jump {
            let jump_lbl = match doc_format {
                Some(DocumentFormat::ExcelWorkbook) => "ไปที่เซลล์",
                Some(DocumentFormat::PowerPointPptx) => "ไปที่สไลด์",
                Some(DocumentFormat::PdfDocument) => "ไปที่หน้านี้",
                _ => "ไปที่จุดนี้",
            };
            footer_row = footer_row.push(jump_btn(
                Some(jump_lbl),
                Msg::JumpTo {
                    text: issue.word.clone(),
                    section: section_key(issue.section_type).to_string(),
                    occurrence: issue.occurrence_index,
                    source_part: issue.source_part.clone(),
                    format: doc_format,
                },
                p,
            ));
        }
        footer_row = footer_row.push(horizontal_space());
        footer_row = footer_row.push(flat_btn(
            "+ พจนานุกรม",
            11.0,
            p.seg_track,
            p.ink_secondary,
            None,
            Msg::AddCustomWord(issue.word.clone()),
        ));

        let mut card = column![
            row![
                win_dot(7.0, dot_col),
                text(kind_lbl).size(11.0).color(p.ink_secondary),
                horizontal_space(),
                text(loc).size(10.5).color(p.ink_muted),
            ]
            .spacing(6)
            .align_y(Alignment::Center),
            text(&issue.word).size(15.0).color(p.danger),
            text(win_safe(&issue.context_snippet)).size(11.5).color(p.ink_secondary),
            sugg_row.wrap(),
        ]
        .spacing(7);
        if supports_jump && group.all_occurrences.len() > 1 {
            card = card.push(loc_chips.wrap());
        }
        card = card.push(footer_row);

        container(card)
            .padding(13)
            .width(Length::Fill)
            .style(move |_| container::Style {
                background: Some(Background::Color(p.card_bg)),
                border: Border {
                    color: p.card_border,
                    width: 1.0,
                    radius: 12.0.into(),
                },
                ..Default::default()
            })
            .into()
    }

    fn view_cross_doc_tab(&self, p: &WinPalette) -> Element<'_, Msg> {
        let p = *p;
        let mut col = Column::new().spacing(10).padding(pad4(4.0, 14.0, 14.0, 14.0));

        let live_row = row![
            button(
                text("ดึงทุกไฟล์ที่เปิดอยู่")
                    .size(11.5)
                    .color(p.primary_fg)
                    .align_x(alignment::Horizontal::Center)
            )
            .width(Length::Fill)
            .padding([8, 8])
            .style(move |_, _| button::Style {
                background: Some(Background::Color(p.primary_bg)),
                text_color: p.primary_fg,
                border: Border {
                    radius: 8.0.into(),
                    ..Default::default()
                },
                ..Default::default()
            })
            .on_press(Msg::L4PullAllOpen),
            button(
                text("+ เอกสารที่กำลังดู")
                    .size(11.5)
                    .color(p.accent)
                    .align_x(alignment::Horizontal::Center)
            )
            .width(Length::Fill)
            .padding([8, 8])
            .style(move |_, _| button::Style {
                background: Some(Background::Color(p.accent_soft)),
                text_color: p.accent,
                border: Border {
                    color: p.accent,
                    width: 1.0,
                    radius: 8.0.into(),
                },
                ..Default::default()
            })
            .on_press(Msg::L4AddActiveApp),
        ]
        .spacing(6);

        let mut file_row = row![
            flat_btn(
                "+ เลือกไฟล์",
                11.0,
                p.card_bg,
                p.ink_primary,
                Some(p.card_border),
                Msg::PickFiles(true)
            ),
            flat_btn(
                "+ เลือกโฟลเดอร์",
                11.0,
                p.card_bg,
                p.ink_primary,
                Some(p.card_border),
                Msg::PickFolderForL4
            ),
        ]
        .spacing(6)
        .align_y(Alignment::Center);

        if self.cross_entries.len() >= 2 && self.ai_config.is_ready() {
            file_row = file_row.push(flat_btn(
                if self.is_ai_running {
                    "กำลังตรวจ AI..."
                } else {
                    "AI ข้ามไฟล์"
                },
                11.0,
                p.ai_ink,
                Color::WHITE,
                None,
                Msg::RunAiCrossDoc,
            ));
        }
        if !self.cross_entries.is_empty() {
            file_row = file_row.push(horizontal_space());
            file_row = file_row.push(flat_btn(
                "ล้างชุด",
                11.0,
                p.danger_soft,
                p.danger,
                None,
                Msg::L4ClearAll,
            ));
        }

        let mut hdr = column![
            text("Layer 4: ตรวจข้ามเอกสารและลำดับเวลา (รองรับไฟล์ที่เปิดอยู่)")
                .size(13.0)
                .color(p.ink_primary),
            text("เทียบลำดับวันที่ (ขออนุมัติ ≤ PO ≤ ส่งของ ≤ ตรวจรับ ≤ เบิกจ่าย) วงเงิน รหัสงบ กลุ่มเป้าหมาย และชื่อโครงการข้ามหลายฉบับ")
                .size(11.0)
                .color(p.ink_secondary),
            live_row,
            file_row,
        ]
        .spacing(8);

        if self.cross_entries.is_empty() {
            hdr = hdr.push(
                text("ยังไม่มีไฟล์ในชุด — เปิดไฟล์ใน Word/Excel 2 ฉบับขึ้นไปแล้วกด 'ดึงทุกไฟล์ที่เปิดอยู่' หรือลากไฟล์/โฟลเดอร์มาวางได้เลย")
                    .size(11.0)
                    .color(p.ink_muted),
            );
        } else {
            for (idx, entry) in self.cross_entries.iter().enumerate() {
                let badge = if entry.is_live() {
                    format!("LIVE {}", entry.source_badge())
                } else {
                    entry.source_badge().to_string()
                };
                let meta = self
                    .cross_report
                    .as_ref()
                    .and_then(|r| r.profiles.get(idx))
                    .map(|prof| {
                        let st = prof.stage.map(|s| s.thai_label()).unwrap_or("เอกสารทั่วไป");
                        let dt = prof
                            .primary_date
                            .as_ref()
                            .map(|d| d.3.as_str())
                            .unwrap_or("ไม่ระบุวันที่");
                        format!("[{badge}] {st} · {dt}")
                    })
                    .unwrap_or_else(|| format!("[{badge}]"));

                hdr = hdr.push(
                    row![
                        column![
                            text(format!("{}. {}", idx + 1, entry.display_name()))
                                .size(12.0)
                                .color(p.ink_primary),
                            text(meta).size(10.5).color(p.ink_muted),
                        ]
                        .spacing(2)
                        .width(Length::Fill),
                        flat_btn(
                            "ลบ",
                            11.0,
                            p.danger_soft,
                            p.danger,
                            None,
                            Msg::L4RemoveEntry(idx)
                        )
                    ]
                    .align_y(Alignment::Center)
                    .spacing(6),
                );
            }
        }

        col = col.push(
            container(hdr)
                .padding(13)
                .width(Length::Fill)
                .style(move |_| container::Style {
                    background: Some(Background::Color(p.card_bg)),
                    border: Border {
                        color: p.card_border,
                        width: 1.0,
                        radius: 12.0.into(),
                    },
                    ..Default::default()
                }),
        );

        if let Some(report) = &self.cross_report {
            if report.document_count >= 2 && report.issues.is_empty() {
                col = col.push(view_empty_card(
                    "เอกสารทั้งชุดสอดคล้องกันสมบูรณ์ (Layer 4)",
                    &format!(
                        "เทียบข้าม {} ฉบับแล้ว: ลำดับเวลา วงเงิน รหัสงบ และชื่อโครงการตรงกันทุกฉบับ",
                        report.document_count
                    ),
                    true,
                    &p,
                ));
            } else {
                for iss in &report.issues {
                    col = col.push(self.view_consistency_card(
                        iss,
                        Some(DocumentFormat::FreeText),
                        &p,
                    ));
                }
            }
        }

        scrollable(responsive_center(col.into(), self.window_width, 860.0))
            .height(Length::Fill)
            .width(Length::Fill)
            .into()
    }

    fn view_freetext_tab(&self, p: &WinPalette) -> Element<'_, Msg> {
        let p = *p;
        let card = column![
            text("วางหรือพิมพ์ข้อความจากแอปใดก็ได้ (LINE, อีเมล, เว็บ, Google Docs) แล้วกดตรวจทันที")
                .size(11.5)
                .color(p.ink_secondary),
            text_editor(&self.free_text)
                .height(Length::Fill)
                .on_action(Msg::FreeTextAction),
            row![
                flat_btn(
                    "วางคลิปบอร์ด",
                    11.5,
                    p.card_bg,
                    p.ink_primary,
                    Some(p.card_border),
                    Msg::PasteIntoFreeText
                ),
                flat_btn(
                    "ล้าง",
                    11.5,
                    p.seg_track,
                    p.ink_secondary,
                    None,
                    Msg::ClearFreeText
                ),
                horizontal_space(),
                flat_btn(
                    "ตรวจข้อความนี้",
                    12.0,
                    p.primary_bg,
                    p.primary_fg,
                    None,
                    Msg::RunFreeTextCheck
                ),
            ]
            .spacing(6)
            .align_y(Alignment::Center),
        ]
        .spacing(10)
        .height(Length::Fill);

        let outer = container(card)
            .padding(13)
            .width(Length::Fill)
            .height(Length::Fill)
            .style(move |_| container::Style {
                background: Some(Background::Color(p.card_bg)),
                border: Border {
                    color: p.card_border,
                    width: 1.0,
                    radius: 12.0.into(),
                },
                shadow: card_shadow(self.is_dark),
                ..Default::default()
            });

        container(responsive_center(outer.into(), self.window_width, 860.0))
            .padding(pad4(4.0, 14.0, 14.0, 14.0))
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
    }

    fn view_settings(&self, p: &WinPalette) -> Element<'_, Msg> {
        let p = *p;
        let tabs = [
            (0usize, "หน่วยงาน"),
            (1usize, "บุคลากร"),
            (2usize, "พจนานุกรม"),
            (3usize, "AI API"),
            (4usize, "คีย์ลัด"),
        ];
        let mut tab_row = Row::new().spacing(3).padding(3);
        for (i, lbl) in tabs {
            let act = self.settings_tab == i;
            tab_row = tab_row.push(
                button(
                    text(lbl)
                        .size(if self.window_width < 400.0 { 10.5 } else { 11.2 })
                        .color(if act {
                            if i == 3 {
                                p.ai_ink
                            } else {
                                p.ink_primary
                            }
                        } else {
                            p.ink_secondary
                        })
                        .wrapping(text::Wrapping::None)
                        .align_x(alignment::Horizontal::Center),
                )
                .width(Length::Fill)
                .padding([6, 3])
                .style(move |_, status| button::Style {
                    background: if act {
                        Some(Background::Color(p.card_bg))
                    } else if matches!(status, button::Status::Hovered) {
                        Some(Background::Color(Color::from_rgba(0.5, 0.5, 0.5, 0.06)))
                    } else {
                        None
                    },
                    text_color: if act { p.ink_primary } else { p.ink_secondary },
                    border: Border {
                        color: if act { p.card_border } else { Color::TRANSPARENT },
                        width: if act { 1.0 } else { 0.0 },
                        radius: 7.5.into(),
                    },
                    shadow: if act {
                        Shadow {
                            color: Color::from_rgba(0.0, 0.0, 0.0, 0.07),
                            offset: Vector::new(0.0, 1.0),
                            blur_radius: 3.0,
                        }
                    } else {
                        Shadow::default()
                    },
                    ..Default::default()
                })
                .on_press(Msg::SelectSettingsTab(i)),
            );
        }

        let content: Element<'_, Msg> = match self.settings_tab {
            0 => self.view_settings_org(&p),
            1 => self.view_settings_staff(&p),
            2 => self.view_settings_dict(&p),
            3 => self.view_settings_ai(&p),
            _ => self.view_settings_shortcuts(&p),
        };

        let bottom = row![
            flat_btn(
                "คัดลอกรายงาน",
                11.0,
                p.card_bg,
                p.ink_secondary,
                Some(p.card_border),
                Msg::CopyReportMarkdown
            ),
            flat_btn(
                "ออกจากแอป",
                11.0,
                p.danger_soft,
                p.danger,
                None,
                Msg::QuitApp
            ),
            horizontal_space(),
            flat_btn(
                "ปิด",
                11.5,
                p.card_bg,
                p.ink_primary,
                Some(p.card_border),
                Msg::CloseSettings
            ),
            flat_btn(
                "บันทึกและตรวจใหม่",
                11.5,
                p.primary_bg,
                p.primary_fg,
                None,
                Msg::SaveAllSettings
            ),
        ]
        .spacing(6)
        .align_y(Alignment::Center);

        let tab_track = container(tab_row)
            .width(Length::Fill)
            .style(move |_| container::Style {
                background: Some(Background::Color(p.seg_track)),
                border: Border {
                    radius: 10.0.into(),
                    ..Default::default()
                },
                ..Default::default()
            });

        column![
            container(responsive_center(tab_track.into(), self.window_width, 860.0))
                .padding(pad4(10.0, 14.0, 6.0, 14.0)),
            scrollable(responsive_center(content, self.window_width, 860.0))
                .height(Length::Fill)
                .width(Length::Fill),
            container(responsive_center(bottom.into(), self.window_width, 860.0))
                .padding([10, 14])
                .width(Length::Fill)
                .style(move |_| container::Style {
                    background: Some(Background::Color(p.header_bg)),
                    border: Border {
                        color: p.hairline,
                        width: 1.0,
                        radius: 0.0.into(),
                    },
                    ..Default::default()
                }),
        ]
        .height(Length::Fill)
        .into()
    }

    fn view_settings_shortcuts(&self, p: &WinPalette) -> Element<'_, Msg> {
        let p = *p;
        let mut col = column![
            row![
                win_icon(WinIconKind::Keyboard, 16.0, p.accent),
                text("ตั้งค่าปุ่มลัดเรียกใช้งานจากทุกโปรแกรม (Global Hotkeys)")
                    .size(12.5)
                    .color(p.ink_primary),
            ]
            .spacing(7)
            .align_y(Alignment::Center),
            text("กดปุ่มลัดได้ทันทีขณะทำงานใน Word / Excel / PowerPoint / PDF แม้แอปจะซ่อนอยู่ใน System Tray · ใช้งานได้ทั้งคีย์บอร์ดภาษาไทยและอังกฤษ")
                .size(11.0)
                .color(p.ink_secondary),
        ]
        .spacing(8)
        .padding(pad4(6.0, 14.0, 14.0, 14.0));

        for action in ShortcutAction::all() {
            let spec = self.shortcuts.get(action);
            let is_rec = self.recording_shortcut == Some(action);
            let badge_lbl = if is_rec {
                "กดชุดปุ่มที่ต้องการ... (Esc ยกเลิก)".to_string()
            } else {
                spec.display_label_windows()
            };
            let (badge_bg, badge_fg, badge_bd) = if is_rec {
                (p.ai_soft, p.ai_ink, p.ai_ink)
            } else if spec.enabled {
                (p.accent_soft, p.accent, p.accent)
            } else {
                (p.seg_track, p.ink_muted, p.card_border)
            };

            let rec_btn = if is_rec {
                flat_btn(
                    "ยกเลิก",
                    11.0,
                    p.danger_soft,
                    p.danger,
                    None,
                    Msg::CancelRecordShortcut,
                )
            } else {
                flat_btn(
                    "ตั้งปุ่มใหม่",
                    11.0,
                    p.primary_bg,
                    p.primary_fg,
                    None,
                    Msg::StartRecordShortcut(action),
                )
            };

            let toggle_btn = flat_btn(
                if spec.enabled { "เปิดอยู่" } else { "ปิดอยู่" },
                10.5,
                if spec.enabled { p.ok_soft } else { p.card_bg },
                if spec.enabled { p.ok_ink } else { p.ink_muted },
                Some(if spec.enabled { p.ok_border } else { p.card_border }),
                Msg::ToggleShortcutEnabled(action),
            );

            let card = container(
                column![
                    row![
                        column![
                            text(action.title_th()).size(12.2).color(p.ink_primary),
                            text(action.subtitle_th()).size(10.5).color(p.ink_secondary),
                        ]
                        .spacing(2)
                        .width(Length::Fill),
                        toggle_btn,
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center),
                    row![
                        container(
                            text(badge_lbl)
                                .size(11.5)
                                .color(badge_fg)
                                .wrapping(text::Wrapping::None),
                        )
                        .padding([5, 10])
                        .style(move |_| container::Style {
                            background: Some(Background::Color(badge_bg)),
                            border: Border {
                                color: badge_bd,
                                width: 1.0,
                                radius: 7.0.into(),
                            },
                            ..Default::default()
                        }),
                        horizontal_space(),
                        rec_btn,
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center),
                ]
                .spacing(8),
            )
            .padding(12)
            .width(Length::Fill)
            .style(move |_| container::Style {
                background: Some(Background::Color(p.card_bg)),
                border: Border {
                    color: if is_rec { p.ai_ink } else { p.card_border },
                    width: if is_rec { 1.5 } else { 1.0 },
                    radius: 11.0.into(),
                },
                shadow: card_shadow(self.is_dark),
                ..Default::default()
            });
            col = col.push(card);
        }

        if !self.shortcut_warnings.is_empty() {
            let warn_txt = self.shortcut_warnings.join("\n");
            col = col.push(
                container(text(warn_txt).size(11.0).color(p.danger))
                    .padding([8, 10])
                    .width(Length::Fill)
                    .style(move |_| container::Style {
                        background: Some(Background::Color(p.danger_soft)),
                        border: Border {
                            color: p.danger,
                            width: 1.0,
                            radius: 8.0.into(),
                        },
                        ..Default::default()
                    }),
            );
        } else {
            col = col.push(
                text("สถานะ: ลงทะเบียนคีย์ลัดกับระบบ Windows สำเร็จ (กิน CPU 0.0% ตอนสแตนด์บาย)")
                    .size(11.0)
                    .color(p.ok_ink),
            );
        }

        let preset_ctrl_shift = ShortcutConfig {
            toggle_window: HotkeySpec::new(true, false, true, false, "D"),
            detect_active_doc: HotkeySpec::new(true, false, true, false, "R"),
            check_clipboard: HotkeySpec::new(true, false, true, false, "C"),
        };
        let preset_fkeys = ShortcutConfig {
            toggle_window: HotkeySpec::new(false, false, false, false, "F8"),
            detect_active_doc: HotkeySpec::new(false, false, false, false, "F9"),
            check_clipboard: HotkeySpec::new(false, false, false, false, "F10"),
        };

        col = col.push(text("ชุดคีย์ลัดด่วน (คลิกเลือกได้ทันที)").size(11.5).color(p.ink_secondary));
        col = col.push(
            row![
                flat_btn(
                    "Ctrl+Alt+D / R / C",
                    10.5,
                    p.card_bg,
                    p.ink_primary,
                    Some(p.card_border),
                    Msg::ResetShortcutsDefault
                ),
                flat_btn(
                    "Ctrl+Shift+D / R / C",
                    10.5,
                    p.card_bg,
                    p.ink_primary,
                    Some(p.card_border),
                    Msg::ApplyShortcutPreset(preset_ctrl_shift, "Ctrl+Shift+D / R / C")
                ),
                flat_btn(
                    "ปุ่มเดียว F8 / F9 / F10",
                    10.5,
                    p.card_bg,
                    p.ink_primary,
                    Some(p.card_border),
                    Msg::ApplyShortcutPreset(preset_fkeys, "F8 / F9 / F10")
                ),
            ]
            .spacing(6)
            .wrap(),
        );

        col.into()
    }

    fn view_settings_org(&self, p: &WinPalette) -> Element<'_, Msg> {
        let p = *p;
        let mut col = column![
            text("การทำงานเบื้องหลัง (Windows System Tray)").size(12.0).color(p.ink_primary),
            flat_btn(
                if self.startup_enabled {
                    "เปิดพร้อม Windows อัตโนมัติ : เปิด (ON) · ซ่อนลงถาดเมื่อกด X"
                } else {
                    "เปิดพร้อม Windows อัตโนมัติ : ปิด (คลิกเพื่อเปิด) · ซ่อนลงถาดเมื่อกด X"
                },
                11.0,
                if self.startup_enabled { p.ok_soft } else { p.card_bg },
                if self.startup_enabled { p.ok_ink } else { p.ink_secondary },
                Some(if self.startup_enabled { p.ok_border } else { p.card_border }),
                Msg::ToggleWindowsStartup
            ),
            text("โหมดการตรวจเอกสาร").size(12.5).color(p.ink_primary),
            row![
                flat_btn(
                    "หน่วยงานเรา (Master)",
                    11.0,
                    if self.s_audit_mode == AuditMode::AgencyMaster {
                        p.primary_bg
                    } else {
                        p.card_bg
                    },
                    if self.s_audit_mode == AuditMode::AgencyMaster {
                        p.primary_fg
                    } else {
                        p.ink_secondary
                    },
                    Some(p.card_border),
                    Msg::SetSettingsAuditMode(AuditMode::AgencyMaster)
                ),
                flat_btn(
                    "ที่อื่น (เสียงข้างมาก)",
                    11.0,
                    if self.s_audit_mode == AuditMode::ExternalMajority {
                        p.accent
                    } else {
                        p.card_bg
                    },
                    if self.s_audit_mode == AuditMode::ExternalMajority {
                        Color::WHITE
                    } else {
                        p.ink_secondary
                    },
                    Some(p.card_border),
                    Msg::SetSettingsAuditMode(AuditMode::ExternalMajority)
                ),
                flat_btn(
                    "ทั่วไป",
                    11.0,
                    if self.s_audit_mode == AuditMode::General {
                        p.primary_bg
                    } else {
                        p.card_bg
                    },
                    if self.s_audit_mode == AuditMode::General {
                        p.primary_fg
                    } else {
                        p.ink_secondary
                    },
                    Some(p.card_border),
                    Msg::SetSettingsAuditMode(AuditMode::General)
                ),
            ]
            .spacing(5),
            text("ชื่อหน่วยงานที่ถูกต้อง").size(11.5).color(p.ink_secondary),
            text_input("เช่น ศูนย์ส่งเสริมการเรียนรู้ระดับอำเภอเสนา", &self.s_org)
                .id(text_input::Id::new("s_org"))
                .on_input(Msg::SetOrgName)
                .on_paste(|v| Msg::NativeInputPasted("s_org", v))
                .size(12.5),
            text("รหัส ศธ ประจำหน่วยงาน").size(11.5).color(p.ink_secondary),
            text_input("เช่น ศธ 07063.15/", &self.s_agency_code)
                .id(text_input::Id::new("s_agency_code"))
                .on_input(Msg::SetAgencyCode)
                .on_paste(|v| Msg::NativeInputPasted("s_agency_code", v))
                .size(12.5),
            text("ชื่อหน่วยงานเดิมที่เลิกใช้แล้ว (คั่นด้วย ,)").size(11.5).color(p.ink_secondary),
            text_input("เช่น กศน.อำเภอเสนา", &self.s_deprecated)
                .id(text_input::Id::new("s_deprecated"))
                .on_input(Msg::SetDeprecatedOrgs)
                .on_paste(|v| Msg::NativeInputPasted("s_deprecated", v))
                .size(12.5),
            text("ที่อยู่ / ช่องทางติดต่อ").size(11.5).color(p.ink_secondary),
            text_input("ที่อยู่หน่วยงาน...", &self.s_address)
                .id(text_input::Id::new("s_address"))
                .on_input(Msg::SetAgencyAddress)
                .on_paste(|v| Msg::NativeInputPasted("s_address", v))
                .size(12.5),
            row![
                column![
                    text("ปีงบประมาณ").size(11.0).color(p.ink_secondary),
                    text_input("2569", &self.s_fiscal)
                        .id(text_input::Id::new("s_fiscal"))
                        .on_input(Msg::SetFiscalYear)
                        .on_paste(|v| Msg::NativeInputPasted("s_fiscal", v))
                        .size(12.0),
                ]
                .spacing(3)
                .width(Length::Fill),
                column![
                    text("ปีการศึกษา").size(11.0).color(p.ink_secondary),
                    text_input("2569", &self.s_academic)
                        .id(text_input::Id::new("s_academic"))
                        .on_input(Msg::SetAcademicYear)
                        .on_paste(|v| Msg::NativeInputPasted("s_academic", v))
                        .size(12.0),
                ]
                .spacing(3)
                .width(Length::Fill),
                column![
                    text("ภาคเรียน").size(11.0).color(p.ink_secondary),
                    text_input("1/2569", &self.s_semester)
                        .id(text_input::Id::new("s_semester"))
                        .on_input(Msg::SetSemester)
                        .on_paste(|v| Msg::NativeInputPasted("s_semester", v))
                        .size(12.0),
                ]
                .spacing(3)
                .width(Length::Fill),
            ]
            .spacing(6),
            text("หัวข้อ Master แบบอิสระ (เพิ่มเองได้ไม่จำกัด)").size(12.5).color(p.ink_primary),
            text_input("ชื่อหัวข้อ (เช่น รหัสงบประมาณ)", &self.s_rule_topic)
                .id(text_input::Id::new("s_rule_topic"))
                .on_input(Msg::SetRuleTopic)
                .on_paste(|v| Msg::NativeInputPasted("s_rule_topic", v))
                .size(12.0),
            text_input("ค่าที่ถูกต้อง", &self.s_rule_expected)
                .id(text_input::Id::new("s_rule_expected"))
                .on_input(Msg::SetRuleExpected)
                .on_paste(|v| Msg::NativeInputPasted("s_rule_expected", v))
                .size(12.0),
            row![
                text_input("คำเก่าที่มักผิด (คั่นด้วย ,)", &self.s_rule_forbidden)
                    .id(text_input::Id::new("s_rule_forbidden"))
                    .on_input(Msg::SetRuleForbidden)
                    .on_paste(|v| Msg::NativeInputPasted("s_rule_forbidden", v))
                    .size(12.0)
                    .width(Length::Fill),
                flat_btn("+ เพิ่มหัวข้อ", 11.5, p.primary_bg, p.primary_fg, None, Msg::AddCustomRule),
            ]
            .spacing(6)
            .align_y(Alignment::Center),
        ]
        .spacing(7)
        .padding(pad4(6.0, 14.0, 14.0, 14.0));

        for (idx, rule) in self.profile.custom_rules.iter().enumerate() {
            col = col.push(
                container(
                    row![
                        text(format!("{} -> {}", rule.topic, rule.expected_value))
                            .size(11.5)
                            .color(p.ink_primary)
                            .width(Length::Fill),
                        flat_btn("ลบ", 11.0, p.danger_soft, p.danger, None, Msg::RemoveCustomRule(idx)),
                    ]
                    .align_y(Alignment::Center),
                )
                .padding([7, 10])
                .style(move |_| container::Style {
                    background: Some(Background::Color(p.card_bg)),
                    border: Border {
                        color: p.card_border,
                        width: 1.0,
                        radius: 8.0.into(),
                    },
                    ..Default::default()
                }),
            );
        }
        col.into()
    }

    fn view_settings_staff(&self, p: &WinPalette) -> Element<'_, Msg> {
        let p = *p;
        let mut col = column![
            text("ผู้บริหาร / ผู้มีอำนาจลงนาม (ชื่อ | ตำแหน่ง คั่นด้วย ;)")
                .size(11.5)
                .color(p.ink_secondary),
            text_input("เช่น นางมุจรินทร์ ชมวิชา | ครู รักษาการในตำแหน่งผู้อำนวยการ...", &self.s_executives)
                .id(text_input::Id::new("s_executives"))
                .on_input(Msg::SetExecutives)
                .on_paste(|v| Msg::NativeInputPasted("s_executives", v))
                .size(12.0),
            text("เพิ่มหัวหน้างาน ครู และบุคลากร (เพิ่มได้ไม่จำกัด)")
                .size(12.5)
                .color(p.ink_primary),
            text_input("บทบาท เช่น หัวหน้างาน / การเงิน / พัสดุ", &self.s_staff_role)
                .id(text_input::Id::new("s_staff_role"))
                .on_input(Msg::SetStaffRole)
                .on_paste(|v| Msg::NativeInputPasted("s_staff_role", v))
                .size(12.0),
            text_input("ชื่อ-นามสกุลเต็ม เช่น นายวุฒิพล กำมา", &self.s_staff_name)
                .id(text_input::Id::new("s_staff_name"))
                .on_input(Msg::SetStaffName)
                .on_paste(|v| Msg::NativeInputPasted("s_staff_name", v))
                .size(12.0),
            row![
                text_input("ตำแหน่ง / กลุ่มงาน", &self.s_staff_pos)
                    .id(text_input::Id::new("s_staff_pos"))
                    .on_input(Msg::SetStaffPos)
                    .on_paste(|v| Msg::NativeInputPasted("s_staff_pos", v))
                    .size(12.0)
                    .width(Length::Fill),
                flat_btn("+ เพิ่มบุคลากร", 11.5, p.primary_bg, p.primary_fg, None, Msg::AddStaffMember),
            ]
            .spacing(6)
            .align_y(Alignment::Center),
        ]
        .spacing(7)
        .padding(pad4(6.0, 14.0, 14.0, 14.0));

        for (idx, m) in self.profile.staff_members.iter().enumerate() {
            col = col.push(
                container(
                    row![
                        column![
                            text(format!("[{}] {}", m.role_group, m.full_name))
                                .size(12.0)
                                .color(p.ink_primary),
                            text(&m.position).size(11.0).color(p.ink_secondary),
                        ]
                        .width(Length::Fill),
                        flat_btn("ลบ", 11.0, p.danger_soft, p.danger, None, Msg::RemoveStaffMember(idx)),
                    ]
                    .align_y(Alignment::Center),
                )
                .padding([7, 10])
                .style(move |_| container::Style {
                    background: Some(Background::Color(p.card_bg)),
                    border: Border {
                        color: p.card_border,
                        width: 1.0,
                        radius: 8.0.into(),
                    },
                    ..Default::default()
                }),
            );
        }
        col.into()
    }

    fn view_settings_dict(&self, p: &WinPalette) -> Element<'_, Msg> {
        let p = *p;
        let mut chips = Row::new().spacing(6);
        for w in &self.custom_words {
            chips = chips.push(flat_btn(
                &format!("{w} ×"),
                11.5,
                p.card_bg,
                p.ink_primary,
                Some(p.card_border),
                Msg::RemoveCustomWord(w.clone()),
            ));
        }

        column![
            text("ระบบตรวจ 4 ชั้น (Pure Rust ทำงานออฟไลน์อัตโนมัติ)")
                .size(12.5)
                .color(p.ink_primary),
            text("- L1 งานสารบรรณ + พ.ร.บ. สกร. 2566 (กศน. -> สกร., 17 ตำบล อ.เสนา)\n- L2 องค์ประกอบบังคับ: ใบสำคัญรับเงิน 2562, แบบ 8500, แบบ 8708, พัสดุ 500,000, กผ-04\n- L3 คณิตศาสตร์/อัตรา/วันไป-กลับ: คูณจำนวน×ราคา, ผลรวมตาราง, คำอ่านข้ามบรรทัด, รถยนต์ 4 บ./กม., บัตร ปชช. Mod 11\n- L4 ข้ามเอกสาร: ดึงไฟล์ที่เปิดอยู่ทั้งหมดหรือโฟลเดอร์ เทียบลำดับเวลา วงเงิน รหัสงบ และชื่อโครงการ")
                .size(11.0)
                .color(p.ink_secondary),
            text("พจนานุกรมคำศัพท์เฉพาะหน่วยงาน").size(12.5).color(p.ink_primary),
            row![
                text_input("พิมพ์คำศัพท์เฉพาะหน่วยงาน...", &self.s_new_word)
                    .id(text_input::Id::new("s_new_word"))
                    .on_input(Msg::SetNewWord)
                    .on_paste(|v| Msg::NativeInputPasted("s_new_word", v))
                    .size(12.0)
                    .width(Length::Fill),
                flat_btn("+ เพิ่มคำ", 11.5, p.primary_bg, p.primary_fg, None, Msg::AddNewWordFromSettings),
            ]
            .spacing(6),
            chips.wrap(),
        ]
        .spacing(8)
        .padding(pad4(6.0, 14.0, 14.0, 14.0))
        .into()
    }

    fn view_settings_ai(&self, p: &WinPalette) -> Element<'_, Msg> {
        let p = *p;
        let provs = [
            (AiProvider::Gemini, "Gemini"),
            (AiProvider::OpenAi, "OpenAI"),
            (AiProvider::Claude, "Claude"),
            (AiProvider::CustomOpenAiCompatible, "Custom/Ollama"),
        ];
        let mut prow = Row::new().spacing(5);
        for (prov, lbl) in provs {
            let act = self.s_ai_provider == prov;
            prow = prow.push(
                button(
                    text(lbl)
                        .size(11.0)
                        .color(if act { Color::WHITE } else { p.ink_secondary })
                        .align_x(alignment::Horizontal::Center),
                )
                .width(Length::Fill)
                .padding([6, 4])
                .style(move |_, _| button::Style {
                    background: Some(Background::Color(if act { p.ai_ink } else { p.card_bg })),
                    text_color: if act { Color::WHITE } else { p.ink_secondary },
                    border: Border {
                        color: if act { p.ai_ink } else { p.card_border },
                        width: 1.0,
                        radius: 7.0.into(),
                    },
                    ..Default::default()
                })
                .on_press(Msg::SelectAiProvider(prov)),
            );
        }

        column![
            text("AI API ช่วยตรวจเสริม (ถ้าไม่ใส่ Key จะใช้ระบบออฟไลน์ Pure Rust ปกติ)")
                .size(11.5)
                .color(p.ink_secondary),
            flat_btn(
                if self.s_ai_enabled {
                    "เปิดใช้งาน AI ช่วยตรวจเสริม : เปิด (ON)"
                } else {
                    "เปิดใช้งาน AI ช่วยตรวจเสริม : ปิด (ออฟไลน์ Pure Rust)"
                },
                12.0,
                if self.s_ai_enabled { p.ai_ink } else { p.card_bg },
                if self.s_ai_enabled { Color::WHITE } else { p.ink_primary },
                Some(p.card_border),
                Msg::ToggleAiEnabled
            ),
            prow,
            text("API Key (รองรับ Ctrl+V คีย์บอร์ดไทย-อังกฤษ หรือกดปุ่ม 'วาง Key' ด้านล่าง)")
                .size(11.0)
                .color(p.ink_secondary),
            text_input("วาง API Key เช่น AIza... หรือ sk-...", &self.s_ai_key)
                .id(text_input::Id::new("s_ai_key"))
                .secure(!self.s_ai_show_key)
                .on_input(Msg::SetAiKey)
                .on_paste(|v| Msg::NativeInputPasted("s_ai_key", v))
                .size(12.0),
            row![
                flat_btn(
                    "วาง Key",
                    11.0,
                    p.ai_soft,
                    p.ai_ink,
                    Some(p.ai_border),
                    Msg::PasteAiKey
                ),
                flat_btn(
                    "คัดลอก Key",
                    11.0,
                    p.card_bg,
                    p.ink_primary,
                    Some(p.card_border),
                    Msg::CopyAiKey
                ),
                flat_btn(
                    if self.s_ai_show_key {
                        "ซ่อน Key"
                    } else {
                        "แสดง Key"
                    },
                    11.0,
                    p.card_bg,
                    p.ink_secondary,
                    Some(p.card_border),
                    Msg::ToggleShowAiKey
                ),
            ]
            .spacing(6),
            text("ชื่อโมเดล (กดเลือกได้ทันที หรือพิมพ์เอง)").size(11.0).color(p.ink_secondary),
            text_input("gemini-3.5-flash-lite", &self.s_ai_model)
                .id(text_input::Id::new("s_ai_model"))
                .on_input(Msg::SetAiModel)
                .on_paste(|v| Msg::NativeInputPasted("s_ai_model", v))
                .size(12.0),
            row![
                flat_btn(
                    "gemini-3.5-flash-lite (ฟรี)",
                    10.5,
                    p.ai_soft,
                    p.ai_ink,
                    Some(p.ai_border),
                    Msg::SetAiModel("gemini-3.5-flash-lite".to_string())
                ),
                flat_btn(
                    "gemini-3.1-flash-lite (เร็ว)",
                    10.5,
                    p.card_bg,
                    p.ink_secondary,
                    Some(p.card_border),
                    Msg::SetAiModel("gemini-3.1-flash-lite".to_string())
                ),
                flat_btn(
                    "gemini-helium",
                    10.5,
                    p.card_bg,
                    p.ink_secondary,
                    Some(p.card_border),
                    Msg::SetAiModel("gemini-helium".to_string())
                ),
            ]
            .spacing(5)
            .wrap(),
            text("Endpoint URL (รองรับ Typhoon / Ollama / OpenRouter)")
                .size(11.0)
                .color(p.ink_secondary),
            row![
                text_input("https://generativelanguage.googleapis.com/v1/interactions", &self.s_ai_endpoint)
                    .id(text_input::Id::new("s_ai_endpoint"))
                    .on_input(Msg::SetAiEndpoint)
                    .on_paste(|v| Msg::NativeInputPasted("s_ai_endpoint", v))
                    .size(11.5)
                    .width(Length::Fill),
                flat_btn(
                    "วาง URL",
                    11.0,
                    p.card_bg,
                    p.ink_secondary,
                    Some(p.card_border),
                    Msg::PasteAiEndpoint
                ),
            ]
            .spacing(6)
            .align_y(Alignment::Center),
            text("คำสั่งเพิ่มเติมให้ AI (ไม่บังคับ)").size(11.0).color(p.ink_secondary),
            text_input("เช่น เน้นสำนวนหนังสือราชการและความชัดเจนของโครงการ", &self.s_ai_extra)
                .id(text_input::Id::new("s_ai_extra"))
                .on_input(Msg::SetAiExtra)
                .on_paste(|v| Msg::NativeInputPasted("s_ai_extra", v))
                .size(12.0),
            flat_btn(
                if self.s_ai_auto {
                    "ตรวจด้วย AI อัตโนมัติหลังตรวจปกติ : เปิด (ON)"
                } else {
                    "ตรวจด้วย AI เฉพาะเมื่อกดปุ่มเอง (แนะนำ ประหยัดโควตา)"
                },
                11.5,
                if self.s_ai_auto { p.ai_soft } else { p.card_bg },
                if self.s_ai_auto { p.ai_ink } else { p.ink_secondary },
                Some(p.card_border),
                Msg::ToggleAiAuto
            ),
            row![
                flat_btn(
                    "ทดสอบการเชื่อมต่อ API",
                    11.5,
                    p.accent_soft,
                    p.accent,
                    Some(p.accent),
                    Msg::TestAiConnection
                ),
                flat_btn(
                    "ล้าง Key (ใช้ออฟไลน์)",
                    11.5,
                    p.danger_soft,
                    p.danger,
                    None,
                    Msg::ClearAiKey
                ),
            ]
            .spacing(6),
            text(win_safe(&self.s_ai_test_status)).size(11.5).color(p.ink_primary),
            text("ความปลอดภัย: บันทึก Key เฉพาะใน %APPDATA%\\DocCheckerTH · Gemini ใช้ store: false ไม่เก็บเอกสาร · คณิตศาสตร์ Layer 3 คำนวณด้วย Pure Rust เสมอ")
                .size(10.5)
                .color(p.ink_muted),
        ]
        .spacing(7)
        .padding(pad4(6.0, 14.0, 14.0, 14.0))
        .into()
    }

    fn view_toast_banner<'a>(&self, msg: &'a str, tone: ToastTone, p: &WinPalette) -> Element<'a, Msg> {
        let (bg, border, ink, icon) = match (tone, self.is_dark) {
            (ToastTone::Warning, false) => (
                Color::from_rgb(1.0, 0.975, 0.88),
                Color::from_rgb(0.88, 0.54, 0.04),
                Color::from_rgb(0.36, 0.19, 0.01),
                "!",
            ),
            (ToastTone::Warning, true) => (
                Color::from_rgb(0.22, 0.16, 0.05),
                Color::from_rgb(0.95, 0.68, 0.15),
                Color::from_rgb(1.0, 0.95, 0.82),
                "!",
            ),
            (ToastTone::Error, false) => (
                Color::from_rgb(1.0, 0.935, 0.94),
                Color::from_rgb(0.85, 0.20, 0.24),
                Color::from_rgb(0.45, 0.06, 0.09),
                "×",
            ),
            (ToastTone::Error, true) => (
                Color::from_rgb(0.24, 0.08, 0.10),
                Color::from_rgb(0.96, 0.36, 0.38),
                Color::from_rgb(1.0, 0.90, 0.91),
                "×",
            ),
            (ToastTone::Success, false) => (
                Color::from_rgb(0.91, 0.99, 0.95),
                Color::from_rgb(0.08, 0.64, 0.44),
                Color::from_rgb(0.02, 0.28, 0.19),
                "OK",
            ),
            (ToastTone::Success, true) => (
                Color::from_rgb(0.06, 0.20, 0.15),
                Color::from_rgb(0.22, 0.82, 0.60),
                Color::from_rgb(0.88, 1.0, 0.95),
                "OK",
            ),
            (ToastTone::Ai, false) => (p.ai_soft, p.ai_ink, p.ai_ink, "AI"),
            (ToastTone::Ai, true) => (
                Color::from_rgb(0.14, 0.12, 0.28),
                Color::from_rgb(0.60, 0.55, 1.0),
                Color::from_rgb(0.94, 0.93, 1.0),
                "AI",
            ),
            (ToastTone::Info, false) => (
                Color::from_rgb(0.93, 0.965, 1.0),
                Color::from_rgb(0.18, 0.45, 0.92),
                Color::from_rgb(0.08, 0.20, 0.44),
                "i",
            ),
            (ToastTone::Info, true) => (
                Color::from_rgb(0.08, 0.15, 0.26),
                Color::from_rgb(0.38, 0.66, 1.0),
                Color::from_rgb(0.90, 0.95, 1.0),
                "i",
            ),
        };

        let icon_badge = container(
            text(icon)
                .size(10.5)
                .color(Color::WHITE)
                .align_x(alignment::Horizontal::Center),
        )
        .width(Length::Fixed(22.0))
        .height(Length::Fixed(22.0))
        .align_x(alignment::Horizontal::Center)
        .align_y(alignment::Vertical::Center)
        .style(move |_| container::Style {
            background: Some(Background::Color(border)),
            border: Border {
                radius: 11.0.into(),
                ..Default::default()
            },
            ..Default::default()
        });

        let bar = row![
            icon_badge,
            text(win_safe(msg)).size(12.0).color(ink).width(Length::Fill),
            button(text("×").size(14).color(ink))
                .padding([2, 6])
                .style(|_, _| button::Style {
                    background: None,
                    ..Default::default()
                })
                .on_press(Msg::DismissToast),
        ]
        .spacing(8)
        .align_y(Alignment::Center);

        container(
            container(bar)
                .padding([10, 12])
                .width(Length::Fill)
                .style(move |_| container::Style {
                    background: Some(Background::Color(bg)),
                    border: Border {
                        color: border,
                        width: 1.6,
                        radius: 10.0.into(),
                    },
                    shadow: Shadow {
                        color: Color::from_rgba(0.0, 0.0, 0.0, 0.16),
                        offset: Vector::new(0.0, 2.0),
                        blur_radius: 8.0,
                    },
                    ..Default::default()
                }),
        )
        .padding(pad4(4.0, 12.0, 6.0, 12.0))
        .width(Length::Fill)
        .into()
    }

    fn view_footer(&self, p: &WinPalette) -> Element<'_, Msg> {
        let p = *p;
        let hk_hint = if self.shortcuts.toggle_window.enabled {
            self.shortcuts.toggle_window.display_label_windows()
        } else {
            "System Tray".to_string()
        };
        let (fname, meta, dot_col) = if let Some(a) = &self.analysis {
            (
                a.file_name.clone(),
                format!("{} · {} ms", self.sync_mode_label, a.elapsed_ms),
                Color::from_rgb(0.06, 0.72, 0.50),
            )
        } else {
            (
                "ลากไฟล์หรือโฟลเดอร์มาวางที่นี่".to_string(),
                format!("v5.8 · เรียกแอป: {hk_hint}"),
                p.ink_muted,
            )
        };

        let bar = row![
            win_dot(7.0, dot_col),
            text(fname)
                .size(11.0)
                .color(p.ink_primary)
                .wrapping(text::Wrapping::None),
            horizontal_space(),
            text(meta)
                .size(10.5)
                .color(p.ink_muted)
                .wrapping(text::Wrapping::None),
        ]
        .spacing(6)
        .align_y(Alignment::Center);

        container(responsive_center(bar.into(), self.window_width, 980.0))
            .padding([8, 14])
            .width(Length::Fill)
            .style(move |_| container::Style {
                background: Some(Background::Color(p.header_bg)),
                border: Border {
                    color: p.hairline,
                    width: 1.0,
                    radius: 0.0.into(),
                },
                ..Default::default()
            })
            .into()
    }
}

fn sync_active_office_bg(
    engine: Arc<DocCheckerEngine>,
    tx: Sender<BgEvent>,
    user_initiated: bool,
) {
    match get_active_office_document(None) {
        Ok(Some(ActiveOfficeDocument::LocalFile {
            app,
            path,
            display_name,
            via_onedrive,
            has_unsaved_edits,
            ..
        })) => {
            if has_unsaved_edits {
                if let Ok(blocks) = extract_live_blocks_from_app(app) {
                    if !blocks.is_empty() {
                        let eng_w = Arc::clone(&engine);
                        let tx_w = tx.clone();
                        if let Ok(handle) = DocxWatcherHandle::start(path.clone(), move |changed| {
                            if let Ok(updated) = eng_w.analyze_path(&changed) {
                                let ms = updated.elapsed_ms;
                                let _ = tx_w.send(BgEvent::AnalysisReady {
                                    result: updated,
                                    mode_override: Some("OOXML Sync (Ctrl+S)".to_string()),
                                    toast: Some((
                                        format!("ซิงก์เอกสารอัตโนมัติ ({ms} ms)"),
                                        ToastTone::Success,
                                    )),
                                    trigger_auto_ai: false,
                                });
                            }
                        }) {
                            engine.set_watcher(Some(handle));
                        }
                        if let Ok(res) = engine.analyze_live_blocks(
                            &blocks,
                            path.display().to_string(),
                            display_name.clone(),
                            app.default_format(),
                        ) {
                            let ms = res.elapsed_ms;
                            let _ = tx.send(BgEvent::AnalysisReady {
                                result: res,
                                mode_override: Some("Live Office (ยังไม่บันทึก)".to_string()),
                                toast: Some((
                                    format!("ตรวจสดจากฉบับที่กำลังแก้ไข: {display_name} ({ms} ms)"),
                                    ToastTone::Success,
                                )),
                                trigger_auto_ai: true,
                            });
                            return;
                        }
                    }
                }
            }

            let mode = match (app, via_onedrive) {
                (ActiveAppKind::MicrosoftExcel, true) => "OneDrive Excel Sync",
                (ActiveAppKind::MicrosoftExcel, false) => "Excel Sync (Ctrl+S)",
                (ActiveAppKind::MicrosoftPowerPoint, true) => "OneDrive PPT Sync",
                (ActiveAppKind::MicrosoftPowerPoint, false) => "PowerPoint Sync",
                (ActiveAppKind::MicrosoftWord, true) => "OneDrive OOXML Sync",
                _ => "OOXML Sync (Ctrl+S)",
            }
            .to_string();

            match engine.analyze_path(&path) {
                Ok(mut res) => {
                    res.file_name = display_name.clone();
                    let eng_w = Arc::clone(&engine);
                    let tx_w = tx.clone();
                    let mode_w = mode.clone();
                    if let Ok(handle) = DocxWatcherHandle::start(path, move |changed| {
                        if let Ok(updated) = eng_w.analyze_path(&changed) {
                            let ms = updated.elapsed_ms;
                            let _ = tx_w.send(BgEvent::AnalysisReady {
                                result: updated,
                                mode_override: Some(mode_w.clone()),
                                toast: Some((
                                    format!("ซิงก์เอกสารอัตโนมัติ ({ms} ms)"),
                                    ToastTone::Success,
                                )),
                                trigger_auto_ai: false,
                            });
                        }
                    }) {
                        engine.set_watcher(Some(handle));
                    }
                    let ms = res.elapsed_ms;
                    let sum = res.summary_label.clone();
                    let _ = tx.send(BgEvent::AnalysisReady {
                        result: res,
                        mode_override: Some(mode),
                        toast: Some((
                            format!("ตรวจ {display_name} ({sum}) เสร็จใน {ms} ms"),
                            ToastTone::Success,
                        )),
                        trigger_auto_ai: true,
                    });
                }
                Err(e) => {
                    if user_initiated {
                        let _ = tx.send(BgEvent::Toast(e, ToastTone::Error));
                    }
                }
            }
        }
        Ok(Some(ActiveOfficeDocument::LiveUnsavedOrCloud {
            app,
            display_name,
            source_key,
        })) => {
            if let Ok(blocks) = extract_live_blocks_from_app(app) {
                if let Ok(res) =
                    engine.analyze_live_blocks(&blocks, source_key, display_name.clone(), app.default_format())
                {
                    let ms = res.elapsed_ms;
                    let _ = tx.send(BgEvent::AnalysisReady {
                        result: res,
                        mode_override: Some(format!("Live {}", app.default_format().short_badge())),
                        toast: Some((
                            format!("ตรวจสดจาก {}: {display_name} ({ms} ms)", app.display_name()),
                            ToastTone::Success,
                        )),
                        trigger_auto_ai: true,
                    });
                }
            }
        }
        Ok(None) => {
            if user_initiated {
                let _ = tx.send(BgEvent::Toast(
                    "ไม่พบเอกสารที่เปิดใน Word / Excel / PowerPoint (ลากไฟล์มาวางหรือกด 'เปิดไฟล์' ได้)"
                        .to_string(),
                    ToastTone::Warning,
                ));
            }
        }
        Err(e) => {
            if user_initiated {
                let _ = tx.send(BgEvent::Toast(e.to_string(), ToastTone::Error));
            }
        }
    }
}

/// สร้างจุดสีวงกลมแบบเวกเตอร์ (ไม่พึ่งฟอนต์ `●` ที่ขาดใน Leelawadee UI บน Windows)
fn win_dot<'a>(size: f32, color: Color) -> Element<'a, Msg> {
    container(text(""))
        .width(Length::Fixed(size))
        .height(Length::Fixed(size))
        .style(move |_| container::Style {
            background: Some(Background::Color(color)),
            border: Border {
                radius: (size / 2.0).into(),
                ..Default::default()
            },
            ..Default::default()
        })
        .into()
}

/// แปลงสัญลักษณ์ Unicode ที่ไม่มีในฟอนต์ Leelawadee UI ของ Windows เพื่อไม่ให้ขึ้นกล่องสี่เหลี่ยม (□)
fn win_safe(s: &str) -> String {
    s.replace('→', "->")
        .replace('↗', ">")
        .replace("✨ ", "AI ")
        .replace('✨', "AI")
        .replace('•', "-")
        .replace('●', "-")
        .replace('✓', "OK")
        .replace('⚠', "!")
        .replace('✕', "×")
        .replace('ℹ', "i")
        .replace('✦', "*")
}

fn view_empty_card<'a>(
    title: &'a str,
    subtitle: &str,
    is_clean: bool,
    p: &WinPalette,
) -> Element<'a, Msg> {
    let p = *p;
    let badge_bg = if is_clean { p.ok_ink } else { p.accent_soft };
    let badge_inner: Element<'a, Msg> = if is_clean {
        win_icon(WinIconKind::Check, 18.0, Color::WHITE)
    } else {
        win_icon(WinIconKind::Sparkles, 18.0, p.accent)
    };
    let badge = container(badge_inner)
        .width(Length::Fixed(38.0))
        .height(Length::Fixed(38.0))
        .align_x(alignment::Horizontal::Center)
        .align_y(alignment::Vertical::Center)
        .style(move |_| container::Style {
            background: Some(Background::Color(badge_bg)),
            border: Border {
                radius: 19.0.into(),
                ..Default::default()
            },
            ..Default::default()
        });
    container(
        column![
            badge,
            text(win_safe(title))
                .size(13.5)
                .color(p.ink_primary)
                .align_x(alignment::Horizontal::Center),
            text(win_safe(subtitle))
                .size(11.5)
                .color(p.ink_secondary)
                .align_x(alignment::Horizontal::Center),
        ]
        .spacing(8)
        .align_x(Alignment::Center)
        .width(Length::Fill),
    )
    .padding([24, 18])
    .width(Length::Fill)
    .style(move |_| container::Style {
        background: Some(Background::Color(p.card_bg)),
        border: Border {
            color: p.card_border,
            width: 1.0,
            radius: 12.0.into(),
        },
        shadow: Shadow {
            color: Color::from_rgba(0.0, 0.0, 0.0, 0.04),
            offset: Vector::new(0.0, 1.0),
            blur_radius: 4.0,
        },
        ..Default::default()
    })
    .into()
}

fn flat_btn<'a>(
    label: &str,
    size: f32,
    bg: Color,
    fg: Color,
    border: Option<Color>,
    msg: Msg,
) -> Element<'a, Msg> {
    button(
        text(label.to_string())
            .size(size)
            .color(fg)
            .wrapping(text::Wrapping::None),
    )
    .padding([6, 10])
    .style(move |_, status| {
        let cur_bg = match status {
            button::Status::Hovered => blend_color(bg, fg, 0.07),
            button::Status::Pressed => blend_color(bg, fg, 0.14),
            _ => bg,
        };
        button::Style {
            background: Some(Background::Color(cur_bg)),
            text_color: fg,
            border: Border {
                color: border.unwrap_or(Color::TRANSPARENT),
                width: if border.is_some() { 1.0 } else { 0.0 },
                radius: 8.0.into(),
            },
            ..Default::default()
        }
    })
    .on_press(msg)
    .into()
}

fn icon_btn<'a>(
    icon: WinIconKind,
    icon_size: f32,
    tip: &'a str,
    bg: Color,
    fg: Color,
    hover_bg: Color,
    msg: Msg,
    p: WinPalette,
) -> Element<'a, Msg> {
    let b = button(
        container(win_icon(icon, icon_size, fg))
            .width(Length::Fixed(28.0))
            .height(Length::Fixed(28.0))
            .align_x(alignment::Horizontal::Center)
            .align_y(alignment::Vertical::Center),
    )
    .padding(0)
    .style(move |_, status| {
        let cur_bg = match status {
            button::Status::Hovered => hover_bg,
            button::Status::Pressed => blend_color(hover_bg, fg, 0.10),
            _ => bg,
        };
        button::Style {
            background: Some(Background::Color(cur_bg)),
            text_color: fg,
            border: Border {
                radius: 7.5.into(),
                ..Default::default()
            },
            ..Default::default()
        }
    })
    .on_press(msg);

    tooltip(
        b,
        container(text(tip).size(10.5).color(p.ink_primary))
            .padding([4, 8])
            .style(move |_| container::Style {
                background: Some(Background::Color(p.card_bg)),
                border: Border {
                    color: p.card_border,
                    width: 1.0,
                    radius: 6.0.into(),
                },
                shadow: Shadow {
                    color: Color::from_rgba(0.0, 0.0, 0.0, 0.14),
                    offset: Vector::new(0.0, 2.0),
                    blur_radius: 6.0,
                },
                ..Default::default()
            }),
        tooltip::Position::Bottom,
    )
    .into()
}

fn jump_btn<'a>(label: Option<&str>, msg: Msg, p: WinPalette) -> Element<'a, Msg> {
    let content: Element<'a, Msg> = if let Some(lbl) = label {
        row![
            text(lbl.to_string())
                .size(11.0)
                .color(p.accent)
                .wrapping(text::Wrapping::None),
            win_icon(WinIconKind::ArrowUpRight, 11.5, p.accent),
        ]
        .spacing(4)
        .align_y(Alignment::Center)
        .into()
    } else {
        container(win_icon(WinIconKind::ArrowUpRight, 13.0, p.accent))
            .width(Length::Fixed(18.0))
            .height(Length::Fixed(18.0))
            .align_x(alignment::Horizontal::Center)
            .align_y(alignment::Vertical::Center)
            .into()
    };

    button(content)
        .padding(if label.is_some() { [5, 9] } else { [4, 5] })
        .style(move |_, status| {
            let bg = match status {
                button::Status::Hovered => blend_color(p.accent_soft, p.accent, 0.14),
                button::Status::Pressed => blend_color(p.accent_soft, p.accent, 0.24),
                _ => p.accent_soft,
            };
            button::Style {
                background: Some(Background::Color(bg)),
                text_color: p.accent,
                border: Border {
                    radius: 7.0.into(),
                    ..Default::default()
                },
                ..Default::default()
            }
        })
        .on_press(msg)
        .into()
}

fn responsive_center<'a>(
    content: Element<'a, Msg>,
    window_width: f32,
    max_w: f32,
) -> Element<'a, Msg> {
    if window_width > max_w + 28.0 {
        container(container(content).max_width(max_w).width(Length::Fill))
            .width(Length::Fill)
            .align_x(alignment::Horizontal::Center)
            .into()
    } else {
        content
    }
}

fn card_shadow(is_dark: bool) -> Shadow {
    Shadow {
        color: if is_dark {
            Color::from_rgba(0.0, 0.0, 0.0, 0.22)
        } else {
            Color::from_rgba(0.0, 0.0, 0.0, 0.045)
        },
        offset: Vector::new(0.0, 1.0),
        blur_radius: 4.0,
    }
}

fn blend_color(a: Color, b: Color, t: f32) -> Color {
    let t = t.clamp(0.0, 1.0);
    Color::from_rgba(
        a.r + (b.r - a.r) * t,
        a.g + (b.g - a.g) * t,
        a.b + (b.b - a.b) * t,
        a.a + (b.a - a.a) * t,
    )
}

fn is_modifier_key_code(code: keyboard::key::Code) -> bool {
    matches!(
        code,
        keyboard::key::Code::ControlLeft
            | keyboard::key::Code::ControlRight
            | keyboard::key::Code::AltLeft
            | keyboard::key::Code::AltRight
            | keyboard::key::Code::ShiftLeft
            | keyboard::key::Code::ShiftRight
            | keyboard::key::Code::SuperLeft
            | keyboard::key::Code::SuperRight
    )
}

fn code_to_canonical_key(code: keyboard::key::Code) -> Option<&'static str> {
    use keyboard::key::Code;
    Some(match code {
        Code::KeyA => "A",
        Code::KeyB => "B",
        Code::KeyC => "C",
        Code::KeyD => "D",
        Code::KeyE => "E",
        Code::KeyF => "F",
        Code::KeyG => "G",
        Code::KeyH => "H",
        Code::KeyI => "I",
        Code::KeyJ => "J",
        Code::KeyK => "K",
        Code::KeyL => "L",
        Code::KeyM => "M",
        Code::KeyN => "N",
        Code::KeyO => "O",
        Code::KeyP => "P",
        Code::KeyQ => "Q",
        Code::KeyR => "R",
        Code::KeyS => "S",
        Code::KeyT => "T",
        Code::KeyU => "U",
        Code::KeyV => "V",
        Code::KeyW => "W",
        Code::KeyX => "X",
        Code::KeyY => "Y",
        Code::KeyZ => "Z",
        Code::Digit0 => "0",
        Code::Digit1 => "1",
        Code::Digit2 => "2",
        Code::Digit3 => "3",
        Code::Digit4 => "4",
        Code::Digit5 => "5",
        Code::Digit6 => "6",
        Code::Digit7 => "7",
        Code::Digit8 => "8",
        Code::Digit9 => "9",
        Code::Space => "Space",
        Code::F1 => "F1",
        Code::F2 => "F2",
        Code::F3 => "F3",
        Code::F4 => "F4",
        Code::F5 => "F5",
        Code::F6 => "F6",
        Code::F7 => "F7",
        Code::F8 => "F8",
        Code::F9 => "F9",
        Code::F10 => "F10",
        Code::F11 => "F11",
        Code::F12 => "F12",
        _ => return None,
    })
}

fn pad4(top: f32, right: f32, bottom: f32, left: f32) -> Padding {
    Padding {
        top,
        right,
        bottom,
        left,
    }
}

fn non_empty_opt(s: &str) -> Option<String> {
    let t = s.trim();
    if t.is_empty() {
        None
    } else {
        Some(t.to_string())
    }
}

fn section_key(sec: SectionType) -> &'static str {
    match sec {
        SectionType::Header => "header",
        SectionType::Body => "body",
        SectionType::Table => "table",
        SectionType::Footer => "footer",
    }
}

#[derive(Clone, Copy)]
struct WinPalette {
    window_bg: Color,
    header_bg: Color,
    seg_track: Color,
    card_bg: Color,
    card_border: Color,
    hairline: Color,
    primary_bg: Color,
    primary_fg: Color,
    ink_primary: Color,
    ink_secondary: Color,
    ink_muted: Color,
    accent: Color,
    accent_soft: Color,
    danger: Color,
    danger_soft: Color,
    warning: Color,
    ok_soft: Color,
    ok_border: Color,
    ok_ink: Color,
    ai_ink: Color,
    ai_soft: Color,
    ai_border: Color,
}

impl WinPalette {
    fn for_mode(is_dark: bool) -> Self {
        if is_dark {
            Self {
                window_bg: Color::from_rgb(0.095, 0.10, 0.115),
                header_bg: Color::from_rgb(0.118, 0.123, 0.14),
                seg_track: Color::from_rgb(0.15, 0.155, 0.175),
                card_bg: Color::from_rgb(0.14, 0.146, 0.165),
                card_border: Color::from_rgba(1.0, 1.0, 1.0, 0.10),
                hairline: Color::from_rgba(1.0, 1.0, 1.0, 0.08),
                primary_bg: Color::from_rgb(0.95, 0.96, 0.98),
                primary_fg: Color::from_rgb(0.08, 0.09, 0.12),
                ink_primary: Color::from_rgb(0.95, 0.96, 0.98),
                ink_secondary: Color::from_rgb(0.68, 0.71, 0.76),
                ink_muted: Color::from_rgb(0.52, 0.56, 0.62),
                accent: Color::from_rgb(0.38, 0.65, 1.0),
                accent_soft: Color::from_rgba(0.23, 0.51, 0.96, 0.18),
                danger: Color::from_rgb(0.97, 0.44, 0.44),
                danger_soft: Color::from_rgba(0.94, 0.27, 0.27, 0.16),
                warning: Color::from_rgb(0.98, 0.75, 0.15),
                ok_soft: Color::from_rgba(0.06, 0.72, 0.50, 0.16),
                ok_border: Color::from_rgba(0.06, 0.72, 0.50, 0.34),
                ok_ink: Color::from_rgb(0.43, 0.90, 0.72),
                ai_ink: Color::from_rgb(0.62, 0.58, 1.0),
                ai_soft: Color::from_rgba(0.45, 0.38, 0.96, 0.18),
                ai_border: Color::from_rgba(0.56, 0.50, 0.98, 0.40),
            }
        } else {
            Self {
                window_bg: Color::from_rgb(0.98, 0.98, 0.985),
                header_bg: Color::WHITE,
                seg_track: Color::from_rgb(0.93, 0.935, 0.945),
                card_bg: Color::WHITE,
                card_border: Color::from_rgb(0.90, 0.91, 0.928),
                hairline: Color::from_rgb(0.93, 0.938, 0.952),
                primary_bg: Color::from_rgb(0.08, 0.10, 0.15),
                primary_fg: Color::WHITE,
                ink_primary: Color::from_rgb(0.07, 0.09, 0.14),
                ink_secondary: Color::from_rgb(0.32, 0.36, 0.42),
                ink_muted: Color::from_rgb(0.54, 0.58, 0.64),
                accent: Color::from_rgb(0.145, 0.388, 0.922),
                accent_soft: Color::from_rgba(0.145, 0.388, 0.922, 0.11),
                danger: Color::from_rgb(0.75, 0.13, 0.16),
                danger_soft: Color::from_rgba(0.95, 0.18, 0.22, 0.11),
                warning: Color::from_rgb(0.78, 0.44, 0.02),
                ok_soft: Color::from_rgb(0.925, 0.988, 0.957),
                ok_border: Color::from_rgb(0.68, 0.92, 0.81),
                ok_ink: Color::from_rgb(0.02, 0.47, 0.34),
                ai_ink: Color::from_rgb(0.34, 0.27, 0.88),
                ai_soft: Color::from_rgb(0.945, 0.938, 1.0),
                ai_border: Color::from_rgb(0.75, 0.72, 0.97),
            }
        }
    }
}
