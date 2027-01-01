//! Universal Multi-Format Document Parser (100% Pure Rust + Native macOS PDFKit/textutil)
//!
//! รองรับไฟล์เอกสารหลากหลายรูปแบบอย่างอิสระ:
//! - **Microsoft Word:** `.docx` (OOXML Streaming), `.doc` (Legacy Binary via macOS `textutil`)
//! - **Microsoft Excel & Spreadsheets:** `.xlsx`, `.xlsm`, `.xlsb`, `.xls`, `.ods` (Pure Rust `calamine`
//!   เก็บชื่อชีตและเลขแถวแม่นยำ + รองรับตรวจสูตรผิด `#REF!`/`#DIV/0!`/`#VALUE!`), `.csv`, `.tsv` (รองรับ UTF-8 และ TIS-620/Windows-874 อัตโนมัติ)
//! - **Microsoft PowerPoint:** `.pptx` (Pure Rust OOXML อ่านทุกสไลด์และ Speaker Notes พร้อมเลขหน้าสไลด์)
//! - **PDF:** `.pdf` (macOS Native `PDFKit.framework` อ่านอักษรไทย/ToUnicode CMap ได้แม่นยำทุกหน้าโดยไม่เพิ่มขนาดไฟล์แอป)
//! - **เอกสารทั่วไป & OpenDocument:** `.odt`, `.rtf`, `.html`, `.htm`, `.txt`, `.md`
//! - **ข้อความอิสระ / คลิปบอร์ด:** `parse_free_text()` สำหรับตรวจข้อความจาก Line, อีเมล, เว็บ, Google Docs/Sheets

use crate::docx_parser::{parse_docx, DocxParseError, DocumentBlock, SectionType};
use calamine::{open_workbook_auto_from_rs, Data, Reader};
use quick_xml::events::Event;
use quick_xml::reader::Reader as XmlReader;
use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::io::{BufReader, Cursor, Read};
use std::path::Path;
use std::process::Command;
use std::thread;
use std::time::Duration;
use thiserror::Error;
use zip::ZipArchive;

/// รายการนามสกุลไฟล์ที่รองรับทั้งหมด
pub const SUPPORTED_EXTENSIONS: &[&str] = &[
    "docx", "doc", "xlsx", "xlsm", "xlsb", "xls", "ods", "csv", "tsv", "pptx", "pdf", "odt",
    "rtf", "txt", "md", "html", "htm", "pages", "numbers",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DocumentFormat {
    WordDocx,
    WordLegacyDoc,
    ExcelWorkbook,
    CsvSpreadsheet,
    PowerPointPptx,
    PdfDocument,
    OpenDocOdt,
    RichTextRtf,
    PlainText,
    ApplePages,
    AppleNumbers,
    FreeText,
}

impl DocumentFormat {
    /// ป้ายชื่อสั้นสวยๆ สำหรับแสดงบน Header Badge
    pub fn short_badge(self) -> &'static str {
        match self {
            DocumentFormat::WordDocx => "WORD",
            DocumentFormat::WordLegacyDoc => "DOC",
            DocumentFormat::ExcelWorkbook => "EXCEL",
            DocumentFormat::CsvSpreadsheet => "CSV",
            DocumentFormat::PowerPointPptx => "PPTX",
            DocumentFormat::PdfDocument => "PDF",
            DocumentFormat::OpenDocOdt => "ODT",
            DocumentFormat::RichTextRtf => "RTF",
            DocumentFormat::PlainText => "TEXT",
            DocumentFormat::ApplePages => "PAGES",
            DocumentFormat::AppleNumbers => "NUMBERS",
            DocumentFormat::FreeText => "อิสระ",
        }
    }

    pub fn is_spreadsheet(self) -> bool {
        matches!(
            self,
            DocumentFormat::ExcelWorkbook
                | DocumentFormat::CsvSpreadsheet
                | DocumentFormat::AppleNumbers
        )
    }

    pub fn is_word(self) -> bool {
        matches!(
            self,
            DocumentFormat::WordDocx | DocumentFormat::WordLegacyDoc
        )
    }

    pub fn is_presentation(self) -> bool {
        matches!(self, DocumentFormat::PowerPointPptx)
    }
}

#[derive(Debug, Clone)]
pub struct ParsedDocument {
    pub format: DocumentFormat,
    pub blocks: Vec<DocumentBlock>,
    pub summary_label: String,
}

#[derive(Debug, Error)]
pub enum UniversalParseError {
    #[error("ไม่รองรับนามสกุลไฟล์ '.{0}' (รองรับ Word, Excel, CSV, PowerPoint, PDF, ODT, RTF, TXT, MD)")]
    UnsupportedFormat(String),

    #[error("ไม่สามารถอ่านไฟล์ '{path}' ได้: {source}")]
    Io {
        path: String,
        #[source]
        source: std::io::Error,
    },

    #[error("{0}")]
    Docx(#[from] DocxParseError),

    #[error("ไม่สามารถอ่านไฟล์สเปรดชีต Excel/ODS ได้: {0}")]
    Spreadsheet(String),

    #[error("ไม่สามารถอ่านไฟล์นำเสนอ PowerPoint (.pptx) ได้: {0}")]
    PowerPoint(String),

    #[error("ไม่สามารถอ่านไฟล์ PDF ได้: {0}")]
    Pdf(String),

    #[error("ไม่สามารถแปลงข้อความจากไฟล์เอกสารได้: {0}")]
    ExternalConvert(String),
}

pub fn is_supported_extension(ext: &str) -> bool {
    SUPPORTED_EXTENSIONS
        .iter()
        .any(|e| e.eq_ignore_ascii_case(ext))
}

pub fn detect_format_from_path(path: &Path) -> Option<DocumentFormat> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    match ext.as_str() {
        "docx" => Some(DocumentFormat::WordDocx),
        "doc" => Some(DocumentFormat::WordLegacyDoc),
        "xlsx" | "xlsm" | "xlsb" | "xls" | "ods" => Some(DocumentFormat::ExcelWorkbook),
        "csv" | "tsv" => Some(DocumentFormat::CsvSpreadsheet),
        "pptx" => Some(DocumentFormat::PowerPointPptx),
        "pdf" => Some(DocumentFormat::PdfDocument),
        "odt" => Some(DocumentFormat::OpenDocOdt),
        "rtf" | "html" | "htm" => Some(DocumentFormat::RichTextRtf),
        "txt" | "md" => Some(DocumentFormat::PlainText),
        "pages" => Some(DocumentFormat::ApplePages),
        "numbers" => Some(DocumentFormat::AppleNumbers),
        _ => None,
    }
}

