//! DocChecker TH — 100% Pure Rust Native macOS Companion สำหรับตรวจทานเอกสารราชการไทย (`.docx`)
//!
//! ไร้ WebView / ไร้ HTML-CSS-JS / ไร้ Node.js — เขียนด้วย Rust ล้วนทั้งระบบ
//! ตั้งแต่ OOXML Parser, Thai NLP Engine ไปจนถึง Native macOS AppKit UI

pub mod ai_auditor;
pub mod consistency;
pub mod docx_parser;
pub mod gov_rules;
mod official_dates;
mod official;
mod official_forms;
pub mod shortcuts;
pub mod spellcheck;
pub mod universal_parser;
pub mod ui_design;
pub mod watcher;
pub mod word_bridge;

#[cfg(target_os = "macos")]
pub mod macos_hotkeys;

#[cfg(target_os = "macos")]
pub mod macos_ui;

#[cfg(target_os = "windows")]
pub mod win_icons;

#[cfg(target_os = "windows")]
pub mod win_tray;

#[cfg(target_os = "windows")]
pub mod windows_ui;

use crate::ai_auditor::{
    run_ai_cross_doc_audit, run_ai_single_doc_audit, AiConfig,
};
use crate::consistency::{
    analyze_consistency, AuditMode, ConsistencyReport, CustomMasterRule, IssueCategory,
    MasterProfile, PersonnelMember, Severity,
};
use crate::docx_parser::SectionType;
use crate::gov_rules::{analyze_cross_document_bundle, CrossDocInput, CrossDocumentReport};
use crate::shortcuts::ShortcutConfig;
use crate::spellcheck::{SpellCheckReport, SpellingIssue, ThaiSpellChecker};
use crate::universal_parser::{
    create_highlighted_pdf_copy, detect_format_from_path, human_location_label, parse_any_file,
    parse_free_text, DocumentFormat, PdfHighlightTarget,
};
use crate::watcher::DocxWatcherHandle;
use crate::word_bridge::{extract_live_blocks_for_named_doc, ActiveAppKind};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

pub const EMBEDDED_THAI_DICT: &str = include_str!("../resources/thai_dict.txt");
pub const DEFAULT_MASTER_PROFILE_JSON: &str =
    include_str!("../resources/master_profile.example.json");
pub const TRAY_ICON_BYTES: &[u8] = include_bytes!("../icons/tray-template.png");
pub const HEADER_ICON_BYTES: &[u8] = include_bytes!("../icons/header-icon.png");

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FullAnalysisResult {
    pub file_path: String,
    pub file_name: String,
    #[serde(default)]
    pub format: Option<DocumentFormat>,
    #[serde(default)]
    pub summary_label: String,
    pub analyzed_at_ms: u64,
    pub elapsed_ms: u64,
    pub block_count: usize,
    pub consistency: ConsistencyReport,
    pub spelling: SpellCheckReport,
}

/// ระดับความสำคัญของรายการสรุปสิ่งที่ต้องแก้ไข
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FixPriority {
    Urgent,
    Spelling,
    Warning,
    Info,
}

/// รายการสรุปสิ่งที่ต้องแก้ไข 1 บรรทัด (กระชับ กดกระโดดไปจุดแก้ไขได้ทันที)
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FixActionItem {
    pub priority: FixPriority,
    pub tag: String,
    pub action_text: String,
    pub location_label: String,
    pub jump_text: String,
    pub jump_section: String,
    pub jump_occurrence: usize,
    pub jump_source_part: String,
}

/// บทสรุปสิ่งที่ต้องแก้ไขทั้งฉบับ (แสดงบนสุดของแอปและคัดลอกส่งต่อได้ทันที)
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ActionableFixSummary {
    pub urgent_count: usize,
    pub warning_count: usize,
    pub info_count: usize,
    pub spelling_unique_count: usize,
    pub spelling_total_count: usize,
    pub is_clean: bool,
    pub headline: String,
    pub items: Vec<FixActionItem>,
}

impl ActionableFixSummary {
    /// แปลงสรุปสิ่งที่ต้องแก้ไขเป็นข้อความกระชับพร้อมคัดลอกส่ง LINE / บันทึกตรวจเอกสาร
    pub fn to_plain_checklist(&self, file_name: &str) -> String {
        let mut out = String::new();
        out.push_str(&format!("สรุปผลตรวจเอกสาร: {file_name}\n"));
        out.push_str(&format!("สถานะ: {}\n", self.headline));
        if self.items.is_empty() {
            out.push_str("✓ เอกสารเรียบร้อย ไม่พบจุดต้องแก้ไข\n");
            return out;
        }
        out.push_str("รายการที่ต้องแก้ไข:\n");
        for (i, item) in self.items.iter().enumerate() {
            let loc = if item.location_label.is_empty() {
                String::new()
            } else {
                format!(" ({})", item.location_label)
            };
            out.push_str(&format!(
                "{}. [{}] {}{loc}\n",
                i + 1,
                item.tag,
                item.action_text
            ));
        }
        out
    }
}

/// กลุ่มคำผิดคำเดียวกันที่พบหลายจุดในเอกสาร (รวมแสดงเป็นการ์ดเดียวกระชับไม่รกหน้าจอ)
#[derive(Debug, Clone)]
pub struct GroupedSpellingIssue<'a> {
    pub primary: &'a SpellingIssue,
    pub all_occurrences: Vec<&'a SpellingIssue>,
}

fn section_type_key(sec: SectionType) -> &'static str {
    match sec {
        SectionType::Header => "header",
        SectionType::Body => "body",
        SectionType::Table => "table",
        SectionType::Footer => "footer",
    }
}

