//! OOXML Reader สำหรับไฟล์ Microsoft Word (`.docx`)
//!
//! โมดูลนี้แตกไฟล์ `.docx` (ZIP) และอ่านโครงสร้าง XML โดยตรงจาก:
//! - `word/header*.xml` -> [`SectionType::Header`]
//! - `word/document.xml` -> [`SectionType::Body`] (ย่อหน้า `<w:p>`) และ [`SectionType::Table`] (แถวตาราง `<w:tr>`)
//! - `word/footer*.xml` -> [`SectionType::Footer`]
//!
//! ## การป้องกัน File Lock / Atomic-Save Race บน macOS
//! - อ่านข้อมูลไฟล์ทั้งก้อนเข้าสู่หน่วยความจำ (`Vec<u8>`) แบบ Read-Only ทันทีแล้วปิด File Descriptor
//! - รองรับ Retry แบบ Exponential Backoff เผื่อจังหวะที่ Microsoft Word กำลัง Atomic Rename ตอนกด `Cmd+S`
//! - คัดกรองไฟล์ล็อกชั่วคราวของ Word (`~$*.docx`, `~WRL*.tmp`) ออกโดยอัตโนมัติ
//! - ข้ามข้อความที่ถูกลบใน Track Changes (`<w:del>`), รหัสฟิลด์ (`<w:instrText>`), และข้อความซ้ำใน `<mc:Fallback>`

use quick_xml::events::Event;
use quick_xml::reader::Reader;
use serde::{Deserialize, Serialize};
use std::fs::OpenOptions;
use std::io::{BufReader, Cursor, ErrorKind, Read, Seek};
use std::path::Path;
use std::thread;
use std::time::Duration;
use thiserror::Error;
use zip::result::ZipError;
use zip::ZipArchive;

#[cfg(windows)]
use std::os::windows::fs::OpenOptionsExt;

/// ประเภทของส่วนเอกสารในโครงสร้าง OOXML
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SectionType {
    Header,
    Body,
    Table,
    Footer,
}

impl SectionType {
    /// ป้ายชื่อภาษาไทยสำหรับแสดงผลใน UI การ์ดเปรียบเทียบ
    pub fn thai_label(self) -> &'static str {
        match self {
            SectionType::Header => "หัวกระดาษ",
            SectionType::Body => "เนื้อหา",
            SectionType::Table => "ตาราง",
            SectionType::Footer => "ท้ายกระดาษ",
        }
    }
}

/// หน่วยข้อความที่สกัดได้จากเอกสาร `.docx` เรียงตามลำดับการปรากฏจริง
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocumentBlock {
    /// ลำดับของบล็อกทั้งเอกสาร (เริ่มจาก 0)
    pub index: usize,
    /// ส่วนของเอกสาร (header / body / table / footer)
    pub section_type: SectionType,
    /// ข้อความที่ผ่านการรวม `<w:r><w:t>` และจัดรูปช่องว่างอย่างปลอดภัยแล้ว
    pub text: String,
    /// ไฟล์ XML ต้นทางภายในแพ็กเกจ `.docx` เช่น `"word/document.xml"`
    pub source_part: String,
}

/// ข้อผิดพลาดที่อาจเกิดขึ้นระหว่างการอ่านและแตกโครงสร้าง `.docx`
#[derive(Debug, Error)]
pub enum DocxParseError {
    #[error("ข้ามไฟล์ล็อกชั่วคราวของ Microsoft Word: {0}")]
    TemporaryLockFile(String),

    #[error("ไม่สามารถอ่านไฟล์ '{path}' ได้: {source}")]
    Io {
        path: String,
        #[source]
        source: std::io::Error,
    },