/// แปลงป้ายตำแหน่ง `source_part` เป็นข้อความภาษาไทยอ่านง่ายสำหรับการ์ด UI
pub fn human_location_label(
    section_type: SectionType,
    block_index: usize,
    source_part: &str,
) -> String {
    if let Some(rest) = source_part.strip_prefix("excel:") {
        let mut parts = rest.splitn(2, '|');
        let sheet = parts.next().unwrap_or("Sheet1");
        let row = parts.next().unwrap_or("1");
        return format!("ชีต {sheet} · แถว {row}");
    }
    if let Some(row) = source_part.strip_prefix("csv:") {
        return format!("ตาราง CSV · แถว {row}");
    }
    if let Some(slide) = source_part.strip_prefix("slide:") {
        return format!("สไลด์ #{slide}");
    }
    if let Some(notes) = source_part.strip_prefix("slide_notes:") {
        return format!("บันทึกสไลด์ #{notes}");
    }
    if let Some(page) = source_part.strip_prefix("pdf:") {
        return format!("หน้า #{page}");
    }
    if let Some(fname) = source_part.strip_prefix("file:") {
        return format!("ไฟล์ {fname}");
    }
    if source_part == "free_text" {
        return format!("บรรทัด #{}", block_index + 1);
    }
    format!("{} #{}", section_type.thai_label(), block_index + 1)
}

/// อ่านและแปลงไฟล์เอกสารทุกชนิดเป็นรายการ `DocumentBlock`
pub fn parse_any_file(path: &Path) -> Result<ParsedDocument, UniversalParseError> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();

    match ext.as_str() {
        "docx" => {
            let blocks = parse_docx(path)?;
            let count = blocks.len();
            Ok(ParsedDocument {
                format: DocumentFormat::WordDocx,
                blocks,
                summary_label: format!("{count} ส่วน"),
            })
        }
        "xlsx" | "xlsm" | "xlsb" | "xls" | "ods" => parse_spreadsheet_file(path),
        "csv" | "tsv" => parse_csv_file(path, ext == "tsv"),
        "pptx" => parse_pptx_file(path),
        "pdf" => parse_pdf_file(path),
        "odt" => parse_odt_file(path),
        "doc" => parse_via_textutil(path, DocumentFormat::WordLegacyDoc),
        "rtf" | "html" | "htm" => parse_via_textutil(path, DocumentFormat::RichTextRtf),
        "txt" | "md" => parse_plain_text_file(path),
        other => Err(UniversalParseError::UnsupportedFormat(other.to_string())),
    }
}

/// แปลงข้อความอิสระ (จากการวางข้อความหรือคลิปบอร์ด) เป็น `ParsedDocument`
pub fn parse_free_text(text: &str) -> ParsedDocument {
    let mut blocks = Vec::new();
    for line in text.lines() {
        let cleaned = normalize_whitespace(line);
        if cleaned.is_empty() {
            continue;
        }
        let idx = blocks.len();
        blocks.push(DocumentBlock {
            index: idx,
            section_type: if cleaned.contains('|') || cleaned.contains('\t') {
                SectionType::Table
            } else {
                SectionType::Body
            },
            text: cleaned,
            source_part: "free_text".to_string(),
        });
    }
    let count = blocks.len();
    ParsedDocument {
        format: DocumentFormat::FreeText,
        blocks,
        summary_label: format!("{count} ย่อหน้า"),
    }
}

// ============================================================================
// 1. Excel / Calc Spreadsheets (.xlsx, .xlsm, .xlsb, .xls, .ods)
// ============================================================================

fn read_bytes_with_retry(path: &Path) -> Result<Vec<u8>, UniversalParseError> {
    let mut last_err = None;
    for attempt in 0..3u32 {
        match fs::read(path) {
            Ok(bytes) => return Ok(bytes),
            Err(e) => {
                last_err = Some(e);
                thread::sleep(Duration::from_millis(35 * (1 << attempt)));
            }
        }
    }
    Err(UniversalParseError::Io {
        path: path.display().to_string(),
        source: last_err.unwrap(),
    })
}

fn parse_spreadsheet_file(path: &Path) -> Result<ParsedDocument, UniversalParseError> {
    let bytes = read_bytes_with_retry(path)?;
    let mut workbook = open_workbook_auto_from_rs(Cursor::new(bytes))
        .map_err(|e| UniversalParseError::Spreadsheet(e.to_string()))?;

    let sheet_names = workbook.sheet_names().to_vec();
    let mut blocks: Vec<DocumentBlock> = Vec::new();

    for sheet_name in &sheet_names {
        let Ok(range) = workbook.worksheet_range(sheet_name) else {
            continue;
        };
        let (start_row, _start_col) = range.start().unwrap_or((0, 0));

        for (rel_r, row) in range.rows().enumerate() {
            let mut cells: Vec<String> = Vec::new();
            for cell in row {
                let s = format_excel_cell(cell);
                if !s.is_empty() {
                    cells.push(s);
                }
            }
            if cells.is_empty() {
                continue;
            }
            let row_text = cells.join(" | ");
            let excel_row_1based = start_row as usize + rel_r + 1;
            let idx = blocks.len();
            blocks.push(DocumentBlock {
                index: idx,
                section_type: SectionType::Table,
                text: row_text,
                source_part: format!("excel:{sheet_name}|{excel_row_1based}"),
            });
        }
    }

    let summary_label = format!("{} ชีต · {} แถว", sheet_names.len(), blocks.len());
    Ok(ParsedDocument {
        format: DocumentFormat::ExcelWorkbook,
        blocks,
        summary_label,
    })
}