impl FullAnalysisResult {
    /// Keep conflicting contextual suggestions separate, even for the same spelling.
    pub fn grouped_spelling_issues(&self) -> Vec<GroupedSpellingIssue<'_>> {
        let mut groups = Vec::<GroupedSpellingIssue<'_>>::new();
        let mut positions = std::collections::HashMap::new();
        for sp in &self.spelling.issues {
            let key = (sp.word.as_str(), sp.suggestions.first());
            let index = *positions.entry(key).or_insert_with(|| {
                groups.push(GroupedSpellingIssue {
                    primary: sp,
                    all_occurrences: Vec::new(),
                });
                groups.len() - 1
            });
            groups[index].all_occurrences.push(sp);
        }
        groups
    }

    /// สร้างบทสรุป "สิ่งที่ต้องแก้ไข" แบบกระชับ เรียงตามความสำคัญ (ด่วน -> คำผิด -> ควรตรวจ -> แนะนำ)
    pub fn build_fix_summary(&self) -> ActionableFixSummary {
        let mut urgent_count = 0usize;
        let mut warning_count = 0usize;
        let mut info_count = 0usize;

        for iss in &self.consistency.issues {
            match iss.severity {
                Severity::Error => urgent_count += 1,
                Severity::Warning => warning_count += 1,
                Severity::Info => info_count += 1,
            }
        }

        let grouped_spelling = self.grouped_spelling_issues();
        let spelling_unique_count = grouped_spelling.len();
        let spelling_total_count = self.spelling.issues.len();

        let mut items: Vec<FixActionItem> = Vec::new();

        // 1. ต้องแก้ด่วน (Error)
        for iss in self
            .consistency
            .issues
            .iter()
            .filter(|i| i.severity == Severity::Error)
        {
            items.push(consistency_to_fix_item(iss, FixPriority::Urgent, "ด่วน"));
        }

        // 2. คำผิดชัดเจน (จัดกลุ่มตามคำ ไม่ซ้ำซ้อน)
        for grp in &grouped_spelling {
            let sp = grp.primary;
            let count = grp.all_occurrences.len();
            let first_loc =
                human_location_label(sp.section_type, sp.block_index, &sp.source_part);
            let loc_lbl = if count > 1 {
                format!("{first_loc} · พบ {count} จุด")
            } else {
                first_loc
            };
            let action_text = if let Some(sug) = sp.suggestions.first() {
                format!("คำผิด \"{}\" → แก้เป็น \"{}\"", sp.word, sug)
            } else {
                format!("ตรวจคำว่า \"{}\"", sp.word)
            };
            items.push(FixActionItem {
                priority: FixPriority::Spelling,
                tag: "คำผิด".to_string(),
                action_text,
                location_label: loc_lbl,
                jump_text: sp.word.clone(),
                jump_section: section_type_key(sp.section_type).to_string(),
                jump_occurrence: sp.occurrence_index,
                jump_source_part: sp.source_part.clone(),
            });
        }

        // 3. ควรตรวจสอบ (Warning)
        for iss in self
            .consistency
            .issues
            .iter()
            .filter(|i| i.severity == Severity::Warning)
        {
            items.push(consistency_to_fix_item(iss, FixPriority::Warning, "ควรตรวจ"));
        }

        // 4. ข้อเสนอแนะทั่วไป (Info)
        for iss in self
            .consistency
            .issues
            .iter()
            .filter(|i| i.severity == Severity::Info)
        {
            items.push(consistency_to_fix_item(iss, FixPriority::Info, "แนะนำ"));
        }

        let is_clean = items.is_empty();
        let headline = if is_clean {
            "ไม่พบจุดที่ต้องแก้ไขในข้อความที่ตรวจได้".to_string()
        } else {
            let mut parts = Vec::new();
            if urgent_count > 0 {
                parts.push(format!("แก้ด่วน {urgent_count}"));
            }
            if spelling_unique_count > 0 {
                parts.push(format!("คำผิด {spelling_unique_count} คำ"));
            }
            if warning_count > 0 {
                parts.push(format!("ควรตรวจ {warning_count}"));
            }
            if info_count > 0 && parts.is_empty() {
                parts.push(format!("แนะนำ {info_count}"));
            }
            parts.join(" · ")
        };

        ActionableFixSummary {
            urgent_count,
            warning_count,
            info_count,
            spelling_unique_count,
            spelling_total_count,
            is_clean,
            headline,
            items,
        }
    }
}

fn consistency_to_fix_item(
    iss: &crate::consistency::ConsistencyIssue,
    priority: FixPriority,
    tag: &str,
) -> FixActionItem {
    let first_occ = iss.occurrences.first();
    let loc = first_occ
        .map(|o| {
            let base = human_location_label(o.section_type, o.block_index, &o.source_part);
            if iss.occurrences.len() > 1 {
                format!("{base} · {} จุด", iss.occurrences.len())
            } else {
                base
            }
        })
        .unwrap_or_default();

    let action_text = if let Some(exp) = &iss.expected {
        format!("{} → ควรเป็น \"{}\"", iss.title, exp)
    } else {
        iss.title.clone()
    };

    FixActionItem {
        priority,
        tag: tag.to_string(),
        action_text,
        location_label: loc,
        jump_text: first_occ
            .map(|o| o.original_text.clone())
            .unwrap_or_default(),
        jump_section: first_occ
            .map(|o| section_type_key(o.section_type).to_string())
            .unwrap_or_default(),
        jump_occurrence: first_occ.map(|o| o.occurrence_index).unwrap_or(1),
        jump_source_part: first_occ
            .map(|o| o.source_part.clone())
            .unwrap_or_default(),
    }
}

#[derive(Debug, Clone)]
struct CachedBlocks {
    file_path: String,
    file_name: String,
    format: DocumentFormat,
    summary_label: String,
    blocks: Vec<crate::docx_parser::DocumentBlock>,
}

/// เอกสาร 1 รายการในชุดตรวจข้ามเอกสาร Layer 4 (รองรับทั้งไฟล์บนเครื่อง และเอกสารที่กำลังเปิดดูสดๆ)
#[derive(Debug, Clone)]
pub enum CrossDocEntry {
    File(PathBuf),
    LiveApp {
        app: ActiveAppKind,
        source_key: String,
        display_name: String,
        blocks: Vec<crate::docx_parser::DocumentBlock>,
    },
}

impl CrossDocEntry {
    pub fn key(&self) -> String {
        match self {
            CrossDocEntry::File(p) => format!("file:{}", p.display()),
            CrossDocEntry::LiveApp { source_key, .. } => format!("live:{source_key}"),
        }
    }

    pub fn display_name(&self) -> String {
        match self {
            CrossDocEntry::File(p) => p
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("document")
                .to_string(),
            CrossDocEntry::LiveApp { display_name, .. } => display_name.clone(),
        }
    }

    pub fn source_badge(&self) -> &'static str {
        match self {
            CrossDocEntry::File(p) => detect_format_from_path(p)
                .map(|f| f.short_badge())
                .unwrap_or("FILE"),
            CrossDocEntry::LiveApp { app, .. } => app.default_format().short_badge(),
        }
    }

    pub fn is_live(&self) -> bool {
        matches!(self, CrossDocEntry::LiveApp { .. })
    }
}

// Source, analysis and AI summary change together. A new Arc identifies each
// analysis, even on re-checking a file with the same name within a millisecond.
struct DocumentReview {
    source: Arc<CachedBlocks>,
    analysis: FullAnalysisResult,
    ai_summary: Option<String>,
}

struct BundleReview {
    inputs: Arc<Vec<CrossDocInput>>,
    report: CrossDocumentReport,
}

#[derive(Default)]
struct BundleState {
    entries: Vec<CrossDocEntry>,
    revision: u64,
    review: Option<BundleReview>,
}

const STALE_REVIEW: &str = "เอกสารเปลี่ยนไปแล้ว จึงข้ามผลตรวจรอบก่อน";

/// แกนหลักของระบบ (Thread-Safe + Lazy Background Dictionary Init เพื่อเปิดแอปทันทีใน < 50ms)
pub struct DocCheckerEngine {
    spellchecker: RwLock<Option<ThaiSpellChecker>>,
    master_profile: RwLock<MasterProfile>,
    ai_config: RwLock<AiConfig>,
    shortcut_config: RwLock<ShortcutConfig>,
    watcher: Mutex<Option<DocxWatcherHandle>>,
    current: RwLock<Option<DocumentReview>>,
    bundle: RwLock<BundleState>,
    config_dir: PathBuf,
}

impl DocCheckerEngine {
    /// เปิดโครงสร้างทันทีโดยไม่บล็อก Main Thread (ค่อยโหลดพจนานุกรม 62,000 คำบน Background Thread)
    pub fn initialize_fast() -> Self {
        Self::with_config_dir(default_config_dir())
    }

