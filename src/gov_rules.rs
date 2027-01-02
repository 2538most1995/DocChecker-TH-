//! 4-Layer Thai Government Proofreading & Cross-Document Audit Engine (100% Pure Rust)
//!
//! ออกแบบตามมาตรฐาน 4 ชั้นการตรวจ และ 6 หมวดกฎหมาย/ระเบียบราชการของ สกร.:
//! - **Layer 1 (ภาษา สารบรรณ และคำต้องห้าม สกร.):**
//!   ระเบียบสำนักนายกรัฐมนตรี ว่าด้วยงานสารบรรณ พ.ศ. 2526 (และฉบับที่ 4 พ.ศ. 2564),
//!   พ.ร.บ.ส่งเสริมการเรียนรู้ พ.ศ. 2566 (จับคำตกค้าง กศน. → สกร. / ศกร.ระดับตำบล), รหัส ศธ หน่วยงาน, คำขึ้นต้น–ลงท้าย
//! - **Layer 2 (องค์ประกอบบังคับตามประเภทเอกสาร):**
//!   Checklist อัตโนมัติสำหรับ หนังสือราชการ, ใบสำคัญรับเงิน (ระเบียบเบิกจ่าย พ.ศ. 2562),
//!   สัญญายืมเงินแบบ 8500, แบบ 8708/ไปราชการรถยนต์ส่วนตัว (พ.ร.ฎ.เดินทางฯ พ.ศ. 2526 / ระเบียบฯ พ.ศ. 2550),
//!   รายงานขอซื้อขอจ้างและวงเงินเฉพาะเจาะจง 500,000 บาท (พ.ร.บ.จัดซื้อจัดจ้าง พ.ศ. 2560), และโครงการแบบ กผ-04
//! - **Layer 3 (คณิตศาสตร์และอัตราราชการ — คำนวณตรงด้วย Rust ห้ามเดา):**
//!   ตรวจสมการ `จำนวน × อัตรา (× ตัวคูณ) = ยอดรวม`, ระยะทางรถยนต์ส่วนตัว (4 บาท/กม.) / จักรยานยนต์ (2 บาท/กม.),
//!   คำนวณชั่วโมงเดินทางไปราชการ, VAT 7% / หัก ณ ที่จ่าย 1%, เพดานอัตราฝึกอบรม/วิทยากร (ระเบียบฯ พ.ศ. 2549),
//!   และ Checksum เลขประจำตัวประชาชน 13 หลัก (Mod 11 กรมการปกครอง)
//! - **Layer 4 (ตรวจข้ามเอกสารและลำดับเวลาในชุดโครงการเดียวกัน):**
//!   เทียบลำดับเวลา `ขอซื้อ/ขออนุมัติ ≤ ออก PO/คำสั่ง ≤ ส่งของ/จัดงาน ≤ ตรวจรับ ≤ เบิกจ่าย/จ่ายเงิน`
//!   พร้อมเทียบยอดเงิน ชื่อโครงการ รหัสงบประมาณ รหัสกิจกรรมหลัก กลุ่มเป้าหมาย และชื่อหน่วยงานข้ามทุกไฟล์ในชุด

use crate::consistency::{
    compute_thai_similarity, normalize_thai_digits, satang_to_thai_baht_text, ConsistencyIssue,
    IssueCategory, IssueOccurrence, MasterProfile, Severity,
};
use crate::docx_parser::{DocumentBlock, SectionType};
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::LazyLock;

// ============================================================================
// Static Compiled Regexes (Linear Time, Zero Backtracking Risk)
// ============================================================================

static GOV_DOC_NO_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"ที่\s*(?P<code>ศธ\s*\d+(?:\.\d+)*\s*/\s*(?:ว\s*)?\d*)")
        .expect("valid GOV_DOC_NO_RE")
});

static MUL3_EQ_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?P<a>\d{1,3}(?:,\d{3})*(?:\.\d{1,2})?|\d+(?:\.\d{1,2})?)\s*(?:กม\.|กิโลเมตร|คน|ราย|วัน|ชั่วโมง|ชม\.|ชุด|เล่ม|คัน|มื้อ|เที่ยว|รายการ|บาท)?\s*[x×\*]\s*(?P<b>\d{1,3}(?:,\d{3})*(?:\.\d{1,2})?|\d+(?:\.\d{1,2})?)\s*(?:กม\.|กิโลเมตร|คน|ราย|วัน|ชั่วโมง|ชม\.|ชุด|เล่ม|คัน|มื้อ|เที่ยว|รายการ|บาท)?\s*[x×\*]\s*(?P<c>\d{1,3}(?:,\d{3})*(?:\.\d{1,2})?|\d+(?:\.\d{1,2})?)\s*(?:กม\.|กิโลเมตร|คน|ราย|วัน|ชั่วโมง|ชม\.|ชุด|เล่ม|คัน|มื้อ|เที่ยว|รายการ|บาท)?\s*(?:=|เป็นเงิน|รวมเป็นเงิน|รวมทั้งสิ้น|รวมเงินทั้งสิ้น|รวม|\|)\s*(?:\|\s*)?(?P<total>\d{1,3}(?:,\d{3})*(?:\.\d{1,2})?|\d+(?:\.\d{1,2})?)\s*(?:บาท|\.\s*-)?",
    )
    .expect("valid MUL3_EQ_RE")
});

static MUL2_EQ_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?P<a>\d{1,3}(?:,\d{3})*(?:\.\d{1,2})?|\d+(?:\.\d{1,2})?)\s*(?:กม\.|กิโลเมตร|คน|ราย|วัน|ชั่วโมง|ชม\.|ชุด|เล่ม|คัน|มื้อ|เที่ยว|รายการ|บาท)?\s*[x×\*]\s*(?P<b>\d{1,3}(?:,\d{3})*(?:\.\d{1,2})?|\d+(?:\.\d{1,2})?)\s*(?:กม\.|กิโลเมตร|คน|ราย|วัน|ชั่วโมง|ชม\.|ชุด|เล่ม|คัน|มื้อ|เที่ยว|รายการ|บาท)?\s*(?:=|เป็นเงิน|รวมเป็นเงิน|รวมทั้งสิ้น|รวมเงินทั้งสิ้น|รวม|\|)\s*(?:\|\s*)?(?P<total>\d{1,3}(?:,\d{3})*(?:\.\d{1,2})?|\d+(?:\.\d{1,2})?)\s*(?:บาท|\.\s*-)?",
    )
    .expect("valid MUL2_EQ_RE")
});

/// สมการอัตราภาษาไทยธรรมชาติ (ไม่มีเครื่องหมาย ×) เช่น
/// "(ไป-กลับ 46 กิโลเมตร กิโลเมตรละ 4 บาท) เป็นเงิน | 184",
/// "จำนวน 2 วัน วันละ 240 บาท รวมเป็นเงิน 480 บาท",
/// "50 คน คนละ 50 บาท เป็นเงิน 2,500 บาท"
static THAI_RATE_EQ_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?P<a>\d{1,3}(?:,\d{3})*(?:\.\d{1,2})?|\d+(?:\.\d{1,2})?)\s*(?P<unit>กิโลเมตร|กม\.|วัน|ชั่วโมง|ชม\.|คน|ราย|คืน|มื้อ|คัน|ชุด|เล่ม|กล่อง|แผ่น|อัน|ชิ้น|เครื่อง|ครั้ง|เที่ยว|รายการ)\s*(?:[()]\s*)*(?:กิโลเมตรละ|กม\.ละ|วันละ|ชั่วโมงละ|ชม\.ละ|คนละ|รายละ|คืนละ|มื้อละ|คันละ|ชุดละ|เล่มละ|กล่องละ|แผ่นละ|อันละ|ชิ้นละ|เครื่องละ|ครั้งละ|เที่ยวละ|รายการละ|ละ)\s*(?P<b>\d{1,3}(?:,\d{3})*(?:\.\d{1,2})?|\d+(?:\.\d{1,2})?)\s*บาท?\s*(?:[()]\s*)*(?:เป็นเงิน|รวมเป็นเงิน|รวมทั้งสิ้น|รวมเงินทั้งสิ้น|รวม|=)\s*(?:\|\s*)?(?P<total>\d{1,3}(?:,\d{3})*(?:\.\d{1,2})?|\d+(?:\.\d{1,2})?)(?:\.\s*-|\s*บาท)?",
    )
    .expect("valid THAI_RATE_EQ_RE")
});

/// ช่วงวันที่เดินทาง/จัดโครงการ เช่น "ระหว่างวันที่ 22-24 มิถุนายน 2569" หรือ "ตั้งแต่วันที่ 17-19 มิถุนายน พ.ศ. 2569"
static TRIP_RANGE_SAME_MONTH_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?:ระหว่างวันที่|ตั้งแต่วันที่)\s*(?P<d1>\d{1,2})\s*(?:-|–|ถึง)\s*(?P<d2>\d{1,2})\s*(?P<month>มกราคม|กุมภาพันธ์|มีนาคม|เมษายน|พฤษภาคม|มิถุนายน|กรกฎาคม|สิงหาคม|กันยายน|ตุลาคม|พฤศจิกายน|ธันวาคม|ม\.ค\.|ก\.พ\.|มี\.ค\.|เม\.ย\.|พ\.ค\.|มิ\.ย\.|ก\.ค\.|ส\.ค\.|ก\.ย\.|ต\.ค\.|พ\.ย\.|ธ\.ค\.)\s*(?:พ\.ศ\.\s*)?(?P<year>25\d{2})",
    )
    .expect("valid TRIP_RANGE_SAME_MONTH_RE")
});

static TRIP_SINGLE_DAY_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?:ในวันที่|กำหนดจัดวันที่|เดินทางวันที่)\s*(?P<d>\d{1,2})\s*(?P<month>มกราคม|กุมภาพันธ์|มีนาคม|เมษายน|พฤษภาคม|มิถุนายน|กรกฎาคม|สิงหาคม|กันยายน|ตุลาคม|พฤศจิกายน|ธันวาคม|ม\.ค\.|ก\.พ\.|มี\.ค\.|เม\.ย\.|พ\.ค\.|มิ\.ย\.|ก\.ค\.|ส\.ค\.|ก\.ย\.|ต\.ค\.|พ\.ย\.|ธ\.ค\.)\s*(?:พ\.ศ\.\s*)?(?P<year>25\d{2})",
    )
    .expect("valid TRIP_SINGLE_DAY_RE")
});

static TRIP_DECLARED_DAYS_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"รวมเวลาไปราชการ\s*(?:ครั้งนี้)?\s*(?P<days>\d{1,3})\s*วัน")
        .expect("valid TRIP_DECLARED_DAYS_RE")
});

static SINGLE_TIME_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"เวลา\s*(?P<h>[01]?\d|2[0-3])[.:](?P<m>[0-5]\d)\s*น\.?")
        .expect("valid SINGLE_TIME_RE")
});

static PER_DIEM_DAYS_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?:รวม)?ค่าเบี้ยเลี้ยงเดินทาง\s*(?P<days>\d+(?:\.\d+)?|-)\s*วัน")
        .expect("valid PER_DIEM_DAYS_RE")
});

static APPROVAL_LETTER_DATE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?:ตามหนังสือ|อ้างถึงหนังสือ).{0,120}?ลงวันที่\s*(?P<day>\d{1,2})\s*(?P<month>มกราคม|กุมภาพันธ์|มีนาคม|เมษายน|พฤษภาคม|มิถุนายน|กรกฎาคม|สิงหาคม|กันยายน|ตุลาคม|พฤศจิกายน|ธันวาคม|ม\.ค\.|ก\.พ\.|มี\.ค\.|เม\.ย\.|พ\.ค\.|มิ\.ย\.|ก\.ค\.|ส\.ค\.|ก\.ย\.|ต\.ค\.|พ\.ย\.|ธ\.ค\.)\s*(?:พ\.ศ\.\s*)?(?P<year>25\d{2})",
    )
    .expect("valid APPROVAL_LETTER_DATE_RE")
});

static FORM_MONTH_YEAR_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"เดือน\s*(?P<month>มกราคม|กุมภาพันธ์|มีนาคม|เมษายน|พฤษภาคม|มิถุนายน|กรกฎาคม|สิงหาคม|กันยายน|ตุลาคม|พฤศจิกายน|ธันวาคม)\s*(?:พ\.ศ\.\s*)?(?P<year>25\d{2})",
    )
    .expect("valid FORM_MONTH_YEAR_RE")
});

static RECEIPT_TOTAL_ROW_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?:รวมเงินทั้งสิ้น|รวมเป็นเงิน|รวมทั้งสิ้น)\s*(?:\|\s*)?(?P<amount>\d{1,3}(?:,\d{3})*|\d+)(?:\.(?P<satang>\d{1,2})|\.\s*-)?")
        .expect("valid RECEIPT_TOTAL_ROW_RE")
});

static FORM_DOTS_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"[.…_]{2,}").expect("valid FORM_DOTS_RE")
});

static CAR_KM_RATE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?P<kind>รถยนต์ส่วนบุคคล|รถยนต์ส่วนตัว|รถจักรยานยนต์ส่วนบุคคล|รถจักรยานยนต์ส่วนตัว)[^0-9\n]{0,60}?(?:กิโลเมตรละ|กม\.ละ)\s*(?P<rate>\d+(?:\.\d{1,2})?)\s*บาท")
        .expect("valid CAR_KM_RATE_RE")
});

static SNACK_RATE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"ค่าอาหารว่าง(?:และเครื่องดื่ม)?[^0-9\n]{0,40}?(?:คนละ|รายละ|มื้อละ)\s*(?P<rate>\d+(?:\.\d{1,2})?)\s*บาท")
        .expect("valid SNACK_RATE_RE")
});

static SPEAKER_RATE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"ค่า(?:ตอบแทน)?วิทยากร[^0-9\n]{0,40}?(?:ชั่วโมงละ|ชม\.ละ)\s*(?P<rate>\d{1,3}(?:,\d{3})*|\d+)\s*บาท")
        .expect("valid SPEAKER_RATE_RE")
});

static SPECIFIC_PROCUREMENT_AMOUNT_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?:วงเงิน|งบประมาณ|ราคากลาง|เป็นเงิน|จำนวนเงิน|รวมทั้งสิ้น)\s*(?:ทั้งสิ้น|ประมาณ|ไม่เกิน)?\s*(?P<amount>\d{1,3}(?:,\d{3})+|\d{6,})(?:\.\d{1,2})?\s*บาท")
        .expect("valid SPECIFIC_PROCUREMENT_AMOUNT_RE")
});

static THAI_ID_LABEL_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?:เลขประจำตัวประชาชน|เลขบัตรประจำตัวประชาชน|เลขบัตรประชาชน|บัตรประชาชนเลขที่|เลขที่บัตรประชาชน)\s*(?:เลขที่|:)?\s*(?P<id>\d[\d\-\s]{11,18}\d)")
        .expect("valid THAI_ID_LABEL_RE")
});

static THAI_ID_DASHED_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\b(?P<id>\d-\d{4}-\d{5}-\d{2}-\d)\b").expect("valid THAI_ID_DASHED_RE")
});