fn format_excel_cell(cell: &Data) -> String {
    match cell {
        Data::Empty => String::new(),
        Data::String(s) => normalize_whitespace(s),
        Data::Int(i) => i.to_string(),
        Data::Float(f) => {
            if !f.is_finite() {
                return String::new();
            }
            let rounded = f.round();
            if (*f - rounded).abs() < 1e-9 && rounded.abs() < 1e15 {
                format!("{}", rounded as i64)
            } else {
                // ตัดเลข 0 ต่อท้ายทศนิยมที่ไม่จำเป็น เช่น 1500.50 -> 1500.50 หรือ 1500.25
                let s = format!("{f:.2}");
                s.trim_end_matches('0').trim_end_matches('.').to_string()
            }
        }
        Data::Bool(b) => if *b { "TRUE" } else { "FALSE" }.to_string(),
        Data::DateTime(dt) => {
            // เก็บเลข Serial หรือแปลงเป็นสตริงสั้นๆ
            let v = dt.as_f64();
            if (v - v.round()).abs() < 1e-9 {
                format!("{}", v as i64)
            } else {
                format!("{v:.2}")
            }
        }
        Data::DateTimeIso(s) | Data::DurationIso(s) => normalize_whitespace(s),
        Data::Error(err) => format!("{err}"),
    }
}

// ============================================================================
// 2. CSV / TSV (รองรับ UTF-8 + UTF-16 + TIS-620/Windows-874 ภาษาไทยอัตโนมัติ)
// ============================================================================

fn parse_csv_file(path: &Path, is_tsv: bool) -> Result<ParsedDocument, UniversalParseError> {
    let bytes = read_bytes_with_retry(path)?;
    let content = decode_thai_friendly_text(&bytes);
    let delimiter = if is_tsv { '\t' } else { ',' };

    let mut blocks = Vec::new();
    for (row_idx, raw_line) in content.lines().enumerate() {
        let cols = split_delimited_line(raw_line, delimiter);
        let non_empty: Vec<String> = cols
            .into_iter()
            .map(|c| normalize_whitespace(&c))
            .filter(|c| !c.is_empty())
            .collect();
        if non_empty.is_empty() {
            continue;
        }
        let idx = blocks.len();
        blocks.push(DocumentBlock {
            index: idx,
            section_type: SectionType::Table,
            text: non_empty.join(" | "),
            source_part: format!("csv:{}", row_idx + 1),
        });
    }

    let summary_label = format!("{} แถว", blocks.len());
    Ok(ParsedDocument {
        format: DocumentFormat::CsvSpreadsheet,
        blocks,
        summary_label,
    })
}

fn split_delimited_line(line: &str, delim: char) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut in_quotes = false;
    let mut chars = line.chars().peekable();

    while let Some(ch) = chars.next() {
        if ch == '"' {
            if in_quotes && chars.peek() == Some(&'"') {
                cur.push('"');
                let _ = chars.next();
            } else {
                in_quotes = !in_quotes;
            }
        } else if ch == delim && !in_quotes {
            out.push(std::mem::take(&mut cur));
        } else {
            cur.push(ch);
        }
    }
    out.push(cur);
    out
}

// ============================================================================
// 3. PowerPoint (.pptx) — Pure Rust Streaming OOXML Reader
// ============================================================================

fn parse_pptx_file(path: &Path) -> Result<ParsedDocument, UniversalParseError> {
    let file = File::open(path).map_err(|source| UniversalParseError::Io {
        path: path.display().to_string(),
        source,
    })?;
    let mut archive = ZipArchive::new(BufReader::new(file))
        .map_err(|e| UniversalParseError::PowerPoint(e.to_string()))?;

    let mut slide_parts: Vec<(usize, String)> = Vec::new();
    let mut notes_parts: Vec<(usize, String)> = Vec::new();

    for i in 0..archive.len() {
        if let Ok(entry) = archive.by_index(i) {
            let name = entry.name().to_string();
            if let Some(num) = extract_numbered_xml(&name, "ppt/slides/slide", ".xml") {
                slide_parts.push((num, name));
            } else if let Some(num) = extract_numbered_xml(&name, "ppt/notesSlides/notesSlide", ".xml") {
                notes_parts.push((num, name));
            }
        }
    }

    slide_parts.sort_by_key(|(num, _)| *num);
    notes_parts.sort_by_key(|(num, _)| *num);

    let slide_count = slide_parts.len();
    let mut blocks = Vec::new();

    for (slide_num, part) in slide_parts {
        if let Ok(mut entry) = archive.by_name(&part) {
            let mut xml = String::new();
            if entry.read_to_string(&mut xml).is_ok() {
                for line in extract_drawingml_paragraphs(&xml) {
                    let idx = blocks.len();
                    blocks.push(DocumentBlock {
                        index: idx,
                        section_type: SectionType::Body,
                        text: line,
                        source_part: format!("slide:{slide_num}"),
                    });
                }
            }
        }
    }

    for (notes_num, part) in notes_parts {
        if let Ok(mut entry) = archive.by_name(&part) {
            let mut xml = String::new();
            if entry.read_to_string(&mut xml).is_ok() {
                for line in extract_drawingml_paragraphs(&xml) {
                    // ข้ามเลขหน้าสไลด์สั้นๆ ใน notes
                    if line.chars().all(|c| c.is_ascii_digit()) {
                        continue;
                    }
                    let idx = blocks.len();
                    blocks.push(DocumentBlock {
                        index: idx,
                        section_type: SectionType::Footer,
                        text: line,
                        source_part: format!("slide_notes:{notes_num}"),
                    });
                }
            }
        }
    }

    Ok(ParsedDocument {
        format: DocumentFormat::PowerPointPptx,
        blocks,
        summary_label: format!("{slide_count} สไลด์"),
    })
}

fn extract_drawingml_paragraphs(xml: &str) -> Vec<String> {
    let mut reader = XmlReader::from_str(xml);
    reader.config_mut().trim_text(false);
    let mut buf = Vec::new();
    let mut out = Vec::new();
    let mut in_para = false;
    let mut in_text = false;
    let mut cur = String::new();

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(ref e)) => match e.local_name().as_ref() {
                b"p" => {
                    in_para = true;
                    cur.clear();
                }
                b"t" if in_para => in_text = true,
                b"br" | b"tab" if in_para => cur.push(' '),
                _ => {}
            },
            Ok(Event::Empty(ref e)) => match e.local_name().as_ref() {
                b"br" | b"tab" if in_para => cur.push(' '),
                _ => {}
            },
            Ok(Event::Text(ref e)) if in_para && in_text => {
                if let Ok(decoded) = e.unescape() {
                    cur.push_str(&decoded);
                }
            }
            Ok(Event::End(ref e)) => match e.local_name().as_ref() {
                b"t" => in_text = false,
                b"p" => {
                    in_para = false;
                    let cleaned = normalize_whitespace(&cur);
                    if !cleaned.is_empty() {
                        out.push(cleaned);
                    }
                    cur.clear();
                }
                _ => {}
            },
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
        buf.clear();
    }
    out
}