    fn with_config_dir(config_dir: PathBuf) -> Self {
        let _ = fs::create_dir_all(&config_dir);

        let profile_path = config_dir.join("master_profile.json");
        let master_profile = if profile_path.exists() {
            MasterProfile::from_file(&profile_path).unwrap_or_default()
        } else {
            MasterProfile::default()
        };

        let ai_path = config_dir.join("ai_config.json");
        let ai_config = if ai_path.exists() {
            AiConfig::from_file(&ai_path).unwrap_or_default()
        } else {
            AiConfig::default()
        };

        let shortcut_path = config_dir.join("shortcuts.json");
        let shortcut_config = if shortcut_path.exists() {
            ShortcutConfig::from_file(&shortcut_path).unwrap_or_default()
        } else {
            ShortcutConfig::default()
        };

        Self {
            spellchecker: RwLock::new(None),
            master_profile: RwLock::new(master_profile),
            ai_config: RwLock::new(ai_config),
            shortcut_config: RwLock::new(shortcut_config),
            watcher: Mutex::new(None),
            current: RwLock::new(None),
            bundle: RwLock::new(BundleState::default()),
            config_dir,
        }
    }

    /// โหลดพจนานุกรม 62,109 คำแบบ Zero-Copy หากยังไม่ได้โหลด (ปลอดภัยเมื่อเรียกจาก Background Thread)
    pub fn ensure_dictionary_loaded(&self) {
        if self
            .spellchecker
            .read()
            .map(|g| g.is_some())
            .unwrap_or(false)
        {
            return;
        }
        let custom_dict_path = self.config_dir.join("custom_dict.json");
        let custom_words = fs::read_to_string(&custom_dict_path)
            .ok()
            .and_then(|s| serde_json::from_str::<Vec<String>>(&s).ok())
            .unwrap_or_default();

        let checker = ThaiSpellChecker::from_static_word_list(EMBEDDED_THAI_DICT, custom_words);
        if let Ok(mut guard) = self.spellchecker.write() {
            if guard.is_none() {
                *guard = Some(checker);
            }
        }
    }

    pub fn dictionary_size(&self) -> usize {
        self.spellchecker
            .read()
            .ok()
            .and_then(|g| g.as_ref().map(|c| c.dictionary_size()))
            .unwrap_or(62_100)
    }

    pub fn custom_words_sorted(&self) -> Vec<String> {
        self.ensure_dictionary_loaded();
        self.spellchecker
            .read()
            .ok()
            .and_then(|g| g.as_ref().map(|c| c.custom_words_sorted()))
            .unwrap_or_default()
    }

    pub fn master_profile(&self) -> MasterProfile {
        self.master_profile
            .read()
            .map(|g| g.clone())
            .unwrap_or_default()
    }

    pub fn shortcut_config(&self) -> ShortcutConfig {
        self.shortcut_config
            .read()
            .map(|g| g.clone())
            .unwrap_or_default()
    }

    pub fn save_shortcut_config(&self, cfg: ShortcutConfig) -> Result<(), String> {
        cfg.save_to_file(&self.config_dir.join("shortcuts.json"))?;
        if let Ok(mut g) = self.shortcut_config.write() {
            *g = cfg;
        }
        Ok(())
    }

    pub fn last_analysis(&self) -> Option<FullAnalysisResult> {
        Some(self.current.read().ok()?.as_ref()?.analysis.clone())
    }

    pub fn current_watched_path(&self) -> Option<PathBuf> {
        self.watcher
            .lock()
            .ok()
            .and_then(|g| g.as_ref().map(|h| h.watched_path().to_path_buf()))
    }

    pub fn set_watcher(&self, handle: Option<DocxWatcherHandle>) {
        if let Ok(mut g) = self.watcher.lock() {
            *g = handle;
        }
    }

    pub fn add_custom_word(&self, word: &str) -> Result<Option<FullAnalysisResult>, String> {
        self.ensure_dictionary_loaded();
        let sorted = {
            let mut guard = self
                .spellchecker
                .write()
                .map_err(|_| "ไม่สามารถอัปเดตพจนานุกรมได้".to_string())?;
            let checker = guard
                .as_mut()
                .ok_or_else(|| "พจนานุกรมยังไม่พร้อม".to_string())?;
            checker.add_custom_word(word);
            checker.custom_words_sorted()
        };
        if let Ok(json) = serde_json::to_string_pretty(&sorted) {
            let _ = fs::write(self.config_dir.join("custom_dict.json"), json);
        }
        self.reanalyze_cached_or_current()
    }

    pub fn remove_custom_word(&self, word: &str) -> Result<Option<FullAnalysisResult>, String> {
        self.ensure_dictionary_loaded();
        let sorted = {
            let mut guard = self
                .spellchecker
                .write()
                .map_err(|_| "ไม่สามารถอัปเดตพจนานุกรมได้".to_string())?;
            let checker = guard
                .as_mut()
                .ok_or_else(|| "พจนานุกรมยังไม่พร้อม".to_string())?;
            checker.remove_custom_word(word);
            checker.custom_words_sorted()
        };
        if let Ok(json) = serde_json::to_string_pretty(&sorted) {
            let _ = fs::write(self.config_dir.join("custom_dict.json"), json);
        }
        self.reanalyze_cached_or_current()
    }

    pub fn save_master_profile(
        &self,
        profile: MasterProfile,
    ) -> Result<Option<FullAnalysisResult>, String> {
        let pretty = serde_json::to_string_pretty(&profile).map_err(|e| e.to_string())?;
        fs::write(self.config_dir.join("master_profile.json"), pretty)
            .map_err(|e| e.to_string())?;

        if let Ok(mut g) = self.master_profile.write() {
            *g = profile;
        }
        self.reanalyze_cached_or_current()
    }

    /// เปลี่ยนโหมดการตรวจเอกสาร (หน่วยงานของฉัน / หน่วยงานอื่น-เสียงข้างมาก / ทั่วไป) แล้ววิเคราะห์เอกสารปัจจุบันใหม่ทันที
    pub fn set_audit_mode(
        &self,
        mode: AuditMode,
    ) -> Result<Option<FullAnalysisResult>, String> {
        let mut profile = self.master_profile();
        profile.set_audit_mode(mode);
        self.save_master_profile(profile)
    }

    /// เพิ่มหัวข้อ Master แบบอิสระ แล้วบันทึกลง `master_profile.json` ทันที
    pub fn add_custom_rule(
        &self,
        rule: CustomMasterRule,
    ) -> Result<Option<FullAnalysisResult>, String> {
        let mut profile = self.master_profile();
        profile.custom_rules.push(rule);
        self.save_master_profile(profile)
    }

    /// ลบหัวข้อ Master แบบอิสระตามลำดับ
    pub fn remove_custom_rule(
        &self,
        index: usize,
    ) -> Result<Option<FullAnalysisResult>, String> {
        let mut profile = self.master_profile();
        if index < profile.custom_rules.len() {
            profile.custom_rules.remove(index);
            return self.save_master_profile(profile);
        }
        Ok(self.last_analysis())
    }

    /// ลบรายการคำเก่าใน `outdated_terms` (รองรับไฟล์เก่าของผู้ใช้)
    pub fn remove_outdated_term(&self, key: &str) -> Result<Option<FullAnalysisResult>, String> {
        let mut profile = self.master_profile();
        if profile.outdated_terms.remove(key).is_some() {
            return self.save_master_profile(profile);
        }
        Ok(self.last_analysis())
    }

