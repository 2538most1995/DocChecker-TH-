//! 100% Pure Rust Native macOS UI (AppKit + CoreText + CoreAnimation)
//!
//! ยกระดับสู่ **Universal & Thai Gov 4-Layer Proofreader + Live L4 + Optional AI API**:
//! - **แถบแจ้งเตือน Semantic Floating Toast เด่นชัด:** ขอบสี+แถบซ้าย+ไอคอน SF Symbol+เงา พื้นที่แนวตั้งกว้างไม่ตัดวรรณยุกต์ไทย
//! - **Layer 4 ตรวจเอกสารที่กำลังเปิดอยู่ได้ทันที:** ปุ่ม `ดึงทุกไฟล์ที่เปิดอยู่` (Word/Excel/PPT/PDF/Pages), `+ เอกสารที่กำลังดู`, `+ ไฟล์/โฟลเดอร์`
//! - **อเนกประสงค์ครบวงจร:** โหมดราชการไทย/สกร. (4 ชั้น) สลับเป็นโหมดเอกสารทั่วไปได้, รองรับลากโฟลเดอร์, ส่งออกรายงาน `.md`/คลิปบอร์ด
//! - **รองรับ AI API เสริม (Optional & Fallback-First):** เชื่อมต่อ Gemini / OpenAI / Claude / Custom (Typhoon/Ollama) ได้เมื่อต้องการ;
//!   หากไม่ได้ใส่ API Key ระบบทำงานออฟไลน์ Pure Rust 100% ปกติ

use crate::ai_auditor::{test_ai_connection, AiConfig, AiProvider};
use crate::consistency::{
    AuditMode, CustomMasterRule, ExecutiveProfile, IssueCategory, MasterProfile, PersonnelMember,
    Severity,
};
use crate::docx_parser::SectionType;
use crate::macos_hotkeys::{apply_macos_hotkeys, install_and_apply_macos_hotkeys};
use crate::shortcuts::{HotkeySpec, ShortcutAction, ShortcutConfig};
use crate::spellcheck::SpellErrorKind;
use crate::ui_design;
use crate::universal_parser::{
    detect_format_from_path, human_location_label, is_supported_extension, DocumentFormat,
    SUPPORTED_EXTENSIONS,
};
use crate::watcher::DocxWatcherHandle;
use crate::word_bridge::{
    detect_frontmost_office_app, extract_live_blocks_for_named_doc, extract_live_blocks_from_app,
    get_active_office_document, jump_to_target_with_path, list_all_open_office_documents,
    open_accessibility_settings, replace_in_target, ActiveAppKind, ActiveOfficeDocument,
    JumpStatus,
};
use crate::{
    expand_paths_with_folders, ActionableFixSummary, CrossDocEntry, DocCheckerEngine, FixPriority,
    FullAnalysisResult, GroupedSpellingIssue, HEADER_ICON_BYTES, TRAY_ICON_BYTES,
};
use dispatch2::DispatchQueue;
use objc2::rc::{autoreleasepool, Retained};
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2::{define_class, msg_send, sel, AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSAppearance, NSAppearanceCustomization, NSAppearanceNameAqua, NSAppearanceNameDarkAqua,
    NSApplication, NSApplicationActivationPolicy, NSApplicationDelegate, NSAutoresizingMaskOptions, NSBackingStoreType,
    NSBezelStyle, NSBorderType, NSButton, NSCellImagePosition, NSColor, NSControl,
    NSDragOperation, NSDraggingDestination, NSDraggingInfo, NSEventMask, NSEventType,
    NSFloatingWindowLevel, NSFont, NSFontAttributeName, NSFontWeightMedium, NSFontWeightRegular,
    NSFontWeightSemibold, NSForegroundColorAttributeName, NSImage, NSImageScaling,
    NSImageSymbolConfiguration, NSImageView, NSLineBreakMode, NSMenu, NSMenuItem,
    NSModalResponseOK, NSNormalWindowLevel, NSOpenPanel, NSPanel, NSPasteboard,
    NSPasteboardTypeFileURL, NSPasteboardTypeString, NSSavePanel, NSScreen, NSScrollView,
    NSSecureTextField, NSStatusBar, NSStatusItem, NSTextAlignment, NSTextField, NSTextView,
    NSVariableStatusItemLength, NSView, NSWindow, NSWindowButton, NSWindowCollectionBehavior,
    NSWindowDelegate, NSWindowStyleMask, NSWindowTitleVisibility, NSWorkspace,
    NSWorkspaceDidActivateApplicationNotification,
};
use objc2_foundation::{
    NSArray, NSAttributedString, NSData, NSDictionary, NSNotification, NSObject, NSObjectProtocol,
    NSPoint, NSRect, NSSize, NSString, NSURL, NSUserDefaults,
};
use std::cell::RefCell;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const SHOW_DOCK_ICON: &str = "ShowDockIcon";
const PANEL_DEFAULT_W: f64 = ui_design::WINDOW_WIDTH as f64;
const PANEL_DEFAULT_H: f64 = ui_design::WINDOW_HEIGHT as f64;
const HEADER_H: f64 = 50.0;
const ACTION_BAR_H: f64 = 48.0;
const MODE_BAR_H: f64 = 38.0;
const SEG_BAR_H: f64 = 40.0;
const FOOTER_H: f64 = 34.0;

thread_local! {
    static MAIN_CONTROLLER: RefCell<Option<Retained<AppController>>> = const { RefCell::new(None) };
}

fn with_main_controller<F: FnOnce(&AppController)>(f: F) {
    MAIN_CONTROLLER.with(|cell| {
        if let Some(ctrl) = cell.borrow().as_ref() {
            f(ctrl);
        }
    });
}

// ============================================================================
// FlippedView & DropRootView (Supports Single & Multi-File Drag & Drop!)
// ============================================================================

define_class!(
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "DocCheckerFlippedView"]
    struct FlippedView;

    impl FlippedView {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }
    }
);

impl FlippedView {
    fn new_with_frame(frame: NSRect, mtm: MainThreadMarker) -> Retained<Self> {
        let alloc = mtm.alloc::<Self>();
        unsafe { msg_send![alloc, initWithFrame: frame] }
    }
}

define_class!(
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "DocCheckerDropRootView"]
    struct DropRootView;

    unsafe impl NSObjectProtocol for DropRootView {}

    impl DropRootView {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }
    }

    unsafe impl NSDraggingDestination for DropRootView {
        #[unsafe(method(draggingEntered:))]
        fn dragging_entered(&self, sender: &ProtocolObject<dyn NSDraggingInfo>) -> NSDragOperation {
            if !extract_dropped_file_paths(sender).is_empty() {
                with_main_controller(|ctrl| ctrl.set_drag_highlight(true));
                NSDragOperation::Copy
            } else {
                NSDragOperation::None
            }
        }

        #[unsafe(method(draggingExited:))]
        fn dragging_exited(&self, _sender: Option<&ProtocolObject<dyn NSDraggingInfo>>) {
            with_main_controller(|ctrl| ctrl.set_drag_highlight(false));
        }

        #[unsafe(method(performDragOperation:))]
        fn perform_drag_operation(&self, sender: &ProtocolObject<dyn NSDraggingInfo>) -> bool {
            with_main_controller(|ctrl| ctrl.set_drag_highlight(false));
            let paths = extract_dropped_file_paths(sender);
            if paths.is_empty() {
                false
            } else {
                with_main_controller(|ctrl| {
                    if paths.len() == 1 && paths[0].is_file() {
                        ctrl.open_and_watch_dropped_file(paths.into_iter().next().unwrap());
                    } else {
                        ctrl.add_files_to_cross_doc_bundle(paths);
                    }
                });
                true
            }
        }
    }
);

impl DropRootView {
    fn new_with_frame(frame: NSRect, mtm: MainThreadMarker) -> Retained<Self> {
        let alloc = mtm.alloc::<Self>();
        unsafe { msg_send![alloc, initWithFrame: frame] }
    }
}

fn push_valid_drop_path(out: &mut Vec<PathBuf>, path: PathBuf) {
    if path.is_dir() && !out.contains(&path) {
        out.push(path);
    } else if path.is_file() {
        if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
            if is_supported_extension(ext) && !out.contains(&path) {
                out.push(path);
            }
        }
    }
}

fn extract_dropped_file_paths(sender: &ProtocolObject<dyn NSDraggingInfo>) -> Vec<PathBuf> {
    let pb = sender.draggingPasteboard();
    let mut out = Vec::new();
    if let Some(items) = pb.pasteboardItems() {
        for item in items.iter() {
            if let Some(url_str) = item.stringForType(unsafe { NSPasteboardTypeFileURL }) {
                if let Some(url) = NSURL::URLWithString(&url_str) {
                    if let Some(path_ns) = url.path() {
                        push_valid_drop_path(&mut out, PathBuf::from(path_ns.to_string()));
                    }
                }
            }
        }
    }
    if out.is_empty() {
        if let Some(url_str) = pb.stringForType(unsafe { NSPasteboardTypeFileURL }) {
            if let Some(url) = NSURL::URLWithString(&url_str) {
                if let Some(path_ns) = url.path() {
                    push_valid_drop_path(&mut out, PathBuf::from(path_ns.to_string()));
                }
            }
        }
    }
    out
}

// ============================================================================
// Action Dispatch Table (Cleanly Separated Card vs Settings Tags)
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ToastTone {
    Success,
    Warning,
    Error,
    Info,
    Ai,
}

#[derive(Debug, Clone)]
enum UiAction {
    Jump {
        text: String,
        section: String,
        occurrence: usize,
        source_part: String,
        format: Option<DocumentFormat>,
    },
    Replace {
        find: String,
        replace_with: String,
        section: String,
        occurrence: usize,
        source_part: String,
        format: Option<DocumentFormat>,
    },
    Copy {
        text: String,
    },
    AddCustomWord {
        word: String,
    },
    RemoveCustomWord {
        word: String,
    },
    RemoveCustomRule {
        index: usize,
    },
    RemoveOutdatedTerm {
        key: String,
    },
    RemoveStaffMember {
        index: usize,
    },
    RemoveCrossDocFile {
        index: usize,
    },
    AddCrossDocFiles,
    AddCrossDocActiveApp,
    AddCrossDocAllOpenApps,
    ClearCrossDocFiles,
    RunAiSingleDoc,
    RunAiCrossDoc,
    OpenAiSettings,
    FilterCategory {
        category: Option<IssueCategory>,
    },
    LoadMoreCards,
    HighlightPdfCopy,
    OpenSummaryPopup,
}

struct SummaryPopupWidgets {
    panel: Retained<NSPanel>,
    root: Retained<FlippedView>,
    title_lbl: Retained<NSTextField>,
    subtitle_lbl: Retained<NSTextField>,
    filter_track: Retained<FlippedView>,
    flt_all_btn: Retained<NSButton>,
    flt_urgent_btn: Retained<NSButton>,
    flt_spell_btn: Retained<NSButton>,
    flt_warn_btn: Retained<NSButton>,
    scroll_view: Retained<NSScrollView>,
    bot_sep: Retained<NSView>,
    pdf_hl_btn: Retained<NSButton>,
    copy_all_btn: Retained<NSButton>,
    save_md_btn: Retained<NSButton>,
    close_btn: Retained<NSButton>,
    filter: Option<FixPriority>,
    actions: Vec<UiAction>,
}

struct ShortcutRowWidgets {
    enable_btn: Retained<NSButton>,
    cmd_btn: Retained<NSButton>,
    opt_btn: Retained<NSButton>,
    ctrl_btn: Retained<NSButton>,
    shift_btn: Retained<NSButton>,
    key_input: Retained<NSTextField>,
    preview_label: Retained<NSTextField>,
}

struct SettingsWidgets {
    panel: Retained<NSPanel>,
    root: Retained<FlippedView>,
    tab_track: Retained<FlippedView>,
    tab_org_btn: Retained<NSButton>,
    tab_staff_btn: Retained<NSButton>,
    tab_dict_btn: Retained<NSButton>,
    tab_ai_btn: Retained<NSButton>,
    tab_shortcut_btn: Retained<NSButton>,
    org_container: Retained<FlippedView>,
    staff_container: Retained<FlippedView>,
    dict_container: Retained<FlippedView>,
    ai_container: Retained<FlippedView>,
    shortcut_container: Retained<FlippedView>,
    div_org: Retained<NSView>,
    div_staff: Retained<NSView>,
    div_ai: Retained<NSView>,
    bot_sep: Retained<NSView>,
    add_rule_btn: Retained<NSButton>,
    add_staff_btn: Retained<NSButton>,
    add_word_btn: Retained<NSButton>,
    menu_only_btn: Retained<NSButton>,
    cancel_btn: Retained<NSButton>,
    save_btn: Retained<NSButton>,
    // Tab 0: Audit Mode + Org Core + Free Custom Rules
    mode_gov_btn: Retained<NSButton>,
    mode_ext_btn: Retained<NSButton>,
    mode_gen_btn: Retained<NSButton>,
    audit_mode_state: AuditMode,
    official_org: Retained<NSTextField>,
    agency_code: Retained<NSTextField>,
    deprecated_orgs: Retained<NSTextField>,
    agency_address: Retained<NSTextField>,
    fiscal_year: Retained<NSTextField>,
    academic_year: Retained<NSTextField>,
    semester: Retained<NSTextField>,
    rule_topic_input: Retained<NSTextField>,
    rule_expected_input: Retained<NSTextField>,
    rule_forbidden_input: Retained<NSTextField>,
    rules_scroll: Retained<NSScrollView>,
    // Tab 1: Executives + Freely Extensible Personnel & Department Heads
    executives: Retained<NSTextField>,
    staff_role_input: Retained<NSTextField>,
    staff_name_input: Retained<NSTextField>,
    staff_pos_input: Retained<NSTextField>,
    staff_scroll: Retained<NSScrollView>,
    // Tab 2: Dictionary & 4-Layer Rules Overview
    new_word_input: Retained<NSTextField>,
    custom_words_scroll: Retained<NSScrollView>,
    // Tab 3: Optional AI API Configuration
    ai_enable_btn: Retained<NSButton>,
    ai_enabled_state: bool,
    ai_auto_btn: Retained<NSButton>,
    ai_auto_state: bool,
    ai_prov_gemini: Retained<NSButton>,
    ai_prov_openai: Retained<NSButton>,
    ai_prov_claude: Retained<NSButton>,
    ai_prov_custom: Retained<NSButton>,
    ai_provider_state: AiProvider,
    ai_presets: Vec<Retained<NSButton>>,
    ai_key_input: Retained<NSSecureTextField>,
    ai_model_input: Retained<NSTextField>,
    ai_endpoint_input: Retained<NSTextField>,
    ai_extra_input: Retained<NSTextField>,
    ai_test_btn: Retained<NSButton>,
    ai_clear_key_btn: Retained<NSButton>,
    ai_test_status: Retained<NSTextField>,
    // Tab 4: Customizable Global Shortcuts
    shortcut_state: ShortcutConfig,
    shortcut_rows: [ShortcutRowWidgets; 3],
    shortcut_apply_btn: Retained<NSButton>,
    shortcut_reset_btn: Retained<NSButton>,
    shortcut_status: Retained<NSTextField>,
    active_settings_tab: usize, // 0 = หน่วยงาน, 1 = บุคลากร, 2 = พจนานุกรม, 3 = AI API, 4 = คีย์ลัด
}

struct UiInternals {
    engine: Arc<DocCheckerEngine>,
    panel: Retained<NSPanel>,
    status_item: Retained<NSStatusItem>,
    tray_menu: Retained<NSMenu>,
    root_view: Retained<DropRootView>,
    drop_overlay: Retained<FlippedView>,
    drop_label: Retained<NSTextField>,
    header_bar: Retained<FlippedView>,
    header_sep: Retained<NSView>,
    brand_title: Retained<NSTextField>,
    format_badge: Retained<NSTextField>,
    pin_btn: Retained<NSButton>,
    export_btn: Retained<NSButton>,
    clip_btn: Retained<NSButton>,
    theme_btn: Retained<NSButton>,
    settings_btn: Retained<NSButton>,
    hide_btn: Retained<NSButton>,
    detect_btn: Retained<NSButton>,
    pick_btn: Retained<NSButton>,
    refresh_btn: Retained<NSButton>,
    // 3-Way Audit Mode Selector (หน่วยงานเรา Master | ที่อื่น เสียงข้างมาก | ทั่วไป)
    mode_track: Retained<FlippedView>,
    mode_btn_master: Retained<NSButton>,
    mode_btn_external: Retained<NSButton>,
    mode_btn_general: Retained<NSButton>,
    // 4-Way Minimal Segmented Bar (สอดคล้อง | คำผิด | ชุด L4 | อิสระ)
    seg_track: Retained<FlippedView>,
    seg_btn_consistency: Retained<NSButton>,
    seg_btn_spelling: Retained<NSButton>,
    seg_btn_crossdoc: Retained<NSButton>,
    seg_btn_freetext: Retained<NSButton>,
    // Main Results ScrollView (Tabs 0, 1, 2)
    scroll_view: Retained<NSScrollView>,
    // Free-Text / Clipboard Proofreader Container (Tab 3)
    freetext_container: Retained<FlippedView>,
    freetext_card: Retained<FlippedView>,
    freetext_hint: Retained<NSTextField>,
    freetext_scroll: Retained<NSScrollView>,
    freetext_view: Retained<NSTextView>,
    freetext_paste_btn: Retained<NSButton>,
    freetext_clear_btn: Retained<NSButton>,
    freetext_run_btn: Retained<NSButton>,
    // Prominent Elevated Semantic Floating Toast
    toast_box: Retained<FlippedView>,
    toast_accent: Retained<NSView>,
    toast_icon: Retained<NSButton>,
    toast_label: Retained<NSTextField>,
    toast_close: Retained<NSButton>,
    toast_tone: ToastTone,
    // Footer
    footer_bar: Retained<FlippedView>,
    footer_sep: Retained<NSView>,
    footer_dot: Retained<NSView>,
    footer_file: Retained<NSTextField>,
    footer_meta: Retained<NSTextField>,
    settings: Option<SettingsWidgets>,
    summary_popup: Option<SummaryPopupWidgets>,
    active_tab: usize, // 0 = ความสอดคล้อง (L1-L3 + AI), 1 = คำผิด (L1), 2 = ชุดเอกสาร (L4), 3 = อิสระ
    category_filter: Option<IssueCategory>,
    visible_card_limit: usize,
    dirty_cards: bool,
    last_workspace_check: Arc<Mutex<std::time::Instant>>,
    is_dark: bool,
    always_on_top: bool,
    sync_mode_label: String,
    active_source_key: Arc<Mutex<Option<String>>>,
    last_office_app: Arc<Mutex<Option<ActiveAppKind>>>,
    auto_follow_apps: Arc<AtomicBool>,
    panel_visible_flag: Arc<AtomicBool>,
    is_syncing: Arc<AtomicBool>,
    is_ai_running: Arc<AtomicBool>,
    actions: Vec<UiAction>,
    settings_actions: Vec<UiAction>,
    status_gen: u64,
}