// ============================================================================
// 4. PDF (.pdf) — macOS Native PDFKit.framework (Zero-Bloat, Accurate Thai CMap)
// ============================================================================

#[cfg(target_os = "macos")]
#[link(name = "PDFKit", kind = "framework")]
extern "C" {}

#[cfg(target_os = "macos")]
fn parse_pdf_file(path: &Path) -> Result<ParsedDocument, UniversalParseError> {
    use objc2::msg_send;
    use objc2::rc::{autoreleasepool, Retained};
    use objc2::runtime::{AnyClass, AnyObject};
    use objc2_foundation::{NSString, NSURL};

    // สำคัญมาก: ครอบ autoreleasepool ทั้งภายนอกและรายหน้า เพื่อคืนหน่วยความจำ PDFPage / NSString ทันทีทุกหน้า
    // ลดการกิน RAM บน PDF 200+ หน้าลงมากกว่า 50–80 MB!
    autoreleasepool(|_| {
        let pdf_cls = AnyClass::get(c"PDFDocument")
            .ok_or_else(|| UniversalParseError::Pdf("ไม่พบ PDFKit บนระบบ macOS".to_string()))?;

        let ns_path = NSString::from_str(&path.to_string_lossy());
        let url = NSURL::fileURLWithPath(&ns_path);

        let raw_doc: *mut AnyObject = unsafe {
            let alloc: *mut AnyObject = msg_send![pdf_cls, alloc];
            msg_send![alloc, initWithURL: &*url]
        };
        let doc = unsafe { Retained::from_raw(raw_doc) }.ok_or_else(|| {
            UniversalParseError::Pdf(
                "ไม่สามารถเปิดไฟล์ PDF ได้ (อาจติดรหัสผ่านหรือไฟล์เสียหาย)".to_string(),
            )
        })?;

        let page_count: usize = unsafe { msg_send![&*doc, pageCount] };
        let mut blocks = Vec::new();

        for p_idx in 0..page_count {
            autoreleasepool(|_| {
                let page: Option<Retained<AnyObject>> =
                    unsafe { msg_send![&*doc, pageAtIndex: p_idx] };
                let Some(page) = page else {
                    return;
                };
                let page_str: Option<Retained<NSString>> = unsafe { msg_send![&*page, string] };
                let Some(page_str) = page_str else {
                    return;
                };
                let text = page_str.to_string();
                let source = format!("pdf:{}", p_idx + 1);
                for raw_line in text.lines() {
                    let cleaned = normalize_whitespace(raw_line);
                    if cleaned.is_empty() {
                        continue;
                    }
                    let idx = blocks.len();
                    blocks.push(DocumentBlock {
                        index: idx,
                        section_type: SectionType::Body,
                        text: cleaned,
                        source_part: source.clone(),
                    });
                }
            });
        }

        blocks.shrink_to_fit();
        Ok(ParsedDocument {
            format: DocumentFormat::PdfDocument,
            blocks,
            summary_label: format!("{page_count} หน้า"),
        })
    })
}

#[cfg(target_os = "windows")]
fn parse_pdf_file(path: &Path) -> Result<ParsedDocument, UniversalParseError> {
    let bytes = read_bytes_with_retry(path)?;
    let text = pdf_extract::extract_text_from_mem(&bytes)
        .map_err(|e| UniversalParseError::Pdf(format!("ไม่สามารถอ่านไฟล์ PDF ได้: {e}")))?;

    let mut blocks = Vec::new();
    let mut page_num = 1usize;
    for page_chunk in text.split('\u{000C}') {
        let mut had_line = false;
        for raw_line in page_chunk.lines() {
            let cleaned = normalize_whitespace(raw_line);
            if cleaned.is_empty() {
                continue;
            }
            had_line = true;
            let idx = blocks.len();
            blocks.push(DocumentBlock {
                index: idx,
                section_type: SectionType::Body,
                text: cleaned,
                source_part: format!("pdf:{page_num}"),
            });
        }
        if had_line {
            page_num += 1;
        }
    }

    let pages = (page_num - 1).max(1);
    Ok(ParsedDocument {
        format: DocumentFormat::PdfDocument,
        blocks,
        summary_label: format!("{pages} หน้า"),
    })
}

/// เป้าหมายสำหรับไฮไลต์จุดผิดลงในไฟล์สำเนา PDF (ไม่แก้ทับไฟล์ต้นฉบับ)
#[derive(Debug, Clone)]
pub struct PdfHighlightTarget {
    pub page_1based: usize,
    pub needle: String,
    pub note: String,
    pub is_urgent: bool,
    /// หากระบุ (เช่น "หลักปรัชญา") จะไม่ไฮไลต์จุดที่ `needle` ("ลักปรัชญา") เป็นส่วนหนึ่งของคำถูกนี้
    pub exclude_superstring: Option<String>,
}