static TIME_PAIR_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?:เวลา|ตั้งแต่เวลา)\s*(?P<h1>[01]?\d|2[0-3])[.:](?P<m1>[0-5]\d)\s*(?:น\.?)?\s*(?:ถึง|ถึงเวลา|-|–)\s*(?:เวลา\s*)?(?P<h2>[01]?\d|2[0-3])[.:](?P<m2>[0-5]\d)")
        .expect("valid TIME_PAIR_RE")
});

static VEHICLE_PLATE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?:ทะเบียน|หมายเลขทะเบียน)\s*(?:รถ(?:ยนต์)?\s*)?(?:หมายเลข\s*)?[ก-ฮ0-9]{1,4}\s*\d{2,4}")
        .expect("valid VEHICLE_PLATE_RE")
});

static BUDGET_CODE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?P<label>รหัสงบประมาณ|รหัสกิจกรรมหลัก)\s*:?\s*(?P<code>\d{10,24})")
        .expect("valid BUDGET_CODE_RE")
});

static FULL_DATE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?P<anchor>ลงวันที่|วันที่|ในวันที่|เมื่อวันที่|กำหนดจัดวันที่|ส่งมอบวันที่|ตรวจรับวันที่|จ่ายเงินวันที่)?\s*(?P<day>\d{1,2})\s*(?P<month>มกราคม|กุมภาพันธ์|มีนาคม|เมษายน|พฤษภาคม|มิถุนายน|กรกฎาคม|สิงหาคม|กันยายน|ตุลาคม|พฤศจิกายน|ธันวาคม|ม\.ค\.|ก\.พ\.|มี\.ค\.|เม\.ย\.|พ\.ค\.|มิ\.ย\.|ก\.ค\.|ส\.ค\.|ก\.ย\.|ต\.ค\.|พ\.ย\.|ธ\.ค\.)\s*(?:พ\.ศ\.\s*)?(?P<year>25\d{2})",
    )
    .expect("valid FULL_DATE_RE")
});

static CROSS_BUDGET_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?:วงเงินงบประมาณ|งบประมาณทั้งสิ้น|งบประมาณ|รวมทั้งสิ้น|รวมเป็นเงินทั้งสิ้น|รวมเป็นเงิน|ขออนุมัติเบิกเงิน[^0-9\n]{0,30}?เป็นเงิน)\s*(?:จำนวนเงิน|จำนวน|เป็นเงิน|ทั้งสิ้น|รวม|:|\|)?\s*(?P<amount>\d{1,3}(?:,\d{3})+|\d+)(?:\.(?P<satang>\d{1,2})|\.-)?\s*บาท",
    )
    .expect("valid CROSS_BUDGET_RE")
});

static CROSS_PROJECT_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?P<proj>โครงการ[\u{0E01}-\u{0E3A}\u{0E40}-\u{0E4E}0-9A-Za-z.\-/]+(?:\s+[\u{0E01}-\u{0E3A}\u{0E40}-\u{0E4E}0-9A-Za-z.\-/]+){0,6})")
        .expect("valid CROSS_PROJECT_RE")
});

static CROSS_TARGET_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?:กลุ่มเป้าหมาย|ผู้เข้าร่วมโครงการ|ผู้เข้าอบรม|จำนวนผู้เข้าร่วม)\s*(?:จำนวน|ทั้งสิ้น|รวม|:)?\s*(?P<cnt>\d{1,3}(?:,\d{3})+|\d+)\s*(?:คน|ราย|ท่าน)")
        .expect("valid CROSS_TARGET_RE")
});

// ============================================================================
// Public Entry Point: Layers 1–3 on a Single Document
// ============================================================================

/// ตรวจกฎเฉพาะทางราชการ 3 ชั้น (Layer 1 สารบรรณ/สกร., Layer 2 องค์ประกอบบังคับ, Layer 3 คณิตศาสตร์/อัตรา/วันไป-กลับ)
pub fn analyze_gov_layers_1_to_3(
    blocks: &[DocumentBlock],
    profile: Option<&MasterProfile>,
    existing_issues: &[ConsistencyIssue],
) -> Vec<ConsistencyIssue> {
    if blocks.is_empty() {
        return Vec::new();
    }

    let audit_mode = profile
        .map(|p| p.effective_audit_mode())
        .unwrap_or(crate::consistency::AuditMode::AgencyMaster);
    let enable_gov = audit_mode.uses_gov_rules();
    let norm_texts: Vec<String> = blocks
        .iter()
        .map(|b| normalize_thai_digits(&b.text))
        .collect();
    let full_norm = norm_texts.join("\n");

    let mut out = Vec::new();

    if enable_gov {
        // Layer 1: สารบรรณ & กฎหมาย สกร. พ.ศ. 2566
        check_layer1_sgr_legacy_terms(blocks, &norm_texts, existing_issues, &mut out);
        check_layer1_sarabun_structure(blocks, &norm_texts, &full_norm, profile, &mut out);
        crate::official_forms::check(blocks, &mut out);

        // Layer 2: องค์ประกอบบังคับตามประเภทเอกสาร (Checklist)
        check_layer2_mandatory_checklists(blocks, &norm_texts, &full_norm, &mut out);
    }

    // Layer 3: คณิตศาสตร์, อัตรา, วันไป-กลับ, และยอดรวมใบรับรอง (ทำงานทั้งโหมดราชการและเอกสารทั่วไป!)
    check_layer3_multiplication_equations(blocks, &norm_texts, &mut out);
    check_layer3_official_rates_and_times(blocks, &norm_texts, &mut out);
    check_layer3_travel_and_reimbursement_audit(blocks, &norm_texts, &mut out);
    check_layer3_thai_national_id_checksum(blocks, &norm_texts, &mut out);

    out
}

// ============================================================================
// Layer 1: งานสารบรรณและคำต้องห้าม สกร. (พ.ร.บ.ส่งเสริมการเรียนรู้ พ.ศ. 2566)
// ============================================================================

fn check_layer1_sgr_legacy_terms(
    blocks: &[DocumentBlock],
    norm_texts: &[String],
    existing_issues: &[ConsistencyIssue],
    issues: &mut Vec<ConsistencyIssue>,
) {
    // รูปแบบคำตกค้าง กศน. ที่พบบ่อยหลังเปลี่ยนชื่อเป็น สกร. (พ.ร.บ.ส่งเสริมการเรียนรู้ พ.ศ. 2566)
    const SGR_PATTERNS: &[(&str, &str, &str)] = &[
        (
            "ศูนย์การศึกษานอกระบบและการศึกษาตามอัธยาศัย",
            "ศูนย์ส่งเสริมการเรียนรู้ระดับอำเภอ",
            "เปลี่ยนชื่อตาม พ.ร.บ.ส่งเสริมการเรียนรู้ พ.ศ. 2566",
        ),
        (
            "สำนักงาน กศน.",
            "สำนักงานส่งเสริมการเรียนรู้",
            "เปลี่ยนชื่อตาม พ.ร.บ.ส่งเสริมการเรียนรู้ พ.ศ. 2566",
        ),
        (
            "ครู กศน.ตำบล",
            "ครู ศกร.ระดับตำบล",
            "เปลี่ยนตำแหน่งเรียกตาม พ.ร.บ.ส่งเสริมการเรียนรู้ พ.ศ. 2566",
        ),
        (
            "กศน.ตำบล",
            "ศกร.ระดับตำบล",
            "เปลี่ยนชื่อตาม พ.ร.บ.ส่งเสริมการเรียนรู้ พ.ศ. 2566",
        ),
        (
            "กศน.อำเภอ",
            "สกร.ระดับอำเภอ",
            "เปลี่ยนชื่อตาม พ.ร.บ.ส่งเสริมการเรียนรู้ พ.ศ. 2566",
        ),
    ];

    for &(old_term, replacement, law_note) in SGR_PATTERNS {
        // ไม่แจ้งซ้ำหาก Master Profile รายงานคำเก่านี้ไปแล้ว
        let already_flagged = existing_issues.iter().any(|i| {
            i.replace_target
                .as_deref()
                .map(|t| t.contains(old_term) || old_term.contains(t))
                .unwrap_or(false)
        });
        if already_flagged {
            continue;
        }

        let mut occs = Vec::new();
        for (b, norm) in blocks.iter().zip(norm_texts.iter()) {
            // ยกเว้นประโยคอ้างอิงกฎหมายเก่า พ.ศ. 2551 หรือคำอธิบายประวัติ
            if norm.contains("2551") || norm.contains("เดิมชื่อ") || norm.contains("เดิมคือ") {
                continue;
            }
            if let Some(pos) = b.text.find(old_term) {
                occs.push(IssueOccurrence {
                    block_index: b.index,
                    section_type: b.section_type,
                    matched_value: old_term.to_string(),
                    original_text: old_term.to_string(),
                    occurrence_index: 1,
                    context_snippet: snippet_around_safe(&b.text, pos, pos + old_term.len(), 26),
                    source_part: b.source_part.clone(),
                });
            }
        }

        if !occs.is_empty() {
            issues.push(ConsistencyIssue {
                id: String::new(),
                category: IssueCategory::SarabunCompliance,
                badge_label: IssueCategory::SarabunCompliance.badge_label().to_string(),
                severity: Severity::Warning,
                title: format!("พบคำตกค้างเดิม \"{old_term}\" (พ.ร.บ. สกร. 2566)"),
                message: format!(
                    "ตรวจพบคำว่า \"{old_term}\" จำนวน {} จุด — {law_note} ควรใช้ \"{replacement}\"",
                    occs.len()
                ),
                expected: Some(replacement.to_string()),
                replace_target: Some(old_term.to_string()),
                similarity_score: None,
                occurrences: occs,
            });
        }
    }
}

fn check_layer1_sarabun_structure(
    blocks: &[DocumentBlock],
    norm_texts: &[String],
    full_norm: &str,
    profile: Option<&MasterProfile>,
    issues: &mut Vec<ConsistencyIssue>,
) {
    // 1) ตรวจรหัส ศธ ประจำหน่วยงานเทียบกับ Master Profile เฉพาะโหมดหน่วยงานของฉัน (ข้ามประโยค "อ้างถึง" / "ตามหนังสือ")
    if let Some(code_raw) = profile
        .filter(|p| p.effective_audit_mode().uses_master_profile())
        .and_then(|p| p.agency_code.as_deref())
    {
        let expected_prefix = normalize_thai_digits(code_raw)
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        let expected_base = expected_prefix.trim_end_matches('/').trim();
        if !expected_base.is_empty() {
            let mut wrong_occs = Vec::new();
            for (b, norm) in blocks.iter().zip(norm_texts.iter()) {
                if norm.contains("อ้างถึง") || norm.contains("ตามหนังสือ") || norm.contains("หนังสือ สกร.") {
                    continue;
                }
                for caps in GOV_DOC_NO_RE.captures_iter(norm) {
                    let m = caps.name("code").unwrap();
                    let found_norm = m.as_str().split_whitespace().collect::<Vec<_>>().join(" ");
                    let found_base = found_norm.split('/').next().unwrap_or("").trim();
                    if !found_base.is_empty() && found_base != expected_base {
                        wrong_occs.push(IssueOccurrence {
                            block_index: b.index,
                            section_type: b.section_type,
                            matched_value: found_norm.clone(),
                            original_text: found_norm,
                            occurrence_index: 1,
                            context_snippet: snippet_around_safe(&b.text, 0, b.text.len().min(60), 20),
                            source_part: b.source_part.clone(),
                        });
                    }
                }
            }
            if !wrong_occs.is_empty() {
                issues.push(ConsistencyIssue {
                    id: String::new(),
                    category: IssueCategory::SarabunCompliance,
                    badge_label: IssueCategory::SarabunCompliance.badge_label().to_string(),
                    severity: Severity::Error,
                    title: format!("รหัสส่วนราชการไม่ตรงกับหน่วยงาน ({expected_base})"),
                    message: format!(
                        "ตรวจพบเลขที่หนังสือใช้รหัสส่วนราชการอื่น ขณะที่ Master Profile ตั้งค่ารหัสหน่วยงานไว้ที่ \"{expected_prefix}\" (ระเบียบงานสารบรรณ)"
                    ),
                    expected: Some(expected_prefix),
                    replace_target: wrong_occs.first().map(|o| o.original_text.clone()),
                    similarity_score: None,
                    occurrences: wrong_occs,
                });
            }
        }
    }

    // 2) ตรวจคำลงท้ายบันทึกข้อความ (ห้ามใส่ "ขอแสดงความนับถือ" ในบันทึกข้อความล้วน)
    let is_pure_memo = full_norm.contains("บันทึกข้อความ")
        && !full_norm.contains("หนังสือภายนอก")
        && !full_norm.contains("ที่ ศธ")
        && blocks.len() <= 80;
    if is_pure_memo && full_norm.contains("ขอแสดงความนับถือ") {
        if let Some((b, _)) = blocks
            .iter()
            .zip(norm_texts.iter())
            .find(|(_, n)| n.contains("ขอแสดงความนับถือ"))
        {
            issues.push(ConsistencyIssue {
                id: String::new(),
                category: IssueCategory::SarabunCompliance,
                badge_label: IssueCategory::SarabunCompliance.badge_label().to_string(),
                severity: Severity::Warning,
                title: "บันทึกข้อความไม่ควรมีคำลงท้าย \"ขอแสดงความนับถือ\"".to_string(),
                message: "ตามระเบียบสำนักนายกรัฐมนตรีว่าด้วยงานสารบรรณ พ.ศ. 2526 บันทึกข้อความ (หนังสือภายใน) ไม่ใช้คำลงท้าย \"ขอแสดงความนับถือ\" ให้ลงชื่อต่อจาก \"จึงเรียนมาเพื่อโปรดพิจารณา/ทราบ\" ได้เลย".to_string(),
                expected: None,
                replace_target: None,
                similarity_score: None,
                occurrences: vec![IssueOccurrence {
                    block_index: b.index,
                    section_type: b.section_type,
                    matched_value: "ขอแสดงความนับถือ".to_string(),
                    original_text: "ขอแสดงความนับถือ".to_string(),
                    occurrence_index: 1,
                    context_snippet: b.text.clone(),
                    source_part: b.source_part.clone(),
                }],
            });
        }
    }
}

// ============================================================================
// Layer 2: องค์ประกอบบังคับตามประเภทเอกสาร (Mandatory Checklist Engine)
// ============================================================================