    /// เพิ่มบุคลากร / หัวหน้างาน ในทำเนียบหน่วยงาน (`staff_members`)
    pub fn add_staff_member(
        &self,
        member: PersonnelMember,
    ) -> Result<Option<FullAnalysisResult>, String> {
        let mut profile = self.master_profile();
        profile.staff_members.push(member);
        self.save_master_profile(profile)
    }

    /// ลบบุคลากร / หัวหน้างาน ออกจากทำเนียบหน่วยงาน
    pub fn remove_staff_member(
        &self,
        index: usize,
    ) -> Result<Option<FullAnalysisResult>, String> {
        let mut profile = self.master_profile();
        if index < profile.staff_members.len() {
            profile.staff_members.remove(index);
            return self.save_master_profile(profile);
        }
        Ok(self.last_analysis())
    }

    /// อ่านค่าตั้ง AI API (ตัวเลือกเสริม — หากไม่ได้ตั้งค่า จะทำงานออฟไลน์ Pure Rust ปกติ)
    pub fn ai_config(&self) -> AiConfig {
        self.ai_config
            .read()
            .map(|g| g.clone())
            .unwrap_or_default()
    }

    pub fn save_ai_config(&self, config: AiConfig) -> Result<(), String> {
        config.save_to_file(&self.config_dir.join("ai_config.json"))?;
        if let Ok(mut g) = self.ai_config.write() {
            *g = config;
        }
        Ok(())
    }

    pub fn last_ai_summary(&self) -> Option<String> {
        self.current.read().ok()?.as_ref()?.ai_summary.clone()
    }

    /// เรียก AI API มาตรวจลึกเอกสารปัจจุบัน (เสริมผล Local Rust L1–L3 โดยไม่ทับผลเดิม)
    pub fn run_ai_audit_on_current(&self) -> Result<(FullAnalysisResult, String), String> {
        let cfg = self.ai_config();
        if !cfg.is_ready() {
            return Err("ยังไม่ได้เปิดใช้งานหรือใส่ AI API Key (ไปที่ ตั้งค่า > AI API)".to_string());
        }
        let (cached, mut analysis) = {
            let guard = self.current.read().map_err(|_| "อ่านผลตรวจไม่ได้")?;
            let review = guard.as_ref().ok_or("กรุณาเปิดไฟล์หรือตรวจข้อความก่อนใช้ AI")?;
            (Arc::clone(&review.source), review.analysis.clone())
        };
        let profile = self.master_profile();
        let mut existing_titles: Vec<String> = analysis
            .consistency
            .issues
            .iter()
            .filter(|i| i.category != IssueCategory::AiReview)
            .map(|i| i.title.clone())
            .collect();
        for sp in analysis.spelling.issues.iter()
            .filter(|s| s.kind != crate::spellcheck::SpellErrorKind::AiSpelling)
            .take(10)
        {
            existing_titles.push(format!("คำผิด: {}", sp.word));
        }

        let ai_res = run_ai_single_doc_audit(
            &cfg,
            &cached.file_name,
            &cached.blocks,
            &profile,
            &existing_titles,
        )?;

        // ลบผล AI เก่าของรอบก่อนหน้า (ทั้งในแท็บสอดคล้องและแท็บคำผิด) แล้วรวมผล AI รอบใหม่เข้าไป
        analysis
            .consistency
            .issues
            .retain(|i| i.category != IssueCategory::AiReview);
        analysis
            .spelling
            .issues
            .retain(|s| s.kind != crate::spellcheck::SpellErrorKind::AiSpelling);

        let added_cons = ai_res.issues.len();
        analysis.consistency.issues.extend(ai_res.issues);
        analysis.consistency.issue_count = analysis.consistency.issues.len();

        // นำคำสะกดผิดจาก AI ไปรวมในแท็บ "คำผิด" โดยไม่ซ้ำกับคำที่ระบบออฟไลน์จับไว้แล้ว
        let proposed_count = ai_res.spelling_issues.len();
        let mut allowed = self.custom_words_sorted();
        allowed.extend(spellcheck::build_profile_allowed_words(Some(&profile)));
        let added_spell = ai_auditor::merge_spelling(
            &mut analysis.spelling.issues,
            ai_res.spelling_issues,
            &cached.blocks,
            &allowed,
        );
        analysis.spelling.issue_count = analysis.spelling.issues.len();
        for (i, sp) in analysis.spelling.issues.iter_mut().enumerate() {
            sp.id = format!("SPELL-{:03}", i + 1);
        }

        let added_detail = match (added_cons, added_spell) {
            (c, s) if c > 0 && s > 0 => format!("+{c} สอดคล้อง · +{s} คำผิด"),
            (0, s) if s > 0 => format!("+{s} คำผิด"),
            (c, 0) => format!("+{c} จุด"),
            _ => "+0 จุด".to_string(),
        };

        let summary_line = if ai_res.summary.trim().is_empty() || added_spell < proposed_count {
            // Avoid repeating a suggestion that was filtered out by the user dictionary.
            let coverage = if ai_res.partial {
                " · ตรวจเฉพาะบางส่วนของเอกสารยาว"
            } else {
                ""
            };
            format!(
                "AI ({}) ตรวจเสร็จใน {} ms · {}{coverage}",
                ai_res.model_used, ai_res.elapsed_ms, added_detail
            )
        } else {
            format!(
                "AI ({}, {} ms · {}): {}",
                ai_res.model_used,
                ai_res.elapsed_ms,
                added_detail,
                ai_res.summary.trim()
            )
        };
        self.store_ai_review(&cached, &analysis, &summary_line)?;
        Ok((analysis, summary_line))
    }

    fn store_ai_review(
        &self,
        source: &Arc<CachedBlocks>,
        analysis: &FullAnalysisResult,
        summary: &str,
    ) -> Result<(), String> {
        let mut current = self.current.write().map_err(|_| "บันทึกผลตรวจไม่ได้")?;
        let review = current.as_mut()
            .filter(|r| Arc::ptr_eq(&r.source, source))
            .ok_or(STALE_REVIEW)?;
        review.analysis = analysis.clone();
        review.ai_summary = Some(summary.to_owned());
        Ok(())
    }

    /// อ่านรายการเอกสารในชุดตรวจข้ามเอกสาร (Layer 4)
    pub fn cross_doc_entries(&self) -> Vec<CrossDocEntry> {
        self.bundle
            .read()
            .map(|g| g.entries.clone())
            .unwrap_or_default()
    }

    /// อ่านเฉพาะพาธไฟล์ในชุดตรวจข้ามเอกสาร (สำหรับความเข้ากันได้ย้อนหลัง)
    pub fn cross_doc_paths(&self) -> Vec<PathBuf> {
        self.cross_doc_entries()
            .into_iter()
            .filter_map(|e| match e {
                CrossDocEntry::File(p) => Some(p),
                CrossDocEntry::LiveApp { .. } => None,
            })
            .collect()
    }

    pub fn last_cross_report(&self) -> Option<CrossDocumentReport> {
        Some(self.bundle.read().ok()?.review.as_ref()?.report.clone())
    }