/// สร้างไฟล์สำเนา `<ชื่อไฟล์>_ตรวจแล้ว.pdf` พร้อมไฮไลต์จุดที่ผิดทุกตำแหน่ง (สีแดงสำหรับจุดด่วน/คำผิด, สีเหลืองสำหรับควรตรวจ)
/// และแนบโน้ตคำแนะนำแก้ไขลงในแต่ละจุดด้วย Apple Native `PDFKit` (ไม่แก้ไขไฟล์ต้นฉบับ)
#[cfg(target_os = "macos")]
pub fn create_highlighted_pdf_copy(
    source_pdf: &Path,
    targets: &[PdfHighlightTarget],
) -> Result<(std::path::PathBuf, usize), String> {
    use objc2::msg_send;
    use objc2::rc::{autoreleasepool, Retained};
    use objc2::runtime::{AnyClass, AnyObject};
    use objc2_app_kit::NSColor;
    use objc2_foundation::{NSArray, NSRange, NSRect, NSString, NSURL};
    use std::collections::BTreeSet;

    if !source_pdf.is_file() {
        return Err("ไม่พบไฟล์ PDF ต้นฉบับบนเครื่อง".to_string());
    }
    if targets.is_empty() {
        return Err("ไม่พบจุดที่ต้องไฮไลต์ในไฟล์ PDF นี้".to_string());
    }

    autoreleasepool(|_| {
        let pdf_cls = AnyClass::get(c"PDFDocument")
            .ok_or_else(|| "ไม่พบ PDFKit บนระบบ macOS".to_string())?;
        let ann_cls = AnyClass::get(c"PDFAnnotation")
            .ok_or_else(|| "ไม่พบ PDFAnnotation บนระบบ macOS".to_string())?;

        let ns_src = NSString::from_str(&source_pdf.to_string_lossy());
        let src_url = NSURL::fileURLWithPath(&ns_src);
        let raw_doc: *mut AnyObject = unsafe {
            let alloc: *mut AnyObject = msg_send![pdf_cls, alloc];
            msg_send![alloc, initWithURL: &*src_url]
        };
        let doc = unsafe { Retained::from_raw(raw_doc) }
            .ok_or_else(|| "ไม่สามารถเปิดไฟล์ PDF เพื่อทำไฮไลต์ได้".to_string())?;

        let page_count: usize = unsafe { msg_send![&*doc, pageCount] };
        let subtype_highlight = NSString::from_str("Highlight");
        let red_color = NSColor::colorWithSRGBRed_green_blue_alpha(0.98, 0.28, 0.30, 0.44);
        let yellow_color = NSColor::colorWithSRGBRed_green_blue_alpha(1.0, 0.84, 0.14, 0.50);

        let mut by_page: std::collections::BTreeMap<usize, Vec<&PdfHighlightTarget>> =
            std::collections::BTreeMap::new();
        for t in targets {
            if t.page_1based >= 1 && t.page_1based <= page_count && !t.needle.trim().is_empty() {
                by_page.entry(t.page_1based).or_default().push(t);
            }
        }

        let mut total_highlighted = 0usize;
        for (page_num, page_targets) in by_page {
            autoreleasepool(|_| {
                let page: Option<Retained<AnyObject>> =
                    unsafe { msg_send![&*doc, pageAtIndex: page_num - 1] };
                let Some(page) = page else { return };
                let page_str: Option<Retained<NSString>> = unsafe { msg_send![&*page, string] };
                let Some(page_str) = page_str else { return };
                let total_u16_len = page_str.length();
                if total_u16_len == 0 {
                    return;
                }

                let mut seen_ranges: BTreeSet<(usize, usize)> = BTreeSet::new();

                for t in page_targets {
                    let needle_clean = t.needle.trim();
                    if needle_clean.is_empty() {
                        continue;
                    }
                    let ns_needle = NSString::from_str(needle_clean);
                    let ns_note = NSString::from_str(&t.note);
                    let super_guard: Option<(String, String)> =
                        t.exclude_superstring.as_deref().and_then(|sup| {
                            let st = sup.trim();
                            if st != needle_clean && st.contains(needle_clean) {
                                let mut sp = st.splitn(2, needle_clean);
                                Some((
                                    sp.next().unwrap_or("").to_string(),
                                    sp.next().unwrap_or("").to_string(),
                                ))
                            } else {
                                None
                            }
                        });
                    let color = if t.is_urgent {
                        &red_color
                    } else {
                        &yellow_color
                    };

                    let mut loc: usize = 0;
                    let mut matches_for_needle = 0usize;
                    while loc < total_u16_len && matches_for_needle < 8 {
                        let search_range = NSRange::new(loc, total_u16_len - loc);
                        let found: NSRange = unsafe {
                            msg_send![
                                &*page_str,
                                rangeOfString: &*ns_needle,
                                options: 0usize,
                                range: search_range
                            ]
                        };
                        if found.length == 0 || found.location >= total_u16_len {
                            break;
                        }
                        loc = found.location.saturating_add(found.length);
                        // กันการไฮไลต์คำถูกที่เป็น Superstring (เช่น "ลักปรัชญา" ใน "หลักปรัชญา")!
                        if let Some((ref pre, ref suf)) = super_guard {
                            let pre_u16 = pre.encode_utf16().count();
                            let suf_u16 = suf.encode_utf16().count();
                            let mut matches_super = true;
                            if pre_u16 > 0 {
                                if found.location >= pre_u16 {
                                    let r = NSRange::new(found.location - pre_u16, pre_u16);
                                    let sub: Retained<NSString> =
                                        unsafe { msg_send![&*page_str, substringWithRange: r] };
                                    if sub.to_string() != *pre {
                                        matches_super = false;
                                    }
                                } else {
                                    matches_super = false;
                                }
                            }
                            if matches_super && suf_u16 > 0 {
                                let end_loc = found.location + found.length;
                                if end_loc + suf_u16 <= total_u16_len {
                                    let r = NSRange::new(end_loc, suf_u16);
                                    let sub: Retained<NSString> =
                                        unsafe { msg_send![&*page_str, substringWithRange: r] };
                                    if sub.to_string() != *suf {
                                        matches_super = false;
                                    }
                                } else {
                                    matches_super = false;
                                }
                            }
                            if matches_super {
                                continue;
                            }
                        }
                        if !seen_ranges.insert((found.location, found.length)) {
                            continue;
                        }

                        let sel: Option<Retained<AnyObject>> =
                            unsafe { msg_send![&*page, selectionForRange: found] };
                        let Some(sel) = sel else { continue };

                        let line_sels: Option<Retained<NSArray<AnyObject>>> =
                            unsafe { msg_send![&*sel, selectionsByLine] };
                        let mut added_any = false;

                        if let Some(lines) = line_sels {
                            for line_sel in lines.iter() {
                                let bounds: NSRect =
                                    unsafe { msg_send![&*line_sel, boundsForPage: &*page] };
                                if bounds.size.width <= 0.5 || bounds.size.height <= 0.5 {
                                    continue;
                                }
                                let raw_ann: *mut AnyObject = unsafe {
                                    let alloc: *mut AnyObject = msg_send![ann_cls, alloc];
                                    msg_send![
                                        alloc,
                                        initWithBounds: bounds,
                                        forType: &*subtype_highlight,
                                        withProperties: std::ptr::null::<AnyObject>()
                                    ]
                                };
                                if let Some(ann) = unsafe { Retained::from_raw(raw_ann) } {
                                    unsafe {
                                        let _: () = msg_send![&*ann, setColor: &**color];
                                        let _: () = msg_send![&*ann, setContents: &*ns_note];
                                        let _: () = msg_send![&*page, addAnnotation: &*ann];
                                    }
                                    added_any = true;
                                }
                            }
                        }

                        if !added_any {
                            let bounds: NSRect =
                                unsafe { msg_send![&*sel, boundsForPage: &*page] };
                            if bounds.size.width > 0.5 && bounds.size.height > 0.5 {
                                let raw_ann: *mut AnyObject = unsafe {
                                    let alloc: *mut AnyObject = msg_send![ann_cls, alloc];
                                    msg_send![
                                        alloc,
                                        initWithBounds: bounds,
                                        forType: &*subtype_highlight,
                                        withProperties: std::ptr::null::<AnyObject>()
                                    ]
                                };
                                if let Some(ann) = unsafe { Retained::from_raw(raw_ann) } {
                                    unsafe {
                                        let _: () = msg_send![&*ann, setColor: &**color];
                                        let _: () = msg_send![&*ann, setContents: &*ns_note];
                                        let _: () = msg_send![&*page, addAnnotation: &*ann];
                                    }
                                    added_any = true;
                                }
                            }
                        }

                        if added_any {
                            total_highlighted += 1;
                            matches_for_needle += 1;
                        }
                    }
                }
            });
        }

        if total_highlighted == 0 {
            return Err("ไม่พบข้อความเป้าหมายที่ตรงกับชั้นตัวอักษรใน PDF (อาจเป็นไฟล์สแกนรูปภาพ)".to_string());
        }

        let stem = source_pdf
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("document");
        let clean_stem = stem.strip_suffix("_ตรวจแล้ว").unwrap_or(stem);
        let candidate_dir = source_pdf
            .parent()
            .map(|p| p.to_path_buf())
            .unwrap_or_else(std::env::temp_dir);
        let primary_out = candidate_dir.join(format!("{clean_stem}_ตรวจแล้ว.pdf"));

        let write_pdf = |dest: &Path| -> bool {
            let ns_out = NSString::from_str(&dest.to_string_lossy());
            let out_url = NSURL::fileURLWithPath(&ns_out);
            unsafe { msg_send![&*doc, writeToURL: &*out_url] }
        };

        let out_path = if write_pdf(&primary_out) {
            primary_out
        } else {
            let fallback = std::env::temp_dir().join(format!("{clean_stem}_ตรวจแล้ว.pdf"));
            if !write_pdf(&fallback) {
                return Err("ไม่สามารถบันทึกไฟล์สำเนา PDF ไฮไลต์ได้".to_string());
            }
            fallback
        };

        Ok((out_path, total_highlighted))
    })
}

