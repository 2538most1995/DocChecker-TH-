//! Entity & Number Consistency Engine สำหรับเอกสารราชการไทย
//!
//! โมดูลนี้ตรวจสอบความสอดคล้องภายในไฟล์ `.docx` และเทียบกับ `master_profile.json`:
//! 1. **Normalizer**: แปลงเลขไทย (`๐-๙`) เป็นเลขอารบิก (`0-9`) พร้อมเก็บ Byte Offset Map
//!    เพื่อรักษาข้อความต้นฉบับสำหรับส่งให้ AppleScript (`jump_to_text`)
//! 2. **Number & Currency Check**: เทียบงบประมาณรวม / ยอดรวมทั้งสิ้น / จำนวนกลุ่มเป้าหมาย
//!    ระหว่างหัวเรื่อง เนื้อหา ตาราง และสรุปผล (ยกเว้นอัตราต่อหน่วย เช่น กิโลเมตรละ/บาทต่อคน)
//! 3. **Thai Baht Text Check**: แปลงจำนวนเงินเป็นคำอ่านภาษาไทยมาตรฐานราชบัณฑิตยสภา
//!    (รองรับ `เอ็ด`, `ยี่สิบ`, `ล้าน`, `สตางค์`, `บาทถ้วน`) แล้วเทียบกับข้อความในวงเล็บ
//! 4. **Entity Check (Keyword Anchoring)**: สกัดชื่อหน่วยงาน, ชื่อโครงการ, ชื่อบุคคล,
//!    ปีงบประมาณ, ปีการศึกษา, ภาคเรียน, วันที่ (พร้อมตรวจความถูกต้องตามปฏิทิน พ.ศ.), และสถานที่
//! 5. **Fuzzy Matching**: ใช้ `strsim` (`normalized_levenshtein` + `jaro_winkler`) แจ้งเตือน
//!    ชื่อหน่วยงาน/โครงการ/บุคคล/สถานที่ที่คล้ายกัน 80–99% แต่สะกดไม่เหมือนกันในไฟล์เดียวกัน
//! 6. **Master Profile**: โหลด `master_profile.json` เพื่อตรวจจับข้อมูลเก่าที่ลืมแก้

use crate::docx_parser::{DocumentBlock, SectionType};
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::path::Path;
use std::sync::LazyLock;
use strsim::{jaro_winkler, levenshtein, normalized_levenshtein};
use thiserror::Error;

// ============================================================================
// Public Data Structures (IPC-Ready สำหรับ Frontend เฟสที่ 2)
// ============================================================================

/// หมวดหมู่ของจุดแจ้งเตือน (แมปกับป้ายกำกับบนการ์ดใน UI)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IssueCategory {
    Budget,
    BahtText,
    TableSum,
    TargetGroup,
    Organization,
    Project,
    Person,
    FiscalYear,
    Semester,
    Date,
    Location,
    NumeralStyle,
    SpreadsheetFormula,
    SarabunCompliance,
    MandatoryChecklist,
    MathAndRates,
    CrossDocument,
    MasterProfile,
    AiReview,
}

impl IssueCategory {
    /// ป้ายกำกับภาษาไทยสำหรับ Badge ใน UI เช่น `[งบประมาณ]`, `[L2 องค์ประกอบบังคับ]`
    pub fn badge_label(self) -> &'static str {
        match self {
            IssueCategory::Budget => "งบประมาณ",
            IssueCategory::BahtText => "คำอ่านจำนวนเงิน",
            IssueCategory::TableSum => "ผลรวมตาราง",
            IssueCategory::TargetGroup => "กลุ่มเป้าหมาย",
            IssueCategory::Organization => "หน่วยงาน",
            IssueCategory::Project => "โครงการ",
            IssueCategory::Person => "ชื่อบุคคล",
            IssueCategory::FiscalYear => "ปีงบประมาณ",
            IssueCategory::Semester => "ภาคเรียน",
            IssueCategory::Date => "วันที่",
            IssueCategory::Location => "สถานที่",
            IssueCategory::NumeralStyle => "รูปแบบตัวเลข",
            IssueCategory::SpreadsheetFormula => "สูตรสเปรดชีต",
            IssueCategory::SarabunCompliance => "L1 สารบรรณ/สกร.",
            IssueCategory::MandatoryChecklist => "L2 องค์ประกอบบังคับ",
            IssueCategory::MathAndRates => "L3 คำนวณ/อัตรา",
            IssueCategory::CrossDocument => "L4 ข้ามเอกสาร",
            IssueCategory::MasterProfile => "ข้อมูลหลักหน่วยงาน",
            IssueCategory::AiReview => "AI ตรวจลึก",
        }
    }

    /// ระบุชั้นการตรวจ (Layer 1–4) ตามสถาปัตยกรรมตรวจเอกสารราชการ
    pub fn audit_layer(self) -> u8 {
        match self {
            IssueCategory::NumeralStyle
            | IssueCategory::SarabunCompliance
            | IssueCategory::Organization
            | IssueCategory::Person
            | IssueCategory::MasterProfile
            | IssueCategory::FiscalYear
            | IssueCategory::Semester
            | IssueCategory::Location
            | IssueCategory::Project => 1,
            IssueCategory::MandatoryChecklist => 2,
            IssueCategory::Budget
            | IssueCategory::BahtText
            | IssueCategory::TableSum
            | IssueCategory::TargetGroup
            | IssueCategory::SpreadsheetFormula
            | IssueCategory::MathAndRates => 3,
            IssueCategory::Date | IssueCategory::CrossDocument => 4,
            IssueCategory::AiReview => 5,
        }
    }
}

/// ระดับความรุนแรงของจุดแจ้งเตือน
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    Info,
    Warning,
    Error,
}

/// ตำแหน่งที่พบข้อมูลแต่ละจุดในเอกสาร (ใช้สร้างการ์ดเปรียบเทียบและปุ่ม "ไปที่จุดนี้")
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IssueOccurrence {
    pub block_index: usize,
    pub section_type: SectionType,
    /// ค่ามาตรฐานหลัง Normalize เช่น `"15,000 บาท"` หรือ `"2569"`
    pub matched_value: String,
    /// ข้อความต้นฉบับเฉพาะจุดที่ต้องแก้ไข (คงเลขไทยเดิม) สำหรับสั่ง Word/Excel ไฮไลต์เฉพาะจุด
    pub original_text: String,
    /// ลำดับการปรากฏ (1-based) ของ `original_text` ภายใน Story เดียวกัน
    pub occurrence_index: usize,
    /// ประโยคบริบทสั้นๆ รอบจุดที่พบ
    pub context_snippet: String,
    /// ต้นทางของบล็อก เช่น `"word/document.xml"`, `"excel:งบประมาณ|14"`, `"slide:3"`, `"pdf:2"`
    #[serde(default)]
    pub source_part: String,
}

/// รายการจุดเตือนความไม่สอดคล้อง 1 การ์ด
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ConsistencyIssue {
    pub id: String,
    pub category: IssueCategory,
    pub badge_label: String,
    pub severity: Severity,
    pub title: String,
    pub message: String,
    /// ค่าที่ถูกต้องหรือค่าอ้างอิงจาก Master Profile / กฎ BAHTTEXT (ถ้ามี)
    pub expected: Option<String>,
    /// ข้อความเดิมที่สามารถกด "แก้ใน Word" เพื่อแทนที่ด้วย `expected` ได้โดยตรง
    pub replace_target: Option<String>,
    /// คะแนนความคล้ายสำหรับ Fuzzy Match (0.0..=1.0)
    pub similarity_score: Option<f64>,
    /// จุดที่พบทั้งหมดในเอกสาร
    pub occurrences: Vec<IssueOccurrence>,
}

/// ผลสรุปการตรวจความสอดคล้องทั้งเอกสาร
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ConsistencyReport {
    pub total_blocks: usize,
    pub issue_count: usize,
    pub issues: Vec<ConsistencyIssue>,
}

// ============================================================================
// Master Profile (`master_profile.json`)
// ============================================================================

/// ข้อมูลผู้บริหาร/ผู้ลงนามที่ถูกต้องของหน่วยงาน
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExecutiveProfile {
    pub full_name: String,
    pub title: String,
    #[serde(default)]
    pub aliases: Vec<String>,
}

/// บุคลากร / หัวหน้างาน / ผู้บริหารของหน่วยงาน (เพิ่ม/ลบได้อย่างอิสระไม่จำกัด)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersonnelMember {
    /// กลุ่มบทบาท เช่น "ผู้บริหาร", "หัวหน้างาน", "ครู / บุคลากร", "การเงิน/พัสดุ", "สารบรรณ"
    pub role_group: String,
    /// ชื่อ-นามสกุลเต็ม (พร้อมคำนำหน้า) เช่น "นายวุฒิพล กำมา"
    pub full_name: String,
    /// ตำแหน่งเต็ม เช่น "ครูชำนาญการ" หรือ "หัวหน้างานการเงินและบัญชี"
    #[serde(default)]
    pub position: String,
    /// กลุ่มงานหรือสังกัดย่อย (ถ้ามี) เช่น "งานการเงิน", "ศกร.ระดับตำบลสามกอ"
    #[serde(default)]
    pub department: String,
}

/// หัวข้อตรวจสอบแบบอิสระที่ผู้ใช้เพิ่มใน Master Profile ได้เองไม่จำกัด
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CustomMasterRule {
    /// ชื่อหัวข้อ เช่น "รหัสงบประมาณ", "เลขที่หนังสือ", "ชื่อโครงการหลัก", "สถานที่จัดงาน"
    pub topic: String,
    /// เนื้อหาหรือค่าที่ถูกต้องของหน่วยงาน
    pub expected_value: String,
    /// คำเก่า/ค่าที่ผิดที่มักลืมแก้ (หากพบในเอกสารจะแจ้งเตือนทันที)
    #[serde(default)]
    pub forbidden_variants: Vec<String>,
    /// ตรวจจับข้อความที่สะกดใกล้เคียงกับ `expected_value` (80–99%) แต่สะกดไม่ตรง
    #[serde(default = "default_true")]
    pub check_fuzzy: bool,
}

fn default_true() -> bool {
    true
}

/// โหมดการตรวจสอบเอกสาร (เลือกเปลี่ยนได้ทันทีขณะตรวจ)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AuditMode {
    /// โหมด 1: เอกสารหน่วยงานของฉัน — อิง Master Profile เต็มรูปแบบ + ราชการ 4 ชั้น L1–L4 (เหมือนเดิม)
    #[default]
    AgencyMaster,
    /// โหมด 2: เอกสารหน่วยงานอื่น — ใช้ระบบเสียงข้างมาก (Majority-Vote Consensus) ภายในเอกสาร + ระเบียบ สกร. ทั่วไป (ไม่อิง Master ของเรา)
    ExternalMajority,
    /// โหมด 3: เอกสารทั่วไป — ใช้เสียงข้างมาก + คณิต/วันที่ + คำผิด (ไม่ใช้กฎราชการและไม่อิง Master)
    General,
}

impl AuditMode {
    pub fn short_label(self) -> &'static str {
        match self {
            AuditMode::AgencyMaster => "หน่วยงานของฉัน (Master)",
            AuditMode::ExternalMajority => "หน่วยงานอื่น (เสียงข้างมาก)",
            AuditMode::General => "เอกสารทั่วไป",
        }
    }

    pub fn pill_label(self) -> &'static str {
        match self {
            AuditMode::AgencyMaster => "หน่วยงานเรา (Master)",
            AuditMode::ExternalMajority => "ที่อื่น (เสียงข้างมาก)",
            AuditMode::General => "ทั่วไป",
        }
    }

    pub fn full_description(self) -> &'static str {
        match self {
            AuditMode::AgencyMaster => "โหมดหน่วยงานของฉัน (อิง Master Profile + ราชการ 4 ชั้น L1–L4)",
            AuditMode::ExternalMajority => {
                "โหมดเอกสารหน่วยงานอื่น (ระบบเสียงข้างมาก / Consensus + สกร.ทั่วไป)"
            }
            AuditMode::General => "โหมดเอกสารทั่วไป (ธุรกิจ / บทความ / Excel + เสียงข้างมาก)",
        }
    }

    pub fn toast_message(self) -> &'static str {
        match self {
            AuditMode::AgencyMaster => "โหมดหน่วยงานของฉัน: อิง Master Profile + ราชการ 4 ชั้น L1–L4",
            AuditMode::ExternalMajority => {
                "โหมดเอกสารหน่วยงานอื่น: ใช้ระบบเสียงข้างมาก (คำส่วนใหญ่=ถูก, ต่างจากพวก=ผิด)"
            }
            AuditMode::General => "โหมดเอกสารทั่วไป: ใช้เสียงข้างมาก + คณิต/วันที่ + คำผิด",
        }
    }

    #[inline]
    pub fn uses_master_profile(self) -> bool {
        self == AuditMode::AgencyMaster
    }

    #[inline]
    pub fn uses_majority_vote(self) -> bool {
        matches!(self, AuditMode::ExternalMajority | AuditMode::General)
    }

    #[inline]
    pub fn uses_gov_rules(self) -> bool {
        matches!(self, AuditMode::AgencyMaster | AuditMode::ExternalMajority)
    }
}

/// ไฟล์ตั้งค่าข้อมูลหลักของหน่วยงาน (`master_profile.json`) เพื่อตรวจจับข้อมูลเก่าที่ลืมแก้
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MasterProfile {
    /// ชื่อหน่วยงานที่ถูกต้องตามระเบียบปัจจุบัน
    pub official_organization: Option<String>,
    /// รหัสส่วนราชการ / เลขที่หนังสือประจำหน่วยงาน เช่น "ศธ 07063.15/"
    #[serde(default)]
    pub agency_code: Option<String>,
    /// ที่อยู่หน่วยงาน / ข้อมูลติดต่อหลัก
    #[serde(default)]
    pub agency_address: Option<String>,
    /// เบอร์โทร / อีเมลทางการของหน่วยงาน
    #[serde(default)]
    pub agency_contact: Option<String>,
    /// ชื่อเดิมหรือชื่อย่อที่เลิกใช้แล้ว (เช่น "กศน.อำเภอเสนา")
    #[serde(default)]
    pub deprecated_organizations: Vec<String>,
    /// รายชื่อผู้บริหารปัจจุบัน
    #[serde(default)]
    pub executives: Vec<ExecutiveProfile>,
    /// ทำเนียบบุคลากรและหัวหน้างาน (เพิ่มได้อย่างอิสระ: หัวหน้างาน, ครู, พัสดุ, การเงิน, สารบรรณ ฯลฯ)
    #[serde(default)]
    pub staff_members: Vec<PersonnelMember>,
    /// รายชื่อผู้บริหารเก่าที่ย้าย/เกษียณแล้ว
    #[serde(default)]
    pub former_executives: Vec<String>,
    /// ปีงบประมาณปัจจุบัน (พ.ศ.) เช่น 2569
    pub current_fiscal_year: Option<u16>,
    /// ปีการศึกษาปัจจุบัน (พ.ศ.) เช่น 2568
    pub current_academic_year: Option<u16>,
    /// ภาคเรียนปัจจุบัน เช่น "2/2568"
    pub current_semester: Option<String>,
    /// คำหรือชื่อสถานที่เก่าที่มักลืมแก้ไข (Key = คำเก่า, Value = คำที่ถูกต้อง)
    #[serde(default)]
    pub outdated_terms: HashMap<String, String>,
    /// หัวข้อและเนื้อหาที่ผู้ใช้เพิ่มเองได้อย่างอิสระใน Master Profile
    #[serde(default)]
    pub custom_rules: Vec<CustomMasterRule>,
    /// โหมดการตรวจเอกสารที่เลือกไว้ (หากไฟล์เก่าไม่มีฟิลด์นี้ จะอิงจาก enable_gov_4layer_audit)
    #[serde(default)]
    pub audit_mode: Option<AuditMode>,
    /// เปิดใช้การตรวจตามระเบียบราชการ 4 ชั้น & 6 หมวดงาน สกร. (คงไว้เพื่อความเข้ากันได้ย้อนหลัง)
    #[serde(default = "default_true")]
    pub enable_gov_4layer_audit: bool,
}

impl Default for MasterProfile {
    fn default() -> Self {
        Self {
            official_organization: None,
            agency_code: None,
            agency_address: None,
            agency_contact: None,
            deprecated_organizations: Vec::new(),
            executives: Vec::new(),
            staff_members: Vec::new(),
            former_executives: Vec::new(),
            current_fiscal_year: None,
            current_academic_year: None,
            current_semester: None,
            outdated_terms: HashMap::new(),
            custom_rules: Vec::new(),
            audit_mode: Some(AuditMode::AgencyMaster),
            enable_gov_4layer_audit: true,
        }
    }
}

impl MasterProfile {
    /// คืนค่าโหมดการตรวจที่ใช้งานจริง (รองรับ master_profile.json รุ่นเก่าอย่างสมบูรณ์)
    pub fn effective_audit_mode(&self) -> AuditMode {
        if let Some(m) = self.audit_mode {
            m
        } else if self.enable_gov_4layer_audit {
            AuditMode::AgencyMaster
        } else {
            AuditMode::General
        }
    }

    /// เปลี่ยนโหมดการตรวจพร้อมอัปเดตฟิลด์ย้อนหลังให้สอดคล้องกัน
    pub fn set_audit_mode(&mut self, mode: AuditMode) {
        self.audit_mode = Some(mode);
        self.enable_gov_4layer_audit = mode.uses_gov_rules();
    }
}

#[derive(Debug, Error)]
pub enum MasterProfileError {
    #[error("ไม่สามารถอ่านไฟล์ Master Profile '{path}' ได้: {source}")]
    Io {
        path: String,
        #[source]
        source: std::io::Error,
    },
    #[error("รูปแบบ JSON ของ Master Profile ไม่ถูกต้อง: {0}")]
    Json(#[from] serde_json::Error),
}

impl MasterProfile {
    pub fn from_file<P: AsRef<Path>>(path: P) -> Result<Self, MasterProfileError> {
        let path_ref = path.as_ref();
        let raw = fs::read_to_string(path_ref).map_err(|source| MasterProfileError::Io {
            path: path_ref.display().to_string(),
            source,
        })?;
        Self::from_json_str(&raw)
    }

    pub fn from_json_str(json: &str) -> Result<Self, MasterProfileError> {
        Ok(serde_json::from_str(json)?)
    }
}

// ============================================================================
// Normalizer (แปลงเลขไทย ๐-๙ -> อารบิก 0-9 พร้อมคง Byte Mapping ต้นฉบับ)
// ============================================================================

/// แปลงเลขไทย (`๐-๙`) เป็นเลขอารบิก (`0-9`) และทำความสะอาดอักขระล่องหน
pub fn normalize_thai_digits(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '\u{200B}' | '\u{FEFF}' | '\u{00AD}' => {}
            '\u{00A0}' => out.push(' '),
            '๐' => out.push('0'),
            '๑' => out.push('1'),
            '๒' => out.push('2'),
            '๓' => out.push('3'),
            '๔' => out.push('4'),
            '๕' => out.push('5'),
            '๖' => out.push('6'),
            '๗' => out.push('7'),
            '๘' => out.push('8'),
            '๙' => out.push('9'),
            other => out.push(other),
        }
    }
    out
}

/// ข้อความหลัง Normalize พร้อมตารางแมปกลับไปยังช่วง Byte ในข้อความต้นฉบับ
struct NormalizedBlock<'a> {
    block: &'a DocumentBlock,
    normalized: String,
    byte_to_orig_start: Vec<usize>,
    byte_to_orig_end: Vec<usize>,
}

impl<'a> NormalizedBlock<'a> {
    fn new(block: &'a DocumentBlock) -> Self {
        let orig = block.text.as_str();
        let mut normalized = String::with_capacity(orig.len());
        let mut byte_to_orig_start = Vec::with_capacity(orig.len());
        let mut byte_to_orig_end = Vec::with_capacity(orig.len());

        for (orig_idx, ch) in orig.char_indices() {
            if matches!(ch, '\u{200B}' | '\u{FEFF}' | '\u{00AD}') {
                continue;
            }
            let mapped = match ch {
                '\u{00A0}' => ' ',
                '๐' => '0',
                '๑' => '1',
                '๒' => '2',
                '๓' => '3',
                '๔' => '4',
                '๕' => '5',
                '๖' => '6',
                '๗' => '7',
                '๘' => '8',
                '๙' => '9',
                other => other,
            };
            let orig_end = orig_idx + ch.len_utf8();
            let norm_len = mapped.len_utf8();
            normalized.push(mapped);
            for _ in 0..norm_len {
                byte_to_orig_start.push(orig_idx);
                byte_to_orig_end.push(orig_end);
            }
        }

        Self {
            block,
            normalized,
            byte_to_orig_start,
            byte_to_orig_end,
        }
    }

    /// คืนข้อความต้นฉบับตรงช่วง `[norm_start..norm_end)` ของข้อความหลัง Normalize
    fn original_slice(&self, norm_start: usize, norm_end: usize) -> &str {
        if norm_start >= norm_end || norm_end > self.byte_to_orig_end.len() {
            return "";
        }
        let orig_start = self.byte_to_orig_start[norm_start];
        let orig_end = self.byte_to_orig_end[norm_end - 1];
        &self.block.text[orig_start..orig_end]
    }