    /// เพิ่มไฟล์หรือโฟลเดอร์เข้าชุดตรวจข้ามเอกสาร (Layer 4) แล้ววิเคราะห์ทันที
    pub fn add_cross_doc_paths(&self, new_paths: Vec<PathBuf>) -> Result<CrossDocumentReport, String> {
        let expanded = expand_paths_with_folders(new_paths);
        let entries: Vec<CrossDocEntry> = expanded.into_iter().map(CrossDocEntry::File).collect();
        self.add_cross_doc_entries(entries)
    }

    /// เพิ่มเอกสาร (ทั้งไฟล์บนดิสก์ และเอกสารที่เปิดดูสดใน Word/Excel/PPT/PDF/Pages) เข้าชุด Layer 4
    pub fn add_cross_doc_entries(
        &self,
        new_entries: Vec<CrossDocEntry>,
    ) -> Result<CrossDocumentReport, String> {
        self.update_bundle(false, |entries| {
            for entry in new_entries {
                let key = entry.key();
                if let Some(old) = entries.iter_mut().find(|e| e.key() == key) {
                    *old = entry;
                } else {
                    entries.push(entry);
                }
            }
        })
    }

    pub fn remove_cross_doc_path(&self, index: usize) -> Result<CrossDocumentReport, String> {
        self.update_bundle(false, |entries| {
            if index < entries.len() {
                entries.remove(index);
            }
        })
    }

    pub fn clear_cross_doc_paths(&self) {
        if let Ok(mut state) = self.bundle.write() {
            state.revision += 1;
            state.entries.clear();
            state.review = None;
        }
    }

    pub fn run_cross_document_audit(&self, paths: &[PathBuf]) -> Result<CrossDocumentReport, String> {
        let entries: Vec<_> = paths.iter().cloned().map(CrossDocEntry::File).collect();
        self.run_cross_document_entries_audit(&entries)
    }

    pub fn run_cross_document_entries_audit(
        &self,
        entries: &[CrossDocEntry],
    ) -> Result<CrossDocumentReport, String> {
        self.update_bundle(false, |current| *current = entries.to_vec())
    }

    pub fn refresh_cross_doc_bundle(&self) -> Result<CrossDocumentReport, String> {
        self.update_bundle(true, |_| {})
    }

    fn update_bundle(
        &self,
        refresh_live: bool,
        change: impl FnOnce(&mut Vec<CrossDocEntry>),
    ) -> Result<CrossDocumentReport, String> {
        let (entries, revision) = {
            let mut state = self.bundle.write().map_err(|_| "อัปเดตชุดเอกสารไม่สำเร็จ")?;
            change(&mut state.entries);
            state.revision += 1;
            state.review = None;
            (state.entries.clone(), state.revision)
        };
        // Office and disk access must not hold a UI lock. Reuse these exact blocks
        // for AI so a refreshed live document cannot revert to its initial text.
        let inputs = Arc::new(self.materialize_cross_inputs(&entries, refresh_live)?);
        let report = analyze_cross_document_bundle(&inputs);
        let mut state = self.bundle.write().map_err(|_| "บันทึกผลตรวจไม่ได้")?;
        if state.revision != revision {
            return Err(STALE_REVIEW.into());
        }
        for (entry, input) in state.entries.iter_mut().zip(inputs.iter()) {
            if let CrossDocEntry::LiveApp { blocks, .. } = entry {
                blocks.clone_from(&input.blocks);
            }
        }
        state.review = Some(BundleReview { inputs, report: report.clone() });
        Ok(report)
    }

    /// เรียก AI API มาตรวจลึกข้ามเอกสารในชุด Layer 4
    pub fn run_ai_audit_on_cross_docs(&self) -> Result<(CrossDocumentReport, String), String> {
        let cfg = self.ai_config();
        if !cfg.is_ready() {
            return Err("ยังไม่ได้เปิดใช้งานหรือใส่ AI API Key (ไปที่ ตั้งค่า > AI API)".to_string());
        }
        let (inputs, mut report) = {
            let state = self.bundle.read().map_err(|_| "อ่านชุดเอกสารไม่สำเร็จ")?;
            let review = state.review.as_ref()
                .filter(|r| r.inputs.len() >= 2)
                .ok_or("กรุณาตรวจชุดเอกสารอย่างน้อย 2 ฉบับก่อนใช้ AI")?;
            (Arc::clone(&review.inputs), review.report.clone())
        };
        let profile = self.master_profile();
        let existing_titles: Vec<String> = report.issues.iter()
            .filter(|i| i.category != IssueCategory::AiReview)
            .map(|i| i.title.clone())
            .collect();
        let ai_res = run_ai_cross_doc_audit(&cfg, &inputs, &profile, &existing_titles)?;
        report
            .issues
            .retain(|i| i.category != IssueCategory::AiReview);
        let added = ai_res.issues.len();
        report.issues.extend(ai_res.issues);
        report.issue_count = report.issues.len();

        self.store_bundle_review(&inputs, &report)?;
        let summary = format!(
            "AI ข้ามเอกสาร ({}, {} ms · +{} จุด): {}",
            ai_res.model_used,
            ai_res.elapsed_ms,
            added,
            if ai_res.summary.trim().is_empty() {
                "ตรวจเทียบครบทุกฉบับแล้ว"
            } else {
                ai_res.summary.trim()
            }
        );
        Ok((report, summary))
    }

    fn store_bundle_review(
        &self,
        inputs: &Arc<Vec<CrossDocInput>>,
        report: &CrossDocumentReport,
    ) -> Result<(), String> {
        let mut state = self.bundle.write().map_err(|_| "บันทึกผลตรวจไม่ได้")?;
        let review = state.review.as_mut()
            .filter(|r| Arc::ptr_eq(&r.inputs, inputs))
            .ok_or(STALE_REVIEW)?;
        review.report = report.clone();
        Ok(())
    }

    fn materialize_cross_inputs(
        &self,
        entries: &[CrossDocEntry],
        refresh_live: bool,
    ) -> Result<Vec<CrossDocInput>, String> {
        let mut inputs = Vec::with_capacity(entries.len());
        for entry in entries {
            match entry {
                CrossDocEntry::File(p) => {
                    let parsed =
                        parse_any_file(p).map_err(|e| format!("{}: {e}", p.display()))?;
                    let file_name = p
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("document")
                        .to_string();
                    inputs.push(CrossDocInput {
                        file_path: p.display().to_string(),
                        file_name,
                        blocks: parsed.blocks,
                    });
                }
                CrossDocEntry::LiveApp {
                    app,
                    source_key,
                    display_name,
                    blocks,
                } => {
                    let fresh_blocks = if refresh_live {
                        extract_live_blocks_for_named_doc(*app, display_name)
                            .ok()
                            .filter(|b| !b.is_empty())
                            .unwrap_or_else(|| blocks.clone())
                    } else {
                        blocks.clone()
                    };
                    inputs.push(CrossDocInput {
                        file_path: source_key.clone(),
                        file_name: display_name.clone(),
                        blocks: fresh_blocks,
                    });
                }
            }
        }
        Ok(inputs)
    }