fn check_layer2_mandatory_checklists(
    blocks: &[DocumentBlock],
    norm_texts: &[String],
    full_norm: &str,
    issues: &mut Vec<ConsistencyIssue>,
) {
    // ข้ามแบบฟอร์มเปล่าที่ยังไม่ได้กรอก (มีจุดไข่ปลา ....... เกิน 35% ของเอกสาร)
    // และข้ามรายงานสรุปประจำปี / SAR หลายสิบหน้า ซึ่งอาจแค่เอ่ยถึงชื่อแบบฟอร์มในเนื้อหาไม่ได้ยื่นเบิกจริง
    let dot_count = full_norm.chars().filter(|&c| c == '.' || c == '…').count();
    let total_chars = full_norm.chars().count().max(1);
    let is_blank_template = dot_count * 100 / total_chars > 35 && blocks.len() < 35;
    let is_annual_report = (full_norm.contains("รายงานการประเมินตนเอง")
        || full_norm.contains("SAR")
        || full_norm.contains("รายงานผลการดำเนินงานประจำปี"))
        && blocks.len() >= 80;
    if is_blank_template || is_annual_report {
        return;
    }

    // 2.1 หมวดไปราชการด้วยรถยนต์ส่วนตัว (แบบ 8708 / ขออนุมัติใช้รถยนต์ส่วนตัว — พ.ร.ฎ.เดินทางฯ พ.ศ. 2526)
    let uses_private_car = full_norm.contains("รถยนต์ส่วนตัว")
        || full_norm.contains("ยานพาหนะส่วนตัว")
        || full_norm.contains("รถยนต์ส่วนบุคคล");
    if uses_private_car {
        let mut missing = Vec::new();
        let has_plate = VEHICLE_PLATE_RE.is_match(full_norm)
            || full_norm.contains("ทะเบียน")
            || norm_texts.iter().any(|n| n.contains("4901") || n.contains("9811") || n.contains("8504"));
        if !has_plate {
            missing.push("หมายเลขทะเบียนรถยนต์ส่วนตัว");
        }
        if !full_norm.contains("กิโลเมตร") && !full_norm.contains("กม.") && !full_norm.contains("ระยะทาง") {
            missing.push("ระยะทางไป–กลับ (กิโลเมตร)");
        }
        if !missing.is_empty() {
            let anchor_block = blocks
                .iter()
                .zip(norm_texts.iter())
                .find(|(_, n)| n.contains("รถยนต์ส่วนตัว") || n.contains("ยานพาหนะส่วนตัว"))
                .map(|(b, _)| b)
                .unwrap_or(&blocks[0]);
            issues.push(ConsistencyIssue {
                id: String::new(),
                category: IssueCategory::MandatoryChecklist,
                badge_label: IssueCategory::MandatoryChecklist.badge_label().to_string(),
                severity: Severity::Warning,
                title: "บันทึกไปราชการรถยนต์ส่วนตัวขาดข้อมูลบังคับ".to_string(),
                message: format!(
                    "ตามระเบียบกระทรวงการคลังว่าด้วยการเบิกค่าใช้จ่ายในการเดินทางไปราชการ พ.ศ. 2550 (แบบ 8708) ไม่พบข้อมูล: {}",
                    missing.join(", ")
                ),
                expected: None,
                replace_target: None,
                similarity_score: None,
                occurrences: vec![block_head_occ(anchor_block, "ขอใช้รถยนต์ส่วนตัว")],
            });
        }
    }

    // 2.2 หมวดใบสำคัญรับเงิน (ระเบียบการเบิกเงินจากคลังฯ พ.ศ. 2562)
    if full_norm.contains("ใบสำคัญรับเงิน") {
        let mut missing = Vec::new();
        if !full_norm.contains("เลขประจำตัวประชาชน")
            && !full_norm.contains("บัตรประชาชน")
            && !THAI_ID_DASHED_RE.is_match(full_norm)
        {
            missing.push("เลขประจำตัวประชาชน 13 หลัก");
        }
        if !full_norm.contains("บ้านเลขที่") && !full_norm.contains("ที่อยู่") && !full_norm.contains("หมู่ที่") {
            missing.push("ที่อยู่ผู้รับเงิน");
        }
        if !full_norm.contains("ผู้รับเงิน") {
            missing.push("ช่องลงชื่อผู้รับเงิน");
        }
        if !full_norm.contains("ผู้จ่ายเงิน") {
            missing.push("ช่องลงชื่อผู้จ่ายเงิน");
        }
        if !missing.is_empty() {
            let anchor = find_block_containing(blocks, norm_texts, "ใบสำคัญรับเงิน");
            issues.push(ConsistencyIssue {
                id: String::new(),
                category: IssueCategory::MandatoryChecklist,
                badge_label: IssueCategory::MandatoryChecklist.badge_label().to_string(),
                severity: Severity::Warning,
                title: format!("ใบสำคัญรับเงินขาดองค์ประกอบบังคับ ({} รายการ)", missing.len()),
                message: format!(
                    "ตามระเบียบกระทรวงการคลังฯ พ.ศ. 2562 ใบสำคัญรับเงินควรระบุครบถ้วน — ไม่พบ: {}",
                    missing.join(", ")
                ),
                expected: None,
                replace_target: None,
                similarity_score: None,
                occurrences: vec![block_head_occ(anchor, "ใบสำคัญรับเงิน")],
            });
        }
    }

    // 2.3 หมวดสัญญายืมเงิน (แบบ 8500)
    if full_norm.contains("สัญญายืมเงิน") || full_norm.contains("แบบ 8500") {
        let mut missing = Vec::new();
        if !full_norm.contains("ครบกำหนด") && !full_norm.contains("ส่งใช้คืน") && !full_norm.contains("กำหนดชำระคืน") {
            missing.push("กำหนดวันส่งใช้คืนเงินยืม");
        }
        if !full_norm.contains("ผู้ยืม") {
            missing.push("ช่องลงชื่อผู้ยืม");
        }
        if !full_norm.contains("ผู้อนุมัติ") && !full_norm.contains("อนุมัติให้ยืม") {
            missing.push("ช่องลงชื่อผู้อนุมัติ");
        }
        if !missing.is_empty() {
            let anchor = find_block_containing(blocks, norm_texts, "สัญญายืมเงิน");
            issues.push(ConsistencyIssue {
                id: String::new(),
                category: IssueCategory::MandatoryChecklist,
                badge_label: IssueCategory::MandatoryChecklist.badge_label().to_string(),
                severity: Severity::Warning,
                title: "สัญญายืมเงิน (แบบ 8500) ขาดองค์ประกอบบังคับ".to_string(),
                message: format!(
                    "ตามระเบียบกระทรวงการคลังฯ พ.ศ. 2562 ไม่พบองค์ประกอบสำคัญ: {}",
                    missing.join(", ")
                ),
                expected: None,
                replace_target: None,
                similarity_score: None,
                occurrences: vec![block_head_occ(anchor, "สัญญายืมเงิน")],
            });
        }
    }

    // 2.4 หมวดจัดซื้อจัดจ้าง / พัสดุ (พ.ร.บ.จัดซื้อจัดจ้าง พ.ศ. 2560 & วงเงินเฉพาะเจาะจง ≤ 500,000 บาท)
    if full_norm.contains("วิธีเฉพาะเจาะจง") {
        for (b, norm) in blocks.iter().zip(norm_texts.iter()) {
            for caps in SPECIFIC_PROCUREMENT_AMOUNT_RE.captures_iter(norm) {
                let raw_amt: String = caps["amount"].chars().filter(|c| *c != ',').collect();
                if let Ok(baht) = raw_amt.parse::<u64>() {
                    if baht > 500_000 {
                        issues.push(ConsistencyIssue {
                            id: String::new(),
                            category: IssueCategory::MandatoryChecklist,
                            badge_label: IssueCategory::MandatoryChecklist.badge_label().to_string(),
                            severity: Severity::Error,
                            title: format!("วงเงินวิธีเฉพาะเจาะจงเกิน 500,000 บาท ({} บาท)", format_u64_commas(baht)),
                            message: "ตามกฎกระทรวงกำหนดวงเงินการจัดซื้อจัดจ้างฯ (พ.ร.บ.จัดซื้อจัดจ้าง พ.ศ. 2560) วิธีเฉพาะเจาะจงทั่วไปวงเงินไม่เกิน 500,000 บาท โปรดตรวจสอบข้อยกเว้นมาตรา 56(2) หรือเปลี่ยนเป็นวิธีประกวดราคาอิเล็กทรอนิกส์ (e-bidding)".to_string(),
                            expected: None,
                            replace_target: None,
                            similarity_score: None,
                            occurrences: vec![block_head_occ(b, &format!("{} บาท", format_u64_commas(baht)))],
                        });
                        break;
                    }
                }
            }
        }
    }

    if full_norm.contains("รายงานขอซื้อ") || full_norm.contains("รายงานขอจ้าง") {
        let mut missing = Vec::new();
        if !full_norm.contains("เหตุผลความจำเป็น") && !full_norm.contains("ความจำเป็น") {
            missing.push("เหตุผลความจำเป็น");
        }
        if !full_norm.contains("ราคากลาง") && !full_norm.contains("วงเงินงบประมาณ") && !full_norm.contains("วงเงินที่จะซื้อ") {
            missing.push("วงเงินงบประมาณ/ราคากลาง");
        }
        if !full_norm.contains("ตรวจรับพัสดุ") && !full_norm.contains("ผู้ตรวจรับ") {
            missing.push("คณะกรรมการ/ผู้ตรวจรับพัสดุ");
        }
        if !full_norm.contains("กำหนดเวลา") && !full_norm.contains("ส่งมอบ") && !full_norm.contains("ภายใน") {
            missing.push("กำหนดเวลาส่งมอบพัสดุ");
        }
        if !missing.is_empty() {
            let anchor = find_block_containing(blocks, norm_texts, "รายงานขอ");
            issues.push(ConsistencyIssue {
                id: String::new(),
                category: IssueCategory::MandatoryChecklist,
                badge_label: IssueCategory::MandatoryChecklist.badge_label().to_string(),
                severity: Severity::Warning,
                title: format!("รายงานขอซื้อ/ขอจ้างขาดหัวข้อตามระเบียบพัสดุ ({} ข้อ)", missing.len()),
                message: format!(
                    "ตามระเบียบกระทรวงการคลังว่าด้วยการจัดซื้อจัดจ้างฯ พ.ศ. 2560 ข้อ 22 ไม่พบ: {}",
                    missing.join(", ")
                ),
                expected: None,
                replace_target: None,
                similarity_score: None,
                occurrences: vec![block_head_occ(anchor, "รายงานขอซื้อ/ขอจ้าง")],
            });
        }
    }

    // 2.5 หมวดโครงการ สกร. (แบบ กผ-04 / เสนอโครงการ)
    let is_project_proposal = full_norm.contains("แบบ กผ-04")
        || (full_norm.contains("หลักการและเหตุผล") && full_norm.contains("ชื่อโครงการ"));
    if is_project_proposal {
        let mut missing = Vec::new();
        if !full_norm.contains("วัตถุประสงค์") {
            missing.push("วัตถุประสงค์");
        }
        if !full_norm.contains("กลุ่มเป้าหมาย") && !full_norm.contains("เป้าหมาย") {
            missing.push("กลุ่มเป้าหมาย");
        }
        if !full_norm.contains("ระยะเวลา") && !full_norm.contains("สถานที่") {
            missing.push("ระยะเวลาและสถานที่ดำเนินการ");
        }
        if !full_norm.contains("งบประมาณ") {
            missing.push("งบประมาณ");
        }
        if !full_norm.contains("ตัวชี้วัด") && !full_norm.contains("ผลที่คาดว่าจะได้รับ") {
            missing.push("ตัวชี้วัด / ผลที่คาดว่าจะได้รับ");
        }
        if !missing.is_empty() {
            let anchor = find_block_containing(blocks, norm_texts, "โครงการ");
            issues.push(ConsistencyIssue {
                id: String::new(),
                category: IssueCategory::MandatoryChecklist,
                badge_label: IssueCategory::MandatoryChecklist.badge_label().to_string(),
                severity: Severity::Warning,
                title: format!("เอกสารโครงการขาดหัวข้อบังคับ ({} หัวข้อ)", missing.len()),
                message: format!(
                    "ตามคู่มือจัดทำโครงการ สกร. (แบบ กผ-04) ไม่พบหัวข้อสำคัญ: {}",
                    missing.join(", ")
                ),
                expected: None,
                replace_target: None,
                similarity_score: None,
                occurrences: vec![block_head_occ(anchor, "โครงการ")],
            });
        }
    }
}

// ============================================================================
// Layer 3: คณิตศาสตร์และอัตราราชการ (100% Deterministic Pure Rust Math!)
// ============================================================================