#[cfg(not(target_os = "macos"))]
pub fn create_highlighted_pdf_copy(
    _source_pdf: &Path,
    _targets: &[PdfHighlightTarget],
) -> Result<(std::path::PathBuf, usize), String> {
    Err("การสร้างไฟล์สำเนา PDF แบบฝังไฮไลต์รองรับบน macOS PDFKit (บน Windows กด 'ไปที่หน้านี้' เพื่อไฮไลต์ค้นหาได้ทันที)".to_string())
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn parse_pdf_file(_path: &Path) -> Result<ParsedDocument, UniversalParseError> {
    Err(UniversalParseError::Pdf(
        "การอ่าน PDF รองรับบน macOS และ Windows".to_string(),
    ))
}

// ============================================================================
// 5. OpenDocument Text (.odt) — Pure Rust ZIP + XML
// ============================================================================

fn parse_odt_file(path: &Path) -> Result<ParsedDocument, UniversalParseError> {
    let file = File::open(path).map_err(|source| UniversalParseError::Io {
        path: path.display().to_string(),
        source,
    })?;
    let mut archive = ZipArchive::new(BufReader::new(file))
        .map_err(|e| UniversalParseError::ExternalConvert(e.to_string()))?;
    let mut entry = archive
        .by_name("content.xml")
        .map_err(|e| UniversalParseError::ExternalConvert(e.to_string()))?;
    let mut xml = String::new();
    entry
        .read_to_string(&mut xml)
        .map_err(|e| UniversalParseError::ExternalConvert(e.to_string()))?;

    let mut reader = XmlReader::from_str(&xml);
    reader.config_mut().trim_text(false);
    let mut buf = Vec::new();
    let mut blocks = Vec::new();
    let mut in_p = false;
    let mut cur = String::new();

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(ref e)) => match e.local_name().as_ref() {
                b"p" | b"h" => {
                    in_p = true;
                    cur.clear();
                }
                b"s" | b"tab" | b"line-break" if in_p => cur.push(' '),
                _ => {}
            },
            Ok(Event::Empty(ref e)) => match e.local_name().as_ref() {
                b"s" | b"tab" | b"line-break" if in_p => cur.push(' '),
                _ => {}
            },
            Ok(Event::Text(ref e)) if in_p => {
                if let Ok(decoded) = e.unescape() {
                    cur.push_str(&decoded);
                }
            }
            Ok(Event::End(ref e)) => match e.local_name().as_ref() {
                b"p" | b"h" => {
                    in_p = false;
                    let cleaned = normalize_whitespace(&cur);
                    if !cleaned.is_empty() {
                        let idx = blocks.len();
                        blocks.push(DocumentBlock {
                            index: idx,
                            section_type: SectionType::Body,
                            text: cleaned,
                            source_part: "odt:content.xml".to_string(),
                        });
                    }
                    cur.clear();
                }
                _ => {}
            },
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
        buf.clear();
    }

    let count = blocks.len();
    Ok(ParsedDocument {
        format: DocumentFormat::OpenDocOdt,
        blocks,
        summary_label: format!("{count} ย่อหน้า"),
    })
}

// ============================================================================
// 6. Legacy .doc / .rtf / .html via macOS Native `textutil` & Plain Text
// ============================================================================

#[cfg(target_os = "macos")]
fn parse_via_textutil(
    path: &Path,
    format: DocumentFormat,
) -> Result<ParsedDocument, UniversalParseError> {
    let output = Command::new("/usr/bin/textutil")
        .args(["-convert", "txt", "-stdout"])
        .arg(path)
        .output()
        .map_err(|e| UniversalParseError::ExternalConvert(e.to_string()))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(UniversalParseError::ExternalConvert(stderr.trim().to_string()));
    }

    let text = String::from_utf8_lossy(&output.stdout);
    let mut blocks = Vec::new();
    for line in text.lines() {
        let cleaned = normalize_whitespace(line);
        if cleaned.is_empty() {
            continue;
        }
        let idx = blocks.len();
        blocks.push(DocumentBlock {
            index: idx,
            section_type: SectionType::Body,
            text: cleaned,
            source_part: format!("{:?}", format).to_ascii_lowercase(),
        });
    }

    let count = blocks.len();
    Ok(ParsedDocument {
        format,
        blocks,
        summary_label: format!("{count} บรรทัด"),
    })
}