    /// สร้างไฟล์สำเนา `<ชื่อไฟล์>_ตรวจแล้ว.pdf` พร้อมไฮไลต์จุดที่ผิดทุกตำแหน่ง (สีแดง/เหลือง + โน้ตคำแนะนำ)
    pub fn highlight_current_pdf(&self) -> Result<(PathBuf, usize), String> {
        let analysis = self
            .last_analysis()
            .ok_or_else(|| "ยังไม่มีผลตรวจเอกสาร PDF ล่าสุด".to_string())?;
        if analysis.format != Some(DocumentFormat::PdfDocument) {
            return Err("ฟังก์ชันนี้ใช้สำหรับเอกสาร PDF".to_string());
        }
        let pdf_path = PathBuf::from(&analysis.file_path);
        if !pdf_path.is_file() {
            return Err("ไม่พบไฟล์ PDF ต้นฉบับบนเครื่อง".to_string());
        }

        let mut targets: Vec<PdfHighlightTarget> = Vec::new();

        for iss in &analysis.consistency.issues {
            // ข้ามรูปแบบตัวเลข (Info) เพื่อไม่ให้ไฮไลต์ตัวเลขทั้งเล่มจนลายตา
            if iss.category == IssueCategory::NumeralStyle {
                continue;
            }
            let is_urgent = iss.severity == Severity::Error;
            let note = if let Some(exp) = &iss.expected {
                format!("[{}] {} — ควรแก้เป็น: {}", iss.badge_label, iss.title, exp)
            } else {
                format!("[{}] {} — {}", iss.badge_label, iss.title, iss.message)
            };
            for occ in &iss.occurrences {
                let Some(page) = occ
                    .source_part
                    .strip_prefix("pdf:")
                    .and_then(|s| s.trim().parse::<usize>().ok())
                else {
                    continue;
                };
                let needle = occ
                    .original_text
                    .split('|')
                    .map(|s| s.trim())
                    .find(|s| !s.is_empty())
                    .unwrap_or("")
                    .chars()
                    .take(48)
                    .collect::<String>();
                if !needle.is_empty() {
                    targets.push(PdfHighlightTarget {
                        page_1based: page,
                        needle,
                        note: note.clone(),
                        is_urgent,
                        exclude_superstring: iss.expected.clone(),
                    });
                }
            }
        }

        for sp in &analysis.spelling.issues {
            let Some(page) = sp
                .source_part
                .strip_prefix("pdf:")
                .and_then(|s| s.trim().parse::<usize>().ok())
            else {
                continue;
            };
            let note = if let Some(sug) = sp.suggestions.first() {
                format!("[คำผิด] \"{}\" → ควรแก้เป็น \"{}\"", sp.word, sug)
            } else {
                format!("[คำผิด] \"{}\" — {}", sp.word, sp.reason)
            };
            targets.push(PdfHighlightTarget {
                page_1based: page,
                needle: sp.word.clone(),
                note,
                is_urgent: true,
                exclude_superstring: sp.suggestions.first().cloned(),
            });
        }

        create_highlighted_pdf_copy(&pdf_path, &targets)
    }

    /// ส่งออกรายงานผลตรวจเป็นข้อความ Markdown สรุปอ่านง่าย (คัดลอกหรือบันทึกเป็นไฟล์ `.md` ได้)
    pub fn export_current_report_markdown(&self, active_tab: usize) -> String {
        let profile = self.master_profile();
        let org = profile
            .official_organization
            .as_deref()
            .unwrap_or("DocChecker TH");
        let mode_str = profile.effective_audit_mode().full_description();

        let mut md = String::new();
        md.push_str("# รายงานผลตรวจทานเอกสาร — DocChecker TH\n\n");
        md.push_str(&format!("- **หน่วยงาน:** {org}\n"));
        md.push_str(&format!("- **โหมดตรวจ:** {mode_str}\n"));

        if active_tab == 2 {
            if let Some(rep) = self.last_cross_report() {
                md.push_str(&format!(
                    "- **ชุดตรวจข้ามเอกสาร (Layer 4):** {} ฉบับ · พบประเด็น {} จุด\n\n",
                    rep.document_count, rep.issue_count
                ));
                md.push_str("## รายชื่อเอกสารในชุด\n");
                for (i, p) in rep.profiles.iter().enumerate() {
                    let st = p.stage.map(|s| s.thai_label()).unwrap_or("เอกสารทั่วไป");
                    let dt = p
                        .primary_date
                        .as_ref()
                        .map(|d| d.3.as_str())
                        .unwrap_or("ไม่ระบุวันที่");
                    md.push_str(&format!("{}. **{}** — {} ({})\n", i + 1, p.file_name, st, dt));
                }
                md.push_str("\n## ประเด็นที่ตรวจพบข้ามเอกสาร\n");
                if rep.issues.is_empty() {
                    md.push_str("- ไม่พบความขัดแย้งข้ามเอกสาร\n");
                } else {
                    for (i, iss) in rep.issues.iter().enumerate() {
                        md.push_str(&format!(
                            "{}. **[{}]** {}\n   - {}\n",
                            i + 1,
                            iss.badge_label,
                            iss.title,
                            iss.message
                        ));
                        if let Some(exp) = &iss.expected {
                            md.push_str(&format!("   - แนะนำ: `{exp}`\n"));
                        }
                    }
                }
                return md;
            }
        }

        if let Some(a) = self.last_analysis() {
            let fix_sum = a.build_fix_summary();
            md.push_str(&format!("- **เอกสาร:** {}\n", a.file_name));
            md.push_str(&format!(
                "- **สรุปภาพรวม:** {} ({} ms)\n\n",
                fix_sum.headline, a.elapsed_ms
            ));
            if !fix_sum.items.is_empty() {
                md.push_str("## สรุปสิ่งที่ต้องแก้ไข (เรียงตามความสำคัญ)\n");
                for (i, item) in fix_sum.items.iter().enumerate() {
                    let loc = if item.location_label.is_empty() {
                        String::new()
                    } else {
                        format!(" ({})", item.location_label)
                    };
                    md.push_str(&format!(
                        "{}. **[{}]** {}{loc}\n",
                        i + 1,
                        item.tag,
                        item.action_text
                    ));
                }
                md.push('\n');
            }
            if let Some(ai_sum) = self.last_ai_summary() {
                md.push_str(&format!("> **{ai_sum}**\n\n"));
            }

            md.push_str("## 1. ความสอดคล้อง ระเบียบ คณิตศาสตร์ และ AI\n");
            if a.consistency.issues.is_empty() {
                md.push_str("- ไม่พบจุดขัดแย้ง\n");
            } else {
                for (i, iss) in a.consistency.issues.iter().enumerate() {
                    md.push_str(&format!(
                        "{}. **[{}]** {}\n   - {}\n",
                        i + 1,
                        iss.badge_label,
                        iss.title,
                        iss.message
                    ));
                    if let Some(exp) = &iss.expected {
                        md.push_str(&format!("   - ควรเป็น: `{exp}`\n"));
                    }
                    for occ in iss.occurrences.iter().take(3) {
                        let loc =
                            human_location_label(occ.section_type, occ.block_index, &occ.source_part);
                        md.push_str(&format!("   - ตำแหน่ง: {} (`{}`)\n", loc, occ.matched_value));
                    }
                }
            }

            md.push_str("\n## 2. คำผิด / อักขรวิธี\n");
            if a.spelling.issues.is_empty() {
                md.push_str("- ไม่พบคำผิด\n");
            } else {
                for (i, sp) in a.spelling.issues.iter().enumerate() {
                    let loc = human_location_label(sp.section_type, sp.block_index, &sp.source_part);
                    let sugg = if sp.suggestions.is_empty() {
                        "-".to_string()
                    } else {
                        sp.suggestions.join(", ")
                    };
                    md.push_str(&format!(
                        "{}. **`{}`** ({loc}) → แนะนำ: `{sugg}` — {}\n",
                        i + 1,
                        sp.word,
                        sp.reason
                    ));
                }
            }
        } else {
            md.push_str("\nยังไม่มีผลการตรวจเอกสาร\n");
        }
        md
    }