    /// สร้างบริบทสั้นๆ รอบจุดที่พบอย่างปลอดภัยต่อ UTF-8 ภาษาไทย
    fn context_snippet(&self, norm_start: usize, norm_end: usize, radius_chars: usize) -> String {
        if norm_start >= norm_end || norm_end > self.byte_to_orig_end.len() {
            return self.block.text.clone();
        }
        let orig_start = self.byte_to_orig_start[norm_start];
        let orig_end = self.byte_to_orig_end[norm_end - 1];
        extract_context_snippet(&self.block.text, orig_start, orig_end, radius_chars)
    }

    fn make_occurrence(
        &self,
        norm_start: usize,
        norm_end: usize,
        matched_value: String,
    ) -> IssueOccurrence {
        IssueOccurrence {
            block_index: self.block.index,
            section_type: self.block.section_type,
            matched_value,
            original_text: self.original_slice(norm_start, norm_end).trim().to_string(),
            occurrence_index: 1,
            context_snippet: self.context_snippet(norm_start, norm_end, 28),
            source_part: self.block.source_part.clone(),
        }
    }
}

/// ตัดข้อความบริบทรอบช่วง Byte โดยเลื่อนตามขอบเขต `char` (ไม่ Panic บน UTF-8 3-byte ของไทย)
fn extract_context_snippet(
    text: &str,
    match_byte_start: usize,
    match_byte_end: usize,
    radius_chars: usize,
) -> String {
    let start_byte = text[..match_byte_start]
        .char_indices()
        .rev()
        .nth(radius_chars)
        .map(|(idx, _)| idx)
        .unwrap_or(0);

    let end_byte = text[match_byte_end..]
        .char_indices()
        .nth(radius_chars)
        .map(|(offset, _)| match_byte_end + offset)
        .unwrap_or(text.len());

    let mut snippet = String::new();
    if start_byte > 0 {
        snippet.push('…');
    }
    snippet.push_str(text[start_byte..end_byte].trim());
    if end_byte < text.len() {
        snippet.push('…');
    }
    snippet
}

// ============================================================================
// Thai Baht Text Converter (มาตรฐาน BAHTTEXT / ราชบัณฑิตยสภา)
// ============================================================================

const THAI_DIGITS: [&str; 10] = [
    "",
    "หนึ่ง",
    "สอง",
    "สาม",
    "สี่",
    "ห้า",
    "หก",
    "เจ็ด",
    "แปด",
    "เก้า",
];
const THAI_POSITIONS: [&str; 6] = ["", "สิบ", "ร้อย", "พัน", "หมื่น", "แสน"];

/// แปลงจำนวนเงินในหน่วยสตางค์ (`u64`) เป็นคำอ่านภาษาไทย เช่น `1_500_000` -> `"หนึ่งหมื่นห้าพันบาทถ้วน"`
///
/// ใช้จำนวนเต็มหน่วยสตางค์แทน `f64` เพื่อป้องกันความคลาดเคลื่อนจาก Floating-Point
pub fn satang_to_thai_baht_text(total_satang: u64) -> String {
    if total_satang == 0 {
        return "ศูนย์บาทถ้วน".to_string();
    }

    let baht = total_satang / 100;
    let satang = total_satang % 100;

    let mut result = String::new();
    if baht > 0 {
        result.push_str(&convert_integer_to_thai(baht));
        result.push_str("บาท");
    }

    if satang == 0 {
        result.push_str("ถ้วน");
    } else {
        result.push_str(&convert_under_million(satang, false));
        result.push_str("สตางค์");
    }

    result
}

fn convert_integer_to_thai(num: u64) -> String {
    if num == 0 {
        return "ศูนย์".to_string();
    }
    convert_integer_recursive(num, false)
}

fn convert_integer_recursive(num: u64, has_higher_million: bool) -> String {
    if num == 0 {
        return String::new();
    }
    let mut out = String::new();
    let high = num / 1_000_000;
    let low = num % 1_000_000;

    if high > 0 {
        out.push_str(&convert_integer_recursive(high, false));
        out.push_str("ล้าน");
    }
    if low > 0 {
        out.push_str(&convert_under_million(low, high > 0 || has_higher_million));
    }
    out
}

fn convert_under_million(num: u64, has_higher_group: bool) -> String {
    let mut digits = [0usize; 6];
    let mut n = num;
    for slot in &mut digits {
        *slot = (n % 10) as usize;
        n /= 10;
    }

    let mut out = String::new();
    let mut seen_nonzero_higher = has_higher_group;

    for pos in (0..6).rev() {
        let d = digits[pos];
        if d == 0 {
            continue;
        }
        match pos {
            1 => match d {
                1 => out.push_str("สิบ"),
                2 => out.push_str("ยี่สิบ"),
                _ => {
                    out.push_str(THAI_DIGITS[d]);
                    out.push_str("สิบ");
                }
            },
            0 => {
                if d == 1 && seen_nonzero_higher {
                    out.push_str("เอ็ด");
                } else {
                    out.push_str(THAI_DIGITS[d]);
                }
            }
            _ => {
                out.push_str(THAI_DIGITS[d]);
                out.push_str(THAI_POSITIONS[pos]);
            }
        }
        seen_nonzero_higher = true;
    }

    out
}

/// แปลงสตริงตัวเลขจำนวนเงิน (หลัง Normalize) เป็นสตางค์ `u64`
pub fn parse_baht_to_satang(amount_str: &str, satang_str: Option<&str>) -> Option<u64> {
    let clean_int: String = amount_str.chars().filter(|c| *c != ',').collect();
    let baht: u64 = clean_int.parse().ok()?;
    let satang: u64 = match satang_str {
        None | Some("") => 0,
        Some(s) if s.len() == 1 => s.parse::<u64>().ok()?.checked_mul(10)?,
        Some(s) if s.len() == 2 => s.parse::<u64>().ok()?,
        _ => return None,
    };
    baht.checked_mul(100)?.checked_add(satang)
}

/// จัดรูปแบบหน่วยสตางค์เป็นสตริงอ่านง่าย เช่น `1_500_000` -> `"15,000 บาท"`, `1_500_050` -> `"15,000.50 บาท"`
pub fn format_satang_baht(total_satang: u64) -> String {
    let baht = total_satang / 100;
    let satang = total_satang % 100;
    let formatted_baht = format_with_commas(baht);
    if satang == 0 {
        format!("{formatted_baht} บาท")
    } else {
        format!("{formatted_baht}.{satang:02} บาท")
    }
}

fn format_with_commas(n: u64) -> String {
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

// ============================================================================
// Compiled Static Regexes (ปราศจาก Lookaround — ทำงาน Linear Time)
// ============================================================================

static BUDGET_TOTAL_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?P<anchor>วงเงินงบประมาณทั้งสิ้น|วงเงินงบประมาณ|งบประมาณทั้งสิ้น|งบประมาณรวมทั้งสิ้น|งบประมาณรวม|งบประมาณ|ยอดรวมทั้งสิ้น|รวมเป็นเงินทั้งสิ้น|รวมเป็นเงิน|รวมทั้งสิ้น)\s*(?:ประจำปี(?:งบประมาณ)?\s*(?:พ\.ศ\.\s*)?\d{4}\s*)?(?:(?:จำนวนเงิน|จำนวน|เป็นเงิน|ทั้งสิ้น|รวม|ประมาณ|ไม่เกิน|:|\|)\s*)*(?P<amount>\d{1,3}(?:,\d{3})+|\d+)(?:\.(?P<satang>\d{1,2})|\.-)?\s*บาท",
    )
    .expect("valid BUDGET_TOTAL_RE")
});

static TARGET_GROUP_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?P<anchor>กลุ่มเป้าหมาย|ผู้เข้าร่วมโครงการ|ผู้เข้าร่วมอบรม|ผู้เข้าร่วมประชุม|ผู้เข้าอบรม|จำนวนผู้เข้าร่วม|เป้าหมายทั้งสิ้น|รวมผู้เข้าร่วม)\s*(?:(?:จำนวน|ทั้งสิ้น|รวม|ประมาณ|:|\|)\s*)*(?P<count>\d{1,3}(?:,\d{3})+|\d+)\s*(?P<unit>คน|ราย|ท่าน|อัตรา)",
    )
    .expect("valid TARGET_GROUP_RE")
});

static BAHT_TEXT_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?P<amount>\d{1,3}(?:,\d{3})+|\d+)(?:\.(?P<satang>\d{1,2})|\.\s*-)?\s*(?:บาท)?\s*(?:\|\s*)?\(\s*-?\s*(?P<words>(?:ศูนย์|หนึ่ง|สอง|สาม|สี่|ห้า|หก|เจ็ด|แปด|เก้า|สิบ|ยี่สิบ)[\u{0E01}-\u{0E3A}\u{0E40}-\u{0E4E}\s]*(?:บาท|สตางค์)[\u{0E01}-\u{0E3A}\u{0E40}-\u{0E4E}\s]*)-?\s*\)",
    )
    .expect("valid BAHT_TEXT_RE")
});

/// คำอ่านจำนวนเงินแบบแยกบรรทัด เช่น "จำนวนเงินรวมทั้งสิ้น (ตัวอักษร) (ห้าร้อยห้าสิบสองบาทถ้วน)"
/// หรือ "รวมทั้งสิ้น (ตัวอักษร) (- หนึ่งร้อยแปดสิบสี่บาทถ้วน-)" หรือ "จำนวนเงิน (ตัวอักษร)......(หนึ่งพัน...)"
static STANDALONE_BAHT_TEXT_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?:ตัวอักษร\s*\)|จำนวนเงิน(?:รวมทั้งสิ้น)?|รวมทั้งสิ้น|รวมเงินทั้งสิ้น|รวมเป็นเงิน)(?:\s*\(\s*ตัวอักษร\s*\))?\s*[.…_\-:\s]{0,36}\(\s*-?\s*(?P<words>(?:ศูนย์|หนึ่ง|สอง|สาม|สี่|ห้า|หก|เจ็ด|แปด|เก้า|สิบ|ยี่สิบ)[\u{0E01}-\u{0E3A}\u{0E40}-\u{0E4E}\s]*(?:บาท|สตางค์)[\u{0E01}-\u{0E3A}\u{0E40}-\u{0E4E}\s]*)-?\s*\)",
    )
    .expect("valid STANDALONE_BAHT_TEXT_RE")
});

/// ตัวเลขจำนวนเงินในเซลล์เดี่ยวของตาราง เช่น "552.-", "1,104. -", "184", "1,500.50 บาท"
static CELL_MONEY_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^\s*(?P<amount>\d{1,3}(?:,\d{3})+|\d+)(?:\.(?P<satang>\d{1,2})|\.\s*-)?\s*(?:บาท)?\s*$")
        .expect("valid CELL_MONEY_RE")
});

/// ตัวเลขที่มีหน่วยบาท หรือรูป .-/.- ในข้อความ (ใช้เทียบข้ามบรรทัดกับคำอ่านตัวอักษร)
static EXPLICIT_MONEY_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?P<amount>\d{1,3}(?:,\d{3})+|\d+)(?:(?:\.(?P<satang>\d{1,2}))?\s*บาท|\.\s*-)",
    )
    .expect("valid EXPLICIT_MONEY_RE")
});

static SEQ_ROW_NUM_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^\s*(?P<num>\d{1,3})\.?\s*$").expect("valid SEQ_ROW_NUM_RE")
});

static ORG_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?P<org>(?:ศูนย์ส่งเสริมการเรียนรู้|ศูนย์การศึกษานอกระบบ|สำนักงานเขตพื้นที่การศึกษา|สำนักงานส่งเสริมการเรียนรู้|สำนักงานปลัด|สำนักงาน|องค์การบริหารส่วนจังหวัด|องค์การบริหารส่วนตำบล|องค์การบริหารส่วน|เทศบาลนคร|เทศบาลเมือง|เทศบาลตำบล|เทศบาล|กรม|กระทรวง|โรงเรียน|วิทยาลัย|มหาวิทยาลัย|กศน\.\s*|ศูนย์)[\u{0E01}-\u{0E3A}\u{0E40}-\u{0E4E}.\-]+(?:\s+(?:ระดับ|ประจำ|จังหวัด|อำเภอ|ตำบล)[\u{0E01}-\u{0E3A}\u{0E40}-\u{0E4E}.\-]*|\s+เขต\s*\d+)*)",
    )
    .expect("valid ORG_RE")
});

static PROJECT_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?:ชื่อโครงการ\s*:?\s*)?(?P<proj>โครงการ[\u{0E01}-\u{0E3A}\u{0E40}-\u{0E4E}0-9A-Za-z.\-/]+(?:\s+[\u{0E01}-\u{0E3A}\u{0E40}-\u{0E4E}0-9A-Za-z.\-/]+){0,6})",
    )
    .expect("valid PROJECT_RE")
});

static PERSON_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?P<prefix>ว่าที่ร้อยตรีหญิง|ว่าที่ร้อยตรี|ว่าที่\s*ร\.ต\.หญิง|ว่าที่\s*ร\.ต\.|ผศ\.ดร\.|รศ\.ดร\.|ศ\.ดร\.|นางสาว|นาง|นาย|ดร\.|ผศ\.|รศ\.|ศ\.)\s*(?P<first>[\u{0E01}-\u{0E3A}\u{0E40}-\u{0E4E}]{2,25})\s+(?P<last>[\u{0E01}-\u{0E3A}\u{0E40}-\u{0E4E}]{2,30})",
    )
    .expect("valid PERSON_RE")
});

static FISCAL_YEAR_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?:ประจำ)?ปีงบประมาณ\s*(?:พ\.ศ\.\s*)?(?P<year>25\d{2})")
        .expect("valid FISCAL_YEAR_RE")
});

static ACADEMIC_YEAR_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?:ประจำ)?ปีการศึกษา\s*(?:พ\.ศ\.\s*)?(?P<year>25\d{2})")
        .expect("valid ACADEMIC_YEAR_RE")
});

static SEMESTER_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"ภาคเรียนที่\s*(?P<term>[1-3])(?:\s*/\s*(?P<year1>25\d{2})|\s*ปีการศึกษา\s*(?:พ\.ศ\.\s*)?(?P<year2>25\d{2}))?",
    )
    .expect("valid SEMESTER_RE")
});

pub(crate) static DATE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?:(?P<anchor>ลงวันที่|ในวันที่|กำหนดจัดวันที่|วันที่จัดงาน|วันที่จัดโครงการ|วันที่จัดอบรม|วันที่จัดประชุม|วันที่จัด|วันที่)\s*)?(?P<day>[0-9]{1,2})\s*(?P<month>มกราคม|กุมภาพันธ์|มีนาคม|เมษายน|พฤษภาคม|มิถุนายน|กรกฎาคม|สิงหาคม|กันยายน|ตุลาคม|พฤศจิกายน|ธันวาคม|ม\.ค\.|ก\.พ\.|มี\.ค\.|เม\.ย\.|พ\.ค\.|มิ\.ย\.|ก\.ค\.|ส\.ค\.|ก\.ย\.|ต\.ค\.|พ\.ย\.|ธ\.ค\.)\s*(?:พ\.ศ\.\s*)?(?P<year>25\d{2})",
    )
    .expect("valid DATE_RE")
});

static LOCATION_LABEL_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"สถานที่(?:จัดงาน|จัดโครงการ|จัดอบรม|จัดประชุม|ดำเนินการ)?\s*:?\s*(?P<loc>[\u{0E01}-\u{0E3A}\u{0E40}-\u{0E4E}0-9A-Za-z.\-/]+(?:\s+[\u{0E01}-\u{0E3A}\u{0E40}-\u{0E4E}0-9A-Za-z.\-/]+){0,5})",
    )
    .expect("valid LOCATION_LABEL_RE")
});

static LOCATION_AT_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?:^|\s)ณ\s+(?P<loc>(?:ห้องประชุม|หอประชุม|อาคาร|โรงแรม|ศาลา|ศูนย์|สำนักงาน|โรงเรียน|วิทยาลัย|มหาวิทยาลัย|วัด|สนาม)[\u{0E01}-\u{0E3A}\u{0E40}-\u{0E4E}0-9A-Za-z.\-/]+(?:\s+[\u{0E01}-\u{0E3A}\u{0E40}-\u{0E4E}0-9A-Za-z.\-/]+){0,3})",
    )
    .expect("valid LOCATION_AT_RE")
});

static TABLE_BAHT_AMOUNT_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?P<amount>\d{1,3}(?:,\d{3})+|\d+)(?:\.(?P<satang>\d{1,2})|\.-)?\s*บาท")
        .expect("valid TABLE_BAHT_AMOUNT_RE")
});

static THAI_NUM_TOKEN_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[๐-๙]+(?:[.,][๐-๙]+)*").expect("valid THAI_NUM_TOKEN_RE"));

static ARABIC_NUM_TOKEN_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[0-9]+(?:[.,][0-9]+)*").expect("valid ARABIC_NUM_TOKEN_RE"));

// ============================================================================
// Main Analysis Entry Point
// ============================================================================