    #[error("ไฟล์ .docx เสียหายหรือไม่ใช่แพ็กเกจ ZIP ที่สมบูรณ์: {0}")]
    Zip(#[from] ZipError),

    #[error("ไม่พบไฟล์หลัก word/document.xml ภายในแพ็กเกจ .docx")]
    MissingDocumentXml,

    #[error("ข้อผิดพลาดในการอ่าน XML ({part}): {message}")]
    Xml { part: String, message: String },
}

/// จำนวนครั้งสูงสุดในการลองอ่านใหม่กรณี Word กำลังเขียนไฟล์ (Cmd+S)
const DEFAULT_MAX_RETRIES: u32 = 3;
/// ระยะเวลารอตั้งต้น (มิลลิวินาที) ก่อนคูณสองในแต่ละรอบ
const BASE_BACKOFF_MS: u64 = 35;

/// อ่านและแปลงไฟล์ `.docx` จากเส้นทางบนดิสก์เป็นรายการ [`DocumentBlock`]
///
/// ฟังก์ชันนี้ปลอดภัยต่อการเปิดอ่านขณะที่ Microsoft Word กำลังเปิดไฟล์อยู่
/// โดยจะอ่านไบต์ทั้งหมดเข้าสู่หน่วยความจำแล้วปิดไฟล์ทันที พร้อมกลไก Retry
/// หากชนจังหวะที่ Word กำลังบันทึกไฟล์แบบ Atomic Save
pub fn parse_docx<P: AsRef<Path>>(path: P) -> Result<Vec<DocumentBlock>, DocxParseError> {
    parse_docx_with_retries(path.as_ref(), DEFAULT_MAX_RETRIES)
}

/// รุ่นปรับจำนวนรอบ Retry ได้ (เหมาะสำหรับใช้ทดสอบหรือปรับจูนกับ `notify`)
pub fn parse_docx_with_retries(
    path: &Path,
    max_retries: u32,
) -> Result<Vec<DocumentBlock>, DocxParseError> {
    if let Some(file_name) = path.file_name().and_then(|n| n.to_str()) {
        if is_word_lock_or_temp_file(file_name) {
            return Err(DocxParseError::TemporaryLockFile(file_name.to_string()));
        }
    }

    let mut attempt = 0u32;
    loop {
        match parse_docx_file_streaming(path) {
            Ok(blocks) => return Ok(blocks),
            Err(err) if attempt < max_retries && is_transient_save_error(&err) => {
                let delay_ms = BASE_BACKOFF_MS.saturating_mul(1u64 << attempt);
                thread::sleep(Duration::from_millis(delay_ms));
                attempt += 1;
            }
            Err(err) => return Err(err),
        }
    }
}

/// ตรวจสอบว่าเป็นไฟล์ล็อกชั่วคราวที่ Microsoft Word สร้างขึ้นหรือไม่
pub fn is_word_lock_or_temp_file(file_name: &str) -> bool {
    file_name.starts_with("~$") || file_name.starts_with("~WRL") || file_name.starts_with(".~")
}

/// เปิดไฟล์ `.docx` แบบ Read-Only + `BufReader` และอ่านเฉพาะไฟล์ XML (ไม่โหลดรูปภาพ 20–200MB ใน `word/media/` เข้า RAM)
/// แล้วปิด File Descriptor ทันทีที่สกัด XML เสร็จ
fn parse_docx_file_streaming(path: &Path) -> Result<Vec<DocumentBlock>, DocxParseError> {
    let mut opts = OpenOptions::new();
    opts.read(true);

    #[cfg(windows)]
    {
        // FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE
        opts.share_mode(0x0000_0001 | 0x0000_0002 | 0x0000_0004);
    }

    let file = opts.open(path).map_err(|source| DocxParseError::Io {
        path: path.display().to_string(),
        source,
    })?;

    let reader = BufReader::new(file);
    parse_docx_reader(reader)
}

/// พิจารณาว่าข้อผิดพลาดเกิดจากจังหวะที่ Word กำลังเขียนไฟล์ค้างอยู่หรือไม่
fn is_transient_save_error(err: &DocxParseError) -> bool {
    match err {
        DocxParseError::Io { source, .. } => matches!(
            source.kind(),
            ErrorKind::WouldBlock
                | ErrorKind::PermissionDenied
                | ErrorKind::Interrupted
                | ErrorKind::UnexpectedEof
                | ErrorKind::NotFound
        ),
        // เมื่ออ่านไฟล์ตอน Word ยังเขียน ZIP Central Directory ไม่เสร็จ
        DocxParseError::Zip(ZipError::InvalidArchive(_) | ZipError::Io(_)) => true,
        _ => false,
    }
}

/// แตกและอ่าน OOXML จากบัฟเฟอร์ไบต์ของไฟล์ `.docx` ในหน่วยความจำ
pub fn parse_docx_bytes(bytes: &[u8]) -> Result<Vec<DocumentBlock>, DocxParseError> {
    parse_docx_reader(Cursor::new(bytes))
}

fn parse_docx_reader<R: Read + Seek>(reader: R) -> Result<Vec<DocumentBlock>, DocxParseError> {
    let mut archive = ZipArchive::new(reader)?;

    let mut header_parts: Vec<String> = Vec::new();
    let mut footer_parts: Vec<String> = Vec::new();
    let mut has_document_xml = false;

    for name in archive.file_names() {
        if name == "word/document.xml" {
            has_document_xml = true;
        } else if is_ooxml_part(name, "word/header") {
            header_parts.push(name.to_string());
        } else if is_ooxml_part(name, "word/footer") {
            footer_parts.push(name.to_string());
        }
    }

    if !has_document_xml {
        return Err(DocxParseError::MissingDocumentXml);
    }

    // เรียงลำดับแบบธรรมชาติ: header1.xml, header2.xml, ..., header10.xml
    header_parts.sort_by_key(|name| extract_part_number(name, "word/header"));
    footer_parts.sort_by_key(|name| extract_part_number(name, "word/footer"));

    let mut blocks = Vec::new();

    // 1. ส่วนหัวกระดาษ (Headers)
    for part in &header_parts {
        let xml = read_zip_entry_to_string(&mut archive, part)?;
        parse_ooxml_part(&xml, SectionType::Header, part, &mut blocks)?;
    }

    // 2. เนื้อหาหลักและตาราง (Body + Tables ตามลำดับจริงในเอกสาร)
    let doc_xml = read_zip_entry_to_string(&mut archive, "word/document.xml")?;
    parse_ooxml_part(&doc_xml, SectionType::Body, "word/document.xml", &mut blocks)?;

    // 3. ส่วนท้ายกระดาษ (Footers)
    for part in &footer_parts {
        let xml = read_zip_entry_to_string(&mut archive, part)?;
        parse_ooxml_part(&xml, SectionType::Footer, part, &mut blocks)?;
    }

    Ok(blocks)
}

fn is_ooxml_part(name: &str, prefix: &str) -> bool {
    name.starts_with(prefix) && name.ends_with(".xml")
}

fn extract_part_number(name: &str, prefix: &str) -> (u32, String) {
    let num = name
        .strip_prefix(prefix)
        .and_then(|s| s.strip_suffix(".xml"))
        .and_then(|s| s.parse::<u32>().ok())
        .unwrap_or(u32::MAX);
    (num, name.to_string())
}

fn read_zip_entry_to_string<R: Read + std::io::Seek>(
    archive: &mut ZipArchive<R>,
    name: &str,
) -> Result<String, DocxParseError> {
    let mut entry = archive.by_name(name)?;
    let mut xml = String::new();
    entry
        .read_to_string(&mut xml)
        .map_err(|source| DocxParseError::Io {
            path: name.to_string(),
            source,
        })?;
    Ok(xml)
}

/// อ่าน XML ทีละ Event ด้วย `quick-xml` เพื่อดึงข้อความจาก `<w:p>` และ `<w:tbl>`
///
/// - ย่อหน้าปกติใน `word/document.xml` จะได้ `SectionType::Body`
/// - แต่ละแถว `<w:tr>` ของตารางใน `word/document.xml` จะรวมทุกเซลล์ `<w:tc>` คั่นด้วย `" | "`
///   เป็น 1 [`DocumentBlock`] ชนิด `SectionType::Table` เพื่อให้ป้ายกำกับ (เช่น "รวมทั้งสิ้น")
///   อยู่บริบทเดียวกับตัวเลขในเซลล์ข้างเคียง
/// - รองรับตารางซ้อนตาราง (Nested Tables) และ Textbox ซ้อนย่อหน้าด้วย Stack
fn parse_ooxml_part(
    xml: &str,
    default_section: SectionType,
    source_part: &str,
    blocks: &mut Vec<DocumentBlock>,
) -> Result<(), DocxParseError> {
    let mut reader = Reader::from_str(xml);
    // ห้าม trim_text(true) เด็ดขาด เพราะ Word เก็บช่องว่างสำคัญไว้ใน <w:t xml:space="preserve">
    reader.config_mut().trim_text(false);

    let table_section = match default_section {
        SectionType::Body => SectionType::Table,
        other => other,
    };

    let mut buf = Vec::with_capacity(4096);
    let mut skip_depth: usize = 0;
    let mut in_text_tag = false;

    // Stack สำหรับย่อหน้า (รองรับ <w:txbxContent><w:p> ซ้อนใน <w:p>)
    let mut para_stack: Vec<String> = Vec::new();
    // Stack สำหรับแถวตาราง <w:tr> -> เก็บข้อความของแต่ละเซลล์ <w:tc>
    let mut row_stack: Vec<Vec<String>> = Vec::new();
    // Stack สำหรับเซลล์ตาราง <w:tc> -> เก็บย่อหน้าย่อยภายในเซลล์นั้น
    let mut cell_stack: Vec<Vec<String>> = Vec::new();

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Eof) => break,