    /// ตรวจซ้ำจากแคชในหน่วยความจำ (~2ms) หากไม่มีค่อยอ่านจากดิสก์
    pub fn reanalyze_cached_or_current(&self) -> Result<Option<FullAnalysisResult>, String> {
        let cached = self.current.read().ok()
            .and_then(|g| g.as_ref().map(|r| Arc::clone(&r.source)));
        if let Some(c) = cached {
            let res = self.analyze_blocks(
                &c.blocks,
                c.file_path.clone(),
                c.file_name.clone(),
                c.format,
                c.summary_label.clone(),
            )?;
            return Ok(Some(res));
        }
        self.reanalyze_current()
    }

    pub fn reanalyze_current(&self) -> Result<Option<FullAnalysisResult>, String> {
        let Some(path) = self.current_watched_path() else {
            return Ok(None);
        };
        let res = self.analyze_path(&path)?;
        Ok(Some(res))
    }

    /// วิเคราะห์ไฟล์เอกสารทุกชนิดที่รองรับ (Word, Excel, CSV, PowerPoint, PDF, ODT, RTF, TXT, MD)
    pub fn analyze_path(&self, path: &Path) -> Result<FullAnalysisResult, String> {
        self.ensure_dictionary_loaded();
        let parsed = parse_any_file(path).map_err(|e| e.to_string())?;
        let file_name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("document")
            .to_string();
        self.analyze_blocks(
            &parsed.blocks,
            path.display().to_string(),
            file_name,
            parsed.format,
            parsed.summary_label,
        )
    }

    /// วิเคราะห์ข้อความอิสระหรือข้อความจากคลิปบอร์ด
    pub fn analyze_free_text(
        &self,
        text: &str,
        display_name: &str,
    ) -> Result<FullAnalysisResult, String> {
        self.ensure_dictionary_loaded();
        let parsed = parse_free_text(text);
        self.analyze_blocks(
            &parsed.blocks,
            "free_text".to_string(),
            display_name.to_string(),
            DocumentFormat::FreeText,
            parsed.summary_label,
        )
    }

    pub fn analyze_live_blocks(
        &self,
        blocks: &[crate::docx_parser::DocumentBlock],
        source_key: String,
        file_name: String,
        format: DocumentFormat,
    ) -> Result<FullAnalysisResult, String> {
        self.ensure_dictionary_loaded();
        let summary_label = format!("{} ส่วน", blocks.len());
        self.analyze_blocks(blocks, source_key, file_name, format, summary_label)
    }

    fn analyze_blocks(
        &self,
        blocks: &[crate::docx_parser::DocumentBlock],
        file_path: String,
        file_name: String,
        format: DocumentFormat,
        summary_label: String,
    ) -> Result<FullAnalysisResult, String> {
        let started = Instant::now();

        let profile_guard = self
            .master_profile
            .read()
            .map_err(|_| "อ่าน Master Profile ไม่สำเร็จ".to_string())?;
        let checker_guard = self
            .spellchecker
            .read()
            .map_err(|_| "อ่านพจนานุกรมไม่สำเร็จ".to_string())?;
        let checker = checker_guard
            .as_ref()
            .ok_or_else(|| "กำลังเตรียมพจนานุกรมภาษาไทย...".to_string())?;

        let consistency = analyze_consistency(blocks, Some(&profile_guard));
        let spelling = checker.check_document(blocks, Some(&profile_guard));

        let analyzed_at_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);

        let source = Arc::new(CachedBlocks {
            file_path: file_path.clone(),
            file_name: file_name.clone(),
            format,
            summary_label: summary_label.clone(),
            blocks: blocks.to_vec(),
        });

        let result = FullAnalysisResult {
            file_path,
            file_name,
            format: Some(format),
            summary_label,
            analyzed_at_ms,
            elapsed_ms: started.elapsed().as_millis() as u64,
            block_count: blocks.len(),
            consistency,
            spelling,
        };

        *self.current.write().map_err(|_| "บันทึกผลตรวจไม่ได้")? = Some(DocumentReview {
            source,
            analysis: result.clone(),
            ai_summary: None,
        });

        Ok(result)
    }
}

/// ขยายรายการพาธที่รองรับทั้ง "ไฟล์" และ "โฟลเดอร์โครงการ" (สแกนไฟล์ที่รองรับทั้งหมดในโฟลเดอร์ สูงสุด 25 ไฟล์)
pub fn expand_paths_with_folders(raw_paths: Vec<PathBuf>) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for p in raw_paths {
        if p.is_dir() {
            if let Ok(rd) = fs::read_dir(&p) {
                let mut children: Vec<PathBuf> = rd
                    .filter_map(|e| e.ok().map(|ent| ent.path()))
                    .filter(|cp| {
                        if !cp.is_file() {
                            return false;
                        }
                        let name = cp
                            .file_name()
                            .and_then(|n| n.to_str())
                            .unwrap_or("");
                        if name.starts_with('.') || name.starts_with("~$") {
                            return false;
                        }
                        detect_format_from_path(cp).is_some()
                    })
                    .collect();
                children.sort();
                for cp in children {
                    if out.len() >= 25 {
                        break;
                    }
                    if !out.contains(&cp) {
                        out.push(cp);
                    }
                }
            }
        } else if p.is_file() && detect_format_from_path(&p).is_some() && !out.contains(&p) {
            out.push(p);
        }
    }
    out
}

fn default_config_dir() -> PathBuf {
    #[cfg(target_os = "windows")]
    {
        if let Some(appdata) = std::env::var_os("APPDATA") {
            return PathBuf::from(appdata).join("DocCheckerTH");
        }
        if let Some(profile) = std::env::var_os("USERPROFILE") {
            return PathBuf::from(profile)
                .join("AppData")
                .join("Roaming")
                .join("DocCheckerTH");
        }
        return PathBuf::from(".docchecker_th");
    }

    #[cfg(not(target_os = "windows"))]
    {
        if let Some(home) = std::env::var_os("HOME") {
            PathBuf::from(home)
                .join("Library")
                .join("Application Support")
                .join("th.docchecker.companion")
        } else {
            PathBuf::from(".docchecker_th")
        }
    }
}

#[cfg(test)]
mod integration_tests {
    use super::*;
    use crate::consistency::IssueCategory;
    use crate::docx_parser::parse_docx;