fn check_layer3_multiplication_equations(
    blocks: &[DocumentBlock],
    norm_texts: &[String],
    issues: &mut Vec<ConsistencyIssue>,
) {
    for (b, norm_raw) in blocks.iter().zip(norm_texts.iter()) {
        // ลบจุดไข่ปลาแบบฟอร์ม (`.........`) เพื่อให้จับสมการในแบบฟอร์มราชการได้ครบทุกบรรทัด
        let clean = strip_form_dots(norm_raw);
        let mut matched_spans: Vec<(usize, usize)> = Vec::new();

        // 3.1 สมการคูณ 3 ตัว เช่น "138 กิโลเมตร x 4 บาท x 2 คัน รวม 1,104 บาท"
        for caps in MUL3_EQ_RE.captures_iter(&clean) {
            let m = caps.get(0).unwrap();
            let (Some(a), Some(bv), Some(c), Some(declared)) = (
                parse_scaled_100(&caps["a"]),
                parse_scaled_100(&caps["b"]),
                parse_scaled_100(&caps["c"]),
                parse_scaled_100(&caps["total"]),
            ) else {
                continue;
            };
            let expected_100 = (a * bv * c + 5_000) / 10_000;
            matched_spans.push((m.start(), m.end()));

            if expected_100 != declared && expected_100 > 0 {
                let exp_fmt = format_scaled_100(expected_100);
                let dec_fmt = format_scaled_100(declared);
                let baht_txt = if expected_100 <= u64::MAX as u128 {
                    format!(" ({})", satang_to_thai_baht_text(expected_100 as u64))
                } else {
                    String::new()
                };
                let tot_raw = caps.name("total").unwrap().as_str();
                let orig_tot = find_original_number_slice(&b.text, tot_raw);
                let exp_styled = style_digits_like(&exp_fmt, &orig_tot);
                issues.push(ConsistencyIssue {
                    id: String::new(),
                    category: IssueCategory::MathAndRates,
                    badge_label: IssueCategory::MathAndRates.badge_label().to_string(),
                    severity: Severity::Error,
                    title: format!("ผลคูณไม่ถูกต้อง ({} × {} × {} ≠ {dec_fmt})", &caps["a"], &caps["b"], &caps["c"]),
                    message: format!(
                        "คำนวณจริงได้ {exp_fmt} บาท{baht_txt} แต่เอกสารระบุ {dec_fmt}"
                    ),
                    expected: Some(exp_styled),
                    replace_target: Some(orig_tot.clone()),
                    similarity_score: None,
                    occurrences: vec![IssueOccurrence {
                        block_index: b.index,
                        section_type: b.section_type,
                        matched_value: dec_fmt,
                        original_text: orig_tot,
                        occurrence_index: 1,
                        context_snippet: snippet_around_safe(&b.text, 0, b.text.len().min(78), 24),
                        source_part: b.source_part.clone(),
                    }],
                });
            }
        }

        // 3.2 สมการคูณ 2 ตัว เช่น "50 คน × 35 บาท = 1,750 บาท" หรือ "46 กม. x 4 บาท เป็นเงิน 184 บาท"
        for caps in MUL2_EQ_RE.captures_iter(&clean) {
            let m = caps.get(0).unwrap();
            if matched_spans.iter().any(|&(s, e)| m.start() < e && m.end() > s) {
                continue;
            }
            let (Some(a), Some(bv), Some(declared)) = (
                parse_scaled_100(&caps["a"]),
                parse_scaled_100(&caps["b"]),
                parse_scaled_100(&caps["total"]),
            ) else {
                continue;
            };
            let expected_100 = (a * bv + 50) / 100;
            matched_spans.push((m.start(), m.end()));
            if expected_100 != declared && expected_100 > 0 {
                let exp_fmt = format_scaled_100(expected_100);
                let dec_fmt = format_scaled_100(declared);
                let baht_txt = if expected_100 <= u64::MAX as u128 {
                    format!(" ({})", satang_to_thai_baht_text(expected_100 as u64))
                } else {
                    String::new()
                };
                let tot_raw = caps.name("total").unwrap().as_str();
                let orig_tot = find_original_number_slice(&b.text, tot_raw);
                let exp_styled = style_digits_like(&exp_fmt, &orig_tot);
                issues.push(ConsistencyIssue {
                    id: String::new(),
                    category: IssueCategory::MathAndRates,
                    badge_label: IssueCategory::MathAndRates.badge_label().to_string(),
                    severity: Severity::Error,
                    title: format!("ผลคูณไม่ถูกต้อง ({} × {} ≠ {dec_fmt})", &caps["a"], &caps["b"]),
                    message: format!(
                        "คำนวณจริงได้ {exp_fmt} บาท{baht_txt} แต่เอกสารระบุ {dec_fmt}"
                    ),
                    expected: Some(exp_styled),
                    replace_target: Some(orig_tot.clone()),
                    similarity_score: None,
                    occurrences: vec![IssueOccurrence {
                        block_index: b.index,
                        section_type: b.section_type,
                        matched_value: dec_fmt,
                        original_text: orig_tot,
                        occurrence_index: 1,
                        context_snippet: snippet_around_safe(&b.text, 0, b.text.len().min(78), 24),
                        source_part: b.source_part.clone(),
                    }],
                });
            }
        }

        // 3.3 สมการอัตราภาษาไทยธรรมชาติ (ไม่มีเครื่องหมาย ×) เช่น
        // "( ไป-กลับ 46 กิโลเมตร กิโลเมตรละ 4 บาท ) เป็นเงิน | 184"
        // "รวมค่าเบี้ยเลี้ยงเดินทาง 2 วัน วันละ 240 บาท รวมเป็นเงิน 480 บาท"
        for caps in THAI_RATE_EQ_RE.captures_iter(&clean) {
            let m = caps.get(0).unwrap();
            if matched_spans.iter().any(|&(s, e)| m.start() < e && m.end() > s) {
                continue;
            }
            let (Some(a), Some(bv), Some(declared)) = (
                parse_scaled_100(&caps["a"]),
                parse_scaled_100(&caps["b"]),
                parse_scaled_100(&caps["total"]),
            ) else {
                continue;
            };
            let expected_100 = (a * bv + 50) / 100;
            if expected_100 != declared && expected_100 > 0 {
                let unit = &caps["unit"];
                let exp_fmt = format_scaled_100(expected_100);
                let dec_fmt = format_scaled_100(declared);
                let baht_txt = if expected_100 <= u64::MAX as u128 {
                    format!(" ({})", satang_to_thai_baht_text(expected_100 as u64))
                } else {
                    String::new()
                };
                let tot_raw = caps.name("total").unwrap().as_str();
                let orig_tot = find_original_number_slice(&b.text, tot_raw);
                let exp_styled = style_digits_like(&exp_fmt, &orig_tot);
                issues.push(ConsistencyIssue {
                    id: String::new(),
                    category: IssueCategory::MathAndRates,
                    badge_label: IssueCategory::MathAndRates.badge_label().to_string(),
                    severity: Severity::Error,
                    title: format!(
                        "คำนวณเงินไม่ถูกต้อง ({} {unit} × {} บาท ≠ {dec_fmt})",
                        &caps["a"], &caps["b"]
                    ),
                    message: format!(
                        "คำนวณจาก {} {unit} × {} บาท ได้ {exp_fmt} บาท{baht_txt} แต่เอกสารระบุ {dec_fmt}",
                        &caps["a"], &caps["b"]
                    ),
                    expected: Some(exp_styled),
                    replace_target: Some(orig_tot.clone()),
                    similarity_score: None,
                    occurrences: vec![IssueOccurrence {
                        block_index: b.index,
                        section_type: b.section_type,
                        matched_value: dec_fmt,
                        original_text: orig_tot,
                        occurrence_index: 1,
                        context_snippet: snippet_around_safe(&b.text, 0, b.text.len().min(86), 24),
                        source_part: b.source_part.clone(),
                    }],
                });
            }
        }
    }
}