            Ok(Event::Start(e)) => {
                let name = e.name();
                let raw = name.as_ref();

                if is_skipped_container(raw) {
                    skip_depth += 1;
                } else if skip_depth == 0 {
                    if is_word_tag(raw, b"w:tr", b"tr") {
                        row_stack.push(Vec::new());
                    } else if is_word_tag(raw, b"w:tc", b"tc") {
                        cell_stack.push(Vec::new());
                    } else if is_word_tag(raw, b"w:p", b"p") {
                        para_stack.push(String::new());
                    } else if is_word_tag(raw, b"w:t", b"t") {
                        in_text_tag = true;
                    }
                }
            }

            Ok(Event::Empty(e)) => {
                if skip_depth == 0 {
                    let name = e.name();
                    let raw = name.as_ref();
                    if is_word_tag(raw, b"w:tab", b"tab")
                        || is_word_tag(raw, b"w:br", b"br")
                        || is_word_tag(raw, b"w:cr", b"cr")
                    {
                        if let Some(current_para) = para_stack.last_mut() {
                            current_para.push(' ');
                        }
                    } else if is_word_tag(raw, b"w:noBreakHyphen", b"noBreakHyphen") {
                        if let Some(current_para) = para_stack.last_mut() {
                            current_para.push('-');
                        }
                    }
                }
            }