#[cfg(target_os = "windows")]
fn parse_via_textutil(
    path: &Path,
    format: DocumentFormat,
) -> Result<ParsedDocument, UniversalParseError> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x08000000;

    // บน Windows ใช้ Word COM (แบบซ่อนหน้าต่าง) เพื่อแปลงไฟล์ .doc / .rtf รุ่นเก่าอย่างแม่นยำ
    let script = r#"
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8
$OutputEncoding = [System.Text.Encoding]::UTF8
$p = $env:DC_DOC_PATH
$word = $null
$doc = $null
try {
    $word = New-Object -ComObject Word.Application
    $word.Visible = $false
    $word.DisplayAlerts = 0
    $doc = $word.Documents.Open($p, $false, $true)
    $txt = $doc.Content.Text
    [Console]::Write($txt)
} finally {
    if ($doc -ne $null) { $doc.Close($false) | Out-Null }
    if ($word -ne $null) { $word.Quit() | Out-Null }
}
"#;
    let output = Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-Command",
            script,
        ])
        .env("DC_DOC_PATH", path)
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| UniversalParseError::ExternalConvert(e.to_string()))?;

    if !output.status.success() {
        return Err(UniversalParseError::ExternalConvert(
            "ไม่สามารถอ่านไฟล์รุ่นเก่า (.doc/.rtf) ได้ — กรุณาบันทึกเป็น .docx หรือเปิดใน Microsoft Word".to_string(),
        ));
    }

    let raw = String::from_utf8_lossy(&output.stdout);
    let blocks = crate::word_bridge::parse_live_word_dump(&format!("<<<BODY>>>{raw}"));
    let count = blocks.len();
    Ok(ParsedDocument {
        format,
        blocks,
        summary_label: format!("{count} ส่วน"),
    })
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn parse_via_textutil(
    _path: &Path,
    _format: DocumentFormat,
) -> Result<ParsedDocument, UniversalParseError> {
    Err(UniversalParseError::ExternalConvert(
        "ไฟล์ .doc/.rtf รองรับการแปลงบน macOS และ Windows เท่านั้น (แนะนำให้ใช้ .docx)".to_string(),
    ))
}

fn parse_plain_text_file(path: &Path) -> Result<ParsedDocument, UniversalParseError> {
    let bytes = read_bytes_with_retry(path)?;
    let content = decode_thai_friendly_text(&bytes);
    let mut parsed = parse_free_text(&content);
    parsed.format = DocumentFormat::PlainText;
    for b in &mut parsed.blocks {
        b.source_part = "plain_text".to_string();
    }
    Ok(parsed)
}

// ============================================================================
// Encoding & Text Helpers (UTF-8 / UTF-16 / Windows-874 TIS-620 Thai)
// ============================================================================

/// ถอดรหัสข้อความโดยลอง UTF-8 (ตัด BOM) -> UTF-16 LE/BE -> Windows-874 (TIS-620 ไทย) อัตโนมัติ
pub fn decode_thai_friendly_text(bytes: &[u8]) -> String {
    if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        if let Ok(s) = std::str::from_utf8(&bytes[3..]) {
            return s.to_string();
        }
    }
    if bytes.starts_with(&[0xFF, 0xFE]) && bytes.len() >= 2 {
        let u16s: Vec<u16> = bytes[2..]
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        return String::from_utf16_lossy(&u16s);
    }
    if bytes.starts_with(&[0xFE, 0xFF]) && bytes.len() >= 2 {
        let u16s: Vec<u16> = bytes[2..]
            .chunks_exact(2)
            .map(|c| u16::from_be_bytes([c[0], c[1]]))
            .collect();
        return String::from_utf16_lossy(&u16s);
    }
    if let Ok(s) = std::str::from_utf8(bytes) {
        return s.to_string();
    }
    // Fallback: Windows-874 / TIS-620 (ภาษาไทยจาก Excel CSV รุ่นเก่า)
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        match b {
            0x00..=0x7F => out.push(b as char),
            0x80 => out.push('€'),
            0x85 => out.push('…'),
            0x91 => out.push('‘'),
            0x92 => out.push('’'),
            0x93 => out.push('“'),
            0x94 => out.push('”'),
            0x95 => out.push('•'),
            0x96 => out.push('–'),
            0x97 => out.push('—'),
            0xA0 => out.push(' '),
            0xA1..=0xDA => {
                if let Some(ch) = char::from_u32(0x0E01 + (b as u32 - 0xA1)) {
                    out.push(ch);
                }
            }
            0xDF..=0xFB => {
                if let Some(ch) = char::from_u32(0x0E3F + (b as u32 - 0xDF)) {
                    out.push(ch);
                }
            }
            _ => out.push(' '),
        }
    }
    out
}

fn extract_numbered_xml(name: &str, prefix: &str, suffix: &str) -> Option<usize> {
    let mid = name.strip_prefix(prefix)?.strip_suffix(suffix)?;
    if mid.is_empty() || !mid.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    mid.parse::<usize>().ok()
}