/// ตรวจความถูกต้องเชิงลึกของเอกสารเบิกค่าเดินทางไปราชการ (แบบ 8708 + ใบรับรองแทนใบเสร็จรับเงิน + แบบโอนเงิน KTB)
///
/// ครอบคลุม 6 ประเด็นที่ผิดพลาดบ่อยมากในเอกสารราชการจริง:
/// 1. วันออกจากสำนักงาน vs วันกลับถึงสำนักงาน vs วันที่ในใบรับรองแทนใบเสร็จรับเงิน (จับกรณีลืมแก้วันกลับเป็นวันถัดไป!)
/// 2. ช่วงเวลาไป-กลับ (ชั่วโมงเดินทาง) เทียบกับจำนวนวันค่าเบี้ยเลี้ยงเดินทางตามระเบียบฯ 2550
/// 3. วันออก/วันกลับ หลุดออกนอกช่วงวันที่อนุมัติไปราชการหลักในเอกสาร (เช่น อนุมัติ 22 มิ.ย. แต่มียอดวันที่ 23 มิ.ย.)
/// 4. จำนวนวัน "รวมเวลาไปราชการ ครั้งนี้ N วัน" เทียบกับช่วงวันที่ `ระหว่างวันที่ d1-d2`
/// 5. วันที่หนังสืออนุมัติไปราชการ (`ตามหนังสือ...ลงวันที่`) อยู่หลังวันเริ่มเดินทาง
/// 6. ยอดรวมใบรับรองแทนใบเสร็จรับเงินทุกใบเทียบกับยอดขอเบิกหลัก + เดือนในแบบฟอร์ม KTB ลืมแก้จากเดือนเก่า
fn check_layer3_travel_and_reimbursement_audit(
    blocks: &[DocumentBlock],
    norm_texts: &[String],
    issues: &mut Vec<ConsistencyIssue>,
) {
    let clean_texts: Vec<String> = norm_texts.iter().map(|s| strip_form_dots(s)).collect();

    // 1) สกัดช่วงวันที่ไปราชการหลักของเอกสาร เช่น "ระหว่างวันที่ 22-24 มิถุนายน 2569" หรือ "ในวันที่ 22 มิถุนายน 2569"
    let mut main_trip_range: Option<(i64, i64, String, u16, u8)> = None; // (start_jd, end_jd, label, year, month)
    let mut primary_doc_month_year: Option<(u16, u8, &'static str)> = None;

    for (idx, clean) in clean_texts.iter().enumerate() {
        if main_trip_range.is_none() {
            if let Some(caps) = TRIP_RANGE_SAME_MONTH_RE.captures(clean) {
                if let (Ok(d1), Ok(d2), Some((m, m_name)), Ok(y)) = (
                    caps["d1"].parse::<u8>(),
                    caps["d2"].parse::<u8>(),
                    parse_month_num(&caps["month"]),
                    caps["year"].parse::<u16>(),
                ) {
                    if let (Some(jd1), Some(jd2)) = (be_date_to_jdn(y, m, d1), be_date_to_jdn(y, m, d2)) {
                        if jd2 >= jd1 {
                            main_trip_range = Some((
                                jd1,
                                jd2,
                                format!("{d1}–{d2} {m_name} {y}"),
                                y,
                                m,
                            ));
                            primary_doc_month_year = Some((y, m, m_name));
                        }
                    }
                }
            } else if idx < 50 {
                if let Some(caps) = TRIP_SINGLE_DAY_RE.captures(clean) {
                    if let (Ok(d), Some((m, m_name)), Ok(y)) = (
                        caps["d"].parse::<u8>(),
                        parse_month_num(&caps["month"]),
                        caps["year"].parse::<u16>(),
                    ) {
                        if let Some(jd) = be_date_to_jdn(y, m, d) {
                            main_trip_range = Some((jd, jd, format!("{d} {m_name} {y}"), y, m));
                            primary_doc_month_year = Some((y, m, m_name));
                        }
                    }
                }
            }
        }

        // ตรวจ "รวมเวลาไปราชการ ครั้งนี้ N วัน" เทียบกับช่วงวันที่ในบรรทัดเดียวกันหรือช่วงหลัก
        if let Some(dcaps) = TRIP_DECLARED_DAYS_RE.captures(clean) {
            if let Ok(declared_days) = dcaps["days"].parse::<i64>() {
                let range_days = TRIP_RANGE_SAME_MONTH_RE
                    .captures(clean)
                    .and_then(|rc| {
                        let d1 = rc["d1"].parse::<i64>().ok()?;
                        let d2 = rc["d2"].parse::<i64>().ok()?;
                        if d2 >= d1 {
                            Some((d2 - d1 + 1, format!("{d1}–{d2} {}", &rc["month"])))
                        } else {
                            None
                        }
                    })
                    .or_else(|| {
                        main_trip_range
                            .as_ref()
                            .map(|(s, e, lbl, _, _)| (e - s + 1, lbl.clone()))
                    });

                if let Some((expected_days, range_lbl)) = range_days {
                    if declared_days != expected_days && expected_days > 0 {
                        let orig_d = find_original_number_slice(&blocks[idx].text, &dcaps["days"]);
                        let exp_str = style_digits_like(&expected_days.to_string(), &orig_d);
                        issues.push(ConsistencyIssue {
                            id: String::new(),
                            category: IssueCategory::Date,
                            badge_label: IssueCategory::Date.badge_label().to_string(),
                            severity: Severity::Error,
                            title: format!(
                                "จำนวนวันไปราชการไม่ตรงกับช่วงวันที่ ({declared_days} วัน ≠ {expected_days} วัน)"
                            ),
                            message: format!(
                                "ช่วงวันที่ {range_lbl} นับได้ {expected_days} วัน แต่เอกสารระบุ \"รวมเวลาไปราชการ {declared_days} วัน\""
                            ),
                            expected: Some(exp_str),
                            replace_target: Some(orig_d.clone()),
                            similarity_score: None,
                            occurrences: vec![IssueOccurrence {
                                block_index: blocks[idx].index,
                                section_type: blocks[idx].section_type,
                                matched_value: format!("{declared_days} วัน"),
                                original_text: orig_d,
                                occurrence_index: 1,
                                context_snippet: snippet_around_safe(&blocks[idx].text, 0, blocks[idx].text.len().min(86), 24),
                                source_part: blocks[idx].source_part.clone(),
                            }],
                        });
                    }
                }
            }
        }

        // ตรวจหนังสืออนุมัติไปราชการ: วันที่หนังสืออนุมัติต้องไม่มาหลังวันเริ่มเดินทาง
        if let Some((trip_start_jd, _, ref trip_lbl, _, _)) = main_trip_range {
            if clean.contains("อนุมัติให้") && clean.contains("เดินทางไปราชการ") {
                if let Some(acaps) = APPROVAL_LETTER_DATE_RE.captures(clean) {
                    if let (Ok(d), Some((m, m_name)), Ok(y)) = (
                        acaps["day"].parse::<u8>(),
                        parse_month_num(&acaps["month"]),
                        acaps["year"].parse::<u16>(),
                    ) {
                        if let Some(ref_jd) = be_date_to_jdn(y, m, d) {
                            if ref_jd > trip_start_jd {
                                let orig_dt = find_original_date_slice(
                                    &blocks[idx].text,
                                    d,
                                    &acaps["month"],
                                    y,
                                );
                                issues.push(ConsistencyIssue {
                                    id: String::new(),
                                    category: IssueCategory::Date,
                                    badge_label: IssueCategory::Date.badge_label().to_string(),
                                    severity: Severity::Error,
                                    title: format!(
                                        "วันที่หนังสืออนุมัติ ({d} {m_name} {y}) อยู่หลังวันเริ่มเดินทาง"
                                    ),
                                    message: format!(
                                        "เอกสารอ้างหนังสืออนุมัติลงวันที่ {d} {m_name} {y} แต่กำหนดเดินทางคือ {trip_lbl} — วันอนุมัติควรอยู่ก่อนวันเดินทาง"
                                    ),
                                    expected: None,
                                    replace_target: None,
                                    similarity_score: None,
                                    occurrences: vec![IssueOccurrence {
                                        block_index: blocks[idx].index,
                                        section_type: blocks[idx].section_type,
                                        matched_value: format!("{d} {m_name} {y}"),
                                        original_text: orig_dt,
                                        occurrence_index: 1,
                                        context_snippet: snippet_around_safe(&blocks[idx].text, 0, blocks[idx].text.len().min(86), 24),
                                        source_part: blocks[idx].source_part.clone(),
                                    }],
                                });
                            }
                        }
                    }
                }
            }
        }
    }

    // 2) ตรวจคู่ "ออกจากสำนักงาน/บ้านพัก วันที่ ..." กับ "กลับถึงสำนักงาน/บ้านพัก วันที่ ..."
    //    และเทียบกับช่องเบี้ยเลี้ยง + ตารางใบรับรองแทนใบเสร็จรับเงินด้านล่าง + ช่วงวันไปราชการหลัก!
    for i in 0..blocks.len() {
        let dep_clean = &clean_texts[i];
        if !dep_clean.contains("ออกจาก") || dep_clean.contains("กลับถึง") {
            continue;
        }
        let Some((y1, m1, d1, m1_name, m1_raw)) = extract_first_date(dep_clean) else {
            continue;
        };
        let Some(jd1) = be_date_to_jdn(y1, m1, d1) else {
            continue;
        };
        let dep_mins = extract_time_minutes(dep_clean);

        // หาบรรทัด "กลับถึง..." ภายใน 1..=4 บล็อกถัดไป
        let mut ret_found: Option<(usize, u16, u8, u8, &'static str, String, i64, Option<i64>)> = None;
        for j in (i + 1)..=(i + 4).min(blocks.len().saturating_sub(1)) {
            let rc = &clean_texts[j];
            if rc.contains("ออกจาก") {
                break;
            }
            if rc.contains("กลับถึง") {
                if let Some((y2, m2, d2, m2_name, m2_raw)) = extract_first_date(rc) {
                    if let Some(jd2) = be_date_to_jdn(y2, m2, d2) {
                        ret_found = Some((j, y2, m2, d2, m2_name, m2_raw, jd2, extract_time_minutes(rc)));
                    }
                }
                break;
            }
        }

        let Some((ret_idx, y2, _m2, d2, m2_name, m2_raw, jd2, ret_mins)) = ret_found else {
            continue;
        };

        let day_diff = jd2 - jd1;
        let dep_label = format!("{d1} {m1_name} {y1}");
        let ret_label = format!("{d2} {m2_name} {y2}");
        let orig_dep_dt = find_original_date_slice(&blocks[i].text, d1, &m1_raw, y1);
        let orig_ret_dt = find_original_date_slice(&blocks[ret_idx].text, d2, &m2_raw, y2);

        // หาบรรทัด "รวมค่าเบี้ยเลี้ยงเดินทาง" และตาราง "ใบรับรองแทนใบเสร็จรับเงิน" ด้านล่างชุดนี้
        let mut per_diem_info: Option<(usize, Option<f64>)> = None;
        let mut receipt_dates: Vec<(usize, i64, String, String)> = Vec::new(); // (block_idx, jd, label, orig_date)
        let mut receipt_has_roundtrip = false;

        let scan_end = (ret_idx + 14).min(blocks.len());
        for k in (ret_idx + 1)..scan_end {
            let kc = &clean_texts[k];
            if kc.contains("ออกจาก") || kc.contains("ชื่อ-สกุล") {
                break;
            }
            if per_diem_info.is_none() {
                if let Some(pcaps) = PER_DIEM_DAYS_RE.captures(kc) {
                    let raw_d = &pcaps["days"];
                    let parsed_d = if raw_d == "-" {
                        None
                    } else {
                        raw_d.parse::<f64>().ok()
                    };
                    per_diem_info = Some((k, parsed_d));
                }
            }
            if blocks[k].section_type == SectionType::Table
                && !kc.contains("วัน เดือน ปี")
                && !kc.contains("รวมเงินทั้งสิ้น")
            {
                if kc.contains("ไป-กลับ") || kc.contains("ไปกลับ") {
                    receipt_has_roundtrip = true;
                }
                if let Some((yr, mr, dr, mr_name, mr_raw)) = extract_first_date(kc) {
                    if let Some(jdr) = be_date_to_jdn(yr, mr, dr) {
                        let orig_r = find_original_date_slice(&blocks[k].text, dr, &mr_raw, yr);
                        receipt_dates.push((k, jdr, format!("{dr} {mr_name} {yr}"), orig_r));
                    }
                }
            }
        }

        // 2a. วัน/เวลากลับมาก่อนวัน/เวลาออก
        let elapsed_mins = match (dep_mins, ret_mins) {
            (Some(t1), Some(t2)) => Some(day_diff * 1440 + (t2 - t1)),
            _ => None,
        };
        if day_diff < 0 || (day_diff == 0 && elapsed_mins.map(|e| e <= 0).unwrap_or(false)) {
            issues.push(ConsistencyIssue {
                id: String::new(),
                category: IssueCategory::Date,
                badge_label: IssueCategory::Date.badge_label().to_string(),
                severity: Severity::Error,
                title: format!("วัน/เวลากลับมาก่อนวัน/เวลาออกเดินทาง ({dep_label} → {ret_label})"),
                message: format!(
                    "ออกจากสำนักงาน {dep_label} แต่กลับถึงสำนักงาน {ret_label} — ลำดับวันเวลาขัดแย้งกัน"
                ),
                expected: Some(style_digits_like(&dep_label, &orig_ret_dt)),
                replace_target: Some(orig_ret_dt.clone()),
                similarity_score: None,
                occurrences: vec![
                    make_exact_occ(&blocks[i], &dep_label, &orig_dep_dt),
                    make_exact_occ(&blocks[ret_idx], &ret_label, &orig_ret_dt),
                ],
            });
            continue;
        }

        // 2b. วันออก ≠ วันกลับ (ข้ามวัน) แต่ใบรับรองด้านล่างระบุวันเดียว / ไป-กลับวันเดียว (เคสจากภาพของผู้ใช้!)
        let mut flagged_dep_ret_mismatch = false;
        if day_diff > 0 {
            let distinct_receipt_jds: BTreeSet<i64> = receipt_dates.iter().map(|r| r.1).collect();
            let receipt_only_covers_one_day = distinct_receipt_jds.len() == 1
                && (distinct_receipt_jds.contains(&jd1) || distinct_receipt_jds.contains(&jd2));
            let hours_note = elapsed_mins
                .map(|m| format!(" (รวม {:.1} ชม.)", m as f64 / 60.0))
                .unwrap_or_default();

            if receipt_only_covers_one_day {
                let (r_idx, r_jd, r_lbl, r_orig) = &receipt_dates[0];
                let expected_target_label = r_lbl.clone();
                let (wrong_block_idx, wrong_lbl, wrong_orig) = if *r_jd == jd1 {
                    (ret_idx, &ret_label, &orig_ret_dt)
                } else {
                    (i, &dep_label, &orig_dep_dt)
                };
                let exp_styled = style_digits_like(&expected_target_label, wrong_orig);
                let per_diem_note = match per_diem_info {
                    Some((_, None)) => " และช่องเบี้ยเลี้ยงระบุ '-' วัน",
                    _ => "",
                };
                let rt_note = if receipt_has_roundtrip {
                    "เบิกไป-กลับเฉพาะวันที่ "
                } else {
                    "ระบุเฉพาะวันที่ "
                };

                issues.push(ConsistencyIssue {
                    id: String::new(),
                    category: IssueCategory::Date,
                    badge_label: IssueCategory::Date.badge_label().to_string(),
                    severity: Severity::Error,
                    title: format!("วันไป–กลับไม่ตรงกัน (ออก {dep_label} · กลับ {ret_label})"),
                    message: format!(
                        "ระบุวันออกเดินทาง {dep_label} แต่วันกลับคือ {ret_label}{hours_note} ขัดกับใบรับรองแทนใบเสร็จรับเงินด้านล่างที่{rt_note}{r_lbl}{per_diem_note} — โปรดตรวจสอบว่าพิมพ์วันที่ผิด ({wrong_lbl} ควรเป็น {expected_target_label})"
                    ),
                    expected: Some(exp_styled),
                    replace_target: Some(wrong_orig.clone()),
                    similarity_score: None,
                    occurrences: vec![
                        make_exact_occ(&blocks[wrong_block_idx], wrong_lbl, wrong_orig),
                        make_exact_occ(&blocks[if wrong_block_idx == ret_idx { i } else { ret_idx }], if wrong_block_idx == ret_idx { &dep_label } else { &ret_label }, if wrong_block_idx == ret_idx { &orig_dep_dt } else { &orig_ret_dt }),
                        make_exact_occ(&blocks[*r_idx], &format!("ใบรับรอง: {r_lbl}"), r_orig),
                    ],
                });
                flagged_dep_ret_mismatch = true;
            } else if matches!(per_diem_info, Some((_, None))) {
                // แม้ไม่มีตารางใบรับรองระบุวันเดียว แต่เดินทางข้ามวัน (>1 วัน) โดยช่องเบี้ยเลี้ยงใส่ '-'
                let exp_styled = style_digits_like(&dep_label, &orig_ret_dt);
                issues.push(ConsistencyIssue {
                    id: String::new(),
                    category: IssueCategory::Date,
                    badge_label: IssueCategory::Date.badge_label().to_string(),
                    severity: Severity::Error,
                    title: format!("วันออก–วันกลับต่างวันกันแต่เบี้ยเลี้ยงเป็น '-' ({dep_label} – {ret_label})"),
                    message: format!(
                        "ออกจากสำนักงาน {dep_label} และกลับถึงสำนักงาน {ret_label}{hours_note} (ข้ามวัน) แต่ช่องค่าเบี้ยเลี้ยงเดินทางระบุ '-' วัน — หากเป็นการไป-กลับวันเดียว โปรดแก้วันกลับเป็น {dep_label}"
                    ),
                    expected: Some(exp_styled),
                    replace_target: Some(orig_ret_dt.clone()),
                    similarity_score: None,
                    occurrences: vec![
                        make_exact_occ(&blocks[ret_idx], &ret_label, &orig_ret_dt),
                        make_exact_occ(&blocks[i], &dep_label, &orig_dep_dt),
                    ],
                });
                flagged_dep_ret_mismatch = true;
            }
        } else {
            // day_diff == 0 (ไป-กลับวันเดียวกัน) -> ตรวจว่าใบรับรองด้านล่างตรงกับวันนี้หรือไม่!
            for (r_idx, r_jd, r_lbl, r_orig) in &receipt_dates {
                if *r_jd != jd1 {
                    let exp_styled = style_digits_like(&dep_label, r_orig);
                    issues.push(ConsistencyIssue {
                        id: String::new(),
                        category: IssueCategory::Date,
                        badge_label: IssueCategory::Date.badge_label().to_string(),
                        severity: Severity::Error,
                        title: format!("วันที่ในใบรับรอง ({r_lbl}) ไม่ตรงกับวันไป–กลับ ({dep_label})"),
                        message: format!(
                            "ส่วนบนระบุเดินทางไป-กลับวันที่ {dep_label} แต่ตารางใบรับรองแทนใบเสร็จรับเงินระบุวันที่ {r_lbl}"
                        ),
                        expected: Some(exp_styled),
                        replace_target: Some(r_orig.clone()),
                        similarity_score: None,
                        occurrences: vec![
                            make_exact_occ(&blocks[*r_idx], r_lbl, r_orig),
                            make_exact_occ(&blocks[i], &dep_label, &orig_dep_dt),
                        ],
                    });
                }
            }
        }

        // 2c. ตรวจจำนวนวันค่าเบี้ยเลี้ยงเทียบกับชั่วโมงเดินทางจริง (ระเบียบกระทรวงการคลัง 2550)
        if let (Some((pd_idx, Some(claimed_days))), Some(mins)) = (per_diem_info, elapsed_mins) {
            let statutory_days = compute_thai_gov_per_diem_days(day_diff, mins);
            if (claimed_days - statutory_days).abs() > 0.01 {
                let hrs = mins as f64 / 60.0;
                issues.push(ConsistencyIssue {
                    id: String::new(),
                    category: IssueCategory::MathAndRates,
                    badge_label: IssueCategory::MathAndRates.badge_label().to_string(),
                    severity: Severity::Warning,
                    title: format!("จำนวนวันเบี้ยเลี้ยง ({claimed_days} วัน) ไม่ตรงกับชั่วโมงเดินทาง ({hrs:.1} ชม.)"),
                    message: format!(
                        "ช่วงเวลาเดินทาง {dep_label} ถึง {ret_label} ({hrs:.1} ชม.) ตามระเบียบกระทรวงการคลังฯ พ.ศ. 2550 คิดเบี้ยเลี้ยงได้ {statutory_days} วัน แต่เอกสารระบุ {claimed_days} วัน"
                    ),
                    expected: Some(format!("{statutory_days}")),
                    replace_target: None,
                    similarity_score: None,
                    occurrences: vec![block_head_occ(&blocks[pd_idx], &format!("{claimed_days} วัน"))],
                });
            }
        }

        // 2d. ตรวจว่าวันออก/วันกลับหลุดออกนอกช่วงวันที่โครงการหลักในเอกสารหรือไม่
        if !flagged_dep_ret_mismatch {
            if let Some((trip_start, trip_end, ref trip_lbl, _, _)) = main_trip_range {
                if jd1 < trip_start || jd1 > trip_end {
                    issues.push(ConsistencyIssue {
                        id: String::new(),
                        category: IssueCategory::Date,
                        badge_label: IssueCategory::Date.badge_label().to_string(),
                        severity: Severity::Error,
                        title: format!("วันออกเดินทาง ({dep_label}) อยู่นอกช่วงที่อนุมัติ ({trip_lbl})"),
                        message: format!(
                            "เอกสารหลักระบุเดินทางช่วง {trip_lbl} แต่บรรทัดออกจากสำนักงานระบุ {dep_label}"
                        ),
                        expected: None,
                        replace_target: None,
                        similarity_score: None,
                        occurrences: vec![make_exact_occ(&blocks[i], &dep_label, &orig_dep_dt)],
                    });
                }
                if jd2 < trip_start || jd2 > trip_end {
                    issues.push(ConsistencyIssue {
                        id: String::new(),
                        category: IssueCategory::Date,
                        badge_label: IssueCategory::Date.badge_label().to_string(),
                        severity: Severity::Error,
                        title: format!("วันกลับถึงสำนักงาน ({ret_label}) อยู่นอกช่วงที่อนุมัติ ({trip_lbl})"),
                        message: format!(
                            "เอกสารหลักระบุเดินทางช่วง {trip_lbl} แต่บรรทัดกลับถึงสำนักงานระบุ {ret_label}"
                        ),
                        expected: None,
                        replace_target: None,
                        similarity_score: None,
                        occurrences: vec![make_exact_occ(&blocks[ret_idx], &ret_label, &orig_ret_dt)],
                    });
                }
            }
        }
    }

    // 3) ตรวจยอดรวมใบรับรองแทนใบเสร็จรับเงินทุกใบในเอกสาร เทียบกับยอดขอเบิกหลัก!
    let mut receipt_totals: Vec<(usize, u64)> = Vec::new();
    let mut in_receipt = false;
    for (idx, clean) in clean_texts.iter().enumerate() {
        if clean.contains("ใบรับรองแทนใบเสร็จรับเงิน") {
            in_receipt = true;
            continue;
        }
        if in_receipt {
            if clean.contains("หลักฐานการจ่ายเงิน") || clean.contains("แบบแจ้งข้อมูลการรับเงินโอน") {
                in_receipt = false;
                continue;
            }
            if blocks[idx].section_type == SectionType::Table
                && (clean.contains("รวมเงินทั้งสิ้น") || clean.contains("รวมทั้งสิ้น"))
            {
                if let Some(caps) = RECEIPT_TOTAL_ROW_RE.captures(clean) {
                    if let Some(sat) = parse_baht_satang_u64(&caps["amount"], caps.name("satang").map(|m| m.as_str())) {
                        receipt_totals.push((idx, sat));
                        in_receipt = false;
                    }
                }
            }
        }
    }

    if !receipt_totals.is_empty() {
        // หายอดขอเบิกหลักจากหนังสือปะหน้า / บันทึกขอเบิก / แบบ 8708 (ช่วงต้นเอกสารก่อนใบรับรองใบแรก)
        let first_receipt_idx = receipt_totals[0].0;
        let mut main_grand_total: Option<(usize, u64)> = None;
        for idx in 0..first_receipt_idx {
            let clean = &clean_texts[idx];
            if clean.contains("รวมเป็นเงินทั้งสิ้น")
                || clean.contains("รวมทั้งสิ้น")
                || clean.contains("ขออนุมัติเบิกเงินจำนวน")
            {
                if let Some(caps) = CROSS_BUDGET_RE.captures(clean) {
                    if let Some(sat) = parse_baht_satang_u64(&caps["amount"], caps.name("satang").map(|m| m.as_str())) {
                        if sat > 0 {
                            main_grand_total = Some((idx, sat));
                            break;
                        }
                    }
                }
            }
        }

        if let Some((grand_idx, grand_sat)) = main_grand_total {
            let sum_receipts: u64 = receipt_totals.iter().map(|(_, s)| *s).sum();
            if sum_receipts != grand_sat {
                let sum_fmt = format_scaled_100(sum_receipts as u128);
                let grand_fmt = format_scaled_100(grand_sat as u128);
                let count = receipt_totals.len();
                let mut occs = vec![block_head_occ(&blocks[grand_idx], &format!("ยอดขอเบิกหลัก: {grand_fmt} บาท"))];
                if let Some((r0, _)) = receipt_totals.first() {
                    occs.push(block_head_occ(&blocks[*r0], &format!("รวมใบรับรอง {count} ใบ = {sum_fmt} บาท")));
                }
                issues.push(ConsistencyIssue {
                    id: String::new(),
                    category: IssueCategory::MathAndRates,
                    badge_label: IssueCategory::MathAndRates.badge_label().to_string(),
                    severity: Severity::Error,
                    title: format!("ผลรวมใบรับรองแทนใบเสร็จฯ ({sum_fmt} บาท) ไม่ตรงกับยอดขอเบิกหลัก ({grand_fmt} บาท)"),
                    message: format!(
                        "รวมยอดจากใบรับรองแทนใบเสร็จรับเงินทั้งหมด {count} ใบได้ {sum_fmt} บาท แต่หนังสือขอเบิก/แบบ 8708 ระบุยอดรวม {grand_fmt} บาท"
                    ),
                    expected: Some(format!("{sum_fmt} บาท")),
                    replace_target: None,
                    similarity_score: None,
                    occurrences: occs,
                });
            }
        }
    }

    // 4) ตรวจเดือนในเอกสารแนบ (เช่น แบบแจ้งข้อมูลโอนเงิน KTB Corporate Online) ลืมแก้จากเดือนเก่า!
    if let Some((main_y, main_m, main_m_name)) = primary_doc_month_year {
        let mut in_ktb = false;
        for (idx, clean) in clean_texts.iter().enumerate() {
            if clean.contains("KTB Corporate Online") || clean.contains("แบบแจ้งข้อมูลการรับเงินโอน") {
                in_ktb = true;
                continue;
            }
            if in_ktb {
                if let Some(caps) = FORM_MONTH_YEAR_RE.captures(clean) {
                    if let (Some((fm, fm_name)), Ok(fy)) = (
                        parse_month_num(&caps["month"]),
                        caps["year"].parse::<u16>(),
                    ) {
                        if fy != main_y || fm != main_m {
                            let orig_m = caps["month"].to_string();
                            issues.push(ConsistencyIssue {
                                id: String::new(),
                                category: IssueCategory::Date,
                                badge_label: IssueCategory::Date.badge_label().to_string(),
                                severity: Severity::Warning,
                                title: format!("เดือนในแบบฟอร์มโอนเงิน KTB ({fm_name} {fy}) ไม่ตรงกับเดือนเบิกจ่าย ({main_m_name} {main_y})"),
                                message: format!(
                                    "แบบแจ้งข้อมูลการรับเงินโอน KTB ระบุเดือน {fm_name} พ.ศ. {fy} แต่ชุดเบิกจ่ายนี้เป็นเดือน {main_m_name} {main_y} — อาจลืมแก้เดือนจากแบบฟอร์มเดิม"
                                ),
                                expected: Some(main_m_name.to_string()),
                                replace_target: Some(orig_m.clone()),
                                similarity_score: None,
                                occurrences: vec![make_exact_occ(&blocks[idx], &format!("{fm_name} {fy}"), &orig_m)],
                            });
                        }
                    }
                    in_ktb = false;
                }
            }
        }
    }
}

/// คำนวณจำนวนวันเบี้ยเลี้ยงตามระเบียบกระทรวงการคลังว่าด้วยการเบิกค่าใช้จ่ายในการเดินทางไปราชการ พ.ศ. 2550
fn compute_thai_gov_per_diem_days(day_diff: i64, elapsed_mins: i64) -> f64 {
    if elapsed_mins <= 0 {
        return 0.0;
    }
    if day_diff == 0 {
        // ไป-กลับไม่พักแรม: เกิน 6 ชม. แต่ไม่เกิน 12 ชม. = ครึ่งวัน (0.5), เกิน 12 ชม. = 1 วัน
        if elapsed_mins > 720 {
            1.0
        } else if elapsed_mins > 360 {
            0.5
        } else {
            0.0
        }
    } else {
        // พักแรม/ข้ามวัน: 24 ชม. = 1 วัน, เศษเกิน 12 ชม. นับเป็นอีก 1 วัน
        let full_days = elapsed_mins / 1440;
        let rem = elapsed_mins % 1440;
        if rem > 720 {
            (full_days + 1) as f64
        } else {
            full_days.max(1) as f64
        }
    }
}

fn strip_form_dots(s: &str) -> String {
    FORM_DOTS_RE.replace_all(s, " ").into_owned()
}

fn extract_first_date(s: &str) -> Option<(u16, u8, u8, &'static str, String)> {
    let caps = FULL_DATE_RE.captures(s)?;
    let d = caps["day"].parse::<u8>().ok()?;
    let m_raw = caps["month"].to_string();
    let (m, m_full) = parse_month_num(&m_raw)?;
    let y = caps["year"].parse::<u16>().ok()?;
    if !(1..=31).contains(&d) {
        return None;
    }
    Some((y, m, d, m_full, m_raw))
}

fn extract_time_minutes(s: &str) -> Option<i64> {
    let caps = SINGLE_TIME_RE.captures(s)?;
    let h = caps["h"].parse::<i64>().ok()?;
    let m = caps["m"].parse::<i64>().ok()?;
    Some(h * 60 + m)
}

/// แปลงวันที่ พ.ศ. เป็น Julian Day Number เพื่อคำนวณระยะห่างวันข้ามเดือน/ข้ามปีได้อย่างแม่นยำ 100%
pub(crate) fn be_date_to_jdn(year_be: u16, month: u8, day: u8) -> Option<i64> {
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let y = (year_be as i64) - 543;
    let m = month as i64;
    let d = day as i64;
    let a = (14 - m) / 12;
    let y2 = y + 4800 - a;
    let m2 = m + 12 * a - 3;
    Some(d + (153 * m2 + 2) / 5 + 365 * y2 + y2 / 4 - y2 / 100 + y2 / 400 - 32045)
}

fn to_thai_digits(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            '0' => '๐',
            '1' => '๑',
            '2' => '๒',
            '3' => '๓',
            '4' => '๔',
            '5' => '๕',
            '6' => '๖',
            '7' => '๗',
            '8' => '๘',
            '9' => '๙',
            other => other,
        })
        .collect()
}