struct ControllerIvars {
    ui: RefCell<Option<UiInternals>>,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "DocCheckerAppController"]
    #[ivars = ControllerIvars]
    struct AppController;

    unsafe impl NSObjectProtocol for AppController {}

    unsafe impl NSApplicationDelegate for AppController {
        #[unsafe(method(applicationShouldHandleReopen:hasVisibleWindows:))]
        fn handle_reopen(&self, _app: &NSApplication, _has_windows: bool) -> bool {
            self.show_panel();
            false
        }
    }

    unsafe impl NSWindowDelegate for AppController {
        #[unsafe(method(windowShouldClose:))]
        fn window_should_close(&self, sender: &NSWindow) -> bool {
            let is_main = self.with_ui(|ui| {
                let main_ptr: *const NSWindow = (&*ui.panel) as &NSWindow;
                let matches = std::ptr::eq(sender as *const NSWindow, main_ptr);
                if matches {
                    ui.panel_visible_flag.store(false, Ordering::Relaxed);
                }
                matches
            });
            if is_main == Some(true) {
                sender.orderOut(None);
                false
            } else {
                true
            }
        }

        #[unsafe(method(windowDidResize:))]
        fn window_did_resize(&self, _notification: &NSNotification) {
            self.relayout_main_window();
            self.rebuild_cards();
        }
    }

    impl AppController {
        #[unsafe(method(onStatusBarClick:))]
        fn on_status_bar_click(&self, _sender: Option<&AnyObject>) {
            let mtm = MainThreadMarker::from(self);
            let app = NSApplication::sharedApplication(mtm);
            let is_right_click = app
                .currentEvent()
                .map(|ev| ev.r#type() == NSEventType::RightMouseUp)
                .unwrap_or(false);

            if is_right_click {
                // A menu action can synchronously reopen settings and borrow UI state.
                if let Some((item, menu)) = self.with_ui(|ui| (ui.status_item.clone(), ui.tray_menu.clone())) {
                    item.setMenu(Some(&menu));
                    if let Some(btn) = item.button(mtm) {
                        let _: () =
                            unsafe { msg_send![&*btn, performClick: std::ptr::null::<AnyObject>()] };
                    }
                    item.setMenu(None);
                }
            } else {
                self.toggle_panel();
            }
        }

        #[unsafe(method(onMenuToggle:))]
        fn on_menu_toggle(&self, _sender: Option<&AnyObject>) {
            self.toggle_panel();
        }

        #[unsafe(method(onDetectActiveApp:))]
        fn on_detect_active_app(&self, _sender: Option<&AnyObject>) {
            self.show_panel();
            self.with_ui(|ui| {
                ui.auto_follow_apps.store(true, Ordering::Relaxed);
            });
            self.sync_active_office_doc_async(true);
        }

        #[unsafe(method(onQuickClipboardCheck:))]
        fn on_quick_clipboard_check(&self, _sender: Option<&AnyObject>) {
            self.show_panel();
            let pb = NSPasteboard::generalPasteboard();
            let Some(clip) = pb.stringForType(unsafe { NSPasteboardTypeString }) else {
                self.show_status("ยังไม่มีข้อความในคลิปบอร์ด (ลองคัดลอกข้อความแล้วกดใหม่)");
                return;
            };
            let text = clip.to_string();
            if text.trim().is_empty() {
                self.show_status("ข้อความในคลิปบอร์ดว่างเปล่า");
                return;
            }
            self.with_ui(|ui| {
                ui.freetext_view.setString(&NSString::from_str(&text));
            });
            self.analyze_free_text_now(text, "ข้อความจากคลิปบอร์ด");
        }

        #[unsafe(method(onPickFile:))]
        fn on_pick_file(&self, _sender: Option<&AnyObject>) {
            self.open_file_picker(false);
        }

        #[unsafe(method(onRefresh:))]
        fn on_refresh(&self, _sender: Option<&AnyObject>) {
            let active_tab = self.with_ui(|ui| ui.active_tab).unwrap_or(0);
            if active_tab == 3 {
                self.trigger_free_text_check();
                return;
            }
            if active_tab == 2 {
                self.rerun_cross_doc_async();
                return;
            }
            // ดึงข้อมูลล่าสุดจากแอปที่เปิดอยู่ (สะท้อนการแก้ไขสดแม้ยังไม่กด Cmd+S!) หรืออ่านไฟล์จากดิสก์
            let last_fmt = self
                .with_ui(|ui| ui.engine.last_analysis().and_then(|a| a.format))
                .flatten();
            let watched = self
                .with_ui(|ui| ui.engine.current_watched_path())
                .flatten();
            let Some(engine) = self.with_ui(|ui| Arc::clone(&ui.engine)) else {
                return;
            };

            self.show_status("กำลังอัปเดตผลตรวจล่าสุด...");
            std::thread::spawn(move || {
                // ถ้าเป็น Word หรือ Excel ลองดึงข้อความสดจากแอปก่อนเพื่อสะท้อนการแก้แม้ยังไม่กด Save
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
                            let (key, name) = engine
                                .last_analysis()
                                .map(|a| (a.file_path, a.file_name))
                                .unwrap_or_else(|| ("live".to_string(), app.display_name().to_string()));
                            if let Ok(analysis) =
                                engine.analyze_live_blocks(&blocks, key, name, app.default_format())
                            {
                                let ms = analysis.elapsed_ms;
                                DispatchQueue::main().exec_async(move || {
                                    with_main_controller(|ctrl| {
                                        ctrl.apply_analysis_result(analysis, None);
                                        ctrl.show_status(&format!("อัปเดตสดเรียบร้อย ({ms} ms)"));
                                    });
                                });
                                return;
                            }
                        }
                    }
                }
                if let Some(path) = watched {
                    let res = engine.analyze_path(&path);
                    DispatchQueue::main().exec_async(move || {
                        with_main_controller(|ctrl| match res {
                            Ok(analysis) => {
                                let ms = analysis.elapsed_ms;
                                ctrl.apply_analysis_result(analysis, None);
                                ctrl.show_status(&format!("ตรวจซ้ำเรียบร้อย ({ms} ms)"));
                            }
                            Err(err) => ctrl.show_status(&err),
                        });
                    });
                } else {
                    DispatchQueue::main().exec_async(|| {
                        with_main_controller(|ctrl| ctrl.sync_active_office_doc_async(true));
                    });
                }
            });
        }

        #[unsafe(method(onTogglePin:))]
        fn on_toggle_pin(&self, _sender: Option<&AnyObject>) {
            let pinned = self.with_ui_mut(|ui| {
                ui.always_on_top = !ui.always_on_top;
                ui.panel.setHidesOnDeactivate(false);
                ui.panel.setCanHide(false);
                ui.panel.setFloatingPanel(ui.always_on_top);
                ui.panel.setLevel(if ui.always_on_top {
                    NSFloatingWindowLevel
                } else {
                    NSNormalWindowLevel
                });
                if ui.always_on_top {
                    ui.panel.orderFrontRegardless();
                }
                ui.always_on_top
            });
            self.update_chrome_styles();
            if let Some(p) = pinned {
                self.show_status(if p {
                    "ปักหมุดให้อยู่ด้านบนตลอดเวลาแล้ว"
                } else {
                    "ยกเลิกการปักหมุดด้านบนแล้ว"
                });
            }
        }

        #[unsafe(method(onToggleTheme:))]
        fn on_toggle_theme(&self, _sender: Option<&AnyObject>) {
            self.with_ui_mut(|ui| {
                ui.is_dark = !ui.is_dark;
            });
            self.apply_theme_appearance();
            self.update_chrome_styles();
            self.update_settings_styles();
            self.rebuild_cards();
            self.rebuild_settings_lists();
            self.rebuild_summary_popup();
        }

        #[unsafe(method(onToggleMenuOnly:))]
        fn on_toggle_menu_only(&self, _sender: Option<&AnyObject>) {
            let mtm = MainThreadMarker::from(self);
            let app = NSApplication::sharedApplication(mtm);
            let show_dock = app.activationPolicy() != NSApplicationActivationPolicy::Regular;
            let applied = set_dock_visibility(&app, show_dock);
            if applied {
                NSUserDefaults::standardUserDefaults()
                    .setBool_forKey(show_dock, &NSString::from_str(SHOW_DOCK_ICON));
            }
            let menu_only = app.activationPolicy() == NSApplicationActivationPolicy::Accessory;
            if let Some((item, settings)) = self.with_ui(|ui| {
                (ui.tray_menu.itemWithTag(DOCK_MENU_TAG),
                 ui.settings.as_ref().map(|s| (s.panel.clone(), s.menu_only_btn.clone())))
            }) {
                if let Some(item) = item {
                    item.setState(menu_only as isize);
                }
                if let Some((panel, checkbox)) = settings {
                    checkbox.setState(menu_only as isize);
                    if panel.isVisible() {
                        panel.makeKeyAndOrderFront(None);
                    }
                }
            }
            if !applied {
                self.show_toast("เปลี่ยนการแสดงไอคอนใน Dock ไม่สำเร็จ", ToastTone::Error);
            }
        }

        #[unsafe(method(onHidePanel:))]
        fn on_hide_panel(&self, _sender: Option<&AnyObject>) {
            self.with_ui(|ui| {
                ui.panel_visible_flag.store(false, Ordering::Relaxed);
                ui.panel.orderOut(None);
            });
        }

        #[unsafe(method(onSelectTabConsistency:))]
        fn on_select_tab_consistency(&self, _sender: Option<&AnyObject>) {
            self.switch_main_tab(0);
        }

        #[unsafe(method(onSelectTabSpelling:))]
        fn on_select_tab_spelling(&self, _sender: Option<&AnyObject>) {
            self.switch_main_tab(1);
        }

        #[unsafe(method(onSelectTabCrossDoc:))]
        fn on_select_tab_cross_doc(&self, _sender: Option<&AnyObject>) {
            self.switch_main_tab(2);
        }

        #[unsafe(method(onSelectTabFreeText:))]
        fn on_select_tab_free_text(&self, _sender: Option<&AnyObject>) {
            self.switch_main_tab(3);
        }

        #[unsafe(method(onPasteFreeText:))]
        fn on_paste_free_text(&self, _sender: Option<&AnyObject>) {
            let pb = NSPasteboard::generalPasteboard();
            let Some(clip) = pb.stringForType(unsafe { NSPasteboardTypeString }) else {
                self.show_status("ไม่พบข้อความในคลิปบอร์ด");
                return;
            };
            let text = clip.to_string();
            if text.trim().is_empty() {
                self.show_status("คลิปบอร์ดว่างเปล่า");
                return;
            }
            self.with_ui(|ui| {
                ui.freetext_view.setString(&NSString::from_str(&text));
            });
            self.analyze_free_text_now(text, "ข้อความจากคลิปบอร์ด");
        }

        #[unsafe(method(onClearFreeText:))]
        fn on_clear_free_text(&self, _sender: Option<&AnyObject>) {
            self.with_ui(|ui| {
                ui.freetext_view.setString(&NSString::from_str(""));
            });
            self.show_status("ล้างกล่องข้อความแล้ว");
        }

        #[unsafe(method(onRunFreeText:))]
        fn on_run_free_text(&self, _sender: Option<&AnyObject>) {
            self.trigger_free_text_check();
        }

        #[unsafe(method(onOpenSettings:))]
        fn on_open_settings(&self, _sender: Option<&AnyObject>) {
            self.open_settings_window(0);
        }

        #[unsafe(method(onOpenAccessibility:))]
        fn on_open_accessibility(&self, _sender: Option<&AnyObject>) {
            open_accessibility_settings();
            self.show_toast(
                "เปิดหน้า Accessibility แล้ว — กดเปิดสวิตช์ให้ DocChecker TH (หากมีอันเก่าอยู่ให้กด '-' ลบแล้ว '+' เพิ่มใหม่)",
                ToastTone::Info,
            );
        }

        /// Event-Driven 100% จาก macOS NSWorkspace (ไร้ Polling / ไร้ osascript ตอนว่าง / กินไฟ 0%)
        #[unsafe(method(onWorkspaceAppActivated:))]
        fn on_workspace_app_activated(&self, _note: Option<&AnyObject>) {
            let Some(front) = detect_frontmost_office_app() else {
                return;
            };
            let Some((
                last_office_app,
                active_source_key,
                panel_visible,
                auto_follow,
                is_syncing,
                last_check_lock,
            )) = self.with_ui(|ui| {
                (
                    Arc::clone(&ui.last_office_app),
                    Arc::clone(&ui.active_source_key),
                    ui.panel_visible_flag.load(Ordering::Relaxed),
                    ui.auto_follow_apps.load(Ordering::Relaxed),
                    ui.is_syncing.load(Ordering::Relaxed),
                    Arc::clone(&ui.last_workspace_check),
                )
            }) else {
                return;
            };

            if let Ok(mut g) = last_office_app.lock() {
                *g = Some(front);
            }

            if !panel_visible || !auto_follow || is_syncing {
                return;
            }

            // Throttle ไม่ให้เช็กถี่เกิน 1 ครั้งต่อ 2.5 วินาทีเวลาสลับหน้าต่างไปมาเร็วๆ
            if let Ok(mut last_t) = last_check_lock.lock() {
                if last_t.elapsed() < Duration::from_millis(2500) {
                    return;
                }
                *last_t = std::time::Instant::now();
            }

            std::thread::spawn(move || {
                if let Ok(Some(active_doc)) = get_active_office_document(Some(front)) {
                    let new_key = match &active_doc {
                        ActiveOfficeDocument::LocalFile { source_key, .. } => source_key.clone(),
                        ActiveOfficeDocument::LiveUnsavedOrCloud { source_key, .. } => {
                            source_key.clone()
                        }
                    };
                    let changed = active_source_key
                        .lock()
                        .ok()
                        .map(|g| g.as_deref() != Some(new_key.as_str()))
                        .unwrap_or(false);
                    if changed {
                        DispatchQueue::main().exec_async(|| {
                            with_main_controller(|ctrl| ctrl.sync_active_office_doc_async(false));
                        });
                    }
                }
            });
        }

        #[unsafe(method(onDismissToast:))]
        fn on_dismiss_toast(&self, _sender: Option<&AnyObject>) {
            self.with_ui(|ui| {
                ui.toast_box.setHidden(true);
            });
        }

        #[unsafe(method(onExportReport:))]
        fn on_export_report(&self, _sender: Option<&AnyObject>) {
            let mtm = MainThreadMarker::from(self);
            let menu = NSMenu::initWithTitle(mtm.alloc::<NSMenu>(), &NSString::from_str("Export"));
            let copy_item = unsafe {
                NSMenuItem::initWithTitle_action_keyEquivalent(
                    mtm.alloc::<NSMenuItem>(),
                    &NSString::from_str("คัดลอกรายงานสรุป (Clipboard)"),
                    Some(sel!(onCopyReportMarkdown:)),
                    &NSString::from_str(""),
                )
            };
            unsafe { copy_item.setTarget(Some(self.as_target())); }
            menu.addItem(&copy_item);

            let save_item = unsafe {
                NSMenuItem::initWithTitle_action_keyEquivalent(
                    mtm.alloc::<NSMenuItem>(),
                    &NSString::from_str("บันทึกรายงานเป็นไฟล์ (.md)..."),
                    Some(sel!(onSaveReportMarkdown:)),
                    &NSString::from_str(""),
                )
            };
            unsafe { save_item.setTarget(Some(self.as_target())); }
            menu.addItem(&save_item);

            self.with_ui(|ui| {
                let b = ui.export_btn.bounds();
                let pt = NSPoint::new(0.0, b.size.height + 4.0);
                let _ = menu.popUpMenuPositioningItem_atLocation_inView(None, pt, Some(&ui.export_btn));
            });
        }

        #[unsafe(method(onCopyReportMarkdown:))]
        fn on_copy_report_markdown(&self, _sender: Option<&AnyObject>) {
            let Some(md) = self.with_ui(|ui| ui.engine.export_current_report_markdown(ui.active_tab))
            else {
                return;
            };
            let pb = NSPasteboard::generalPasteboard();
            pb.clearContents();
            pb.setString_forType(&NSString::from_str(&md), unsafe {
                NSPasteboardTypeString
            });
            self.show_toast("คัดลอกรายงานสรุปผลตรวจไปยังคลิปบอร์ดแล้ว", ToastTone::Success);
        }

        #[unsafe(method(onSaveReportMarkdown:))]
        fn on_save_report_markdown(&self, _sender: Option<&AnyObject>) {
            let mtm = MainThreadMarker::from(self);
            let Some((md, default_name)) = self.with_ui(|ui| {
                let tab = ui.active_tab;
                let md = ui.engine.export_current_report_markdown(tab);
                let base = if tab == 2 {
                    "รายงานตรวจชุดเอกสาร_L4.md".to_string()
                } else {
                    let stem = ui
                        .engine
                        .last_analysis()
                        .map(|a| a.file_name)
                        .unwrap_or_else(|| "เอกสาร".to_string());
                    format!("รายงานตรวจ_{stem}.md")
                };
                (md, base)
            }) else {
                return;
            };

            let save = NSSavePanel::savePanel(mtm);
            save.setNameFieldStringValue(&NSString::from_str(&default_name));
            if save.runModal() == NSModalResponseOK {
                if let Some(url) = save.URL() {
                    if let Some(path_ns) = url.path() {
                        let path = PathBuf::from(path_ns.to_string());
                        match std::fs::write(&path, md) {
                            Ok(()) => self.show_toast(
                                &format!(
                                    "บันทึกรายงาน \"{}\" เรียบร้อยแล้ว",
                                    path.file_name()
                                        .and_then(|n| n.to_str())
                                        .unwrap_or("report.md")
                                ),
                                ToastTone::Success,
                            ),
                            Err(err) => self.show_toast(
                                &format!("บันทึกรายงานไม่สำเร็จ: {err}"),
                                ToastTone::Error,
                            ),
                        }
                    }
                }
            }
        }

        #[unsafe(method(onSelectModeMaster:))]
        fn on_select_mode_master(&self, _sender: Option<&AnyObject>) {
            self.switch_audit_mode_quick(AuditMode::AgencyMaster);
        }

        #[unsafe(method(onSelectModeExternal:))]
        fn on_select_mode_external(&self, _sender: Option<&AnyObject>) {
            self.switch_audit_mode_quick(AuditMode::ExternalMajority);
        }

        #[unsafe(method(onSelectModeGeneral:))]
        fn on_select_mode_general(&self, _sender: Option<&AnyObject>) {
            self.switch_audit_mode_quick(AuditMode::General);
        }

        #[unsafe(method(onRunAiFromMenu:))]
        fn on_run_ai_from_menu(&self, _sender: Option<&AnyObject>) {
            self.show_panel();
            let ready = self
                .with_ui(|ui| ui.engine.ai_config().is_ready())
                .unwrap_or(false);
            if !ready {
                self.open_settings_window(3);
                self.show_toast(
                    "กรุณาใส่ AI API Key และเปิดใช้งานในหน้าตั้งค่า (หากไม่ใช้ แอปทำงานออฟไลน์ปกติ)",
                    ToastTone::Info,
                );
                return;
            }
            let tab = self.with_ui(|ui| ui.active_tab).unwrap_or(0);
            if tab == 2 {
                self.run_ai_cross_doc_async();
            } else {
                self.run_ai_single_doc_async();
            }
        }

        #[unsafe(method(onSettingsTabOrg:))]
        fn on_settings_tab_org(&self, _sender: Option<&AnyObject>) {
            self.switch_settings_tab(0);
        }

        #[unsafe(method(onSettingsTabStaff:))]
        fn on_settings_tab_staff(&self, _sender: Option<&AnyObject>) {
            self.switch_settings_tab(1);
        }

        #[unsafe(method(onSettingsTabDict:))]
        fn on_settings_tab_dict(&self, _sender: Option<&AnyObject>) {
            self.switch_settings_tab(2);
        }

        #[unsafe(method(onSettingsTabAi:))]
        fn on_settings_tab_ai(&self, _sender: Option<&AnyObject>) {
            self.switch_settings_tab(3);
        }

        #[unsafe(method(onSettingsTabShortcut:))]
        fn on_settings_tab_shortcut(&self, _sender: Option<&AnyObject>) {
            self.switch_settings_tab(4);
        }

        #[unsafe(method(onShortcutToggleBit:))]
        fn on_shortcut_toggle_bit(&self, sender: Option<&AnyObject>) {
            let tag = sender
                .and_then(|o| o.downcast_ref::<NSButton>())
                .map(|b| b.tag())
                .unwrap_or(0);
            let row_idx = (tag / 10) as usize;
            let bit = tag % 10;
            if row_idx < 3 {
                self.with_ui_mut(|ui| {
                    if let Some(s) = &mut ui.settings {
                        let action = ShortcutAction::all()[row_idx];
                        let spec = s.shortcut_state.get_mut(action);
                        match bit {
                            0 => spec.enabled = !spec.enabled,
                            1 => spec.meta = !spec.meta,
                            2 => spec.alt = !spec.alt,
                            3 => spec.ctrl = !spec.ctrl,
                            4 => spec.shift = !spec.shift,
                            _ => {}
                        }
                        let typed = s.shortcut_rows[row_idx]
                            .key_input
                            .stringValue()
                            .to_string()
                            .trim()
                            .to_ascii_uppercase();
                        if !typed.is_empty() {
                            spec.key = if typed == "SPACE" {
                                "Space".to_string()
                            } else {
                                typed
                            };
                        }
                    }
                });
                self.update_settings_styles();
            }
        }

        #[unsafe(method(onShortcutPreset:))]
        fn on_shortcut_preset(&self, sender: Option<&AnyObject>) {
            let tag = sender
                .and_then(|o| o.downcast_ref::<NSButton>())
                .map(|b| b.tag())
                .unwrap_or(0);
            let preset = match tag {
                2 => ShortcutConfig {
                    toggle_window: HotkeySpec::new(true, false, true, false, "D"),
                    detect_active_doc: HotkeySpec::new(true, false, true, false, "R"),
                    check_clipboard: HotkeySpec::new(true, false, true, false, "C"),
                },
                3 => ShortcutConfig {
                    toggle_window: HotkeySpec::new(false, false, false, false, "F8"),
                    detect_active_doc: HotkeySpec::new(false, false, false, false, "F9"),
                    check_clipboard: HotkeySpec::new(false, false, false, false, "F10"),
                },
                _ => ShortcutConfig::default_macos(),
            };
            self.with_ui_mut(|ui| {
                if let Some(s) = &mut ui.settings {
                    s.shortcut_state = preset.clone();
                    for (i, action) in ShortcutAction::all().iter().enumerate() {
                        s.shortcut_rows[i]
                            .key_input
                            .setStringValue(&NSString::from_str(&preset.get(*action).key));
                    }
                }
            });
            self.on_shortcut_apply(sel!(onShortcutApply:), None);
        }

        #[unsafe(method(onShortcutApply:))]
        fn on_shortcut_apply(&self, _sender: Option<&AnyObject>) {
            let outcome = self.with_ui_mut(|ui| {
                let s = ui.settings.as_mut()?;
                sync_shortcut_inputs_into_state(s);
                let cfg = s.shortcut_state.clone();
                let save_res = ui.engine.save_shortcut_config(cfg.clone());
                let warnings = apply_macos_hotkeys(&cfg);
                let status = if let Err(e) = &save_res {
                    format!("บันทึกคีย์ลัดไม่สำเร็จ: {e}")
                } else if warnings.is_empty() {
                    "ลงทะเบียนคีย์ลัดสำเร็จ พร้อมเรียกใช้จากทุกแอปได้ทันที".to_string()
                } else {
                    warnings.join(" · ")
                };
                s.shortcut_status
                    .setStringValue(&NSString::from_str(&status));
                Some((save_res, warnings))
            });
            self.update_settings_styles();
            if let Some(Some((Ok(()), warnings))) = outcome {
                if warnings.is_empty() {
                    self.show_toast("บันทึกและลงทะเบียนคีย์ลัดใหม่แล้ว", ToastTone::Success);
                } else {
                    self.show_toast(&warnings.join(" · "), ToastTone::Warning);
                }
            }
        }

        #[unsafe(method(onModeGov:))]
        fn on_mode_gov(&self, _sender: Option<&AnyObject>) {
            self.with_ui_mut(|ui| {
                if let Some(s) = &mut ui.settings {
                    s.audit_mode_state = AuditMode::AgencyMaster;
                }
            });
            self.update_settings_styles();
        }

        #[unsafe(method(onModeExternal:))]
        fn on_mode_external(&self, _sender: Option<&AnyObject>) {
            self.with_ui_mut(|ui| {
                if let Some(s) = &mut ui.settings {
                    s.audit_mode_state = AuditMode::ExternalMajority;
                }
            });
            self.update_settings_styles();
        }

        #[unsafe(method(onModeGeneral:))]
        fn on_mode_general(&self, _sender: Option<&AnyObject>) {
            self.with_ui_mut(|ui| {
                if let Some(s) = &mut ui.settings {
                    s.audit_mode_state = AuditMode::General;
                }
            });
            self.update_settings_styles();
        }

        #[unsafe(method(onAiToggleEnabled:))]
        fn on_ai_toggle_enabled(&self, _sender: Option<&AnyObject>) {
            self.with_ui_mut(|ui| {
                if let Some(s) = &mut ui.settings {
                    s.ai_enabled_state = !s.ai_enabled_state;
                }
            });
            self.update_settings_styles();
        }

        #[unsafe(method(onAiToggleAuto:))]
        fn on_ai_toggle_auto(&self, _sender: Option<&AnyObject>) {
            self.with_ui_mut(|ui| {
                if let Some(s) = &mut ui.settings {
                    s.ai_auto_state = !s.ai_auto_state;
                }
            });
            self.update_settings_styles();
        }

        #[unsafe(method(onAiProvGemini:))]
        fn on_ai_prov_gemini(&self, _sender: Option<&AnyObject>) {
            self.select_ai_provider_in_settings(AiProvider::Gemini);
        }

        #[unsafe(method(onAiProvOpenAi:))]
        fn on_ai_prov_openai(&self, _sender: Option<&AnyObject>) {
            self.select_ai_provider_in_settings(AiProvider::OpenAi);
        }

        #[unsafe(method(onAiProvClaude:))]
        fn on_ai_prov_claude(&self, _sender: Option<&AnyObject>) {
            self.select_ai_provider_in_settings(AiProvider::Claude);
        }

        #[unsafe(method(onAiProvCustom:))]
        fn on_ai_prov_custom(&self, _sender: Option<&AnyObject>) {
            self.select_ai_provider_in_settings(AiProvider::CustomOpenAiCompatible);
        }

        #[unsafe(method(onAiPresetModel:))]
        fn on_ai_preset_model(&self, sender: Option<&AnyObject>) {
            let Some(obj) = sender else { return };
            let tag: isize = unsafe { msg_send![obj, tag] };
            let model_name = match tag {
                1 => "gemini-3.5-flash-lite",
                2 => "gemini-3.1-flash-lite",
                3 => "gemini-helium",
                _ => return,
            };
            self.with_ui_mut(|ui| {
                if let Some(s) = &mut ui.settings {
                    if s.ai_provider_state != AiProvider::Gemini {
                        return;
                    }
                    s.ai_model_input
                        .setStringValue(&NSString::from_str(model_name));

                }
            });
            self.update_settings_styles();
        }

        #[unsafe(method(onAiClearKey:))]
        fn on_ai_clear_key(&self, _sender: Option<&AnyObject>) {
            self.with_ui_mut(|ui| {
                if let Some(s) = &mut ui.settings {
                    s.ai_key_input.setStringValue(&NSString::from_str(""));
                    s.ai_enabled_state = false;
                    s.ai_auto_state = false;
                    s.ai_test_status.setStringValue(&NSString::from_str(
                        "ล้าง API Key แล้ว — แอปจะทำงานออฟไลน์ด้วยระบบ Pure Rust ปกติ",
                    ));
                }
            });
            self.update_settings_styles();
        }

        #[unsafe(method(onAiTestConnection:))]
        fn on_ai_test_connection(&self, _sender: Option<&AnyObject>) {
            let Some(cfg) = self.with_ui(|ui| ui.settings.as_ref().map(read_ai_config_from_settings))
                .flatten()
            else {
                return;
            };
            self.with_ui(|ui| {
                if let Some(s) = &ui.settings {
                    s.ai_test_status.setStringValue(&NSString::from_str(
                        "กำลังทดสอบการเชื่อมต่อ AI API...",
                    ));
                }
            });
            std::thread::spawn(move || {
                let res = test_ai_connection(&cfg);
                DispatchQueue::main().exec_async(move || {
                    with_main_controller(|ctrl| match res {
                        Ok(msg) => {
                            ctrl.with_ui(|ui| {
                                if let Some(s) = &ui.settings {
                                    s.ai_test_status.setStringValue(&NSString::from_str(&msg));
                                }
                            });
                            ctrl.show_toast(&msg, ToastTone::Success);
                        }
                        Err(err) => {
                            ctrl.with_ui(|ui| {
                                if let Some(s) = &ui.settings {
                                    s.ai_test_status.setStringValue(&NSString::from_str(&err));
                                }
                            });
                            ctrl.show_toast(&err, ToastTone::Error);
                        }
                    });
                });
            });
        }

        #[unsafe(method(onAddCustomRule:))]
        fn on_add_custom_rule(&self, _sender: Option<&AnyObject>) {
            let new_rule = self
                .with_ui(|ui| {
                    let s = ui.settings.as_ref()?;
                    let topic = s
                        .rule_topic_input
                        .stringValue()
                        .to_string()
                        .trim()
                        .to_string();
                    let expected = s
                        .rule_expected_input
                        .stringValue()
                        .to_string()
                        .trim()
                        .to_string();
                    let forbidden_raw = s.rule_forbidden_input.stringValue().to_string();
                    if topic.is_empty() || expected.is_empty() {
                        return None;
                    }
                    let forbidden_variants: Vec<String> = forbidden_raw
                        .split([',', '\n', ';'])
                        .map(str::trim)
                        .filter(|v| !v.is_empty())
                        .map(ToString::to_string)
                        .collect();
                    s.rule_topic_input.setStringValue(&NSString::from_str(""));
                    s.rule_expected_input
                        .setStringValue(&NSString::from_str(""));
                    s.rule_forbidden_input
                        .setStringValue(&NSString::from_str(""));
                    Some(CustomMasterRule {
                        topic,
                        expected_value: expected,
                        forbidden_variants,
                        check_fuzzy: true,
                    })
                })
                .flatten();

            let Some(rule) = new_rule else {
                self.show_status("กรุณากรอกทั้ง 'ชื่อหัวข้อ' และ 'เนื้อหา / ค่าที่ถูกต้อง'");
                return;
            };

            let topic_name = rule.topic.clone();
            let res = self.with_ui(|ui| {
                let mut profile = ui.engine.master_profile();
                if let Some(s) = &ui.settings {
                    apply_core_fields_to_profile(s, &mut profile);
                }
                profile.custom_rules.push(rule);
                ui.engine.save_master_profile(profile)
            });
            match res {
                Some(Ok(maybe_analysis)) => {
                    if let Some(a) = maybe_analysis {
                        self.apply_analysis_result(a, None);
                    }
                    self.rebuild_settings_lists();
                    self.show_status(&format!("เพิ่มหัวข้อ Master \"{topic_name}\" แล้ว"));
                }
                Some(Err(err)) => self.show_status(&err),
                None => {}
            }
        }

        #[unsafe(method(onAddStaffMember:))]
        fn on_add_staff_member(&self, _sender: Option<&AnyObject>) {
            let new_member = self
                .with_ui(|ui| {
                    let s = ui.settings.as_ref()?;
                    let role_raw = s.staff_role_input.stringValue().to_string();
                    let name_raw = s.staff_name_input.stringValue().to_string();
                    let pos_raw = s.staff_pos_input.stringValue().to_string();
                    let full_name = name_raw.trim().to_string();
                    if full_name.is_empty() {
                        return None;
                    }
                    let role_group = {
                        let t = role_raw.trim();
                        if t.is_empty() {
                            "บุคลากร".to_string()
                        } else {
                            t.to_string()
                        }
                    };
                    let position = pos_raw.trim().to_string();
                    s.staff_role_input.setStringValue(&NSString::from_str(""));
                    s.staff_name_input.setStringValue(&NSString::from_str(""));
                    s.staff_pos_input.setStringValue(&NSString::from_str(""));
                    Some(PersonnelMember {
                        role_group,
                        full_name,
                        position,
                        department: String::new(),
                    })
                })
                .flatten();

            let Some(member) = new_member else {
                self.show_status("กรุณากรอก 'ชื่อ-นามสกุล' ของบุคลากร/หัวหน้างาน");
                return;
            };

            let display_name = member.full_name.clone();
            let res = self.with_ui(|ui| {
                let mut profile = ui.engine.master_profile();
                if let Some(s) = &ui.settings {
                    apply_core_fields_to_profile(s, &mut profile);
                }
                profile.staff_members.push(member);
                ui.engine.save_master_profile(profile)
            });
            match res {
                Some(Ok(maybe_analysis)) => {
                    if let Some(a) = maybe_analysis {
                        self.apply_analysis_result(a, None);
                    }
                    self.rebuild_settings_lists();
                    self.show_status(&format!("เพิ่มบุคลากร \"{display_name}\" เข้าทำเนียบแล้ว"));
                }
                Some(Err(err)) => self.show_status(&err),
                None => {}
            }
        }

        #[unsafe(method(onSaveMasterProfile:))]
        fn on_save_master_profile(&self, _sender: Option<&AnyObject>) {
            let maybe_res = self.with_ui_mut(|ui| {
                let s = ui.settings.as_mut()?;
                sync_shortcut_inputs_into_state(s);
                let sc_cfg = s.shortcut_state.clone();
                let _ = ui.engine.save_shortcut_config(sc_cfg.clone());
                let _ = apply_macos_hotkeys(&sc_cfg);
                let mut profile = ui.engine.master_profile();
                apply_core_fields_to_profile(s, &mut profile);
                let ai_cfg = read_ai_config_from_settings(s);
                let ai_save_res = ui.engine.save_ai_config(ai_cfg);
                let result = ui.engine.save_master_profile(profile);
                s.panel.orderOut(None);
                Some((result, ai_save_res))
            });

            match maybe_res.flatten() {
                Some((Ok(Some(analysis)), Ok(()))) => {
                    self.apply_analysis_result(analysis, None);
                    self.show_toast("บันทึกการตั้งค่าทั้งหมดและตรวจเอกสารใหม่แล้ว", ToastTone::Success);
                }
                Some((Ok(None), Ok(()))) => {
                    self.update_chrome_styles();
                    self.rebuild_cards();
                    self.show_toast("บันทึกการตั้งค่าเรียบร้อยแล้ว", ToastTone::Success);
                }
                Some((Err(err), _)) | Some((_, Err(err))) => {
                    self.show_toast(&err, ToastTone::Error);
                }
                None => {}
            }
        }

        #[unsafe(method(onCancelSettings:))]
        fn on_cancel_settings(&self, _sender: Option<&AnyObject>) {
            self.with_ui(|ui| {
                if let Some(s) = &ui.settings {
                    s.panel.orderOut(None);
                }
            });
        }

        #[unsafe(method(onCloseSummaryPopup:))]
        fn on_close_summary_popup(&self, _sender: Option<&AnyObject>) {
            self.with_ui(|ui| {
                if let Some(sp) = &ui.summary_popup {
                    sp.panel.orderOut(None);
                }
            });
        }

        #[unsafe(method(onSummaryFilterAll:))]
        fn on_summary_filter_all(&self, _sender: Option<&AnyObject>) {
            self.with_ui_mut(|ui| {
                if let Some(sp) = &mut ui.summary_popup {
                    sp.filter = None;
                }
            });
            self.rebuild_summary_popup();
        }

        #[unsafe(method(onSummaryFilterUrgent:))]
        fn on_summary_filter_urgent(&self, _sender: Option<&AnyObject>) {
            self.with_ui_mut(|ui| {
                if let Some(sp) = &mut ui.summary_popup {
                    sp.filter = Some(FixPriority::Urgent);
                }
            });
            self.rebuild_summary_popup();
        }

        #[unsafe(method(onSummaryFilterSpell:))]
        fn on_summary_filter_spell(&self, _sender: Option<&AnyObject>) {
            self.with_ui_mut(|ui| {
                if let Some(sp) = &mut ui.summary_popup {
                    sp.filter = Some(FixPriority::Spelling);
                }
            });
            self.rebuild_summary_popup();
        }

        #[unsafe(method(onSummaryFilterWarn:))]
        fn on_summary_filter_warn(&self, _sender: Option<&AnyObject>) {
            self.with_ui_mut(|ui| {
                if let Some(sp) = &mut ui.summary_popup {
                    sp.filter = Some(FixPriority::Warning);
                }
            });
            self.rebuild_summary_popup();
        }

        #[unsafe(method(onSummaryCopyAll:))]
        fn on_summary_copy_all(&self, _sender: Option<&AnyObject>) {
            let checklist = self
                .with_ui(|ui| {
                    ui.engine
                        .last_analysis()
                        .map(|a| a.build_fix_summary().to_plain_checklist(&a.file_name))
                })
                .flatten();
            if let Some(txt) = checklist {
                let pb = NSPasteboard::generalPasteboard();
                pb.clearContents();
                pb.setString_forType(&NSString::from_str(&txt), unsafe {
                    NSPasteboardTypeString
                });
                self.show_toast("คัดลอกสรุปสิ่งที่ต้องแก้ไขทั้งหมดแล้ว", ToastTone::Success);
            }
        }

        #[unsafe(method(onSummaryHighlightPdf:))]
        fn on_summary_highlight_pdf(&self, _sender: Option<&AnyObject>) {
            self.execute_ui_action(UiAction::HighlightPdfCopy);
        }

        #[unsafe(method(onSummaryRowAction:))]
        fn on_summary_row_action(&self, sender: Option<&AnyObject>) {
            let Some(tag) = sender
                .and_then(|obj| obj.downcast_ref::<NSControl>())
                .map(|ctrl| ctrl.tag())
            else {
                return;
            };
            let action = self
                .with_ui(|ui| {
                    ui.summary_popup
                        .as_ref()
                        .and_then(|sp| sp.actions.get(tag as usize).cloned())
                })
                .flatten();
            if let Some(act) = action {
                self.execute_ui_action(act);
            }
        }

        #[unsafe(method(onAddCustomWordFromSettings:))]
        fn on_add_custom_word_from_settings(&self, _sender: Option<&AnyObject>) {
            let word = self
                .with_ui(|ui| {
                    ui.settings
                        .as_ref()
                        .map(|s| s.new_word_input.stringValue().to_string().trim().to_string())
                })
                .flatten()
                .filter(|w| !w.is_empty());
            let Some(word) = word else {
                return;
            };
            self.with_ui(|ui| {
                if let Some(s) = &ui.settings {
                    s.new_word_input.setStringValue(&NSString::from_str(""));
                }
            });
            let res = self.with_ui(|ui| ui.engine.add_custom_word(&word));
            if let Some(Ok(maybe_analysis)) = res {
                if let Some(a) = maybe_analysis {
                    self.apply_analysis_result(a, None);
                }
                self.rebuild_settings_lists();
                self.show_status(&format!("เพิ่ม \"{word}\" เข้าพจนานุกรมแล้ว"));
            }
        }

        #[unsafe(method(onCardAction:))]
        fn on_card_action(&self, sender: Option<&AnyObject>) {
            let Some(tag) = sender
                .and_then(|obj| obj.downcast_ref::<NSControl>())
                .map(|ctrl| ctrl.tag())
            else {
                return;
            };
            if tag < 0 {
                return;
            }
            let action = self
                .with_ui(|ui| ui.actions.get(tag as usize).cloned())
                .flatten();
            let Some(action) = action else {
                return;
            };
            self.execute_ui_action(action);
        }

        #[unsafe(method(onSettingsAction:))]
        fn on_settings_action(&self, sender: Option<&AnyObject>) {
            let Some(tag) = sender
                .and_then(|obj| obj.downcast_ref::<NSControl>())
                .map(|ctrl| ctrl.tag())
            else {
                return;
            };
            if tag < 0 {
                return;
            }
            let action = self
                .with_ui(|ui| ui.settings_actions.get(tag as usize).cloned())
                .flatten();
            let Some(action) = action else {
                return;
            };
            self.execute_ui_action(action);
        }

        #[unsafe(method(onQuit:))]
        fn on_quit(&self, _sender: Option<&AnyObject>) {
            let mtm = MainThreadMarker::from(self);
            NSApplication::sharedApplication(mtm).terminate(None);
        }
    }
);