            Ok(Event::Text(e)) => {
                if skip_depth == 0 && in_text_tag {
                    let bytes: &[u8] = e.as_ref();
                    let raw_text =
                        std::str::from_utf8(bytes).map_err(|err| DocxParseError::Xml {
                            part: source_part.to_string(),
                            message: format!("UTF-8 decode error: {err}"),
                        })?;
                    let unescaped = quick_xml::escape::unescape(raw_text).map_err(|err| {
                        DocxParseError::Xml {
                            part: source_part.to_string(),
                            message: format!("XML entity unescape error: {err}"),
                        }
                    })?;
                    if let Some(current_para) = para_stack.last_mut() {
                        current_para.push_str(&unescaped);
                    }
                }
            }

            Ok(Event::CData(e)) => {
                if skip_depth == 0 && in_text_tag {
                    let bytes: &[u8] = e.as_ref();
                    let raw_text =
                        std::str::from_utf8(bytes).map_err(|err| DocxParseError::Xml {
                            part: source_part.to_string(),
                            message: format!("UTF-8 decode error in CDATA: {err}"),
                        })?;
                    if let Some(current_para) = para_stack.last_mut() {
                        current_para.push_str(raw_text);
                    }
                }
            }

            Ok(Event::End(e)) => {
                let name = e.name();
                let raw = name.as_ref();

                if is_skipped_container(raw) {
                    skip_depth = skip_depth.saturating_sub(1);
                } else if skip_depth == 0 {
                    if is_word_tag(raw, b"w:t", b"t") {
                        in_text_tag = false;
                    } else if is_word_tag(raw, b"w:p", b"p") {
                        if let Some(raw_para) = para_stack.pop() {
                            let cleaned = clean_block_text(&raw_para);
                            if !cleaned.is_empty() {
                                if let Some(current_cell) = cell_stack.last_mut() {
                                    current_cell.push(cleaned);
                                } else {
                                    blocks.push(DocumentBlock {
                                        index: blocks.len(),
                                        section_type: default_section,
                                        text: cleaned,
                                        source_part: source_part.to_string(),
                                    });
                                }
                            }
                        }
                    } else if is_word_tag(raw, b"w:tc", b"tc") {
                        if let Some(cell_paras) = cell_stack.pop() {
                            let cell_text = cell_paras.join(" ");
                            if !cell_text.is_empty() {
                                if let Some(current_row) = row_stack.last_mut() {
                                    current_row.push(cell_text);
                                }
                            }
                        }
                    } else if is_word_tag(raw, b"w:tr", b"tr") {
                        if let Some(row_cells) = row_stack.pop() {
                            let row_text = row_cells.join(" | ");
                            if !row_text.is_empty() {
                                blocks.push(DocumentBlock {
                                    index: blocks.len(),
                                    section_type: table_section,
                                    text: row_text,
                                    source_part: source_part.to_string(),
                                });
                            }
                        }
                    }
                }
            }