fn style_digits_like(arabic_str: &str, reference_original: &str) -> String {
    if reference_original
        .chars()
        .any(|c| ('\u{0E50}'..='\u{0E59}').contains(&c))
    {
        to_thai_digits(arabic_str)
    } else {
        arabic_str.to_string()
    }
}

fn find_original_number_slice(raw_block: &str, arabic_num: &str) -> String {
    if raw_block.contains(arabic_num) {
        return arabic_num.to_string();
    }
    let thai_num = to_thai_digits(arabic_num);
    if raw_block.contains(&thai_num) {
        return thai_num;
    }
    arabic_num.to_string()
}

fn find_original_date_slice(raw_block: &str, day: u8, month_raw: &str, year: u16) -> String {
    let arabic_cand = format!("{day} {month_raw} {year}");
    if raw_block.contains(&arabic_cand) {
        return arabic_cand;
    }
    let thai_cand = to_thai_digits(&arabic_cand);
    if raw_block.contains(&thai_cand) {
        return thai_cand;
    }
    // รองรับช่องว่างหลายตัวหรือมี "พ.ศ." คั่น
    let day_th = to_thai_digits(&day.to_string());
    let year_th = to_thai_digits(&year.to_string());
    let re_pat = format!(
        r"(?:{}|{})\s*{}\s*(?:พ\.ศ\.\s*)?(?:{}|{})",
        regex::escape(&day.to_string()),
        regex::escape(&day_th),
        regex::escape(month_raw),
        regex::escape(&year.to_string()),
        regex::escape(&year_th)
    );
    if let Ok(re) = Regex::new(&re_pat) {
        if let Some(m) = re.find(raw_block) {
            return m.as_str().to_string();
        }
    }
    if raw_block.chars().any(|c| ('\u{0E50}'..='\u{0E59}').contains(&c)) {
        thai_cand
    } else {
        arabic_cand
    }
}

fn parse_baht_satang_u64(amount: &str, satang: Option<&str>) -> Option<u64> {
    let clean: String = amount.chars().filter(|c| *c != ',').collect();
    let baht = clean.parse::<u64>().ok()?;
    let sat = match satang {
        None | Some("") => 0,
        Some(s) if s.len() == 1 => s.parse::<u64>().ok()? * 10,
        Some(s) => s.chars().take(2).collect::<String>().parse::<u64>().ok()?,
    };
    baht.checked_mul(100)?.checked_add(sat)
}

fn make_exact_occ(b: &DocumentBlock, matched: &str, orig_text: &str) -> IssueOccurrence {
    let (start, end) = if let Some(pos) = b.text.find(orig_text) {
        (pos, pos + orig_text.len())
    } else {
        (0, b.text.len().min(72))
    };
    IssueOccurrence {
        block_index: b.index,
        section_type: b.section_type,
        matched_value: matched.to_string(),
        original_text: orig_text.to_string(),
        occurrence_index: 1,
        context_snippet: snippet_around_safe(&b.text, start, end, 24),
        source_part: b.source_part.clone(),
    }
}

fn check_layer3_official_rates_and_times(
    blocks: &[DocumentBlock],
    norm_texts: &[String],
    issues: &mut Vec<ConsistencyIssue>,
) {
    for (b, norm) in blocks.iter().zip(norm_texts.iter()) {
        // 3.3 ตรวจอัตราค่าชดเชยรถยนต์ส่วนตัว (4 บาท/กม.) / รถจักรยานยนต์ส่วนตัว (2 บาท/กม.)
        for caps in CAR_KM_RATE_RE.captures_iter(norm) {
            let kind = &caps["kind"];
            let Ok(rate) = caps["rate"].parse::<f64>() else {
                continue;
            };
            let is_moto = kind.contains("จักรยานยนต์");
            let expected_rate = if is_moto { 2.0 } else { 4.0 };
            if (rate - expected_rate).abs() > 0.01 {
                issues.push(ConsistencyIssue {
                    id: String::new(),
                    category: IssueCategory::MathAndRates,
                    badge_label: IssueCategory::MathAndRates.badge_label().to_string(),
                    severity: Severity::Error,
                    title: format!("อัตราค่าชดเชย{kind}ไม่ตรงระเบียบ ({rate} บาท/กม.)"),
                    message: format!(
                        "ตามระเบียบกระทรวงการคลังว่าด้วยการเบิกค่าใช้จ่ายในการเดินทางไปราชการ พ.ศ. 2550 {kind} เบิกได้กิโลเมตรละ {expected_rate:.0} บาท"
                    ),
                    expected: Some(format!("{expected_rate:.0}")),
                    replace_target: Some(caps["rate"].to_string()),
                    similarity_score: None,
                    occurrences: vec![block_head_occ(b, &format!("{rate} บาท/กม."))],
                });
            }
        }

        // 3.4 ตรวจเพดานค่าอาหารว่าง (> 50 บาท/คน/มื้อ) และค่าวิทยากร (> 1,200 บาท/ชม.) — Warning อ้างอิงหนังสือเวียน
        for caps in SNACK_RATE_RE.captures_iter(norm) {
            if let Ok(rate) = caps["rate"].parse::<f64>() {
                if rate > 50.0 {
                    issues.push(ConsistencyIssue {
                        id: String::new(),
                        category: IssueCategory::MathAndRates,
                        badge_label: IssueCategory::MathAndRates.badge_label().to_string(),
                        severity: Severity::Warning,
                        title: format!("ค่าอาหารว่าง ({rate:.0} บาท/คน) สูงกว่าเกณฑ์ปกติ 50 บาท"),
                        message: "ตามระเบียบกระทรวงการคลังว่าด้วยค่าใช้จ่ายในการฝึกอบรมฯ พ.ศ. 2549 (และหนังสือเวียนกรมบัญชีกลาง) โปรดตรวจสอบเกณฑ์สถานที่จัดราชการ/เอกชนให้ตรงอัตราปัจจุบัน".to_string(),
                        expected: None,
                        replace_target: None,
                        similarity_score: None,
                        occurrences: vec![block_head_occ(b, &format!("{rate:.0} บาท"))],
                    });
                }
            }
        }

        for caps in SPEAKER_RATE_RE.captures_iter(norm) {
            let clean: String = caps["rate"].chars().filter(|c| *c != ',').collect();
            if let Ok(rate) = clean.parse::<u64>() {
                if rate > 1_200 {
                    issues.push(ConsistencyIssue {
                        id: String::new(),
                        category: IssueCategory::MathAndRates,
                        badge_label: IssueCategory::MathAndRates.badge_label().to_string(),
                        severity: Severity::Warning,
                        title: format!("อัตราค่าวิทยากร ({} บาท/ชม.) เกินเกณฑ์มาตรฐาน 1,200 บาท", format_u64_commas(rate)),
                        message: "ตามระเบียบกระทรวงการคลังว่าด้วยค่าใช้จ่ายในการฝึกอบรมฯ พ.ศ. 2549 ค่าวิทยากรภาครัฐไม่เกิน 600 บาท/ชม. และเอกชนไม่เกิน 1,200 บาท/ชม. (เว้นแต่ได้รับอนุมัติอัตราเฉพาะตามหนังสือเวียนล่าสุด)".to_string(),
                        expected: None,
                        replace_target: None,
                        similarity_score: None,
                        occurrences: vec![block_head_occ(b, &format!("{} บาท/ชม.", format_u64_commas(rate)))],
                    });
                }
            }
        }

        // 3.5 ตรวจช่วงเวลาเดินทาง/จัดงาน (เวลากลับต้องมากกว่าเวลาออก)
        for caps in TIME_PAIR_RE.captures_iter(norm) {
            let (Ok(h1), Ok(m1), Ok(h2), Ok(m2)) = (
                caps["h1"].parse::<u32>(),
                caps["m1"].parse::<u32>(),
                caps["h2"].parse::<u32>(),
                caps["m2"].parse::<u32>(),
            ) else {
                continue;
            };
            let t1 = h1 * 60 + m1;
            let t2 = h2 * 60 + m2;
            if t2 <= t1 {
                issues.push(ConsistencyIssue {
                    id: String::new(),
                    category: IssueCategory::MathAndRates,
                    badge_label: IssueCategory::MathAndRates.badge_label().to_string(),
                    severity: Severity::Error,
                    title: format!("ช่วงเวลาไม่ถูกต้อง ({h1:02}.{m1:02} – {h2:02}.{m2:02} น.)"),
                    message: "เวลาสิ้นสุดน้อยกว่าหรือเท่ากับเวลาเริ่มต้น โปรดตรวจสอบเวลาออกเดินทาง–กลับ หรือเวลากิจกรรม".to_string(),
                    expected: None,
                    replace_target: None,
                    similarity_score: None,
                    occurrences: vec![block_head_occ(b, &format!("{h1:02}.{m1:02}–{h2:02}.{m2:02}"))],
                });
            }
        }
    }
}

fn check_layer3_thai_national_id_checksum(
    blocks: &[DocumentBlock],
    norm_texts: &[String],
    issues: &mut Vec<ConsistencyIssue>,
) {
    let mut checked = BTreeSet::new();
    for (b, norm) in blocks.iter().zip(norm_texts.iter()) {
        for re in [&*THAI_ID_LABEL_RE, &*THAI_ID_DASHED_RE] {
            for caps in re.captures_iter(norm) {
                let raw_id = caps["id"].trim();
                let digits: String = raw_id.chars().filter(|c| c.is_ascii_digit()).collect();
                if digits.len() != 13 {
                    continue;
                }
                if !checked.insert((b.index, digits.clone())) {
                    continue;
                }
                if !is_valid_thai_national_id(&digits) {
                    issues.push(ConsistencyIssue {
                        id: String::new(),
                        category: IssueCategory::MathAndRates,
                        badge_label: IssueCategory::MathAndRates.badge_label().to_string(),
                        severity: Severity::Error,
                        title: format!("เลขประจำตัวประชาชน 13 หลักไม่ถูกต้อง ({raw_id})"),
                        message: "ตรวจสอบ Checksum สูตร Mod 11 ของกรมการปกครองแล้วไม่ผ่าน — อาจพิมพ์ตัวเลขตกหล่นหรือสลับหลัก".to_string(),
                        expected: None,
                        replace_target: None,
                        similarity_score: None,
                        occurrences: vec![IssueOccurrence {
                            block_index: b.index,
                            section_type: b.section_type,
                            matched_value: raw_id.to_string(),
                            original_text: raw_id.to_string(),
                            occurrence_index: 1,
                            context_snippet: snippet_around_safe(&b.text, 0, b.text.len().min(68), 22),
                            source_part: b.source_part.clone(),
                        }],
                    });
                }
            }
        }
    }
}