impl AppController {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let this = mtm.alloc::<Self>().set_ivars(ControllerIvars {
            ui: RefCell::new(None),
        });
        unsafe { msg_send![super(this), init] }
    }

    fn with_ui<R, F: FnOnce(&UiInternals) -> R>(&self, f: F) -> Option<R> {
        self.ivars().ui.borrow().as_ref().map(f)
    }

    fn with_ui_mut<R, F: FnOnce(&mut UiInternals) -> R>(&self, f: F) -> Option<R> {
        self.ivars().ui.borrow_mut().as_mut().map(f)
    }

    fn as_target(&self) -> &AnyObject {
        self
    }

    fn set_drag_highlight(&self, active: bool) {
        self.with_ui(|ui| {
            ui.drop_overlay.setHidden(!active);
        });
    }

    fn select_ai_provider_in_settings(&self, provider: AiProvider) {
        self.with_ui_mut(|ui| {
            if let Some(s) = &mut ui.settings {
                if s.ai_provider_state == provider {
                    return;
                }
                let saved = ui.engine.ai_config();
                let (key, model, endpoint) = if provider == saved.provider {
                    (saved.api_key.as_str(), saved.effective_model(), saved.effective_endpoint())
                } else {
                    ("", provider.default_model(), provider.default_endpoint())
                };
                s.ai_provider_state = provider;
                s.ai_key_input.setStringValue(&NSString::from_str(key));
                s.ai_model_input.setStringValue(&NSString::from_str(model));
                s.ai_endpoint_input.setStringValue(&NSString::from_str(endpoint));
                s.ai_test_status.setStringValue(&NSString::from_str("ยังไม่ได้ทดสอบการเชื่อมต่อ"));
            }
        });
        self.update_settings_styles();
    }

    fn open_file_picker(&self, force_cross_doc: bool) {
        let mtm = MainThreadMarker::from(self);
        self.show_panel();
        let panel = NSOpenPanel::openPanel(mtm);
        panel.setCanChooseFiles(true);
        panel.setCanChooseDirectories(true);
        panel.setAllowsMultipleSelection(true);
        let exts: Vec<Retained<NSString>> = SUPPORTED_EXTENSIONS
            .iter()
            .map(|e| NSString::from_str(e))
            .collect();
        let allowed = NSArray::from_retained_slice(&exts);
        #[allow(deprecated)]
        panel.setAllowedFileTypes(Some(&allowed));

        if panel.runModal() == NSModalResponseOK {
            let urls = panel.URLs();
            let mut paths = Vec::new();
            for url in urls.iter() {
                if let Some(path_ns) = url.path() {
                    paths.push(PathBuf::from(path_ns.to_string()));
                }
            }
            if paths.is_empty() {
                return;
            }
            let has_dir = paths.iter().any(|p| p.is_dir());
            if force_cross_doc || has_dir || paths.len() > 1 {
                self.add_files_to_cross_doc_bundle(paths);
            } else {
                self.open_and_watch_dropped_file(paths.into_iter().next().unwrap());
            }
        }
    }

    fn add_files_to_cross_doc_bundle(&self, paths: Vec<PathBuf>) {
        let Some(engine) = self.with_ui(|ui| Arc::clone(&ui.engine)) else {
            return;
        };
        let expanded = expand_paths_with_folders(paths);
        if expanded.is_empty() {
            self.show_toast(
                "ไม่พบไฟล์เอกสารที่รองรับในรายการหรือโฟลเดอร์ที่เลือก",
                ToastTone::Warning,
            );
            return;
        }
        let added = expanded.len();
        self.switch_main_tab(2);
        self.show_toast(
            &format!("กำลังวิเคราะห์ชุดเอกสารข้ามไฟล์ ({added} ไฟล์)..."),
            ToastTone::Info,
        );
        std::thread::spawn(move || {
            let res = engine.add_cross_doc_paths(expanded);
            DispatchQueue::main().exec_async(move || {
                with_main_controller(|ctrl| match res {
                    Ok(report) => {
                        let docs = report.document_count;
                        let issues = report.issue_count;
                        ctrl.update_chrome_styles();
                        ctrl.rebuild_cards();
                        let tone = if issues > 0 {
                            ToastTone::Warning
                        } else {
                            ToastTone::Success
                        };
                        ctrl.show_toast(
                            &format!(
                                "ตรวจชุดเอกสาร {docs} ฉบับเสร็จสิ้น · พบประเด็นข้ามเอกสาร {issues} จุด"
                            ),
                            tone,
                        );
                    }
                    Err(err) => ctrl.show_toast(&err, ToastTone::Error),
                });
            });
        });
    }

    /// เพิ่ม "เอกสารที่กำลังเปิดดูอยู่ตอนนี้" เข้าชุดตรวจ Layer 4 ทันที (รองรับไฟล์บนเครื่อง, OneDrive และไฟล์ที่ยังไม่เซฟ!)
    fn add_active_app_to_cross_doc_async(&self) {
        let Some((engine, last_app_lock)) = self.with_ui(|ui| {
            (Arc::clone(&ui.engine), Arc::clone(&ui.last_office_app))
        }) else {
            return;
        };
        self.switch_main_tab(2);
        self.show_toast("กำลังดึงเอกสารที่เปิดดูอยู่เข้าชุด L4...", ToastTone::Info);

        std::thread::spawn(move || {
            let pref = last_app_lock.lock().ok().and_then(|g| *g);
            let entry_opt = match get_active_office_document(pref) {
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
                _ => {
                    // Fallback: ถ้ามีไฟล์ที่เพิ่งเปิดตรวจในแอปอยู่แล้ว ให้นำเข้าชุด L4 ได้เลย
                    engine.current_watched_path().map(CrossDocEntry::File)
                }
            };

            let Some(entry) = entry_opt else {
                DispatchQueue::main().exec_async(|| {
                    with_main_controller(|ctrl| {
                        ctrl.show_toast(
                            "ไม่พบเอกสารที่เปิดอยู่ใน Word / Excel / PowerPoint / PDF / Pages",
                            ToastTone::Warning,
                        );
                    });
                });
                return;
            };

            let added_name = entry.display_name();
            let res = engine.add_cross_doc_entries(vec![entry]);
            DispatchQueue::main().exec_async(move || {
                with_main_controller(|ctrl| match res {
                    Ok(report) => {
                        ctrl.update_chrome_styles();
                        ctrl.rebuild_cards();
                        ctrl.show_toast(
                            &format!(
                                "เพิ่ม \"{added_name}\" เข้าชุด L4 แล้ว (รวม {} ฉบับ · พบ {} จุด)",
                                report.document_count, report.issue_count
                            ),
                            ToastTone::Success,
                        );
                    }
                    Err(err) => ctrl.show_toast(&err, ToastTone::Error),
                });
            });
        });
    }

    /// ดึง "ทุกเอกสารที่เปิดค้างอยู่ทั้งหมด" จาก Word / Excel / PowerPoint / Preview / Pages มาตรวจข้ามไฟล์พร้อมกันใน 1 คลิก!
    fn add_all_open_apps_to_cross_doc_async(&self) {
        let Some(engine) = self.with_ui(|ui| Arc::clone(&ui.engine)) else {
            return;
        };
        self.switch_main_tab(2);
        self.show_toast(
            "กำลังสแกนทุกเอกสารที่เปิดอยู่ใน Word / Excel / PPT / PDF / Pages...",
            ToastTone::Info,
        );

        std::thread::spawn(move || {
            let open_docs = list_all_open_office_documents();
            if open_docs.is_empty() {
                DispatchQueue::main().exec_async(|| {
                    with_main_controller(|ctrl| {
                        ctrl.show_toast(
                            "ไม่พบเอกสารที่เปิดค้างอยู่ในแอปใดเลย (เปิด Word/Excel/PDF หลายไฟล์แล้วลองกดอีกครั้ง)",
                            ToastTone::Warning,
                        );
                    });
                });
                return;
            }

            let mut entries = Vec::new();
            for doc in open_docs {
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

            if entries.is_empty() {
                DispatchQueue::main().exec_async(|| {
                    with_main_controller(|ctrl| {
                        ctrl.show_toast(
                            "ไม่สามารถดึงเนื้อหาจากเอกสารที่เปิดอยู่ได้ (โปรดตรวจสิทธิ์ Automation)",
                            ToastTone::Warning,
                        );
                    });
                });
                return;
            }

            let pulled = entries.len();
            let res = engine.add_cross_doc_entries(entries);
            DispatchQueue::main().exec_async(move || {
                with_main_controller(|ctrl| match res {
                    Ok(report) => {
                        ctrl.update_chrome_styles();
                        ctrl.rebuild_cards();
                        let tone = if report.issue_count > 0 {
                            ToastTone::Warning
                        } else {
                            ToastTone::Success
                        };
                        ctrl.show_toast(
                            &format!(
                                "ดึงเอกสารที่เปิดอยู่ {pulled} ฉบับสำเร็จ (ชุด L4 รวม {} ฉบับ · พบ {} จุด)",
                                report.document_count, report.issue_count
                            ),
                            tone,
                        );
                    }
                    Err(err) => ctrl.show_toast(&err, ToastTone::Error),
                });
            });
        });
    }

    fn rerun_cross_doc_async(&self) {
        let Some(engine) = self.with_ui(|ui| Arc::clone(&ui.engine)) else {
            return;
        };
        let entries = engine.cross_doc_entries();
        if entries.is_empty() {
            self.show_toast(
                "ยังไม่มีเอกสารในชุด L4 — กด 'ดึงทุกไฟล์ที่เปิดอยู่' หรือ '+ เอกสารที่กำลังดู' ได้ทันที",
                ToastTone::Warning,
            );
            return;
        }
        self.show_toast("กำลังรีเฟรชชุดเอกสาร Layer 4 ล่าสุด...", ToastTone::Info);
        std::thread::spawn(move || {
            let res = engine.refresh_cross_doc_bundle();
            DispatchQueue::main().exec_async(move || {
                with_main_controller(|ctrl| match res {
                    Ok(report) => {
                        ctrl.update_chrome_styles();
                        ctrl.rebuild_cards();
                        ctrl.show_toast(
                            &format!(
                                "อัปเดตชุดเอกสาร {} ฉบับแล้ว · พบ {} จุด",
                                report.document_count, report.issue_count
                            ),
                            ToastTone::Success,
                        );
                    }
                    Err(err) => ctrl.show_toast(&err, ToastTone::Error),
                });
            });
        });
    }

    /// เรียก AI API ตรวจลึกเอกสารปัจจุบัน (ทำงานบน Background Thread ไม่ทำให้แอปค้าง)
    fn run_ai_single_doc_async(&self) {
        let Some((engine, ai_running)) = self.with_ui(|ui| {
            (Arc::clone(&ui.engine), Arc::clone(&ui.is_ai_running))
        }) else {
            return;
        };
        let cfg = engine.ai_config();
        if !cfg.is_ready() {
            self.open_settings_window(3);
            self.show_toast(
                "ยังไม่ได้ตั้งค่า AI API Key — ใส่ Key ในแท็บ 'AI API (เสริม)' เพื่อเปิดใช้งาน",
                ToastTone::Info,
            );
            return;
        }
        if ai_running
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            self.show_toast("กำลังตรวจด้วย AI อยู่ โปรดรอสักครู่...", ToastTone::Ai);
            return;
        }
        self.rebuild_cards();
        self.show_toast(
            &format!("กำลังส่งตรวจลึกด้วย AI ({})...", cfg.effective_model()),
            ToastTone::Ai,
        );

        std::thread::spawn(move || {
            let _guard = SyncResetGuard(ai_running);
            let res = engine.run_ai_audit_on_current();
            DispatchQueue::main().exec_async(move || {
                with_main_controller(|ctrl| match res {
                    Ok((_, summary)) => {
                        if let Some(current) = engine.last_analysis() {
                            ctrl.apply_analysis_result(current, None);
                        }
                        ctrl.show_toast(&summary, ToastTone::Ai);
                    }
                    Err(err) => {
                        ctrl.rebuild_cards();
                        ctrl.show_toast(&err, ToastTone::Error);
                    }
                });
            });
        });
    }

    /// เรียก AI API ตรวจลึกข้ามเอกสารในชุด Layer 4
    fn run_ai_cross_doc_async(&self) {
        let Some((engine, ai_running)) = self.with_ui(|ui| {
            (Arc::clone(&ui.engine), Arc::clone(&ui.is_ai_running))
        }) else {
            return;
        };
        let cfg = engine.ai_config();
        if !cfg.is_ready() {
            self.open_settings_window(3);
            self.show_toast(
                "ยังไม่ได้ตั้งค่า AI API Key — ใส่ Key ในแท็บ 'AI API (เสริม)' เพื่อเปิดใช้งาน",
                ToastTone::Info,
            );
            return;
        }
        if ai_running
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            self.show_toast("กำลังตรวจด้วย AI อยู่ โปรดรอสักครู่...", ToastTone::Ai);
            return;
        }
        self.rebuild_cards();
        self.show_toast(
            &format!("กำลังตรวจข้ามเอกสาร L4 ด้วย AI ({})...", cfg.effective_model()),
            ToastTone::Ai,
        );

        std::thread::spawn(move || {
            let _guard = SyncResetGuard(ai_running);
            let res = engine.run_ai_audit_on_cross_docs();
            DispatchQueue::main().exec_async(move || {
                with_main_controller(|ctrl| match res {
                    Ok((_report, summary)) => {
                        ctrl.update_chrome_styles();
                        ctrl.rebuild_cards();
                        ctrl.show_toast(&summary, ToastTone::Ai);
                    }
                    Err(err) => {
                        ctrl.rebuild_cards();
                        ctrl.show_toast(&err, ToastTone::Error);
                    }
                });
            });
        });
    }

    fn open_and_watch_dropped_file(&self, path: PathBuf) {
        let Some(fmt) = detect_format_from_path(&path) else {
            self.show_status(
                "ไม่รองรับไฟล์นามสกุลนี้ (รองรับ Word, Excel, CSV, PPTX, PDF, ODT, RTF, TXT)",
            );
            return;
        };
        self.with_ui(|ui| {
            ui.auto_follow_apps.store(false, Ordering::Relaxed);
        });
        let mode_label = match fmt {
            DocumentFormat::ExcelWorkbook => "Excel Sync (Cmd+S)",
            DocumentFormat::CsvSpreadsheet => "CSV Sync",
            DocumentFormat::PowerPointPptx => "PowerPoint Sync",
            DocumentFormat::PdfDocument => "PDFKit Native",
            DocumentFormat::WordDocx => "OOXML Sync (Cmd+S)",
            DocumentFormat::WordLegacyDoc => "Word (.doc) Sync",
            _ => "Auto Sync (Cmd+S)",
        }
        .to_string();
        self.watch_and_analyze_path_async(path, mode_label, None);
    }

    fn trigger_free_text_check(&self) {
        let text = self
            .with_ui(|ui| ui.freetext_view.string().to_string())
            .unwrap_or_default();
        if text.trim().is_empty() {
            self.show_status("กรุณาพิมพ์หรือวางข้อความที่ต้องการตรวจก่อน");
            return;
        }
        self.analyze_free_text_now(text, "ข้อความอิสระ");
    }

    fn analyze_free_text_now(&self, text: String, label: &str) {
        let Some(engine) = self.with_ui(|ui| {
            ui.auto_follow_apps.store(false, Ordering::Relaxed);
            Arc::clone(&ui.engine)
        }) else {
            return;
        };
        engine.set_watcher(None);
        let label_owned = label.to_string();
        std::thread::spawn(move || {
            let res = engine.analyze_free_text(&text, &label_owned);
            DispatchQueue::main().exec_async(move || {
                with_main_controller(|ctrl| match res {
                    Ok(analysis) => {
                        let c_cnt = analysis.consistency.issue_count;
                        let s_cnt = analysis.spelling.issue_count;
                        let ms = analysis.elapsed_ms;
                        let next_tab = if c_cnt > 0 {
                            0
                        } else if s_cnt > 0 {
                            1
                        } else {
                            0
                        };
                        ctrl.with_ui_mut(|ui| {
                            ui.active_tab = next_tab;
                            ui.scroll_view.setHidden(false);
                            ui.freetext_container.setHidden(true);
                        });
                        ctrl.apply_analysis_result(analysis, Some("ตรวจข้อความอิสระ".to_string()));
                        ctrl.show_status(&format!(
                            "ตรวจแล้ว: ความสอดคล้อง {c_cnt} · คำผิด {s_cnt} ({ms} ms)"
                        ));
                    }
                    Err(err) => ctrl.show_status(&err),
                });
            });
        });
    }

    fn switch_audit_mode_quick(&self, mode: AuditMode) {
        let already = self
            .with_ui(|ui| ui.engine.master_profile().effective_audit_mode() == mode)
            .unwrap_or(false);
        if already {
            return;
        }
        let res = self.with_ui(|ui| ui.engine.set_audit_mode(mode));
        if let Some(Ok(maybe_a)) = res {
            self.with_ui_mut(|ui| {
                if let Some(s) = &mut ui.settings {
                    s.audit_mode_state = mode;
                }
            });
            if let Some(a) = maybe_a {
                self.apply_analysis_result(a, None);
            } else {
                self.update_chrome_styles();
                self.rebuild_cards();
            }
            self.update_settings_styles();
            self.show_toast(mode.toast_message(), ToastTone::Info);
        }
    }

    fn switch_main_tab(&self, tab: usize) {
        self.with_ui_mut(|ui| {
            ui.active_tab = tab;
            ui.visible_card_limit = 25;
            let show_free = tab == 3;
            ui.scroll_view.setHidden(show_free);
            ui.freetext_container.setHidden(!show_free);
            if show_free {
                ui.panel.makeFirstResponder(Some(&ui.freetext_view));
            }
        });
        self.update_chrome_styles();
        if tab != 3 {
            self.rebuild_cards();
        }
    }

    fn toggle_panel(&self) {
        let visible = self.with_ui(|ui| ui.panel.isVisible()).unwrap_or(false);
        if visible {
            self.with_ui(|ui| {
                ui.panel_visible_flag.store(false, Ordering::Relaxed);
                ui.panel.orderOut(None);
            });
        } else {
            self.show_panel();
            if self
                .with_ui(|ui| ui.auto_follow_apps.load(Ordering::Relaxed))
                .unwrap_or(false)
            {
                self.sync_active_office_doc_async(false);
            }
        }
    }

    fn show_panel(&self) {
        let mtm = MainThreadMarker::from(self);
        let need_rebuild = self
            .with_ui_mut(|ui| {
                ui.panel_visible_flag.store(true, Ordering::Relaxed);
                ui.panel.setHidesOnDeactivate(false);
                ui.panel.setCanHide(false);
                ui.panel.setFloatingPanel(ui.always_on_top);
                ui.panel.setLevel(if ui.always_on_top {
                    NSFloatingWindowLevel
                } else {
                    NSNormalWindowLevel
                });
                ui.panel.makeKeyAndOrderFront(None);
                ui.panel.orderFrontRegardless();
                let was_dirty = ui.dirty_cards;
                ui.dirty_cards = false;
                was_dirty
            })
            .unwrap_or(false);
        if need_rebuild {
            self.rebuild_cards();
        }
        #[allow(deprecated)]
        NSApplication::sharedApplication(mtm).activateIgnoringOtherApps(true);
    }

    fn sync_active_office_doc_async(&self, user_initiated: bool) {
        let Some((engine, active_key_lock, last_app_lock, is_syncing)) = self.with_ui(|ui| {
            (
                Arc::clone(&ui.engine),
                Arc::clone(&ui.active_source_key),
                Arc::clone(&ui.last_office_app),
                Arc::clone(&ui.is_syncing),
            )
        }) else {
            return;
        };

        if is_syncing
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return;
        }

        if user_initiated {
            self.show_status("กำลังตรวจหาเอกสารที่เปิดใน Word / Excel / PowerPoint / PDF...");
        }

        std::thread::spawn(move || {
            let finish_guard = SyncResetGuard(is_syncing);
            let preferred = last_app_lock.lock().ok().and_then(|g| *g);

            match get_active_office_document(preferred) {
                Ok(Some(ActiveOfficeDocument::LocalFile {
                    app,
                    path,
                    display_name,
                    source_key,
                    via_onedrive,
                    has_unsaved_edits,
                })) => {
                    if let Ok(mut k) = active_key_lock.lock() {
                        *k = Some(source_key.clone());
                    }
                    if let Ok(mut a) = last_app_lock.lock() {
                        *a = Some(app);
                    }
                    // หากผู้ใช้แก้เอกสารค้างอยู่ใน Word แต่ยังไม่กด Cmd+S ให้ดึงข้อความสดมาตรวจทันที
                    // พร้อมติด File Watcher บนไฟล์เดิมเพื่อซิงก์ทันทีเมื่อกด Cmd+S ในภายหลัง!
                    if has_unsaved_edits {
                        if let Ok(blocks) = extract_live_blocks_from_app(app) {
                            if !blocks.is_empty() {
                                let engine_bg = Arc::clone(&engine);
                                if let Ok(handle) =
                                    DocxWatcherHandle::start(path.clone(), move |changed_path| {
                                        if let Ok(updated) = engine_bg.analyze_path(&changed_path) {
                                            DispatchQueue::main().exec_async(move || {
                                                with_main_controller(|ctrl| {
                                                    let ms = updated.elapsed_ms;
                                                    ctrl.apply_analysis_result(
                                                        updated,
                                                        Some("OOXML Sync (Cmd+S)".to_string()),
                                                    );
                                                    ctrl.show_toast(
                                                        &format!("ซิงก์เอกสารอัตโนมัติ ({ms} ms)"),
                                                        ToastTone::Success,
                                                    );
                                                });
                                            });
                                        }
                                    })
                                {
                                    engine.set_watcher(Some(handle));
                                }
                                let fmt = app.default_format();
                                if let Ok(analysis) = engine.analyze_live_blocks(
                                    &blocks,
                                    path.display().to_string(),
                                    display_name.clone(),
                                    fmt,
                                ) {
                                    let ms = analysis.elapsed_ms;
                                    DispatchQueue::main().exec_async(move || {
                                        with_main_controller(|ctrl| {
                                            ctrl.apply_analysis_result(
                                                analysis,
                                                Some("Live Word (ยังไม่บันทึก)".to_string()),
                                            );
                                            ctrl.show_toast(
                                                &format!(
                                                    "ตรวจสดจากฉบับที่กำลังแก้ไข: {display_name} ({ms} ms)"
                                                ),
                                                ToastTone::Success,
                                            );
                                        });
                                    });
                                    return;
                                }
                            }
                        }
                    }

                    let mode_label = match (app, via_onedrive) {
                        (ActiveAppKind::MicrosoftExcel, true) => "OneDrive Excel Sync",
                        (ActiveAppKind::MicrosoftExcel, false) => "Excel Sync (Cmd+S)",
                        (ActiveAppKind::MicrosoftPowerPoint, true) => "OneDrive PPT Sync",
                        (ActiveAppKind::MicrosoftPowerPoint, false) => "PowerPoint Sync",
                        (ActiveAppKind::PreviewPdf, _) => "PDFKit Live",
                        (ActiveAppKind::MicrosoftWord, true) => "OneDrive OOXML Sync",
                        _ => "OOXML Sync (Cmd+S)",
                    }
                    .to_string();
                    drop(finish_guard);
                    DispatchQueue::main().exec_async(move || {
                        with_main_controller(|ctrl| {
                            ctrl.watch_and_analyze_path_async(path, mode_label, Some(display_name));
                        });
                    });
                }
                Ok(Some(ActiveOfficeDocument::LiveUnsavedOrCloud {
                    app,
                    display_name,
                    source_key,
                })) => {
                    if let Ok(mut k) = active_key_lock.lock() {
                        *k = Some(source_key.clone());
                    }
                    if let Ok(mut a) = last_app_lock.lock() {
                        *a = Some(app);
                    }
                    engine.set_watcher(None);
                    match extract_live_blocks_from_app(app) {
                        Ok(blocks) => {
                            let fmt = app.default_format();
                            match engine.analyze_live_blocks(
                                &blocks,
                                source_key,
                                display_name.clone(),
                                fmt,
                            ) {
                                Ok(analysis) => {
                                    let ms = analysis.elapsed_ms;
                                    let app_lbl = app.display_name().to_string();
                                    let mode = format!("Live {}", fmt.short_badge());
                                    DispatchQueue::main().exec_async(move || {
                                        with_main_controller(|ctrl| {
                                            ctrl.apply_analysis_result(analysis, Some(mode));
                                            ctrl.show_toast(
                                                &format!(
                                                    "ตรวจสดจาก {app_lbl}: {display_name} ({ms} ms)"
                                                ),
                                                ToastTone::Success,
                                            );
                                            if ctrl
                                                .with_ui(|ui| {
                                                    let c = ui.engine.ai_config();
                                                    c.is_ready() && c.auto_run_after_local
                                                })
                                                .unwrap_or(false)
                                            {
                                                ctrl.run_ai_single_doc_async();
                                            }
                                        });
                                    });
                                }
                                Err(err) => {
                                    DispatchQueue::main().exec_async(move || {
                                        with_main_controller(|ctrl| ctrl.show_status(&err));
                                    });
                                }
                            }
                        }
                        Err(err) => {
                            let msg = err.to_string();
                            DispatchQueue::main().exec_async(move || {
                                with_main_controller(|ctrl| ctrl.show_status(&msg));
                            });
                        }
                    }
                }
                Ok(None) => {
                    if user_initiated {
                        DispatchQueue::main().exec_async(|| {
                            with_main_controller(|ctrl| {
                                ctrl.show_status(
                                    "ไม่พบเอกสารที่เปิดอยู่ (ลากไฟล์มาวาง กด 'เปิดไฟล์' หรือใช้แท็บ 'ข้อความ' ได้)",
                                );
                            });
                        });
                    }
                }
                Err(err) => {
                    if user_initiated {
                        let msg = err.to_string();
                        DispatchQueue::main().exec_async(move || {
                            with_main_controller(|ctrl| ctrl.show_status(&msg));
                        });
                    }
                }
            }
        });
    }

    fn watch_and_analyze_path_async(
        &self,
        path: PathBuf,
        mode_label: String,
        display_override: Option<String>,
    ) {
        let Some(engine) = self.with_ui(|ui| Arc::clone(&ui.engine)) else {
            return;
        };

        std::thread::spawn(move || match engine.analyze_path(&path) {
            Ok(mut analysis) => {
                if let Some(name) = display_override {
                    analysis.file_name = name;
                }
                let engine_bg = Arc::clone(&engine);
                let mode_for_watcher = mode_label.clone();
                let watch_res = DocxWatcherHandle::start(path, move |changed_path| {
                    match engine_bg.analyze_path(&changed_path) {
                        Ok(updated) => {
                            let m = mode_for_watcher.clone();
                            DispatchQueue::main().exec_async(move || {
                                with_main_controller(|ctrl| {
                                    let ms = updated.elapsed_ms;
                                    ctrl.apply_analysis_result(updated, Some(m));
                                    ctrl.show_status(&format!("ซิงก์เอกสารอัตโนมัติ ({ms} ms)"));
                                });
                            });
                        }
                        Err(err) => {
                            DispatchQueue::main().exec_async(move || {
                                with_main_controller(|ctrl| ctrl.show_status(&err));
                            });
                        }
                    }
                });

                let watch_err = match watch_res {
                    Ok(handle) => {
                        engine.set_watcher(Some(handle));
                        None
                    }
                    Err(e) => Some(e.to_string()),
                };

                let name = analysis.file_name.clone();
                let ms = analysis.elapsed_ms;
                let summary = analysis.summary_label.clone();
                DispatchQueue::main().exec_async(move || {
                    with_main_controller(|ctrl| {
                        ctrl.with_ui_mut(|ui| {
                            if ui.active_tab >= 2 {
                                ui.active_tab = 0;
                                ui.scroll_view.setHidden(false);
                                ui.freetext_container.setHidden(true);
                            }
                        });
                        ctrl.apply_analysis_result(analysis, Some(mode_label));
                        if let Some(err) = watch_err {
                            ctrl.show_toast(&err, ToastTone::Warning);
                        } else {
                            ctrl.show_toast(
                                &format!("ตรวจ {name} ({summary}) เสร็จใน {ms} ms"),
                                ToastTone::Success,
                            );
                        }
                        if ctrl
                            .with_ui(|ui| {
                                let c = ui.engine.ai_config();
                                c.is_ready() && c.auto_run_after_local
                            })
                            .unwrap_or(false)
                        {
                            ctrl.run_ai_single_doc_async();
                        }
                    });
                });
            }
            Err(err) => {
                DispatchQueue::main().exec_async(move || {
                    with_main_controller(|ctrl| ctrl.show_status(&err));
                });
            }
        });
    }

    fn apply_analysis_result(&self, analysis: FullAnalysisResult, mode_override: Option<String>) {
        self.with_ui_mut(|ui| {
            ui.visible_card_limit = 25;
            if ui.category_filter.is_some_and(|cat| !analysis.consistency.issues.iter().any(|i| i.category == cat)) {
                ui.category_filter = None;
            }
            if let Some(m) = mode_override {
                ui.sync_mode_label = m;
            }
            ui.footer_file
                .setStringValue(&NSString::from_str(&analysis.file_name));
            let meta = format!("{} · {} ms", ui.sync_mode_label, analysis.elapsed_ms);
            ui.footer_meta.setStringValue(&NSString::from_str(&meta));
            ui.refresh_btn.setEnabled(true);
            set_layer_bg(&ui.footer_dot, &rgb(0.06, 0.72, 0.50, 1.0));

            if let Some(fmt) = analysis.format {
                ui.format_badge
                    .setStringValue(&NSString::from_str(&format!(" {} ", fmt.short_badge())));
                ui.format_badge.sizeToFit();
                position_format_badge(ui);
            }
        });
        self.update_chrome_styles();
        self.rebuild_cards();
        let popup_visible = self
            .with_ui(|ui| {
                ui.summary_popup
                    .as_ref()
                    .map(|sp| sp.panel.isVisible())
                    .unwrap_or(false)
            })
            .unwrap_or(false);
        if popup_visible {
            self.rebuild_summary_popup();
        }
    }

    fn execute_ui_action(&self, action: UiAction) {
        match action {
            UiAction::Jump {
                text,
                section,
                occurrence,
                source_part,
                format,
            } => {
                let current_path = self
                    .with_ui(|ui| {
                        ui.engine
                            .last_analysis()
                            .map(|a| PathBuf::from(&a.file_path))
                    })
                    .flatten();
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
                        Err(err) => (err.to_string(), ToastTone::Error),
                    };
                    DispatchQueue::main().exec_async(move || {
                        with_main_controller(|ctrl| ctrl.show_toast(&msg, tone));
                    });
                });
            }
            UiAction::Replace {
                find,
                replace_with,
                section,
                occurrence,
                source_part,
                format,
            } => {
                let Some(engine) = self.with_ui(|ui| Arc::clone(&ui.engine)) else {
                    return;
                };
                std::thread::spawn(move || {
                    let replace_res = replace_in_target(
                        &find,
                        &replace_with,
                        Some(&section),
                        occurrence,
                        &source_part,
                        format,
                    );
                    match replace_res {
                        Ok(res) => {
                            let msg = res.message.clone();
                            let was_replaced = res.status == JumpStatus::Replaced;
                            // อัปเดตผลตรวจทันทีอัตโนมัติหลังแก้ใน Word / Excel (ไม่ต้องรอ Cmd+S!)
                            if was_replaced {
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
                                        let (key, name) = engine
                                            .last_analysis()
                                            .map(|a| (a.file_path, a.file_name))
                                            .unwrap_or_else(|| {
                                                ("live".to_string(), live_app.display_name().to_string())
                                            });
                                        if let Ok(updated) = engine.analyze_live_blocks(
                                            &blocks,
                                            key,
                                            name,
                                            format.unwrap_or_else(|| live_app.default_format()),
                                        ) {
                                            DispatchQueue::main().exec_async(move || {
                                                with_main_controller(|ctrl| {
                                                    ctrl.apply_analysis_result(updated, None);
                                                    ctrl.show_status(&format!("{msg} · อัปเดตผลตรวจแล้ว"));
                                                });
                                            });
                                            return;
                                        }
                                    }
                                }
                            }
                            DispatchQueue::main().exec_async(move || {
                                with_main_controller(|ctrl| ctrl.show_status(&msg));
                            });
                        }
                        Err(err) => {
                            let msg = err.to_string();
                            DispatchQueue::main().exec_async(move || {
                                with_main_controller(|ctrl| ctrl.show_status(&msg));
                            });
                        }
                    }
                });
            }
            UiAction::Copy { text } => {
                let pb = NSPasteboard::generalPasteboard();
                pb.clearContents();
                pb.setString_forType(&NSString::from_str(&text), unsafe {
                    NSPasteboardTypeString
                });
                let preview = if text.contains('\n') || text.chars().count() > 44 {
                    "คัดลอกข้อความลงคลิปบอร์ดแล้ว".to_string()
                } else {
                    format!("คัดลอก \"{text}\" แล้ว")
                };
                self.show_toast(&preview, ToastTone::Success);
            }
            UiAction::AddCustomWord { word } => {
                let res = self.with_ui(|ui| ui.engine.add_custom_word(&word));
                match res {
                    Some(Ok(maybe_updated)) => {
                        if let Some(updated) = maybe_updated {
                            self.apply_analysis_result(updated, None);
                        }
                        self.rebuild_settings_lists();
                        self.show_status(&format!("เพิ่ม \"{word}\" เข้าพจนานุกรมแล้ว"));
                    }
                    Some(Err(err)) => self.show_status(&err),
                    None => {}
                }
            }
            UiAction::RemoveCustomWord { word } => {
                let res = self.with_ui(|ui| ui.engine.remove_custom_word(&word));
                if let Some(Ok(maybe_updated)) = res {
                    if let Some(updated) = maybe_updated {
                        self.apply_analysis_result(updated, None);
                    }
                    self.rebuild_settings_lists();
                    self.show_status(&format!("ลบ \"{word}\" แล้ว"));
                }
            }
            UiAction::RemoveCustomRule { index } => {
                let res = self.with_ui(|ui| ui.engine.remove_custom_rule(index));
                if let Some(Ok(maybe_updated)) = res {
                    if let Some(updated) = maybe_updated {
                        self.apply_analysis_result(updated, None);
                    }
                    self.rebuild_settings_lists();
                    self.show_status("ลบหัวข้อ Master แล้ว");
                }
            }
            UiAction::RemoveOutdatedTerm { key } => {
                let res = self.with_ui(|ui| ui.engine.remove_outdated_term(&key));
                if let Some(Ok(maybe_updated)) = res {
                    if let Some(updated) = maybe_updated {
                        self.apply_analysis_result(updated, None);
                    }
                    self.rebuild_settings_lists();
                    self.show_status("ลบรายการคำเก่าแล้ว");
                }
            }
            UiAction::RemoveStaffMember { index } => {
                let res = self.with_ui(|ui| ui.engine.remove_staff_member(index));
                if let Some(Ok(maybe_updated)) = res {
                    if let Some(updated) = maybe_updated {
                        self.apply_analysis_result(updated, None);
                    }
                    self.rebuild_settings_lists();
                    self.show_status("ลบบุคลากรออกจากทำเนียบแล้ว");
                }
            }
            UiAction::RemoveCrossDocFile { index } => {
                let Some(engine) = self.with_ui(|ui| Arc::clone(&ui.engine)) else {
                    return;
                };
                std::thread::spawn(move || {
                    let _ = engine.remove_cross_doc_path(index);
                    DispatchQueue::main().exec_async(|| {
                        with_main_controller(|ctrl| {
                            ctrl.update_chrome_styles();
                            ctrl.rebuild_cards();
                            ctrl.show_status("ลบไฟล์ออกจากชุดเอกสารแล้ว");
                        });
                    });
                });
            }
            UiAction::AddCrossDocFiles => {
                self.open_file_picker(true);
            }
            UiAction::AddCrossDocActiveApp => {
                self.add_active_app_to_cross_doc_async();
            }
            UiAction::AddCrossDocAllOpenApps => {
                self.add_all_open_apps_to_cross_doc_async();
            }
            UiAction::ClearCrossDocFiles => {
                self.with_ui(|ui| ui.engine.clear_cross_doc_paths());
                self.update_chrome_styles();
                self.rebuild_cards();
                self.show_toast("ล้างชุดเอกสาร Layer 4 แล้ว", ToastTone::Info);
            }
            UiAction::RunAiSingleDoc => {
                self.run_ai_single_doc_async();
            }
            UiAction::RunAiCrossDoc => {
                self.run_ai_cross_doc_async();
            }
            UiAction::OpenAiSettings => {
                self.open_settings_window(3);
            }
            UiAction::FilterCategory { category } => {
                self.with_ui_mut(|ui| {
                    ui.category_filter = category;
                    ui.visible_card_limit = 25;
                });
                self.rebuild_cards();
            }
            UiAction::LoadMoreCards => {
                self.with_ui_mut(|ui| {
                    ui.visible_card_limit = ui.visible_card_limit.saturating_add(25);
                });
                self.rebuild_cards();
            }
            UiAction::HighlightPdfCopy => {
                let Some(engine) = self.with_ui(|ui| Arc::clone(&ui.engine)) else {
                    return;
                };
                self.show_toast(
                    "กำลังไฮไลต์จุดที่ผิดทั้งหมดลงสำเนา PDF...",
                    ToastTone::Info,
                );
                std::thread::spawn(move || {
                    let res = engine.highlight_current_pdf();
                    if let Ok((ref out_path, _)) = res {
                        let _ = std::process::Command::new("/usr/bin/open")
                            .args(["-a", "Preview"])
                            .arg(out_path)
                            .spawn();
                    }
                    DispatchQueue::main().exec_async(move || {
                        with_main_controller(|ctrl| match res {
                            Ok((out_path, count)) => {
                                let name = out_path
                                    .file_name()
                                    .and_then(|n| n.to_str())
                                    .unwrap_or("ตรวจแล้ว.pdf");
                                ctrl.show_toast(
                                    &format!(
                                        "ไฮไลต์จุดผิด {count} จุดใน \"{name}\" และเปิดใน Preview แล้ว (กด Option+Cmd+4 เพื่อดูโน้ตทั้งหมด)"
                                    ),
                                    ToastTone::Success,
                                );
                            }
                            Err(err) => ctrl.show_toast(&err, ToastTone::Warning),
                        });
                    });
                });
            }
            UiAction::OpenSummaryPopup => {
                self.open_summary_popup();
            }
        }
    }

    fn show_status(&self, msg: &str) {
        let tone = infer_toast_tone(msg);
        self.show_toast(msg, tone);
    }

    /// แสดง Floating Semantic Toast ที่เด่นชัด (ขอบสี + แถบข้าง + ไอคอน + เงา + พื้นที่แนวตั้งกว้างไม่ตัดวรรณยุกต์ไทย)
    fn show_toast(&self, msg: &str, tone: ToastTone) {
        let duration_ms = match tone {
            ToastTone::Warning | ToastTone::Error | ToastTone::Ai => 5500,
            ToastTone::Success | ToastTone::Info => 3800,
        };
        let gen_id = self
            .with_ui_mut(|ui| {
                ui.status_gen = ui.status_gen.wrapping_add(1);
                ui.toast_tone = tone;
                ui.toast_label.setStringValue(&NSString::from_str(msg));
                ui.toast_box.setHidden(false);
                ui.status_gen
            })
            .unwrap_or(0);

        self.style_and_layout_toast();

        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(duration_ms));
            DispatchQueue::main().exec_async(move || {
                with_main_controller(|ctrl| {
                    ctrl.with_ui(|ui| {
                        if ui.status_gen == gen_id {
                            ui.toast_box.setHidden(true);
                        }
                    });
                });
            });
        });
    }

    fn style_and_layout_toast(&self) {
        self.with_ui(|ui| {
            let bounds = ui.panel.contentView().map(|v| v.bounds()).unwrap_or(rect(
                0.0,
                0.0,
                PANEL_DEFAULT_W,
                PANEL_DEFAULT_H,
            ));
            let w = bounds.size.width.max(360.0);
            let h = bounds.size.height.max(520.0);

            let (bg, border, accent, ink, symbol) = toast_colors(ui.toast_tone, ui.is_dark);

            let box_w = w - 24.0;
            let text_x = 38.0;
            let text_w = (box_w - text_x - 32.0).max(160.0);
            ui.toast_label.setPreferredMaxLayoutWidth(text_w);
            ui.toast_label.setTextColor(Some(&ink));
            let fit = ui.toast_label.sizeThatFits(NSSize::new(text_w, 220.0));
            let text_h = fit.height.ceil().max(18.0);
            let box_h = (text_h + 20.0).clamp(42.0, 96.0);
            let box_y = h - FOOTER_H - box_h - 10.0;

            ui.toast_box.setFrame(rect(12.0, box_y, box_w, box_h));
            ui.toast_accent.setFrame(rect(0.0, 0.0, 4.5, box_h));
            ui.toast_icon
                .setFrame(rect(12.0, ((box_h - 20.0) / 2.0).max(8.0), 20.0, 20.0));
            ui.toast_label
                .setFrame(rect(text_x, ((box_h - text_h) / 2.0).max(9.0), text_w, text_h));
            ui.toast_close.setFrame(rect(
                box_w - 28.0,
                ((box_h - 22.0) / 2.0).max(8.0),
                22.0,
                22.0,
            ));

            if let Some(layer) = ui.toast_box.layer() {
                layer.setCornerRadius(11.0);
                layer.setMasksToBounds(false);
                layer.setBorderWidth(1.5);
                layer.setBackgroundColor(Some(&bg.CGColor()));
                layer.setBorderColor(Some(&border.CGColor()));
                layer.setShadowOpacity(if ui.is_dark { 0.45 } else { 0.18 });
                layer.setShadowRadius(10.0);
                layer.setShadowOffset(NSSize::new(0.0, -3.0));
                layer.setShadowColor(Some(&rgb(0.0, 0.0, 0.0, 1.0).CGColor()));
            }
            if let Some(acc_layer) = ui.toast_accent.layer() {
                acc_layer.setBackgroundColor(Some(&accent.CGColor()));
                acc_layer.setCornerRadius(2.0);
                acc_layer.setMasksToBounds(true);
            }
            if let Some(img) = sf_symbol_sized(symbol, "สถานะ", 14.5) {
                ui.toast_icon.setImage(Some(&img));
            }
            ui.toast_icon.setContentTintColor(Some(&accent));
            ui.toast_close.setContentTintColor(Some(&ink));
        });
    }

    fn apply_theme_appearance(&self) {
        self.with_ui(|ui| {
            let name = if ui.is_dark {
                unsafe { NSAppearanceNameDarkAqua }
            } else {
                unsafe { NSAppearanceNameAqua }
            };
            if let Some(appearance) = NSAppearance::appearanceNamed(name) {
                ui.panel.setAppearance(Some(&appearance));
                if let Some(s) = &ui.settings {
                    s.panel.setAppearance(Some(&appearance));
                }
                if let Some(sp) = &ui.summary_popup {
                    sp.panel.setAppearance(Some(&appearance));
                }
            }
        });
    }

    fn update_chrome_styles(&self) {
        self.with_ui(|ui| {
            let p = Palette::for_mode(ui.is_dark);

            set_layer_bg(&ui.root_view, &p.window_bg);
            set_layer_bg(&ui.header_bar, &p.header_bg);
            set_layer_bg(&ui.header_sep, &p.hairline);
            set_layer_bg(&ui.footer_bar, &p.footer_bg);
            set_layer_bg(&ui.footer_sep, &p.hairline);
            ui.brand_title.setTextColor(Some(&p.ink_primary));

            let current = ui.engine.last_analysis();
            if current.is_none() {
                let ready = if ui.engine.ai_config().is_ready() {
                    "พร้อมตรวจออฟไลน์และ AI"
                } else {
                    "พร้อมตรวจออฟไลน์"
                };
                ui.footer_file.setStringValue(&NSString::from_str(ready));
                let shortcut = ui.engine.shortcut_config().toggle_window.display_label();
                ui.footer_meta.setStringValue(&NSString::from_str(&format!(
                    "v{} · {shortcut}", env!("CARGO_PKG_VERSION")
                )));
            }
            let cur_fmt = current.as_ref().and_then(|a| a.format);
            let (badge_bg, badge_fg) = match cur_fmt {
                Some(
                    DocumentFormat::ExcelWorkbook
                    | DocumentFormat::CsvSpreadsheet
                    | DocumentFormat::AppleNumbers,
                ) => (&p.ok_soft, &p.ok_ink),
                Some(DocumentFormat::PdfDocument) => (&p.danger_soft, &p.danger),
                Some(DocumentFormat::PowerPointPptx) => (&p.warn_soft, &p.warning),
                Some(DocumentFormat::WordDocx | DocumentFormat::WordLegacyDoc) => {
                    (&p.accent_soft, &p.accent)
                }
                _ => (&p.seg_track, &p.ink_secondary),
            };
            set_layer_bg(&ui.format_badge, badge_bg);
            set_layer_radius(&ui.format_badge, 5.0);
            ui.format_badge.setTextColor(Some(badge_fg));

            let drop_bg = if ui.is_dark {
                rgb(0.09, 0.11, 0.16, 0.90)
            } else {
                rgb(0.96, 0.98, 1.0, 0.92)
            };
            set_layer_bg(&ui.drop_overlay, &drop_bg);
            set_layer_border(&ui.drop_overlay, &p.accent, 2.0);
            set_layer_radius(&ui.drop_overlay, 12.0);
            ui.drop_label.setTextColor(Some(&p.accent));

            // Header Toolbar Icons
            let pin_symbol = if ui.always_on_top {
                "pin.fill"
            } else {
                "pin.slash"
            };
            if let Some(img) = sf_symbol_sized(pin_symbol, "ปักหมุด", 13.0) {
                ui.pin_btn.setImage(Some(&img));
            }
            if ui.always_on_top {
                set_layer_bg(&ui.pin_btn, &p.accent_soft);
                set_layer_radius(&ui.pin_btn, 7.0);
                ui.pin_btn.setContentTintColor(Some(&p.accent));
                ui.pin_btn.setToolTip(Some(&NSString::from_str(
                    "ปักหมุดอยู่ด้านบนเสมอ (คลิกเพื่อยกเลิก)",
                )));
            } else {
                set_layer_bg(&ui.pin_btn, &NSColor::clearColor());
                ui.pin_btn.setContentTintColor(Some(&p.ink_secondary));
                ui.pin_btn.setToolTip(Some(&NSString::from_str(
                    "ไม่ได้ปักหมุด (คลิกเพื่อปักหมุดให้อยู่ด้านบน)",
                )));
            }

            ui.export_btn.setContentTintColor(Some(&p.ink_secondary));
            ui.clip_btn.setContentTintColor(Some(&p.ink_secondary));
            let theme_symbol = if ui.is_dark { "sun.max" } else { "moon" };
            if let Some(img) = sf_symbol_sized(theme_symbol, "สลับโหมดสี", 13.0) {
                ui.theme_btn.setImage(Some(&img));
            }
            ui.theme_btn.setContentTintColor(Some(&p.ink_secondary));
            ui.settings_btn.setContentTintColor(Some(&p.ink_secondary));
            ui.hide_btn.setContentTintColor(Some(&p.ink_secondary));

            // Universal Action Bar Buttons (Image Hugs Title tightly — ZERO awkward gap!)
            style_flat_button(
                &ui.detect_btn,
                "ตรวจเอกสารที่เปิด",
                13.0,
                true,
                &p.primary_bg,
                &p.primary_fg,
                None,
                9.0,
            );
            ui.detect_btn.setImageHugsTitle(true);
            ui.detect_btn.setContentTintColor(Some(&p.primary_fg));

            style_flat_button(
                &ui.pick_btn,
                "เปิดไฟล์",
                13.0,
                true,
                &p.card_bg,
                &p.ink_primary,
                Some(&p.card_border),
                9.0,
            );
            ui.pick_btn.setImageHugsTitle(true);
            ui.pick_btn.setContentTintColor(Some(&p.ink_secondary));

            set_layer_bg(&ui.refresh_btn, &p.card_bg);
            set_layer_border(&ui.refresh_btn, &p.card_border, 1.0);
            set_layer_radius(&ui.refresh_btn, 9.0);
            ui.refresh_btn.setContentTintColor(Some(&p.ink_secondary));

            // 3-Way Audit Mode Selector Bar (เลือกโหมดได้ทันทีเวลาตรวจ)
            set_layer_bg(&ui.mode_track, &p.seg_track);
            set_layer_radius(&ui.mode_track, 8.0);
            let cur_mode = ui.engine.master_profile().effective_audit_mode();
            let clear_bg = NSColor::clearColor();
            for (btn, mode) in [
                (&ui.mode_btn_master, AuditMode::AgencyMaster),
                (&ui.mode_btn_external, AuditMode::ExternalMajority),
                (&ui.mode_btn_general, AuditMode::General),
            ] {
                let active = cur_mode == mode;
                btn.setToolTip(Some(&NSString::from_str(mode.full_description())));
                style_flat_button(
                    btn, ui_design::mode_title(mode), 12.0, active,
                    if active { &p.card_bg } else { &clear_bg },
                    if active { &p.accent } else { &p.ink_secondary },
                    None, 7.0,
                );
            }

            set_layer_bg(&ui.seg_track, &clear_bg);
            let (c_count, s_count) = current
                .map(|a| (a.consistency.issue_count, a.grouped_spelling_issues().len()))
                .unwrap_or((0, 0));
            let l4_count = ui
                .engine
                .last_cross_report()
                .map(|r| r.issue_count)
                .unwrap_or(0);

            let tabs = ui_design::tab_titles(c_count, s_count, l4_count);
            let buttons = [
                &ui.seg_btn_consistency, &ui.seg_btn_spelling,
                &ui.seg_btn_crossdoc, &ui.seg_btn_freetext,
            ];
            for (idx, btn) in buttons.iter().enumerate() {
                let active = ui.active_tab == idx;
                style_flat_button(
                    btn, &tabs[idx], 12.5, active,
                    if active { &p.accent_soft } else { &clear_bg },
                    if active { &p.accent } else { &p.ink_secondary },
                    None, 8.0,
                );
            }
            ui.seg_btn_crossdoc.setToolTip(Some(&NSString::from_str("ตรวจข้อมูลข้ามเอกสารหลายฉบับ")));

            // Free-Text Container Styling
            style_card_layer(&ui.freetext_card, &p);
            ui.freetext_hint.setTextColor(Some(&p.ink_secondary));
            set_layer_bg(&ui.freetext_scroll, &p.window_bg);
            set_layer_border(&ui.freetext_scroll, &p.card_border, 1.0);
            set_layer_radius(&ui.freetext_scroll, 8.0);
            ui.freetext_view.setTextColor(Some(&p.ink_primary));
            ui.freetext_view
                .setInsertionPointColor(Some(&p.ink_primary));
            style_flat_button(
                &ui.freetext_paste_btn,
                "วางคลิปบอร์ด",
                11.5,
                true,
                &p.card_bg,
                &p.ink_primary,
                Some(&p.card_border),
                7.0,
            );
            style_flat_button(
                &ui.freetext_clear_btn,
                "ล้าง",
                11.5,
                false,
                &NSColor::clearColor(),
                &p.ink_secondary,
                None,
                7.0,
            );
            style_flat_button(
                &ui.freetext_run_btn,
                "ตรวจข้อความนี้",
                12.0,
                true,
                &p.primary_bg,
                &p.primary_fg,
                None,
                8.0,
            );

            ui.footer_file.setTextColor(Some(&p.ink_primary));
            ui.footer_meta.setTextColor(Some(&p.ink_muted));
        });
        self.style_and_layout_toast();
    }

    fn relayout_main_window(&self) {
        self.with_ui(|ui| {
            let bounds = ui.panel.contentView().map(|v| v.bounds()).unwrap_or(rect(
                0.0,
                0.0,
                PANEL_DEFAULT_W,
                PANEL_DEFAULT_H,
            ));
            let w = bounds.size.width.max(360.0);
            let h = bounds.size.height.max(520.0);

            ui.root_view.setFrame(rect(0.0, 0.0, w, h));

            ui.header_bar.setFrame(rect(0.0, 0.0, w, HEADER_H));
            ui.header_sep.setFrame(rect(0.0, HEADER_H - 1.0, w, 1.0));
            let stride = if w < 390.0 { 28.0 } else { 32.0 };
            for (i, btn) in [
                &ui.hide_btn, &ui.settings_btn, &ui.theme_btn, &ui.clip_btn,
                &ui.export_btn, &ui.pin_btn,
            ].iter().enumerate() {
                btn.setFrame(rect(w - 38.0 - stride * i as f64, 11.0, 28.0, 28.0));
            }
            position_format_badge(ui);

            // Universal Action Bar
            let ay = HEADER_H + 10.0;
            let right_icon_w = 36.0;
            let gap = 7.0;
            let avail = w - 28.0 - right_icon_w - gap * 2.0;
            let detect_w = (avail * 0.56).max(128.0);
            let pick_w = (avail - detect_w).max(96.0);
            ui.detect_btn.setFrame(rect(14.0, ay, detect_w, 36.0));
            ui.pick_btn
                .setFrame(rect(14.0 + detect_w + gap, ay, pick_w, 36.0));
            ui.refresh_btn
                .setFrame(rect(w - 14.0 - right_icon_w, ay, right_icon_w, 36.0));

            // 3-Way Audit Mode Bar (หน่วยงานเรา Master | ที่อื่น เสียงข้างมาก | ทั่วไป)
            let my = HEADER_H + ACTION_BAR_H + 8.0;
            let track_w = w - 28.0;
            ui.mode_track.setFrame(rect(14.0, my, track_w, 32.0));
            let m_inner = track_w - 10.0;
            let mw0 = (m_inner * 0.36).round();
            let mw1 = (m_inner * 0.36).round();
            let mw2 = m_inner - mw0 - mw1;
            ui.mode_btn_master.setFrame(rect(3.0, 3.0, mw0, 26.0));
            ui.mode_btn_external
                .setFrame(rect(5.0 + mw0, 3.0, mw1, 26.0));
            ui.mode_btn_general
                .setFrame(rect(7.0 + mw0 + mw1, 3.0, mw2, 26.0));

            // 4-Way Segmented Bar
            let sy = my + MODE_BAR_H;
            ui.seg_track.setFrame(rect(14.0, sy, track_w, 36.0));
            let inner_w = track_w - 12.0;
            let w0 = (inner_w * 0.30).round();
            let w1 = (inner_w * 0.23).round();
            let w2 = (inner_w * 0.25).round();
            let w3 = inner_w - w0 - w1 - w2;
            ui.seg_btn_consistency.setFrame(rect(3.0, 3.0, w0, 30.0));
            ui.seg_btn_spelling.setFrame(rect(5.0 + w0, 3.0, w1, 30.0));
            ui.seg_btn_crossdoc
                .setFrame(rect(7.0 + w0 + w1, 3.0, w2, 30.0));
            ui.seg_btn_freetext
                .setFrame(rect(9.0 + w0 + w1 + w2, 3.0, w3, 30.0));

            // Main Content Area (Toast floats cleanly above footer — zero wasted static bar!)
            let content_top = sy + SEG_BAR_H;
            let content_h = (h - content_top - FOOTER_H - 4.0).max(140.0);
            ui.scroll_view
                .setFrame(rect(0.0, content_top, w, content_h));
            ui.freetext_container
                .setFrame(rect(0.0, content_top, w, content_h));

            // Free-Text Card
            let card_w = w - 28.0;
            let card_h = (content_h - 14.0).max(120.0);
            ui.freetext_card.setFrame(rect(14.0, 4.0, card_w, card_h));
            ui.freetext_hint
                .setFrame(rect(14.0, 12.0, card_w - 28.0, 40.0));
            let editor_y = if card_w < 360.0 { 56.0 } else { 40.0 };
            let editor_h = (card_h - editor_y - 54.0).max(80.0);
            ui.freetext_scroll
                .setFrame(rect(12.0, editor_y, card_w - 24.0, editor_h));
            ui.freetext_view
                .setFrame(rect(0.0, 0.0, card_w - 24.0, editor_h));
            let btn_y = card_h - 42.0;
            ui.freetext_paste_btn.setFrame(rect(12.0, btn_y, 96.0, 30.0));
            ui.freetext_clear_btn
                .setFrame(rect(114.0, btn_y, 46.0, 30.0));
            ui.freetext_run_btn
                .setFrame(rect(card_w - 134.0, btn_y, 122.0, 30.0));

            // Drag & Drop Overlay
            ui.drop_overlay.setFrame(rect(
                12.0,
                HEADER_H + 8.0,
                w - 24.0,
                h - HEADER_H - FOOTER_H - 16.0,
            ));
            let ov_h = ui.drop_overlay.frame().size.height;
            ui.drop_label
                .setFrame(rect(16.0, (ov_h - 48.0) / 2.0, w - 56.0, 48.0));

            // Footer
            ui.footer_bar.setFrame(rect(0.0, h - FOOTER_H, w, FOOTER_H));
            ui.footer_sep.setFrame(rect(0.0, 0.0, w, 1.0));
            ui.footer_dot.setFrame(rect(14.0, 13.5, 7.0, 7.0));
            let meta_w = (w * 0.41).min(182.0);
            ui.footer_meta.setFrame(rect(w - 14.0 - meta_w, 9.0, meta_w, 17.0));
            ui.footer_file.setFrame(rect(28.0, 9.0, w - 50.0 - meta_w, 17.0));
        });
        self.style_and_layout_toast();
    }

    fn rebuild_cards(&self) {
        let mtm = MainThreadMarker::from(self);
        // ประหยัดพลังงานและ RAM: หากหน้าต่างถูกซ่อนอยู่ให้มาร์ก dirty ไว้และค่อยวาดเมื่อเปิดดู
        let is_visible = self
            .with_ui_mut(|ui| {
                let vis = ui.panel_visible_flag.load(Ordering::Relaxed);
                if !vis {
                    ui.dirty_cards = true;
                }
                vis
            })
            .unwrap_or(false);
        if !is_visible {
            return;
        }

        autoreleasepool(|_| {
            let Some((
                analysis,
                cross_entries,
                cross_report,
                ai_cfg,
                ai_summary,
                ai_running,
                audit_mode,
                master_org_name,
                active_tab,
                category_filter,
                visible_limit,
                is_dark,
                dict_size,
                content_w,
            )) = self.with_ui(|ui| {
                let prof = ui.engine.master_profile();
                (
                    ui.engine.last_analysis(),
                    ui.engine.cross_doc_entries(),
                    ui.engine.last_cross_report(),
                    ui.engine.ai_config(),
                    ui.engine.last_ai_summary(),
                    ui.is_ai_running.load(Ordering::Relaxed),
                    prof.effective_audit_mode(),
                    prof.official_organization.clone(),
                    ui.active_tab,
                    ui.category_filter,
                    ui.visible_card_limit.max(25),
                    ui.is_dark,
                    ui.engine.dictionary_size(),
                    ui.scroll_view.bounds().size.width.max(330.0),
                )
            }) else {
                return;
            };

            if active_tab == 3 {
                return;
            }

            let palette = Palette::for_mode(is_dark);
            let doc_view = FlippedView::new_with_frame(rect(0.0, 0.0, content_w, 100.0), mtm);
            let mut actions: Vec<UiAction> = Vec::new();
            let mut y: f64 = 4.0;
            let pad_x: f64 = 14.0;
            let card_w = (content_w - pad_x * 2.0).max(260.0);

            if active_tab == 2 {
                // === Tab 2: Layer 4 Cross-Document & Live Open-Apps Audit ===
                let hdr_card = self.build_cross_doc_header_card(
                    card_w,
                    &cross_entries,
                    cross_report.as_ref(),
                    &ai_cfg,
                    ai_running,
                    &palette,
                    &mut actions,
                    mtm,
                );
                let hh = hdr_card.frame().size.height;
                hdr_card.setFrameOrigin(NSPoint::new(pad_x, y));
                doc_view.addSubview(&hdr_card);
                y += hh + 10.0;

                if let Some(report) = cross_report {
                    if report.document_count >= 2 && report.issues.is_empty() {
                        let ok_card = build_empty_state_card(
                            card_w,
                            true,
                            "ไม่พบข้อมูลขัดแย้งข้ามเอกสาร",
                            &format!(
                                "ตรวจข้อมูลที่อ่านได้จากเอกสาร {} ฉบับแล้ว",
                                report.document_count
                            ),
                            &palette,
                            mtm,
                        );
                        let ch = ok_card.frame().size.height;
                        ok_card.setFrameOrigin(NSPoint::new(pad_x, y));
                        doc_view.addSubview(&ok_card);
                        y += ch + 16.0;
                    } else {
                        for issue in report.issues.iter().take(visible_limit) {
                            let card = self.build_consistency_card(
                                card_w,
                                issue,
                                Some(DocumentFormat::FreeText),
                                &palette,
                                &mut actions,
                                mtm,
                            );
                            let ch = card.frame().size.height;
                            card.setFrameOrigin(NSPoint::new(pad_x, y));
                            doc_view.addSubview(&card);
                            y += ch + 10.0;
                        }
                        if report.issues.len() > visible_limit {
                            let rem = report.issues.len() - visible_limit;
                            let tag = actions.len() as isize;
                            actions.push(UiAction::LoadMoreCards);
                            let more_btn = make_chip_button(
                                &format!("แสดงเพิ่มเติม (+25 รายการ · เหลืออีก {rem})"),
                                tag,
                                self.as_target(),
                                sel!(onCardAction:),
                                &palette.card_bg,
                                &palette.accent,
                                Some(&palette.card_border),
                                9.0,
                                mtm,
                            );
                            more_btn.setFrame(rect(pad_x, y, card_w, 30.0));
                            doc_view.addSubview(&more_btn);
                            y += 40.0;
                        }
                    }
                }
            } else if let Some(report) = analysis {
                let doc_format = report.format;
                {
                    // Both document result tabs can request an AI review.
                    let ai_bar = self.build_ai_assist_bar(
                        card_w,
                        &ai_cfg,
                        ai_summary.as_deref(),
                        ai_running,
                        audit_mode,
                        master_org_name.as_deref(),
                        &palette,
                        &mut actions,
                        mtm,
                    );
                    let ah = ai_bar.frame().size.height;
                    ai_bar.setFrameOrigin(NSPoint::new(pad_x, y));
                    doc_view.addSubview(&ai_bar);
                    y += ah + 8.0;

                }
                if active_tab == 0 {
                    // การ์ดสรุปสิ่งที่ต้องแก้ไข (Executive Fix Summary แบบกระชับ พร้อมปุ่มคัดลอกและกระโดดไปจุดแก้)
                    let fix_sum = report.build_fix_summary();
                    let sum_card = self.build_fix_summary_card(
                        card_w,
                        &fix_sum,
                        &report.file_name,
                        doc_format,
                        &palette,
                        &mut actions,
                        mtm,
                    );
                    let sh = sum_card.frame().size.height;
                    sum_card.setFrameOrigin(NSPoint::new(pad_x, y));
                    doc_view.addSubview(&sum_card);
                    y += sh + 10.0;

                    let issues = &report.consistency.issues;
                    if issues.is_empty() {
                        let clean_title = match audit_mode {
                            AuditMode::AgencyMaster => {
                                "ไม่พบข้อมูลขัดแย้งกับเกณฑ์หน่วยงาน"
                            }
                            AuditMode::ExternalMajority => {
                                "ไม่พบข้อมูลขัดแย้งในเอกสาร"
                            }
                            AuditMode::General => "ไม่พบความขัดแย้งของข้อมูลและตัวเลข",
                        };
                        let card = build_empty_state_card(
                            card_w,
                            true,
                            clean_title,
                            &format!(
                                "ตรวจครบ {} ({}) เรียบร้อยแล้ว",
                                report.file_name,
                                if report.summary_label.is_empty() {
                                    format!("{} ส่วน", report.block_count)
                                } else {
                                    report.summary_label.clone()
                                }
                            ),
                            &palette,
                            mtm,
                        );
                        let ch = card.frame().size.height;
                        card.setFrameOrigin(NSPoint::new(pad_x, y + 6.0));
                        doc_view.addSubview(&card);
                        y += ch + 18.0;
                    } else {
                        let mut cats: Vec<(IssueCategory, String)> = Vec::new();
                        for item in issues {
                            if !cats.iter().any(|(c, _)| *c == item.category) {
                                cats.push((item.category, item.badge_label.clone()));
                            }
                        }
                        if cats.len() > 1 {
                            let filter_bar = self.build_filter_bar(
                                card_w,
                                issues.len(),
                                &cats,
                                category_filter,
                                &palette,
                                &mut actions,
                                mtm,
                            );
                            let fh = filter_bar.frame().size.height;
                            filter_bar.setFrameOrigin(NSPoint::new(pad_x, y));
                            doc_view.addSubview(&filter_bar);
                            y += fh + 10.0;
                        }

                        let filtered: Vec<_> = issues
                            .iter()
                            .filter(|i| category_filter.map(|f| i.category == f).unwrap_or(true))
                            .collect();
                        for issue in filtered.iter().take(visible_limit) {
                            let card = self.build_consistency_card(
                                card_w,
                                issue,
                                doc_format,
                                &palette,
                                &mut actions,
                                mtm,
                            );
                            let ch = card.frame().size.height;
                            card.setFrameOrigin(NSPoint::new(pad_x, y));
                            doc_view.addSubview(&card);
                            y += ch + 10.0;
                        }
                        if filtered.len() > visible_limit {
                            let rem = filtered.len() - visible_limit;
                            let tag = actions.len() as isize;
                            actions.push(UiAction::LoadMoreCards);
                            let more_btn = make_chip_button(
                                &format!("แสดงเพิ่มเติม (+25 รายการ · เหลืออีก {rem})"),
                                tag,
                                self.as_target(),
                                sel!(onCardAction:),
                                &palette.card_bg,
                                &palette.accent,
                                Some(&palette.card_border),
                                9.0,
                                mtm,
                            );
                            more_btn.setFrame(rect(pad_x, y, card_w, 30.0));
                            doc_view.addSubview(&more_btn);
                            y += 40.0;
                        }
                    }
                } else {
                    let grouped = report.grouped_spelling_issues();
                    if grouped.is_empty() {
                        let card = build_empty_state_card(
                            card_w,
                            true,
                            "ไม่พบคำผิดในเอกสาร (Layer 1)",
                            &format!(
                                "ตรวจทานครบด้วยพจนานุกรมภาษาไทย {} คำ + พจนานุกรมหน่วยงานแล้ว",
                                format_int_commas(dict_size)
                            ),
                            &palette,
                            mtm,
                        );
                        let ch = card.frame().size.height;
                        card.setFrameOrigin(NSPoint::new(pad_x, y + 12.0));
                        doc_view.addSubview(&card);
                        y += ch + 24.0;
                    } else {
                        for grp in grouped.iter().take(visible_limit) {
                            let card = self.build_spelling_card(
                                card_w,
                                grp,
                                doc_format,
                                &palette,
                                &mut actions,
                                mtm,
                            );
                            let ch = card.frame().size.height;
                            card.setFrameOrigin(NSPoint::new(pad_x, y));
                            doc_view.addSubview(&card);
                            y += ch + 10.0;
                        }
                        if grouped.len() > visible_limit {
                            let rem = grouped.len() - visible_limit;
                            let tag = actions.len() as isize;
                            actions.push(UiAction::LoadMoreCards);
                            let more_btn = make_chip_button(
                                &format!("แสดงเพิ่มเติม (+25 คำ · เหลืออีก {rem})"),
                                tag,
                                self.as_target(),
                                sel!(onCardAction:),
                                &palette.card_bg,
                                &palette.accent,
                                Some(&palette.card_border),
                                9.0,
                                mtm,
                            );
                            more_btn.setFrame(rect(pad_x, y, card_w, 30.0));
                            doc_view.addSubview(&more_btn);
                            y += 40.0;
                        }
                    }
                }
            } else {
                let card = build_empty_state_card(
                    card_w,
                    false,
                    ui_design::EMPTY_TITLE,
                    ui_design::EMPTY_HINT,
                    &palette,
                    mtm,
                );
                let ch = card.frame().size.height;
                let start = make_blank_button(
                    self.as_target(), sel!(onSelectTabFreeText:),
                    rect((card_w - 148.0) / 2.0, ch, 148.0, 34.0), mtm,
                );
                style_flat_button(&start, "ตรวจข้อความ", 13.0, true, &palette.accent_soft,
                    &palette.accent, None, 9.0);
                if let Some(img) = sf_symbol_sized("text.alignleft", "ข้อความ", 12.0) {
                    start.setImage(Some(&img));
                    start.setImagePosition(NSCellImagePosition::ImageLeading);
                    start.setImageHugsTitle(true);
                    start.setContentTintColor(Some(&palette.accent));
                }
                card.addSubview(&start);
                card.setFrameSize(NSSize::new(card_w, ch + 60.0));
                let viewport = self.with_ui(|ui| ui.scroll_view.bounds().size.height).unwrap_or(0.0);
                y += ((viewport - ch - 80.0) * 0.28).max(0.0);
                card.setFrameOrigin(NSPoint::new(pad_x, y));
                doc_view.addSubview(&card);
                y += ch + 60.0;
            }

            let viewport_h = self.with_ui(|ui| ui.scroll_view.bounds().size.height)
                .unwrap_or(200.0);
            doc_view.setFrameSize(NSSize::new(content_w, (y + 12.0).max(viewport_h)));

            self.with_ui_mut(|ui| {
                ui.actions = actions;
                ui.scroll_view.setDocumentView(Some(&doc_view));
            });
        });
    }

    #[allow(clippy::too_many_arguments)]
    fn build_ai_assist_bar(
        &self,
        width: f64,
        ai_cfg: &AiConfig,
        ai_summary: Option<&str>,
        ai_running: bool,
        audit_mode: AuditMode,
        master_org_name: Option<&str>,
        palette: &Palette,
        actions: &mut Vec<UiAction>,
        mtm: MainThreadMarker,
    ) -> Retained<FlippedView> {
        let bar = FlippedView::new_with_frame(rect(0.0, 0.0, width, 40.0), mtm);
        bar.setWantsLayer(true);

        let ix = 12.0;
        let iw = width - 24.0;
        let mode_hint = match audit_mode {
            AuditMode::AgencyMaster => match master_org_name.map(str::trim).filter(|s| !s.is_empty()) {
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

        if ai_cfg.is_ready() {
            set_layer_bg(&bar, &palette.ai_soft);
            set_layer_border(&bar, &palette.ai_border, 1.0);
            set_layer_radius(&bar, 10.0);

            let btn_title = if ai_running {
                "กำลังตรวจด้วย AI..."
            } else {
                "ตรวจด้วย AI"
            };
            let run_tag = actions.len() as isize;
            actions.push(UiAction::RunAiSingleDoc);
            let run_btn = make_chip_button(
                btn_title,
                run_tag,
                self.as_target(),
                sel!(onCardAction:),
                &palette.primary_bg,
                &palette.primary_fg,
                None,
                7.0,
                mtm,
            );
            if let Some(img) = sf_symbol_sized("sparkles", "AI", 11.5) {
                run_btn.setImage(Some(&img));
                run_btn.setImagePosition(NSCellImagePosition::ImageLeading);
                run_btn.setImageHugsTitle(true);
                run_btn.setContentTintColor(Some(&palette.primary_fg));
                let f = run_btn.frame();
                run_btn.setFrameSize(NSSize::new(f.size.width + 18.0, 25.0));
            }
            let bw = run_btn.frame().size.width;
            run_btn.setFrameOrigin(NSPoint::new(width - 10.0 - bw, 8.0));
            bar.addSubview(&run_btn);

            let lbl_w = (width - bw - 30.0).max(80.0);
            let m_lbl = make_single_label(&mode_hint, 11.0, true, &palette.ai_ink, mtm);
            m_lbl.setFrame(rect(ix, 12.0, lbl_w, 16.0));
            bar.addSubview(&m_lbl);

            let mut total_h = 41.0;
            if let Some(sum) = ai_summary {
                let (s_lbl, sh) =
                    make_wrapping_label(sum, 11.0, false, &palette.ink_primary, iw, mtm);
                s_lbl.setFrame(rect(ix, 38.0, iw, sh));
                bar.addSubview(&s_lbl);
                total_h = 38.0 + sh + 10.0;
            }
            bar.setFrameSize(NSSize::new(width, total_h));
        } else {
            // โหมดออฟไลน์ Pure Rust ปกติ: แสดงสถานะโหมดที่เลือก + ปุ่มลัดเชื่อม AI
            set_layer_bg(&bar, &palette.card_bg);
            set_layer_border(&bar, &palette.card_border, 1.0);
            set_layer_radius(&bar, 10.0);

            let cfg_tag = actions.len() as isize;
            actions.push(UiAction::OpenAiSettings);
            let cfg_btn = make_text_link_button(
                "ตั้งค่า AI",
                cfg_tag,
                self.as_target(),
                sel!(onCardAction:),
                &palette.ai_ink,
                mtm,
            );
            let cw = cfg_btn.frame().size.width;
            cfg_btn.setFrameOrigin(NSPoint::new(width - 10.0 - cw, 7.0));
            bar.addSubview(&cfg_btn);

            let lbl_w = (width - cw - 30.0).max(80.0);
            let m_lbl = make_single_label(&mode_hint, 11.0, true, &palette.ink_secondary, mtm);
            m_lbl.setFrame(rect(ix, 10.0, lbl_w, 16.0));
            bar.addSubview(&m_lbl);
            bar.setFrameSize(NSSize::new(width, 36.0));
        }

        bar
    }

    #[allow(clippy::too_many_arguments)]
    fn build_cross_doc_header_card(
        &self,
        width: f64,
        entries: &[CrossDocEntry],
        report: Option<&crate::gov_rules::CrossDocumentReport>,
        ai_cfg: &AiConfig,
        ai_running: bool,
        palette: &Palette,
        actions: &mut Vec<UiAction>,
        mtm: MainThreadMarker,
    ) -> Retained<FlippedView> {
        let card = FlippedView::new_with_frame(rect(0.0, 0.0, width, 150.0), mtm);
        style_card_layer(&card, palette);

        let ix = 14.0;
        let iw = width - 28.0;
        let mut y = 12.0;

        let (title_lbl, th) = make_wrapping_label(
            "Layer 4: ตรวจข้ามเอกสารและลำดับเวลา (รองรับไฟล์ที่เปิดอยู่)",
            12.5,
            true,
            &palette.ink_primary,
            iw,
            mtm,
        );
        title_lbl.setFrame(rect(ix, y, iw, th));
        card.addSubview(&title_lbl);
        y += th + 4.0;

        let (sub_lbl, sh) = make_wrapping_label(
            "ดึงเอกสารที่เปิดดูอยู่ใน Word / Excel / PPT / PDF / Pages หรือเลือกไฟล์/โฟลเดอร์ เพื่อเทียบลำดับวันที่ วงเงิน รหัสงบ กลุ่มเป้าหมาย และชื่อโครงการ",
            11.0,
            false,
            &palette.ink_secondary,
            iw,
            mtm,
        );
        sub_lbl.setFrame(rect(ix, y, iw, sh));
        card.addSubview(&sub_lbl);
        y += sh + 10.0;

        // Row 1: ปุ่มดึงจากเอกสารที่กำลังเปิดอยู่จริง (1 คลิกดึงทุกไฟล์ที่เปิด | + เอกสารที่กำลังดู)
        let half_gap = 6.0;
        let btn_half_w = (iw - half_gap) / 2.0;

        let all_open_tag = actions.len() as isize;
        actions.push(UiAction::AddCrossDocAllOpenApps);
        let all_open_btn = make_blank_button(
            self.as_target(),
            sel!(onCardAction:),
            rect(ix, y, btn_half_w, 30.0),
            mtm,
        );
        all_open_btn.setTag(all_open_tag);
        style_flat_button(
            &all_open_btn,
            "ดึงทุกไฟล์ที่เปิดอยู่",
            11.5,
            true,
            &palette.primary_bg,
            &palette.primary_fg,
            None,
            8.0,
        );
        if let Some(img) = sf_symbol_sized("rectangle.stack", "ทุกไฟล์ที่เปิด", 11.5) {
            all_open_btn.setImage(Some(&img));
            all_open_btn.setImagePosition(NSCellImagePosition::ImageLeading);
            all_open_btn.setImageHugsTitle(true);
            all_open_btn.setContentTintColor(Some(&palette.primary_fg));
        }
        card.addSubview(&all_open_btn);

        let cur_app_tag = actions.len() as isize;
        actions.push(UiAction::AddCrossDocActiveApp);
        let cur_app_btn = make_blank_button(
            self.as_target(),
            sel!(onCardAction:),
            rect(ix + btn_half_w + half_gap, y, btn_half_w, 30.0),
            mtm,
        );
        cur_app_btn.setTag(cur_app_tag);
        style_flat_button(
            &cur_app_btn,
            "+ เอกสารที่กำลังดู",
            11.5,
            true,
            &palette.accent_soft,
            &palette.accent,
            Some(&palette.accent),
            8.0,
        );
        if let Some(img) = sf_symbol_sized("doc.badge.plus", "เอกสารที่กำลังดู", 11.5) {
            cur_app_btn.setImage(Some(&img));
            cur_app_btn.setImagePosition(NSCellImagePosition::ImageLeading);
            cur_app_btn.setImageHugsTitle(true);
            cur_app_btn.setContentTintColor(Some(&palette.accent));
        }
        card.addSubview(&cur_app_btn);
        y += 37.0;

        // Row 2: + ไฟล์ / โฟลเดอร์ | AI ข้ามไฟล์ (ถ้าเปิดใช้ AI) | ล้างชุด
        let mut rx = ix;
        let add_tag = actions.len() as isize;
        actions.push(UiAction::AddCrossDocFiles);
        let add_btn = make_chip_button(
            "+ ไฟล์ / โฟลเดอร์",
            add_tag,
            self.as_target(),
            sel!(onCardAction:),
            &palette.card_bg,
            &palette.ink_primary,
            Some(&palette.card_border),
            7.0,
            mtm,
        );
        let aw = add_btn.frame().size.width;
        add_btn.setFrameOrigin(NSPoint::new(rx, y));
        card.addSubview(&add_btn);
        rx += aw + 6.0;

        if entries.len() >= 2 && ai_cfg.is_ready() {
            let ai_tag = actions.len() as isize;
            actions.push(UiAction::RunAiCrossDoc);
            let ai_lbl = if ai_running {
                "กำลังตรวจ AI..."
            } else {
                "AI ข้ามไฟล์"
            };
            let ai_btn = make_chip_button(
                ai_lbl,
                ai_tag,
                self.as_target(),
                sel!(onCardAction:),
                &palette.primary_bg,
                &palette.primary_fg,
                None,
                7.0,
                mtm,
            );
            let aiw = ai_btn.frame().size.width;
            ai_btn.setFrameOrigin(NSPoint::new(rx, y));
            card.addSubview(&ai_btn);
            rx += aiw + 6.0;
        }

        if !entries.is_empty() {
            let clr_tag = actions.len() as isize;
            actions.push(UiAction::ClearCrossDocFiles);
            let clr_btn = make_text_link_button(
                "ล้างชุด",
                clr_tag,
                self.as_target(),
                sel!(onCardAction:),
                &palette.danger,
                mtm,
            );
            let cw = clr_btn.frame().size.width;
            clr_btn.setFrameOrigin(NSPoint::new((width - 14.0 - cw).max(rx), y + 1.0));
            card.addSubview(&clr_btn);
        }
        y += 32.0;

        // File & Live Open-Document List with Stage & Date
        if entries.is_empty() {
            let (emp, eh) = make_wrapping_label(
                "ยังไม่มีเอกสารในชุด — เปิด Word/Excel/PDF หลายไฟล์แล้วกด 'ดึงทุกไฟล์ที่เปิดอยู่' หรือลากไฟล์/โฟลเดอร์โครงการมาวางได้เลย",
                11.0,
                false,
                &palette.ink_muted,
                iw,
                mtm,
            );
            emp.setFrame(rect(ix, y, iw, eh));
            card.addSubview(&emp);
            y += eh + 10.0;
        } else {
            for (idx, entry) in entries.iter().enumerate() {
                let sep = NSView::initWithFrame(mtm.alloc::<NSView>(), rect(ix, y, iw, 1.0));
                set_layer_bg(&sep, &palette.hairline);
                card.addSubview(&sep);
                y += 7.0;

                let fname = entry.display_name();
                let badge = if entry.is_live() {
                    format!("LIVE {}", entry.source_badge())
                } else {
                    entry.source_badge().to_string()
                };
                let meta_str = report
                    .and_then(|r| r.profiles.get(idx))
                    .map(|prof| {
                        let st = prof
                            .stage
                            .map(|s| s.thai_label())
                            .unwrap_or("เอกสารทั่วไป");
                        let dt = prof
                            .primary_date
                            .as_ref()
                            .map(|d| d.3.as_str())
                            .unwrap_or("ไม่ระบุวันที่");
                        format!("[{badge}] {st} · {dt}")
                    })
                    .unwrap_or_else(|| format!("[{badge}]"));

                let text_w = iw - 44.0;
                let (fn_lbl, fh) = make_wrapping_label(
                    &format!("{}. {fname}", idx + 1),
                    11.5,
                    true,
                    &palette.ink_primary,
                    text_w,
                    mtm,
                );
                fn_lbl.setFrame(rect(ix, y, text_w, fh));
                card.addSubview(&fn_lbl);

                let (ml, mh) = make_wrapping_label(
                    &meta_str,
                    10.5,
                    false,
                    if entry.is_live() {
                        &palette.accent
                    } else {
                        &palette.ink_muted
                    },
                    text_w,
                    mtm,
                );
                ml.setFrame(rect(ix, y + fh + 2.0, text_w, mh));
                card.addSubview(&ml);
                let row_h = fh + mh + 2.0;

                let del_tag = actions.len() as isize;
                actions.push(UiAction::RemoveCrossDocFile { index: idx });
                let del_btn = make_text_link_button(
                    "ลบ",
                    del_tag,
                    self.as_target(),
                    sel!(onCardAction:),
                    &palette.danger,
                    mtm,
                );
                let dw = del_btn.frame().size.width;
                del_btn.setFrameOrigin(NSPoint::new(width - 14.0 - dw, y - 1.0));
                card.addSubview(&del_btn);

                y += row_h.max(22.0) + 6.0;
            }
        }

        card.setFrameSize(NSSize::new(width, y + 6.0));
        card
    }

    #[allow(clippy::too_many_arguments)]
    fn build_filter_bar(
        &self,
        width: f64,
        total: usize,
        cats: &[(IssueCategory, String)],
        active: Option<IssueCategory>,
        palette: &Palette,
        actions: &mut Vec<UiAction>,
        mtm: MainThreadMarker,
    ) -> Retained<FlippedView> {
        let wrap = FlippedView::new_with_frame(rect(0.0, 0.0, width, 24.0), mtm);
        let mut x = 0.0;
        let mut y = 0.0;
        let row_h = 24.0;

        let mut entries: Vec<(Option<IssueCategory>, String)> =
            vec![(None, format!("ทั้งหมด {total}"))];
        for (c, lbl) in cats {
            entries.push((Some(*c), lbl.clone()));
        }

        for (cat_opt, label) in entries {
            let tag = actions.len() as isize;
            actions.push(UiAction::FilterCategory { category: cat_opt });

            let is_active = active == cat_opt;
            let btn = make_chip_button(
                &label,
                tag,
                self.as_target(),
                sel!(onCardAction:),
                if is_active {
                    &palette.primary_bg
                } else {
                    &palette.card_bg
                },
                if is_active {
                    &palette.primary_fg
                } else {
                    &palette.ink_secondary
                },
                if is_active {
                    None
                } else {
                    Some(&palette.card_border)
                },
                12.0,
                mtm,
            );
            let bw = btn.frame().size.width;
            if x > 0.0 && x + bw > width {
                x = 0.0;
                y += row_h + 5.0;
            }
            btn.setFrameOrigin(NSPoint::new(x, y));
            wrap.addSubview(&btn);
            x += bw + 5.0;
        }

        wrap.setFrameSize(NSSize::new(width, y + row_h));
        wrap
    }

    #[allow(clippy::too_many_arguments)]
    fn build_fix_summary_card(
        &self,
        width: f64,
        summary: &ActionableFixSummary,
        file_name: &str,
        doc_format: Option<DocumentFormat>,
        palette: &Palette,
        actions: &mut Vec<UiAction>,
        mtm: MainThreadMarker,
    ) -> Retained<FlippedView> {
        let card = FlippedView::new_with_frame(rect(0.0, 0.0, width, 70.0), mtm);
        card.setWantsLayer(true);
        if summary.is_clean {
            set_layer_bg(&card, &palette.ok_soft);
            set_layer_border(&card, &palette.ok_border, 1.2);
        } else if summary.urgent_count > 0 {
            set_layer_bg(&card, &palette.card_bg);
            set_layer_border(&card, &palette.danger, 1.2);
        } else {
            style_card_layer(&card, palette);
        }
        set_layer_radius(&card, 12.0);

        let ix = 13.0;
        let iw = width - 26.0;
        let mut y = 11.0;

        // ปุ่มมุมขวาบน: "ดูทั้งหมด" (เด้งป๊อปอัป) + "คัดลอกสรุป"
        let copy_tag = actions.len() as isize;
        actions.push(UiAction::Copy {
            text: summary.to_plain_checklist(file_name),
        });
        let copy_btn = make_chip_button(
            "คัดลอกสรุป",
            copy_tag,
            self.as_target(),
            sel!(onCardAction:),
            &palette.card_bg,
            &palette.ink_primary,
            Some(&palette.card_border),
            7.0,
            mtm,
        );
        let cbw = copy_btn.frame().size.width;
        copy_btn.setFrameOrigin(NSPoint::new(width - 13.0 - cbw, y - 1.0));
        card.addSubview(&copy_btn);

        let mut right_used_w = cbw;
        if !summary.is_clean {
            let pop_tag = actions.len() as isize;
            actions.push(UiAction::OpenSummaryPopup);
            let pop_btn = make_chip_button(
                "ดูทั้งหมด",
                pop_tag,
                self.as_target(),
                sel!(onCardAction:),
                &palette.accent_soft,
                &palette.accent,
                Some(&palette.accent),
                7.0,
                mtm,
            );
            let pbw = pop_btn.frame().size.width;
            pop_btn.setFrameOrigin(NSPoint::new(width - 13.0 - cbw - 6.0 - pbw, y - 1.0));
            card.addSubview(&pop_btn);
            right_used_w += 6.0 + pbw;
        }

        let title_w = (iw - right_used_w - 8.0).max(100.0);
        let title_lbl = make_single_label(
            "สรุปสิ่งที่ต้องแก้ไข",
            12.0,
            true,
            &palette.ink_primary,
            mtm,
        );
        title_lbl.setFrame(rect(ix, y, title_w, 16.0));
        card.addSubview(&title_lbl);
        y += 17.0;

        let hl_color = if summary.is_clean {
            &palette.ok_ink
        } else if summary.urgent_count > 0 {
            &palette.danger
        } else {
            &palette.ink_secondary
        };
        let (hl_lbl, hl_h) = make_wrapping_label(&summary.headline, 11.2, true, hl_color, title_w, mtm);
        hl_lbl.setFrame(rect(ix, y, title_w, hl_h));
        card.addSubview(&hl_lbl);
        y += hl_h + 7.0;

        // สำหรับไฟล์ PDF: เพิ่มปุ่ม "ไฮไลต์ทุกจุดผิดใน PDF" สร้างไฟล์สำเนา _ตรวจแล้ว.pdf ที่มีสีแดง/เหลือง+โน้ตครบทุกหน้า
        if doc_format == Some(DocumentFormat::PdfDocument) && !summary.is_clean {
            let hl_tag = actions.len() as isize;
            actions.push(UiAction::HighlightPdfCopy);
            let hl_btn = make_chip_button(
                "ไฮไลต์จุดผิดทั้งหมดลง PDF (เปิดดูใน Preview)",
                hl_tag,
                self.as_target(),
                sel!(onCardAction:),
                &palette.accent_soft,
                &palette.accent,
                Some(&palette.accent),
                8.0,
                mtm,
            );
            hl_btn.setFrame(rect(ix, y, iw, 26.0));
            card.addSubview(&hl_btn);
            y += 33.0;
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

        for item in summary.items.iter().take(6) {
            let sep = NSView::initWithFrame(mtm.alloc::<NSView>(), rect(ix, y, iw, 1.0));
            sep.setWantsLayer(true);
            set_layer_bg(&sep, &palette.hairline);
            card.addSubview(&sep);
            y += 6.0;

            let (tag_bg, tag_fg) = match item.priority {
                FixPriority::Urgent | FixPriority::Spelling => (&palette.danger_soft, &palette.danger),
                FixPriority::Warning => (&palette.warn_soft, &palette.warning),
                FixPriority::Info => (&palette.accent_soft, &palette.accent),
            };
            let badge_w = 46.0;
            let badge = NSView::initWithFrame(mtm.alloc::<NSView>(), rect(ix, y + 1.0, badge_w, 16.0));
            badge.setWantsLayer(true);
            set_layer_bg(&badge, tag_bg);
            set_layer_radius(&badge, 5.0);
            let b_lbl = make_single_label(&item.tag, 9.8, true, tag_fg, mtm);
            b_lbl.setAlignment(NSTextAlignment::Center);
            b_lbl.setFrame(rect(0.0, 1.0, badge_w, 14.0));
            badge.addSubview(&b_lbl);
            card.addSubview(&badge);

            let jump_w = if supports_jump && !item.jump_text.is_empty() {
                26.0
            } else {
                0.0
            };
            let line_w = (iw - badge_w - jump_w - 10.0).max(110.0);
            let text_line = if item.location_label.is_empty() {
                item.action_text.clone()
            } else {
                format!("{} ({})", item.action_text, item.location_label)
            };
            let (line_lbl, lh) =
                make_wrapping_label(&text_line, 11.0, false, &palette.ink_secondary, line_w, mtm);
            line_lbl.setFrame(rect(ix + badge_w + 6.0, y, line_w, lh));
            card.addSubview(&line_lbl);

            if supports_jump && !item.jump_text.is_empty() {
                let jtag = actions.len() as isize;
                actions.push(UiAction::Jump {
                    text: item.jump_text.clone(),
                    section: item.jump_section.clone(),
                    occurrence: item.jump_occurrence,
                    source_part: item.jump_source_part.clone(),
                    format: doc_format,
                });
                let jbtn = make_text_link_button(
                    "↗",
                    jtag,
                    self.as_target(),
                    sel!(onCardAction:),
                    &palette.accent,
                    mtm,
                );
                let jw = jbtn.frame().size.width;
                jbtn.setFrameOrigin(NSPoint::new(width - 12.0 - jw, y - 3.0));
                card.addSubview(&jbtn);
            }

            y += lh.max(18.0) + 5.0;
        }

        if summary.items.len() > 6 {
            let pop_tag = actions.len() as isize;
            actions.push(UiAction::OpenSummaryPopup);
            let more_btn = make_chip_button(
                &format!(
                    "ดูสรุปทั้งหมดครบทุกจุด (+{} รายการ) ↗",
                    summary.items.len() - 6
                ),
                pop_tag,
                self.as_target(),
                sel!(onCardAction:),
                &palette.seg_track,
                &palette.accent,
                Some(&palette.card_border),
                8.0,
                mtm,
            );
            more_btn.setFrame(rect(ix, y + 3.0, iw, 26.0));
            card.addSubview(&more_btn);
            y += 33.0;
        }

        card.setFrameSize(NSSize::new(width, y + 6.0));
        card
    }

    fn build_consistency_card(
        &self,
        width: f64,
        issue: &crate::consistency::ConsistencyIssue,
        doc_format: Option<DocumentFormat>,
        palette: &Palette,
        actions: &mut Vec<UiAction>,
        mtm: MainThreadMarker,
    ) -> Retained<FlippedView> {
        let card = FlippedView::new_with_frame(rect(0.0, 0.0, width, 120.0), mtm);
        style_card_layer(&card, palette);
        if issue.category == IssueCategory::AiReview {
            set_layer_border(&card, &palette.ai_border, 1.25);
        }

        let ix = 14.0;
        let iw = width - 28.0;
        let mut y = 13.0;

        // 1. Quiet Meta Row (Layer + Category / AI Review)
        let dot = NSView::initWithFrame(mtm.alloc::<NSView>(), rect(ix, y + 4.5, 6.0, 6.0));
        dot.setWantsLayer(true);
        let dot_color = if issue.category == IssueCategory::AiReview {
            &palette.ai_ink
        } else {
            match issue.severity {
                Severity::Error => &palette.danger,
                Severity::Warning => &palette.warning,
                Severity::Info => &palette.accent,
            }
        };
        set_layer_bg(&dot, dot_color);
        set_layer_radius(&dot, 3.0);
        card.addSubview(&dot);

        let layer_prefix = if issue.category == IssueCategory::AiReview {
            format!("✨ {}", issue.badge_label)
        } else if issue.badge_label.starts_with('L') {
            issue.badge_label.clone()
        } else {
            format!("L{} · {}", issue.category.audit_layer(), issue.badge_label)
        };
        let cat_color = if issue.category == IssueCategory::AiReview {
            &palette.ai_ink
        } else {
            &palette.ink_secondary
        };
        let cat_lbl = make_single_label(&layer_prefix, 11.0, true, cat_color, mtm);
        cat_lbl.setFrame(rect(ix + 11.0, y, iw - 82.0, 16.0));
        card.addSubview(&cat_lbl);

        if let Some(sim) = issue.similarity_score {
            let pct_str = format!("คล้าย {}%", (sim * 100.0).round() as u32);
            let sim_lbl = make_single_label(&pct_str, 10.5, false, &palette.ink_muted, mtm);
            sim_lbl.setAlignment(NSTextAlignment::Right);
            sim_lbl.setFrame(rect(width - 86.0, y, 72.0, 16.0));
            card.addSubview(&sim_lbl);
        }
        y += 20.0;

        // 2. Title + Description
        let (title_lbl, th) =
            make_wrapping_label(&issue.title, 13.0, true, &palette.ink_primary, iw, mtm);
        title_lbl.setFrame(rect(ix, y, iw, th));
        card.addSubview(&title_lbl);
        y += th + 4.0;

        let (desc_lbl, dh) =
            make_wrapping_label(&issue.message, 11.5, false, &palette.ink_secondary, iw, mtm);
        desc_lbl.setFrame(rect(ix, y, iw, dh));
        card.addSubview(&desc_lbl);
        y += dh + 9.0;

        let can_live_replace = matches!(
            doc_format,
            None | Some(
                DocumentFormat::WordDocx
                    | DocumentFormat::WordLegacyDoc
                    | DocumentFormat::ExcelWorkbook
            )
        );
        let replace_btn_label = if doc_format == Some(DocumentFormat::ExcelWorkbook) {
            "แก้ใน Excel"
        } else {
            "แก้ใน Word"
        };

        // 3. Soft Emerald Fix Strip
        if let Some(expected) = &issue.expected {
            let fix_box = FlippedView::new_with_frame(rect(ix, y, iw, 34.0), mtm);
            fix_box.setWantsLayer(true);
            set_layer_bg(&fix_box, &palette.ok_soft);
            set_layer_radius(&fix_box, 8.0);

            let fix_str = format!("ควรเป็น: {expected}");
            let (fix_lbl, fh) =
                make_wrapping_label(&fix_str, 11.5, true, &palette.ok_ink, iw - 18.0, mtm);
            fix_lbl.setFrame(rect(9.0, 7.0, iw - 18.0, fh));
            fix_box.addSubview(&fix_lbl);

            let mut bx = 9.0;
            let by = fh + 11.0;

            if can_live_replace {
                if let Some(target) = &issue.replace_target {
                    let first_occ = issue.occurrences.first();
                    let sec_hint = first_occ
                        .map(|o| section_key(o.section_type).to_string())
                        .unwrap_or_default();
                    let occ_idx = first_occ.map(|o| o.occurrence_index).unwrap_or(1);
                    let src_part = first_occ
                        .map(|o| o.source_part.clone())
                        .unwrap_or_default();

                    let tag = actions.len() as isize;
                    actions.push(UiAction::Replace {
                        find: target.clone(),
                        replace_with: expected.clone(),
                        section: sec_hint,
                        occurrence: occ_idx,
                        source_part: src_part,
                        format: doc_format,
                    });
                    let fix_btn = make_chip_button(
                        replace_btn_label,
                        tag,
                        self.as_target(),
                        sel!(onCardAction:),
                        &palette.ok_ink,
                        &rgb(1.0, 1.0, 1.0, 1.0),
                        None,
                        6.0,
                        mtm,
                    );
                    let bw = fix_btn.frame().size.width;
                    fix_btn.setFrameOrigin(NSPoint::new(bx, by));
                    fix_box.addSubview(&fix_btn);
                    bx += bw + 6.0;
                }
            }

            let copy_tag = actions.len() as isize;
            actions.push(UiAction::Copy {
                text: expected.clone(),
            });
            let copy_btn = make_text_link_button(
                "คัดลอก",
                copy_tag,
                self.as_target(),
                sel!(onCardAction:),
                &palette.ok_ink,
                mtm,
            );
            copy_btn.setFrameOrigin(NSPoint::new(bx, by + 1.0));
            fix_box.addSubview(&copy_btn);

            let box_h = by + 30.0;
            fix_box.setFrameSize(NSSize::new(iw, box_h));
            card.addSubview(&fix_box);
            y += box_h + 9.0;
        }

        // 4. Clean Hairline-Separated Occurrences (รองรับ Word / Excel / PowerPoint / PDF!)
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
        let jump_label = match doc_format {
            Some(DocumentFormat::ExcelWorkbook) => "ไปที่เซลล์ ↗",
            Some(DocumentFormat::PowerPointPptx) => "ไปที่สไลด์ ↗",
            Some(DocumentFormat::PdfDocument) => "ไปที่หน้านี้ ↗",
            _ => "ไปที่จุดนี้ ↗",
        };

        for occ in issue.occurrences.iter().take(4) {
            let sep = NSView::initWithFrame(mtm.alloc::<NSView>(), rect(ix, y, iw, 1.0));
            sep.setWantsLayer(true);
            set_layer_bg(&sep, &palette.hairline);
            card.addSubview(&sep);
            y += 8.0;

            let jump_w = 84.0;
            let text_w = (iw - jump_w - 6.0).max(120.0);

            let loc = human_location_label(occ.section_type, occ.block_index, &occ.source_part);
            let header_text = format!("{loc} · {}", occ.matched_value);
            let (hdr_lbl, hh) =
                make_wrapping_label(&header_text, 11.5, true, &palette.ink_primary, text_w, mtm);
            hdr_lbl.setFrame(rect(ix, y, text_w, hh));
            card.addSubview(&hdr_lbl);

            let (snip_lbl, sh) = make_wrapping_label(
                &occ.context_snippet,
                11.0,
                false,
                &palette.ink_muted,
                text_w,
                mtm,
            );
            snip_lbl.setFrame(rect(ix, y + hh + 2.0, text_w, sh));
            card.addSubview(&snip_lbl);

            if supports_jump {
                let tag = actions.len() as isize;
                actions.push(UiAction::Jump {
                    text: occ.original_text.clone(),
                    section: section_key(occ.section_type).to_string(),
                    occurrence: occ.occurrence_index,
                    source_part: occ.source_part.clone(),
                    format: doc_format,
                });
                let jump_btn = make_text_link_button(
                    jump_label,
                    tag,
                    self.as_target(),
                    sel!(onCardAction:),
                    &palette.accent,
                    mtm,
                );
                let jw = jump_btn.frame().size.width;
                jump_btn.setFrameOrigin(NSPoint::new(width - 14.0 - jw, y - 2.0));
                card.addSubview(&jump_btn);
            } else {
                let tag = actions.len() as isize;
                actions.push(UiAction::Copy {
                    text: occ.original_text.clone(),
                });
                let copy_btn = make_text_link_button(
                    "คัดลอก",
                    tag,
                    self.as_target(),
                    sel!(onCardAction:),
                    &palette.accent,
                    mtm,
                );
                let cw = copy_btn.frame().size.width;
                copy_btn.setFrameOrigin(NSPoint::new(width - 14.0 - cw, y - 2.0));
                card.addSubview(&copy_btn);
            }

            let row_h = (hh + sh + 4.0).max(24.0);
            y += row_h + 7.0;
        }

        if issue.occurrences.len() > 4 {
            let more_occ = make_single_label(
                &format!("+ อีก {} ตำแหน่งในเอกสาร", issue.occurrences.len() - 4),
                10.5,
                false,
                &palette.ink_muted,
                mtm,
            );
            more_occ.setFrame(rect(ix, y, iw, 15.0));
            card.addSubview(&more_occ);
            y += 18.0;
        }

        card.setFrameSize(NSSize::new(width, y + 6.0));
        card
    }

    fn build_spelling_card(
        &self,
        width: f64,
        group: &GroupedSpellingIssue<'_>,
        doc_format: Option<DocumentFormat>,
        palette: &Palette,
        actions: &mut Vec<UiAction>,
        mtm: MainThreadMarker,
    ) -> Retained<FlippedView> {
        let issue = group.primary;
        let card = FlippedView::new_with_frame(rect(0.0, 0.0, width, 120.0), mtm);
        style_card_layer(&card, palette);
        if issue.kind == SpellErrorKind::AiSpelling {
            set_layer_border(&card, &palette.ai_border, 1.2);
        }

        let ix = 14.0;
        let iw = width - 28.0;
        let mut y = 13.0;

        let dot = NSView::initWithFrame(mtm.alloc::<NSView>(), rect(ix, y + 4.5, 6.0, 6.0));
        dot.setWantsLayer(true);
        let dot_color = match issue.kind {
            SpellErrorKind::UnknownWord => &palette.warning,
            SpellErrorKind::AiSpelling => &palette.ai_ink,
            _ => &palette.danger,
        };
        set_layer_bg(&dot, dot_color);
        set_layer_radius(&dot, 3.0);
        card.addSubview(&dot);

        let kind_str = match issue.kind {
            SpellErrorKind::UnicodeAnomaly => "L1 · สระ/วรรณยุกต์ผิดลำดับ",
            SpellErrorKind::CommonTypo => "L1 · คำที่มักเขียนผิด",
            SpellErrorKind::RoyalName => "L1 · ตรวจพระนาม",
            SpellErrorKind::OfficialTerm => "L1 · ศัพท์เฉพาะ",
            SpellErrorKind::Month => "L1 · ตรวจชื่อเดือน",
            SpellErrorKind::UnknownWord => "L1 · คำที่อาจพิมพ์ตก/เพี้ยน",
            SpellErrorKind::AiSpelling => "AI · คำสะกดผิด/ตกหล่น",
        };
        let kind_color = if issue.kind == SpellErrorKind::AiSpelling {
            &palette.ai_ink
        } else {
            &palette.ink_secondary
        };
        let kind_lbl = make_single_label(kind_str, 11.0, true, kind_color, mtm);
        kind_lbl.setFrame(rect(ix + 11.0, y, iw - 140.0, 16.0));
        card.addSubview(&kind_lbl);

        let base_loc =
            human_location_label(issue.section_type, issue.block_index, &issue.source_part);
        let loc_str = if group.all_occurrences.len() > 1 {
            format!("{base_loc} · {} จุด", group.all_occurrences.len())
        } else {
            base_loc
        };
        let loc_lbl = make_single_label(&loc_str, 10.5, false, &palette.ink_muted, mtm);
        loc_lbl.setAlignment(NSTextAlignment::Right);
        loc_lbl.setFrame(rect(width - 148.0, y, 134.0, 16.0));
        card.addSubview(&loc_lbl);
        y += 20.0;

        // Measure the actual Thai glyphs. Wrap long corrections below the source.
        let (word_lbl, wh) = make_wrapping_label(&issue.word, 16.0, true, &palette.danger, iw, mtm);
        let original_w = word_lbl.sizeThatFits(NSSize::new(iw, 1000.0)).width.ceil().min(iw);
        word_lbl.setFrame(rect(ix, y, original_w, wh));
        card.addSubview(&word_lbl);
        let mut row_h = wh;
        if let Some(first) = issue.suggestions.first() {
            let (fix_lbl, fh) = make_wrapping_label(first, 16.0, true, &palette.ok_ink, iw - 28.0, mtm);
            let fix_w = fix_lbl.sizeThatFits(NSSize::new(iw - 28.0, 1000.0)).width.ceil();
            let inline = original_w + 28.0 + fix_w <= iw;
            let ax = if inline { original_w } else { 0.0 };
            let ay = if inline { y } else { y + wh + 2.0 };
            let arrow = make_single_label("→", 15.0, false, &palette.ink_muted, mtm);
            arrow.setAlignment(NSTextAlignment::Center);
            arrow.setFrame(rect(ix + ax, ay + 1.0, 28.0, 21.0));
            card.addSubview(&arrow);
            fix_lbl.setFrame(rect(ix + ax + 28.0, ay, iw - ax - 28.0, fh));
            card.addSubview(&fix_lbl);
            row_h = wh.max(ay - y + fh);
        }
        y += row_h + 7.0;

        let (quote_lbl, qh) = make_wrapping_label(
            &issue.context_snippet,
            13.0,
            false,
            &palette.ink_secondary,
            iw - 10.0,
            mtm,
        );
        let quote_bar = NSView::initWithFrame(mtm.alloc::<NSView>(), rect(ix, y + 1.0, 2.0, qh));
        quote_bar.setWantsLayer(true);
        set_layer_bg(&quote_bar, &palette.border_strong);
        card.addSubview(&quote_bar);
        quote_lbl.setFrame(rect(ix + 9.0, y, iw - 10.0, qh));
        card.addSubview(&quote_lbl);
        y += qh + 10.0;

        if matches!(issue.kind, SpellErrorKind::AiSpelling | SpellErrorKind::RoyalName
            | SpellErrorKind::OfficialTerm | SpellErrorKind::Month) && !issue.reason.trim().is_empty() {
            let (reason, rh) = make_wrapping_label(
                &issue.reason, 12.0, false, &palette.ai_ink, iw, mtm,
            );
            reason.setFrame(rect(ix, y, iw, rh));
            card.addSubview(&reason);
            y += rh + 9.0;
        }

        let can_live_replace = matches!(
            doc_format,
            None | Some(
                DocumentFormat::WordDocx
                    | DocumentFormat::WordLegacyDoc
                    | DocumentFormat::ExcelWorkbook
            )
        );

        if !issue.suggestions.is_empty() {
            let mut sx = ix;
            for (idx, sug) in issue.suggestions.iter().enumerate() {
                let tag = actions.len() as isize;
                if can_live_replace {
                    actions.push(UiAction::Replace {
                        find: issue.word.clone(),
                        replace_with: sug.clone(),
                        section: section_key(issue.section_type).to_string(),
                        occurrence: issue.occurrence_index,
                        source_part: issue.source_part.clone(),
                        format: doc_format,
                    });
                } else {
                    actions.push(UiAction::Copy { text: sug.clone() });
                }
                let pill_label = if idx == 0 {
                    if can_live_replace { "แก้คำนี้".to_string() } else { "คัดลอกคำแนะนำ".to_string() }
                } else if can_live_replace {
                    format!("แก้เป็น \"{sug}\"")
                } else {
                    format!("คัดลอก \"{sug}\"")
                };
                let btn = make_chip_button(
                    &pill_label,
                    tag,
                    self.as_target(),
                    sel!(onCardAction:),
                    &palette.ok_soft,
                    &palette.ok_ink,
                    Some(&palette.ok_border),
                    7.0,
                    mtm,
                );
                let bw = btn.frame().size.width.min(iw);
                btn.setFrameSize(NSSize::new(bw, 25.0));
                btn.setToolTip(Some(&NSString::from_str(sug)));
                if sx > ix && sx + bw > width - 14.0 {
                    sx = ix;
                    y += 28.0;
                }
                btn.setFrameOrigin(NSPoint::new(sx, y));
                card.addSubview(&btn);
                sx += bw + 6.0;
            }
            y += 32.0;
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
        // หากคำผิดนี้พบหลายจุด แสดงปุ่มลัดไปยังแต่ละหน้า/จุดอย่างกระชับ
        if supports_jump && group.all_occurrences.len() > 1 {
            let mut lx = ix;
            for occ in group.all_occurrences.iter().take(5) {
                let l = human_location_label(occ.section_type, occ.block_index, &occ.source_part);
                let ltag = actions.len() as isize;
                actions.push(UiAction::Jump {
                    text: occ.word.clone(),
                    section: section_key(occ.section_type).to_string(),
                    occurrence: occ.occurrence_index,
                    source_part: occ.source_part.clone(),
                    format: doc_format,
                });
                let lbtn = make_chip_button(
                    &format!("{l} ↗"),
                    ltag,
                    self.as_target(),
                    sel!(onCardAction:),
                    &palette.accent_soft,
                    &palette.accent,
                    None,
                    6.0,
                    mtm,
                );
                let bw = lbtn.frame().size.width;
                if lx > ix && lx + bw > width - 14.0 {
                    lx = ix;
                    y += 26.0;
                }
                lbtn.setFrameOrigin(NSPoint::new(lx, y));
                card.addSubview(&lbtn);
                lx += bw + 5.0;
            }
            y += 28.0;
        }

        let sep = NSView::initWithFrame(mtm.alloc::<NSView>(), rect(ix, y, iw, 1.0));
        sep.setWantsLayer(true);
        set_layer_bg(&sep, &palette.hairline);
        card.addSubview(&sep);
        y += 6.0;

        if supports_jump {
            let jump_label = match doc_format {
                Some(DocumentFormat::ExcelWorkbook) => "ไปที่เซลล์ ↗",
                Some(DocumentFormat::PowerPointPptx) => "ไปที่สไลด์ ↗",
                Some(DocumentFormat::PdfDocument) => "ไปที่หน้านี้ ↗",
                _ => "ไปที่จุดนี้ ↗",
            };
            let jump_tag = actions.len() as isize;
            actions.push(UiAction::Jump {
                text: issue.word.clone(),
                section: section_key(issue.section_type).to_string(),
                occurrence: issue.occurrence_index,
                source_part: issue.source_part.clone(),
                format: doc_format,
            });
            let jump_btn = make_text_link_button(
                jump_label,
                jump_tag,
                self.as_target(),
                sel!(onCardAction:),
                &palette.accent,
                mtm,
            );
            jump_btn.setFrameOrigin(NSPoint::new(ix - 4.0, y));
            card.addSubview(&jump_btn);
        }

        let add_tag = actions.len() as isize;
        actions.push(UiAction::AddCustomWord {
            word: issue.word.clone(),
        });
        let add_btn = make_text_link_button(
            "+ พจนานุกรม",
            add_tag,
            self.as_target(),
            sel!(onCardAction:),
            &palette.ink_secondary,
            mtm,
        );
        let aw = add_btn.frame().size.width;
        add_btn.setFrameOrigin(NSPoint::new(width - 14.0 - aw, y));
        card.addSubview(&add_btn);

        if can_live_replace || issue.suggestions.is_empty() {
            let copy_target = issue.suggestions.first().unwrap_or(&issue.word).clone();
            let copy_tag = actions.len() as isize;
            actions.push(UiAction::Copy { text: copy_target });
            let copy_btn = make_text_link_button(
                "คัดลอก", copy_tag, self.as_target(), sel!(onCardAction:),
                &palette.ink_secondary, mtm,
            );
            let cw = copy_btn.frame().size.width;
            copy_btn.setFrameOrigin(NSPoint::new(width - 14.0 - aw - 8.0 - cw, y));
            card.addSubview(&copy_btn);
        }

        card.setFrameSize(NSSize::new(width, y + 30.0));
        card
    }

    // ========================================================================
    // Settings Window (4 Tabs: หน่วยงาน & โหมด | บุคลากร | พจนานุกรม | AI API เสริม)
    // ========================================================================

    fn open_summary_popup(&self) {
        let mtm = MainThreadMarker::from(self);
        let need_create = self
            .with_ui(|ui| ui.summary_popup.is_none())
            .unwrap_or(false);
        if need_create {
            let widgets = self.create_summary_popup_panel(mtm);
            self.with_ui_mut(|ui| {
                ui.summary_popup = Some(widgets);
            });
            self.apply_theme_appearance();
        }
        self.with_ui_mut(|ui| {
            if let Some(sp) = &mut ui.summary_popup {
                sp.filter = None;
            }
        });
        self.rebuild_summary_popup();
        self.with_ui(|ui| {
            if let Some(sp) = &ui.summary_popup {
                sp.panel.center();
                sp.panel.makeKeyAndOrderFront(None);
                sp.panel.orderFrontRegardless();
            }
        });
    }

    fn create_summary_popup_panel(&self, mtm: MainThreadMarker) -> SummaryPopupWidgets {
        let w = 600.0;
        let h = 668.0;
        let is_dark = self.with_ui(|ui| ui.is_dark).unwrap_or(false);
        let p = Palette::for_mode(is_dark);

        let style = NSWindowStyleMask::Titled | NSWindowStyleMask::Closable;
        let panel = NSPanel::initWithContentRect_styleMask_backing_defer(
            mtm.alloc::<NSPanel>(),
            rect(0.0, 0.0, w, h),
            style,
            NSBackingStoreType::Buffered,
            false,
        );
        panel.setTitle(&NSString::from_str(
            "สรุปสิ่งที่ต้องแก้ไขทั้งหมด — DocChecker TH",
        ));
        panel.setHidesOnDeactivate(false);
        panel.setCanHide(false);
        panel.setFloatingPanel(true);
        panel.setLevel(NSFloatingWindowLevel + 1);

        let root = FlippedView::new_with_frame(rect(0.0, 0.0, w, h), mtm);
        set_layer_bg(&root, &p.window_bg);

        let pad = 18.0;
        let fw = w - pad * 2.0;

        let title_lbl =
            make_single_label("สรุปสิ่งที่ต้องแก้ไขทั้งหมด", 16.0, true, &p.ink_primary, mtm);
        title_lbl.setFrame(rect(pad, 14.0, fw, 22.0));
        root.addSubview(&title_lbl);

        let subtitle_lbl = make_single_label("", 11.5, false, &p.ink_secondary, mtm);
        subtitle_lbl.setFrame(rect(pad, 38.0, fw, 17.0));
        root.addSubview(&subtitle_lbl);

        // 4-Way Priority Filter Bar
        let filter_track = FlippedView::new_with_frame(rect(pad, 64.0, fw, 32.0), mtm);
        filter_track.setWantsLayer(true);
        set_layer_bg(&filter_track, &p.seg_track);
        set_layer_radius(&filter_track, 9.0);
        let bw = (fw - 12.0) / 4.0;
        let flt_all_btn = make_blank_button(
            self.as_target(),
            sel!(onSummaryFilterAll:),
            rect(3.0, 3.0, bw, 26.0),
            mtm,
        );
        let flt_urgent_btn = make_blank_button(
            self.as_target(),
            sel!(onSummaryFilterUrgent:),
            rect(5.0 + bw, 3.0, bw, 26.0),
            mtm,
        );
        let flt_spell_btn = make_blank_button(
            self.as_target(),
            sel!(onSummaryFilterSpell:),
            rect(7.0 + bw * 2.0, 3.0, bw, 26.0),
            mtm,
        );
        let flt_warn_btn = make_blank_button(
            self.as_target(),
            sel!(onSummaryFilterWarn:),
            rect(9.0 + bw * 3.0, 3.0, bw, 26.0),
            mtm,
        );
        filter_track.addSubview(&flt_all_btn);
        filter_track.addSubview(&flt_urgent_btn);
        filter_track.addSubview(&flt_spell_btn);
        filter_track.addSubview(&flt_warn_btn);
        root.addSubview(&filter_track);

        // Scrollable Full Checklist
        let scroll_top = 106.0;
        let bot_h = 54.0;
        let scroll_h = h - scroll_top - bot_h;
        let scroll_view = NSScrollView::initWithFrame(
            mtm.alloc::<NSScrollView>(),
            rect(0.0, scroll_top, w, scroll_h),
        );
        scroll_view.setHasVerticalScroller(true);
        scroll_view.setAutohidesScrollers(true);
        scroll_view.setDrawsBackground(false);
        scroll_view.contentView().setDrawsBackground(false);
        scroll_view.setBorderType(NSBorderType::NoBorder);
        root.addSubview(&scroll_view);

        // Bottom Bar
        let bot_sep = NSView::initWithFrame(mtm.alloc::<NSView>(), rect(0.0, h - bot_h, w, 1.0));
        bot_sep.setWantsLayer(true);
        set_layer_bg(&bot_sep, &p.hairline);
        root.addSubview(&bot_sep);

        let by = h - bot_h + 12.0;
        let pdf_hl_btn = make_blank_button(
            self.as_target(),
            sel!(onSummaryHighlightPdf:),
            rect(pad, by, 142.0, 30.0),
            mtm,
        );
        let copy_all_btn = make_blank_button(
            self.as_target(),
            sel!(onSummaryCopyAll:),
            rect(pad + 150.0, by, 134.0, 30.0),
            mtm,
        );
        let save_md_btn = make_blank_button(
            self.as_target(),
            sel!(onSaveReportMarkdown:),
            rect(pad + 292.0, by, 92.0, 30.0),
            mtm,
        );
        let close_btn = make_blank_button(
            self.as_target(),
            sel!(onCloseSummaryPopup:),
            rect(w - pad - 82.0, by, 82.0, 30.0),
            mtm,
        );
        root.addSubview(&pdf_hl_btn);
        root.addSubview(&copy_all_btn);
        root.addSubview(&save_md_btn);
        root.addSubview(&close_btn);

        panel.setContentView(Some(&root));

        SummaryPopupWidgets {
            panel,
            root,
            title_lbl,
            subtitle_lbl,
            filter_track,
            flt_all_btn,
            flt_urgent_btn,
            flt_spell_btn,
            flt_warn_btn,
            scroll_view,
            bot_sep,
            pdf_hl_btn,
            copy_all_btn,
            save_md_btn,
            close_btn,
            filter: None,
            actions: Vec::new(),
        }
    }

    fn rebuild_summary_popup(&self) {
        let mtm = MainThreadMarker::from(self);
        let Some((analysis, audit_mode, active_filter, is_dark, content_w)) = self
            .with_ui(|ui| {
                let sp = ui.summary_popup.as_ref()?;
                Some((
                    ui.engine.last_analysis(),
                    ui.engine.master_profile().effective_audit_mode(),
                    sp.filter,
                    ui.is_dark,
                    sp.scroll_view.bounds().size.width.max(540.0),
                ))
            })
            .flatten()
        else {
            return;
        };

        let p = Palette::for_mode(is_dark);
        let pad = 18.0;
        let row_w = content_w - pad * 2.0;

        let doc_view = FlippedView::new_with_frame(rect(0.0, 0.0, content_w, 120.0), mtm);
        let mut new_actions: Vec<UiAction> = Vec::new();
        let mut y = 6.0;

        let (sub_str, total_cnt, urgent_cnt, spell_cnt, warn_cnt, is_pdf) =
            if let Some(report) = analysis {
                let summary = report.build_fix_summary();
                let doc_format = report.format;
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
                    .filter(|item| match active_filter {
                        None => true,
                        Some(FixPriority::Warning) => {
                            matches!(item.priority, FixPriority::Warning | FixPriority::Info)
                        }
                        Some(pr) => item.priority == pr,
                    })
                    .collect();

                if filtered.is_empty() {
                    let empty = build_empty_state_card(
                        row_w,
                        true,
                        if summary.is_clean {
                            "เอกสารผ่านเกณฑ์เรียบร้อย — ไม่พบจุดต้องแก้ไข"
                        } else {
                            "ไม่มีรายการในหมวดนี้"
                        },
                        "สามารถสลับหมวดด้านบนเพื่อดูรายการทั้งหมดได้",
                        &p,
                        mtm,
                    );
                    let eh = empty.frame().size.height;
                    empty.setFrameOrigin(NSPoint::new(pad, y + 10.0));
                    doc_view.addSubview(&empty);
                    y += eh + 24.0;
                } else {
                    for (idx, item) in filtered.iter().enumerate() {
                        let card = FlippedView::new_with_frame(rect(pad, y, row_w, 46.0), mtm);
                        style_card_layer(&card, &p);

                        let ix = 12.0;
                        let iy = 10.0;

                        let num_lbl = make_single_label(
                            &format!("{}.", idx + 1),
                            11.0,
                            true,
                            &p.ink_muted,
                            mtm,
                        );
                        num_lbl.setFrame(rect(ix, iy + 1.0, 26.0, 16.0));
                        card.addSubview(&num_lbl);

                        let (tag_bg, tag_fg) = match item.priority {
                            FixPriority::Urgent | FixPriority::Spelling => {
                                (&p.danger_soft, &p.danger)
                            }
                            FixPriority::Warning => (&p.warn_soft, &p.warning),
                            FixPriority::Info => (&p.accent_soft, &p.accent),
                        };
                        let badge_w = 50.0;
                        let badge = NSView::initWithFrame(
                            mtm.alloc::<NSView>(),
                            rect(ix + 26.0, iy + 1.0, badge_w, 17.0),
                        );
                        badge.setWantsLayer(true);
                        set_layer_bg(&badge, tag_bg);
                        set_layer_radius(&badge, 5.0);
                        let b_lbl = make_single_label(&item.tag, 10.0, true, tag_fg, mtm);
                        b_lbl.setAlignment(NSTextAlignment::Center);
                        b_lbl.setFrame(rect(0.0, 1.5, badge_w, 14.0));
                        badge.addSubview(&b_lbl);
                        card.addSubview(&badge);

                        let mut right_w = 10.0;
                        if supports_jump && !item.jump_text.is_empty() {
                            let jtag = new_actions.len() as isize;
                            new_actions.push(UiAction::Jump {
                                text: item.jump_text.clone(),
                                section: item.jump_section.clone(),
                                occurrence: item.jump_occurrence,
                                source_part: item.jump_source_part.clone(),
                                format: doc_format,
                            });
                            let jbtn = make_chip_button(
                                "ไปที่จุดนี้ ↗",
                                jtag,
                                self.as_target(),
                                sel!(onSummaryRowAction:),
                                &p.accent_soft,
                                &p.accent,
                                None,
                                7.0,
                                mtm,
                            );
                            let jw = jbtn.frame().size.width;
                            jbtn.setFrameOrigin(NSPoint::new(row_w - 12.0 - jw, iy - 2.0));
                            card.addSubview(&jbtn);
                            right_w += jw + 10.0;
                        }

                        let text_x = ix + 26.0 + badge_w + 8.0;
                        let text_w = (row_w - text_x - right_w).max(160.0);
                        let (act_lbl, ah) = make_wrapping_label(
                            &item.action_text,
                            12.0,
                            false,
                            &p.ink_primary,
                            text_w,
                            mtm,
                        );
                        act_lbl.setFrame(rect(text_x, iy - 1.0, text_w, ah));
                        card.addSubview(&act_lbl);

                        let mut row_h = iy + ah + 10.0;
                        if !item.location_label.is_empty() {
                            let loc_lbl = make_single_label(
                                &item.location_label,
                                10.5,
                                false,
                                &p.ink_muted,
                                mtm,
                            );
                            loc_lbl.setFrame(rect(text_x, iy + ah + 2.0, text_w, 15.0));
                            card.addSubview(&loc_lbl);
                            row_h = iy + ah + 24.0;
                        }

                        card.setFrameSize(NSSize::new(row_w, row_h.max(44.0)));
                        doc_view.addSubview(&card);
                        y += row_h.max(44.0) + 7.0;
                    }
                }

                let sub = format!(
                    "{} · {} · {}",
                    report.file_name,
                    audit_mode.short_label(),
                    summary.headline
                );
                let warn_and_info = summary.warning_count + summary.info_count;
                (
                    sub,
                    summary.items.len(),
                    summary.urgent_count,
                    summary.spelling_unique_count,
                    warn_and_info,
                    doc_format == Some(DocumentFormat::PdfDocument) && !summary.is_clean,
                )
            } else {
                (
                    "ยังไม่ได้เลือกเอกสาร".to_string(),
                    0,
                    0,
                    0,
                    0,
                    false,
                )
            };

        let clear_bg = NSColor::clearColor();
        self.with_ui_mut(|ui| {
            if let Some(sp) = &mut ui.summary_popup {
                set_layer_bg(&sp.root, &p.window_bg);
                set_layer_bg(&sp.filter_track, &p.seg_track);
                set_layer_bg(&sp.bot_sep, &p.hairline);
                sp.title_lbl.setTextColor(Some(&p.ink_primary));
                sp.subtitle_lbl.setTextColor(Some(&p.ink_secondary));
                sp.subtitle_lbl
                    .setStringValue(&NSString::from_str(&sub_str));

                let flts = [
                    (&sp.flt_all_btn, format!("ทั้งหมด ({total_cnt})"), active_filter.is_none()),
                    (
                        &sp.flt_urgent_btn,
                        format!("ด่วน ({urgent_cnt})"),
                        active_filter == Some(FixPriority::Urgent),
                    ),
                    (
                        &sp.flt_spell_btn,
                        format!("คำผิด ({spell_cnt})"),
                        active_filter == Some(FixPriority::Spelling),
                    ),
                    (
                        &sp.flt_warn_btn,
                        format!("ควรตรวจ ({warn_cnt})"),
                        active_filter == Some(FixPriority::Warning),
                    ),
                ];
                for (btn, title, act) in flts {
                    style_flat_button(
                        btn,
                        &title,
                        11.0,
                        act,
                        if act { &p.card_bg } else { &clear_bg },
                        if act { &p.ink_primary } else { &p.ink_secondary },
                        if act { Some(&p.card_border) } else { None },
                        7.0,
                    );
                }

                sp.pdf_hl_btn.setHidden(!is_pdf);
                style_flat_button(
                    &sp.pdf_hl_btn,
                    "ไฮไลต์ลง PDF",
                    11.5,
                    true,
                    &p.accent_soft,
                    &p.accent,
                    Some(&p.accent),
                    8.0,
                );
                let by = sp.close_btn.frame().origin.y;
                if is_pdf {
                    sp.pdf_hl_btn.setFrame(rect(18.0, by, 126.0, 30.0));
                    sp.copy_all_btn.setFrame(rect(152.0, by, 134.0, 30.0));
                    sp.save_md_btn.setFrame(rect(294.0, by, 92.0, 30.0));
                } else {
                    sp.copy_all_btn.setFrame(rect(18.0, by, 134.0, 30.0));
                    sp.save_md_btn.setFrame(rect(160.0, by, 92.0, 30.0));
                }

                style_flat_button(
                    &sp.copy_all_btn,
                    "คัดลอกสรุปทั้งหมด",
                    11.5,
                    true,
                    &p.card_bg,
                    &p.ink_primary,
                    Some(&p.card_border),
                    8.0,
                );
                style_flat_button(
                    &sp.save_md_btn,
                    "บันทึก .md",
                    11.5,
                    false,
                    &p.card_bg,
                    &p.ink_secondary,
                    Some(&p.card_border),
                    8.0,
                );
                style_flat_button(
                    &sp.close_btn,
                    "ปิด",
                    12.0,
                    true,
                    &p.primary_bg,
                    &p.primary_fg,
                    None,
                    8.0,
                );

                let min_h = sp.scroll_view.bounds().size.height.max(200.0);
                doc_view.setFrameSize(NSSize::new(content_w, (y + 16.0).max(min_h)));
                sp.actions = new_actions;
                sp.scroll_view.setDocumentView(Some(&doc_view));
            }
        });
    }

    fn open_settings_window(&self, initial_tab: usize) {
        let mtm = MainThreadMarker::from(self);
        let needs_create = self.with_ui(|ui| ui.settings.is_none()).unwrap_or(false);
        if needs_create {
            let widgets = self.create_settings_panel(mtm);
            self.with_ui_mut(|ui| {
                ui.settings = Some(widgets);
            });
            self.apply_theme_appearance();
        }

        self.with_ui_mut(|ui| {
            let p = ui.engine.master_profile();
            let ai = ui.engine.ai_config();
            if let Some(s) = &mut ui.settings {
                s.audit_mode_state = p.effective_audit_mode();
                s.official_org.setStringValue(&NSString::from_str(
                    p.official_organization.as_deref().unwrap_or(""),
                ));
                s.agency_code.setStringValue(&NSString::from_str(
                    p.agency_code.as_deref().unwrap_or(""),
                ));
                s.deprecated_orgs.setStringValue(&NSString::from_str(
                    &p.deprecated_organizations.join(", "),
                ));
                s.agency_address.setStringValue(&NSString::from_str(
                    p.agency_address.as_deref().unwrap_or(""),
                ));
                s.fiscal_year.setStringValue(&NSString::from_str(
                    &p.current_fiscal_year
                        .map(|y| y.to_string())
                        .unwrap_or_default(),
                ));
                s.academic_year.setStringValue(&NSString::from_str(
                    &p.current_academic_year
                        .map(|y| y.to_string())
                        .unwrap_or_default(),
                ));
                s.semester.setStringValue(&NSString::from_str(
                    p.current_semester.as_deref().unwrap_or(""),
                ));
                let exec_str = p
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
                s.executives.setStringValue(&NSString::from_str(&exec_str));

                // Populate AI API tab fields
                s.ai_enabled_state = ai.enabled;
                s.ai_auto_state = ai.auto_run_after_local;
                s.ai_provider_state = ai.provider;
                s.ai_key_input.setStringValue(&NSString::from_str(&ai.api_key));
                s.ai_model_input
                    .setStringValue(&NSString::from_str(ai.effective_model()));
                s.ai_endpoint_input
                    .setStringValue(&NSString::from_str(ai.effective_endpoint()));
                s.ai_extra_input
                    .setStringValue(&NSString::from_str(&ai.extra_instructions));
                let status_txt = if ai.is_ready() {
                    format!(
                        "พร้อมใช้งาน: {} ({}) · กด 'ทดสอบการเชื่อมต่อ' เพื่อเช็กได้",
                        ai.provider.display_name(),
                        ai.effective_model()
                    )
                } else {
                    "กำลังใช้งานแบบออฟไลน์"
                        .to_string()
                };
                s.ai_test_status
                    .setStringValue(&NSString::from_str(&status_txt));

                let sc_cfg = ui.engine.shortcut_config();
                s.shortcut_state = sc_cfg.clone();
                for (i, action) in ShortcutAction::all().iter().enumerate() {
                    s.shortcut_rows[i]
                        .key_input
                        .setStringValue(&NSString::from_str(&sc_cfg.get(*action).key));
                }
                s.shortcut_status.setStringValue(&NSString::from_str(
                    "ปรับปุ่มลัดแล้วกด 'นำคีย์ลัดไปใช้ทันที' — ทำงานได้จากทุกแอป (Word/Excel/PDF) โดยไม่ต้องขอสิทธิ์เพิ่มเติม",
                ));

                s.panel.setHidesOnDeactivate(false);
                s.panel.setCanHide(false);
                s.panel.setLevel(NSFloatingWindowLevel + 1);
                s.panel.center();
                s.panel.makeKeyAndOrderFront(None);
                s.panel.orderFrontRegardless();
            }
        });
        self.update_settings_styles();
        self.switch_settings_tab(initial_tab.min(4));
        self.rebuild_settings_lists();
    }

    fn update_settings_styles(&self) {
        self.with_ui(|ui| {
            let p = Palette::for_mode(ui.is_dark);
            if let Some(s) = &ui.settings {
                set_layer_bg(&s.root, &p.window_bg);
                set_layer_bg(&s.tab_track, &p.seg_track);
                set_layer_bg(&s.div_org, &p.hairline);
                set_layer_bg(&s.div_staff, &p.hairline);
                set_layer_bg(&s.div_ai, &p.hairline);
                set_layer_bg(&s.bot_sep, &p.hairline);

                // Audit Mode Pills (Tab 0 — 3 โหมดชัดเจน)
                let selected_text = p.primary_fg.clone();
                let is_master = s.audit_mode_state == AuditMode::AgencyMaster;
                let is_ext = s.audit_mode_state == AuditMode::ExternalMajority;
                let is_gen = s.audit_mode_state == AuditMode::General;
                style_flat_button(
                    &s.mode_gov_btn,
                    "หน่วยงานของฉัน (Master)",
                    11.0,
                    is_master,
                    if is_master {
                        &p.primary_bg
                    } else {
                        &p.card_bg
                    },
                    if is_master {
                        &p.primary_fg
                    } else {
                        &p.ink_secondary
                    },
                    if is_master {
                        None
                    } else {
                        Some(&p.card_border)
                    },
                    8.0,
                );
                style_flat_button(
                    &s.mode_ext_btn,
                    "หน่วยงานอื่น (เสียงข้างมาก)",
                    11.0,
                    is_ext,
                    if is_ext { &p.primary_bg } else { &p.card_bg },
                    if is_ext { &selected_text } else { &p.ink_secondary },
                    if is_ext { None } else { Some(&p.card_border) },
                    8.0,
                );
                style_flat_button(
                    &s.mode_gen_btn,
                    "เอกสารทั่วไป (ธุรกิจ/Excel)",
                    11.0,
                    is_gen,
                    if is_gen {
                        &p.primary_bg
                    } else {
                        &p.card_bg
                    },
                    if is_gen {
                        &p.primary_fg
                    } else {
                        &p.ink_secondary
                    },
                    if is_gen {
                        None
                    } else {
                        Some(&p.card_border)
                    },
                    8.0,
                );

                // AI Tab Controls
                style_flat_button(
                    &s.ai_enable_btn,
                    if s.ai_enabled_state {
                        "เปิดใช้ AI ช่วยตรวจแล้ว"
                    } else {
                        "ปิด AI อยู่ · คลิกเพื่อเปิดใช้งาน"
                    },
                    12.0,
                    true,
                    if s.ai_enabled_state {
                        &p.primary_bg
                    } else {
                        &p.card_bg
                    },
                    if s.ai_enabled_state {
                        &selected_text
                    } else {
                        &p.ink_primary
                    },
                    if s.ai_enabled_state {
                        None
                    } else {
                        Some(&p.card_border)
                    },
                    8.0,
                );

                style_flat_button(
                    &s.ai_auto_btn,
                    if s.ai_auto_state {
                        "ตรวจด้วย AI อัตโนมัติหลังตรวจออฟไลน์"
                    } else {
                        "ตรวจด้วย AI เฉพาะเมื่อกดปุ่ม"
                    },
                    11.5,
                    s.ai_auto_state,
                    if s.ai_auto_state {
                        &p.ai_soft
                    } else {
                        &p.card_bg
                    },
                    if s.ai_auto_state {
                        &p.ai_ink
                    } else {
                        &p.ink_secondary
                    },
                    Some(if s.ai_auto_state {
                        &p.ai_border
                    } else {
                        &p.card_border
                    }),
                    8.0,
                );

                for preset in &s.ai_presets {
                    preset.setHidden(s.ai_provider_state != AiProvider::Gemini);
                    let text = preset.title().to_string();
                    style_flat_button(preset, &text, 11.5, true, &p.ai_soft, &p.ai_ink, Some(&p.ai_border), 7.0);
                }
                s.ai_model_input.setPlaceholderString(Some(&NSString::from_str(s.ai_provider_state.default_model())));
                s.ai_endpoint_input.setPlaceholderString(Some(&NSString::from_str(s.ai_provider_state.default_endpoint())));
                let prov_btns = [
                    (&s.ai_prov_gemini, AiProvider::Gemini, "Gemini"),
                    (&s.ai_prov_openai, AiProvider::OpenAi, "OpenAI"),
                    (&s.ai_prov_claude, AiProvider::Claude, "Claude"),
                    (
                        &s.ai_prov_custom,
                        AiProvider::CustomOpenAiCompatible,
                        "Custom / Ollama",
                    ),
                ];
                for (btn, prov, lbl) in prov_btns {
                    let active = s.ai_provider_state == prov;
                    style_flat_button(
                        btn,
                        lbl,
                        11.5,
                        active,
                        if active { &p.primary_bg } else { &p.card_bg },
                        if active {
                            &selected_text
                        } else {
                            &p.ink_secondary
                        },
                        if active { None } else { Some(&p.card_border) },
                        7.0,
                    );
                }

                style_flat_button(
                    &s.ai_test_btn,
                    "ทดสอบการเชื่อมต่อ API",
                    11.5,
                    true,
                    &p.accent_soft,
                    &p.accent,
                    Some(&p.accent),
                    8.0,
                );
                style_flat_button(
                    &s.ai_clear_key_btn,
                    "ล้าง Key (ใช้ออฟไลน์)",
                    11.5,
                    true,
                    &p.danger_soft,
                    &p.danger,
                    None,
                    8.0,
                );
                s.ai_test_status.setTextColor(Some(&p.ink_secondary));

                style_flat_button(
                    &s.add_rule_btn,
                    "+ เพิ่มหัวข้อ",
                    11.5,
                    true,
                    &p.primary_bg,
                    &p.primary_fg,
                    None,
                    7.0,
                );
                style_flat_button(
                    &s.add_staff_btn,
                    "+ เพิ่มบุคลากร",
                    11.5,
                    true,
                    &p.primary_bg,
                    &p.primary_fg,
                    None,
                    7.0,
                );
                style_flat_button(
                    &s.add_word_btn,
                    "+ เพิ่มคำ",
                    12.0,
                    true,
                    &p.primary_bg,
                    &p.primary_fg,
                    None,
                    7.0,
                );
                style_flat_button(
                    &s.cancel_btn,
                    "ปิด",
                    12.0,
                    true,
                    &p.card_bg,
                    &p.ink_primary,
                    Some(&p.card_border),
                    8.0,
                );
                style_flat_button(
                    &s.save_btn,
                    "บันทึกและตรวจใหม่",
                    12.0,
                    true,
                    &p.primary_bg,
                    &p.primary_fg,
                    None,
                    8.0,
                );

                // Shortcut Tab Controls
                for (i, action) in ShortcutAction::all().iter().enumerate() {
                    let spec = s.shortcut_state.get(*action);
                    let row = &s.shortcut_rows[i];
                    row.preview_label
                        .setStringValue(&NSString::from_str(&spec.display_label_macos()));
                    row.preview_label.setTextColor(Some(if spec.enabled {
                        &p.accent
                    } else {
                        &p.ink_muted
                    }));
                    style_flat_button(
                        &row.enable_btn,
                        if spec.enabled { "เปิดอยู่" } else { "ปิดอยู่" },
                        11.0,
                        spec.enabled,
                        if spec.enabled { &p.ok_soft } else { &p.card_bg },
                        if spec.enabled { &p.ok_ink } else { &p.ink_muted },
                        Some(if spec.enabled {
                            &p.ok_border
                        } else {
                            &p.card_border
                        }),
                        7.0,
                    );
                    let mod_btns = [
                        (&row.cmd_btn, "⌘", spec.meta),
                        (&row.opt_btn, "⌥", spec.alt),
                        (&row.ctrl_btn, "⌃", spec.ctrl),
                        (&row.shift_btn, "⇧", spec.shift),
                    ];
                    for (mb, lbl, on) in mod_btns {
                        style_flat_button(
                            mb,
                            lbl,
                            12.0,
                            on,
                            if on { &p.accent } else { &p.card_bg },
                            if on { &selected_text } else { &p.ink_secondary },
                            if on { None } else { Some(&p.card_border) },
                            6.5,
                        );
                    }
                }
                style_flat_button(
                    &s.shortcut_apply_btn,
                    "นำคีย์ลัดไปใช้ทันที",
                    11.5,
                    true,
                    &p.accent_soft,
                    &p.accent,
                    Some(&p.accent),
                    8.0,
                );
                style_flat_button(
                    &s.shortcut_reset_btn,
                    "คืนค่าเริ่มต้น",
                    11.5,
                    true,
                    &p.card_bg,
                    &p.ink_secondary,
                    Some(&p.card_border),
                    8.0,
                );
                s.shortcut_status.setTextColor(Some(&p.ink_secondary));
            }
        });
        let tab = self
            .with_ui(|ui| ui.settings.as_ref().map(|s| s.active_settings_tab))
            .flatten()
            .unwrap_or(0);
        self.switch_settings_tab(tab);
    }

    fn switch_settings_tab(&self, tab_idx: usize) {
        self.with_ui_mut(|ui| {
            let p = Palette::for_mode(ui.is_dark);
            let clear_bg = NSColor::clearColor();
            if let Some(s) = &mut ui.settings {
                s.active_settings_tab = tab_idx;
                s.org_container.setHidden(tab_idx != 0);
                s.staff_container.setHidden(tab_idx != 1);
                s.dict_container.setHidden(tab_idx != 2);
                s.ai_container.setHidden(tab_idx != 3);
                s.shortcut_container.setHidden(tab_idx != 4);

                set_layer_bg(&s.root, &p.window_bg);
                let btns = [
                    (&s.tab_org_btn, "หน่วยงาน"),
                    (&s.tab_staff_btn, "บุคลากร"),
                    (&s.tab_dict_btn, "พจนานุกรม"),
                    (&s.tab_ai_btn, "AI API"),
                    (&s.tab_shortcut_btn, "คีย์ลัด"),
                ];
                for (i, (b, title)) in btns.iter().enumerate() {
                    let active = i == tab_idx;
                    style_flat_button(
                        b,
                        title,
                        11.5,
                        active,
                        if active { &p.card_bg } else { &clear_bg },
                        if active {
                            if i == 3 {
                                &p.ai_ink
                            } else {
                                &p.ink_primary
                            }
                        } else {
                            &p.ink_secondary
                        },
                        if active { Some(&p.card_border) } else { None },
                        7.0,
                    );
                }
            }
        });
    }

    fn create_settings_panel(&self, mtm: MainThreadMarker) -> SettingsWidgets {
        let w = 616.0;
        let h = 736.0;
        let is_dark = self.with_ui(|ui| ui.is_dark).unwrap_or(false);
        let p = Palette::for_mode(is_dark);

        let style = NSWindowStyleMask::Titled | NSWindowStyleMask::Closable;
        let panel = NSPanel::initWithContentRect_styleMask_backing_defer(
            mtm.alloc::<NSPanel>(),
            rect(0.0, 0.0, w, h),
            style,
            NSBackingStoreType::Buffered,
            false,
        );
        panel.setTitle(&NSString::from_str(
            "ตั้งค่า DocChecker TH",
        ));
        panel.setHidesOnDeactivate(false);
        panel.setCanHide(false);
        panel.setFloatingPanel(true);
        panel.setLevel(NSFloatingWindowLevel + 1);

        let root = FlippedView::new_with_frame(rect(0.0, 0.0, w, h), mtm);
        set_layer_bg(&root, &p.window_bg);

        let pad = 18.0;
        let fw = w - pad * 2.0;

        // 5-Tab Bar
        let tab_track = FlippedView::new_with_frame(rect(pad, 14.0, fw, 34.0), mtm);
        set_layer_bg(&tab_track, &p.seg_track);
        set_layer_radius(&tab_track, 9.0);
        let t_w = (fw - 14.0) / 5.0;

        let tab_org_btn = make_blank_button(
            self.as_target(),
            sel!(onSettingsTabOrg:),
            rect(3.0, 3.0, t_w, 28.0),
            mtm,
        );
        let tab_staff_btn = make_blank_button(
            self.as_target(),
            sel!(onSettingsTabStaff:),
            rect(5.0 + t_w, 3.0, t_w, 28.0),
            mtm,
        );
        let tab_dict_btn = make_blank_button(
            self.as_target(),
            sel!(onSettingsTabDict:),
            rect(7.0 + t_w * 2.0, 3.0, t_w, 28.0),
            mtm,
        );
        let tab_ai_btn = make_blank_button(
            self.as_target(),
            sel!(onSettingsTabAi:),
            rect(9.0 + t_w * 3.0, 3.0, t_w, 28.0),
            mtm,
        );
        let tab_shortcut_btn = make_blank_button(
            self.as_target(),
            sel!(onSettingsTabShortcut:),
            rect(11.0 + t_w * 4.0, 3.0, t_w, 28.0),
            mtm,
        );
        tab_track.addSubview(&tab_org_btn);
        tab_track.addSubview(&tab_staff_btn);
        tab_track.addSubview(&tab_dict_btn);
        tab_track.addSubview(&tab_ai_btn);
        tab_track.addSubview(&tab_shortcut_btn);
        root.addSubview(&tab_track);

        // ====================================================================
        // Tab 0: โหมดตรวจ + ข้อมูลพื้นฐานหน่วยงาน & หัวข้อ Master อิสระ
        // ====================================================================
        let org_container = FlippedView::new_with_frame(rect(0.0, 56.0, w, h - 108.0), mtm);
        let mut y = 2.0;

        let mode_lbl = make_single_label(
            "โหมดการตรวจสอบเอกสาร (สลับใช้งานได้อิสระทั้งเอกสารราชการและเอกสารทั่วไป)",
            11.5,
            true,
            &NSColor::labelColor(),
            mtm,
        );
        mode_lbl.setFrame(rect(pad, y, fw, 17.0));
        org_container.addSubview(&mode_lbl);
        y += 20.0;

        let third_m = (fw - 12.0) / 3.0;
        let mode_gov_btn = make_blank_button(
            self.as_target(),
            sel!(onModeGov:),
            rect(pad, y, third_m, 28.0),
            mtm,
        );
        let mode_ext_btn = make_blank_button(
            self.as_target(),
            sel!(onModeExternal:),
            rect(pad + third_m + 6.0, y, third_m, 28.0),
            mtm,
        );
        let mode_gen_btn = make_blank_button(
            self.as_target(),
            sel!(onModeGeneral:),
            rect(pad + (third_m + 6.0) * 2.0, y, third_m, 28.0),
            mtm,
        );
        org_container.addSubview(&mode_gov_btn);
        org_container.addSubview(&mode_ext_btn);
        org_container.addSubview(&mode_gen_btn);
        y += 36.0;

        let sec1 = make_single_label(
            "ข้อมูลพื้นฐานหน่วยงาน (งานสารบรรณ & สกร.)",
            12.0,
            true,
            &NSColor::labelColor(),
            mtm,
        );
        sec1.setFrame(rect(pad, y, fw, 18.0));
        org_container.addSubview(&sec1);
        y += 21.0;

        let org_lbl = make_single_label(
            "ชื่อหน่วยงานที่ถูกต้อง",
            11.0,
            false,
            &NSColor::secondaryLabelColor(),
            mtm,
        );
        org_lbl.setFrame(rect(pad, y, fw, 15.0));
        org_container.addSubview(&org_lbl);
        y += 16.0;

        let official_org = make_input_field(
            "เช่น ศูนย์ส่งเสริมการเรียนรู้ระดับอำเภอเสนา",
            rect(pad, y, fw, 25.0),
            mtm,
        );
        org_container.addSubview(&official_org);
        y += 30.0;

        let code_w = 166.0;
        let dep_w = fw - code_w - 8.0;
        let code_lbl = make_single_label(
            "รหัส ศธ ประจำหน่วยงาน",
            11.0,
            false,
            &NSColor::secondaryLabelColor(),
            mtm,
        );
        code_lbl.setFrame(rect(pad, y, code_w, 15.0));
        org_container.addSubview(&code_lbl);
        let dep_lbl = make_single_label(
            "ชื่อเดิมที่เลิกใช้แล้ว (คั่นด้วย ,)",
            11.0,
            false,
            &NSColor::secondaryLabelColor(),
            mtm,
        );
        dep_lbl.setFrame(rect(pad + code_w + 8.0, y, dep_w, 15.0));
        org_container.addSubview(&dep_lbl);
        y += 16.0;

        let agency_code = make_input_field("เช่น ศธ 07063.15/", rect(pad, y, code_w, 25.0), mtm);
        let deprecated_orgs = make_input_field(
            "เช่น กศน.อำเภอเสนา, ศูนย์การศึกษานอกระบบฯ",
            rect(pad + code_w + 8.0, y, dep_w, 25.0),
            mtm,
        );
        org_container.addSubview(&agency_code);
        org_container.addSubview(&deprecated_orgs);
        y += 30.0;

        let addr_lbl = make_single_label(
            "ที่อยู่ / ช่องทางติดต่อหน่วยงาน",
            11.0,
            false,
            &NSColor::secondaryLabelColor(),
            mtm,
        );
        addr_lbl.setFrame(rect(pad, y, fw, 15.0));
        org_container.addSubview(&addr_lbl);
        y += 16.0;

        let agency_address = make_input_field(
            "เช่น ม. 2 ถนนกิตติขจร ต.สามกอ อ.เสนา จ.พระนครศรีอยุธยา 13110 โทร 0 35201 401",
            rect(pad, y, fw, 25.0),
            mtm,
        );
        org_container.addSubview(&agency_address);
        y += 30.0;

        let col3 = (fw - 16.0) / 3.0;
        let l1 = make_single_label(
            "ปีงบประมาณ (พ.ศ.)",
            11.0,
            false,
            &NSColor::secondaryLabelColor(),
            mtm,
        );
        l1.setFrame(rect(pad, y, col3, 15.0));
        org_container.addSubview(&l1);
        let l2 = make_single_label(
            "ปีการศึกษา (พ.ศ.)",
            11.0,
            false,
            &NSColor::secondaryLabelColor(),
            mtm,
        );
        l2.setFrame(rect(pad + col3 + 8.0, y, col3, 15.0));
        org_container.addSubview(&l2);
        let l3 = make_single_label(
            "ภาคเรียนปัจจุบัน",
            11.0,
            false,
            &NSColor::secondaryLabelColor(),
            mtm,
        );
        l3.setFrame(rect(pad + (col3 + 8.0) * 2.0, y, col3, 15.0));
        org_container.addSubview(&l3);
        y += 16.0;

        let fiscal_year = make_input_field("2569", rect(pad, y, col3, 25.0), mtm);
        let academic_year = make_input_field("2568", rect(pad + col3 + 8.0, y, col3, 25.0), mtm);
        let semester =
            make_input_field("2/2568", rect(pad + (col3 + 8.0) * 2.0, y, col3, 25.0), mtm);
        org_container.addSubview(&fiscal_year);
        org_container.addSubview(&academic_year);
        org_container.addSubview(&semester);
        y += 33.0;

        let div_org = NSView::initWithFrame(mtm.alloc::<NSView>(), rect(pad, y, fw, 1.0));
        set_layer_bg(&div_org, &p.hairline);
        org_container.addSubview(&div_org);
        y += 10.0;

        let sec2 = make_single_label(
            "หัวข้อ Master แบบอิสระ (เพิ่มหัวข้อและค่าตรวจสอบเองได้ไม่จำกัด)",
            12.0,
            true,
            &NSColor::labelColor(),
            mtm,
        );
        sec2.setFrame(rect(pad, y, fw, 18.0));
        org_container.addSubview(&sec2);
        y += 22.0;

        let topic_w = 180.0;
        let expected_w = fw - topic_w - 8.0;
        let rule_topic_input = make_input_field(
            "ชื่อหัวข้อ (เช่น รหัสงบประมาณ)",
            rect(pad, y, topic_w, 25.0),
            mtm,
        );
        let rule_expected_input = make_input_field(
            "เนื้อหา / ค่าที่ถูกต้อง",
            rect(pad + topic_w + 8.0, y, expected_w, 25.0),
            mtm,
        );
        org_container.addSubview(&rule_topic_input);
        org_container.addSubview(&rule_expected_input);
        y += 30.0;

        let add_rule_w = 112.0;
        let rule_forbidden_input = make_input_field(
            "คำเดิม / ค่าที่มักผิด (ถ้ามี คั่นด้วย ,)",
            rect(pad, y, fw - add_rule_w - 8.0, 25.0),
            mtm,
        );
        let add_rule_btn = make_blank_button(
            self.as_target(),
            sel!(onAddCustomRule:),
            rect(pad + fw - add_rule_w, y, add_rule_w, 25.0),
            mtm,
        );
        org_container.addSubview(&rule_forbidden_input);
        org_container.addSubview(&add_rule_btn);
        y += 32.0;

        let rules_scroll = NSScrollView::initWithFrame(
            mtm.alloc::<NSScrollView>(),
            rect(pad, y, fw, (h - 108.0 - y - 6.0).max(150.0)),
        );
        rules_scroll.setHasVerticalScroller(true);
        rules_scroll.setAutohidesScrollers(true);
        rules_scroll.setDrawsBackground(false);
        rules_scroll.contentView().setDrawsBackground(false);
        rules_scroll.setBorderType(NSBorderType::NoBorder);
        org_container.addSubview(&rules_scroll);
        root.addSubview(&org_container);

        // ====================================================================
        // Tab 1: ทำเนียบบุคลากร หัวหน้างาน และผู้บริหาร (เพิ่ม/ลบได้ไม่จำกัด!)
        // ====================================================================
        let staff_container = FlippedView::new_with_frame(rect(0.0, 56.0, w, h - 108.0), mtm);
        staff_container.setHidden(true);
        let mut sy = 2.0;

        let st_sec1 = make_single_label(
            "ผู้บริหาร / ผู้มีอำนาจลงนามหลัก",
            12.0,
            true,
            &NSColor::labelColor(),
            mtm,
        );
        st_sec1.setFrame(rect(pad, sy, fw, 18.0));
        staff_container.addSubview(&st_sec1);
        sy += 20.0;

        let exec_hint = make_single_label(
            "รูปแบบ: ชื่อ-นามสกุล | ตำแหน่ง (คั่นหลายคนด้วย ;)",
            11.0,
            false,
            &NSColor::secondaryLabelColor(),
            mtm,
        );
        exec_hint.setFrame(rect(pad, sy, fw, 15.0));
        staff_container.addSubview(&exec_hint);
        sy += 17.0;

        let executives = make_input_field(
            "เช่น นางมุจรินทร์ ชมวิชา | ครู รักษาการในตำแหน่งผู้อำนวยการ สกร.ระดับอำเภอเสนา",
            rect(pad, sy, fw, 26.0),
            mtm,
        );
        staff_container.addSubview(&executives);
        sy += 36.0;

        let div_staff = NSView::initWithFrame(mtm.alloc::<NSView>(), rect(pad, sy, fw, 1.0));
        set_layer_bg(&div_staff, &p.hairline);
        staff_container.addSubview(&div_staff);
        sy += 12.0;

        let st_sec2 = make_single_label(
            "เพิ่มหัวหน้างาน ครู และบุคลากร (ใช้ตรวจสะกดชื่ออัตโนมัติในทุกเอกสาร)",
            12.0,
            true,
            &NSColor::labelColor(),
            mtm,
        );
        st_sec2.setFrame(rect(pad, sy, fw, 18.0));
        staff_container.addSubview(&st_sec2);
        sy += 24.0;

        let role_w = 156.0;
        let name_w = fw - role_w - 8.0;
        let staff_role_input = make_input_field(
            "บทบาท (เช่น หัวหน้างาน)",
            rect(pad, sy, role_w, 26.0),
            mtm,
        );
        let staff_name_input = make_input_field(
            "ชื่อ-นามสกุลพร้อมคำนำหน้า (เช่น นายวุฒิพล กำมา)",
            rect(pad + role_w + 8.0, sy, name_w, 26.0),
            mtm,
        );
        staff_container.addSubview(&staff_role_input);
        staff_container.addSubview(&staff_name_input);
        sy += 32.0;

        let add_staff_w = 118.0;
        let staff_pos_input = make_input_field(
            "ตำแหน่ง / กลุ่มงาน (เช่น ครูชำนาญการ · หัวหน้างานการเงิน/พัสดุ)",
            rect(pad, sy, fw - add_staff_w - 8.0, 26.0),
            mtm,
        );
        let add_staff_btn = make_blank_button(
            self.as_target(),
            sel!(onAddStaffMember:),
            rect(pad + fw - add_staff_w, sy, add_staff_w, 26.0),
            mtm,
        );
        staff_container.addSubview(&staff_pos_input);
        staff_container.addSubview(&add_staff_btn);
        sy += 36.0;

        let staff_scroll = NSScrollView::initWithFrame(
            mtm.alloc::<NSScrollView>(),
            rect(pad, sy, fw, (h - 108.0 - sy - 8.0).max(260.0)),
        );
        staff_scroll.setHasVerticalScroller(true);
        staff_scroll.setAutohidesScrollers(true);
        staff_scroll.setDrawsBackground(false);
        staff_scroll.contentView().setDrawsBackground(false);
        staff_scroll.setBorderType(NSBorderType::NoBorder);
        staff_container.addSubview(&staff_scroll);
        root.addSubview(&staff_container);

        // ====================================================================
        // Tab 2: พจนานุกรมหน่วยงาน & ภาพรวมระเบียบ 4 ชั้น
        // ====================================================================
        let dict_container = FlippedView::new_with_frame(rect(0.0, 56.0, w, h - 108.0), mtm);
        dict_container.setHidden(true);

        let rules_info = make_wrapping_label(
            "ชุดตรวจ 4 ชั้น (Pure Rust ทำงานออฟไลน์อัตโนมัติทุกไฟล์):\n• L1 งานสารบรรณ (พ.ศ. 2526/ฉบับที่ 4 พ.ศ. 2564) + พ.ร.บ. สกร. พ.ศ. 2566 (กศน.→สกร., 17 ตำบล อ.เสนา)\n• L2 องค์ประกอบบังคับ: ใบสำคัญรับเงิน (พ.ศ. 2562), แบบ 8500, แบบ 8708/ทะเบียนรถ, พัสดุ 500,000, แบบ กผ-04\n• L3 คณิตศาสตร์/อัตรา: คูณจำนวน×ราคา, รถยนต์ 4 บ./กม., ฝึกอบรม พ.ศ. 2549, บัตร ปชช. 13 หลัก (Mod 11)\n• L4 ข้ามเอกสาร: ดึงไฟล์ที่เปิดอยู่ทั้งหมดหรือเลือกโฟลเดอร์ เทียบลำดับเวลา วงเงิน รหัสงบ และชื่อโครงการ",
            11.0,
            false,
            &NSColor::secondaryLabelColor(),
            fw,
            mtm,
        );
        rules_info.0.setFrame(rect(pad, 4.0, fw, rules_info.1));
        dict_container.addSubview(&rules_info.0);
        let dy = rules_info.1 + 16.0;

        let dict_title = make_single_label(
            "พจนานุกรมคำศัพท์เฉพาะหน่วยงาน (ระบบจะไม่แจ้งเตือนเป็นคำผิด)",
            12.0,
            true,
            &NSColor::labelColor(),
            mtm,
        );
        dict_title.setFrame(rect(pad, dy, fw, 18.0));
        dict_container.addSubview(&dict_title);

        let new_word_input = make_input_field(
            "พิมพ์คำศัพท์เฉพาะหน่วยงาน เช่น ศกร.ระดับตำบลสามกอ",
            rect(pad, dy + 24.0, fw - 84.0, 28.0),
            mtm,
        );
        let add_word_btn = make_blank_button(
            self.as_target(),
            sel!(onAddCustomWordFromSettings:),
            rect(pad + fw - 76.0, dy + 24.0, 76.0, 28.0),
            mtm,
        );
        dict_container.addSubview(&new_word_input);
        dict_container.addSubview(&add_word_btn);

        let custom_words_scroll = NSScrollView::initWithFrame(
            mtm.alloc::<NSScrollView>(),
            rect(pad, dy + 62.0, fw, (h - 108.0 - dy - 70.0).max(160.0)),
        );
        custom_words_scroll.setHasVerticalScroller(true);
        custom_words_scroll.setAutohidesScrollers(true);
        custom_words_scroll.setDrawsBackground(false);
        custom_words_scroll.contentView().setDrawsBackground(false);
        custom_words_scroll.setBorderType(NSBorderType::NoBorder);
        dict_container.addSubview(&custom_words_scroll);
        root.addSubview(&dict_container);

        // ====================================================================
        // Tab 3: AI API (ตัวเลือกเสริม — Fallback อัตโนมัติไประบบ Pure Rust เมื่อไม่มี Key)
        // ====================================================================
        let ai_container = FlippedView::new_with_frame(rect(0.0, 56.0, w, h - 108.0), mtm);
        ai_container.setHidden(true);
        let mut ay = 4.0;

        let (ai_intro, ai_ih) = make_wrapping_label(
            "การตรวจออฟไลน์ทำงานบนเครื่องเสมอ เมื่อใช้ AI แอปจะส่งข้อความและข้อมูลอ้างอิงตามโหมดตรวจไปยังผู้ให้บริการที่เลือก เอกสารยาวจะส่งเฉพาะบางส่วน",
            11.5,
            false,
            &NSColor::secondaryLabelColor(),
            fw,
            mtm,
        );
        ai_intro.setFrame(rect(pad, ay, fw, ai_ih));
        ai_container.addSubview(&ai_intro);
        ay += ai_ih + 12.0;

        let ai_enable_btn = make_blank_button(
            self.as_target(),
            sel!(onAiToggleEnabled:),
            rect(pad, ay, fw, 32.0),
            mtm,
        );
        ai_container.addSubview(&ai_enable_btn);
        ay += 40.0;

        let prov_lbl = make_single_label(
            "เลือกผู้ให้บริการ AI API (รองรับทั้ง Cloud API และ Ollama บนเครื่อง)",
            11.5,
            true,
            &NSColor::labelColor(),
            mtm,
        );
        prov_lbl.setFrame(rect(pad, ay, fw, 17.0));
        ai_container.addSubview(&prov_lbl);
        ay += 21.0;

        let pw = (fw - 18.0) / 4.0;
        let ai_prov_gemini = make_blank_button(
            self.as_target(),
            sel!(onAiProvGemini:),
            rect(pad, ay, pw, 28.0),
            mtm,
        );
        let ai_prov_openai = make_blank_button(
            self.as_target(),
            sel!(onAiProvOpenAi:),
            rect(pad + (pw + 6.0), ay, pw, 28.0),
            mtm,
        );
        let ai_prov_claude = make_blank_button(
            self.as_target(),
            sel!(onAiProvClaude:),
            rect(pad + (pw + 6.0) * 2.0, ay, pw, 28.0),
            mtm,
        );
        let ai_prov_custom = make_blank_button(
            self.as_target(),
            sel!(onAiProvCustom:),
            rect(pad + (pw + 6.0) * 3.0, ay, pw, 28.0),
            mtm,
        );
        ai_container.addSubview(&ai_prov_gemini);
        ai_container.addSubview(&ai_prov_openai);
        ai_container.addSubview(&ai_prov_claude);
        ai_container.addSubview(&ai_prov_custom);
        ay += 38.0;

        let key_lbl = make_single_label(
            "API Key เก็บไว้ในไฟล์ตั้งค่าบนเครื่อง เว้นว่างได้เมื่อใช้ Ollama ในเครื่อง",
            11.0,
            false,
            &NSColor::secondaryLabelColor(),
            mtm,
        );
        key_lbl.setFrame(rect(pad, ay, fw, 15.0));
        ai_container.addSubview(&key_lbl);
        ay += 17.0;

        let ai_key_input = NSSecureTextField::initWithFrame(
            mtm.alloc::<NSSecureTextField>(),
            rect(pad, ay, fw, 26.0),
        );
        ai_key_input.setPlaceholderString(Some(&NSString::from_str(
            "วาง API Key เช่น AIza... หรือ sk-...",
        )));
        ai_key_input.setFont(Some(&NSFont::systemFontOfSize(12.0)));
        ai_container.addSubview(&ai_key_input);
        ay += 34.0;

        let model_w = 230.0;
        let ep_w = fw - model_w - 8.0;
        let m_lbl = make_single_label(
            "ชื่อโมเดล (แก้ไขได้ตามต้องการ)",
            11.0,
            false,
            &NSColor::secondaryLabelColor(),
            mtm,
        );
        m_lbl.setFrame(rect(pad, ay, model_w, 15.0));
        ai_container.addSubview(&m_lbl);
        let ep_lbl = make_single_label(
            "API Endpoint URL (รองรับ Typhoon / Ollama / OpenRouter)",
            11.0,
            false,
            &NSColor::secondaryLabelColor(),
            mtm,
        );
        ep_lbl.setFrame(rect(pad + model_w + 8.0, ay, ep_w, 15.0));
        ai_container.addSubview(&ep_lbl);
        ay += 17.0;

        let ai_model_input =
            make_input_field("gemini-3.5-flash-lite", rect(pad, ay, model_w, 26.0), mtm);
        let ai_endpoint_input = make_input_field(
            "https://generativelanguage.googleapis.com/v1/interactions",
            rect(pad + model_w + 8.0, ay, ep_w, 26.0),
            mtm,
        );
        ai_container.addSubview(&ai_model_input);
        ai_container.addSubview(&ai_endpoint_input);
        ay += 30.0;

        // ปุ่มลัดเลือกโมเดล Gemini ยอดนิยม (ป้องกันการพิมพ์ชื่อโมเดลไม่ครบ เช่น "gemini")
        let presets = [
            (1isize, "gemini-3.5-flash-lite"),
            (2isize, "gemini-3.1-flash-lite"),
            (3isize, "gemini-helium"),
        ];
        let mut px = pad;
        let mut ai_presets = Vec::new();
        for (ptag, plbl) in presets {
            let pbtn = make_chip_button(
                plbl,
                ptag,
                self.as_target(),
                sel!(onAiPresetModel:),
                &p.ai_soft,
                &p.ai_ink,
                Some(&p.ai_border),
                7.0,
                mtm,
            );
            let pw = pbtn.frame().size.width;
            pbtn.setFrameOrigin(NSPoint::new(px, ay));
            ai_container.addSubview(&pbtn);
            ai_presets.push(pbtn);
            px += pw + 6.0;
        }
        ay += 28.0;

        let extra_lbl = make_single_label(
            "คำสั่งเพิ่มเติมให้ AI (ไม่บังคับ — เช่น เน้นตรวจสำนวนหนังสือราชการ / ความสุภาพ / สัญญา)",
            11.0,
            false,
            &NSColor::secondaryLabelColor(),
            mtm,
        );
        extra_lbl.setFrame(rect(pad, ay, fw, 15.0));
        ai_container.addSubview(&extra_lbl);
        ay += 17.0;

        let ai_extra_input = make_input_field(
            "เช่น เน้นตรวจสอบความสุภาพของภาษาหนังสือราชการและความชัดเจนของวัตถุประสงค์โครงการ",
            rect(pad, ay, fw, 26.0),
            mtm,
        );
        ai_container.addSubview(&ai_extra_input);
        ay += 36.0;

        let ai_auto_btn = make_blank_button(
            self.as_target(),
            sel!(onAiToggleAuto:),
            rect(pad, ay, fw, 28.0),
            mtm,
        );
        ai_container.addSubview(&ai_auto_btn);
        ay += 38.0;

        let div_ai = NSView::initWithFrame(mtm.alloc::<NSView>(), rect(pad, ay, fw, 1.0));
        set_layer_bg(&div_ai, &p.hairline);
        ai_container.addSubview(&div_ai);
        ay += 14.0;

        let ai_test_btn = make_blank_button(
            self.as_target(),
            sel!(onAiTestConnection:),
            rect(pad, ay, 188.0, 30.0),
            mtm,
        );
        let ai_clear_key_btn = make_blank_button(
            self.as_target(),
            sel!(onAiClearKey:),
            rect(pad + 196.0, ay, 160.0, 30.0),
            mtm,
        );
        ai_container.addSubview(&ai_test_btn);
        ai_container.addSubview(&ai_clear_key_btn);
        ay += 40.0;

        let (ai_test_status, _) = make_wrapping_label(
            "สถานะ: โหมดออฟไลน์ Pure Rust ปกติ",
            11.5,
            true,
            &NSColor::secondaryLabelColor(),
            fw,
            mtm,
        );
        ai_test_status.setFrame(rect(pad, ay, fw, 44.0));
        ai_container.addSubview(&ai_test_status);
        ay += 54.0;

        let (ai_priv, ai_ph) = make_wrapping_label(
            "หากต้องการตรวจในเครื่องด้วย Ollama เลือก Custom / Ollama ใส่ชื่อโมเดลที่ติดตั้งและใช้ URL ต่อไปนี้\nhttp://localhost:11434/v1/chat/completions\nตรวจสอบคำแนะนำกับต้นฉบับก่อนแก้ไข โดยเฉพาะชื่อเฉพาะ ตัวเลข และศัพท์หน่วยงาน",
            10.8,
            false,
            &NSColor::secondaryLabelColor(),
            fw,
            mtm,
        );
        ai_priv.setFrame(rect(pad, ay, fw, ai_ph));
        ai_container.addSubview(&ai_priv);
        root.addSubview(&ai_container);

        // ====================================================================
        // Tab 4: ตั้งค่าปุ่มลัดเรียกใช้งานจากทุกแอป (Global Hotkeys)
        // ====================================================================
        let shortcut_container = FlippedView::new_with_frame(rect(0.0, 56.0, w, h - 108.0), mtm);
        shortcut_container.setHidden(true);
        let mut sy = 4.0;

        let sc_head = make_single_label(
            "ตั้งค่าปุ่มลัดระบบ (Global Hotkeys — เรียกใช้ได้จาก Word / Excel / PDF ทุกหน้าจอ)",
            12.5,
            true,
            &NSColor::labelColor(),
            mtm,
        );
        sc_head.setFrame(rect(pad, sy, fw, 18.0));
        shortcut_container.addSubview(&sc_head);
        sy += 22.0;

        let (sc_desc, sc_dh) = make_wrapping_label(
            "เลือกปุ่มเสริม (⌘ / ⌥ / ⌃ / ⇧) และพิมพ์ปุ่มหลัก (A–Z, 0–9, F1–F12 หรือ Space) แล้วกด 'นำคีย์ลัดไปใช้ทันที' — ใช้งานได้ทั้งคีย์บอร์ดไทยและอังกฤษ โดยไม่ต้องขอสิทธิ์ Accessibility",
            11.0,
            false,
            &NSColor::secondaryLabelColor(),
            fw,
            mtm,
        );
        sc_desc.setFrame(rect(pad, sy, fw, sc_dh));
        shortcut_container.addSubview(&sc_desc);
        sy += sc_dh + 14.0;

        let make_sc_row = |idx: usize, action: ShortcutAction, y_pos: f64| -> ShortcutRowWidgets {
            let card = FlippedView::new_with_frame(rect(pad, y_pos, fw, 92.0), mtm);
            set_layer_bg(&card, &p.card_bg);
            set_layer_border(&card, &p.card_border, 1.0);
            set_layer_radius(&card, 10.0);

            let t_lbl = make_single_label(action.title_th(), 12.0, true, &NSColor::labelColor(), mtm);
            t_lbl.setFrame(rect(12.0, 10.0, fw - 170.0, 17.0));
            card.addSubview(&t_lbl);

            let s_lbl = make_single_label(
                action.subtitle_th(),
                10.5,
                false,
                &NSColor::secondaryLabelColor(),
                mtm,
            );
            s_lbl.setFrame(rect(12.0, 29.0, fw - 105.0, 15.0));
            card.addSubview(&s_lbl);

            let preview_label = make_single_label("⌥ ⌘ D", 12.0, true, &p.accent, mtm);
            preview_label.setAlignment(NSTextAlignment::Right);
            preview_label.setFrame(rect(fw - 168.0, 10.0, 82.0, 18.0));
            card.addSubview(&preview_label);

            let enable_btn = make_blank_button(
                self.as_target(),
                sel!(onShortcutToggleBit:),
                rect(fw - 78.0, 9.0, 66.0, 24.0),
                mtm,
            );
            enable_btn.setTag((idx * 10) as isize);
            card.addSubview(&enable_btn);

            let cmd_btn = make_blank_button(
                self.as_target(),
                sel!(onShortcutToggleBit:),
                rect(12.0, 54.0, 34.0, 26.0),
                mtm,
            );
            cmd_btn.setTag((idx * 10 + 1) as isize);
            let opt_btn = make_blank_button(
                self.as_target(),
                sel!(onShortcutToggleBit:),
                rect(50.0, 54.0, 34.0, 26.0),
                mtm,
            );
            opt_btn.setTag((idx * 10 + 2) as isize);
            let ctrl_btn = make_blank_button(
                self.as_target(),
                sel!(onShortcutToggleBit:),
                rect(88.0, 54.0, 34.0, 26.0),
                mtm,
            );
            ctrl_btn.setTag((idx * 10 + 3) as isize);
            let shift_btn = make_blank_button(
                self.as_target(),
                sel!(onShortcutToggleBit:),
                rect(126.0, 54.0, 34.0, 26.0),
                mtm,
            );
            shift_btn.setTag((idx * 10 + 4) as isize);

            let plus_lbl = make_single_label("ปุ่มหลัก:", 11.0, false, &NSColor::secondaryLabelColor(), mtm);
            plus_lbl.setFrame(rect(172.0, 59.0, 46.0, 16.0));
            let key_input = make_input_field("D", rect(220.0, 54.0, 74.0, 26.0), mtm);

            card.addSubview(&cmd_btn);
            card.addSubview(&opt_btn);
            card.addSubview(&ctrl_btn);
            card.addSubview(&shift_btn);
            card.addSubview(&plus_lbl);
            card.addSubview(&key_input);
            shortcut_container.addSubview(&card);

            ShortcutRowWidgets {
                enable_btn,
                cmd_btn,
                opt_btn,
                ctrl_btn,
                shift_btn,
                key_input,
                preview_label,
            }
        };

        let sc_row0 = make_sc_row(0, ShortcutAction::ToggleWindow, sy);
        sy += 102.0;
        let sc_row1 = make_sc_row(1, ShortcutAction::DetectActiveDoc, sy);
        sy += 102.0;
        let sc_row2 = make_sc_row(2, ShortcutAction::CheckClipboard, sy);
        sy += 108.0;

        let sc_preset_lbl = make_single_label(
            "ชุดปุ่มลัดด่วน (คลิกเลือกแล้วใช้งานได้ทันที)",
            11.0,
            false,
            &NSColor::secondaryLabelColor(),
            mtm,
        );
        sc_preset_lbl.setFrame(rect(pad, sy, fw, 16.0));
        shortcut_container.addSubview(&sc_preset_lbl);
        sy += 20.0;

        let sc_presets = [
            (1isize, "⌥ ⌘ D / R / C (เริ่มต้น)"),
            (2isize, "⌃ ⇧ D / R / C"),
            (3isize, "ปุ่มเดียว F8 / F9 / F10"),
        ];
        let mut spx = pad;
        for (ptag, plbl) in sc_presets {
            let pbtn = make_chip_button(
                plbl,
                ptag,
                self.as_target(),
                sel!(onShortcutPreset:),
                &p.card_bg,
                &p.ink_primary,
                Some(&p.card_border),
                7.0,
                mtm,
            );
            let pw = pbtn.frame().size.width;
            pbtn.setFrameOrigin(NSPoint::new(spx, sy));
            shortcut_container.addSubview(&pbtn);
            spx += pw + 8.0;
        }
        sy += 34.0;

        let shortcut_apply_btn = make_blank_button(
            self.as_target(),
            sel!(onShortcutApply:),
            rect(pad, sy, 166.0, 30.0),
            mtm,
        );
        let shortcut_reset_btn = make_blank_button(
            self.as_target(),
            sel!(onShortcutPreset:),
            rect(pad + 174.0, sy, 122.0, 30.0),
            mtm,
        );
        shortcut_reset_btn.setTag(1);
        shortcut_container.addSubview(&shortcut_apply_btn);
        shortcut_container.addSubview(&shortcut_reset_btn);
        sy += 40.0;

        let (shortcut_status, _) = make_wrapping_label(
            "สถานะ: พร้อมใช้งาน",
            11.0,
            false,
            &NSColor::secondaryLabelColor(),
            fw,
            mtm,
        );
        shortcut_status.setFrame(rect(pad, sy, fw, 40.0));
        shortcut_container.addSubview(&shortcut_status);
        root.addSubview(&shortcut_container);

        // Footer
        let bot_sep = NSView::initWithFrame(mtm.alloc::<NSView>(), rect(0.0, h - 52.0, w, 1.0));
        set_layer_bg(&bot_sep, &p.hairline);
        root.addSubview(&bot_sep);

        let menu_only_btn = unsafe {
            NSButton::checkboxWithTitle_target_action(
                &NSString::from_str(MENU_ONLY_TITLE),
                Some(self.as_target()),
                Some(sel!(onToggleMenuOnly:)),
                mtm,
            )
        };
        menu_only_btn.setFrame(rect(pad, h - 40.0, 330.0, 26.0));
        menu_only_btn.setState((NSApplication::sharedApplication(mtm).activationPolicy()
            == NSApplicationActivationPolicy::Accessory) as isize);
        menu_only_btn.setToolTip(Some(&NSString::from_str(
            "ใช้ทันทีและจำค่านี้ไว้ เปิดหน้าต่างอีกครั้งได้จากไอคอนบนแถบเมนู",
        )));
        root.addSubview(&menu_only_btn);

        let cancel_btn = make_blank_button(
            self.as_target(),
            sel!(onCancelSettings:),
            rect(w - pad - 220.0, h - 41.0, 82.0, 30.0),
            mtm,
        );
        root.addSubview(&cancel_btn);

        let save_btn = make_blank_button(
            self.as_target(),
            sel!(onSaveMasterProfile:),
            rect(w - pad - 130.0, h - 41.0, 130.0, 30.0),
            mtm,
        );
        root.addSubview(&save_btn);

        // Keep the Dock control and save action reachable on shorter displays.
        let available = NSScreen::mainScreen(mtm)
            .map(|screen| screen.visibleFrame().size.height - 54.0)
            .unwrap_or(h);
        if available < h {
            let size = NSSize::new(w + 16.0, available.max(340.0));
            panel.setContentSize(size);
            let scroll = NSScrollView::initWithFrame(
                mtm.alloc::<NSScrollView>(), rect(0.0, 0.0, size.width, size.height),
            );
            scroll.setHasVerticalScroller(true);
            scroll.setAutohidesScrollers(true);
            scroll.setDocumentView(Some(&root));
            panel.setContentView(Some(&scroll));
        } else {
            panel.setContentView(Some(&root));
        }

        SettingsWidgets {
            panel,
            root,
            tab_track,
            tab_org_btn,
            tab_staff_btn,
            tab_dict_btn,
            tab_ai_btn,
            tab_shortcut_btn,
            org_container,
            staff_container,
            dict_container,
            ai_container,
            shortcut_container,
            div_org,
            div_staff,
            div_ai,
            bot_sep,
            add_rule_btn,
            add_staff_btn,
            add_word_btn,
            menu_only_btn,
            cancel_btn,
            save_btn,
            mode_gov_btn,
            mode_ext_btn,
            mode_gen_btn,
            audit_mode_state: AuditMode::AgencyMaster,
            official_org,
            agency_code,
            deprecated_orgs,
            agency_address,
            fiscal_year,
            academic_year,
            semester,
            rule_topic_input,
            rule_expected_input,
            rule_forbidden_input,
            rules_scroll,
            executives,
            staff_role_input,
            staff_name_input,
            staff_pos_input,
            staff_scroll,
            new_word_input,
            custom_words_scroll,
            ai_enable_btn,
            ai_enabled_state: false,
            ai_auto_btn,
            ai_auto_state: false,
            ai_prov_gemini,
            ai_prov_openai,
            ai_prov_claude,
            ai_prov_custom,
            ai_presets,
            ai_provider_state: AiProvider::Gemini,
            ai_key_input,
            ai_model_input,
            ai_endpoint_input,
            ai_extra_input,
            ai_test_btn,
            ai_clear_key_btn,
            ai_test_status,
            shortcut_state: ShortcutConfig::default_macos(),
            shortcut_rows: [sc_row0, sc_row1, sc_row2],
            shortcut_apply_btn,
            shortcut_reset_btn,
            shortcut_status,
            active_settings_tab: 0,
        }
    }

    fn rebuild_settings_lists(&self) {
        let mtm = MainThreadMarker::from(self);
        let Some((profile, words, is_dark, has_settings)) = self.with_ui(|ui| {
            (
                ui.engine.master_profile(),
                ui.engine.custom_words_sorted(),
                ui.is_dark,
                ui.settings.is_some(),
            )
        }) else {
            return;
        };
        if !has_settings {
            return;
        }

        let p = Palette::for_mode(is_dark);
        let mut settings_actions: Vec<UiAction> = Vec::new();
        let rw = 576.0;

        // 1) Custom Rules + legacy outdated_terms
        let rules_doc = FlippedView::new_with_frame(rect(0.0, 0.0, rw, 120.0), mtm);
        let mut ry = 2.0;

        let sorted_outdated: Vec<(String, String)> = {
            let mut v: Vec<(String, String)> = profile
                .outdated_terms
                .iter()
                .map(|(k, val)| (k.clone(), val.clone()))
                .collect();
            v.sort_by(|a, b| a.0.cmp(&b.0));
            v
        };

        if profile.custom_rules.is_empty() && sorted_outdated.is_empty() {
            let empty_lbl = make_wrapping_label(
                "ยังไม่มีหัวข้ออิสระ — พิมพ์ชื่อหัวข้อ + ค่าที่ถูกต้องด้านบนแล้วกด '+ เพิ่มหัวข้อ'\nเช่น รหัสงบประมาณ → ๒๐๓๓๔๔๕๐๐๑๓๐๐๔๑๐๐๐๔๑",
                11.5,
                false,
                &p.ink_muted,
                rw - 12.0,
                mtm,
            );
            empty_lbl.0.setFrame(rect(4.0, 10.0, rw - 12.0, empty_lbl.1));
            rules_doc.addSubview(&empty_lbl.0);
            ry = empty_lbl.1 + 24.0;
        } else {
            for (idx, rule) in profile.custom_rules.iter().enumerate() {
                let row = FlippedView::new_with_frame(rect(0.0, ry, rw - 4.0, 52.0), mtm);
                style_card_layer(&row, &p);

                let text_w = rw - 72.0;
                let title_str = format!("{}  →  {}", rule.topic, rule.expected_value);
                let (t_lbl, th) =
                    make_wrapping_label(&title_str, 12.0, true, &p.ink_primary, text_w, mtm);
                t_lbl.setFrame(rect(10.0, 8.0, text_w, th));
                row.addSubview(&t_lbl);

                let mut row_h = th + 16.0;
                if !rule.forbidden_variants.is_empty() {
                    let sub_str =
                        format!("คำเก่าที่แจ้งเตือน: {}", rule.forbidden_variants.join(", "));
                    let (s_lbl, sh) =
                        make_wrapping_label(&sub_str, 11.0, false, &p.ink_muted, text_w, mtm);
                    s_lbl.setFrame(rect(10.0, th + 11.0, text_w, sh));
                    row.addSubview(&s_lbl);
                    row_h = th + sh + 19.0;
                }

                let tag = settings_actions.len() as isize;
                settings_actions.push(UiAction::RemoveCustomRule { index: idx });
                let del_btn = make_text_link_button(
                    "ลบ",
                    tag,
                    self.as_target(),
                    sel!(onSettingsAction:),
                    &p.danger,
                    mtm,
                );
                let dw = del_btn.frame().size.width;
                del_btn.setFrameOrigin(NSPoint::new(rw - 14.0 - dw, (row_h - 22.0) / 2.0));
                row.addSubview(&del_btn);

                row.setFrameSize(NSSize::new(rw - 4.0, row_h.max(38.0)));
                rules_doc.addSubview(&row);
                ry += row.frame().size.height + 6.0;
            }

            for (old_k, new_v) in sorted_outdated {
                let row = FlippedView::new_with_frame(rect(0.0, ry, rw - 4.0, 52.0), mtm);
                style_card_layer(&row, &p);

                let text_w = rw - 72.0;
                let title_str = format!("คำที่ต้องแทนที่  →  {new_v}");
                let (t_lbl, th) =
                    make_wrapping_label(&title_str, 12.0, true, &p.ink_primary, text_w, mtm);
                t_lbl.setFrame(rect(10.0, 8.0, text_w, th));
                row.addSubview(&t_lbl);

                let sub_str = format!("คำเดิม: {old_k}");
                let (s_lbl, sh) =
                    make_wrapping_label(&sub_str, 11.0, false, &p.ink_muted, text_w, mtm);
                s_lbl.setFrame(rect(10.0, th + 11.0, text_w, sh));
                row.addSubview(&s_lbl);
                let row_h = (th + sh + 19.0).max(38.0);

                let tag = settings_actions.len() as isize;
                settings_actions.push(UiAction::RemoveOutdatedTerm { key: old_k });
                let del_btn = make_text_link_button(
                    "ลบ",
                    tag,
                    self.as_target(),
                    sel!(onSettingsAction:),
                    &p.danger,
                    mtm,
                );
                let dw = del_btn.frame().size.width;
                del_btn.setFrameOrigin(NSPoint::new(rw - 14.0 - dw, (row_h - 22.0) / 2.0));
                row.addSubview(&del_btn);

                row.setFrameSize(NSSize::new(rw - 4.0, row_h));
                rules_doc.addSubview(&row);
                ry += row.frame().size.height + 6.0;
            }
        }
        rules_doc.setFrameSize(NSSize::new(rw, ry.max(140.0)));

        // 2) Staff & Department Heads Directory
        let staff_doc = FlippedView::new_with_frame(rect(0.0, 0.0, rw, 140.0), mtm);
        let mut sy = 2.0;
        if profile.staff_members.is_empty() {
            let empty_st = make_wrapping_label(
                "ยังไม่มีรายชื่อหัวหน้างาน/บุคลากรในทำเนียบ — เพิ่มรายชื่อด้านบนเพื่อให้ระบบตรวจสะกดชื่อและตำแหน่งในทุกเอกสารโดยอัตโนมัติ",
                11.5,
                false,
                &p.ink_muted,
                rw - 12.0,
                mtm,
            );
            empty_st.0.setFrame(rect(4.0, 10.0, rw - 12.0, empty_st.1));
            staff_doc.addSubview(&empty_st.0);
            sy = empty_st.1 + 24.0;
        } else {
            for (idx, member) in profile.staff_members.iter().enumerate() {
                let row = FlippedView::new_with_frame(rect(0.0, sy, rw - 4.0, 50.0), mtm);
                style_card_layer(&row, &p);

                let text_w = rw - 72.0;
                let head_str = format!("[{}]  {}", member.role_group, member.full_name);
                let (h_lbl, hh) =
                    make_wrapping_label(&head_str, 12.0, true, &p.ink_primary, text_w, mtm);
                h_lbl.setFrame(rect(10.0, 8.0, text_w, hh));
                row.addSubview(&h_lbl);

                let mut row_h = hh + 16.0;
                if !member.position.trim().is_empty() {
                    let (p_lbl, ph) = make_wrapping_label(
                        &member.position,
                        11.0,
                        false,
                        &p.ink_secondary,
                        text_w,
                        mtm,
                    );
                    p_lbl.setFrame(rect(10.0, hh + 11.0, text_w, ph));
                    row.addSubview(&p_lbl);
                    row_h = hh + ph + 19.0;
                }

                let tag = settings_actions.len() as isize;
                settings_actions.push(UiAction::RemoveStaffMember { index: idx });
                let del_btn = make_text_link_button(
                    "ลบ",
                    tag,
                    self.as_target(),
                    sel!(onSettingsAction:),
                    &p.danger,
                    mtm,
                );
                let dw = del_btn.frame().size.width;
                del_btn.setFrameOrigin(NSPoint::new(rw - 14.0 - dw, (row_h - 22.0) / 2.0));
                row.addSubview(&del_btn);

                row.setFrameSize(NSSize::new(rw - 4.0, row_h.max(38.0)));
                staff_doc.addSubview(&row);
                sy += row.frame().size.height + 6.0;
            }
        }
        staff_doc.setFrameSize(NSSize::new(rw, sy.max(140.0)));

        // 3) Custom Dictionary Chips
        let dict_doc = FlippedView::new_with_frame(rect(0.0, 0.0, rw, 120.0), mtm);
        if words.is_empty() {
            let lbl = make_single_label(
                "ยังไม่มีคำศัพท์เฉพาะหน่วยงาน (กด '+ พจนานุกรม' จากแท็บคำผิดได้)",
                11.5,
                false,
                &p.ink_muted,
                mtm,
            );
            lbl.setFrame(rect(4.0, 10.0, rw - 12.0, 18.0));
            dict_doc.addSubview(&lbl);
        } else {
            let mut x = 2.0;
            let mut y = 4.0;
            for word in words {
                let tag = settings_actions.len() as isize;
                settings_actions.push(UiAction::RemoveCustomWord { word: word.clone() });
                let chip = make_chip_button(
                    &format!("{word}  ×"),
                    tag,
                    self.as_target(),
                    sel!(onSettingsAction:),
                    &p.card_bg,
                    &p.ink_primary,
                    Some(&p.card_border),
                    8.0,
                    mtm,
                );
                let bw = chip.frame().size.width;
                if x > 2.0 && x + bw > rw - 8.0 {
                    x = 2.0;
                    y += 28.0;
                }
                chip.setFrameOrigin(NSPoint::new(x, y));
                dict_doc.addSubview(&chip);
                x += bw + 6.0;
            }
            dict_doc.setFrameSize(NSSize::new(rw, (y + 34.0).max(120.0)));
        }

        self.with_ui_mut(|ui| {
            ui.settings_actions = settings_actions;
            if let Some(s) = &ui.settings {
                s.rules_scroll.setDocumentView(Some(&rules_doc));
                s.staff_scroll.setDocumentView(Some(&staff_doc));
                s.custom_words_scroll.setDocumentView(Some(&dict_doc));
            }
        });
    }
}

struct SyncResetGuard(Arc<AtomicBool>);
impl Drop for SyncResetGuard {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

// ============================================================================
// Entry Point (< 50ms Startup + Native Edit Shortcuts + Universal Multi-App)
// ============================================================================

const DOCK_MENU_TAG: isize = 590;
const MENU_ONLY_TITLE: &str = "แสดงเฉพาะในแถบเมนู (ซ่อนจาก Dock)";

fn set_dock_visibility(app: &NSApplication, show_dock: bool) -> bool {
    let policy = if show_dock {
        NSApplicationActivationPolicy::Regular
    } else {
        NSApplicationActivationPolicy::Accessory
    };
    app.activationPolicy() == policy || app.setActivationPolicy(policy)
}

pub fn run_app() {
    let mtm = MainThreadMarker::new().expect("DocChecker TH must run on the macOS main thread");
    let app = NSApplication::sharedApplication(mtm);
    let show_dock = NSUserDefaults::standardUserDefaults()
        .boolForKey(&NSString::from_str(SHOW_DOCK_ICON));
    set_dock_visibility(&app, show_dock);

    let engine = Arc::new(DocCheckerEngine::initialize_fast());
    let controller = AppController::new(mtm);
    app.setDelegate(Some(ProtocolObject::from_ref(&*controller)));
    install_standard_edit_menu(&app, &controller, mtm);

    let style = NSWindowStyleMask::Titled
        | NSWindowStyleMask::Closable
        | NSWindowStyleMask::Resizable
        | NSWindowStyleMask::FullSizeContentView;
    let panel = NSPanel::initWithContentRect_styleMask_backing_defer(
        mtm.alloc::<NSPanel>(),
        rect(0.0, 0.0, PANEL_DEFAULT_W, PANEL_DEFAULT_H),
        style,
        NSBackingStoreType::Buffered,
        false,
    );
    panel.setTitle(&NSString::from_str("DocChecker TH"));
    panel.setTitleVisibility(NSWindowTitleVisibility::Hidden);
    panel.setTitlebarAppearsTransparent(true);
    panel.setMovableByWindowBackground(true);
    panel.setHidesOnDeactivate(false);
    panel.setCanHide(false);
    panel.setFloatingPanel(true);
    panel.setLevel(NSFloatingWindowLevel);
    panel.setMinSize(NSSize::new(360.0, 520.0));
    panel.setMaxSize(NSSize::new(600.0, 1120.0));
    panel.setCollectionBehavior(
        NSWindowCollectionBehavior::CanJoinAllSpaces
            | NSWindowCollectionBehavior::FullScreenAuxiliary,
    );

    for btn_kind in [
        NSWindowButton::CloseButton,
        NSWindowButton::MiniaturizeButton,
        NSWindowButton::ZoomButton,
    ] {
        if let Some(std_btn) = panel.standardWindowButton(btn_kind) {
            std_btn.setHidden(true);
        }
    }

    if let Some(screen) = NSScreen::mainScreen(mtm) {
        let vf = screen.visibleFrame();
        let height = PANEL_DEFAULT_H.min((vf.size.height - 24.0).max(520.0));
        panel.setContentSize(NSSize::new(PANEL_DEFAULT_W, height));
        let x = vf.origin.x + vf.size.width - PANEL_DEFAULT_W - 14.0;
        let y = vf.origin.y + vf.size.height - height - 12.0;
        panel.setFrameOrigin(NSPoint::new(x.max(vf.origin.x), y.max(vf.origin.y)));
    }

    let delegate_proto = ProtocolObject::from_ref(&*controller);
    panel.setDelegate(Some(delegate_proto));

    let root_view = DropRootView::new_with_frame(
        rect(0.0, 0.0, PANEL_DEFAULT_W, PANEL_DEFAULT_H),
        mtm,
    );
    root_view.setWantsLayer(true);
    root_view.setAutoresizingMask(
        NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable,
    );
    let drag_types = NSArray::from_slice(&[unsafe { NSPasteboardTypeFileURL }]);
    root_view.registerForDraggedTypes(&drag_types);

    // --- Header Bar ---
    let header_bar = FlippedView::new_with_frame(rect(0.0, 0.0, PANEL_DEFAULT_W, HEADER_H), mtm);
    header_bar.setWantsLayer(true);

    let brand_icon = NSImageView::initWithFrame(
        mtm.alloc::<NSImageView>(),
        rect(14.0, 10.0, 30.0, 30.0),
    );
    let header_icon_data = NSData::with_bytes(HEADER_ICON_BYTES);
    if let Some(img) = NSImage::initWithData(mtm.alloc::<NSImage>(), &header_icon_data) {
        brand_icon.setImage(Some(&img));
        brand_icon.setImageScaling(NSImageScaling::ScaleProportionallyUpOrDown);
    }
    header_bar.addSubview(&brand_icon);

    let brand_title = make_single_label("DocChecker TH", 15.0, true, &NSColor::labelColor(), mtm);
    brand_title.setFrame(rect(49.0, 15.0, 124.0, 21.0));
    header_bar.addSubview(&brand_title);

    let format_badge = make_single_label("", 9.5, true, &NSColor::secondaryLabelColor(), mtm);
    format_badge.setAlignment(NSTextAlignment::Center);
    format_badge.setWantsLayer(true);
    format_badge.setHidden(true);
    header_bar.addSubview(&format_badge);

    let pin_btn = make_toolbar_icon_btn(
        "pin.fill",
        "ปักหมุดให้อยู่ด้านบนเสมอ",
        &controller,
        sel!(onTogglePin:),
        mtm,
    );
    let export_btn = make_toolbar_icon_btn(
        "square.and.arrow.up",
        "ส่งออก / คัดลอกรายงานสรุปผลตรวจ",
        &controller,
        sel!(onExportReport:),
        mtm,
    );
    let clip_btn = make_toolbar_icon_btn(
        "doc.on.clipboard",
        "ตรวจข้อความจากคลิปบอร์ดทันที",
        &controller,
        sel!(onQuickClipboardCheck:),
        mtm,
    );
    let theme_btn = make_toolbar_icon_btn(
        "moon",
        "สลับโหมดสว่าง / มืด",
        &controller,
        sel!(onToggleTheme:),
        mtm,
    );
    let settings_btn = make_toolbar_icon_btn(
        "gearshape",
        "ตั้งค่าหน่วยงาน บุคลากร โหมดตรวจ & AI API",
        &controller,
        sel!(onOpenSettings:),
        mtm,
    );
    let hide_btn = make_toolbar_icon_btn(
        "xmark",
        "ซ่อนไปที่แถบเมนูด้านบน",
        &controller,
        sel!(onHidePanel:),
        mtm,
    );
    header_bar.addSubview(&pin_btn);
    header_bar.addSubview(&export_btn);
    header_bar.addSubview(&clip_btn);
    header_bar.addSubview(&theme_btn);
    header_bar.addSubview(&settings_btn);
    header_bar.addSubview(&hide_btn);

    let header_sep = NSView::initWithFrame(
        mtm.alloc::<NSView>(),
        rect(0.0, HEADER_H - 1.0, PANEL_DEFAULT_W, 1.0),
    );
    header_sep.setWantsLayer(true);
    header_bar.addSubview(&header_sep);
    root_view.addSubview(&header_bar);

    // --- Universal Source Action Bar (Refined 12.5pt SF Symbols + setImageHugsTitle(true)!) ---
    let detect_btn = make_blank_button(
        controller.as_target(),
        sel!(onDetectActiveApp:),
        rect(14.0, 60.0, 180.0, 33.0),
        mtm,
    );
    if let Some(img) = sf_symbol_sized("doc.text.magnifyingglass", "ตรวจเอกสารที่เปิด", 13.0) {
        detect_btn.setImage(Some(&img));
        detect_btn.setImagePosition(NSCellImagePosition::ImageLeading);
        detect_btn.setImageHugsTitle(true);
    }
    root_view.addSubview(&detect_btn);

    let pick_btn = make_blank_button(
        controller.as_target(),
        sel!(onPickFile:),
        rect(200.0, 60.0, 130.0, 33.0),
        mtm,
    );
    if let Some(img) = sf_symbol_sized("folder", "เปิดไฟล์", 12.5) {
        pick_btn.setImage(Some(&img));
        pick_btn.setImagePosition(NSCellImagePosition::ImageLeading);
        pick_btn.setImageHugsTitle(true);
    }
    root_view.addSubview(&pick_btn);

    let refresh_btn = make_toolbar_icon_btn(
        "arrow.clockwise",
        "อัปเดตผลตรวจล่าสุดทันที",
        &controller,
        sel!(onRefresh:),
        mtm,
    );
    refresh_btn.setEnabled(false);
    root_view.addSubview(&refresh_btn);

    // --- 3-Way Audit Mode Bar (เลือกโหมดได้ทันทีเวลาตรวจ) ---
    let mode_track =
        FlippedView::new_with_frame(rect(14.0, 102.0, PANEL_DEFAULT_W - 28.0, 28.0), mtm);
    mode_track.setWantsLayer(true);
    let mode_btn_master = make_blank_button(
        controller.as_target(),
        sel!(onSelectModeMaster:),
        rect(3.0, 3.0, 148.0, 22.0),
        mtm,
    );
    let mode_btn_external = make_blank_button(
        controller.as_target(),
        sel!(onSelectModeExternal:),
        rect(153.0, 3.0, 160.0, 22.0),
        mtm,
    );
    let mode_btn_general = make_blank_button(
        controller.as_target(),
        sel!(onSelectModeGeneral:),
        rect(315.0, 3.0, 72.0, 22.0),
        mtm,
    );
    mode_track.addSubview(&mode_btn_master);
    mode_track.addSubview(&mode_btn_external);
    mode_track.addSubview(&mode_btn_general);
    root_view.addSubview(&mode_track);

    // --- 4-Way Minimal Segmented Bar ---
    let seg_track =
        FlippedView::new_with_frame(rect(14.0, 102.0, PANEL_DEFAULT_W - 28.0, 33.0), mtm);
    seg_track.setWantsLayer(true);
    let seg_btn_consistency = make_blank_button(
        controller.as_target(),
        sel!(onSelectTabConsistency:),
        rect(3.0, 3.0, 105.0, 27.0),
        mtm,
    );
    let seg_btn_spelling = make_blank_button(
        controller.as_target(),
        sel!(onSelectTabSpelling:),
        rect(110.0, 3.0, 88.0, 27.0),
        mtm,
    );
    let seg_btn_crossdoc = make_blank_button(
        controller.as_target(),
        sel!(onSelectTabCrossDoc:),
        rect(200.0, 3.0, 92.0, 27.0),
        mtm,
    );
    let seg_btn_freetext = make_blank_button(
        controller.as_target(),
        sel!(onSelectTabFreeText:),
        rect(294.0, 3.0, 72.0, 27.0),
        mtm,
    );
    seg_track.addSubview(&seg_btn_consistency);
    seg_track.addSubview(&seg_btn_spelling);
    seg_track.addSubview(&seg_btn_crossdoc);
    seg_track.addSubview(&seg_btn_freetext);
    root_view.addSubview(&seg_track);

    // --- Results ScrollView (Tabs 0, 1, 2) ---
    let scroll_view = NSScrollView::initWithFrame(
        mtm.alloc::<NSScrollView>(),
        rect(0.0, 144.0, PANEL_DEFAULT_W, 500.0),
    );
    scroll_view.setHasVerticalScroller(true);
    scroll_view.setAutohidesScrollers(true);
    scroll_view.setDrawsBackground(false);
    scroll_view.contentView().setDrawsBackground(false);
    scroll_view.setBorderType(NSBorderType::NoBorder);
    root_view.addSubview(&scroll_view);

    // --- Free-Text Proofreader (Tab 3) ---
    let freetext_container =
        FlippedView::new_with_frame(rect(0.0, 144.0, PANEL_DEFAULT_W, 500.0), mtm);
    freetext_container.setHidden(true);

    let freetext_card =
        FlippedView::new_with_frame(rect(14.0, 4.0, PANEL_DEFAULT_W - 28.0, 480.0), mtm);
    let (freetext_hint, _) = make_wrapping_label(
        ui_design::TEXT_HINT,
        12.5,
        false,
        &NSColor::secondaryLabelColor(),
        PANEL_DEFAULT_W - 56.0,
        mtm,
    );
    freetext_card.addSubview(&freetext_hint);

    let freetext_scroll = NSScrollView::initWithFrame(
        mtm.alloc::<NSScrollView>(),
        rect(12.0, 48.0, PANEL_DEFAULT_W - 52.0, 360.0),
    );
    freetext_scroll.setHasVerticalScroller(true);
    freetext_scroll.setAutohidesScrollers(true);
    freetext_scroll.setDrawsBackground(false);
    freetext_scroll.contentView().setDrawsBackground(false);
    freetext_scroll.setBorderType(NSBorderType::NoBorder);

    let freetext_view = NSTextView::initWithFrame(
        mtm.alloc::<NSTextView>(),
        rect(0.0, 0.0, PANEL_DEFAULT_W - 52.0, 360.0),
    );
    freetext_view.setEditable(true);
    freetext_view.setSelectable(true);
    freetext_view.setRichText(false);
    freetext_view.setDrawsBackground(false);
    freetext_view.setFont(Some(&NSFont::systemFontOfSize(14.0)));
    freetext_view.setTextContainerInset(NSSize::new(6.0, 8.0));
    freetext_scroll.setDocumentView(Some(&freetext_view));
    freetext_card.addSubview(&freetext_scroll);

    let freetext_paste_btn = make_blank_button(
        controller.as_target(),
        sel!(onPasteFreeText:),
        rect(12.0, 420.0, 96.0, 30.0),
        mtm,
    );
    let freetext_clear_btn = make_blank_button(
        controller.as_target(),
        sel!(onClearFreeText:),
        rect(114.0, 420.0, 46.0, 30.0),
        mtm,
    );
    let freetext_run_btn = make_blank_button(
        controller.as_target(),
        sel!(onRunFreeText:),
        rect(220.0, 420.0, 122.0, 30.0),
        mtm,
    );
    freetext_card.addSubview(&freetext_paste_btn);
    freetext_card.addSubview(&freetext_clear_btn);
    freetext_card.addSubview(&freetext_run_btn);
    freetext_container.addSubview(&freetext_card);
    root_view.addSubview(&freetext_container);

    // --- Prominent Semantic Floating Toast (Elevated above Footer, Multi-line Safe) ---
    let toast_box = FlippedView::new_with_frame(
        rect(12.0, 620.0, PANEL_DEFAULT_W - 24.0, 46.0),
        mtm,
    );
    toast_box.setWantsLayer(true);
    toast_box.setHidden(true);

    let toast_accent = NSView::initWithFrame(mtm.alloc::<NSView>(), rect(0.0, 0.0, 4.5, 46.0));
    toast_accent.setWantsLayer(true);
    toast_box.addSubview(&toast_accent);

    let toast_icon = NSButton::initWithFrame(mtm.alloc::<NSButton>(), rect(12.0, 13.0, 20.0, 20.0));
    toast_icon.setBordered(false);
    toast_icon.setEnabled(false);
    toast_box.addSubview(&toast_icon);

    let toast_label = NSTextField::wrappingLabelWithString(&NSString::from_str(""), mtm);
    toast_label.setFont(Some(&NSFont::systemFontOfSize_weight(
        12.0,
        unsafe { NSFontWeightSemibold },
    )));
    toast_label.setSelectable(false);
    toast_box.addSubview(&toast_label);

    let toast_close = make_blank_button(
        controller.as_target(),
        sel!(onDismissToast:),
        rect(PANEL_DEFAULT_W - 52.0, 12.0, 22.0, 22.0),
        mtm,
    );
    if let Some(img) = sf_symbol_sized("xmark", "ปิด", 10.5) {
        toast_close.setImage(Some(&img));
    }
    toast_box.addSubview(&toast_close);
    root_view.addSubview(&toast_box);

    let footer_bar =
        FlippedView::new_with_frame(rect(0.0, 690.0, PANEL_DEFAULT_W, FOOTER_H), mtm);
    footer_bar.setWantsLayer(true);
    let footer_sep =
        NSView::initWithFrame(mtm.alloc::<NSView>(), rect(0.0, 0.0, PANEL_DEFAULT_W, 1.0));
    footer_sep.setWantsLayer(true);
    footer_bar.addSubview(&footer_sep);

    let footer_dot = NSView::initWithFrame(mtm.alloc::<NSView>(), rect(14.0, 13.5, 7.0, 7.0));
    footer_dot.setWantsLayer(true);
    set_layer_bg(&footer_dot, &rgb(0.06, 0.64, 0.46, 1.0));
    set_layer_radius(&footer_dot, 3.5);
    footer_bar.addSubview(&footer_dot);

    let footer_file = make_single_label(
        "พร้อมตรวจออฟไลน์",
        11.0,
        true,
        &NSColor::labelColor(),
        mtm,
    );
    footer_bar.addSubview(&footer_file);

    let footer_meta = make_single_label(
        &format!("DocChecker TH  {}", env!("CARGO_PKG_VERSION")),
        10.5,
        false,
        &NSColor::secondaryLabelColor(),
        mtm,
    );
    footer_meta.setAlignment(NSTextAlignment::Right);
    footer_bar.addSubview(&footer_meta);
    root_view.addSubview(&footer_bar);

    // --- Drag & Drop Highlight Overlay ---
    let drop_overlay = FlippedView::new_with_frame(
        rect(12.0, HEADER_H + 8.0, PANEL_DEFAULT_W - 24.0, 600.0),
        mtm,
    );
    drop_overlay.setWantsLayer(true);
    drop_overlay.setHidden(true);
    let drop_label = make_single_label(
        "ปล่อยเพื่อตรวจทันที\n1 ไฟล์ = ตรวจละเอียด L1–L3 · หลายไฟล์ = ตรวจข้ามเอกสาร L4",
        12.5,
        true,
        &NSColor::labelColor(),
        mtm,
    );
    drop_label.setAlignment(NSTextAlignment::Center);
    drop_label.setLineBreakMode(NSLineBreakMode::ByWordWrapping);
    drop_overlay.addSubview(&drop_label);
    root_view.addSubview(&drop_overlay);

    panel.setContentView(Some(&root_view));

    // 2. Menu Bar Icon
    let status_bar = NSStatusBar::systemStatusBar();
    let status_item = status_bar.statusItemWithLength(NSVariableStatusItemLength);
    if let Some(btn) = status_item.button(mtm) {
        btn.setToolTip(Some(&NSString::from_str("DocChecker TH · คลิกเพื่อเปิดหรือซ่อน คลิกขวาเพื่อดูเมนู")));
        let icon_data = NSData::with_bytes(TRAY_ICON_BYTES);
        if let Some(img) = NSImage::initWithData(mtm.alloc::<NSImage>(), &icon_data) {
            img.setSize(NSSize::new(18.0, 18.0));
            img.setTemplate(true);
            btn.setImage(Some(&img));
        }
        unsafe {
            btn.setTarget(Some(controller.as_target()));
            btn.setAction(Some(sel!(onStatusBarClick:)));
        }
        btn.sendActionOn(NSEventMask::LeftMouseUp | NSEventMask::RightMouseUp);
    }

    let tray_menu = build_tray_menu(&controller, mtm);

    let active_source_key = Arc::new(Mutex::new(None::<String>));
    let last_office_app = Arc::new(Mutex::new(None::<ActiveAppKind>));
    let auto_follow_apps = Arc::new(AtomicBool::new(true));
    let panel_visible_flag = Arc::new(AtomicBool::new(true));
    let is_syncing = Arc::new(AtomicBool::new(false));
    let is_ai_running = Arc::new(AtomicBool::new(false));
    let engine_for_warmup = Arc::clone(&engine);

    *controller.ivars().ui.borrow_mut() = Some(UiInternals {
        engine,
        panel,
        status_item,
        tray_menu,
        root_view,
        drop_overlay,
        drop_label,
        header_bar,
        header_sep,
        brand_title,
        format_badge,
        pin_btn,
        export_btn,
        clip_btn,
        theme_btn,
        settings_btn,
        hide_btn,
        detect_btn,
        pick_btn,
        refresh_btn,
        mode_track,
        mode_btn_master,
        mode_btn_external,
        mode_btn_general,
        seg_track,
        seg_btn_consistency,
        seg_btn_spelling,
        seg_btn_crossdoc,
        seg_btn_freetext,
        scroll_view,
        freetext_container,
        freetext_card,
        freetext_hint,
        freetext_scroll,
        freetext_view,
        freetext_paste_btn,
        freetext_clear_btn,
        freetext_run_btn,
        toast_box,
        toast_accent,
        toast_icon,
        toast_label,
        toast_close,
        toast_tone: ToastTone::Info,
        footer_bar,
        footer_sep,
        footer_dot,
        footer_file,
        footer_meta,
        settings: None,
        summary_popup: None,
        active_tab: 0,
        category_filter: None,
        visible_card_limit: 25,
        dirty_cards: false,
        last_workspace_check: Arc::new(Mutex::new(
            std::time::Instant::now() - Duration::from_secs(10),
        )),
        is_dark: false,
        always_on_top: true,
        sync_mode_label: "4-Layer Sync".to_string(),
        active_source_key: Arc::clone(&active_source_key),
        last_office_app: Arc::clone(&last_office_app),
        auto_follow_apps: Arc::clone(&auto_follow_apps),
        panel_visible_flag: Arc::clone(&panel_visible_flag),
        is_syncing: Arc::clone(&is_syncing),
        is_ai_running,
        actions: Vec::new(),
        settings_actions: Vec::new(),
        status_gen: 0,
    });

    controller.apply_theme_appearance();
    controller.update_chrome_styles();
    controller.relayout_main_window();
    controller.rebuild_cards();
    controller.show_panel();

    std::thread::Builder::new()
        .name("docchecker-warmup".to_string())
        .spawn(move || {
            engine_for_warmup.ensure_dictionary_loaded();
            DispatchQueue::main().exec_async(|| {
                with_main_controller(|ctrl| ctrl.sync_active_office_doc_async(false));
            });
        })
        .ok();

    // ประหยัดพลังงานสูงสุด (0% CPU / 0 wakeups ตอนว่าง):
    // เลิกใช้ Polling Loop 3.8s ที่เรียก osascript ตลอดเวลา เปลี่ยนเป็น Event-Driven NSWorkspace Notification แท้ 100%
    let ws = NSWorkspace::sharedWorkspace();
    let ws_nc = ws.notificationCenter();
    unsafe {
        ws_nc.addObserver_selector_name_object(
            &controller,
            sel!(onWorkspaceAppActivated:),
            Some(NSWorkspaceDidActivateApplicationNotification),
            None,
        );
    }

    let initial_shortcuts = controller
        .with_ui(|ui| ui.engine.shortcut_config())
        .unwrap_or_default();

    MAIN_CONTROLLER.with(|cell| {
        *cell.borrow_mut() = Some(controller);
    });

    // ลงทะเบียน Global Hotkeys บน macOS ผ่าน Carbon HIToolbox (กิน CPU 0.0%, ไม่ต้องขอสิทธิ์ Accessibility)
    let _ = install_and_apply_macos_hotkeys(&initial_shortcuts, |action| {
        with_main_controller(|ctrl| match action {
            ShortcutAction::ToggleWindow => ctrl.toggle_panel(),
            ShortcutAction::DetectActiveDoc => {
                ctrl.on_detect_active_app(sel!(onDetectActiveApp:), None);
            }
            ShortcutAction::CheckClipboard => {
                ctrl.on_quick_clipboard_check(sel!(onQuickClipboardCheck:), None);
            }
        });
    });

    app.run();
}

fn install_standard_edit_menu(app: &NSApplication, controller: &AppController, mtm: MainThreadMarker) {
    let main_menu = NSMenu::initWithTitle(mtm.alloc::<NSMenu>(), &NSString::from_str("MainMenu"));
    let app_item = NSMenuItem::new(mtm);
    let app_menu = NSMenu::initWithTitle(mtm.alloc::<NSMenu>(), &NSString::from_str("DocChecker TH"));
    for (title, action, key) in [
        ("ตั้งค่า…", sel!(onOpenSettings:), ","),
        ("แสดง / ซ่อนหน้าต่าง", sel!(onMenuToggle:), ""),
        ("ออกจาก DocChecker TH", sel!(onQuit:), "q"),
    ] {
        let item = unsafe {
            NSMenuItem::initWithTitle_action_keyEquivalent(
                mtm.alloc::<NSMenuItem>(), &NSString::from_str(title),
                Some(action), &NSString::from_str(key),
            )
        };
        unsafe { item.setTarget(Some(controller.as_target())) };
        app_menu.addItem(&item);
    }
    app_item.setSubmenu(Some(&app_menu));
    main_menu.addItem(&app_item);
    let edit_item = unsafe {
        NSMenuItem::initWithTitle_action_keyEquivalent(
            mtm.alloc::<NSMenuItem>(),
            &NSString::from_str("Edit"),
            None,
            &NSString::from_str(""),
        )
    };
    let edit_menu = NSMenu::initWithTitle(mtm.alloc::<NSMenu>(), &NSString::from_str("Edit"));

    let items: &[(&str, objc2::runtime::Sel, &str)] = &[
        ("Undo", sel!(undo:), "z"),
        ("Redo", sel!(redo:), "Z"),
        ("Cut", sel!(cut:), "x"),
        ("Copy", sel!(copy:), "c"),
        ("Paste", sel!(paste:), "v"),
        ("Select All", sel!(selectAll:), "a"),
    ];
    for &(title, action, key) in items {
        let mi = unsafe {
            NSMenuItem::initWithTitle_action_keyEquivalent(
                mtm.alloc::<NSMenuItem>(),
                &NSString::from_str(title),
                Some(action),
                &NSString::from_str(key),
            )
        };
        edit_menu.addItem(&mi);
    }
    edit_item.setSubmenu(Some(&edit_menu));
    main_menu.addItem(&edit_item);
    app.setMainMenu(Some(&main_menu));
}

// ============================================================================
// Studio Minimalist Palette & Native Flat Controls
// ============================================================================

type Palette = ui_design::Palette<Retained<NSColor>>;

impl Palette {
    fn for_mode(is_dark: bool) -> Self {
        Self::new(is_dark, |r, g, b, a| rgb(r.into(), g.into(), b.into(), a.into()))
    }
}

fn infer_toast_tone(msg: &str) -> ToastTone {
    if msg.contains("ไม่สำเร็จ")
        || msg.contains("ผิดพลาด")
        || msg.contains("ปฏิเสธสิทธิ์")
        || msg.contains("ไม่รองรับ")
        || msg.contains("ไม่สามารถ")
    {
        return ToastTone::Error;
    }
    if msg.contains("ไม่พบ")
        || msg.contains("กรุณา")
        || msg.contains("ยังไม่ได้")
        || msg.contains("เป็นสูตร")
        || msg.contains("ว่างเปล่า")
    {
        return ToastTone::Warning;
    }
    if msg.starts_with("AI") || msg.contains("ด้วย AI") {
        return ToastTone::Ai;
    }
    if msg.contains("สำเร็จ")
        || msg.contains("เรียบร้อย")
        || msg.contains("เสร็จ")
        || msg.contains("แล้ว")
    {
        return ToastTone::Success;
    }
    ToastTone::Info
}

/// ชุดสีคอนทราสต์สูงสำหรับ Semantic Floating Toast (Light & Dark)
fn toast_colors(
    tone: ToastTone,
    is_dark: bool,
) -> (
    Retained<NSColor>,
    Retained<NSColor>,
    Retained<NSColor>,
    Retained<NSColor>,
    &'static str,
) {
    match (tone, is_dark) {
        (ToastTone::Warning, false) => (
            rgb(1.0, 0.975, 0.88, 1.0),    // Warm vivid amber surface
            rgb(0.88, 0.54, 0.04, 1.0),    // Crisp amber border
            rgb(0.85, 0.47, 0.02, 1.0),    // Accent stripe & icon
            rgb(0.36, 0.19, 0.01, 1.0),    // Deep readable amber-brown ink
            "exclamationmark.triangle.fill",
        ),
        (ToastTone::Warning, true) => (
            rgb(0.22, 0.16, 0.05, 0.98),
            rgb(0.95, 0.68, 0.15, 0.90),
            rgb(0.98, 0.75, 0.18, 1.0),
            rgb(1.0, 0.95, 0.82, 1.0),
            "exclamationmark.triangle.fill",
        ),
        (ToastTone::Error, false) => (
            rgb(1.0, 0.935, 0.94, 1.0),
            rgb(0.85, 0.20, 0.24, 1.0),
            rgb(0.80, 0.14, 0.18, 1.0),
            rgb(0.45, 0.06, 0.09, 1.0),
            "xmark.circle.fill",
        ),
        (ToastTone::Error, true) => (
            rgb(0.24, 0.08, 0.10, 0.98),
            rgb(0.96, 0.36, 0.38, 0.92),
            rgb(0.98, 0.44, 0.44, 1.0),
            rgb(1.0, 0.90, 0.91, 1.0),
            "xmark.circle.fill",
        ),
        (ToastTone::Success, false) => (
            rgb(0.91, 0.99, 0.95, 1.0),
            rgb(0.08, 0.64, 0.44, 1.0),
            rgb(0.04, 0.56, 0.38, 1.0),
            rgb(0.02, 0.28, 0.19, 1.0),
            "checkmark.circle.fill",
        ),
        (ToastTone::Success, true) => (
            rgb(0.06, 0.20, 0.15, 0.98),
            rgb(0.22, 0.82, 0.60, 0.88),
            rgb(0.32, 0.88, 0.68, 1.0),
            rgb(0.88, 1.0, 0.95, 1.0),
            "checkmark.circle.fill",
        ),
        (ToastTone::Ai, false) => (
            rgb(0.935, 0.925, 1.0, 1.0),
            rgb(0.42, 0.35, 0.92, 1.0),
            rgb(0.36, 0.28, 0.88, 1.0),
            rgb(0.18, 0.13, 0.48, 1.0),
            "sparkles",
        ),
        (ToastTone::Ai, true) => (
            rgb(0.14, 0.12, 0.28, 0.98),
            rgb(0.60, 0.55, 1.0, 0.90),
            rgb(0.68, 0.64, 1.0, 1.0),
            rgb(0.94, 0.93, 1.0, 1.0),
            "sparkles",
        ),
        (ToastTone::Info, false) => (
            rgb(0.93, 0.965, 1.0, 1.0),
            rgb(0.18, 0.45, 0.92, 1.0),
            rgb(0.14, 0.39, 0.90, 1.0),
            rgb(0.08, 0.20, 0.44, 1.0),
            "info.circle.fill",
        ),
        (ToastTone::Info, true) => (
            rgb(0.08, 0.15, 0.26, 0.98),
            rgb(0.38, 0.66, 1.0, 0.88),
            rgb(0.45, 0.72, 1.0, 1.0),
            rgb(0.90, 0.95, 1.0, 1.0),
            "info.circle.fill",
        ),
    }
}

fn build_tray_menu(controller: &AppController, mtm: MainThreadMarker) -> Retained<NSMenu> {
    let menu = NSMenu::initWithTitle(mtm.alloc::<NSMenu>(), &NSString::from_str("DocChecker TH"));

    let add_item = |title: &str, action: objc2::runtime::Sel| {
        let item = unsafe {
            NSMenuItem::initWithTitle_action_keyEquivalent(
                mtm.alloc::<NSMenuItem>(),
                &NSString::from_str(title),
                Some(action),
                &NSString::from_str(""),
            )
        };
        unsafe {
            item.setTarget(Some(controller.as_target()));
        }
        menu.addItem(&item);
    };

    add_item("แสดง / ซ่อนหน้าต่าง DocChecker TH", sel!(onMenuToggle:));
    add_item(
        "ตรวจเอกสารที่เปิดอยู่ (Word / Excel / PPT / PDF)",
        sel!(onDetectActiveApp:),
    );
    add_item("ตรวจข้อความจากคลิปบอร์ดทันที", sel!(onQuickClipboardCheck:));
    add_item("เปิดไฟล์ / โฟลเดอร์โครงการ (L4)...", sel!(onPickFile:));
    add_item("✨ ตรวจลึกด้วย AI API", sel!(onRunAiFromMenu:));
    menu.addItem(&NSMenuItem::separatorItem(mtm));
    add_item("คัดลอกรายงานสรุปผลตรวจ (Markdown)", sel!(onCopyReportMarkdown:));
    add_item("บันทึกรายงานสรุปเป็นไฟล์ (.md)...", sel!(onSaveReportMarkdown:));
    add_item("โหมด: หน่วยงานของฉัน (Master + 4 ชั้น)", sel!(onSelectModeMaster:));
    add_item("โหมด: เอกสารหน่วยงานอื่น (ระบบเสียงข้างมาก)", sel!(onSelectModeExternal:));
    add_item("โหมด: เอกสารทั่วไป (ธุรกิจ / บทความ / Excel)", sel!(onSelectModeGeneral:));
    add_item("เปิดตั้งค่าสิทธิ์ Accessibility (กระโดดหน้า PDF)...", sel!(onOpenAccessibility:));
    menu.addItem(&NSMenuItem::separatorItem(mtm));
    add_item("ตั้งค่า DocChecker TH…", sel!(onOpenSettings:));
    add_item(MENU_ONLY_TITLE, sel!(onToggleMenuOnly:));
    if let Some(item) = menu.itemAtIndex(menu.numberOfItems() - 1) {
        item.setTag(DOCK_MENU_TAG);
        item.setState((NSApplication::sharedApplication(mtm).activationPolicy()
            == NSApplicationActivationPolicy::Accessory) as isize);
    }
    menu.addItem(&NSMenuItem::separatorItem(mtm));
    add_item("ออกจาก DocChecker TH", sel!(onQuit:));

    menu
}

fn build_empty_state_card(
    width: f64,
    is_clean: bool,
    title: &str,
    subtitle: &str,
    palette: &Palette,
    mtm: MainThreadMarker,
) -> Retained<FlippedView> {
    let card = FlippedView::new_with_frame(rect(0.0, 0.0, width, 150.0), mtm);
    style_card_layer(&card, palette);

    if is_clean {
        let icon_btn = NSButton::initWithFrame(
            mtm.alloc::<NSButton>(),
            rect((width - 36.0) / 2.0, 22.0, 36.0, 36.0),
        );
        icon_btn.setBordered(false);
        icon_btn.setEnabled(false);
        if let Some(img) = sf_symbol_sized("checkmark.circle.fill", title, 26.0) {
            icon_btn.setImage(Some(&img));
        }
        icon_btn.setContentTintColor(Some(&palette.ok_ink));
        card.addSubview(&icon_btn);
    } else {
        let iv = NSImageView::initWithFrame(
            mtm.alloc::<NSImageView>(),
            rect((width - 54.0) / 2.0, 24.0, 54.0, 54.0),
        );
        if let Some(img) = sf_symbol_sized("doc.text.magnifyingglass", title, 33.0) {
            iv.setImage(Some(&img));
            iv.setContentTintColor(Some(&palette.accent));
        }
        set_layer_bg(&iv, &palette.accent_soft);
        set_layer_radius(&iv, 15.0);
        card.addSubview(&iv);
    }

    let inner_w = width - 36.0;
    let top = if is_clean { 66.0 } else { 90.0 };
    let title_size = if is_clean { 14.0 } else { 17.0 };
    let (t_lbl, th) = make_wrapping_label(title, title_size, true, &palette.ink_primary, inner_w, mtm);
    t_lbl.setAlignment(NSTextAlignment::Center);
    t_lbl.setFrame(rect(18.0, top, inner_w, th));
    card.addSubview(&t_lbl);

    let (s_lbl, sh) =
        make_wrapping_label(subtitle, 13.0, false, &palette.ink_secondary, inner_w, mtm);
    s_lbl.setAlignment(NSTextAlignment::Center);
    s_lbl.setFrame(rect(18.0, top + th + 6.0, inner_w, sh));
    card.addSubview(&s_lbl);

    card.setFrameSize(NSSize::new(width, top + th + 6.0 + sh + 20.0));
    card
}

fn position_format_badge(ui: &UiInternals) {
    let badge = &ui.format_badge;
    if badge.stringValue().length() == 0 {
        return;
    }
    badge.sizeToFit();
    let w = (badge.frame().size.width + 6.0).max(40.0);
    badge.setFrame(rect(174.0, 16.0, w, 18.0));
    badge.setHidden(180.0 + w > ui.pin_btn.frame().origin.x);
}

fn make_input_field(
    placeholder: &str,
    frame: NSRect,
    mtm: MainThreadMarker,
) -> Retained<NSTextField> {
    let field = NSTextField::textFieldWithString(&NSString::from_str(""), mtm);
    field.setPlaceholderString(Some(&NSString::from_str(placeholder)));
    field.setFont(Some(&NSFont::systemFontOfSize(12.0)));
    field.setFrame(frame);
    field
}

fn make_blank_button(
    target: &AnyObject,
    action: objc2::runtime::Sel,
    frame: NSRect,
    mtm: MainThreadMarker,
) -> Retained<NSButton> {
    let btn = NSButton::initWithFrame(mtm.alloc::<NSButton>(), frame);
    btn.setBordered(false);
    btn.setWantsLayer(true);
    unsafe {
        btn.setTarget(Some(target));
        btn.setAction(Some(action));
    }
    btn
}

fn make_toolbar_icon_btn(
    symbol: &str,
    tooltip: &str,
    controller: &AppController,
    action: objc2::runtime::Sel,
    mtm: MainThreadMarker,
) -> Retained<NSButton> {
    let btn = NSButton::initWithFrame(mtm.alloc::<NSButton>(), rect(0.0, 0.0, 28.0, 28.0));
    btn.setBordered(false);
    btn.setWantsLayer(true);
    btn.setBezelStyle(NSBezelStyle::AccessoryBarAction);
    if let Some(img) = sf_symbol_sized(symbol, tooltip, 13.0) {
        btn.setImage(Some(&img));
    }
    btn.setToolTip(Some(&NSString::from_str(tooltip)));
    unsafe {
        btn.setTarget(Some(controller.as_target()));
        btn.setAction(Some(action));
    }
    btn
}

#[allow(clippy::too_many_arguments)]
fn style_flat_button(
    btn: &NSButton,
    title: &str,
    font_size: f64,
    semibold: bool,
    bg: &NSColor,
    fg: &NSColor,
    border: Option<&NSColor>,
    radius: f64,
) {
    btn.setBordered(false);
    btn.setWantsLayer(true);
    let attr = make_attributed_title(title, font_size, semibold, fg);
    btn.setAttributedTitle(&attr);
    set_layer_bg(btn, bg);
    set_layer_radius(btn, radius);
    if let Some(bcol) = border {
        set_layer_border(btn, bcol, 1.0);
    } else if let Some(layer) = btn.layer() {
        layer.setBorderWidth(0.0);
    }
}

#[allow(clippy::too_many_arguments)]
fn make_chip_button(
    title: &str,
    tag: isize,
    target: &AnyObject,
    action: objc2::runtime::Sel,
    bg: &NSColor,
    fg: &NSColor,
    border: Option<&NSColor>,
    radius: f64,
    mtm: MainThreadMarker,
) -> Retained<NSButton> {
    let btn = make_blank_button(target, action, rect(0.0, 0.0, 60.0, 24.0), mtm);
    btn.setTag(tag);
    style_flat_button(&btn, title, 11.5, true, bg, fg, border, radius);
    btn.sizeToFit();
    let f = btn.frame();
    btn.setFrameSize(NSSize::new((f.size.width + 18.0).max(46.0), 24.0));
    btn
}

fn make_text_link_button(
    title: &str,
    tag: isize,
    target: &AnyObject,
    action: objc2::runtime::Sel,
    fg: &NSColor,
    mtm: MainThreadMarker,
) -> Retained<NSButton> {
    let btn = make_blank_button(target, action, rect(0.0, 0.0, 60.0, 22.0), mtm);
    btn.setTag(tag);
    style_flat_button(
        &btn,
        title,
        11.5,
        true,
        &NSColor::clearColor(),
        fg,
        None,
        6.0,
    );
    btn.sizeToFit();
    let f = btn.frame();
    btn.setFrameSize(NSSize::new(f.size.width + 10.0, 22.0));
    btn
}

fn make_attributed_title(
    title: &str,
    font_size: f64,
    semibold: bool,
    color: &NSColor,
) -> Retained<NSAttributedString> {
    let weight = if semibold {
        unsafe { NSFontWeightMedium }
    } else {
        unsafe { NSFontWeightRegular }
    };
    let font = NSFont::systemFontOfSize_weight(font_size, weight);
    let keys = [unsafe { NSFontAttributeName }, unsafe {
        NSForegroundColorAttributeName
    }];
    let font_obj: &AnyObject = &font;
    let color_obj: &AnyObject = color;
    let objs = [font_obj, color_obj];
    let attrs = NSDictionary::from_slices(&keys, &objs);
    unsafe {
        NSAttributedString::initWithString_attributes(
            NSAttributedString::alloc(),
            &NSString::from_str(title),
            Some(&attrs),
        )
    }
}

fn make_single_label(
    text: &str,
    size: f64,
    semibold: bool,
    color: &NSColor,
    mtm: MainThreadMarker,
) -> Retained<NSTextField> {
    let lbl = NSTextField::labelWithString(&NSString::from_str(text), mtm);
    let weight = if semibold {
        unsafe { NSFontWeightSemibold }
    } else {
        unsafe { NSFontWeightRegular }
    };
    lbl.setFont(Some(&NSFont::systemFontOfSize_weight(size, weight)));
    lbl.setTextColor(Some(color));
    lbl.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
    lbl
}

fn make_wrapping_label(
    text: &str,
    size: f64,
    semibold: bool,
    color: &NSColor,
    max_width: f64,
    mtm: MainThreadMarker,
) -> (Retained<NSTextField>, f64) {
    let lbl = NSTextField::wrappingLabelWithString(&NSString::from_str(text), mtm);
    let weight = if semibold {
        unsafe { NSFontWeightSemibold }
    } else {
        unsafe { NSFontWeightRegular }
    };
    lbl.setFont(Some(&NSFont::systemFontOfSize_weight(size, weight)));
    lbl.setTextColor(Some(color));
    lbl.setSelectable(true);
    lbl.setPreferredMaxLayoutWidth(max_width);
    let fit = lbl.sizeThatFits(NSSize::new(max_width, 10_000.0));
    (lbl, fit.height.ceil().max(16.0))
}

fn style_card_layer(view: &NSView, palette: &Palette) {
    view.setWantsLayer(true);
    if let Some(layer) = view.layer() {
        layer.setCornerRadius(12.0);
        layer.setMasksToBounds(true);
        layer.setBorderWidth(1.0);
        layer.setBackgroundColor(Some(&palette.card_bg.CGColor()));
        layer.setBorderColor(Some(&palette.card_border.CGColor()));
    }
}

fn set_layer_bg(view: &NSView, color: &NSColor) {
    view.setWantsLayer(true);
    if let Some(layer) = view.layer() {
        layer.setBackgroundColor(Some(&color.CGColor()));
    }
}

fn set_layer_border(view: &NSView, color: &NSColor, width: f64) {
    view.setWantsLayer(true);
    if let Some(layer) = view.layer() {
        layer.setBorderWidth(width);
        layer.setBorderColor(Some(&color.CGColor()));
    }
}

fn set_layer_radius(view: &NSView, radius: f64) {
    view.setWantsLayer(true);
    if let Some(layer) = view.layer() {
        layer.setCornerRadius(radius);
        layer.setMasksToBounds(true);
    }
}

/// สร้าง SF Symbol ขนาดและน้ำหนักเส้นพอดีตา (ไม่ใหญ่เทอะทะ)
fn sf_symbol_sized(name: &str, desc: &str, point_size: f64) -> Option<Retained<NSImage>> {
    let base = NSImage::imageWithSystemSymbolName_accessibilityDescription(
        &NSString::from_str(name),
        Some(&NSString::from_str(desc)),
    )?;
    let cfg = NSImageSymbolConfiguration::configurationWithPointSize_weight(point_size, unsafe {
        NSFontWeightMedium
    });
    base.imageWithSymbolConfiguration(&cfg).or(Some(base))
}

#[inline]
fn rect(x: f64, y: f64, w: f64, h: f64) -> NSRect {
    NSRect::new(NSPoint::new(x, y), NSSize::new(w, h))
}

#[inline]
fn rgb(r: f64, g: f64, b: f64, a: f64) -> Retained<NSColor> {
    NSColor::colorWithSRGBRed_green_blue_alpha(r, g, b, a)
}

fn section_key(sec: SectionType) -> &'static str {
    match sec {
        SectionType::Header => "header",
        SectionType::Body => "body",
        SectionType::Table => "table",
        SectionType::Footer => "footer",
    }
}

fn format_int_commas(n: usize) -> String {
    let s = n.to_string();
    let bytes = s.as_bytes();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, &b) in bytes.iter().enumerate() {
        if i > 0 && (bytes.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(b as char);
    }
    out
}

fn apply_core_fields_to_profile(s: &SettingsWidgets, profile: &mut MasterProfile) {
    profile.set_audit_mode(s.audit_mode_state);

    let org_raw = s.official_org.stringValue().to_string();
    profile.official_organization = {
        let t = org_raw.trim();
        if t.is_empty() {
            None
        } else {
            Some(t.to_string())
        }
    };

    let code_raw = s.agency_code.stringValue().to_string();
    profile.agency_code = {
        let t = code_raw.trim();
        if t.is_empty() {
            None
        } else {
            Some(t.to_string())
        }
    };

    let addr_raw = s.agency_address.stringValue().to_string();
    profile.agency_address = {
        let t = addr_raw.trim();
        if t.is_empty() {
            None
        } else {
            Some(t.to_string())
        }
    };

    profile.deprecated_organizations = s
        .deprecated_orgs
        .stringValue()
        .to_string()
        .split([',', '\n', ';'])
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(ToString::to_string)
        .collect();

    profile.current_fiscal_year = s
        .fiscal_year
        .stringValue()
        .to_string()
        .trim()
        .parse::<u16>()
        .ok();
    profile.current_academic_year = s
        .academic_year
        .stringValue()
        .to_string()
        .trim()
        .parse::<u16>()
        .ok();

    let sem_raw = s.semester.stringValue().to_string();
    profile.current_semester = {
        let t = sem_raw.trim();
        if t.is_empty() {
            None
        } else {
            Some(t.to_string())
        }
    };

    profile.executives = s
        .executives
        .stringValue()
        .to_string()
        .split([';', '\n'])
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(|entry| {
            let mut parts = entry.splitn(2, '|');
            let full_name = parts.next().unwrap_or("").trim().to_string();
            let title = parts.next().unwrap_or("").trim().to_string();
            ExecutiveProfile {
                full_name,
                title,
                aliases: Vec::new(),
            }
        })
        .collect();
}

fn sync_shortcut_inputs_into_state(s: &mut SettingsWidgets) {
    for (i, action) in ShortcutAction::all().iter().enumerate() {
        let typed = s.shortcut_rows[i]
            .key_input
            .stringValue()
            .to_string()
            .trim()
            .to_ascii_uppercase();
        if !typed.is_empty() {
            let spec = s.shortcut_state.get_mut(*action);
            spec.key = if typed == "SPACE" {
                "Space".to_string()
            } else {
                typed
            };
        }
    }
}

fn read_ai_config_from_settings(s: &SettingsWidgets) -> AiConfig {
    let api_key = s.ai_key_input.stringValue().to_string().trim().to_string();
    let model = s.ai_model_input.stringValue().to_string().trim().to_string();
    let custom_endpoint = s
        .ai_endpoint_input
        .stringValue()
        .to_string()
        .trim()
        .to_string();
    let extra_instructions = s
        .ai_extra_input
        .stringValue()
        .to_string()
        .trim()
        .to_string();

    AiConfig {
        enabled: s.ai_enabled_state,
        auto_run_after_local: s.ai_auto_state,
        provider: s.ai_provider_state,
        api_key,
        model: if model.is_empty() {
            s.ai_provider_state.default_model().to_string()
        } else {
            model
        },
        custom_endpoint,
        extra_instructions,
    }
}