            Err(err) => {
                return Err(DocxParseError::Xml {
                    part: source_part.to_string(),
                    message: format!("pos {}: {err}", reader.buffer_position()),
                });
            }

            _ => {}
        }

        buf.clear();
    }

    Ok(())
}

#[inline]
fn is_word_tag(raw: &[u8], prefixed: &[u8], unprefixed: &[u8]) -> bool {
    raw == prefixed || raw == unprefixed
}

/// แท็ก OOXML ที่ไม่ควรนำข้อความมาตรวจ (ข้อความที่ลบใน Track Changes, รหัสฟิลด์, และกล่องข้อความซ้ำ)
#[inline]
fn is_skipped_container(raw: &[u8]) -> bool {
    matches!(
        raw,
        b"w:del" | b"del" | b"w:instrText" | b"instrText" | b"mc:Fallback" | b"Fallback"
    )
}

/// ทำความสะอาดช่องว่างส่วนเกินและอักขระล่องหน (Zero-Width Space / BOM) โดยคงช่องว่างที่จำเป็นไว้
fn clean_block_text(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut prev_was_space = false;

    for ch in input.chars() {
        match ch {
            // ลบอักขระล่องหนที่มักติดมาจากการคัดลอกเอกสาร Word / PDF
            '\u{200B}' | '\u{FEFF}' | '\u{00AD}' => {}
            // แปลง Non-Breaking Space / Tab / Newline เป็นช่องว่างเดียว
            '\u{00A0}' | '\t' | '\n' | '\r' | ' ' => {
                if !prev_was_space && !out.is_empty() {
                    out.push(' ');
                    prev_was_space = true;
                }
            }
            _ => {
                out.push(ch);
                prev_was_space = false;
            }
        }
    }

    while out.ends_with(' ') {
        out.pop();
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use zip::write::SimpleFileOptions;
    use zip::{CompressionMethod, ZipWriter};

    /// สร้างไฟล์ `.docx` จำลองในหน่วยความจำสำหรับทดสอบ
    fn build_synthetic_docx(entries: &[(&str, &str)]) -> Vec<u8> {
        let mut cursor = Cursor::new(Vec::new());
        {
            let mut writer = ZipWriter::new(&mut cursor);
            let options =
                SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
            for (name, content) in entries {
                writer.start_file(*name, options).expect("start zip entry");
                writer
                    .write_all(content.as_bytes())
                    .expect("write xml content");
            }
            writer.finish().expect("finish zip");
        }
        cursor.into_inner()
    }

    #[test]
    fn parses_headers_body_tables_and_footers_in_order() {
        let header_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
            <w:hdr xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
                <w:p><w:r><w:t>บันทึกข้อความ ศูนย์ส่งเสริมการเรียนรู้ระดับอำเภอเสนา</w:t></w:r></w:p>
            </w:hdr>"#;

        let document_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
            <w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
                <w:body>
                    <w:p>
                        <w:r><w:t>ขออนุมัติงบประมาณ</w:t></w:r>
                        <w:r><w:t xml:space="preserve"> จำนวน </w:t></w:r>
                        <w:r><w:t>๑๕,๐๐๐ บาท &amp; ค่าใช้จ่ายอื่น</w:t></w:r>
                    </w:p>
                    <w:tbl>
                        <w:tr>
                            <w:tc><w:p><w:r><w:t>รายการ</w:t></w:r></w:p></w:tc>
                            <w:tc><w:p><w:r><w:t>จำนวนเงิน</w:t></w:r></w:p></w:tc>
                        </w:tr>
                        <w:tr>
                            <w:tc><w:p><w:r><w:t>รวมทั้งสิ้น</w:t></w:r></w:p></w:tc>
                            <w:tc><w:p><w:r><w:t>15,000 บาท (หนึ่งหมื่นห้าพันบาทถ้วน)</w:t></w:r></w:p></w:tc>
                        </w:tr>
                    </w:tbl>
                    <w:p><w:r><w:t>จึงเรียนมาเพื่อโปรดพิจารณา</w:t></w:r></w:p>
                </w:body>
            </w:document>"#;

        let footer_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
            <w:ftr xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
                <w:p><w:r><w:t>ปีงบประมาณ 2569</w:t></w:r></w:p>
            </w:ftr>"#;

        let docx_bytes = build_synthetic_docx(&[
            ("word/footer1.xml", footer_xml),
            ("word/document.xml", document_xml),
            ("word/header1.xml", header_xml),
        ]);

        let blocks = parse_docx_bytes(&docx_bytes).expect("parse synthetic docx");

        assert_eq!(blocks.len(), 6);
        assert_eq!(blocks[0].index, 0);
        assert_eq!(blocks[0].section_type, SectionType::Header);
        assert_eq!(
            blocks[0].text,
            "บันทึกข้อความ ศูนย์ส่งเสริมการเรียนรู้ระดับอำเภอเสนา"
        );

        assert_eq!(blocks[1].section_type, SectionType::Body);
        assert_eq!(
            blocks[1].text,
            "ขออนุมัติงบประมาณ จำนวน ๑๕,๐๐๐ บาท & ค่าใช้จ่ายอื่น"
        );

        assert_eq!(blocks[2].section_type, SectionType::Table);
        assert_eq!(blocks[2].text, "รายการ | จำนวนเงิน");

        assert_eq!(blocks[3].section_type, SectionType::Table);
        assert_eq!(
            blocks[3].text,
            "รวมทั้งสิ้น | 15,000 บาท (หนึ่งหมื่นห้าพันบาทถ้วน)"
        );

        assert_eq!(blocks[4].section_type, SectionType::Body);
        assert_eq!(blocks[4].text, "จึงเรียนมาเพื่อโปรดพิจารณา");

        assert_eq!(blocks[5].section_type, SectionType::Footer);
        assert_eq!(blocks[5].text, "ปีงบประมาณ 2569");
    }

    #[test]
    fn ignores_tracked_deletions_field_codes_and_mc_fallback() {
        let document_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
            <w:document
                xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"
                xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006">
                <w:body>
                    <w:p>
                        <w:r><w:t>ปีงบประมาณ </w:t></w:r>
                        <w:del><w:r><w:delText>2568</w:delText></w:r></w:del>
                        <w:ins><w:r><w:t>2569</w:t></w:r></w:ins>
                        <w:r><w:instrText> PAGE \* MERGEFORMAT </w:instrText></w:r>
                    </w:p>
                    <mc:AlternateContent>
                        <mc:Choice>
                            <w:p><w:r><w:t>ข้อความในกล่องข้อความ</w:t></w:r></w:p>
                        </mc:Choice>
                        <mc:Fallback>
                            <w:p><w:r><w:t>ข้อความในกล่องข้อความ</w:t></w:r></w:p>
                        </mc:Fallback>
                    </mc:AlternateContent>
                </w:body>
            </w:document>"#;

        let docx_bytes = build_synthetic_docx(&[("word/document.xml", document_xml)]);
        let blocks = parse_docx_bytes(&docx_bytes).expect("parse docx with tracked changes");

        assert_eq!(blocks.len(), 2);
        assert_eq!(blocks[0].text, "ปีงบประมาณ 2569");
        assert_eq!(blocks[1].text, "ข้อความในกล่องข้อความ");
    }

    #[test]
    fn rejects_word_temporary_lock_filename() {
        let err = parse_docx_with_retries(Path::new("/tmp/~$รายงานสรุปงบประมาณ.docx"), 0)
            .expect_err("should reject ~$ lock file");
        assert!(matches!(err, DocxParseError::TemporaryLockFile(_)));
    }
}