    #[test]
    fn analyzes_sample_gov_docx_fast_with_exact_occurrence_indices() {
        let sample_path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("sample_docs/ตัวอย่าง_บันทึกข้อความ_ทดสอบ.docx");
        assert!(sample_path.exists(), "sample docx should exist");

        let profile = MasterProfile::from_json_str(DEFAULT_MASTER_PROFILE_JSON)
            .expect("parse default master profile");
        let checker = ThaiSpellChecker::from_static_word_list(EMBEDDED_THAI_DICT, Vec::new());
        assert!(checker.dictionary_size() > 50_000);

        let started = Instant::now();
        let blocks = parse_docx(&sample_path).expect("parse sample docx");
        let consistency = analyze_consistency(&blocks, Some(&profile));
        let spelling = checker.check_document(&blocks, Some(&profile));
        let elapsed_ms = started.elapsed().as_millis();

        println!(
            "Pure Rust full analysis: {}ms | consistency={} | spelling={}",
            elapsed_ms, consistency.issue_count, spelling.issue_count
        );
        assert!(elapsed_ms < 250);

        assert!(consistency.issues.iter().any(|i| i.category == IssueCategory::Budget));
        assert!(consistency.issues.iter().any(|i| i.category == IssueCategory::BahtText));
        assert!(consistency.issues.iter().any(|i| i.category == IssueCategory::TargetGroup));
        assert!(consistency.issues.iter().any(|i| i.category == IssueCategory::Organization));
        assert!(consistency.issues.iter().any(|i| i.category == IssueCategory::Person));
        assert!(consistency.issues.iter().any(|i| i.category == IssueCategory::FiscalYear));
        assert!(consistency.issues.iter().any(|i| i.category == IssueCategory::Date));

        let buk_occs: Vec<usize> = spelling
            .issues
            .iter()
            .filter(|i| i.word == "บุคคลากร")
            .map(|i| i.occurrence_index)
            .collect();
        assert_eq!(buk_occs, vec![1, 2]);

        // คำผิด Unicode `เเ` ต้องถูกแยกเฉพาะคำสั้น (เช่น เเบบฟอร์ม) ไม่คุมทั้งประโยค
        let unicode_issue = spelling
            .issues
            .iter()
            .find(|i| i.word.contains("เเ"))
            .expect("find double-sara-e typo");
        assert!(
            unicode_issue.word.chars().count() <= 16,
            "expected short localized word, got: {}",
            unicode_issue.word
        );

        let budget = consistency
            .issues
            .iter()
            .find(|i| i.category == IssueCategory::Budget)
            .expect("budget issue");
        assert!(budget.occurrences.iter().all(|o| !o.original_text.contains('|')));
    }

    #[test]
    fn analyzes_sample_excel_workbook_with_formula_sum_baht_and_spelling_errors() {
        let xlsx_path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("sample_docs/ตัวอย่าง_งบประมาณ_ทดสอบ.xlsx");
        assert!(xlsx_path.exists(), "sample xlsx should exist");

        let parsed = parse_any_file(&xlsx_path).expect("parse sample xlsx");
        assert_eq!(parsed.format, DocumentFormat::ExcelWorkbook);
        assert_eq!(parsed.blocks.len(), 5);
        assert!(parsed.blocks[0].source_part.starts_with("excel:งบประมาณ2569|"));

        let profile = MasterProfile::from_json_str(DEFAULT_MASTER_PROFILE_JSON)
            .expect("parse default master profile");
        let checker = ThaiSpellChecker::from_static_word_list(EMBEDDED_THAI_DICT, Vec::new());

        let consistency = analyze_consistency(&parsed.blocks, Some(&profile));
        let spelling = checker.check_document(&parsed.blocks, Some(&profile));

        // 1. จับสูตรผิดพลาด #DIV/0!
        assert!(
            consistency
                .issues
                .iter()
                .any(|i| i.category == IssueCategory::SpreadsheetFormula && i.title.contains("#DIV/0!")),
            "expected #DIV/0! formula error, got: {:?}",
            consistency.issues
        );
        // 2. จับผลรวมตารางผิด (3,000 + 6,000 = 9,000 แต่รวมระบุ 10,000)
        assert!(consistency
            .issues
            .iter()
            .any(|i| i.category == IssueCategory::TableSum));
        // 3. จับคำอ่านจำนวนเงินไม่ตรง (10,000 บาท แต่เขียน เก้าพันบาทถ้วน)
        assert!(consistency
            .issues
            .iter()
            .any(|i| i.category == IssueCategory::BahtText));
        // 4. จับชื่อหน่วยงานเก่า กศน.อำเภอเสนา
        assert!(consistency
            .issues
            .iter()
            .any(|i| i.category == IssueCategory::Organization && i.title.contains("กศน.อำเภอเสนา")));
        // 5. จับคำผิด บุคลลากร และ อนุญาติ พร้อม source_part ของ Excel
        assert!(spelling
            .issues
            .iter()
            .any(|i| i.word == "บุคลลากร" && i.source_part == "excel:งบประมาณ2569|1"));
        assert!(spelling
            .issues
            .iter()
            .any(|i| i.word == "อนุญาติ" && i.source_part == "excel:งบประมาณ2569|5"));
    }

    fn test_engine(name: &str) -> DocCheckerEngine {
        let path = std::env::temp_dir().join(format!("doc-checker-{}-{name}", std::process::id()));
        DocCheckerEngine::with_config_dir(path)
    }

    #[test]
    fn rejects_late_ai_results_after_rechecking_the_same_source() {
        let engine = test_engine("recheck");
        let old = engine.analyze_free_text("โอกาศ", "ข้อความ").unwrap();
        let source = engine.current.read().unwrap().as_ref().unwrap().source.clone();
        engine.store_ai_review(&source, &old, "รอบแรก").unwrap();
        assert_eq!(engine.last_ai_summary().as_deref(), Some("รอบแรก"));
        engine.analyze_free_text("โอกาส", "ข้อความ").unwrap();
        assert_eq!(engine.store_ai_review(&source, &old, "ผลเก่า").unwrap_err(), STALE_REVIEW);
        assert_eq!(engine.last_analysis().unwrap().spelling.issue_count, 0);
        assert!(engine.last_ai_summary().is_none());
    }

    #[test]
    fn clearing_or_refreshing_a_bundle_invalidates_its_ai_request() {
        let engine = test_engine("bundle");
        let docs = Path::new(env!("CARGO_MANIFEST_DIR")).join("sample_docs");
        let report = engine.run_cross_document_audit(&[
            docs.join("ตัวอย่าง_บันทึกข้อความ_ทดสอบ.docx"),
            docs.join("ตัวอย่าง_งบประมาณ_ทดสอบ.xlsx"),
        ]).unwrap();
        let inputs = engine.bundle.read().unwrap().review.as_ref().unwrap().inputs.clone();
        engine.store_bundle_review(&inputs, &report).unwrap();
        engine.refresh_cross_doc_bundle().unwrap();
        assert_eq!(engine.store_bundle_review(&inputs, &report).unwrap_err(), STALE_REVIEW);
        engine.clear_cross_doc_paths();
        assert_eq!(engine.store_bundle_review(&inputs, &report).unwrap_err(), STALE_REVIEW);
        assert!(engine.last_cross_report().is_none());
    }

    #[test]
    fn groups_all_locations_but_preserves_context_specific_corrections() {
        let engine = test_engine("groups");
        let mut review = engine.analyze_free_text(&"โอกาศ ".repeat(11), "ตัวอย่าง").unwrap();
        assert_eq!(review.grouped_spelling_issues()[0].all_occurrences.len(), 11);
        review.spelling.issues[10].suggestions = vec!["อีกคำ".into()];
        let groups = review.grouped_spelling_issues();
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0].all_occurrences.len(), 10);
        assert_eq!(groups[1].primary.occurrence_index, 11);
    }
}