/// ตรวจความถูกต้องของเลขประจำตัวประชาชนไทย 13 หลักตามสูตร Mod 11 ของกรมการปกครอง
pub fn is_valid_thai_national_id(digits: &str) -> bool {
    let bytes = digits.as_bytes();
    if bytes.len() != 13 || !bytes.iter().all(|b| b.is_ascii_digit()) {
        return false;
    }
    let mut sum = 0u32;
    for (idx, &b) in bytes[..12].iter().enumerate() {
        let d = (b - b'0') as u32;
        sum += d * (13 - idx as u32);
    }
    let check = (11 - (sum % 11)) % 10;
    check == (bytes[12] - b'0') as u32
}

// ============================================================================
// Layer 4: ตรวจข้ามเอกสารและลำดับเวลา (Cross-Document & Chronological Engine)
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkflowStage {
    RequestOrApproval = 1, // ขออนุมัติโครงการ / ขออนุญาตไปราชการ / รายงานขอซื้อขอจ้าง
    OrderOrCommand = 2,    // ใบสั่งซื้อ (PO) / คำสั่งแต่งตั้ง / หนังสืออนุมัติ
    DeliveryOrEvent = 3,   // ใบส่งของ / วันจัดกิจกรรม / วันเดินทาง
    Inspection = 4,        // ใบตรวจรับพัสดุ / สรุปผลการดำเนินงาน
    Payment = 5,           // บันทึกขอเบิกจ่าย / ใบสำคัญรับเงิน / ฎีกาจ่ายเงิน
}