/// วิเคราะห์ความสอดคล้องของเอกสารทั้งฉบับ (พร้อมเทียบ `MasterProfile` หากระบุ)
pub fn analyze_consistency(
    blocks: &[DocumentBlock],
    profile: Option<&MasterProfile>,
) -> ConsistencyReport {
    let norm_blocks: Vec<NormalizedBlock<'_>> = blocks.iter().map(NormalizedBlock::new).collect();
    let mut issues: Vec<ConsistencyIssue> = Vec::new();

    // 1. ตรวจตัวเลขจำนวนเงินกับคำอ่านภาษาไทยในวงเล็บ และตรวจข้อผิดพลาดสูตร Excel (#REF!, #DIV/0!, #VALUE! ฯลฯ)
    check_baht_text_consistency(&norm_blocks, &mut issues);
    check_spreadsheet_formula_errors(&norm_blocks, &mut issues);

    // 2. สกัด Entity หลักก่อน เพื่อตรวจสอบว่าเอกสารนี้เป็น "รายงานรวมหลายโครงการ (เช่น SAR / รายงานประจำปี / แผนปฏิบัติการ)" หรือไม่
    let orgs = extract_organizations(&norm_blocks);
    let projects = extract_projects(&norm_blocks);
    let persons = extract_persons(&norm_blocks);
    let fiscal_years = extract_years(&norm_blocks, &FISCAL_YEAR_RE);
    let academic_years = extract_years(&norm_blocks, &ACADEMIC_YEAR_RE);
    let semesters = extract_semesters(&norm_blocks);
    let locations = extract_locations(&norm_blocks);
    let is_multi_project = is_multi_project_compilation(&norm_blocks, &projects);

    // 3. ตรวจความสอดคล้องของงบประมาณ ผลรวมตาราง และจำนวนกลุ่มเป้าหมาย
    // หมายเหตุ: ผลรวมตาราง (TableSum) ตรวจทุกเอกสารเสมอ;
    // แต่การเทียบงบ/กลุ่มเป้าหมายข้ามทั้งฉบับจะทำเฉพาะเอกสารเดี่ยว (ไม่ฟ้องผิดพลาดในรายงาน SAR ที่มีหลายสิบโครงการ)
    check_table_arithmetic_sums(&norm_blocks, &mut issues);
    if !is_multi_project {
        check_budget_consistency(&norm_blocks, &mut issues);
        check_target_group_consistency(&norm_blocks, &mut issues);
    }

    let audit_mode = profile
        .map(|m| m.effective_audit_mode())
        .unwrap_or(AuditMode::AgencyMaster);
    let use_majority_vote = audit_mode.uses_majority_vote();

    // 4. ตรวจ Fuzzy Match ภายในไฟล์เดียวกัน
    // - โหมดหน่วยงานอื่น / ทั่วไป: ใช้หลักเสียงข้างมาก (คำส่วนใหญ่=ถูก, ชี้เฉพาะจุดส่วนน้อยที่ผิด)
    // - โหมดหน่วยงานของฉัน (Master): เทียบคู่สะกดเพี้ยนตามเดิมโดยไม่ให้เสียงข้างมากมาทับ Master Profile
    check_fuzzy_entity_variants(
        &orgs,
        IssueCategory::Organization,
        "พบชื่อหน่วยงานสะกดไม่เหมือนกันในเอกสาร",
        identity_key,
        use_majority_vote,
        &mut issues,
    );
    check_fuzzy_entity_variants(
        &projects,
        IssueCategory::Project,
        "พบชื่อโครงการสะกดไม่เหมือนกันในเอกสาร",
        identity_key,
        use_majority_vote,
        &mut issues,
    );
    check_fuzzy_entity_variants(
        &persons,
        IssueCategory::Person,
        "พบชื่อบุคคลคล้ายกันแต่สะกดต่างกันในเอกสาร",
        strip_thai_honorific,
        use_majority_vote,
        &mut issues,
    );
    check_fuzzy_entity_variants(
        &locations,
        IssueCategory::Location,
        "พบชื่อสถานที่จัดงานสะกดไม่เหมือนกันในเอกสาร",
        identity_key,
        use_majority_vote,
        &mut issues,
    );

    // 5. ตรวจความขัดแย้งของปีงบประมาณ ปีการศึกษา ภาคเรียน วันที่ (ปฏิทินผิดตรวจทุกไฟล์เสมอ) และรูปแบบเลขไทย/อารบิก
    if !is_multi_project {
        check_year_consistency(
            &fiscal_years,
            IssueCategory::FiscalYear,
            "ปีงบประมาณ",
            &mut issues,
        );
        check_year_consistency(
            &academic_years,
            IssueCategory::FiscalYear,
            "ปีการศึกษา",
            &mut issues,
        );
        check_semester_consistency(&semesters, &mut issues);
    }
    check_dates(&norm_blocks, is_multi_project, &mut issues);
    check_mixed_numeral_style(blocks, &mut issues);

    // 6. แยกเกณฑ์ตามโหมดที่ผู้ใช้เลือกอย่างชัดเจน:
    // - AgencyMaster: อิง Master Profile ของหน่วยงานเราเต็มรูปแบบเหมือนเดิม
    // - ExternalMajority: ไม่อิง Master ของเรา แต่ใช้ระบบเสียงข้างมาก (วลี + รหัส ศธ) + กฎ สกร. ทั่วไป
    // - General: ไม่อิง Master และไม่ใช้กฎราชการ L1–L2 แต่ใช้ระบบเสียงข้างมาก (วลี) + คณิต/วันที่
    match audit_mode {
        AuditMode::AgencyMaster => {
            if let Some(master) = profile {
                check_master_profile(
                    &norm_blocks,
                    master,
                    is_multi_project,
                    &orgs,
                    &projects,
                    &persons,
                    &locations,
                    &fiscal_years,
                    &academic_years,
                    &semesters,
                    &mut issues,
                );
            }
        }
        AuditMode::ExternalMajority => {
            check_majority_phrase_outliers(&norm_blocks, &mut issues);
            check_majority_doc_code_consensus(&norm_blocks, &mut issues);
        }
        AuditMode::General => {
            check_majority_phrase_outliers(&norm_blocks, &mut issues);
        }
    }

    // 7. ตรวจกฎราชการ 4 ชั้น (ในโหมดหน่วยงานอื่น ยกเว้นเฉพาะรหัส ศธ ของหน่วยงานเรา แต่ยังตรวจ กศน.→สกร., ระเบียบ, คณิต ครบ)
    let gov_profile_owned: Option<MasterProfile> = profile.map(|m| {
        if audit_mode == AuditMode::ExternalMajority {
            let mut cloned = m.clone();
            cloned.agency_code = None;
            cloned
        } else {
            m.clone()
        }
    });
    let gov_issues =
        crate::gov_rules::analyze_gov_layers_1_to_3(blocks, gov_profile_owned.as_ref(), &issues);
    issues.extend(gov_issues);

    // เรียงตามระดับความรุนแรง (Error -> Warning -> Info) แล้วตามตำแหน่งแรกที่พบในเอกสาร
    issues.sort_by(|a, b| {
        b.severity.cmp(&a.severity).then_with(|| {
            let a_idx = a.occurrences.first().map(|o| o.block_index).unwrap_or(usize::MAX);
            let b_idx = b.occurrences.first().map(|o| o.block_index).unwrap_or(usize::MAX);
            a_idx.cmp(&b_idx)
        })
    });

    // คำนวณลำดับการปรากฏจริง (1-based occurrence_index) ของทุกจุดใน Story เดียวกัน
    // เพื่อให้ Word ไฮไลต์เฉพาะตำแหน่งที่ถูกต้องแม้ข้อความซ้ำกันหลายบรรทัด
    populate_exact_occurrence_indices(blocks, &mut issues);

    for (i, issue) in issues.iter_mut().enumerate() {
        issue.id = format!("ISSUE-{:03}", i + 1);
    }

    ConsistencyReport {
        total_blocks: blocks.len(),
        issue_count: issues.len(),
        issues,
    }
}

// ============================================================================
// 1. Thai Baht Text Check
// ============================================================================