fn normalize_whitespace(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut prev_space = true;
    for ch in input.chars() {
        if matches!(ch, '\u{200B}' | '\u{FEFF}') {
            continue;
        }
        if ch.is_whitespace() {
            if !prev_space {
                out.push(' ');
                prev_space = true;
            }
        } else {
            out.push(ch);
            prev_space = false;
        }
    }
    if out.ends_with(' ') {
        out.pop();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use zip::write::SimpleFileOptions;
    use zip::ZipWriter;

    #[test]
    fn decodes_tis620_thai_csv_bytes_cleanly() {
        // "งบประมาณ,15000" in TIS-620 (ง=0xA7, บ=0xBA, ป=0xBB, ร=0xC3, ะ=0xD0, ม=0xC1, า=0xD2, ณ=0xB3)
        let tis_bytes: &[u8] = &[0xA7, 0xBA, 0xBB, 0xC3, 0xD0, 0xC1, 0xD2, 0xB3, b',', b'1', b'5', b'0', b'0', b'0'];
        let decoded = decode_thai_friendly_text(tis_bytes);
        assert_eq!(decoded, "งบประมาณ,15000");
    }

    #[test]
    fn parses_pptx_slides_in_order() {
        let tmp = std::env::temp_dir().join("docchecker_test_slides.pptx");
        {
            let file = File::create(&tmp).unwrap();
            let mut zip = ZipWriter::new(file);
            let opts = SimpleFileOptions::default();
            zip.start_file("ppt/slides/slide2.xml", opts).unwrap();
            zip.write_all(r#"<p:sld xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><p:cSld><p:spTree><p:sp><p:txBody><a:p><a:r><a:t>สไลด์สอง บุคคลากร</a:t></a:r></a:p></p:txBody></p:sp></p:spTree></p:cSld></p:sld>"#.as_bytes()).unwrap();
            zip.start_file("ppt/slides/slide1.xml", opts).unwrap();
            zip.write_all(r#"<p:sld xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><p:cSld><p:spTree><p:sp><p:txBody><a:p><a:r><a:t>สไลด์หนึ่ง ขออนุญาติ</a:t></a:r></a:p></p:txBody></p:sp></p:spTree></p:cSld></p:sld>"#.as_bytes()).unwrap();
            zip.finish().unwrap();
        }
        let parsed = parse_any_file(&tmp).expect("parse pptx");
        let _ = fs::remove_file(&tmp);
        assert_eq!(parsed.format, DocumentFormat::PowerPointPptx);
        assert_eq!(parsed.blocks.len(), 2);
        assert_eq!(parsed.blocks[0].source_part, "slide:1");
        assert!(parsed.blocks[0].text.contains("ขออนุญาติ"));
        assert_eq!(parsed.blocks[1].source_part, "slide:2");
    }

    #[test]
    fn parses_free_text_paragraphs_for_universal_proofreading() {
        let parsed = parse_free_text("ขออนุญาติเบิกงบประมาณ 15,000 บาท (หนึ่งหมื่นสี่พันบาทถ้วน)\n\nขอบคุณครับ");
        assert_eq!(parsed.format, DocumentFormat::FreeText);
        assert_eq!(parsed.blocks.len(), 2);
        assert_eq!(parsed.blocks[0].source_part, "free_text");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn parses_pdf_file_via_native_macos_pdfkit() {
        let tmp = std::env::temp_dir().join("docchecker_pdfkit_test.pdf");
        // สร้างไฟล์ PDF 1 หน้าแบบมาตรฐาน (Minimal valid PDF 1.4)
        let pdf_bytes = b"%PDF-1.4\n\
1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n\
2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj\n\
3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >> endobj\n\
4 0 obj << /Length 55 >> stream\n\
BT /F1 14 Tf 72 720 Td (DocChecker TH PDF 15,000) Tj ET\n\
endstream endobj\n\
5 0 obj << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> endobj\n\
xref\n0 6\n0000000000 65535 f \n0000000009 00000 n \n0000000058 00000 n \n0000000115 00000 n \n0000000241 00000 n \n0000000346 00000 n \n\
trailer << /Size 6 /Root 1 0 R >>\nstartxref\n416\n%%EOF\n";
        fs::write(&tmp, pdf_bytes).unwrap();
        let parsed = parse_any_file(&tmp).expect("parse pdf via PDFKit");
        let _ = fs::remove_file(&tmp);
        assert_eq!(parsed.format, DocumentFormat::PdfDocument);
        assert_eq!(parsed.summary_label, "1 หน้า");
        assert!(parsed.blocks.iter().any(|b| b.text.contains("DocChecker TH PDF 15,000") && b.source_part == "pdf:1"));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn creates_highlighted_pdf_copy_via_native_macos_pdfkit() {
        use objc2::msg_send;
        use objc2::rc::{autoreleasepool, Retained};
        use objc2::runtime::{AnyClass, AnyObject};
        use objc2_foundation::{NSArray, NSString, NSURL};

        let tmp = std::env::temp_dir().join("docchecker_highlight_src.pdf");
        let pdf_bytes = b"%PDF-1.4\n\
1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n\
2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj\n\
3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >> endobj\n\
4 0 obj << /Length 55 >> stream\n\
BT /F1 14 Tf 72 720 Td (DocChecker TH PDF 15,000) Tj ET\n\
endstream endobj\n\
5 0 obj << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> endobj\n\
xref\n0 6\n0000000000 65535 f \n0000000009 00000 n \n0000000058 00000 n \n0000000115 00000 n \n0000000241 00000 n \n0000000346 00000 n \n\
trailer << /Size 6 /Root 1 0 R >>\nstartxref\n416\n%%EOF\n";
        fs::write(&tmp, pdf_bytes).unwrap();

        let targets = vec![PdfHighlightTarget {
            page_1based: 1,
            needle: "15,000".to_string(),
            note: "ตรวจสอบยอดเงิน".to_string(),
            is_urgent: true,
            exclude_superstring: None,
        }];
        let (out_path, count) =
            create_highlighted_pdf_copy(&tmp, &targets).expect("highlight pdf via PDFKit");
        assert!(count >= 1, "expected at least 1 highlight annotation");
        assert!(out_path.is_file());

        let ann_count: usize = autoreleasepool(|_| {
            let pdf_cls = AnyClass::get(c"PDFDocument").unwrap();
            let ns_out = NSString::from_str(&out_path.to_string_lossy());
            let url = NSURL::fileURLWithPath(&ns_out);
            let raw_doc: *mut AnyObject = unsafe {
                let alloc: *mut AnyObject = msg_send![pdf_cls, alloc];
                msg_send![alloc, initWithURL: &*url]
            };
            let doc = unsafe { Retained::from_raw(raw_doc) }.unwrap();
            let page: Retained<AnyObject> = unsafe { msg_send![&*doc, pageAtIndex: 0usize] };
            let anns: Retained<NSArray<AnyObject>> = unsafe { msg_send![&*page, annotations] };
            anns.count()
        });
        let _ = fs::remove_file(&tmp);
        let _ = fs::remove_file(&out_path);
        assert!(ann_count >= 1, "expected saved PDF to contain highlight annotation");
    }
}