impl WorkflowStage {
    pub fn thai_label(self) -> &'static str {
        match self {
            WorkflowStage::RequestOrApproval => "ขั้นที่ 1: ขออนุมัติ/ขอซื้อ",
            WorkflowStage::OrderOrCommand => "ขั้นที่ 2: ใบสั่งซื้อ(PO)/คำสั่ง",
            WorkflowStage::DeliveryOrEvent => "ขั้นที่ 3: ส่งมอบ/จัดกิจกรรม",
            WorkflowStage::Inspection => "ขั้นที่ 4: ตรวจรับพัสดุ/รายงานผล",
            WorkflowStage::Payment => "ขั้นที่ 5: เบิกจ่าย/ใบสำคัญรับเงิน",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CrossDocInput {
    pub file_path: String,
    pub file_name: String,
    pub blocks: Vec<DocumentBlock>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CrossDocProfile {
    pub file_name: String,
    pub stage: Option<WorkflowStage>,
    pub primary_date: Option<(u16, u8, u8, String)>, // (year_be, month, day, label)
    pub max_budget_satang: Option<u64>,
    pub budget_codes: Vec<(String, String)>, // (label, code)
    pub projects: Vec<String>,
    pub target_counts: Vec<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CrossDocumentReport {
    pub document_count: usize,
    pub profiles: Vec<CrossDocProfile>,
    pub issue_count: usize,
    pub issues: Vec<ConsistencyIssue>,
}

/// วิเคราะห์ชุดเอกสารหลายฉบับในโครงการเดียวกัน (Layer 4: ลำดับเวลา + ยอดเงิน + รหัส + โครงการข้ามไฟล์)
pub fn analyze_cross_document_bundle(docs: &[CrossDocInput]) -> CrossDocumentReport {
    let profiles: Vec<CrossDocProfile> = docs.iter().map(extract_cross_doc_profile).collect();
    let mut issues: Vec<ConsistencyIssue> = Vec::new();

    if profiles.len() < 2 {
        return CrossDocumentReport {
            document_count: profiles.len(),
            profiles,
            issue_count: 0,
            issues,
        };
    }

    // 4.1 ตรวจลำดับเวลาข้ามขั้นตอน (ขอซื้อ ≤ PO ≤ ส่งของ ≤ ตรวจรับ ≤ จ่ายเงิน)
    for i in 0..profiles.len() {
        for j in (i + 1)..profiles.len() {
            let (Some(sa), Some(_da)) = (profiles[i].stage, &profiles[i].primary_date) else {
                continue;
            };
            let (Some(sb), Some(_db)) = (profiles[j].stage, &profiles[j].primary_date) else {
                continue;
            };
            if sa == sb {
                continue;
            }
            let (earlier, later) = if sa < sb {
                (&profiles[i], &profiles[j])
            } else {
                (&profiles[j], &profiles[i])
            };
            let ea_date = earlier.primary_date.as_ref().unwrap();
            let la_date = later.primary_date.as_ref().unwrap();
            if (la_date.0, la_date.1, la_date.2) < (ea_date.0, ea_date.1, ea_date.2) {
                let ea_stage = earlier.stage.unwrap().thai_label();
                let la_stage = later.stage.unwrap().thai_label();
                issues.push(ConsistencyIssue {
                    id: String::new(),
                    category: IssueCategory::CrossDocument,
                    badge_label: IssueCategory::CrossDocument.badge_label().to_string(),
                    severity: Severity::Error,
                    title: format!("ลำดับวันที่ข้ามเอกสารย้อนแย้ง ({} ก่อน {})", la_date.3, ea_date.3),
                    message: format!(
                        "ไฟล์ \"{}\" ({la_stage}: {}) มีวันที่มาก่อนไฟล์ \"{}\" ({ea_stage}: {}) — ขัดกับลำดับขั้นตอนราชการ",
                        later.file_name, la_date.3, earlier.file_name, ea_date.3
                    ),
                    expected: Some(format!("วันที่ของ \"{}\" ต้อง ≥ {}", later.file_name, ea_date.3)),
                    replace_target: None,
                    similarity_score: None,
                    occurrences: vec![
                        cross_doc_occ(&earlier.file_name, &format!("{ea_stage}: {}", ea_date.3)),
                        cross_doc_occ(&later.file_name, &format!("{la_stage}: {}", la_date.3)),
                    ],
                });
            }
        }
    }

    // 4.2 ตรวจยอดงบประมาณ / ยอดเบิกรวมข้ามไฟล์
    let mut by_budget: BTreeMap<u64, Vec<String>> = BTreeMap::new();
    for p in &profiles {
        if let Some(amt) = p.max_budget_satang {
            by_budget.entry(amt).or_default().push(p.file_name.clone());
        }
    }
    if by_budget.len() > 1 {
        let mut occs = Vec::new();
        let mut summary_parts = Vec::new();
        for (&amt, files) in &by_budget {
            let fmt_amt = format_scaled_100(amt as u128);
            summary_parts.push(format!("{fmt_amt} บาท"));
            for f in files {
                occs.push(cross_doc_occ(f, &format!("{fmt_amt} บาท")));
            }
        }
        issues.push(ConsistencyIssue {
            id: String::new(),
            category: IssueCategory::CrossDocument,
            badge_label: IssueCategory::CrossDocument.badge_label().to_string(),
            severity: Severity::Error,
            title: format!("ยอดงบประมาณ/ยอดรวมข้ามไฟล์ไม่ตรงกัน ({} ค่า)", by_budget.len()),
            message: format!(
                "พบวงเงิน/ยอดรวมไม่เท่ากันระหว่างเอกสารในชุดเดียวกัน: {}",
                summary_parts.join(" เทียบกับ ")
            ),
            expected: None,
            replace_target: None,
            similarity_score: None,
            occurrences: occs,
        });
    }

    // 4.3 ตรวจรหัสงบประมาณ / รหัสกิจกรรมหลักข้ามไฟล์
    let mut codes_by_label: BTreeMap<String, BTreeMap<String, Vec<String>>> = BTreeMap::new();
    for p in &profiles {
        for (lbl, code) in &p.budget_codes {
            codes_by_label
                .entry(lbl.clone())
                .or_default()
                .entry(code.clone())
                .or_default()
                .push(p.file_name.clone());
        }
    }
    for (lbl, code_map) in codes_by_label {
        if code_map.len() > 1 {
            let mut occs = Vec::new();
            let distinct: Vec<String> = code_map.keys().cloned().collect();
            for (code, files) in code_map {
                for f in files {
                    occs.push(cross_doc_occ(&f, &format!("{lbl}: {code}")));
                }
            }
            issues.push(ConsistencyIssue {
                id: String::new(),
                category: IssueCategory::CrossDocument,
                badge_label: IssueCategory::CrossDocument.badge_label().to_string(),
                severity: Severity::Error,
                title: format!("{lbl}ข้ามไฟล์ไม่ตรงกัน"),
                message: format!(
                    "เอกสารในชุดเดียวกันระบุ{lbl}ต่างกัน: {}",
                    distinct.join(" เทียบกับ ")
                ),
                expected: None,
                replace_target: None,
                similarity_score: None,
                occurrences: occs,
            });
        }
    }

    // 4.4 ตรวจจำนวนกลุ่มเป้าหมายข้ามไฟล์
    let mut by_target: BTreeMap<u64, Vec<String>> = BTreeMap::new();
    for p in &profiles {
        if let Some(&max_cnt) = p.target_counts.iter().max() {
            by_target.entry(max_cnt).or_default().push(p.file_name.clone());
        }
    }
    if by_target.len() > 1 {
        let mut occs = Vec::new();
        let distinct: Vec<String> = by_target
            .keys()
            .map(|k| format!("{} คน", format_u64_commas(*k)))
            .collect();
        for (cnt, files) in by_target {
            for f in files {
                occs.push(cross_doc_occ(&f, &format!("กลุ่มเป้าหมาย {} คน", format_u64_commas(cnt))));
            }
        }
        issues.push(ConsistencyIssue {
            id: String::new(),
            category: IssueCategory::CrossDocument,
            badge_label: IssueCategory::CrossDocument.badge_label().to_string(),
            severity: Severity::Warning,
            title: "จำนวนกลุ่มเป้าหมายข้ามไฟล์ไม่ตรงกัน".to_string(),
            message: format!(
                "เอกสารในชุดเดียวกันระบุจำนวนผู้เข้าร่วมไม่เท่ากัน: {}",
                distinct.join(" เทียบกับ ")
            ),
            expected: None,
            replace_target: None,
            similarity_score: None,
            occurrences: occs,
        });
    }

    // 4.5 ตรวจชื่อโครงการสะกดเพี้ยนข้ามไฟล์ (Fuzzy 80–99%)
    let mut proj_map: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for p in &profiles {
        for proj in &p.projects {
            proj_map
                .entry(proj.clone())
                .or_default()
                .insert(p.file_name.clone());
        }
    }
    let proj_keys: Vec<String> = proj_map.keys().cloned().collect();
    for i in 0..proj_keys.len() {
        for j in (i + 1)..proj_keys.len() {
            let sim = compute_thai_similarity(&proj_keys[i], &proj_keys[j]);
            if (0.80..1.0).contains(&sim) {
                let mut occs = Vec::new();
                for f in &proj_map[&proj_keys[i]] {
                    occs.push(cross_doc_occ(f, &proj_keys[i]));
                }
                for f in &proj_map[&proj_keys[j]] {
                    occs.push(cross_doc_occ(f, &proj_keys[j]));
                }
                let pct = (sim * 100.0).round() as u32;
                issues.push(ConsistencyIssue {
                    id: String::new(),
                    category: IssueCategory::CrossDocument,
                    badge_label: IssueCategory::CrossDocument.badge_label().to_string(),
                    severity: Severity::Warning,
                    title: format!("ชื่อโครงการข้ามไฟล์สะกดต่างกัน (คล้าย {pct}%)"),
                    message: format!(
                        "พบชื่อโครงการใกล้เคียงกันมากข้ามเอกสาร: \"{}\" เทียบกับ \"{}\"",
                        proj_keys[i], proj_keys[j]
                    ),
                    expected: None,
                    replace_target: None,
                    similarity_score: Some((sim * 1000.0).round() / 1000.0),
                    occurrences: occs,
                });
            }
        }
    }

    for (idx, issue) in issues.iter_mut().enumerate() {
        issue.id = format!("L4-{:03}", idx + 1);
    }

    CrossDocumentReport {
        document_count: profiles.len(),
        profiles,
        issue_count: issues.len(),
        issues,
    }
}

fn extract_cross_doc_profile(doc: &CrossDocInput) -> CrossDocProfile {
    let norm_lines: Vec<String> = doc
        .blocks
        .iter()
        .map(|b| normalize_thai_digits(&b.text))
        .collect();
    let full = norm_lines.join("\n");
    let head = norm_lines.iter().take(25).cloned().collect::<Vec<_>>().join("\n");
    let name_lower = doc.file_name.to_lowercase();

    // ระบุขั้นตอนเอกสารจากชื่อไฟล์ + หัวเอกสาร
    let stage = detect_workflow_stage(&name_lower, &head);

    // หา "วันที่หลัก" ของเอกสาร (หลีกเลี่ยงวันที่ของหนังสืออ้างถึง)
    let mut primary_date: Option<(u16, u8, u8, String)> = None;
    for line in norm_lines.iter().take(40) {
        if line.contains("อ้างถึง") || line.contains("ตามหนังสือ") {
            continue;
        }
        if let Some(caps) = FULL_DATE_RE.captures(line) {
            if let (Ok(d), Some((m, m_name)), Ok(y)) = (
                caps["day"].parse::<u8>(),
                parse_month_num(&caps["month"]),
                caps["year"].parse::<u16>(),
            ) {
                if (1..=31).contains(&d) {
                    primary_date = Some((y, m, d, format!("{d} {m_name} {y}")));
                    break;
                }
            }
        }
    }

    // ยอดงบประมาณ/ยอดรวมสูงสุดในไฟล์
    let mut max_budget_satang: Option<u64> = None;
    for line in &norm_lines {
        for caps in CROSS_BUDGET_RE.captures_iter(line) {
            let amt_clean: String = caps["amount"].chars().filter(|c| *c != ',').collect();
            let sat_str = caps.name("satang").map(|m| m.as_str()).unwrap_or("0");
            if let Ok(baht) = amt_clean.parse::<u64>() {
                let sat = if sat_str.len() == 1 {
                    sat_str.parse::<u64>().unwrap_or(0) * 10
                } else {
                    sat_str.parse::<u64>().unwrap_or(0)
                };
                let total = baht.saturating_mul(100).saturating_add(sat);
                max_budget_satang = Some(max_budget_satang.map_or(total, |cur| cur.max(total)));
            }
        }
    }

    // รหัสงบประมาณ / รหัสกิจกรรมหลัก
    let mut budget_codes = Vec::new();
    let mut seen_codes = BTreeSet::new();
    for caps in BUDGET_CODE_RE.captures_iter(&full) {
        let pair = (caps["label"].to_string(), caps["code"].to_string());
        if seen_codes.insert(pair.clone()) {
            budget_codes.push(pair);
        }
    }

    // ชื่อโครงการ (แยกตามบรรทัด ป้องกันการจับข้ามย่อหน้า)
    let mut projects = Vec::new();
    let mut seen_proj = BTreeSet::new();
    for line in &norm_lines {
        for caps in CROSS_PROJECT_RE.captures_iter(line) {
            let raw = caps["proj"].trim();
            let cut = trim_project_stop(raw);
            if cut.chars().count() >= 12 && seen_proj.insert(cut.to_string()) {
                projects.push(cut.to_string());
            }
        }
    }

    // กลุ่มเป้าหมาย
    let mut target_counts = Vec::new();
    for caps in CROSS_TARGET_RE.captures_iter(&full) {
        let clean: String = caps["cnt"].chars().filter(|c| *c != ',').collect();
        if let Ok(n) = clean.parse::<u64>() {
            target_counts.push(n);
        }
    }

    CrossDocProfile {
        file_name: doc.file_name.clone(),
        stage,
        primary_date,
        max_budget_satang,
        budget_codes,
        projects,
        target_counts,
    }
}

fn detect_workflow_stage(file_name_lower: &str, head: &str) -> Option<WorkflowStage> {
    if head.contains("ใบตรวจรับ") || head.contains("คณะกรรมการตรวจรับ") || file_name_lower.contains("ตรวจรับ") {
        return Some(WorkflowStage::Inspection);
    }
    if head.contains("ขออนุมัติเบิกเงิน")
        || head.contains("ขอเบิกเงิน")
        || head.contains("ใบสำคัญรับเงิน")
        || head.contains("ใบเบิกค่าใช้จ่าย")
        || file_name_lower.contains("เบิก")
        || file_name_lower.contains("จ่ายเงิน")
    {
        return Some(WorkflowStage::Payment);
    }
    if head.contains("ใบส่งของ") || head.contains("ส่งมอบพัสดุ") || file_name_lower.contains("ส่งของ") {
        return Some(WorkflowStage::DeliveryOrEvent);
    }
    if head.contains("ใบสั่งซื้อ")
        || head.contains("ใบสั่งจ้าง")
        || head.contains("คำสั่ง")
        || file_name_lower.contains("po")
        || file_name_lower.contains("สั่งซื้อ")
    {
        return Some(WorkflowStage::OrderOrCommand);
    }
    if head.contains("รายงานขอซื้อ")
        || head.contains("รายงานขอจ้าง")
        || head.contains("ขออนุมัติไปราชการ")
        || head.contains("ขออนุมัติโครงการ")
        || head.contains("ขออนุมัติจัดโครงการ")
        || file_name_lower.contains("ขอซื้อ")
        || file_name_lower.contains("ขออนุมัติ")
    {
        return Some(WorkflowStage::RequestOrApproval);
    }
    None
}

// ============================================================================
// Helper Utilities
// ============================================================================

fn parse_scaled_100(s: &str) -> Option<u128> {
    let clean: String = s.chars().filter(|c| *c != ',').collect();
    if let Some((int_s, dec_s)) = clean.split_once('.') {
        let i = int_s.parse::<u128>().ok()?;
        let dec = if dec_s.len() == 1 {
            dec_s.parse::<u128>().ok()? * 10
        } else {
            dec_s.chars().take(2).collect::<String>().parse::<u128>().ok()?
        };
        Some(i * 100 + dec)
    } else {
        Some(clean.parse::<u128>().ok()? * 100)
    }
}

fn format_scaled_100(val_100: u128) -> String {
    let baht = val_100 / 100;
    let satang = val_100 % 100;
    let int_str = format_u64_commas(baht as u64);
    if satang == 0 {
        int_str
    } else {
        format!("{int_str}.{satang:02}")
    }
}

fn format_u64_commas(n: u64) -> String {
    let s = n.to_string();
    let b = s.as_bytes();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, &ch) in b.iter().enumerate() {
        if i > 0 && (b.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(ch as char);
    }
    out
}

fn parse_month_num(month: &str) -> Option<(u8, &'static str)> {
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

fn trim_project_stop(s: &str) -> &str {
    const STOPS: &[&str] = &[
        "ประจำปีงบประมาณ",
        "ประจำปี",
        "ปีงบประมาณ",
        "ระหว่างวันที่",
        "ในวันที่",
        "วันที่",
        "งบประมาณ",
        "กลุ่มเป้าหมาย",
        "จำนวน",
        "จึงเรียนมาเพื่อ",
        "ขอแสดงความนับถือ",
        "รวมเป็นเงิน",
        "รวมทั้งสิ้น",
        "เดินทางไปราชการ",
        "เป็นเงิน",
        " ณ ",
    ];
    let mut cut = s.len();
    for st in STOPS {
        if let Some(pos) = s.find(st) {
            if pos > 0 && pos < cut {
                cut = pos;
            }
        }
    }
    s[..cut].trim()
}

fn find_block_containing<'a>(
    blocks: &'a [DocumentBlock],
    norm_texts: &[String],
    needle: &str,
) -> &'a DocumentBlock {
    blocks
        .iter()
        .zip(norm_texts.iter())
        .find(|(_, n)| n.contains(needle))
        .map(|(b, _)| b)
        .unwrap_or(&blocks[0])
}

fn block_head_occ(b: &DocumentBlock, matched: &str) -> IssueOccurrence {
    IssueOccurrence {
        block_index: b.index,
        section_type: b.section_type,
        matched_value: matched.to_string(),
        original_text: matched.to_string(),
        occurrence_index: 1,
        context_snippet: snippet_around_safe(&b.text, 0, b.text.len().min(68), 20),
        source_part: b.source_part.clone(),
    }
}

fn cross_doc_occ(file_name: &str, detail: &str) -> IssueOccurrence {
    IssueOccurrence {
        block_index: 0,
        section_type: SectionType::Body,
        matched_value: detail.to_string(),
        original_text: detail.to_string(),
        occurrence_index: 1,
        context_snippet: format!("ไฟล์: {file_name}"),
        source_part: format!("file:{file_name}"),
    }
}

fn snippet_around_safe(text: &str, start: usize, end: usize, radius_chars: usize) -> String {
    let mut s = start.min(text.len());
    while s > 0 && !text.is_char_boundary(s) {
        s -= 1;
    }
    let mut e = end.min(text.len());
    while e > s && !text.is_char_boundary(e) {
        e -= 1;
    }
    let start_b = text[..s]
        .char_indices()
        .rev()
        .nth(radius_chars)
        .map(|(i, _)| i)
        .unwrap_or(0);
    let end_b = text[e..]
        .char_indices()
        .nth(radius_chars)
        .map(|(o, _)| e + o)
        .unwrap_or(text.len());
    let mut out = String::new();
    if start_b > 0 {
        out.push('…');
    }
    out.push_str(text[start_b..end_b].trim());
    if end_b < text.len() {
        out.push('…');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn blk(i: usize, text: &str) -> DocumentBlock {
        DocumentBlock {
            index: i,
            section_type: SectionType::Body,
            text: text.to_string(),
            source_part: "word/document.xml".to_string(),
        }
    }

    #[test]
    fn validates_thai_national_id_checksum_mod_11() {
        // 1-1007-00000-00-1 -> check valid vs invalid
        assert!(is_valid_thai_national_id("1100700000001"));
        assert!(!is_valid_thai_national_id("1100700000002"));
        assert!(!is_valid_thai_national_id("12345"));
    }

    #[test]
    fn layer1_to_3_catches_sgr_legacy_checklist_math_rate_and_id_errors() {
        let blocks = vec![
            blk(0, "สำนักงาน กศน. ขอใช้รถยนต์ส่วนตัวเดินทางไปราชการ"),
            blk(1, "ค่าชดเชยรถยนต์ส่วนตัว กิโลเมตรละ 5 บาท ระยะทาง 46 กม. x 4 บาท = 200 บาท"),
            blk(2, "วิธีเฉพาะเจาะจง วงเงินงบประมาณ 650,000 บาท"),
            blk(3, "ใบสำคัญรับเงิน เลขประจำตัวประชาชน 1-1007-00000-00-9"),
        ];

        let issues = analyze_gov_layers_1_to_3(&blocks, None, &[]);
        // Layer 1: สำนักงาน กศน. -> สำนักงานส่งเสริมการเรียนรู้
        assert!(issues.iter().any(|i| i.category == IssueCategory::SarabunCompliance));
        // Layer 2: รถยนต์ส่วนตัวขาดทะเบียนรถ + วิธีเฉพาะเจาะจงเกิน 500,000 บาท + ใบสำคัญรับเงินขาดช่องบังคับ
        assert!(issues
            .iter()
            .any(|i| i.category == IssueCategory::MandatoryChecklist && i.title.contains("500,000")));
        assert!(issues
            .iter()
            .any(|i| i.category == IssueCategory::MandatoryChecklist && i.title.contains("รถยนต์ส่วนตัว")));
        // Layer 3: 46 x 4 = 184 (ไม่ใช่ 200), อัตรา 5 บาท (ควรเป็น 4), เลขบัตร ปชช. Checksum ผิด
        assert!(issues
            .iter()
            .any(|i| i.category == IssueCategory::MathAndRates && i.expected.as_deref() == Some("184")));
        assert!(issues
            .iter()
            .any(|i| i.category == IssueCategory::MathAndRates && i.title.contains("5 บาท/กม.")));
        assert!(issues
            .iter()
            .any(|i| i.category == IssueCategory::MathAndRates && i.title.contains("13 หลัก")));
    }

    #[test]
    fn layer4_cross_document_detects_timeline_violation_and_budget_mismatch() {
        let doc_req = CrossDocInput {
            file_path: "1_ขออนุมัติ.docx".to_string(),
            file_name: "1_ขออนุมัติ.docx".to_string(),
            blocks: vec![
                blk(0, "เรื่อง ขออนุมัติไปราชการ ลงวันที่ 15 มิถุนายน 2569"),
                blk(1, "รหัสงบประมาณ 20334450013004100041 งบประมาณ 1,104 บาท"),
            ],
        };
        let doc_pay = CrossDocInput {
            file_path: "2_ขอเบิกเงิน.docx".to_string(),
            file_name: "2_ขอเบิกเงิน.docx".to_string(),
            blocks: vec![
                blk(0, "เรื่อง ขออนุมัติเบิกเงิน ลงวันที่ 10 มิถุนายน 2569"),
                blk(1, "รหัสงบประมาณ 20334450013004100049 รวมทั้งสิ้น 1,200 บาท"),
            ],
        };

        let report = analyze_cross_document_bundle(&[doc_req, doc_pay]);
        assert_eq!(report.document_count, 2);
        // วันที่เบิกเงิน (10 มิ.ย.) มาก่อนวันขออนุมัติ (15 มิ.ย.) -> จับได้!
        assert!(report.issues.iter().any(|i| i.title.contains("ลำดับวันที่")));
        // ยอดเงิน 1,104 vs 1,200 -> จับได้!
        assert!(report.issues.iter().any(|i| i.title.contains("ยอดงบประมาณ")));
        // รหัสงบประมาณต่างกัน -> จับได้!
        assert!(report.issues.iter().any(|i| i.title.contains("รหัสงบประมาณ")));
    }

    #[test]
    fn catches_exact_user_screenshot_departure_return_mismatch_and_thai_rate_math() {
        let blocks = vec![
            blk(0, "ชื่อ-สกุล นายวุฒิพล กำมา ตำแหน่ง ครู ผู้ช่วย"),
            blk(1, "ออกจากสำนักงาน วันที่ ๒๒ มิถุนายน ๒๕๖๙ เวลา ...............๐๖.๐๐............... น."),
            blk(2, "กลับถึงสำนักงาน วันที่ ๒๓ มิถุนายน ๒๕๖๙ เวลา ...............๑๘.๐๐............... น."),
            blk(3, "รวมค่าเบี้ยเลี้ยงเดินทาง.......-........วัน วันละ........-..........บาท รวมเป็นเงิน.................-......................บาท"),
            blk(4, "แบบ บก.๔๒๓๑"),
            blk(5, "ใบรับรองแทนใบเสร็จรับเงิน"),
            DocumentBlock {
                index: 6,
                section_type: SectionType::Table,
                text: "วัน เดือน ปี | รายละเอียดการจ่าย | จำนวนเงิน | หมายเหตุ".to_string(),
                source_part: "word/document.xml".to_string(),
            },
            DocumentBlock {
                index: 7,
                section_type: SectionType::Table,
                text: "๒๒ มิถุนายน ๒๕๖๙ | ค่าชดเชยน้ำมันเชื้อเพลิง จาก สกร.ระดับอำเภอเสนา ถึง ห้องประชุม สำนักงาน สกร.ประจังหวัดพระนครศรีอยุธยา โดยรถยนต์ส่วนตัว ทะเบียน กย ๔๙๐๑ พิษณุโลก ( ไป-กลับ ๔๖ กิโลเมตร กิโลเมตรละ ๔ บาท ) เป็นเงิน | ๒๐๐".to_string(),
                source_part: "word/document.xml".to_string(),
            },
            DocumentBlock {
                index: 8,
                section_type: SectionType::Table,
                text: "รวมเงินทั้งสิ้น | ๑๘๔".to_string(),
                source_part: "word/document.xml".to_string(),
            },
            blk(9, "รวมทั้งสิ้น (ตัวอักษร) (- สองร้อยบาทถ้วน-)"),
        ];

        let report = crate::consistency::analyze_consistency(&blocks, None);

        // 1. จับวันออก 22 มิ.ย. vs วันกลับ 23 มิ.ย. ขัดกับใบรับรองเฉพาะวันที่ 22 มิ.ย. พร้อมแก้กลับเป็น ๒๒ มิถุนายน ๒๕๖๙!
        let date_err = report
            .issues
            .iter()
            .find(|i| i.category == IssueCategory::Date && i.title.contains("วันไป–กลับไม่ตรงกัน"))
            .expect("must catch 22 vs 23 departure/return date mismatch");
        assert_eq!(date_err.expected.as_deref(), Some("๒๒ มิถุนายน ๒๕๖๙"));
        assert_eq!(date_err.replace_target.as_deref(), Some("๒๓ มิถุนายน ๒๕๖๙"));

        // 2. จับการคำนวณเงิน 46 กิโลเมตร × 4 บาท = 184 บาท (ไม่ใช่ 200) ด้วยเลขไทย!
        let rate_err = report
            .issues
            .iter()
            .find(|i| i.category == IssueCategory::MathAndRates && i.title.contains("46"))
            .expect("must catch 46 km * 4 baht != 200");
        assert_eq!(rate_err.expected.as_deref(), Some("๑๘๔"));
        assert_eq!(rate_err.replace_target.as_deref(), Some("๒๐๐"));

        // 3. จับผลรวมตารางไม่ตรง (แถวเดียว 200 vs รวมเงินทั้งสิ้น 184)!
        assert!(
            report.issues.iter().any(|i| i.category == IssueCategory::TableSum),
            "must catch 1-row table sum 200 != 184"
        );

        // 4. จับคำอ่านตัวอักษรบรรทัดถัดไปไม่ตรง (รวมเงินทั้งสิ้น 184 แต่เขียน สองร้อยบาทถ้วน)!
        assert!(
            report.issues.iter().any(|i| i.category == IssueCategory::BahtText),
            "must catch cross-block baht text mismatch"
        );
    }
}