fn check_baht_text_consistency(
    blocks: &[NormalizedBlock<'_>],
    issues: &mut Vec<ConsistencyIssue>,
) {
    let mut checked_blocks: BTreeSet<usize> = BTreeSet::new();

    // 1. กรณีตัวเลขและคำอ่านอยู่ในบรรทัดเดียวกัน เช่น "1,104 บาท (หนึ่งพัน...)"
    for nb in blocks {
        for caps in BAHT_TEXT_RE.captures_iter(&nb.normalized) {
            checked_blocks.insert(nb.block.index);
            let amount_str = &caps["amount"];
            let satang_str = caps.name("satang").map(|m| m.as_str());
            let raw_words = &caps["words"];

            let Some(satang_total) = parse_baht_to_satang(amount_str, satang_str) else {
                continue;
            };

            let expected = satang_to_thai_baht_text(satang_total);
            let actual_compact: String = raw_words
                .chars()
                .filter(|c| !c.is_whitespace() && *c != '-')
                .collect();

            let matches_zero_baht_variant = satang_total > 0
                && satang_total < 100
                && actual_compact == format!("ศูนย์บาท{expected}");

            if actual_compact != expected && !matches_zero_baht_variant {
                let formatted_amount = format_satang_baht(satang_total);
                let words_match = caps.name("words").expect("words capture");
                let occ = nb.make_occurrence(
                    words_match.start(),
                    words_match.end(),
                    format!("{formatted_amount} ({actual_compact})"),
                );

                issues.push(ConsistencyIssue {
                    id: String::new(),
                    category: IssueCategory::BahtText,
                    badge_label: IssueCategory::BahtText.badge_label().to_string(),
                    severity: Severity::Error,
                    title: format!("ตัวเลขจำนวนเงินไม่ตรงกับคำอ่าน ({formatted_amount})"),
                    message: format!(
                        "พบตัวเลข {formatted_amount} แต่คำอ่านในวงเล็บระบุว่า \"({actual_compact})\" ควรเป็น \"({expected})\""
                    ),
                    expected: Some(expected),
                    replace_target: Some(raw_words.trim().to_string()),
                    similarity_score: None,
                    occurrences: vec![occ],
                });
            }
        }
    }

    // 2. กรณีตัวเลขยอดรวมอยู่บรรทัด/ตารางก่อนหน้า และคำอ่านตัวอักษรอยู่บรรทัดถัดมา
    // เช่น [T204] รวมเงิน | - | 1,104.-  ตามด้วย  [P205] จำนวนเงินรวมทั้งสิ้น (ตัวอักษร) (ห้าร้อยห้าสิบสองบาทถ้วน)
    for idx in 1..blocks.len() {
        let nb = &blocks[idx];
        if checked_blocks.contains(&nb.block.index) {
            continue;
        }
        let Some(caps) = STANDALONE_BAHT_TEXT_RE.captures(&nb.normalized) else {
            continue;
        };
        let raw_words = &caps["words"];
        let actual_compact: String = raw_words
            .chars()
            .filter(|c| !c.is_whitespace() && *c != '-')
            .collect();
        if actual_compact.is_empty() {
            continue;
        }

        // ค้นหายอดรวมใน 1–2 บล็อกก่อนหน้า (ต้องเป็นบรรทัดยอดรวมหรือแถวรวมเงิน)
        let mut prev_amount: Option<(usize, u64, String)> = None;
        for back in 1..=2 {
            if idx < back {
                break;
            }
            let prev = &blocks[idx - back];
            let is_total_prev = prev.normalized.contains("รวมเงิน")
                || prev.normalized.contains("รวมเป็นเงิน")
                || prev.normalized.contains("รวมทั้งสิ้น")
                || prev.normalized.contains("ยอดรวม")
                || prev.normalized.contains("จำนวนเงิน");
            if !is_total_prev {
                continue;
            }
            if let Some(sat) = extract_row_total_satang(&prev.normalized) {
                prev_amount = Some((idx - back, sat, prev.normalized.clone()));
                break;
            }
        }

        let Some((prev_idx, satang_total, _)) = prev_amount else {
            continue;
        };
        let expected = satang_to_thai_baht_text(satang_total);
        let matches_zero_baht_variant = satang_total > 0
            && satang_total < 100
            && actual_compact == format!("ศูนย์บาท{expected}");

        if actual_compact != expected && !matches_zero_baht_variant {
            let formatted_amount = format_satang_baht(satang_total);
            let words_match = caps.name("words").expect("words capture");
            let occ_words = nb.make_occurrence(
                words_match.start(),
                words_match.end(),
                format!("ตัวอักษร: ({actual_compact})"),
            );
            let prev_nb = &blocks[prev_idx];
            let occ_prev = prev_nb.make_occurrence(
                0,
                prev_nb.normalized.len().min(60),
                format!("ยอดรวม: {formatted_amount}"),
            );

            issues.push(ConsistencyIssue {
                id: String::new(),
                category: IssueCategory::BahtText,
                badge_label: IssueCategory::BahtText.badge_label().to_string(),
                severity: Severity::Error,
                title: format!("ยอดรวมไม่ตรงกับคำอ่านตัวอักษรบรรทัดถัดไป ({formatted_amount})"),
                message: format!(
                    "ยอดรวมด้านบนระบุ {formatted_amount} แต่บรรทัดตัวอักษรเขียนว่า \"({actual_compact})\" ควรเป็น \"({expected})\""
                ),
                expected: Some(expected),
                replace_target: Some(raw_words.trim().to_string()),
                similarity_score: None,
                occurrences: vec![occ_prev, occ_words],
            });
        }
    }
}

/// ดึงยอดเงินจากแถวรวม (รองรับทั้ง "รวมเงินทั้งสิ้น | 184", "รวมเป็นเงิน | 1,104. -", "รวมเงิน | - | 1,104.- | -", "รวมทั้งสิ้น 1,104 บาท")
fn extract_row_total_satang(norm: &str) -> Option<u64> {
    // 1. ลองแยกเซลล์ด้วย `|` แล้วหาเซลล์ตัวเลขเงินตัวสุดท้าย (ข้ามขีด `-` และวันที่)
    if norm.contains('|') {
        let mut last_sat: Option<u64> = None;
        for cell in norm.split('|') {
            let t = cell.trim();
            if t.is_empty() || t == "-" {
                continue;
            }
            if let Some(sat) = parse_standalone_money_cell(t, true) {
                last_sat = Some(sat);
            }
        }
        if last_sat.is_some() {
            return last_sat;
        }
    }
    // 2. กรณีย่อหน้าปกติ เช่น "รวมทั้งสิ้น 1,104 บาท" หรือ "รวมเป็นเงิน 1,104.-"
    EXPLICIT_MONEY_RE
        .captures_iter(norm)
        .filter_map(|c| parse_baht_to_satang(&c["amount"], c.name("satang").map(|m| m.as_str())))
        .last()
}

/// แปลงเซลล์เดี่ยวของตารางเป็นสตางค์ (กันเลขบัญชี 10 หลัก, เลขบัตร 13 หลัก, ปี พ.ศ. 25xx, และลำดับที่ 1.)
fn parse_standalone_money_cell(cell: &str, allow_plain_int: bool) -> Option<u64> {
    let trimmed = cell.trim();
    if trimmed.is_empty() || trimmed == "-" {
        return None;
    }
    let caps = CELL_MONEY_RE.captures(trimmed)?;
    let amt = &caps["amount"];
    let sat = caps.name("satang").map(|m| m.as_str());
    let has_money_marker = trimmed.contains("บาท")
        || trimmed.contains(".-")
        || trimmed.contains(". -")
        || trimmed.contains(',')
        || sat.is_some();

    if !has_money_marker && !allow_plain_int {
        return None;
    }

    let digits_only: String = amt.chars().filter(|c| c.is_ascii_digit()).collect();
    // กันเลขบัญชีธนาคาร (8–12 หลักไม่มีลูกน้ำ/ทศนิยม) หรือเลขบัตรประชาชน (13 หลัก)
    if !has_money_marker && digits_only.len() >= 8 {
        return None;
    }
    // กันปี พ.ศ. โดดๆ เช่น 2568, 2569, 2570
    if !has_money_marker && (digits_only == "2567" || digits_only == "2568" || digits_only == "2569" || digits_only == "2570" || digits_only == "2571") {
        return None;
    }
    parse_baht_to_satang(amt, sat)
}

// ============================================================================
// 2. Number & Currency Consistency Checks
// ============================================================================

fn check_budget_consistency(blocks: &[NormalizedBlock<'_>], issues: &mut Vec<ConsistencyIssue>) {
    let mut by_amount: BTreeMap<u64, Vec<IssueOccurrence>> = BTreeMap::new();

    for nb in blocks {
        for caps in BUDGET_TOTAL_RE.captures_iter(&nb.normalized) {
            let full = caps.get(0).expect("full capture");

            // ข้ามรายการคงเหลือ/เบิกจ่ายแล้ว หรืออัตราต่อหน่วย เช่น "กิโลเมตรละ 4 บาท", "184 บาทต่อคัน"
            let before = tail_chars(&nb.normalized[..full.start()], 16);
            let after = head_chars(&nb.normalized[full.end()..], 10);
            if is_non_total_budget_context(before, after) {
                continue;
            }

            let amount_str = &caps["amount"];
            let satang_str = caps.name("satang").map(|m| m.as_str());
            let Some(satang_total) = parse_baht_to_satang(amount_str, satang_str) else {
                continue;
            };

            let formatted = format_satang_baht(satang_total);
            // ไฮไลต์เฉพาะช่วงตัวเลข + บาท (ไม่รวมตัวคั่นตาราง " | " หรือคำนำหน้ายาว)
            let amt_match = caps.name("amount").expect("amount capture");
            let occ = nb.make_occurrence(amt_match.start(), full.end(), formatted);
            by_amount.entry(satang_total).or_default().push(occ);
        }
    }

    if by_amount.len() > 1 {
        let mut all_occurrences: Vec<IssueOccurrence> = by_amount
            .values()
            .flat_map(|v| v.iter().cloned())
            .collect();
        all_occurrences.sort_by_key(|o| o.block_index);

        let distinct_labels: Vec<String> = by_amount
            .keys()
            .map(|&s| format_satang_baht(s))
            .collect();

        issues.push(ConsistencyIssue {
            id: String::new(),
            category: IssueCategory::Budget,
            badge_label: IssueCategory::Budget.badge_label().to_string(),
            severity: Severity::Error,
            title: format!("ยอดงบประมาณ/ยอดรวมไม่ตรงกัน ({} ค่า)", distinct_labels.len()),
            message: format!(
                "พบยอดงบประมาณหรือยอดรวมทั้งสิ้นไม่สอดคล้องกันในเอกสาร: {}",
                distinct_labels.join(" เทียบกับ ")
            ),
            expected: None,
            replace_target: None,
            similarity_score: None,
            occurrences: all_occurrences,
        });
    }
}

/// ตรวจจับข้อผิดพลาดของสูตรคำนวณในไฟล์ Excel / ODS / CSV (#REF!, #DIV/0!, #VALUE!, #NAME?, #N/A ฯลฯ)
fn check_spreadsheet_formula_errors(
    blocks: &[NormalizedBlock<'_>],
    issues: &mut Vec<ConsistencyIssue>,
) {
    const FORMULA_ERRORS: &[(&str, &str)] = &[
        ("#DIV/0!", "หารด้วยศูนย์ (ตรวจสอบตัวหารหรือครอบด้วย IFERROR)"),
        ("#REF!", "อ้างอิงเซลล์ที่ถูกลบไปแล้ว"),
        ("#VALUE!", "ชนิดข้อมูลในสูตรไม่ถูกต้อง (เช่น นำข้อความมาบวกลบกับตัวเลข)"),
        ("#NAME?", "สะกดชื่อฟังก์ชันหรือชื่อช่วงเซลล์ในสูตรผิด"),
        ("#N/A", "สูตรค้นหา (เช่น VLOOKUP/XLOOKUP) ไม่พบค่าที่ตรงกัน"),
        ("#NUM!", "ผลลัพธ์ทางคณิตศาสตร์ไม่ถูกต้องหรือเกินขอบเขต"),
        ("#NULL!", "ระบุช่วงอ้างอิงเซลล์ไม่ถูกต้อง"),
        ("#SPILL!", "ช่วงเซลล์ปลายทางของสูตรมีข้อมูลขวางอยู่"),
        ("#CALC!", "เกิดข้อผิดพลาดในการคำนวณอาร์เรย์"),
    ];

    for nb in blocks {
        for &(token, explain) in FORMULA_ERRORS {
            let mut search_from = 0;
            while let Some(rel) = nb.normalized[search_from..].find(token) {
                let start = search_from + rel;
                let end = start + token.len();
                search_from = end;
                let occ = nb.make_occurrence(start, end, token.to_string());
                issues.push(ConsistencyIssue {
                    id: String::new(),
                    category: IssueCategory::SpreadsheetFormula,
                    badge_label: IssueCategory::SpreadsheetFormula.badge_label().to_string(),
                    severity: Severity::Error,
                    title: format!("พบสูตรคำนวณผิดพลาด: {token}"),
                    message: format!("ตรวจพบค่าผิดพลาด {token} ในตาราง — {explain}"),
                    expected: None,
                    replace_target: None,
                    similarity_score: None,
                    occurrences: vec![occ],
                });
            }
        }
    }
}

/// ตรวจสอบความถูกต้องทางคณิตศาสตร์ของตารางงบประมาณ/เบิกจ่าย และเลขลำดับแถวในตาราง
///
/// รองรับทั้งรูปแบบ `1,104 บาท`, `552.-`, `1,104. -`, และเลขจำนวนเงินในคอลัมน์ `จำนวนเงิน`/`รวม`
/// พร้อมตรวจแม้มีรายการย่อยเพียง 1 แถวเทียบกับแถว `รวมเป็นเงิน`/`รวมเงินทั้งสิ้น` (จับกรณีลืมใส่ชื่อคนที่ 2!)
fn check_table_arithmetic_sums(
    blocks: &[NormalizedBlock<'_>],
    issues: &mut Vec<ConsistencyIssue>,
) {
    let mut item_sum: u64 = 0;
    let mut item_count: usize = 0;
    let mut item_occurrences: Vec<IssueOccurrence> = Vec::new();
    let mut current_sheet: Option<&str> = None;
    let mut table_has_money_header = false;
    let mut table_has_seq_col = false;
    let mut last_seq_num: Option<(u32, usize)> = None;

    for nb in blocks {
        if nb.block.section_type != SectionType::Table {
            item_sum = 0;
            item_count = 0;
            item_occurrences.clear();
            current_sheet = None;
            table_has_money_header = false;
            table_has_seq_col = false;
            last_seq_num = None;
            continue;
        }

        // หากเป็นไฟล์ Excel ให้รีเซ็ตยอดสะสมเมื่อขึ้นชีตใหม่
        let block_sheet = nb
            .block
            .source_part
            .strip_prefix("excel:")
            .and_then(|s| s.split('|').next());
        if block_sheet != current_sheet {
            item_sum = 0;
            item_count = 0;
            item_occurrences.clear();
            current_sheet = block_sheet;
            table_has_money_header = false;
            table_has_seq_col = false;
            last_seq_num = None;
        }

        // ตรวจแถวหัวตาราง (Header Row)
        let is_header_row = (nb.normalized.contains("จำนวนเงิน")
            || nb.normalized.contains("รายละเอียด")
            || nb.normalized.contains("ชื่อ - สกุล")
            || nb.normalized.contains("ลำดับที่")
            || nb.normalized.contains("ค่าใช้จ่าย"))
            && !nb.normalized.contains("รวมเป็นเงิน")
            && !nb.normalized.contains("รวมเงิน")
            && !nb.normalized.contains("รวมทั้งสิ้น");

        if is_header_row {
            // ถ้าเริ่มตารางใหม่ติดกัน ให้รีเซ็ตตัวนับ
            if nb.normalized.contains("ลำดับที่")
                || nb.normalized.starts_with("ที่ |")
                || nb.normalized.starts_with("วัน เดือน ปี")
            {
                item_sum = 0;
                item_count = 0;
                item_occurrences.clear();
                last_seq_num = None;
            }
            if nb.normalized.contains("จำนวนเงิน")
                || nb.normalized.contains("รวม")
                || nb.normalized.contains("บาท")
                || nb.normalized.contains("ค่าใช้จ่าย")
            {
                table_has_money_header = true;
            }
            if nb.normalized.starts_with("ลำดับ") || nb.normalized.starts_with("ที่ |") {
                table_has_seq_col = true;
            }
            continue;
        }

        let is_total_row = nb.normalized.contains("รวมทั้งสิ้น")
            || nb.normalized.contains("รวมเงินทั้งสิ้น")
            || nb.normalized.contains("รวมเป็นเงิน")
            || nb.normalized.contains("ยอดรวม")
            || nb.normalized.trim_start().starts_with("รวมเงิน");

        // ข้ามแถวรวมย่อย (เช่น "รวมย่อย", "รวมหมวด", "รวมค่า...") เพื่อไม่ให้บวกซ้ำกับรายการย่อย
        let trimmed_row = nb.normalized.trim_start();
        let is_subtotal_row = !is_total_row
            && (trimmed_row.starts_with("รวมย่อย")
                || trimmed_row.starts_with("รวมหมวด")
                || trimmed_row.starts_with("รวมค่า")
                || trimmed_row.starts_with("รวม "));
        if is_subtotal_row {
            continue;
        }

        // ตรวจเลขลำดับซ้ำในตาราง (เช่น แถว 1 "1." แล้วแถว 2 ก็ยังเป็น "1." แทนที่จะเป็น "2.")
        if table_has_seq_col && !is_total_row {
            if let Some(first_cell) = nb.normalized.split('|').next() {
                if let Some(caps) = SEQ_ROW_NUM_RE.captures(first_cell) {
                    if let Ok(seq) = caps["num"].parse::<u32>() {
                        if let Some((prev_seq, _prev_bidx)) = last_seq_num {
                            if seq == prev_seq {
                                let expected_seq = prev_seq + 1;
                                let occ = nb.make_occurrence(
                                    0,
                                    first_cell.len().min(nb.normalized.len()),
                                    format!("ลำดับซ้ำ: {}", first_cell.trim()),
                                );
                                issues.push(ConsistencyIssue {
                                    id: String::new(),
                                    category: IssueCategory::TableSum,
                                    badge_label: IssueCategory::TableSum.badge_label().to_string(),
                                    severity: Severity::Warning,
                                    title: format!(
                                        "เลขลำดับในตารางซ้ำกัน ({prev_seq} ซ้ำ 2 แถว)"
                                    ),
                                    message: format!(
                                        "พบแถวลำดับที่ {seq} ซ้ำกับแถวก่อนหน้า (อาจคัดลอกแถวมาแล้วลืมแก้เลขลำดับเป็น {expected_seq})"
                                    ),
                                    expected: Some(format!("{expected_seq}.")),
                                    replace_target: None,
                                    similarity_score: None,
                                    occurrences: vec![occ],
                                });
                            }
                        }
                        last_seq_num = Some((seq, nb.block.index));
                    }
                }
            }
        }

        // ดึงจำนวนเงินของแถวอย่างแม่นยำ (รองรับทั้ง "552.-", "1,104. -", "184" ในคอลัมน์จำนวนเงิน, และ "... บาท")
        let row_amount = extract_table_row_money_span(nb, table_has_money_header, is_total_row);

        if is_total_row {
            if item_count >= 1 {
                if let Some((start, end, declared_total)) = row_amount {
                    if item_sum != declared_total {
                        let expected_fmt = format_satang_baht(item_sum);
                        let declared_fmt = format_satang_baht(declared_total);
                        let mut occs = item_occurrences.clone();
                        occs.push(nb.make_occurrence(start, end, format!("ยอดรวม: {declared_fmt}")));
                        issues.push(ConsistencyIssue {
                            id: String::new(),
                            category: IssueCategory::TableSum,
                            badge_label: IssueCategory::TableSum.badge_label().to_string(),
                            severity: Severity::Error,
                            title: format!("ผลรวมตารางไม่ตรงกับรายการย่อย ({declared_fmt})"),
                            message: format!(
                                "บวกรายการย่อย {item_count} แถวได้ {expected_fmt} แต่แถวรวมระบุ {declared_fmt}"
                            ),
                            expected: Some(expected_fmt),
                            replace_target: None,
                            similarity_score: None,
                            occurrences: occs,
                        });
                    }
                }
            }
            item_sum = 0;
            item_count = 0;
            item_occurrences.clear();
            last_seq_num = None;
        } else if let Some((start, end, satang)) = row_amount {
            item_sum = item_sum.saturating_add(satang);
            item_count += 1;
            if item_occurrences.len() < 4 {
                item_occurrences.push(nb.make_occurrence(start, end, format_satang_baht(satang)));
            }
        }
    }
}

/// ดึงช่วง (start, end, satang) ของจำนวนเงินประจำแถวตาราง (ข้ามคอลัมน์ลำดับที่, เลขบัญชี, วันที่, และอัตราต่อหน่วย)
fn extract_table_row_money_span(
    nb: &NormalizedBlock<'_>,
    table_has_money_header: bool,
    is_total_row: bool,
) -> Option<(usize, usize, u64)> {
    // 1. แยกเซลล์ด้วย `|` แล้วหาเซลล์จำนวนเงินที่ถูกต้อง (เริ่มจากขวาไปซ้าย เพื่อให้ได้คอลัมน์ "รวม" / "จำนวนเงิน")
    let mut cell_spans: Vec<(usize, usize, &str)> = Vec::new();
    let mut offset = 0usize;
    for seg in nb.normalized.split('|') {
        let start = offset;
        let end = start + seg.len();
        cell_spans.push((start, end, seg));
        offset = end + 1;
    }

    if cell_spans.len() >= 2 {
        // คอลัมน์แรก (index 0) ในแถวปกติมักเป็นลำดับที่ ("1", "2") หรือวันที่ — ข้ามเมื่อไม่ใช่แถวรวม
        let min_col = if is_total_row { 0 } else { 1 };
        let allow_plain = table_has_money_header || is_total_row;

        // วนจากขวาไปซ้าย หาเซลล์เงินตัวท้ายสุด (ข้ามหมายเหตุ/วันที่ เช่น "ก.ค 69" หรือ "-")
        for &(c_start, c_end, raw_cell) in cell_spans[min_col..].iter().rev() {
            let trimmed = raw_cell.trim();
            if trimmed.is_empty() || trimmed == "-" {
                continue;
            }
            if let Some(sat) = parse_standalone_money_cell(trimmed, allow_plain) {
                let lead_ws = raw_cell.len() - raw_cell.trim_start().len();
                let s = c_start + lead_ws;
                let e = (s + trimmed.len()).min(c_end);
                return Some((s, e, sat));
            }
        }
    }

    // 2. Fallback: หา "... บาท" หรือ "xxx.-" ในข้อความแถว (รองรับ Excel/CSV ที่มีหลายคำในเซลล์)
    TABLE_BAHT_AMOUNT_RE
        .captures_iter(&nb.normalized)
        .filter_map(|caps| {
            let m = caps.get(0)?;
            let before = tail_chars(&nb.normalized[..m.start()], 12);
            let after = head_chars(&nb.normalized[m.end()..], 8);
            if is_non_total_budget_context(before, after) {
                return None;
            }
            let satang =
                parse_baht_to_satang(&caps["amount"], caps.name("satang").map(|s| s.as_str()))?;
            Some((m.start(), m.end(), satang))
        })
        .last()
}

/// ตรวจการปะปนระหว่างเลขไทย (๐-๙) และเลขอารบิก (0-9) ในหนังสือราชการฉบับเดียวกัน
fn check_mixed_numeral_style(blocks: &[DocumentBlock], issues: &mut Vec<ConsistencyIssue>) {
    let mut thai_samples: Vec<IssueOccurrence> = Vec::new();
    let mut arabic_samples: Vec<IssueOccurrence> = Vec::new();

    for b in blocks {
        if thai_samples.len() < 2 {
            if let Some(m) = THAI_NUM_TOKEN_RE.find(&b.text) {
                thai_samples.push(IssueOccurrence {
                    block_index: b.index,
                    section_type: b.section_type,
                    matched_value: format!("เลขไทย: {}", m.as_str()),
                    original_text: m.as_str().to_string(),
                    occurrence_index: 1,
                    context_snippet: extract_context_snippet(&b.text, m.start(), m.end(), 24),
                    source_part: b.source_part.clone(),
                });
            }
        }
        if arabic_samples.len() < 2 {
            for m in ARABIC_NUM_TOKEN_RE.find_iter(&b.text) {
                // ข้ามเลขอารบิกที่ติดกับตัวอักษรภาษาอังกฤษ เช่น ISO9001, COVID-19, 100% -> นับเฉพาะเลขเดี่ยว/เลขไทยบริบท
                let prev_ascii_alpha = b.text[..m.start()]
                    .chars()
                    .next_back()
                    .map(|c| c.is_ascii_alphabetic())
                    .unwrap_or(false);
                let next_ascii_alpha = b.text[m.end()..]
                    .chars()
                    .next()
                    .map(|c| c.is_ascii_alphabetic())
                    .unwrap_or(false);
                if prev_ascii_alpha || next_ascii_alpha {
                    continue;
                }
                arabic_samples.push(IssueOccurrence {
                    block_index: b.index,
                    section_type: b.section_type,
                    matched_value: format!("เลขอารบิก: {}", m.as_str()),
                    original_text: m.as_str().to_string(),
                    occurrence_index: 1,
                    context_snippet: extract_context_snippet(&b.text, m.start(), m.end(), 24),
                    source_part: b.source_part.clone(),
                });
                break;
            }
        }
    }

    if !thai_samples.is_empty() && !arabic_samples.is_empty() {
        let mut occs = Vec::with_capacity(4);
        occs.extend(thai_samples);
        occs.extend(arabic_samples);
        occs.sort_by_key(|o| o.block_index);

        issues.push(ConsistencyIssue {
            id: String::new(),
            category: IssueCategory::NumeralStyle,
            badge_label: IssueCategory::NumeralStyle.badge_label().to_string(),
            severity: Severity::Info,
            title: "พบการใช้เลขไทย (๐-๙) ปะปนกับเลขอารบิก (0-9)".to_string(),
            message: "เอกสารราชการควรใช้ระบบตัวเลขรูปแบบเดียวกันทั้งฉบับ (เช่น เลขไทยทั้งหมดตามระเบียบงานสารบรรณ)".to_string(),
            expected: None,
            replace_target: None,
            similarity_score: None,
            occurrences: occs,
        });
    }
}

fn is_non_total_budget_context(before: &str, after: &str) -> bool {
    let before_exclusions = [
        "คงเหลือ",
        "เบิกจ่ายแล้ว",
        "จ่ายแล้ว",
        "หัก",
        "อัตรา",
        "คนละ",
        "วันละ",
        "ชั่วโมงละ",
        "กิโลเมตรละ",
        "คันละ",
        "รายละ",
        "ชุดละ",
        "รายการละ",
        "ปีละ",
        "เดือนละ",
        "งวดที่",
        "ครั้งที่",
        "ส่วนที่",
        "ระยะที่",
    ];
    let after_trimmed = after.trim_start();
    let after_exclusions = ["ต่อคน", "ต่อวัน", "ต่อชั่วโมง", "ต่อคัน", "ต่อชุด", "ต่อราย", "/คน", "/วัน", "/คัน"];

    before_exclusions.iter().any(|kw| before.contains(kw))
        || after_exclusions.iter().any(|kw| after_trimmed.starts_with(kw))
}

fn check_target_group_consistency(
    blocks: &[NormalizedBlock<'_>],
    issues: &mut Vec<ConsistencyIssue>,
) {
    let mut by_count: BTreeMap<u64, Vec<IssueOccurrence>> = BTreeMap::new();

    for nb in blocks {
        for caps in TARGET_GROUP_RE.captures_iter(&nb.normalized) {
            let full = caps.get(0).expect("full capture");
            let count_clean: String = caps["count"].chars().filter(|c| *c != ',').collect();
            let Ok(count) = count_clean.parse::<u64>() else {
                continue;
            };
            let unit = &caps["unit"];
            let cnt_match = caps.name("count").expect("count capture");
            let occ = nb.make_occurrence(
                cnt_match.start(),
                full.end(),
                format!("{} {unit}", format_with_commas(count)),
            );
            by_count.entry(count).or_default().push(occ);
        }
    }

    if by_count.len() > 1 {
        let mut all_occurrences: Vec<IssueOccurrence> = by_count
            .values()
            .flat_map(|v| v.iter().cloned())
            .collect();
        all_occurrences.sort_by_key(|o| o.block_index);

        let distinct_labels: Vec<String> = by_count
            .keys()
            .map(|&n| format!("{} คน/ราย", format_with_commas(n)))
            .collect();

        issues.push(ConsistencyIssue {
            id: String::new(),
            category: IssueCategory::TargetGroup,
            badge_label: IssueCategory::TargetGroup.badge_label().to_string(),
            severity: Severity::Error,
            title: format!("จำนวนกลุ่มเป้าหมายไม่ตรงกัน ({} ค่า)", distinct_labels.len()),
            message: format!(
                "พบจำนวนกลุ่มเป้าหมาย/ผู้เข้าร่วมโครงการไม่สอดคล้องกันในเอกสาร: {}",
                distinct_labels.join(" เทียบกับ ")
            ),
            expected: None,
            replace_target: None,
            similarity_score: None,
            occurrences: all_occurrences,
        });
    }
}

// ============================================================================
// 3. Entity Extraction (Keyword Anchoring + Thai Clause Boundary Trimming)
// ============================================================================

#[derive(Debug, Clone)]
struct ExtractedEntity {
    canonical: String,
    occurrence: IssueOccurrence,
}

const ORG_STOP_PHRASES: &[&str] = &[
    "ขอความอนุเคราะห์",
    "มีความประสงค์",
    "จึงเรียนมาเพื่อ",
    "ขออนุมัติ",
    "ขอรายงาน",
    "ขอส่ง",
    "ขอเชิญ",
    "ได้จัด",
    "ได้ดำเนิน",
    "ดำเนินการ",
    "จัดทำ",
    "จัดโครงการ",
    "ประจำปีงบประมาณ",
    "ประจำปี",
    "ปีงบประมาณ",
    "ลงวันที่",
    "วันที่",
    "เรื่อง",
    "โทร",
    "อีเมล",
    "ดังนี้",
    "ดังต่อไปนี้",
    "ร่วมกับ",
    "มีความยินดี",
    "เพื่อ",
];

fn extract_organizations(blocks: &[NormalizedBlock<'_>]) -> Vec<ExtractedEntity> {
    let mut results = Vec::new();
    for nb in blocks {
        for caps in ORG_RE.captures_iter(&nb.normalized) {
            let m = caps.name("org").expect("org capture");
            let trimmed = trim_at_stop_phrases(m.as_str(), ORG_STOP_PHRASES);
            let char_len = trimmed.chars().count();

            // กรองคำสั้นหรือคำทั่วไปที่ไม่ใช่ชื่อหน่วยงาน เช่น "ศูนย์บาท", "ศูนย์กลาง", "กรมธรรม์"
            if char_len < 8
                || trimmed.starts_with("ศูนย์บาท")
                || trimmed == "ศูนย์กลาง"
                || trimmed.starts_with("กรมธรรม์")
            {
                continue;
            }

            let end_byte = m.start() + trimmed.len();
            let canonical = collapse_spaces(trimmed);
            let occ = nb.make_occurrence(m.start(), end_byte, canonical.clone());
            results.push(ExtractedEntity {
                canonical,
                occurrence: occ,
            });
        }
    }
    results
}

const PROJECT_STOP_PHRASES: &[&str] = &[
    "ประจำปีงบประมาณ",
    "ประจำปี",
    "ปีงบประมาณ",
    "ปีการศึกษา",
    "งบประมาณ",
    "ระหว่างวันที่",
    "ในวันที่",
    "วันที่",
    "กลุ่มเป้าหมาย",
    "มีวัตถุประสงค์",
    "เพื่อขออนุมัติ",
    "ขออนุมัติ",
    "โดยใช้งบประมาณ",
    "รวมทั้งสิ้น",
    "จำนวน",
    "ดังนี้",
    "ได้จัด",
    " ณ ",
];

fn extract_projects(blocks: &[NormalizedBlock<'_>]) -> Vec<ExtractedEntity> {
    let mut results = Vec::new();
    for nb in blocks {
        for caps in PROJECT_RE.captures_iter(&nb.normalized) {
            let m = caps.name("proj").expect("proj capture");
            let trimmed = trim_at_stop_phrases(m.as_str(), PROJECT_STOP_PHRASES);
            if trimmed.chars().count() < 12 {
                continue;
            }
            let end_byte = m.start() + trimmed.len();
            let canonical = collapse_spaces(trimmed);
            let occ = nb.make_occurrence(m.start(), end_byte, canonical.clone());
            results.push(ExtractedEntity {
                canonical,
                occurrence: occ,
            });
        }
    }
    results
}

const PERSON_SURNAME_EXCLUSIONS: &[&str] = &[
    "ตำแหน่ง",
    "ผู้อำนวยการ",
    "รองผู้อำนวยการ",
    "หัวหน้า",
    "เจ้าหน้าที่",
    "ครู",
    "นักวิชาการ",
    "พนักงาน",
    "ลูกจ้าง",
    "ประธาน",
    "กรรมการ",
    "เลขานุการ",
    "และ",
    "กับ",
    "พร้อม",
    "ได้",
    "ขอ",
    "เป็น",
    "ใน",
    "ณ",
    "วันที่",
    "เรื่อง",
    "สังกัด",
    "รักษาการ",
    "ปฏิบัติหน้าที่",
    "โครงการ",
    "งบประมาณ",
    "จำนวน",
];

fn extract_persons(blocks: &[NormalizedBlock<'_>]) -> Vec<ExtractedEntity> {
    let mut results = Vec::new();
    for nb in blocks {
        for caps in PERSON_RE.captures_iter(&nb.normalized) {
            let full = caps.get(0).expect("full person match");
            let prefix = &caps["prefix"];
            let first = &caps["first"];
            let last = &caps["last"];

            // กันคำที่ไม่ใช่ชื่อคน เช่น "นายกองค์การบริหารส่วนตำบล", "นายอำเภอ", "ทนาย..."
            if prefix == "นาย" {
                let before = tail_chars(&nb.normalized[..full.start()], 4);
                if before.ends_with("เจ้า") || before.ends_with("คุณ") || before.ends_with('ท') || before.ends_with("ทำ") {
                    continue;
                }
                if first.starts_with("กองค์การ")
                    || first.starts_with("กเทศมนตรี")
                    || first.starts_with("กรัฐมนตรี")
                    || first.starts_with("กสมาคม")
                    || first.starts_with("กสภา")
                    || first == "อำเภอ"
                    || first == "ทะเบียน"
                {
                    continue;
                }
            }

            if PERSON_SURNAME_EXCLUSIONS
                .iter()
                .any(|kw| last.starts_with(kw))
            {
                continue;
            }

            let canonical = format!("{}{} {}", collapse_spaces(prefix), first, last);
            let occ = nb.make_occurrence(full.start(), full.end(), canonical.clone());
            results.push(ExtractedEntity {
                canonical,
                occurrence: occ,
            });
        }
    }
    results
}

const LOCATION_STOP_PHRASES: &[&str] = &[
    "ระหว่างวันที่",
    "ในวันที่",
    "วันที่",
    "เวลา",
    "ตั้งแต่",
    "โดย",
    "เพื่อ",
    "จำนวน",
    "กลุ่มเป้าหมาย",
    "งบประมาณ",
    "ดังนี้",
];

fn extract_locations(blocks: &[NormalizedBlock<'_>]) -> Vec<ExtractedEntity> {
    let mut results = Vec::new();
    let mut seen_spans: BTreeSet<(usize, usize)> = BTreeSet::new();

    for nb in blocks {
        for re in [&*LOCATION_LABEL_RE, &*LOCATION_AT_RE] {
            for caps in re.captures_iter(&nb.normalized) {
                let m = caps.name("loc").expect("loc capture");
                let trimmed = trim_at_stop_phrases(m.as_str(), LOCATION_STOP_PHRASES);
                if trimmed.chars().count() < 6 {
                    continue;
                }
                if !seen_spans.insert((nb.block.index, m.start())) {
                    continue;
                }
                let end_byte = m.start() + trimmed.len();
                let canonical = collapse_spaces(trimmed);
                let occ = nb.make_occurrence(m.start(), end_byte, canonical.clone());
                results.push(ExtractedEntity {
                    canonical,
                    occurrence: occ,
                });
            }
        }
    }
    results
}

fn extract_years(blocks: &[NormalizedBlock<'_>], re: &Regex) -> Vec<(u16, IssueOccurrence)> {
    let mut results = Vec::new();
    for nb in blocks {
        for caps in re.captures_iter(&nb.normalized) {
            let full = caps.get(0).expect("full capture");
            if let Ok(year) = caps["year"].parse::<u16>() {
                let occ = nb.make_occurrence(full.start(), full.end(), year.to_string());
                results.push((year, occ));
            }
        }
    }
    results
}

fn extract_semesters(blocks: &[NormalizedBlock<'_>]) -> Vec<(String, IssueOccurrence)> {
    let mut results = Vec::new();
    for nb in blocks {
        for caps in SEMESTER_RE.captures_iter(&nb.normalized) {
            let full = caps.get(0).expect("full capture");
            let term = &caps["term"];
            let year = caps
                .name("year1")
                .or_else(|| caps.name("year2"))
                .map(|m| m.as_str());
            let canonical = match year {
                Some(y) => format!("{term}/{y}"),
                None => format!("ภาคเรียนที่ {term}"),
            };
            let occ = nb.make_occurrence(full.start(), full.end(), canonical.clone());
            results.push((canonical, occ));
        }
    }
    results
}

// ============================================================================
// 4. Fuzzy Matching Engine (80–99% Similarity)
// ============================================================================

/// คำนวณความคล้ายของสตริงภาษาไทยโดยผสาน `normalized_levenshtein` และ `jaro_winkler`
///
/// ใช้เกณฑ์ `normalized_levenshtein >= 0.75` กำกับไว้ด้วย เพื่อป้องกัน False Positive
/// จากคำนำหน้ายาวเหมือนกัน (เช่น ชื่อคนละคนที่นามสกุลเดียวกัน)
pub fn compute_thai_similarity(a: &str, b: &str) -> f64 {
    if a == b {
        return 1.0;
    }
    let norm_lev = normalized_levenshtein(a, b);
    if norm_lev < 0.75 {
        return norm_lev;
    }
    let jw = jaro_winkler(a, b);
    0.5 * norm_lev + 0.5 * jw
}

/// ตัดช่องว่าง ยัติภังค์ และอักขระล่องหนออกทั้งหมด เพื่อป้องกันการฟ้องว่าไม่สอดคล้องกันเพราะแค่เว้นวรรคต่างกัน
fn compact_compare_key(s: &str) -> String {
    s.chars()
        .filter(|c| !c.is_whitespace() && !matches!(c, '-' | '–' | '—' | '\u{200B}' | '\u{FEFF}' | '\u{00AD}'))
        .collect()
}

/// ตรวจสอบว่าเอกสารนี้เป็น "รายงานรวมหลายโครงการ/รายงานประจำปี/SAR" หรือไม่
fn is_multi_project_compilation(
    blocks: &[NormalizedBlock<'_>],
    projects: &[ExtractedEntity],
) -> bool {
    let mut pdf_pages: BTreeSet<&str> = BTreeSet::new();
    let mut has_sar_or_annual_marker = false;
    for nb in blocks {
        if nb.block.source_part.starts_with("pdf:") {
            pdf_pages.insert(&nb.block.source_part);
        }
        if !has_sar_or_annual_marker
            && (nb.normalized.contains("รายงานการประเมินตนเอง")
                || nb.normalized.contains("SAR")
                || nb.normalized.contains("รายงานผลการดำเนินงานประจำปี")
                || nb.normalized.contains("แผนปฏิบัติการประจำปี")
                || nb.normalized.contains("รายงานประจำปี"))
        {
            has_sar_or_annual_marker = true;
        }
    }

    if has_sar_or_annual_marker && (pdf_pages.len() >= 6 || blocks.len() >= 100) {
        return true;
    }

    // หากมีชื่อโครงการที่ไม่ซ้ำกัน ≥ 5 โครงการ ในเอกสารหลายหน้า (≥ 8 หน้า หรือ ≥ 160 บล็อก)
    let distinct_projects: BTreeSet<String> = projects
        .iter()
        .map(|p| compact_compare_key(&p.canonical))
        .collect();
    (pdf_pages.len() >= 8 || blocks.len() >= 160) && distinct_projects.len() >= 5
}

const SHARED_INSTITUTIONAL_PREFIXES: &[&str] = &[
    "ศูนย์ส่งเสริมการเรียนรู้ระดับตำบล",
    "ศูนย์ส่งเสริมการเรียนรู้ระดับอำเภอ",
    "สำนักงานส่งเสริมการเรียนรู้ประจำจังหวัด",
    "สำนักงานเขตพื้นที่การศึกษาประถมศึกษา",
    "สำนักงานเขตพื้นที่การศึกษามัธยมศึกษา",
    "สำนักงานเขตพื้นที่การศึกษา",
    "องค์การบริหารส่วนจังหวัด",
    "องค์การบริหารส่วนตำบล",
    "ศกร.ระดับตำบล",
    "สกร.ระดับตำบล",
    "สกร.ระดับอำเภอ",
    "สกร.ประจำจังหวัด",
    "เทศบาลตำบล",
    "เทศบาลเมือง",
    "เทศบาลนคร",
    "โรงเรียนวัด",
    "โรงเรียนบ้าน",
    "โรงเรียน",
    "สำนักงาน",
    "โครงการพัฒนา",
    "โครงการส่งเสริม",
    "โครงการจัด",
    "โครงการ",
    "ห้องประชุม",
    "หอประชุม",
    "อาคาร",
    "ศูนย์",
];

fn extract_ascii_digits(s: &str) -> String {
    s.chars().filter(|c| c.is_ascii_digit()).collect()
}

fn admin_level_tag(s: &str) -> u8 {
    if s.contains("ระดับตำบล") || s.contains("อบต") || s.contains("องค์การบริหารส่วนตำบล") || s.contains("เทศบาลตำบล") {
        1
    } else if s.contains("ระดับอำเภอ") {
        2
    } else if s.contains("ประจำจังหวัด") || s.contains("อบจ") || s.contains("องค์การบริหารส่วนจังหวัด") {
        3
    } else {
        0
    }
}

/// ตรวจอย่างเข้มงวดว่า `a` และ `b` เป็น "คำเดียวกันที่สะกดเพี้ยนจริง" ไม่ใช่แค่เว้นวรรคต่างกัน
/// หรือเป็นคนละหน่วยงาน/คนละตำบล/คนละโครงการที่มีคำนำหน้าราชการเหมือนกัน
fn is_genuine_entity_typo(a: &str, b: &str, category: IssueCategory) -> Option<f64> {
    let ca = compact_compare_key(a);
    let cb = compact_compare_key(b);
    if ca == cb || ca.is_empty() || cb.is_empty() {
        return None;
    }

    // 1. หากมีตัวเลขต่างกัน (เช่น "หมู่ 3" vs "หมู่ 4", "รุ่นที่ 1" vs "รุ่นที่ 2", "เขต 1" vs "เขต 2") -> คนละรายการ ไม่ใช่คำผิด!
    let da = extract_ascii_digits(&ca);
    let db = extract_ascii_digits(&cb);
    if !da.is_empty() && !db.is_empty() && da != db {
        return None;
    }

    // 2. หากเป็นหน่วยงานคนละระดับ (ระดับตำบล vs ระดับอำเภอ vs ประจำจังหวัด) -> คนละหน่วยงาน!
    if category == IssueCategory::Organization {
        let la = admin_level_tag(&ca);
        let lb = admin_level_tag(&cb);
        if la != 0 && lb != 0 && la != lb {
            return None;
        }
    }

    // 3. หากขึ้นต้นด้วยคำนำหน้าสถาบันเดียวกัน (เช่น "ศูนย์ส่งเสริมการเรียนรู้ระดับตำบล...")
    // ต้องเทียบเฉพาะส่วนชื่อเฉพาะด้านหลัง (เช่น "บ้านแถว" vs "บ้านแพน" -> คนละตำบล ไม่ใช่คำผิด!)
    for &prefix in SHARED_INSTITUTIONAL_PREFIXES {
        if let (Some(rest_a), Some(rest_b)) = (ca.strip_prefix(prefix), cb.strip_prefix(prefix)) {
            if rest_a.is_empty() || rest_b.is_empty() {
                return None;
            }
            let rest_dist = levenshtein(rest_a, rest_b);
            let rest_sim = normalized_levenshtein(rest_a, rest_b);
            if rest_dist > 2 || rest_sim < 0.80 {
                return None;
            }
            break;
        }
    }

    // 4. เกณฑ์ระยะแก้ไขจริง: คำพิมพ์ตกหล่น/สะกดเพี้ยนควรต่างกันเพียง 1–3 ตัวอักษร
    let dist = levenshtein(&ca, &cb);
    let min_chars = ca.chars().count().min(cb.chars().count());
    let max_allowed_dist = if min_chars < 14 { 2 } else { 3 };
    if dist == 0 || dist > max_allowed_dist {
        return None;
    }

    let sim = compute_thai_similarity(&ca, &cb);
    let min_sim = if category == IssueCategory::Person { 0.80 } else { 0.84 };
    if sim >= min_sim && sim < 1.0 {
        Some(sim)
    } else {
        None
    }
}

fn check_fuzzy_entity_variants<F>(
    entities: &[ExtractedEntity],
    category: IssueCategory,
    title: &str,
    key_transform: F,
    use_majority_vote: bool,
    issues: &mut Vec<ConsistencyIssue>,
) where
    F: Fn(&str) -> String,
{
    // จัดกลุ่มแบบ Space-Insensitive ก่อน — หากต่างกันแค่เว้นวรรคจะถูกรวมเป็นกลุ่มเดียวกันและไม่แจ้งเตือน!
    let mut grouped: BTreeMap<String, (String, Vec<IssueOccurrence>)> = BTreeMap::new();
    for e in entities {
        let transformed = key_transform(&e.canonical);
        let ckey = compact_compare_key(&transformed);
        if ckey.is_empty() {
            continue;
        }
        grouped
            .entry(ckey)
            .or_insert_with(|| (e.canonical.clone(), Vec::new()))
            .1
            .push(e.occurrence.clone());
    }

    let entries: Vec<(String, String, Vec<IssueOccurrence>)> = grouped
        .into_iter()
        .map(|(k, (display, occs))| (k, display, occs))
        .collect();
    if entries.len() < 2 {
        return;
    }

    // รวมกลุ่มคำเพี้ยนด้วย Connected Components (ป้องกันการ์ดซ้ำแบบ O(N^2) เมื่อมีหลายรูปแบบ)
    let n = entries.len();
    let mut parent: Vec<usize> = (0..n).collect();
    let mut best_sim: Vec<f64> = vec![0.0; n];

    fn find_root(parent: &mut [usize], mut x: usize) -> usize {
        while parent[x] != x {
            parent[x] = parent[parent[x]];
            x = parent[x];
        }
        x
    }

    for i in 0..n {
        for j in (i + 1)..n {
            if let Some(sim) = is_genuine_entity_typo(&entries[i].0, &entries[j].0, category) {
                let ri = find_root(&mut parent, i);
                let rj = find_root(&mut parent, j);
                if ri != rj {
                    parent[rj] = ri;
                }
                if sim > best_sim[ri] {
                    best_sim[ri] = sim;
                }
                if sim > best_sim[rj] {
                    best_sim[ri] = best_sim[ri].max(best_sim[rj]);
                }
            }
        }
    }

    let mut clusters: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for i in 0..n {
        let r = find_root(&mut parent, i);
        clusters.entry(r).or_default().push(i);
    }

    for (root, mut members) in clusters {
        if members.len() < 2 {
            continue;
        }
        // จัดเรียงตามความถี่จากมากไปน้อย (หลักเสียงข้างมาก: คำที่ใช้บ่อยที่สุดในเอกสารน่าจะถูกต้อง!)
        members.sort_by(|&a, &b| entries[b].2.len().cmp(&entries[a].2.len()));

        let maj_idx = members[0];
        let maj_count = entries[maj_idx].2.len();
        let maj_label = &entries[maj_idx].1;
        let max_min_count = members[1..]
            .iter()
            .map(|&m| entries[m].2.len())
            .max()
            .unwrap_or(0);
        let has_clear_majority = use_majority_vote && maj_count >= 2 && maj_count > max_min_count;

        let sim = best_sim[root].max(0.84);
        let pct = (sim * 100.0).round() as u32;

        if has_clear_majority {
            // เมื่อเสียงข้างมากชัดเจน: ชี้เฉพาะจุดส่วนน้อยที่น่าจะพิมพ์ผิด พร้อมปุ่มแก้/คัดลอกเป็นคำหลักทันที!
            let mut minority_labels: Vec<String> = Vec::new();
            let mut occurrences: Vec<IssueOccurrence> = Vec::new();
            let mut total_min_occs = 0usize;
            for &m in &members[1..] {
                minority_labels.push(format!("\"{}\"", entries[m].1));
                total_min_occs += entries[m].2.len();
                occurrences.extend(entries[m].2.iter().take(3).cloned());
            }
            occurrences.sort_by_key(|o| o.block_index);

            let first_min = &entries[members[1]].1;
            let replace_target = if members.len() == 2 {
                Some(first_min.clone())
            } else {
                None
            };
            issues.push(ConsistencyIssue {
                id: String::new(),
                category,
                badge_label: category.badge_label().to_string(),
                severity: Severity::Warning,
                title: format!("สะกดต่างจากคำหลักในเอกสาร: \"{first_min}\" (คล้าย {pct}%)"),
                message: format!(
                    "เอกสารนี้ใช้ \"{maj_label}\" เป็นส่วนใหญ่ ({maj_count} ครั้ง) แต่พบ {} ต่างจากพวก ({total_min_occs} จุด) — น่าจะพิมพ์ตก/เพี้ยน",
                    minority_labels.join(", ")
                ),
                expected: Some(maj_label.clone()),
                replace_target,
                similarity_score: Some((sim * 1000.0).round() / 1000.0),
                occurrences,
            });
        } else {
            let mut labels: Vec<String> = Vec::new();
            let mut occurrences: Vec<IssueOccurrence> = Vec::new();
            for &m in &members {
                labels.push(format!("\"{}\"", entries[m].1));
                occurrences.extend(entries[m].2.iter().take(2).cloned());
            }
            occurrences.sort_by_key(|o| o.block_index);

            issues.push(ConsistencyIssue {
                id: String::new(),
                category,
                badge_label: category.badge_label().to_string(),
                severity: Severity::Warning,
                title: format!("{title} (คล้ายกัน {pct}%)"),
                message: format!(
                    "พบข้อความที่สะกดใกล้เคียงกันมาก ({pct}%): {} โปรดตรวจสอบว่ามีคำพิมพ์ตกหล่นหรือไม่",
                    labels.join(" เทียบกับ ")
                ),
                expected: None,
                replace_target: None,
                similarity_score: Some((sim * 1000.0).round() / 1000.0),
                occurrences,
            });
        }
    }
}

/// ตรวจความสอดคล้องของรหัส ศธ ประจำหน่วยงานด้วยหลักเสียงข้างมาก (สำหรับโหมดเอกสารของหน่วยงานอื่น)
fn check_majority_doc_code_consensus(
    blocks: &[NormalizedBlock<'_>],
    issues: &mut Vec<ConsistencyIssue>,
) {
    static CODE_RE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"ที่\s*(?P<code>ศธ\s*\d+(?:\.\d+)*)\s*/").expect("CODE_RE"));

    let mut by_prefix: BTreeMap<String, Vec<IssueOccurrence>> = BTreeMap::new();
    for nb in blocks {
        if nb.normalized.contains("อ้างถึง")
            || nb.normalized.contains("ตามหนังสือ")
            || nb.normalized.contains("หนังสือ สกร.")
        {
            continue;
        }
        for caps in CODE_RE.captures_iter(&nb.normalized) {
            let m = caps.name("code").unwrap();
            let norm_code = collapse_spaces(m.as_str());
            let occ = nb.make_occurrence(m.start(), m.end(), norm_code.clone());
            by_prefix.entry(norm_code).or_default().push(occ);
        }
    }
    if by_prefix.len() < 2 {
        return;
    }
    let mut sorted: Vec<(String, Vec<IssueOccurrence>)> = by_prefix.into_iter().collect();
    sorted.sort_by(|a, b| b.1.len().cmp(&a.1.len()));

    let (maj_code, maj_occs) = &sorted[0];
    if maj_occs.len() < 2 {
        return;
    }
    for (min_code, min_occs) in &sorted[1..] {
        if min_occs.len() < maj_occs.len() && levenshtein(maj_code, min_code) <= 2 {
            issues.push(ConsistencyIssue {
                id: String::new(),
                category: IssueCategory::SarabunCompliance,
                badge_label: "เสียงข้างมาก (รหัส ศธ)".to_string(),
                severity: Severity::Warning,
                title: format!("รหัสหนังสือ \"{min_code}\" ต่างจากรหัสหลักของเอกสาร ({maj_code})"),
                message: format!(
                    "เอกสารนี้ใช้รหัส \"{maj_code}\" เป็นส่วนใหญ่ ({} ครั้ง) แต่พบ \"{min_code}\" ต่างจากพวก {} จุด",
                    maj_occs.len(),
                    min_occs.len()
                ),
                expected: Some(maj_code.clone()),
                replace_target: Some(min_code.clone()),
                similarity_score: None,
                occurrences: min_occs.iter().take(3).cloned().collect(),
            });
        }
    }
}

/// บิตมาสก์พยัญชนะไทย ก–ฮ เพื่อคัดกรองคำเสียงข้างมากใน O(1)
#[inline]
fn thai_consonant_bitmask(s: &str) -> u64 {
    let mut mask = 0u64;
    for ch in s.chars() {
        let code = ch as u32;
        if (0x0E01..=0x0E2E).contains(&code) {
            mask |= 1u64 << (code - 0x0E01);
        }
    }
    mask
}

/// จุดตัดธรรมชาติของวลีภาษาไทย (คำเชื่อม/คำนำหน้าวลี) เพื่อดึงคำหลักที่ฝังอยู่ในประโยคยาวโดยไม่มีเว้นวรรค
const THAI_PHRASE_LEADERS: &[&str] = &[
    "บนรากฐานของ",
    "ตามแนวทาง",
    "ยึดมั่น",
    "เรื่อง",
    "ของ",
    "ตาม",
    "ด้วย",
    "โดย",
    "เพื่อ",
    "ด้าน",
    "จาก",
    "ใน",
    "และ",
    "กับ",
    "สู่",
];

/// ระบบเรียนรู้คำศัพท์เสียงข้างมากภายในเอกสาร (Majority-Vote Outlier Detector):
/// ใช้ได้กับเอกสารทุกชนิดและทุกหน่วยงาน! หากวลี/คำเฉพาะใดถูกใช้ซ้ำ ≥ 3 ครั้งในเอกสาร
/// แต่มีจุดเดียวที่พิมพ์ตก/เพี้ยนต่างจากพวก 1 ตัวอักษร (เช่น "ลักปรัชญาของเศรษฐกิจพอเพียง" vs "หลักปรัชญาของเศรษฐกิจพอเพียง"
/// หรือ "การปลูปผัก" vs "การปลูกผัก") จะตรวจจับพร้อมแนะนำคำหลักและขยายคำหน้ากันไฮไลต์พลาดทันที!
fn check_majority_phrase_outliers(
    blocks: &[NormalizedBlock<'_>],
    issues: &mut Vec<ConsistencyIssue>,
) {
    let mut term_counts: HashMap<String, (usize, usize, usize, usize)> = HashMap::new();
    // value = (count, first_block_vec_idx, first_norm_start, first_norm_end)

    let mut record_term = |slice: &str, b_idx: usize, s: usize, e: usize| {
        let clen = slice.chars().count();
        if (8..=36).contains(&clen) {
            let entry = term_counts
                .entry(slice.to_string())
                .or_insert((0, b_idx, s, e));
            entry.0 += 1;
        }
    };

    let mut collect_run = |text: &str, b_idx: usize, s: usize, e: usize| {
        let slice = &text[s..e];
        record_term(slice, b_idx, s, e);

        // เนื่องจากภาษาไทยไม่มีเว้นวรรคระหว่างคำ ให้ลองดึงวลีหลังคำเชื่อมหลักด้วย (กันนับซ้ำที่ offset เดียวกัน)
        let mut seen_offsets: BTreeSet<usize> = BTreeSet::new();
        for &leader in THAI_PHRASE_LEADERS {
            let mut search_from = 0usize;
            while let Some(rel) = slice[search_from..].find(leader) {
                let tail_off = search_from + rel + leader.len();
                search_from = tail_off;
                if tail_off < slice.len() && seen_offsets.insert(tail_off) {
                    let tail = &slice[tail_off..];
                    let tlen = tail.chars().count();
                    if (8..=36).contains(&tlen) && tail != slice {
                        record_term(tail, b_idx, s + tail_off, e);
                    }
                }
            }
        }
    };

    for (b_idx, nb) in blocks.iter().enumerate() {
        let text = nb.normalized.as_str();
        let mut run_start: Option<usize> = None;
        for (byte_i, ch) in text.char_indices() {
            let is_thai = matches!(ch, '\u{0E01}'..='\u{0E3A}' | '\u{0E40}'..='\u{0E4E}');
            if is_thai {
                if run_start.is_none() {
                    run_start = Some(byte_i);
                }
            } else if let Some(s) = run_start.take() {
                collect_run(text, b_idx, s, byte_i);
            }
        }
        if let Some(s) = run_start {
            collect_run(text, b_idx, s, text.len());
        }
    }

    // แยกกลุ่มคำหลัก (ใช้ ≥ 3 ครั้ง) กับกลุ่มคำโดดที่อาจพิมพ์เพี้ยน (ใช้ 1 ครั้ง)
    let mut majority_by_len: BTreeMap<usize, Vec<(&str, usize, u64)>> = BTreeMap::new();
    let mut rare_terms: Vec<(&str, usize, usize, usize, usize, u64)> = Vec::new();

    for (term, &(cnt, b_idx, s, e)) in &term_counts {
        let clen = term.chars().count();
        let mask = thai_consonant_bitmask(term);
        if cnt >= 3 {
            majority_by_len
                .entry(clen)
                .or_default()
                .push((term.as_str(), cnt, mask));
        } else if cnt == 1 {
            rare_terms.push((term.as_str(), clen, b_idx, s, e, mask));
        }
    }

    if majority_by_len.is_empty() || rare_terms.is_empty() {
        return;
    }

    // เรียงคำโดดตามตำแหน่งในเอกสารเพื่อให้ลำดับผลตรวจคงที่
    rare_terms.sort_by_key(|&(_, _, b_idx, s, _, _)| (b_idx, s));

    // กันไม่ให้ซ้ำกับ Entity Fuzzy ที่รายงานไปแล้ว
    let already_reported: Vec<String> = issues
        .iter()
        .flat_map(|i| i.occurrences.iter().map(|o| compact_compare_key(&o.matched_value)))
        .collect();

    let mut emitted = 0usize;
    for (rare, rlen, b_idx, start_b, end_b, rmask) in rare_terms {
        if emitted >= 12 {
            break;
        }
        if already_reported
            .iter()
            .any(|ar| !ar.is_empty() && (ar.contains(rare) || rare.contains(ar.as_str())))
        {
            continue;
        }

        let mut best_match: Option<(&str, usize)> = None;
        for cand_len in rlen.saturating_sub(1)..=(rlen + 1) {
            let Some(bucket) = majority_by_len.get(&cand_len) else {
                continue;
            };
            for &(maj, maj_cnt, mmask) in bucket {
                // O(1) Bitmask prefilter
                if (rmask ^ mmask).count_ones() > 2 {
                    continue;
                }
                if levenshtein(rare, maj) == 1 {
                    // ข้ามคำคู่ที่ต่างกันด้วยเครื่องหมายไม้ยมก (ๆ) หรือคำบุพบท/สรรพนามปกติ
                    if rare.ends_with('ๆ') != maj.ends_with('ๆ') {
                        continue;
                    }
                    if best_match.map(|(_, c)| maj_cnt > c).unwrap_or(true) {
                        best_match = Some((maj, maj_cnt));
                    }
                }
            }
        }

        let Some((maj_term, maj_cnt)) = best_match else {
            continue;
        };

        let nb = &blocks[b_idx];
        // หากคำที่ผิดเป็น Substring ของคำหลัก (เช่น "ลักปรัชญา..." ใน "หลักปรัชญา...")
        // ให้ขยายคำนำหน้าติดไปด้วยเพื่อไม่ให้ Preview/Word ไปไฮไลต์คำที่ถูกต้องแทน!
        let mut occ = nb.make_occurrence(start_b, end_b, rare.to_string());
        if maj_term.contains(rare) {
            let anchor_start = nb.normalized[..start_b]
                .char_indices()
                .rev()
                .nth(5)
                .map(|(i, _)| i)
                .unwrap_or(0);
            let expanded = nb.original_slice(anchor_start, end_b).trim();
            if !expanded.is_empty() {
                occ.original_text = expanded.to_string();
            }
        }

        let sim = compute_thai_similarity(rare, maj_term);
        let pct = (sim * 100.0).round() as u32;
        issues.push(ConsistencyIssue {
            id: String::new(),
            category: IssueCategory::Organization,
            badge_label: "เสียงข้างมากในเอกสาร".to_string(),
            severity: Severity::Warning,
            title: format!("คำนี้ต่างจากคำหลักในเอกสาร: \"{rare}\""),
            message: format!(
                "เอกสารนี้ใช้ \"{maj_term}\" เป็นส่วนใหญ่ ({maj_cnt} ครั้ง) แต่จุดนี้สะกดเป็น \"{rare}\" (ต่างกัน 1 ตัวอักษร · คล้าย {pct}%)"
            ),
            expected: Some(maj_term.to_string()),
            replace_target: if maj_term.contains(rare) {
                None
            } else {
                Some(rare.to_string())
            },
            similarity_score: Some((sim * 1000.0).round() / 1000.0),
            occurrences: vec![occ],
        });
        emitted += 1;
    }
}

fn identity_key(s: &str) -> String {
    s.to_string()
}

fn strip_thai_honorific(name: &str) -> String {
    const HONORIFICS: &[&str] = &[
        "ว่าที่ร้อยตรีหญิง",
        "ว่าที่ร้อยตรี",
        "ว่าที่ ร.ต.หญิง",
        "ว่าที่ ร.ต.",
        "ผศ.ดร.",
        "รศ.ดร.",
        "ศ.ดร.",
        "นางสาว",
        "นาง",
        "นาย",
        "ดร.",
        "ผศ.",
        "รศ.",
        "ศ.",
    ];
    let trimmed = name.trim();
    for h in HONORIFICS {
        if let Some(rest) = trimmed.strip_prefix(h) {
            return rest.trim().to_string();
        }
    }
    trimmed.to_string()
}

// ============================================================================
// 5. Year, Semester & Date Consistency Checks
// ============================================================================

fn check_year_consistency(
    years: &[(u16, IssueOccurrence)],
    category: IssueCategory,
    label: &str,
    issues: &mut Vec<ConsistencyIssue>,
) {
    let mut by_year: BTreeMap<u16, Vec<IssueOccurrence>> = BTreeMap::new();
    for (year, occ) in years {
        by_year.entry(*year).or_default().push(occ.clone());
    }

    if by_year.len() > 1 {
        let mut all_occurrences: Vec<IssueOccurrence> = by_year
            .values()
            .flat_map(|v| v.iter().cloned())
            .collect();
        all_occurrences.sort_by_key(|o| o.block_index);

        let distinct: Vec<String> = by_year.keys().map(|y| y.to_string()).collect();

        issues.push(ConsistencyIssue {
            id: String::new(),
            category,
            badge_label: category.badge_label().to_string(),
            severity: Severity::Error,
            title: format!("พบ{label}ไม่ตรงกันในเอกสาร ({})", distinct.join(" / ")),
            message: format!(
                "มีการระบุ{label}มากกว่า 1 ปีในไฟล์เดียวกัน ({}) ซึ่งมักเกิดจากการลืมแก้ปีจากเอกสารต้นฉบับปีก่อน",
                distinct.join(", ")
            ),
            expected: None,
            replace_target: None,
            similarity_score: None,
            occurrences: all_occurrences,
        });
    }
}

fn check_semester_consistency(
    semesters: &[(String, IssueOccurrence)],
    issues: &mut Vec<ConsistencyIssue>,
) {
    let mut by_sem: BTreeMap<String, Vec<IssueOccurrence>> = BTreeMap::new();
    for (sem, occ) in semesters {
        by_sem.entry(sem.clone()).or_default().push(occ.clone());
    }

    if by_sem.len() > 1 {
        let mut all_occurrences: Vec<IssueOccurrence> = by_sem
            .values()
            .flat_map(|v| v.iter().cloned())
            .collect();
        all_occurrences.sort_by_key(|o| o.block_index);

        let distinct: Vec<String> = by_sem.keys().cloned().collect();

        issues.push(ConsistencyIssue {
            id: String::new(),
            category: IssueCategory::Semester,
            badge_label: IssueCategory::Semester.badge_label().to_string(),
            severity: Severity::Error,
            title: format!("พบภาคเรียนไม่ตรงกัน ({})", distinct.join(" / ")),
            message: format!(
                "พบการระบุภาคเรียนไม่สอดคล้องกันในเอกสารเดียวกัน: {}",
                distinct.join(" เทียบกับ ")
            ),
            expected: None,
            replace_target: None,
            similarity_score: None,
            occurrences: all_occurrences,
        });
    }
}

fn check_dates(
    blocks: &[NormalizedBlock<'_>],
    is_multi_project: bool,
    issues: &mut Vec<ConsistencyIssue>,
) {
    // แยกกลุ่ม: วันที่ออกเอกสาร | วันที่หนังสืออ้างถึง/อนุมัติ | วันที่จัดกิจกรรม
    let mut doc_dates: BTreeMap<String, Vec<IssueOccurrence>> = BTreeMap::new();
    let mut ref_dates: BTreeMap<String, Vec<IssueOccurrence>> = BTreeMap::new();
    let mut event_dates: BTreeMap<String, Vec<IssueOccurrence>> = BTreeMap::new();

    for nb in blocks {
        for caps in DATE_RE.captures_iter(&nb.normalized) {
            let full = caps.get(0).expect("full date match");
            // Standalone or tabular dates still need calendar validation, but
            // must never be counted as event dates in the conflict detector.
            if nb.normalized[..full.start()].ends_with(|ch: char| ch.is_ascii_digit())
                || nb.normalized[full.end()..].starts_with(|ch: char| ch.is_ascii_digit()) {
                continue;
            }
            let Ok(day) = caps["day"].parse::<u8>() else {
                continue;
            };
            let month_raw = &caps["month"];
            let Ok(year_be) = caps["year"].parse::<u16>() else {
                continue;
            };
            let Some((month_num, month_full)) = parse_thai_month(month_raw) else {
                continue;
            };

            let canonical = format!("{day} {month_full} {year_be}");
            let occ = nb.make_occurrence(full.start(), full.end(), canonical.clone());

            // 1. ตรวจสอบความถูกต้องของปฏิทิน (รองรับปีอธิกสุรทิน พ.ศ. -> ค.ศ.)
            let max_day = days_in_thai_month(month_num, year_be);
            if day == 0 || day > max_day {
                issues.push(ConsistencyIssue {
                    id: String::new(),
                    category: IssueCategory::Date,
                    badge_label: IssueCategory::Date.badge_label().to_string(),
                    severity: Severity::Error,
                    title: format!("วันที่ไม่ถูกต้องตามปฏิทิน ({canonical})"),
                    message: format!(
                        "เดือน{month_full} พ.ศ. {year_be} มีเพียง {max_day} วัน ไม่สามารถระบุวันที่ {day} ได้"
                    ),
                    expected: None,
                    replace_target: None,
                    similarity_score: None,
                    occurrences: vec![occ],
                });
                continue;
            }

            const WEEKDAYS: [&str; 7] = [
                "วันจันทร์", "วันอังคาร", "วันพุธ", "วันพฤหัสบดี", "วันศุกร์", "วันเสาร์", "วันอาทิตย์",
            ];
            let prefix = nb.normalized[..full.start()].trim_end();
            let before_date = prefix.strip_suffix("ที่").unwrap_or(prefix).trim_end();
            if let Some(written) = WEEKDAYS.iter().find(|&&s| before_date.ends_with(s)) {
                if let Some(jdn) = crate::gov_rules::be_date_to_jdn(year_be, month_num, day) {
                    let actual = WEEKDAYS[jdn.rem_euclid(7) as usize];
                    if *written != actual {
                        let start = before_date.len() - written.len();
                        issues.push(ConsistencyIssue {
                            id: String::new(),
                            category: IssueCategory::Date,
                            badge_label: IssueCategory::Date.badge_label().into(),
                            severity: Severity::Warning,
                            title: "ชื่อวันไม่ตรงกับวันที่ในปฏิทิน".into(),
                            message: format!("{canonical} ตรงกับ{actual} แต่ระบุ{written} โปรดเทียบกำหนดการต้นฉบับ"),
                            expected: None,
                            replace_target: None,
                            similarity_score: None,
                            occurrences: vec![nb.make_occurrence(start, full.end(), canonical.clone())],
                        });
                    }
                }
            }

            let Some(anchor) = caps.name("anchor").map(|a| a.as_str()) else { continue; };
            // 2. แยกวันที่ของ "หนังสือที่อ้างถึง/อนุมัติ" ออกจากวันที่ออกหนังสือฉบับปัจจุบัน
            // แต่ยังตรวจความสอดคล้องภายในกลุ่มหนังสืออ้างถึงด้วย (จับเช่น ลงวันที่ 15 มิ.ย. vs ลงวันที่ 25 มิ.ย.!)
            let before = tail_chars(&nb.normalized[..full.start()], 48);
            let is_reference_clause = before.contains("อ้างถึง")
                || before.contains("ตามหนังสือ")
                || before.contains("ที่ ศธ")
                || before.contains("ที่ มท")
                || before.contains("หนังสือที่");

            if is_reference_clause {
                if anchor == "ลงวันที่" {
                    ref_dates.entry(canonical).or_default().push(occ);
                }
                continue;
            }

            if anchor == "ลงวันที่" {
                doc_dates.entry(canonical).or_default().push(occ);
            } else if anchor != "วันที่" {
                // "ในวันที่", "กำหนดจัดวันที่", "วันที่จัดงาน", "วันที่จัดโครงการ" ฯลฯ
                event_dates.entry(canonical).or_default().push(occ);
            }
        }
    }

    if !is_multi_project {
        emit_date_conflict(&doc_dates, "วันที่ออกเอกสาร (ลงวันที่)", issues);
        emit_date_conflict(&ref_dates, "วันที่หนังสืออนุมัติ/อ้างอิง (ตามหนังสือ...ลงวันที่)", issues);
        emit_date_conflict(&event_dates, "วันที่จัดกิจกรรม/โครงการ", issues);
    }
}

fn emit_date_conflict(
    date_map: &BTreeMap<String, Vec<IssueOccurrence>>,
    role_label: &str,
    issues: &mut Vec<ConsistencyIssue>,
) {
    if date_map.len() <= 1 {
        return;
    }
    let mut all_occurrences: Vec<IssueOccurrence> = date_map
        .values()
        .flat_map(|v| v.iter().cloned())
        .collect();
    all_occurrences.sort_by_key(|o| o.block_index);

    let distinct: Vec<String> = date_map.keys().cloned().collect();
    issues.push(ConsistencyIssue {
        id: String::new(),
        category: IssueCategory::Date,
        badge_label: IssueCategory::Date.badge_label().to_string(),
        severity: Severity::Warning,
        title: format!("{role_label}ไม่ตรงกัน ({} ค่า)", distinct.len()),
        message: format!(
            "พบ{role_label}มากกว่า 1 วันในเอกสาร: {}",
            distinct.join(" เทียบกับ ")
        ),
        expected: None,
        replace_target: None,
        similarity_score: None,
        occurrences: all_occurrences,
    });
}

pub(crate) fn parse_thai_month(month: &str) -> Option<(u8, &'static str)> {
    match month {
        "มกราคม" | "ม.ค." => Some((1, "มกราคม")),
        "กุมภาพันธ์" | "ก.พ." => Some((2, "กุมภาพันธ์")),
        "มีนาคม" | "มี.ค." => Some((3, "มีนาคม")),
        "เมษายน" | "เม.ย." => Some((4, "เมษายน")),
        "พฤษภาคม" | "พ.ค." => Some((5, "พฤษภาคม")),
        "มิถุนายน" | "มิ.ย." => Some((6, "มิถุนายน")),
        "กรกฎาคม" | "ก.ค." => Some((7, "กรกฎาคม")),
        "สิงหาคม" | "ส.ค." => Some((8, "สิงหาคม")),
        "กันยายน" | "ก.ย." => Some((9, "กันยายน")),
        "ตุลาคม" | "ต.ค." => Some((10, "ตุลาคม")),
        "พฤศจิกายน" | "พ.ย." => Some((11, "พฤศจิกายน")),
        "ธันวาคม" | "ธ.ค." => Some((12, "ธันวาคม")),
        _ => None,
    }
}

pub(crate) fn days_in_thai_month(month: u8, year_be: u16) -> u8 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            let year_ce = year_be.saturating_sub(543);
            let is_leap = (year_ce % 4 == 0 && year_ce % 100 != 0) || (year_ce % 400 == 0);
            if is_leap { 29 } else { 28 }
        }
        _ => 0,
    }
}

// ============================================================================
// 6. Master Profile Validation (จับ "ข้อมูลเก่าที่ลืมแก้")
// ============================================================================

#[allow(clippy::too_many_arguments)]
fn check_master_profile(
    blocks: &[NormalizedBlock<'_>],
    profile: &MasterProfile,
    is_multi_project: bool,
    orgs: &[ExtractedEntity],
    projects: &[ExtractedEntity],
    persons: &[ExtractedEntity],
    locations: &[ExtractedEntity],
    fiscal_years: &[(u16, IssueOccurrence)],
    academic_years: &[(u16, IssueOccurrence)],
    semesters: &[(String, IssueOccurrence)],
    issues: &mut Vec<ConsistencyIssue>,
) {
    // 6.1 ชื่อหน่วยงานเดิมที่เลิกใช้แล้ว (เช่น "กศน.อำเภอเสนา")
    for deprecated in &profile.deprecated_organizations {
        let needle = normalize_thai_digits(deprecated);
        if needle.is_empty() {
            continue;
        }
        let occs = find_all_substring_occurrences(blocks, &needle);
        if !occs.is_empty() {
            let expected = profile.official_organization.clone();
            let hint = expected
                .as_deref()
                .map(|v| format!(" ควรเปลี่ยนเป็น \"{v}\""))
                .unwrap_or_default();
            issues.push(ConsistencyIssue {
                id: String::new(),
                category: IssueCategory::Organization,
                badge_label: IssueCategory::Organization.badge_label().to_string(),
                severity: Severity::Error,
                title: format!("พบชื่อหน่วยงานเดิมที่เลิกใช้แล้ว: \"{deprecated}\""),
                message: format!(
                    "ตรวจพบชื่อหน่วยงานเก่า \"{deprecated}\" ซึ่งไม่ตรงกับ Master Profile{hint}"
                ),
                expected,
                replace_target: Some(deprecated.clone()),
                similarity_score: None,
                occurrences: occs,
            });
        }
    }

    // 6.2 ชื่อหน่วยงานที่คล้ายกับ official_organization แต่สะกดไม่ตรงเป๊ะ
    // (ไม่ฟ้องแค่เว้นวรรคต่างกัน และไม่ฟ้อง ศกร.ระดับตำบล / สกร.จังหวัด / อำเภออื่น ว่าเป็นคำผิดของอำเภอหลัก!)
    if let Some(official_org) = &profile.official_organization {
        let official_norm = collapse_spaces(&normalize_thai_digits(official_org));
        let official_compact = compact_compare_key(&official_norm);
        let mut wrong_variants: BTreeMap<String, (f64, Vec<IssueOccurrence>)> = BTreeMap::new();

        for e in orgs {
            if compact_compare_key(&e.canonical) == official_compact {
                continue;
            }
            if let Some(sim) =
                is_genuine_entity_typo(&e.canonical, &official_norm, IssueCategory::Organization)
            {
                wrong_variants
                    .entry(e.canonical.clone())
                    .or_insert_with(|| (sim, Vec::new()))
                    .1
                    .push(e.occurrence.clone());
            }
        }

        for (found, (sim, occs)) in wrong_variants {
            if let Some(existing) = issues.iter_mut().find(|i| {
                i.category == IssueCategory::Organization
                    && i.occurrences.iter().any(|o| o.matched_value == found)
            }) {
                existing.expected = Some(official_norm.clone());
                existing.replace_target = Some(found);
                continue;
            }

            let pct = (sim * 100.0).round() as u32;
            issues.push(ConsistencyIssue {
                id: String::new(),
                category: IssueCategory::Organization,
                badge_label: IssueCategory::Organization.badge_label().to_string(),
                severity: Severity::Warning,
                title: "ชื่อหน่วยงานสะกดไม่ตรงกับ Master Profile".to_string(),
                message: format!(
                    "พบ \"{found}\" (คล้าย {pct}%) แต่ชื่อหน่วยงานที่ถูกต้องใน Master Profile คือ \"{official_norm}\""
                ),
                expected: Some(official_norm.clone()),
                replace_target: Some(found),
                similarity_score: Some((sim * 1000.0).round() / 1000.0),
                occurrences: occs,
            });
        }
    }

    // 6.3 รายชื่อผู้บริหารเก่าที่ย้าย/เกษียณแล้ว
    for former in &profile.former_executives {
        let needle = normalize_thai_digits(former);
        if needle.is_empty() {
            continue;
        }
        let occs = find_all_substring_occurrences(blocks, &needle);
        if !occs.is_empty() {
            let current_hint = profile
                .executives
                .first()
                .map(|ex| ex.full_name.clone());
            issues.push(ConsistencyIssue {
                id: String::new(),
                category: IssueCategory::Person,
                badge_label: IssueCategory::Person.badge_label().to_string(),
                severity: Severity::Error,
                title: format!("พบชื่อผู้บริหารเก่าในเอกสาร: \"{former}\""),
                message: format!(
                    "ตรวจพบรายชื่อผู้บริหารเก่า \"{former}\" ที่อยู่ในรายการผู้พ้นตำแหน่งของ Master Profile โปรดตรวจสอบว่าลืมเปลี่ยนชื่อผู้ลงนามหรือไม่"
                ),
                expected: current_hint,
                replace_target: Some(former.clone()),
                similarity_score: None,
                occurrences: occs,
            });
        }
    }

    // 6.4 ตรวจสะกดชื่อผู้บริหารและทำเนียบบุคลากร/หัวหน้างานเทียบกับ Master Profile (ผสานกับการ์ด Fuzzy หากซ้ำ)
    let mut known_people: Vec<(String, String, Vec<String>)> = profile
        .executives
        .iter()
        .map(|e| (e.full_name.clone(), e.title.clone(), e.aliases.clone()))
        .collect();
    for st in &profile.staff_members {
        if !st.full_name.trim().is_empty() {
            let role_desc = if st.position.trim().is_empty() {
                st.role_group.clone()
            } else {
                format!("{} — {}", st.role_group, st.position)
            };
            known_people.push((st.full_name.clone(), role_desc, Vec::new()));
        }
    }

    for (ref_name, ref_title, ref_aliases) in &known_people {
        let target_norm = collapse_spaces(&normalize_thai_digits(ref_name));
        let target_bare = strip_thai_honorific(&target_norm);
        if target_bare.chars().count() < 4 {
            continue;
        }
        let alias_set: BTreeSet<String> = ref_aliases
            .iter()
            .map(|a| strip_thai_honorific(&collapse_spaces(&normalize_thai_digits(a))))
            .collect();

        let mut misspelled: BTreeMap<String, (f64, Vec<IssueOccurrence>)> = BTreeMap::new();
        let target_bare_compact = compact_compare_key(&target_bare);
        for p in persons {
            let bare = strip_thai_honorific(&p.canonical);
            let bare_compact = compact_compare_key(&bare);
            if bare_compact == target_bare_compact || alias_set.contains(&bare) {
                continue;
            }
            if let Some(sim) = is_genuine_entity_typo(&bare, &target_bare, IssueCategory::Person) {
                misspelled
                    .entry(p.canonical.clone())
                    .or_insert_with(|| (sim, Vec::new()))
                    .1
                    .push(p.occurrence.clone());
            }
        }

        for (found, (sim, occs)) in misspelled {
            if let Some(existing) = issues.iter_mut().find(|i| {
                i.category == IssueCategory::Person
                    && i.occurrences.iter().any(|o| o.matched_value == found)
            }) {
                existing.expected = Some(target_norm.clone());
                existing.replace_target = Some(found);
                continue;
            }

            let pct = (sim * 100.0).round() as u32;
            issues.push(ConsistencyIssue {
                id: String::new(),
                category: IssueCategory::Person,
                badge_label: IssueCategory::Person.badge_label().to_string(),
                severity: Severity::Warning,
                title: "ชื่อบุคลากร/ผู้บริหารสะกดไม่ตรงกับทำเนียบ Master".to_string(),
                message: format!(
                    "พบ \"{found}\" (คล้าย {pct}%) แต่ในทำเนียบบุคลากรระบุว่า \"{target_norm}\" ({ref_title})"
                ),
                expected: Some(target_norm.clone()),
                replace_target: Some(found),
                similarity_score: Some((sim * 1000.0).round() / 1000.0),
                occurrences: occs,
            });
        }
    }

    // 6.5 ปีงบประมาณไม่ตรงกับ Master Profile (ข้ามในรายงาน SAR ย้อนหลังหลายปี)
    if !is_multi_project {
        if let Some(expected_fy) = profile.current_fiscal_year {
            let outdated: Vec<IssueOccurrence> = fiscal_years
                .iter()
                .filter(|(y, _)| *y != expected_fy)
                .map(|(_, occ)| occ.clone())
                .collect();
            if !outdated.is_empty() {
                let found_years: BTreeSet<String> =
                    outdated.iter().map(|o| o.matched_value.clone()).collect();
                let list: Vec<String> = found_years.into_iter().collect();
                issues.push(ConsistencyIssue {
                    id: String::new(),
                    category: IssueCategory::FiscalYear,
                    badge_label: IssueCategory::FiscalYear.badge_label().to_string(),
                    severity: Severity::Warning,
                    title: format!("พบปีงบประมาณเก่า ({}) ไม่ตรงกับปัจจุบัน ({expected_fy})", list.join(", ")),
                    message: format!(
                        "เอกสารระบุปีงบประมาณ {} ขณะที่ Master Profile ตั้งค่าปีงบประมาณปัจจุบันไว้ที่ พ.ศ. {expected_fy}",
                        list.join(", ")
                    ),
                    expected: Some(expected_fy.to_string()),
                    replace_target: list.first().cloned(),
                    similarity_score: None,
                    occurrences: outdated,
                });
            }
        }

        // 6.6 ปีการศึกษาไม่ตรงกับ Master Profile
        if let Some(expected_ay) = profile.current_academic_year {
            let outdated: Vec<IssueOccurrence> = academic_years
                .iter()
                .filter(|(y, _)| *y != expected_ay)
                .map(|(_, occ)| occ.clone())
                .collect();
            if !outdated.is_empty() {
                let found_years: BTreeSet<String> =
                    outdated.iter().map(|o| o.matched_value.clone()).collect();
                let list: Vec<String> = found_years.into_iter().collect();
                issues.push(ConsistencyIssue {
                    id: String::new(),
                    category: IssueCategory::FiscalYear,
                    badge_label: "ปีการศึกษา".to_string(),
                    severity: Severity::Warning,
                    title: format!("พบปีการศึกษา ({}) ไม่ตรงกับ Master Profile ({expected_ay})", list.join(", ")),
                    message: format!(
                        "เอกสารระบุปีการศึกษา {} ขณะที่ Master Profile ตั้งค่าปีการศึกษาปัจจุบันไว้ที่ พ.ศ. {expected_ay}",
                        list.join(", ")
                    ),
                    expected: Some(expected_ay.to_string()),
                    replace_target: list.first().cloned(),
                    similarity_score: None,
                    occurrences: outdated,
                });
            }
        }

        // 6.7 ภาคเรียนไม่ตรงกับ Master Profile
        if let Some(expected_sem) = &profile.current_semester {
            let expected_norm = normalize_thai_digits(expected_sem);
            let outdated: Vec<IssueOccurrence> = semesters
                .iter()
                .filter(|(s, _)| s.contains('/') && *s != expected_norm)
                .map(|(_, occ)| occ.clone())
                .collect();
            if !outdated.is_empty() {
                issues.push(ConsistencyIssue {
                    id: String::new(),
                    category: IssueCategory::Semester,
                    badge_label: IssueCategory::Semester.badge_label().to_string(),
                    severity: Severity::Warning,
                    title: format!("ภาคเรียนไม่ตรงกับ Master Profile ({expected_norm})"),
                    message: format!(
                        "เอกสารระบุภาคเรียนไม่ตรงกับภาคเรียนปัจจุบันใน Master Profile ({expected_norm})"
                    ),
                    expected: Some(expected_norm),
                    replace_target: None,
                    similarity_score: None,
                    occurrences: outdated,
                });
            }
        }
    }

    // 6.8 คำหรือชื่อเฉพาะเก่าใน outdated_terms (ใช้ BTreeMap เพื่อลำดับคงที่)
    let sorted_terms: BTreeMap<&String, &String> = profile.outdated_terms.iter().collect();
    for (old_term, replacement) in sorted_terms {
        let needle = normalize_thai_digits(old_term);
        if needle.is_empty() {
            continue;
        }
        let occs = find_all_substring_occurrences(blocks, &needle);
        if !occs.is_empty() {
            issues.push(ConsistencyIssue {
                id: String::new(),
                category: IssueCategory::MasterProfile,
                badge_label: IssueCategory::MasterProfile.badge_label().to_string(),
                severity: Severity::Warning,
                title: format!("พบข้อมูลเก่าตาม Master Profile: \"{old_term}\""),
                message: format!(
                    "พบข้อความเดิม \"{old_term}\" ที่กำหนดให้เปลี่ยนเป็น \"{replacement}\""
                ),
                expected: Some(replacement.clone()),
                replace_target: Some(old_term.clone()),
                similarity_score: None,
                occurrences: occs,
            });
        }
    }

    // 6.9 หัวข้ออิสระ (Custom Master Rules) ที่ผู้ใช้เพิ่มเอง
    check_custom_master_rules(blocks, &profile.custom_rules, orgs, projects, persons, locations, issues);
}

fn check_custom_master_rules(
    blocks: &[NormalizedBlock<'_>],
    rules: &[CustomMasterRule],
    orgs: &[ExtractedEntity],
    projects: &[ExtractedEntity],
    persons: &[ExtractedEntity],
    locations: &[ExtractedEntity],
    issues: &mut Vec<ConsistencyIssue>,
) {
    for rule in rules {
        let topic = rule.topic.trim();
        let expected_raw = rule.expected_value.trim();
        if topic.is_empty() || expected_raw.is_empty() {
            continue;
        }
        let expected_norm = collapse_spaces(&normalize_thai_digits(expected_raw));

        // 1) ตรวจคำเก่า/ค่าที่ผิดแบบตรงตัว (Forbidden Variants)
        for variant in &rule.forbidden_variants {
            let v_trimmed = variant.trim();
            if v_trimmed.is_empty() {
                continue;
            }
            let needle = normalize_thai_digits(v_trimmed);
            if needle == expected_norm {
                continue;
            }
            let occs = find_all_substring_occurrences(blocks, &needle);
            if !occs.is_empty() {
                issues.push(ConsistencyIssue {
                    id: String::new(),
                    category: IssueCategory::MasterProfile,
                    badge_label: topic.to_string(),
                    severity: Severity::Error,
                    title: format!("พบค่าเก่าในหัวข้อ \"{topic}\": \"{v_trimmed}\""),
                    message: format!(
                        "พบข้อความเดิม \"{v_trimmed}\" ไม่ตรงกับค่าที่ตั้งไว้ใน Master Profile (\"{expected_raw}\")"
                    ),
                    expected: Some(expected_raw.to_string()),
                    replace_target: Some(v_trimmed.to_string()),
                    similarity_score: None,
                    occurrences: occs,
                });
            }
        }

        // 2) ตรวจคำสะกดเพี้ยนคล้ายกับ expected_value (80–99%)
        if rule.check_fuzzy && expected_norm.chars().count() >= 5 {
            let expected_chars = expected_norm.chars().count();
            let mut near_matches: BTreeMap<String, (f64, Vec<IssueOccurrence>)> = BTreeMap::new();

            // ตรวจเทียบกับ Entities ที่สกัดได้ทั้งหมด (ไม่ฟ้องแค่เว้นวรรคต่างกัน หรือคนละหน่วยงาน)
            let expected_compact = compact_compare_key(&expected_norm);
            for e in orgs
                .iter()
                .chain(projects.iter())
                .chain(persons.iter())
                .chain(locations.iter())
            {
                if compact_compare_key(&e.canonical) == expected_compact {
                    continue;
                }
                if let Some(sim) =
                    is_genuine_entity_typo(&e.canonical, &expected_norm, IssueCategory::MasterProfile)
                {
                    near_matches
                        .entry(e.canonical.clone())
                        .or_insert_with(|| (sim, Vec::new()))
                        .1
                        .push(e.occurrence.clone());
                }
            }

            // กรณีเป็นรหัสตัวเลขหรือเลขหนังสือที่มีตัวเลขผสม เช่น รหัสงบประมาณ "20334450013004100041" หรือ "ศธ 07063.15/253"
            let has_digits = expected_norm.chars().any(|c| c.is_ascii_digit());
            let is_code_like = has_digits
                && expected_chars >= 6
                && expected_chars <= 40
                && expected_norm
                    .chars()
                    .all(|c| c.is_ascii_digit() || matches!(c, '-' | '/' | '.' | ' ') || ('\u{0E01}'..='\u{0E4E}').contains(&c));
            if is_code_like {
                let prefix: String = expected_norm.chars().take(4).collect();
                for nb in blocks {
                    let mut start_search = 0;
                    while let Some(rel) = nb.normalized[start_search..].find(&prefix) {
                        let start = start_search + rel;
                        let mut end = start;
                        let mut seen_digit = false;
                        for (off, ch) in nb.normalized[start..].char_indices() {
                            if ch.is_ascii_digit() {
                                seen_digit = true;
                                end = start + off + ch.len_utf8();
                            } else if matches!(ch, '-' | '/' | '.') {
                                end = start + off + ch.len_utf8();
                            } else if !seen_digit
                                && (ch == ' ' || ('\u{0E01}'..='\u{0E4E}').contains(&ch))
                                && off < 18
                            {
                                end = start + off + ch.len_utf8();
                            } else {
                                break;
                            }
                        }
                        start_search = end.max(start + prefix.len());
                        if !seen_digit || end <= start {
                            continue;
                        }

                        let candidate = nb.normalized[start..end].trim_end_matches(|c: char| matches!(c, '.' | '/' | '-' | ' '));
                        let cand_end = start + candidate.len();
                        let cand_norm = collapse_spaces(candidate);
                        if cand_norm != expected_norm
                            && cand_norm.chars().count().abs_diff(expected_chars) <= 2
                        {
                            let sim = compute_thai_similarity(&cand_norm, &expected_norm);
                            if (0.80..1.0).contains(&sim) {
                                let occ = nb.make_occurrence(start, cand_end, cand_norm);
                                near_matches
                                    .entry(occ.original_text.clone())
                                    .or_insert_with(|| (sim, Vec::new()))
                                    .1
                                    .push(occ);
                            }
                        }
                    }
                }
            }

            // กรณีพบชื่อหัวข้อ (topic) เป็นป้ายกำกับในเอกสาร เช่น "สถานที่จัดงาน: ..." แต่ค่าต่อท้ายต่างจากที่ตั้งไว้
            let topic_norm = collapse_spaces(&normalize_thai_digits(topic));
            if topic_norm.chars().count() >= 4 {
                for nb in blocks {
                    let mut search_from = 0;
                    while let Some(rel) = nb.normalized[search_from..].find(&topic_norm) {
                        let after_topic = search_from + rel + topic_norm.len();
                        search_from = after_topic;

                        let rest = &nb.normalized[after_topic..];
                        let skip_bytes: usize = rest
                            .chars()
                            .take_while(|c| c.is_whitespace() || matches!(c, ':' | '|' | '–' | '-'))
                            .map(char::len_utf8)
                            .sum();
                        let val_start = after_topic + skip_bytes;
                        let val_tail = &nb.normalized[val_start..];
                        if val_tail.is_empty() || val_tail.starts_with(&expected_norm) {
                            continue;
                        }
                        // ดึงข้อความต่อท้ายจนถึงเครื่องหมายคั่นหรือความยาวใกล้เคียงกับ expected_value
                        let take_chars = (expected_chars + 10).min(80);
                        let raw_span: String = val_tail
                            .chars()
                            .take_while(|c| !matches!(c, '|' | '\n' | '\r' | '(' | ')'))
                            .take(take_chars)
                            .collect();
                        let trimmed_val = raw_span.trim();
                        if trimmed_val.is_empty() || trimmed_val.contains(&expected_norm) {
                            continue;
                        }
                        let val_norm = collapse_spaces(trimmed_val);
                        if val_norm != expected_norm && val_norm.chars().count() >= 2 {
                            let sim = compute_thai_similarity(&val_norm, &expected_norm);
                            // รายงานเมื่อเป็นข้อความที่มีความใกล้เคียงระดับหนึ่ง (เช่น 0.55..1.0) เพื่อลด Noise จากประโยคทั่วไปที่มีคำหัวข้อ
                            if (0.55..1.0).contains(&sim) {
                                let val_end = val_start + trimmed_val.len();
                                let occ = nb.make_occurrence(val_start, val_end, val_norm);
                                near_matches
                                    .entry(occ.original_text.clone())
                                    .or_insert_with(|| (sim, Vec::new()))
                                    .1
                                    .push(occ);
                            }
                        }
                    }
                }
            }

            for (found, (sim, occs)) in near_matches {
                let pct = (sim * 100.0).round() as u32;
                issues.push(ConsistencyIssue {
                    id: String::new(),
                    category: IssueCategory::MasterProfile,
                    badge_label: topic.to_string(),
                    severity: Severity::Warning,
                    title: format!("หัวข้อ \"{topic}\" สะกดไม่ตรงกับ Master Profile"),
                    message: format!(
                        "พบ \"{found}\" (คล้าย {pct}%) แต่ค่าที่ถูกต้องในหัวข้อ \"{topic}\" คือ \"{expected_raw}\""
                    ),
                    expected: Some(expected_raw.to_string()),
                    replace_target: Some(found),
                    similarity_score: Some((sim * 1000.0).round() / 1000.0),
                    occurrences: occs,
                });
            }
        }
    }
}

fn find_all_substring_occurrences(
    blocks: &[NormalizedBlock<'_>],
    needle: &str,
) -> Vec<IssueOccurrence> {
    let mut occs = Vec::new();
    for nb in blocks {
        let mut search_from = 0;
        while let Some(rel_idx) = nb.normalized[search_from..].find(needle) {
            let start = search_from + rel_idx;
            let end = start + needle.len();
            occs.push(nb.make_occurrence(start, end, needle.to_string()));
            search_from = end;
        }
    }
    occs
}

// ============================================================================
// String Helper Utilities (UTF-8 Safe)
// ============================================================================

fn trim_at_stop_phrases<'a>(text: &'a str, stop_phrases: &[&str]) -> &'a str {
    let mut cut_at = text.len();
    for phrase in stop_phrases {
        if let Some(pos) = text.find(phrase) {
            if pos > 0 && pos < cut_at {
                cut_at = pos;
            }
        }
    }
    text[..cut_at].trim_end_matches(|c: char| c.is_whitespace() || matches!(c, ',' | ':' | ';' | '-' | '/'))
}

fn collapse_spaces(input: &str) -> String {
    input.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn tail_chars(s: &str, max_chars: usize) -> &str {
    let start = s
        .char_indices()
        .rev()
        .nth(max_chars)
        .map(|(i, _)| i)
        .unwrap_or(0);
    &s[start..]
}

fn head_chars(s: &str, max_chars: usize) -> &str {
    let end = s
        .char_indices()
        .nth(max_chars)
        .map(|(i, _)| i)
        .unwrap_or(s.len());
    &s[..end]
}

fn same_word_story(a: SectionType, b: SectionType) -> bool {
    match (a, b) {
        (SectionType::Header, SectionType::Header) => true,
        (SectionType::Footer, SectionType::Footer) => true,
        (SectionType::Body | SectionType::Table, SectionType::Body | SectionType::Table) => true,
        _ => false,
    }
}

/// คำนวณลำดับการปรากฏ (1-based) ของข้อความใน Story เดียวกันของ Microsoft Word
/// แยกนับ `seen_in_block` ต่อแต่ละ Issue เพื่อไม่ให้ Issue คนละใบที่ใช้คำเดียวกันในย่อหน้าเดียวกันเลื่อนลำดับผิดพลาด
fn populate_exact_occurrence_indices(blocks: &[DocumentBlock], issues: &mut [ConsistencyIssue]) {
    for issue in issues.iter_mut() {
        let mut seen_in_block: HashMap<(usize, String), usize> = HashMap::new();
        for occ in issue.occurrences.iter_mut() {
            let needle = occ.original_text.trim();
            if needle.is_empty() {
                occ.occurrence_index = 1;
                continue;
            }
            let mut count = 0usize;
            for b in blocks {
                if !same_word_story(b.section_type, occ.section_type) {
                    continue;
                }
                if b.index < occ.block_index {
                    count += b.text.matches(needle).count();
                } else if b.index == occ.block_index {
                    let max_here = b.text.matches(needle).count().max(1);
                    let nth_here = seen_in_block
                        .entry((b.index, needle.to_string()))
                        .or_insert(0);
                    *nth_here = (*nth_here + 1).min(max_here);
                    count += *nth_here;
                    break;
                }
            }
            occ.occurrence_index = count.max(1);
        }
    }
}

// ============================================================================
// Unit Tests
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;

    fn block(index: usize, section_type: SectionType, text: &str) -> DocumentBlock {
        DocumentBlock {
            index,
            section_type,
            text: text.to_string(),
            source_part: match section_type {
                SectionType::Header => "word/header1.xml".to_string(),
                SectionType::Footer => "word/footer1.xml".to_string(),
                SectionType::Body | SectionType::Table => "word/document.xml".to_string(),
            },
        }
    }

    #[test]
    fn normalizes_thai_digits_and_preserves_original_slice_for_jump() {
        let b = block(
            0,
            SectionType::Body,
            "ขออนุมัติงบประมาณ จำนวน ๑๕,๐๐๐ บาท ประจำปี ๒๕๖๙",
        );
        let nb = NormalizedBlock::new(&b);
        assert_eq!(
            nb.normalized,
            "ขออนุมัติงบประมาณ จำนวน 15,000 บาท ประจำปี 2569"
        );

        let pos = nb.normalized.find("15,000").expect("find normalized amount");
        let orig = nb.original_slice(pos, pos + "15,000".len());
        assert_eq!(orig, "๑๕,๐๐๐");
    }

    #[test]
    fn converts_baht_text_according_to_royal_institute_rules() {
        assert_eq!(satang_to_thai_baht_text(0), "ศูนย์บาทถ้วน");
        assert_eq!(satang_to_thai_baht_text(100), "หนึ่งบาทถ้วน");
        assert_eq!(satang_to_thai_baht_text(1_000), "สิบบาทถ้วน");
        assert_eq!(satang_to_thai_baht_text(1_100), "สิบเอ็ดบาทถ้วน");
        assert_eq!(satang_to_thai_baht_text(2_100), "ยี่สิบเอ็ดบาทถ้วน");
        assert_eq!(satang_to_thai_baht_text(10_100), "หนึ่งร้อยเอ็ดบาทถ้วน");
        assert_eq!(satang_to_thai_baht_text(55_200), "ห้าร้อยห้าสิบสองบาทถ้วน");
        assert_eq!(
            satang_to_thai_baht_text(1_500_000),
            "หนึ่งหมื่นห้าพันบาทถ้วน"
        );
        assert_eq!(
            satang_to_thai_baht_text(1_500_050),
            "หนึ่งหมื่นห้าพันบาทห้าสิบสตางค์"
        );
        assert_eq!(
            satang_to_thai_baht_text(100_000_000),
            "หนึ่งล้านบาทถ้วน"
        );
        assert_eq!(
            satang_to_thai_baht_text(100_000_100),
            "หนึ่งล้านเอ็ดบาทถ้วน"
        );
        assert_eq!(satang_to_thai_baht_text(50), "ห้าสิบสตางค์");
    }

    #[test]
    fn detects_conflicting_budget_numbers_across_sections_and_ignores_unit_rates() {
        let blocks = vec![
            block(
                0,
                SectionType::Body,
                "ขออนุมัติใช้งบประมาณ จำนวน ๑๕,๐๐๐ บาท (หนึ่งหมื่นห้าพันบาทถ้วน)",
            ),
            block(
                1,
                SectionType::Body,
                "อัตราค่าชดเชยน้ำมันเชื้อเพลิงกิโลเมตรละ 4 บาท เป็นเงิน 184 บาทต่อคัน",
            ),
            block(
                2,
                SectionType::Table,
                "รวมทั้งสิ้น | 14,500 บาท | (หนึ่งหมื่นสี่พันห้าร้อยบาทถ้วน)",
            ),
        ];

        let report = analyze_consistency(&blocks, None);
        let budget_issues: Vec<_> = report
            .issues
            .iter()
            .filter(|i| i.category == IssueCategory::Budget)
            .collect();

        assert_eq!(budget_issues.len(), 1);
        assert_eq!(budget_issues[0].severity, Severity::Error);
        assert_eq!(budget_issues[0].badge_label, "งบประมาณ");
        assert_eq!(budget_issues[0].occurrences.len(), 2);
        // ตรวจสอบว่ายังคงเลขไทยต้นฉบับไว้สำหรับ AppleScript Jump
        assert!(budget_issues[0].occurrences[0].original_text.contains("๑๕,๐๐๐"));
        assert!(budget_issues[0].occurrences[1].original_text.contains("14,500"));
    }

    #[test]
    fn detects_mismatched_thai_baht_text_in_parentheses() {
        let blocks = vec![
            block(
                0,
                SectionType::Body,
                "งบประมาณ 15,000 บาท (หนึ่งหมื่นสี่พันบาทถ้วน)",
            ),
            block(
                1,
                SectionType::Table,
                "ค่าอาหารว่าง | 3,500 บาท | (สามพันห้าร้อยบาทถ้วน)",
            ),
        ];

        let report = analyze_consistency(&blocks, None);
        let baht_issues: Vec<_> = report
            .issues
            .iter()
            .filter(|i| i.category == IssueCategory::BahtText)
            .collect();

        assert_eq!(baht_issues.len(), 1);
        assert_eq!(
            baht_issues[0].expected.as_deref(),
            Some("หนึ่งหมื่นห้าพันบาทถ้วน")
        );
    }

    #[test]
    fn detects_inconsistent_organization_names_via_fuzzy_match_and_master_profile() {
        let blocks = vec![
            block(
                0,
                SectionType::Header,
                "ส่วนราชการ ศูนย์ส่งเสริมการเรียนรู้ระดับอำเภอเสนา",
            ),
            block(
                1,
                SectionType::Body,
                "ศูนย์ส่งเสิรมการเรียนรู้ระดับอำเภอเสนา ขอรายงานผลการดำเนินงานประจำปีงบประมาณ 2568",
            ),
            block(
                2,
                SectionType::Footer,
                "กศน.อำเภอเสนา จังหวัดพระนครศรีอยุธยา",
            ),
        ];

        let profile = MasterProfile::from_json_str(
            r#"{
                "official_organization": "ศูนย์ส่งเสริมการเรียนรู้ระดับอำเภอเสนา",
                "deprecated_organizations": ["กศน.อำเภอเสนา"],
                "current_fiscal_year": 2569
            }"#,
        )
        .expect("parse master profile");

        let report = analyze_consistency(&blocks, Some(&profile));

        // 1. จับคำสะกดหน่วยงานเพี้ยนภายในไฟล์ (ศูนย์ส่งเสริม... vs ศูนย์ส่งเสิรม...)
        let org_issues: Vec<_> = report
            .issues
            .iter()
            .filter(|i| i.category == IssueCategory::Organization)
            .collect();
        assert!(
            org_issues.len() >= 2,
            "expected fuzzy mismatch + deprecated org warning, got: {:?}",
            org_issues
        );
        assert!(org_issues
            .iter()
            .any(|i| i.message.contains("ศูนย์ส่งเสิรมการเรียนรู้ระดับอำเภอเสนา")));
        assert!(org_issues
            .iter()
            .any(|i| i.title.contains("กศน.อำเภอเสนา")));

        // 2. จับปีงบประมาณเก่า (2568) ที่ไม่ตรงกับ Master Profile (2569)
        let fy_issues: Vec<_> = report
            .issues
            .iter()
            .filter(|i| i.category == IssueCategory::FiscalYear)
            .collect();
        assert_eq!(fy_issues.len(), 1);
        assert_eq!(fy_issues[0].expected.as_deref(), Some("2569"));
    }

    #[test]
    fn detects_person_typo_without_false_positive_on_distinct_names() {
        let blocks = vec![
            block(
                0,
                SectionType::Body,
                "คณะกรรมการประกอบด้วย นายวุฒิพล กำมา นายสมชาย ปุ่นอุดม และนายพิเนตร สุภคุต",
            ),
            block(
                1,
                SectionType::Footer,
                "ลงชื่อ นายวุฒิพน กำมา ผู้สรุปรายงาน",
            ),
        ];

        let report = analyze_consistency(&blocks, None);
        let person_issues: Vec<_> = report
            .issues
            .iter()
            .filter(|i| i.category == IssueCategory::Person)
            .collect();

        assert_eq!(person_issues.len(), 1);
        assert!(person_issues[0].message.contains("นายวุฒิพล กำมา"));
        assert!(person_issues[0].message.contains("นายวุฒิพน กำมา"));
        assert!(person_issues[0].similarity_score.unwrap_or(0.0) >= 0.80);
    }

    #[test]
    fn detects_target_group_conflict_invalid_date_and_allows_mixed_fiscal_and_academic_year() {
        let blocks = vec![
            block(
                0,
                SectionType::Body,
                "โครงการพัฒนาทักษะดิจิทัล ปีงบประมาณ 2569 ภาคเรียนที่ 2 ปีการศึกษา 2568 กลุ่มเป้าหมาย จำนวน 50 คน",
            ),
            block(
                1,
                SectionType::Body,
                "กำหนดจัดวันที่ 30 กุมภาพันธ์ 2569 สรุปผู้เข้าร่วมโครงการทั้งสิ้น 45 คน",
            ),
        ];

        let report = analyze_consistency(&blocks, None);

        // ปีงบประมาณ 2569 กับ ปีการศึกษา 2568 ต้องอยู่ร่วมกันได้โดยไม่แจ้งเตือนผิดพลาด
        assert!(
            !report
                .issues
                .iter()
                .any(|i| i.category == IssueCategory::FiscalYear),
            "fiscal year 2569 and academic year 2568 must not falsely conflict"
        );

        // กลุ่มเป้าหมาย 50 คน vs 45 คน ต้องแจ้งเตือน
        assert!(report
            .issues
            .iter()
            .any(|i| i.category == IssueCategory::TargetGroup));

        // 30 กุมภาพันธ์ 2569 ต้องแจ้งเตือนวันที่ผิดปฏิทิน
        assert!(report
            .issues
            .iter()
            .any(|i| i.category == IssueCategory::Date && i.title.contains("ไม่ถูกต้องตามปฏิทิน")));
    }

    #[test]
    fn detects_table_sum_error_and_mixed_thai_arabic_numerals() {
        let blocks = vec![
            block(0, SectionType::Body, "งบประมาณประจำปี ๒๕๖๙"),
            block(1, SectionType::Table, "ค่าอาหารว่าง | 3,000 บาท"),
            block(2, SectionType::Table, "ค่าวิทยากร | 6,000 บาท"),
            block(3, SectionType::Table, "รวมทั้งสิ้น | 10,000 บาท"),
        ];

        let report = analyze_consistency(&blocks, None);
        assert!(
            report
                .issues
                .iter()
                .any(|i| i.category == IssueCategory::TableSum
                    && i.expected.as_deref() == Some("9,000 บาท")),
            "expected table sum mismatch (9,000 vs 10,000), got: {:?}",
            report.issues
        );
        assert!(report
            .issues
            .iter()
            .any(|i| i.category == IssueCategory::NumeralStyle));
    }

    #[test]
    fn enforces_freely_added_custom_master_rules_for_text_and_budget_codes() {
        let blocks = vec![
            block(0, SectionType::Body, "รหัสงบประมาณ ๒๐๓๓๔๔๕๐๐๑๓๐๐๔๑๐๐๐๔๐"),
            block(1, SectionType::Body, "สถานที่จัดงาน ห้องประชุมเดิมบางมูลนาก"),
        ];

        let profile = MasterProfile {
            custom_rules: vec![
                CustomMasterRule {
                    topic: "รหัสงบประมาณ".to_string(),
                    expected_value: "๒๐๓๓๔๔๕๐๐๑๓๐๐๔๑๐๐๐๔๑".to_string(),
                    forbidden_variants: vec![],
                    check_fuzzy: true,
                },
                CustomMasterRule {
                    topic: "สถานที่จัดงาน".to_string(),
                    expected_value: "ห้องประชุมสกร.บางมูลนาก".to_string(),
                    forbidden_variants: vec!["ห้องประชุมเดิมบางมูลนาก".to_string()],
                    check_fuzzy: true,
                },
            ],
            ..Default::default()
        };

        let report = analyze_consistency(&blocks, Some(&profile));
        assert!(report
            .issues
            .iter()
            .any(|i| i.badge_label == "รหัสงบประมาณ"
                && i.expected.as_deref() == Some("๒๐๓๓๔๔๕๐๐๑๓๐๐๔๑๐๐๐๔๑")));
        assert!(report
            .issues
            .iter()
            .any(|i| i.badge_label == "สถานที่จัดงาน"
                && i.expected.as_deref() == Some("ห้องประชุมสกร.บางมูลนาก")));
    }

    #[test]
    fn ignores_whitespace_only_differences_and_distinct_subdistrict_centers_in_sar() {
        let mut blocks = vec![
            DocumentBlock {
                index: 0,
                section_type: SectionType::Body,
                text: "รายงานการประเมินตนเอง (SAR) ศูนย์ส่งเสริมการเรียนรู้ระดับอำเภอเสนา ประจำปีงบประมาณ 2569".to_string(),
                source_part: "pdf:1".to_string(),
            },
            DocumentBlock {
                index: 1,
                section_type: SectionType::Body,
                text: "ศูนย์ส่งเสริมการเรียนรู้ ระดับอำเภอเสนา นาย วุฒิพล กำมา และ นายวุฒิพล กำมา".to_string(),
                source_part: "pdf:2".to_string(),
            },
            DocumentBlock {
                index: 2,
                section_type: SectionType::Body,
                text: "ศูนย์ส่งเสริมการเรียนรู้ระดับตำบลสามกอ ศูนย์ส่งเสริมการเรียนรู้ระดับตำบลบ้านแพน ศูนย์ส่งเสริมการเรียนรู้ระดับตำบลบ้านแถว ศูนย์ส่งเสริมการเรียนรู้ระดับตำบลเจ้าเจ็ด".to_string(),
                source_part: "pdf:3".to_string(),
            },
            DocumentBlock {
                index: 3,
                section_type: SectionType::Body,
                text: "โครงการพัฒนาทักษะดิจิทัล งบประมาณ 15,000 บาท กลุ่มเป้าหมาย 50 คน ประจำปีงบประมาณ 2568".to_string(),
                source_part: "pdf:4".to_string(),
            },
            DocumentBlock {
                index: 4,
                section_type: SectionType::Body,
                text: "โครงการพัฒนาทักษะอาชีพ งบประมาณ 30,000 บาท กลุ่มเป้าหมาย 120 คน ประจำปีงบประมาณ 2569".to_string(),
                source_part: "pdf:5".to_string(),
            },
            DocumentBlock {
                index: 5,
                section_type: SectionType::Body,
                text: "ยอดเบิกจริง 15,000 บาท (หนึ่งหมื่นสี่พันบาทถ้วน) วันที่ 30 กุมภาพันธ์ 2569".to_string(),
                source_part: "pdf:6".to_string(),
            },
        ];
        // เติมหน้าให้ครบ 6 หน้าชัดเจน
        blocks.push(DocumentBlock {
            index: 6,
            section_type: SectionType::Body,
            text: "ศูนย์ส่งเสริมการเรียนรู้ระดับตำบลบ้านหลวง ศูนย์ส่งเสริมการเรียนรู้ระดับตำบลบ้านโพธิ์".to_string(),
            source_part: "pdf:7".to_string(),
        });

        let profile = MasterProfile::from_json_str(
            r#"{
                "official_organization": "ศูนย์ส่งเสริมการเรียนรู้ระดับอำเภอเสนา",
                "current_fiscal_year": 2569
            }"#,
        )
        .expect("parse profile");

        let report = analyze_consistency(&blocks, Some(&profile));

        // ห้ามฟ้องแค่เว้นวรรคต่างกัน หรือ ศกร.ระดับตำบลคนละตำบล หรือคนละโครงการในรายงาน SAR
        assert!(
            !report
                .issues
                .iter()
                .any(|i| matches!(
                    i.category,
                    IssueCategory::Organization
                        | IssueCategory::Person
                        | IssueCategory::Project
                        | IssueCategory::Budget
                        | IssueCategory::TargetGroup
                        | IssueCategory::FiscalYear
                )),
            "must NOT emit false positives on SAR subdistricts/spaces/multi-projects, got: {:?}",
            report.issues
        );

        // แต่ต้องยังจับความผิดพลาดจริงที่ชัดเจน 100% (คำอ่านเงินผิด + วันที่ 30 ก.พ. ผิดปฏิทิน)
        assert!(report.issues.iter().any(|i| i.category == IssueCategory::BahtText));
        assert!(report
            .issues
            .iter()
            .any(|i| i.category == IssueCategory::Date && i.title.contains("ไม่ถูกต้องตามปฏิทิน")));
    }

    #[test]
    fn explicit_audit_modes_separate_master_agency_external_majority_and_general() {
        let blocks = vec![
            block(
                0,
                SectionType::Body,
                "ที่ ศธ 07065.04/101 ศูนย์ส่งเสริมการเรียนรู้ระดับอำเภอบางมูลนาก เรื่องหลักปรัชญาของเศรษฐกิจพอเพียง",
            ),
            block(
                1,
                SectionType::Body,
                "ที่ ศธ 07065.04/102 ศูนย์ส่งเสริมการเรียนรู้ระดับอำเภอบางมูลนาก หลักปรัชญาของเศรษฐกิจพอเพียง",
            ),
            block(
                2,
                SectionType::Body,
                "ที่ ศธ 07065.09/103 ศูนย์ส่งเสริมการเรียนรู้ระดับอำเภอบางมูลนาก ยึดมั่นหลักปรัชญาของเศรษฐกิจพอเพียง",
            ),
            block(
                3,
                SectionType::Body,
                "ศูนย์ส่งเสริมกรเรียนรู้ระดับอำเภอบางมูลนาก บนรากฐานของลักปรัชญาของเศรษฐกิจพอเพียง และ กศน.อำเภอ",
            ),
        ];

        // 1) โหมดหน่วยงานของฉัน (AgencyMaster): ต้องอิง Master Profile ของเสนาเหมือนเดิม (ไม่ใช้เสียงข้างมากแทน Master!)
        let mut sena_master = MasterProfile {
            official_organization: Some("ศูนย์ส่งเสริมการเรียนรู้ระดับอำเภอเสนา".to_string()),
            agency_code: Some("ศธ 07063.15/".to_string()),
            ..Default::default()
        };
        sena_master.set_audit_mode(AuditMode::AgencyMaster);
        let master_report = analyze_consistency(&blocks, Some(&sena_master));
        assert!(
            master_report
                .issues
                .iter()
                .any(|i| i.message.contains("07063.15") || i.expected.as_deref() == Some("ศธ 07063.15")),
            "AgencyMaster mode MUST still enforce Sena agency_code against Master Profile, got: {:?}",
            master_report.issues
        );
        assert!(
            !master_report
                .issues
                .iter()
                .any(|i| i.badge_label.contains("เสียงข้างมาก")),
            "AgencyMaster mode must NOT emit Majority-Vote consensus cards, got: {:?}",
            master_report.issues
        );

        // 2) โหมดเอกสารหน่วยงานอื่น (ExternalMajority): ไม่อิง Master เสนา แต่ใช้เสียงข้างมากจับทุกจุดเพี้ยน + กฎ สกร. ทั่วไป!
        let mut external_prof = sena_master.clone();
        external_prof.set_audit_mode(AuditMode::ExternalMajority);
        let ext_report = analyze_consistency(&blocks, Some(&external_prof));

        // ห้ามบังคับเปลี่ยนเป็น ศธ 07063.15 ของเสนา
        assert!(
            !ext_report
                .issues
                .iter()
                .any(|i| i.message.contains("07063.15") || i.expected.as_deref() == Some("ศธ 07063.15")),
            "ExternalMajority must NOT force Sena agency_code, got: {:?}",
            ext_report.issues
        );
        // ต้องจับรหัส ศธ เสียงข้างน้อย (07065.09 เทียบกับ 07065.04)
        assert!(
            ext_report
                .issues
                .iter()
                .any(|i| i.badge_label.contains("เสียงข้างมาก") && i.expected.as_deref() == Some("ศธ 07065.04")),
            "ExternalMajority must catch outlier doc code ศธ 07065.09 vs 07065.04, got: {:?}",
            ext_report.issues
        );
        // ต้องจับ "ศูนย์ส่งเสริมกรเรียนรู้ระดับอำเภอบางมูลนาก" ชี้ตรง Block 3 ด้วยเสียงข้างมาก
        assert!(
            ext_report.issues.iter().any(|i| {
                i.expected.as_deref() == Some("ศูนย์ส่งเสริมการเรียนรู้ระดับอำเภอบางมูลนาก")
                    && i.occurrences.iter().all(|o| o.block_index == 3)
            }),
            "ExternalMajority must point directly to minority typo in block 3, got: {:?}",
            ext_report.issues
        );
        // ต้องจับ "ลักปรัชญาของเศรษฐกิจพอเพียง" พร้อมขยายคำหน้ากันไฮไลต์พลาด
        let phil = ext_report
            .issues
            .iter()
            .find(|i| i.expected.as_deref() == Some("หลักปรัชญาของเศรษฐกิจพอเพียง"))
            .expect("ExternalMajority must detect ลักปรัชญา via majority vote");
        assert!(
            phil.occurrences[0].original_text.contains("ของลักปรัชญา"),
            "expected prefix-expanded jump text, got: {:?}",
            phil.occurrences
        );
        // ยังคงตรวจคำตกค้าง กศน. → สกร. ตามระเบียบ สกร. ทั่วไป
        assert!(
            ext_report.issues.iter().any(|i| i.title.contains("กศน.")),
            "ExternalMajority should still catch legacy กศน. term, got: {:?}",
            ext_report.issues
        );

        // 3) โหมดเอกสารทั่วไป (General): ไม่บังคับ Master และไม่ตรวจกฎ กศน.→สกร. แต่ยังจับเสียงข้างมากได้!
        let mut gen_prof = sena_master.clone();
        gen_prof.set_audit_mode(AuditMode::General);
        let gen_report = analyze_consistency(&blocks, Some(&gen_prof));
        assert!(
            !gen_report.issues.iter().any(|i| i.title.contains("กศน.")),
            "General mode must NOT flag government SGR rules, got: {:?}",
            gen_report.issues
        );
        assert!(
            gen_report
                .issues
                .iter()
                .any(|i| i.expected.as_deref() == Some("หลักปรัชญาของเศรษฐกิจพอเพียง")),
            "General mode should still detect majority phrase outliers, got: {:?}",
            gen_report.issues
        );

        // 4) ความเข้ากันได้ย้อนหลังกับ master_profile.json รุ่นเก่าที่ยังไม่มีฟิลด์ audit_mode
        let legacy_gov: MasterProfile =
            serde_json::from_str(r#"{"enable_gov_4layer_audit": true}"#).unwrap();
        assert_eq!(legacy_gov.effective_audit_mode(), AuditMode::AgencyMaster);
        let legacy_gen: MasterProfile =
            serde_json::from_str(r#"{"enable_gov_4layer_audit": false}"#).unwrap();
        assert_eq!(legacy_gen.effective_audit_mode(), AuditMode::General);
    }
}
