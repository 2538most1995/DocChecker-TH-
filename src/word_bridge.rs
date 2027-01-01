//! macOS AppleScript Bridge สำหรับเชื่อมต่อกับ Microsoft Word อย่างแม่นยำระดับคำ
//!
//! รองรับเอกสาร Microsoft Word **ทุกรูปแบบ** ที่เปิดทำงานอยู่:
//! 1. ไฟล์บนเครื่อง (Local Disk `.docx`) -> โหมด OOXML Sync (Cmd+S)
//! 2. ไฟล์ที่เปิดจาก **OneDrive / SharePoint URL** (`https://d.docs.live.net/...`, `https://*.sharepoint.com/...`) ->
//!    แปลง URL หาไฟล์ Local Synced ใน `~/Library/CloudStorage/OneDrive*` และ `~/OneDrive*` อัตโนมัติ!
//! 3. ไฟล์ Cloud-Only หรือเอกสารใหม่ที่ยังไม่ได้ Save (`Document1`) ->
//!    Fallback ดึงข้อความ Header / Body / Table / Footer สดจาก Microsoft Word โดยตรง!
//!
//! พร้อม `jump_to_text` และ `replace_text_in_word` ที่ไฮไลต์/แก้ **เฉพาะคำและลำดับ `occurrence_index` ที่ต้องการเท่านั้น**

use crate::docx_parser::{DocumentBlock, SectionType};
use crate::universal_parser::DocumentFormat;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
#[cfg(target_os = "macos")]
use std::process::Command;
use thiserror::Error;

#[cfg(target_os = "windows")]
#[path = "word_bridge_win.rs"]
mod win_bridge;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JumpStatus {
    Found,
    Replaced,
    NotFound,
    WordNotRunning,
    NoActiveDocument,
    UnsupportedPlatform,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JumpResult {
    pub status: JumpStatus,
    pub query_used: String,
    pub message: String,
}

/// แอปพลิเคชันต้นทางที่ DocChecker TH เชื่อมต่อแบบเรียลไทม์บน macOS
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActiveAppKind {
    MicrosoftWord,
    MicrosoftExcel,
    MicrosoftPowerPoint,
    PreviewPdf,
    ApplePages,
    AppleNumbers,
}

impl ActiveAppKind {
    pub fn display_name(self) -> &'static str {
        match self {
            ActiveAppKind::MicrosoftWord => "Microsoft Word",
            ActiveAppKind::MicrosoftExcel => "Microsoft Excel",
            ActiveAppKind::MicrosoftPowerPoint => "Microsoft PowerPoint",
            ActiveAppKind::PreviewPdf => "Preview (PDF)",
            ActiveAppKind::ApplePages => "Apple Pages",
            ActiveAppKind::AppleNumbers => "Apple Numbers",
        }
    }

    pub fn default_format(self) -> DocumentFormat {
        match self {
            ActiveAppKind::MicrosoftWord => DocumentFormat::WordDocx,
            ActiveAppKind::MicrosoftExcel => DocumentFormat::ExcelWorkbook,
            ActiveAppKind::MicrosoftPowerPoint => DocumentFormat::PowerPointPptx,
            ActiveAppKind::PreviewPdf => DocumentFormat::PdfDocument,
            ActiveAppKind::ApplePages => DocumentFormat::ApplePages,
            ActiveAppKind::AppleNumbers => DocumentFormat::AppleNumbers,
        }
    }
}

/// เอกสารที่ตรวจพบจากแอปที่กำลังเปิดทำงานอยู่ (Word / Excel / PowerPoint / Preview / Pages / Numbers)
#[derive(Debug, Clone)]
pub enum ActiveOfficeDocument {
    LocalFile {
        app: ActiveAppKind,
        path: PathBuf,
        display_name: String,
        source_key: String,
        via_onedrive: bool,
        has_unsaved_edits: bool,
    },
    LiveUnsavedOrCloud {
        app: ActiveAppKind,
        display_name: String,
        source_key: String,
    },
}

/// ข้อมูลเอกสารที่กำลังเปิดใช้งานอยู่ใน Microsoft Word
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ActiveWordDocument {
    /// พาธไฟล์ `.docx` บนดิสก์ (รวมถึงไฟล์ OneDrive/SharePoint ที่ซิงก์ลงเครื่องแล้ว) -> ใช้ OOXML Sync (Cmd+S)
    LocalFile {
        path: PathBuf,
        display_name: String,
        source_key: String,
        via_onedrive: bool,
        has_unsaved_edits: bool,
    },
    /// เอกสาร Cloud-Only หรือเอกสารใหม่ที่ยังไม่ได้บันทึก -> ดึงข้อความสดจาก Word โดยตรง
    LiveUnsavedOrCloud {
        display_name: String,
        source_key: String,
    },
}

#[derive(Debug, Error)]
pub enum WordBridgeError {
    #[error("ไม่สามารถเรียกใช้ osascript ได้: {0}")]
    CommandFailed(#[from] std::io::Error),

    #[error("ไม่สามารถเชื่อมต่อ Microsoft Word (โปรดอนุญาต Automation ใน System Settings > Privacy & Security > Automation): {0}")]
    AppleScriptError(String),
}

/// ค้นหาและเลือก (Highlight) เฉพาะข้อความเป้าหมายในตำแหน่ง `targetOcc` (1-based)
#[cfg(target_os = "macos")]
const JUMP_EXACT_APPLESCRIPT: &str = r#"
on jumpInMainStory(searchText, targetOcc)
    tell application "Microsoft Word"
        try
            set seek view of view of active window to seek main document
        end try
        set startRng to create range active document start 0 end 0
        select startRng
        set foundCount to 0
        repeat targetOcc times
            set selFind to find object of selection
            clear formatting selFind
            set ok to execute find selFind find text searchText match case false match forward true wrap find find stop
            if ok then
                set foundCount to foundCount + 1
            else
                exit repeat
            end if
        end repeat
        if foundCount > 0 then
            activate
            return "FOUND_BODY"
        end if
    end tell
    return ""
end jumpInMainStory

on jumpInHeaderFooter(searchText, targetKind, targetOcc)
    tell application "Microsoft Word"
        set secCount to count of sections of active document
        set foundCount to 0
        repeat with sIdx from 1 to secCount
            set sec to section sIdx of active document
            repeat with hfIdx in {header footer primary, header footer first page, header footer even pages}
                if targetKind is "header" or targetKind is "any" then
                    try
                        set hdrRange to text object of (get header sec index hfIdx)
                        if (content of hdrRange) contains searchText then
                            set view type of view of active window to print view
                            set seek view of view of active window to seek current page header
                            select hdrRange
                            collapse range text object of selection direction collapse start
                            repeat targetOcc times
                                set selFind to find object of selection
                                clear formatting selFind
                                if execute find selFind find text searchText match case false match forward true wrap find find stop then
                                    set foundCount to foundCount + 1
                                    if foundCount is targetOcc then
                                        activate
                                        return "FOUND_HEADER"
                                    end if
                                else
                                    exit repeat
                                end if
                            end repeat
                            if foundCount > 0 then
                                activate
                                return "FOUND_HEADER"
                            end if
                        end if
                    end try
                end if
                if targetKind is "footer" or targetKind is "any" then
                    try
                        set ftrRange to text object of (get footer sec index hfIdx)
                        if (content of ftrRange) contains searchText then
                            set view type of view of active window to print view
                            set seek view of view of active window to seek current page footer
                            select ftrRange
                            collapse range text object of selection direction collapse start
                            repeat targetOcc times
                                set selFind to find object of selection
                                clear formatting selFind
                                if execute find selFind find text searchText match case false match forward true wrap find find stop then
                                    set foundCount to foundCount + 1
                                    if foundCount is targetOcc then
                                        activate
                                        return "FOUND_FOOTER"
                                    end if
                                else
                                    exit repeat
                                end if
                            end repeat
                            if foundCount > 0 then
                                activate
                                return "FOUND_FOOTER"
                            end if
                        end if
                    end try
                end if
            end repeat
        end repeat
    end tell
    return ""
end jumpInHeaderFooter

on run argv
    set searchText to item 1 of argv
    set sectionHint to ""
    set targetOcc to 1
    if (count of argv) >= 2 then set sectionHint to item 2 of argv
    if (count of argv) >= 3 then
        try
            set targetOcc to (item 3 of argv) as integer
            if targetOcc < 1 then set targetOcc to 1
        end try
    end if
    if application "Microsoft Word" is not running then return "NOT_RUNNING"
    tell application "Microsoft Word"
        if (count of documents) is 0 then return "NO_DOCUMENT"
    end tell

    if sectionHint is "header" or sectionHint is "footer" then
        set hfRes to my jumpInHeaderFooter(searchText, sectionHint, targetOcc)
        if hfRes is not "" then return hfRes
        set bodyRes to my jumpInMainStory(searchText, targetOcc)
        if bodyRes is not "" then return bodyRes
        return "NOT_FOUND"
    else
        set bodyRes to my jumpInMainStory(searchText, targetOcc)
        if bodyRes is not "" then return bodyRes
        set hfRes to my jumpInHeaderFooter(searchText, "any", targetOcc)
        if hfRes is not "" then return hfRes
        return "NOT_FOUND"
    end if
end run
"#;

/// แทนที่เฉพาะตำแหน่ง `targetOcc` ใน Microsoft Word (คง Cmd+Z Undo ไว้ครบถ้วน)
#[cfg(target_os = "macos")]
const REPLACE_EXACT_APPLESCRIPT: &str = r#"
on replaceInMainStory(searchText, replaceText, targetOcc)
    tell application "Microsoft Word"
        try
            set seek view of view of active window to seek main document
        end try
        set startRng to create range active document start 0 end 0
        select startRng
        set foundCount to 0
        repeat targetOcc times
            set selFind to find object of selection
            clear formatting selFind
            set ok to execute find selFind find text searchText match case false match forward true wrap find find stop
            if ok then
                set foundCount to foundCount + 1
            else
                exit repeat
            end if
        end repeat
        if foundCount > 0 then
            set content of text object of selection to replaceText
            activate
            return "REPLACED"
        end if
    end tell
    return ""
end replaceInMainStory

on replaceInHeaderFooter(searchText, replaceText, targetKind, targetOcc)
    tell application "Microsoft Word"
        set secCount to count of sections of active document
        repeat with sIdx from 1 to secCount
            set sec to section sIdx of active document
            repeat with hfIdx in {header footer primary, header footer first page, header footer even pages}
                if targetKind is "header" or targetKind is "any" then
                    try
                        set hdrRange to text object of (get header sec index hfIdx)
                        if (content of hdrRange) contains searchText then
                            set view type of view of active window to print view
                            set seek view of view of active window to seek current page header
                            select hdrRange
                            collapse range text object of selection direction collapse start
                            set foundCount to 0
                            repeat targetOcc times
                                set selFind to find object of selection
                                clear formatting selFind
                                if execute find selFind find text searchText match case false match forward true wrap find find stop then
                                    set foundCount to foundCount + 1
                                else
                                    exit repeat
                                end if
                            end repeat
                            if foundCount > 0 then
                                set content of text object of selection to replaceText
                                activate
                                return "REPLACED"
                            end if
                        end if
                    end try
                end if
                if targetKind is "footer" or targetKind is "any" then
                    try
                        set ftrRange to text object of (get footer sec index hfIdx)
                        if (content of ftrRange) contains searchText then
                            set view type of view of active window to print view
                            set seek view of view of active window to seek current page footer
                            select ftrRange
                            collapse range text object of selection direction collapse start
                            set foundCount to 0
                            repeat targetOcc times
                                set selFind to find object of selection
                                clear formatting selFind
                                if execute find selFind find text searchText match case false match forward true wrap find find stop then
                                    set foundCount to foundCount + 1
                                else
                                    exit repeat
                                end if
                            end repeat
                            if foundCount > 0 then
                                set content of text object of selection to replaceText
                                activate
                                return "REPLACED"
                            end if
                        end if
                    end try
                end if
            end repeat
        end repeat
    end tell
    return ""
end replaceInHeaderFooter

on run argv
    set searchText to item 1 of argv
    set replaceText to item 2 of argv
    set sectionHint to ""
    set targetOcc to 1
    if (count of argv) >= 3 then set sectionHint to item 3 of argv
    if (count of argv) >= 4 then
        try
            set targetOcc to (item 4 of argv) as integer
            if targetOcc < 1 then set targetOcc to 1
        end try
    end if
    if application "Microsoft Word" is not running then return "NOT_RUNNING"
    tell application "Microsoft Word"
        if (count of documents) is 0 then return "NO_DOCUMENT"
    end tell

    if sectionHint is "header" or sectionHint is "footer" then
        set res to my replaceInHeaderFooter(searchText, replaceText, sectionHint, targetOcc)
        if res is not "" then return res
        set res2 to my replaceInMainStory(searchText, replaceText, targetOcc)
        if res2 is not "" then return res2
        return "NOT_FOUND"
    else
        set res to my replaceInMainStory(searchText, replaceText, targetOcc)
        if res is not "" then return res
        set res2 to my replaceInHeaderFooter(searchText, replaceText, "any", targetOcc)
        if res2 is not "" then return res2
        return "NOT_FOUND"
    end if
end run
"#;

/// ดึงชื่อไฟล์, สถานะ saved, และ Full Name (POSIX / HFS / OneDrive URL) ของเอกสารที่เปิดอยู่ใน Microsoft Word
#[cfg(target_os = "macos")]
const ACTIVE_DOC_INFO_APPLESCRIPT: &str = r#"
if application "Microsoft Word" is not running then
    return "NOT_RUNNING"
end if
tell application "Microsoft Word"
    if (count of documents) is 0 then
        return "NO_DOCUMENT"
    end if
    set docName to name of active document
    set fullPath to full name of active document
    set isSaved to true
    try
        set isSaved to saved of active document
    end try
    set dirtyPrefix to ""
    if isSaved is false then set dirtyPrefix to "DIRTY_"
    if fullPath starts with "http://" or fullPath starts with "https://" then
        return dirtyPrefix & "CLOUD|" & docName & "|" & fullPath
    end if
    if fullPath starts with "/" then
        return dirtyPrefix & "PATH|" & docName & "|" & fullPath
    end if
    if fullPath contains ":" then
        try
            return dirtyPrefix & "PATH|" & docName & "|" & (POSIX path of fullPath)
        on error
            return "UNSAVED|" & docName & "|" & fullPath
        end try
    end if
    return "UNSAVED|" & docName & "|" & fullPath
end tell
"#;

/// Fallback ดึงข้อความสด (Header / Body / Footer) จาก Microsoft Word กรณีไฟล์ Cloud-Only หรือยังไม่ได้บันทึก
#[cfg(target_os = "macos")]
const EXTRACT_LIVE_WORD_TEXT_APPLESCRIPT: &str = r#"
if application "Microsoft Word" is not running then return "NOT_RUNNING"
tell application "Microsoft Word"
    if (count of documents) is 0 then return "NO_DOCUMENT"
    set outText to ""
    try
        set secCount to count of sections of active document
        repeat with sIdx from 1 to secCount
            set sec to section sIdx of active document
            try
                set hTxt to content of text object of (get header sec index header footer primary)
                if hTxt is not "" then
                    set outText to outText & "<<<HDR>>>" & hTxt & linefeed
                end if
            end try
        end repeat
    end try
    set bTxt to content of text object of active document
    set outText to outText & "<<<BODY>>>" & bTxt & linefeed
    try
        set secCount to count of sections of active document
        repeat with sIdx from 1 to secCount
            set sec to section sIdx of active document
            try
                set fTxt to content of text object of (get footer sec index header footer primary)
                if fTxt is not "" then
                    set outText to outText & "<<<FTR>>>" & fTxt & linefeed
                end if
            end try
        end repeat
    end try
    return outText
end tell
"#;

/// ตรวจสอบเอกสารที่กำลังเปิดอยู่ใน Microsoft Word พร้อมแปลง OneDrive/SharePoint URL -> Local Synced Path อัตโนมัติ
pub fn get_active_word_document() -> Result<Option<ActiveWordDocument>, WordBridgeError> {
    #[cfg(target_os = "windows")]
    {
        return win_bridge::get_active_word_document_win();
    }

    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        return Ok(None);
    }

    #[cfg(target_os = "macos")]
    {
        let output = Command::new("osascript")
            .arg("-e")
            .arg(ACTIVE_DOC_INFO_APPLESCRIPT)
            .output()?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
            return Err(WordBridgeError::AppleScriptError(stderr));
        }

        let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
        if stdout == "NOT_RUNNING" || stdout == "NO_DOCUMENT" || stdout.is_empty() {
            return Ok(None);
        }

        let mut parts = stdout.splitn(3, '|');
        let raw_kind = parts.next().unwrap_or("");
        let doc_name = parts.next().unwrap_or("document.docx").trim().to_string();
        let raw_loc = parts.next().unwrap_or("").trim().to_string();

        let (has_unsaved_edits, kind) = if let Some(rest) = raw_kind.strip_prefix("DIRTY_") {
            (true, rest)
        } else {
            (false, raw_kind)
        };

        match kind {
            "PATH" => {
                let p = PathBuf::from(&raw_loc);
                if p.exists() {
                    Ok(Some(ActiveWordDocument::LocalFile {
                        path: p,
                        display_name: doc_name,
                        source_key: raw_loc,
                        via_onedrive: false,
                        has_unsaved_edits,
                    }))
                } else {
                    Ok(Some(ActiveWordDocument::LiveUnsavedOrCloud {
                        display_name: doc_name,
                        source_key: raw_loc,
                    }))
                }
            }
            "CLOUD" => {
                if let Some(local_path) = resolve_cloud_url_to_local_path(&raw_loc, &doc_name) {
                    Ok(Some(ActiveWordDocument::LocalFile {
                        path: local_path,
                        display_name: doc_name,
                        source_key: raw_loc,
                        via_onedrive: true,
                        has_unsaved_edits,
                    }))
                } else {
                    Ok(Some(ActiveWordDocument::LiveUnsavedOrCloud {
                        display_name: doc_name,
                        source_key: raw_loc,
                    }))
                }
            }
            "UNSAVED" => Ok(Some(ActiveWordDocument::LiveUnsavedOrCloud {
                display_name: doc_name,
                source_key: raw_loc,
            })),
            _ => Ok(None),
        }
    }
}

/// ดึง `Vec<DocumentBlock>` สดจาก Microsoft Word (ใช้เมื่อเอกสารเป็น Cloud-Only หรือยังไม่ได้บันทึกเป็น `.docx` บนดิสก์)
pub fn extract_live_blocks_from_word() -> Result<Vec<DocumentBlock>, WordBridgeError> {
    #[cfg(target_os = "windows")]
    {
        return win_bridge::extract_live_blocks_from_word_win(None);
    }

    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        return Ok(Vec::new());
    }

    #[cfg(target_os = "macos")]
    {
        let output = Command::new("osascript")
            .arg("-e")
            .arg(EXTRACT_LIVE_WORD_TEXT_APPLESCRIPT)
            .output()?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
            return Err(WordBridgeError::AppleScriptError(stderr));
        }

        let stdout = String::from_utf8_lossy(&output.stdout);
        if stdout.trim() == "NOT_RUNNING" || stdout.trim() == "NO_DOCUMENT" {
            return Ok(Vec::new());
        }

        Ok(parse_live_word_dump(&stdout))
    }
}

pub(crate) fn parse_live_word_dump(raw: &str) -> Vec<DocumentBlock> {
    let mut blocks = Vec::new();
    let mut current_section = SectionType::Body;
    let mut current_source = "word/live-body";

    // แปลงตัวจบเซลล์ตารางของ Word (`\r\u{0007}` / `\n\u{0007}`) เป็น sentinel `\u{001E}`
    // เพื่อรักษาโครงสร้างแถวตาราง `SectionType::Table` คั่นด้วย ` | ` และรวมข้อความหลายบรรทัดในเซลล์เดียว
    let marked = raw
        .replace("\r\n\u{0007}", "\u{001E}")
        .replace("\r\u{0007}", "\u{001E}")
        .replace("\n\u{0007}", "\u{001E}")
        .replace('\u{0007}', "\u{001E}");

    let push_para = |blocks: &mut Vec<DocumentBlock>, sec: SectionType, src: &str, text: &str| {
        let cleaned: String = text
            .chars()
            .filter(|&c| !matches!(c, '\u{200B}' | '\u{FEFF}' | '\u{000C}'))
            .collect();
        let norm = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
        if !norm.is_empty() {
            let idx = blocks.len();
            blocks.push(DocumentBlock {
                index: idx,
                section_type: sec,
                text: norm,
                source_part: src.to_string(),
            });
        }
    };

    // แยกตาม Header/Body/Footer markers ก่อน
    let mut chunks: Vec<(SectionType, &str, String)> = Vec::new();
    let mut cur_buf = String::new();
    for line in marked.split('\n') {
        if let Some(rest) = line.strip_prefix("<<<HDR>>>") {
            if !cur_buf.is_empty() {
                chunks.push((current_section, current_source, std::mem::take(&mut cur_buf)));
            }
            current_section = SectionType::Header;
            current_source = "word/live-header";
            cur_buf.push_str(rest);
        } else if let Some(rest) = line.strip_prefix("<<<BODY>>>") {
            if !cur_buf.is_empty() {
                chunks.push((current_section, current_source, std::mem::take(&mut cur_buf)));
            }
            current_section = SectionType::Body;
            current_source = "word/live-body";
            cur_buf.push_str(rest);
        } else if let Some(rest) = line.strip_prefix("<<<FTR>>>") {
            if !cur_buf.is_empty() {
                chunks.push((current_section, current_source, std::mem::take(&mut cur_buf)));
            }
            current_section = SectionType::Footer;
            current_source = "word/live-footer";
            cur_buf.push_str(rest);
        } else {
            if !cur_buf.is_empty() {
                cur_buf.push('\r');
            }
            cur_buf.push_str(line);
        }
    }
    if !cur_buf.is_empty() {
        chunks.push((current_section, current_source, cur_buf));
    }

    for (sec, src, chunk) in chunks {
        if !chunk.contains('\u{001E}') {
            for seg in chunk.split(['\r', '\n', '\u{000B}']) {
                push_para(&mut blocks, sec, src, seg);
            }
            continue;
        }

        // มีตารางปะปน: `\u{001E}` = จบเซลล์, `\u{001E}\u{001E}` = จบแถวตาราง
        let mut row_cells: Vec<String> = Vec::new();
        let mut in_table = false;
        let parts: Vec<&str> = chunk.split('\u{001E}').collect();
        let last_idx = parts.len().saturating_sub(1);

        for (i, part) in parts.into_iter().enumerate() {
            if i == last_idx {
                // ส่วนหลัง `\u{001E}` ตัวสุดท้ายคือย่อหน้าปกติหลังตาราง
                if !row_cells.is_empty() {
                    let row_str = row_cells.join(" | ");
                    push_para(&mut blocks, SectionType::Table, src, &row_str);
                    row_cells.clear();
                }
                for seg in part.split(['\r', '\n', '\u{000B}']) {
                    push_para(&mut blocks, sec, src, seg);
                }
                break;
            }

            if part.is_empty() {
                // `\u{001E}\u{001E}` = จบแถวตาราง!
                if !row_cells.is_empty() {
                    let row_str = row_cells.join(" | ");
                    push_para(&mut blocks, SectionType::Table, src, &row_str);
                    row_cells.clear();
                }
                continue;
            }

            if !in_table {
                // ถ้ามีหลายบรรทัดก่อนเข้าเซลล์แรกของตาราง ให้ปล่อยบรรทัดก่อนหน้าเป็น Body แล้วเอาบรรทัดสุดท้ายเป็นเซลล์แรก
                let lines: Vec<&str> = part.split(['\r', '\n', '\u{000B}']).collect();
                if lines.len() > 1 {
                    for &pre in &lines[..lines.len() - 1] {
                        push_para(&mut blocks, sec, src, pre);
                    }
                }
                let cell_txt = lines
                    .last()
                    .copied()
                    .unwrap_or("")
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" ");
                if !cell_txt.is_empty() {
                    row_cells.push(cell_txt);
                }
                in_table = true;
            } else {
                // อยู่ในตารางแล้ว: หากขึ้นแถวใหม่ (row_cells ว่าง) แต่มีบรรทัดปกติคั่นระหว่างตาราง 2 อัน
                if row_cells.is_empty() {
                    let lines: Vec<&str> = part.split(['\r', '\n', '\u{000B}']).collect();
                    // ถ้ายาวกว่า 4 บรรทัด มักเป็นเนื้อหาคั่นระหว่างตาราง (เช่น ย่อหน้า + ใบรับรองถัดไป)
                    if lines.len() > 4 {
                        for &pre in &lines[..lines.len() - 1] {
                            push_para(&mut blocks, sec, src, pre);
                        }
                        let cell_txt = lines
                            .last()
                            .copied()
                            .unwrap_or("")
                            .split_whitespace()
                            .collect::<Vec<_>>()
                            .join(" ");
                        if !cell_txt.is_empty() {
                            row_cells.push(cell_txt);
                        }
                    } else {
                        // เซลล์แรกของแถวตารางที่มีหลายบรรทัด เช่น "๒๒\rมิถุนายน\r๒๕๖๙"
                        let cell_txt = part.split_whitespace().collect::<Vec<_>>().join(" ");
                        if !cell_txt.is_empty() {
                            row_cells.push(cell_txt);
                        }
                    }
                } else {
                    let cell_txt = part.split_whitespace().collect::<Vec<_>>().join(" ");
                    if !cell_txt.is_empty() {
                        row_cells.push(cell_txt);
                    }
                }
            }
        }
        if !row_cells.is_empty() {
            let row_str = row_cells.join(" | ");
            push_para(&mut blocks, SectionType::Table, src, &row_str);
        }
    }

    blocks
}

/// แปลง OneDrive / SharePoint URL จาก Microsoft Word 365 เป็นพาธไฟล์จริงที่ซิงก์อยู่บน macOS
///
/// รองรับทั้ง:
/// - `https://d.docs.live.net/<cid>/<rel_path>` -> `~/Library/CloudStorage/OneDrive-Personal/<rel_path>`
/// - `https://<tenant>.sharepoint.com/personal/<user>/Documents/<rel_path>` -> `~/Library/CloudStorage/OneDrive-*/<rel_path>`
/// - `https://<tenant>.sharepoint.com/sites/<site>/Shared Documents/<rel_path>`
pub fn resolve_cloud_url_to_local_path(url: &str, file_name: &str) -> Option<PathBuf> {
    let home = PathBuf::from(std::env::var_os("HOME")?);
    let roots = collect_onedrive_roots(&home);
    if roots.is_empty() {
        return None;
    }

    let decoded_url = percent_decode_utf8(url);
    let candidates = extract_relative_paths_from_cloud_url(&decoded_url);

    // 1. ลองจับคู่ Relative Path ตรงเป๊ะในทุก OneDrive root ก่อน (แม่นยำ 100%)
    for root in &roots {
        for rel in &candidates {
            let full = root.join(rel);
            if full.is_file() {
                return Some(full);
            }
        }
    }

    // 2. Fallback: ค้นหาตามชื่อไฟล์ในโฟลเดอร์ OneDrive (จำกัดความลึก 5 ชั้นเพื่อความเร็ว)
    let clean_name = percent_decode_utf8(file_name);
    if !clean_name.is_empty() {
        for root in &roots {
            if let Some(found) = find_file_by_name_bounded(root, &clean_name, 5) {
                return Some(found);
            }
        }
    }

    None
}

fn collect_onedrive_roots(home: &Path) -> Vec<PathBuf> {
    let mut roots = Vec::new();

    // macOS File Provider (macOS 12–15 มาตรฐาน)
    let cloud_storage = home.join("Library/CloudStorage");
    if let Ok(entries) = fs::read_dir(&cloud_storage) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with("OneDrive") && entry.path().is_dir() {
                roots.push(entry.path());
            }
        }
    }

    // Legacy ~/OneDrive*
    if let Ok(entries) = fs::read_dir(home) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with("OneDrive") && entry.path().is_dir() {
                roots.push(entry.path());
            }
        }
    }

    roots
}

/// สกัด Relative Path ที่เป็นไปได้จาก OneDrive Personal / SharePoint URL
pub fn extract_relative_paths_from_cloud_url(decoded_url: &str) -> Vec<String> {
    let without_query = decoded_url.split('?').next().unwrap_or(decoded_url);
    let after_scheme = without_query
        .strip_prefix("https://")
        .or_else(|| without_query.strip_prefix("http://"))
        .unwrap_or(without_query);

    let mut segs = after_scheme.split('/');
    let host = segs.next().unwrap_or("").to_ascii_lowercase();
    let rest: Vec<&str> = segs.filter(|s| !s.is_empty()).collect();

    let mut candidates = Vec::new();

    // รูปแบบ OneDrive Personal: https://d.docs.live.net/<cid>/<folder>/.../<file.docx>
    if host.contains("docs.live.net") && rest.len() >= 2 {
        candidates.push(rest[1..].join("/"));
        if rest.len() >= 3 && rest[1].eq_ignore_ascii_case("Documents") {
            candidates.push(rest[2..].join("/"));
        }
    }

    // รูปแบบ OneDrive for Business / SharePoint: .../Documents/<path> หรือ .../Shared Documents/<path>
    for (idx, seg) in rest.iter().enumerate() {
        if seg.eq_ignore_ascii_case("Documents") || seg.eq_ignore_ascii_case("Shared Documents") {
            if idx + 1 < rest.len() {
                let sub = rest[idx + 1..].join("/");
                if !candidates.contains(&sub) {
                    candidates.push(sub);
                }
            }
            let with_docs = rest[idx..].join("/");
            if !candidates.contains(&with_docs) {
                candidates.push(with_docs);
            }
        }
    }

    // กรณีมี path ตรงๆ หลัง host
    if !rest.is_empty() {
        let joined = rest.join("/");
        if !candidates.contains(&joined) {
            candidates.push(joined);
        }
    }

    candidates
}

fn find_file_by_name_bounded(dir: &Path, target_name: &str, max_depth: usize) -> Option<PathBuf> {
    if max_depth == 0 {
        return None;
    }
    let entries = fs::read_dir(dir).ok()?;
    let mut subdirs = Vec::new();

    for entry in entries.flatten() {
        let path = entry.path();
        if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
            if name == target_name && path.is_file() {
                return Some(path);
            }
            if !name.starts_with('.') && path.is_dir() {
                subdirs.push(path);
            }
        }
    }

    for sub in subdirs {
        if let Some(found) = find_file_by_name_bounded(&sub, target_name, max_depth - 1) {
            return Some(found);
        }
    }
    None
}

/// ถอดรหัส Percent-Encoding (`%20`, `%E0%B8%...`) เป็นสตริง UTF-8 ภาษาไทยโดยไม่พึ่งพา Crate ภายนอก
pub fn percent_decode_utf8(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                out.push((hi << 4) | lo);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[inline]
fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// สั่ง Microsoft Word เลือกและเลื่อนเคอร์เซอร์ไปที่ **เฉพาะจุดที่ต้องแก้ไข** (ตาม `occurrence_index` 1-based)
pub fn jump_to_text(
    text: &str,
    section_hint: Option<&str>,
    occurrence_index: usize,
) -> Result<JumpResult, WordBridgeError> {
    #[cfg(target_os = "windows")]
    {
        let _ = section_hint;
        return win_bridge::jump_to_word_win(text, occurrence_index);
    }

    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let _ = (section_hint, occurrence_index);
        return Ok(JumpResult {
            status: JumpStatus::UnsupportedPlatform,
            query_used: text.to_string(),
            message: "ฟีเจอร์เชื่อมต่อ Microsoft Word รองรับบน macOS และ Windows".to_string(),
        });
    }

    #[cfg(target_os = "macos")]
    {
        let candidates = build_search_candidates(text);
        if candidates.is_empty() {
            return Ok(JumpResult {
                status: JumpStatus::NotFound,
                query_used: String::new(),
                message: "ไม่มีข้อความสำหรับค้นหา".to_string(),
            });
        }

        let hint = section_hint.unwrap_or("");
        let occ_str = occurrence_index.max(1).to_string();
        let mut last_query = candidates[0].clone();

        for query in candidates {
            last_query = query.clone();
            let output = Command::new("osascript")
                .arg("-e")
                .arg(JUMP_EXACT_APPLESCRIPT)
                .arg(&query)
                .arg(hint)
                .arg(&occ_str)
                .output()?;

            if !output.status.success() {
                let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
                return Err(WordBridgeError::AppleScriptError(stderr));
            }

            let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
            match stdout.as_str() {
                "FOUND_BODY" | "FOUND_HEADER" | "FOUND_FOOTER" => {
                    let loc = match stdout.as_str() {
                        "FOUND_HEADER" => "ในหัวกระดาษ",
                        "FOUND_FOOTER" => "ในท้ายกระดาษ",
                        _ => "ในเอกสาร Word",
                    };
                    return Ok(JumpResult {
                        status: JumpStatus::Found,
                        query_used: query,
                        message: format!(
                            "ไฮไลต์เฉพาะจุด \"{}\" {loc}แล้ว",
                            truncate_preview(&last_query, 24)
                        ),
                    });
                }
                "NOT_RUNNING" => {
                    return Ok(JumpResult {
                        status: JumpStatus::WordNotRunning,
                        query_used: query,
                        message: "กรุณาเปิด Microsoft Word ก่อนใช้งาน".to_string(),
                    });
                }
                "NO_DOCUMENT" => {
                    return Ok(JumpResult {
                        status: JumpStatus::NoActiveDocument,
                        query_used: query,
                        message: "ยังไม่ได้เปิดไฟล์เอกสารใน Microsoft Word".to_string(),
                    });
                }
                _ => {}
            }
        }

        Ok(JumpResult {
            status: JumpStatus::NotFound,
            query_used: last_query,
            message: "ไม่พบข้อความนี้ในเอกสารที่เปิดอยู่ (อาจถูกแก้ไขไปแล้ว)".to_string(),
        })
    }
}

/// แทนที่เฉพาะตำแหน่ง `occurrence_index` ใน Microsoft Word (คง Cmd+Z / Ctrl+Z Undo ไว้ครบถ้วน)
pub fn replace_text_in_word(
    find_text: &str,
    replace_with: &str,
    section_hint: Option<&str>,
    occurrence_index: usize,
) -> Result<JumpResult, WordBridgeError> {
    #[cfg(target_os = "windows")]
    {
        let _ = section_hint;
        return win_bridge::replace_in_word_win(find_text, replace_with, occurrence_index);
    }

    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let _ = (replace_with, section_hint, occurrence_index);
        return Ok(JumpResult {
            status: JumpStatus::UnsupportedPlatform,
            query_used: find_text.to_string(),
            message: "ฟีเจอร์แก้ไขใน Microsoft Word รองรับบน macOS และ Windows".to_string(),
        });
    }

    #[cfg(target_os = "macos")]
    {
        let clean_find = find_text.trim();
        let clean_replace = replace_with.trim();
        if clean_find.is_empty() {
            return Ok(JumpResult {
                status: JumpStatus::NotFound,
                query_used: String::new(),
                message: "ไม่มีข้อความต้นทางสำหรับแทนที่".to_string(),
            });
        }

        let hint = section_hint.unwrap_or("");
        let occ_str = occurrence_index.max(1).to_string();

        let output = Command::new("osascript")
            .arg("-e")
            .arg(REPLACE_EXACT_APPLESCRIPT)
            .arg(clean_find)
            .arg(clean_replace)
            .arg(hint)
            .arg(&occ_str)
            .output()?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
            return Err(WordBridgeError::AppleScriptError(stderr));
        }

        let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
        match stdout.as_str() {
            "REPLACED" => Ok(JumpResult {
                status: JumpStatus::Replaced,
                query_used: clean_find.to_string(),
                message: format!(
                    "แก้เป็น \"{}\" แล้ว (กด Cmd+S เพื่อซิงก์)",
                    truncate_preview(clean_replace, 28)
                ),
            }),
            "NOT_RUNNING" => Ok(JumpResult {
                status: JumpStatus::WordNotRunning,
                query_used: clean_find.to_string(),
                message: "กรุณาเปิด Microsoft Word ก่อนใช้งาน".to_string(),
            }),
            "NO_DOCUMENT" => Ok(JumpResult {
                status: JumpStatus::NoActiveDocument,
                query_used: clean_find.to_string(),
                message: "ยังไม่ได้เปิดไฟล์เอกสารใน Microsoft Word".to_string(),
            }),
            _ => Ok(JumpResult {
                status: JumpStatus::NotFound,
                query_used: clean_find.to_string(),
                message: "ไม่พบข้อความนี้ในเอกสารที่เปิดอยู่".to_string(),
            }),
        }
    }
}

pub fn build_search_candidates(raw: &str) -> Vec<String> {
    let cleaned = raw.trim().replace(['\n', '\r'], " ");
    if cleaned.is_empty() {
        return Vec::new();
    }

    let mut out: Vec<String> = Vec::new();

    if cleaned.contains('|') {
        let mut parts: Vec<&str> = cleaned
            .split('|')
            .map(str::trim)
            .filter(|p| !p.is_empty())
            .collect();
        parts.sort_by(|a, b| {
            let a_has_num = a.chars().any(|c| c.is_ascii_digit() || ('๐'..='๙').contains(&c));
            let b_has_num = b.chars().any(|c| c.is_ascii_digit() || ('๐'..='๙').contains(&c));
            b_has_num
                .cmp(&a_has_num)
                .then_with(|| b.chars().count().cmp(&a.chars().count()))
        });
        for part in parts {
            push_unique_truncated(&mut out, part, 120);
        }
    } else {
        push_unique_truncated(&mut out, &cleaned, 120);
        if cleaned.chars().count() > 48 {
            push_unique_truncated(&mut out, &cleaned, 48);
        }
    }

    out
}

fn push_unique_truncated(list: &mut Vec<String>, s: &str, max_chars: usize) {
    let truncated: String = s.chars().take(max_chars).collect();
    let trimmed = truncated.trim().to_string();
    if !trimmed.is_empty() && !list.contains(&trimmed) {
        list.push(trimmed);
    }
}

fn truncate_preview(s: &str, max_chars: usize) -> String {
    let count = s.chars().count();
    if count <= max_chars {
        s.to_string()
    } else {
        let mut t: String = s.chars().take(max_chars).collect();
        t.push('…');
        t
    }
}

// ============================================================================
// Universal Office & macOS App Bridge (Excel / PowerPoint / Preview / Pages / Numbers)
// ============================================================================

#[cfg(target_os = "macos")]
pub fn bundle_id_to_office_app(bundle_id: &str) -> Option<ActiveAppKind> {
    match bundle_id {
        "com.microsoft.Word" => Some(ActiveAppKind::MicrosoftWord),
        "com.microsoft.Excel" => Some(ActiveAppKind::MicrosoftExcel),
        "com.microsoft.Powerpoint" => Some(ActiveAppKind::MicrosoftPowerPoint),
        "com.apple.Preview" => Some(ActiveAppKind::PreviewPdf),
        "com.apple.iWork.Pages" => Some(ActiveAppKind::ApplePages),
        "com.apple.iWork.Numbers" => Some(ActiveAppKind::AppleNumbers),
        _ => None,
    }
}

#[cfg(target_os = "macos")]
#[link(name = "ApplicationServices", kind = "framework")]
extern "C" {
    fn AXIsProcessTrusted() -> bool;
}

/// ตรวจสิทธิ์ macOS Accessibility (ต้องเปิดเพื่อให้กระโดดเลขหน้า PDF อัตโนมัติได้)
pub fn is_accessibility_trusted() -> bool {
    #[cfg(target_os = "macos")]
    {
        unsafe { AXIsProcessTrusted() }
    }
    #[cfg(not(target_os = "macos"))]
    {
        true
    }
}

/// เปิดหน้า System Settings > Privacy & Security > Accessibility โดยตรง (1 คลิก)
pub fn open_accessibility_settings() {
    #[cfg(target_os = "macos")]
    {
        let _ = Command::new("/usr/bin/open")
            .arg("x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility")
            .spawn();
    }
}

#[cfg(target_os = "macos")]
const GET_ACTIVE_EXCEL_APPLESCRIPT: &str = r#"
if application "Microsoft Excel" is not running then
    return "NOT_RUNNING"
end if
tell application "Microsoft Excel"
    if (count of workbooks) is 0 then
        return "NO_DOCUMENT"
    end if
    set wb to active workbook
    set wbName to name of wb
    set rawFull to ""
    try
        set rawFull to full name of wb as text
    end try
    if rawFull is "" or rawFull is wbName then
        return "UNSAVED|||" & wbName
    end if
    if rawFull starts with "http://" or rawFull starts with "https://" then
        return "CLOUD_URL|||" & rawFull & "|||" & wbName
    end if
    if rawFull starts with "/" then
        return "POSIX|||" & rawFull & "|||" & wbName
    end if
    try
        set posixPath to POSIX path of (rawFull as alias)
        return "POSIX|||" & posixPath & "|||" & wbName
    on error
        try
            set posixPath to POSIX path of rawFull
            return "POSIX|||" & posixPath & "|||" & wbName
        on error
            return "UNSAVED|||" & wbName
        end try
    end try
end tell
"#;

#[cfg(target_os = "macos")]
const EXTRACT_LIVE_EXCEL_APPLESCRIPT: &str = r#"
if application "Microsoft Excel" is not running then
    return "NOT_RUNNING"
end if
tell application "Microsoft Excel"
    if (count of workbooks) is 0 then
        return "NO_DOCUMENT"
    end if
    set wb to active workbook
    set outText to ""
    set shCount to count of worksheets of wb
    repeat with sIdx from 1 to shCount
        set ws to worksheet sIdx of wb
        set shName to name of ws
        try
            set ur to used range of ws
            set rowCount to count of rows of ur
            if rowCount > 600 then set rowCount to 600
            set colCount to count of columns of ur
            if colCount > 30 then set colCount to 30
            set firstRow to first row index of ur
            set vals to value of ur
            if rowCount is 1 and colCount is 1 then
                set vStr to ""
                try
                    set vStr to vals as text
                end try
                if vStr is not "" then
                    set outText to outText & "<<<ROW:" & shName & "|" & firstRow & ">>>" & vStr & linefeed
                end if
            else
                repeat with rIdx from 1 to (count of vals)
                    set rowList to item rIdx of vals
                    set rowBuf to ""
                    if class of rowList is list then
                        repeat with cVal in rowList
                            set cellStr to ""
                            try
                                if cVal is not missing value then
                                    set cellStr to cVal as text
                                end if
                            end try
                            if cellStr is not "" then
                                if rowBuf is "" then
                                    set rowBuf to cellStr
                                else
                                    set rowBuf to rowBuf & " | " & cellStr
                                end if
                            end if
                        end repeat
                    else
                        try
                            if rowList is not missing value then
                                set rowBuf to rowList as text
                            end if
                        end try
                    end if
                    if rowBuf is not "" then
                        set absRow to firstRow + rIdx - 1
                        set outText to outText & "<<<ROW:" & shName & "|" & absRow & ">>>" & rowBuf & linefeed
                    end if
                end repeat
            end if
        end try
    end repeat
    return outText
end tell
"#;

#[cfg(target_os = "macos")]
const JUMP_EXCEL_CELL_APPLESCRIPT: &str = r#"
on run argv
    set searchText to item 1 of argv
    set sheetHint to item 2 of argv
    set rowHintNum to (item 3 of argv) as integer
    if application "Microsoft Excel" is not running then
        return "NOT_RUNNING"
    end if
    tell application "Microsoft Excel"
        if (count of workbooks) is 0 then
            return "NO_DOCUMENT"
        end if
        set wb to active workbook
        set targetWs to active sheet of wb
        if sheetHint is not "" then
            try
                set targetWs to worksheet sheetHint of wb
            end try
        end if
        try
            activate object targetWs
        end try
        -- 1. ค้นหาในแถวที่ระบุก่อน (แม่นยำ 100%)
        if rowHintNum > 0 then
            try
                set rowRange to row rowHintNum of targetWs
                set foundCell to find rowRange what searchText look at part match case false
                if foundCell is not missing value then
                    select foundCell
                    set addr to get address foundCell without row absolute and column absolute
                    activate
                    return "FOUND_EXCEL|||" & (name of targetWs) & "|||" & addr
                end if
            end try
        end if
        -- 2. Fallback: ค้นหาทั้ง Used Range ของชีตเป้าหมาย
        try
            set foundCell to find (used range of targetWs) what searchText look at part match case false
            if foundCell is not missing value then
                select foundCell
                set addr to get address foundCell without row absolute and column absolute
                activate
                return "FOUND_EXCEL|||" & (name of targetWs) & "|||" & addr
            end if
        end try
        -- 3. Fallback: ค้นหาทุกชีตใน Workbook
        set shCount to count of worksheets of wb
        repeat with sIdx from 1 to shCount
            set ws to worksheet sIdx of wb
            try
                set foundCell to find (used range of ws) what searchText look at part match case false
                if foundCell is not missing value then
                    activate object ws
                    select foundCell
                    set addr to get address foundCell without row absolute and column absolute
                    activate
                    return "FOUND_EXCEL|||" & (name of ws) & "|||" & addr
                end if
            end try
        end repeat
        return "NOT_FOUND"
    end tell
end run
"#;

#[cfg(target_os = "macos")]
const REPLACE_EXCEL_CELL_APPLESCRIPT: &str = r#"
on replaceSub(sourceStr, findStr, repStr)
    set oldDelims to AppleScript's text item delimiters
    set AppleScript's text item delimiters to findStr
    set parts to text items of sourceStr
    set AppleScript's text item delimiters to repStr
    set resultStr to parts as text
    set AppleScript's text item delimiters to oldDelims
    return resultStr
end replaceSub

on run argv
    set findText to item 1 of argv
    set repText to item 2 of argv
    set sheetHint to item 3 of argv
    set rowHintNum to (item 4 of argv) as integer
    if application "Microsoft Excel" is not running then
        return "NOT_RUNNING"
    end if
    tell application "Microsoft Excel"
        if (count of workbooks) is 0 then
            return "NO_DOCUMENT"
        end if
        set wb to active workbook
        set targetWs to active sheet of wb
        if sheetHint is not "" then
            try
                set targetWs to worksheet sheetHint of wb
            end try
        end if
        try
            activate object targetWs
        end try
        set foundCell to missing value
        if rowHintNum > 0 then
            try
                set foundCell to find (row rowHintNum of targetWs) what findText look at part match case false
            end try
        end if
        if foundCell is missing value then
            try
                set foundCell to find (used range of targetWs) what findText look at part match case false
            end try
        end if
        if foundCell is missing value then
            return "NOT_FOUND"
        end if
        select foundCell
        set addr to get address foundCell without row absolute and column absolute
        set fml to ""
        try
            set fml to formula of foundCell as text
        end try
        if fml starts with "=" then
            activate
            return "IS_FORMULA|||" & (name of targetWs) & "|||" & addr
        end if
        set curVal to ""
        try
            set curVal to value of foundCell as text
        end try
        set newVal to my replaceSub(curVal, findText, repText)
        set value of foundCell to newVal
        activate
        return "REPLACED_EXCEL|||" & (name of targetWs) & "|||" & addr
    end tell
end run
"#;

#[cfg(target_os = "macos")]
const GET_ACTIVE_PPT_APPLESCRIPT: &str = r#"
if application "Microsoft PowerPoint" is not running then
    return "NOT_RUNNING"
end if
tell application "Microsoft PowerPoint"
    if (count of presentations) is 0 then
        return "NO_DOCUMENT"
    end if
    set pres to active presentation
    set pName to name of pres
    set rawFull to ""
    try
        set rawFull to full name of pres as text
    end try
    if rawFull is "" or rawFull is pName then
        return "UNSAVED|||" & pName
    end if
    if rawFull starts with "http://" or rawFull starts with "https://" then
        return "CLOUD_URL|||" & rawFull & "|||" & pName
    end if
    if rawFull starts with "/" then
        return "POSIX|||" & rawFull & "|||" & pName
    end if
    try
        set posixPath to POSIX path of (rawFull as alias)
        return "POSIX|||" & posixPath & "|||" & pName
    on error
        return "UNSAVED|||" & pName
    end try
end tell
"#;

#[cfg(target_os = "macos")]
const EXTRACT_LIVE_PPT_APPLESCRIPT: &str = r#"
if application "Microsoft PowerPoint" is not running then
    return "NOT_RUNNING"
end if
tell application "Microsoft PowerPoint"
    if (count of presentations) is 0 then
        return "NO_DOCUMENT"
    end if
    set pres to active presentation
    set outText to ""
    set sCount to count of slides of pres
    repeat with sIdx from 1 to sCount
        set sld to slide sIdx of pres
        set shCount to count of shapes of sld
        repeat with hIdx from 1 to shCount
            try
                set shp to shape hIdx of sld
                if has text frame of shp then
                    set txt to content of text range of text frame of shp
                    if txt is not "" then
                        set outText to outText & "<<<SLIDE:" & sIdx & ">>>" & txt & linefeed
                    end if
                end if
            end try
        end repeat
    end repeat
    return outText
end tell
"#;

#[cfg(target_os = "macos")]
const JUMP_PPT_SLIDE_APPLESCRIPT: &str = r#"
on run argv
    set slideNum to (item 1 of argv) as integer
    if application "Microsoft PowerPoint" is not running then
        return "NOT_RUNNING"
    end if
    tell application "Microsoft PowerPoint"
        if (count of presentations) is 0 then
            return "NO_DOCUMENT"
        end if
        try
            go to slide (view of active window) number slideNum
            activate
            return "FOUND_SLIDE"
        on error
            activate
            return "NOT_FOUND"
        end try
    end tell
end run
"#;

#[cfg(target_os = "macos")]
const GET_ACTIVE_PREVIEW_APPLESCRIPT: &str = r#"
if application "Preview" is not running then
    return "NOT_RUNNING"
end if
tell application "Preview"
    if (count of documents) is 0 then
        return "NO_DOCUMENT"
    end if
    set d to document 1
    set dName to name of d
    set p to ""
    try
        set p to path of d as text
    end try
    if p starts with "/" then
        return "POSIX|||" & p & "|||" & dName
    end if
    return "NO_DOCUMENT"
end tell
"#;

#[cfg(target_os = "macos")]
const GET_ACTIVE_PAGES_APPLESCRIPT: &str = r#"
if application "Pages" is not running then
    return "NOT_RUNNING"
end if
tell application "Pages"
    if (count of documents) is 0 then
        return "NO_DOCUMENT"
    end if
    set d to document 1
    set dName to name of d
    return "UNSAVED|||" & dName
end tell
"#;

#[cfg(target_os = "macos")]
const EXTRACT_LIVE_PAGES_APPLESCRIPT: &str = r#"
if application "Pages" is not running then
    return "NOT_RUNNING"
end if
tell application "Pages"
    if (count of documents) is 0 then
        return "NO_DOCUMENT"
    end if
    return body text of document 1 as text
end tell
"#;

/// ตรวจว่าแอปที่อยู่หน้าสุด (Frontmost) ในขณะนี้เป็นแอปเอกสารที่รองรับหรือไม่
/// บน macOS ใช้ `NSWorkspace` โดยตรงในหน่วยความจำ (0.01 ms, ไม่เปิด subprocess `osascript`, กินไฟ 0%)
pub fn detect_frontmost_office_app() -> Option<ActiveAppKind> {
    #[cfg(not(target_os = "macos"))]
    {
        return None;
    }

    #[cfg(target_os = "macos")]
    {
        use objc2::rc::autoreleasepool;
        use objc2_app_kit::NSWorkspace;

        autoreleasepool(|_| {
            let ws = NSWorkspace::sharedWorkspace();
            let app = ws.frontmostApplication()?;
            let bid = app.bundleIdentifier()?;
            bundle_id_to_office_app(&bid.to_string())
        })
    }
}

/// รายชื่อแอปเอกสารที่กำลังเปิดรันอยู่จริงบน macOS (อ่านจาก `NSWorkspace` ใน 0.05ms — ไร้ `osascript`!)
#[cfg(target_os = "macos")]
fn running_office_apps() -> Vec<ActiveAppKind> {
    use objc2::rc::autoreleasepool;
    use objc2_app_kit::NSWorkspace;

    autoreleasepool(|_| {
        let ws = NSWorkspace::sharedWorkspace();
        let apps = ws.runningApplications();
        let mut out = Vec::with_capacity(6);
        for app in apps.iter() {
            if let Some(bid) = app.bundleIdentifier() {
                if let Some(kind) = bundle_id_to_office_app(&bid.to_string()) {
                    if !out.contains(&kind) {
                        out.push(kind);
                    }
                }
            }
        }
        out
    })
}

/// ตรวจหาเอกสารที่กำลังเปิดอยู่ข้ามทุกแอปหลัก (Word, Excel, PowerPoint, Preview PDF, Pages)
/// ประหยัดพลังงานสูงสุด: ตรวจสอบก่อนว่าแอปใดเปิดรันอยู่จริง (ไม่เรียก `osascript` กับแอปที่ปิดอยู่!)
pub fn get_active_office_document(
    preferred: Option<ActiveAppKind>,
) -> Result<Option<ActiveOfficeDocument>, WordBridgeError> {
    #[cfg(target_os = "macos")]
    let running = running_office_apps();

    let mut order: Vec<ActiveAppKind> = Vec::with_capacity(6);
    if let Some(front) = detect_frontmost_office_app() {
        order.push(front);
    }
    if let Some(pref) = preferred {
        if !order.contains(&pref) {
            order.push(pref);
        }
    }
    for app in [
        ActiveAppKind::MicrosoftExcel,
        ActiveAppKind::MicrosoftWord,
        ActiveAppKind::MicrosoftPowerPoint,
        ActiveAppKind::PreviewPdf,
        ActiveAppKind::ApplePages,
    ] {
        if !order.contains(&app) {
            order.push(app);
        }
    }

    #[cfg(target_os = "macos")]
    {
        order.retain(|a| running.contains(a));
        if order.is_empty() {
            return Ok(None);
        }
    }

    let mut last_err: Option<WordBridgeError> = None;
    for app in order {
        match probe_specific_app(app) {
            Ok(Some(doc)) => return Ok(Some(doc)),
            Ok(None) => {}
            Err(e) => last_err = Some(e),
        }
    }

    if let Some(err) = last_err {
        Err(err)
    } else {
        Ok(None)
    }
}

fn probe_specific_app(app: ActiveAppKind) -> Result<Option<ActiveOfficeDocument>, WordBridgeError> {
    #[cfg(target_os = "windows")]
    {
        return win_bridge::probe_specific_app_win(app);
    }

    #[cfg(not(target_os = "windows"))]
    match app {
        ActiveAppKind::MicrosoftWord => match get_active_word_document()? {
            Some(ActiveWordDocument::LocalFile {
                path,
                display_name,
                source_key,
                via_onedrive,
                has_unsaved_edits,
            }) => Ok(Some(ActiveOfficeDocument::LocalFile {
                app,
                path,
                display_name,
                source_key: format!("word:{source_key}"),
                via_onedrive,
                has_unsaved_edits,
            })),
            Some(ActiveWordDocument::LiveUnsavedOrCloud {
                display_name,
                source_key,
            }) => Ok(Some(ActiveOfficeDocument::LiveUnsavedOrCloud {
                app,
                display_name,
                source_key: format!("word:{source_key}"),
            })),
            None => Ok(None),
        },
        #[cfg(target_os = "macos")]
        ActiveAppKind::MicrosoftExcel => {
            probe_applescript_document(app, GET_ACTIVE_EXCEL_APPLESCRIPT, "excel")
        }
        #[cfg(target_os = "macos")]
        ActiveAppKind::MicrosoftPowerPoint => {
            probe_applescript_document(app, GET_ACTIVE_PPT_APPLESCRIPT, "ppt")
        }
        #[cfg(target_os = "macos")]
        ActiveAppKind::PreviewPdf => {
            probe_applescript_document(app, GET_ACTIVE_PREVIEW_APPLESCRIPT, "preview")
        }
        #[cfg(target_os = "macos")]
        ActiveAppKind::ApplePages => {
            probe_applescript_document(app, GET_ACTIVE_PAGES_APPLESCRIPT, "pages")
        }
        _ => Ok(None),
    }
}

#[cfg(target_os = "macos")]
fn probe_applescript_document(
    app: ActiveAppKind,
    script: &str,
    prefix: &str,
) -> Result<Option<ActiveOfficeDocument>, WordBridgeError> {
    let output = Command::new("osascript").arg("-e").arg(script).output()?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(WordBridgeError::AppleScriptError(stderr));
    }
    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if stdout.is_empty() || stdout == "NOT_RUNNING" || stdout == "NO_DOCUMENT" {
        return Ok(None);
    }
    if let Some(rest) = stdout.strip_prefix("POSIX|||") {
        let mut parts = rest.splitn(2, "|||");
        let path_str = parts.next().unwrap_or("").trim();
        let name = parts.next().unwrap_or("").trim();
        let path = PathBuf::from(path_str);
        if path.is_file() {
            let display = if name.is_empty() {
                path.file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("document")
                    .to_string()
            } else {
                name.to_string()
            };
            return Ok(Some(ActiveOfficeDocument::LocalFile {
                app,
                source_key: format!("{prefix}:{}", path.display()),
                path,
                display_name: display,
                via_onedrive: false,
                has_unsaved_edits: false,
            }));
        }
        return Ok(Some(ActiveOfficeDocument::LiveUnsavedOrCloud {
            app,
            display_name: name.to_string(),
            source_key: format!("{prefix}:live:{name}"),
        }));
    }
    if let Some(rest) = stdout.strip_prefix("CLOUD_URL|||") {
        let mut parts = rest.splitn(2, "|||");
        let url = parts.next().unwrap_or("").trim();
        let name = parts.next().unwrap_or("").trim();
        if let Some(local_path) = resolve_cloud_url_to_local_path(url, name) {
            let display = if name.is_empty() {
                local_path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("document")
                    .to_string()
            } else {
                name.to_string()
            };
            return Ok(Some(ActiveOfficeDocument::LocalFile {
                app,
                source_key: format!("{prefix}:{}", local_path.display()),
                path: local_path,
                display_name: display,
                via_onedrive: true,
                has_unsaved_edits: false,
            }));
        }
        return Ok(Some(ActiveOfficeDocument::LiveUnsavedOrCloud {
            app,
            display_name: if name.is_empty() {
                "Cloud Document".to_string()
            } else {
                name.to_string()
            },
            source_key: format!("{prefix}:cloud:{url}"),
        }));
    }
    if let Some(name) = stdout.strip_prefix("UNSAVED|||") {
        return Ok(Some(ActiveOfficeDocument::LiveUnsavedOrCloud {
            app,
            display_name: name.trim().to_string(),
            source_key: format!("{prefix}:unsaved:{}", name.trim()),
        }));
    }
    Ok(None)
}

/// ดึง `DocumentBlock` สดจากแอปที่เปิดอยู่ (Word / Excel / PowerPoint / Pages) เมื่อไฟล์ยังไม่ถูกเซฟลงดิสก์
pub fn extract_live_blocks_from_app(app: ActiveAppKind) -> Result<Vec<DocumentBlock>, WordBridgeError> {
    #[cfg(target_os = "windows")]
    {
        return win_bridge::extract_live_blocks_from_app_win(app, None);
    }

    #[cfg(not(target_os = "windows"))]
    match app {
        ActiveAppKind::MicrosoftWord => extract_live_blocks_from_word(),
        #[cfg(target_os = "macos")]
        ActiveAppKind::MicrosoftExcel => {
            let out = Command::new("osascript")
                .arg("-e")
                .arg(EXTRACT_LIVE_EXCEL_APPLESCRIPT)
                .output()?;
            if !out.status.success() {
                return Err(WordBridgeError::AppleScriptError(
                    String::from_utf8_lossy(&out.stderr).trim().to_string(),
                ));
            }
            let stdout = String::from_utf8_lossy(&out.stdout);
            let mut blocks = Vec::new();
            for line in stdout.lines() {
                if let Some(rest) = line.strip_prefix("<<<ROW:") {
                    if let Some((meta, content)) = rest.split_once(">>>") {
                        let cleaned = content.split_whitespace().collect::<Vec<_>>().join(" ");
                        if !cleaned.is_empty() {
                            let idx = blocks.len();
                            blocks.push(DocumentBlock {
                                index: idx,
                                section_type: SectionType::Table,
                                text: cleaned,
                                source_part: format!("excel:{meta}"),
                            });
                        }
                    }
                }
            }
            Ok(blocks)
        }
        #[cfg(target_os = "macos")]
        ActiveAppKind::MicrosoftPowerPoint => {
            let out = Command::new("osascript")
                .arg("-e")
                .arg(EXTRACT_LIVE_PPT_APPLESCRIPT)
                .output()?;
            if !out.status.success() {
                return Err(WordBridgeError::AppleScriptError(
                    String::from_utf8_lossy(&out.stderr).trim().to_string(),
                ));
            }
            let stdout = String::from_utf8_lossy(&out.stdout);
            let mut blocks = Vec::new();
            for line in stdout.lines() {
                if let Some(rest) = line.strip_prefix("<<<SLIDE:") {
                    if let Some((slide_num, content)) = rest.split_once(">>>") {
                        let cleaned = content.split_whitespace().collect::<Vec<_>>().join(" ");
                        if !cleaned.is_empty() {
                            let idx = blocks.len();
                            blocks.push(DocumentBlock {
                                index: idx,
                                section_type: SectionType::Body,
                                text: cleaned,
                                source_part: format!("slide:{slide_num}"),
                            });
                        }
                    }
                }
            }
            Ok(blocks)
        }
        #[cfg(target_os = "macos")]
        ActiveAppKind::ApplePages => {
            let out = Command::new("osascript")
                .arg("-e")
                .arg(EXTRACT_LIVE_PAGES_APPLESCRIPT)
                .output()?;
            if !out.status.success() {
                return Err(WordBridgeError::AppleScriptError(
                    String::from_utf8_lossy(&out.stderr).trim().to_string(),
                ));
            }
            let stdout = String::from_utf8_lossy(&out.stdout);
            let mut blocks = Vec::new();
            for line in stdout.lines() {
                let cleaned = line.split_whitespace().collect::<Vec<_>>().join(" ");
                if !cleaned.is_empty() {
                    let idx = blocks.len();
                    blocks.push(DocumentBlock {
                        index: idx,
                        section_type: SectionType::Body,
                        text: cleaned,
                        source_part: "pages:body".to_string(),
                    });
                }
            }
            Ok(blocks)
        }
        _ => Ok(Vec::new()),
    }
}

/// ตรวจหาเอกสาร **ทั้งหมดที่กำลังเปิดอยู่** ข้ามทุกแอป (Word, Excel, PowerPoint, Preview PDF, Pages)
/// ใช้สำหรับ Layer 4 ("ดึงทุกไฟล์ที่เปิดอยู่มาตรวจข้ามเอกสารทันที")
pub fn list_all_open_office_documents() -> Vec<ActiveOfficeDocument> {
    #[cfg(target_os = "windows")]
    {
        return win_bridge::list_all_open_office_documents_win();
    }

    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        return Vec::new();
    }

    #[cfg(target_os = "macos")]
    {
        const LIST_ALL_OPEN_SCRIPT: &str = r#"
set outLines to ""
if application "Microsoft Word" is running then
    try
        tell application "Microsoft Word"
            repeat with d in (every document)
                set dName to name of d
                set rawFull to ""
                try
                    set rawFull to full name of d as text
                end try
                if rawFull is "" or rawFull is dName then
                    set outLines to outLines & "WORD|||UNSAVED|||" & dName & linefeed
                else if rawFull starts with "http://" or rawFull starts with "https://" then
                    set outLines to outLines & "WORD|||CLOUD_URL|||" & rawFull & "|||" & dName & linefeed
                else if rawFull starts with "/" then
                    set outLines to outLines & "WORD|||POSIX|||" & rawFull & "|||" & dName & linefeed
                else
                    try
                        set pp to POSIX path of (rawFull as alias)
                        set outLines to outLines & "WORD|||POSIX|||" & pp & "|||" & dName & linefeed
                    on error
                        set outLines to outLines & "WORD|||UNSAVED|||" & dName & linefeed
                    end try
                end if
            end repeat
        end tell
    end try
end if
if application "Microsoft Excel" is running then
    try
        tell application "Microsoft Excel"
            repeat with wb in (every workbook)
                set wbName to name of wb
                set rawFull to ""
                try
                    set rawFull to full name of wb as text
                end try
                if rawFull is "" or rawFull is wbName then
                    set outLines to outLines & "EXCEL|||UNSAVED|||" & wbName & linefeed
                else if rawFull starts with "http://" or rawFull starts with "https://" then
                    set outLines to outLines & "EXCEL|||CLOUD_URL|||" & rawFull & "|||" & wbName & linefeed
                else if rawFull starts with "/" then
                    set outLines to outLines & "EXCEL|||POSIX|||" & rawFull & "|||" & wbName & linefeed
                else
                    try
                        set pp to POSIX path of (rawFull as alias)
                        set outLines to outLines & "EXCEL|||POSIX|||" & pp & "|||" & wbName & linefeed
                    on error
                        set outLines to outLines & "EXCEL|||UNSAVED|||" & wbName & linefeed
                    end try
                end if
            end repeat
        end tell
    end try
end if
if application "Microsoft PowerPoint" is running then
    try
        tell application "Microsoft PowerPoint"
            repeat with pr in (every presentation)
                set pName to name of pr
                set rawFull to ""
                try
                    set rawFull to full name of pr as text
                end try
                if rawFull is "" or rawFull is pName then
                    set outLines to outLines & "PPT|||UNSAVED|||" & pName & linefeed
                else if rawFull starts with "http://" or rawFull starts with "https://" then
                    set outLines to outLines & "PPT|||CLOUD_URL|||" & rawFull & "|||" & pName & linefeed
                else if rawFull starts with "/" then
                    set outLines to outLines & "PPT|||POSIX|||" & rawFull & "|||" & pName & linefeed
                else
                    try
                        set pp to POSIX path of (rawFull as alias)
                        set outLines to outLines & "PPT|||POSIX|||" & pp & "|||" & pName & linefeed
                    on error
                        set outLines to outLines & "PPT|||UNSAVED|||" & pName & linefeed
                    end try
                end if
            end repeat
        end tell
    end try
end if
if application "Preview" is running then
    try
        tell application "Preview"
            repeat with d in (every document)
                set dName to name of d
                try
                    set pp to path of d as text
                    if pp starts with "/" then
                        set outLines to outLines & "PREVIEW|||POSIX|||" & pp & "|||" & dName & linefeed
                    end if
                end try
            end repeat
        end tell
    end try
end if
if application "Pages" is running then
    try
        tell application "Pages"
            repeat with d in (every document)
                set dName to name of d
                set outLines to outLines & "PAGES|||UNSAVED|||" & dName & linefeed
            end repeat
        end tell
    end try
end if
return outLines
"#;

        let Ok(output) = Command::new("osascript")
            .arg("-e")
            .arg(LIST_ALL_OPEN_SCRIPT)
            .output()
        else {
            return Vec::new();
        };
        if !output.status.success() {
            return Vec::new();
        }
        let stdout = String::from_utf8_lossy(&output.stdout);
        let mut results = Vec::new();
        let mut seen_keys = std::collections::BTreeSet::new();

        for raw_line in stdout.lines() {
            let line = raw_line.trim();
            if line.is_empty() {
                continue;
            }
            let parts: Vec<&str> = line.split("|||").collect();
            if parts.len() < 3 {
                continue;
            }
            let (app, prefix) = match parts[0] {
                "WORD" => (ActiveAppKind::MicrosoftWord, "word"),
                "EXCEL" => (ActiveAppKind::MicrosoftExcel, "excel"),
                "PPT" => (ActiveAppKind::MicrosoftPowerPoint, "ppt"),
                "PREVIEW" => (ActiveAppKind::PreviewPdf, "preview"),
                "PAGES" => (ActiveAppKind::ApplePages, "pages"),
                _ => continue,
            };
            let kind = parts[1];
            let doc = match kind {
                "POSIX" => {
                    let path_str = parts[2].trim();
                    let name = parts.get(3).copied().unwrap_or("").trim();
                    let path = PathBuf::from(path_str);
                    if path.is_file() {
                        let display = if name.is_empty() {
                            path.file_name()
                                .and_then(|n| n.to_str())
                                .unwrap_or("document")
                                .to_string()
                        } else {
                            name.to_string()
                        };
                        ActiveOfficeDocument::LocalFile {
                            app,
                            source_key: format!("{prefix}:{}", path.display()),
                            path,
                            display_name: display,
                            via_onedrive: false,
                            has_unsaved_edits: false,
                        }
                    } else {
                        ActiveOfficeDocument::LiveUnsavedOrCloud {
                            app,
                            display_name: name.to_string(),
                            source_key: format!("{prefix}:live:{name}"),
                        }
                    }
                }
                "CLOUD_URL" => {
                    let url = parts[2].trim();
                    let name = parts.get(3).copied().unwrap_or("").trim();
                    if let Some(local_path) = resolve_cloud_url_to_local_path(url, name) {
                        let display = if name.is_empty() {
                            local_path
                                .file_name()
                                .and_then(|n| n.to_str())
                                .unwrap_or("document")
                                .to_string()
                        } else {
                            name.to_string()
                        };
                        ActiveOfficeDocument::LocalFile {
                            app,
                            source_key: format!("{prefix}:{}", local_path.display()),
                            path: local_path,
                            display_name: display,
                            via_onedrive: true,
                            has_unsaved_edits: false,
                        }
                    } else {
                        ActiveOfficeDocument::LiveUnsavedOrCloud {
                            app,
                            display_name: if name.is_empty() {
                                "Cloud Document".to_string()
                            } else {
                                name.to_string()
                            },
                            source_key: format!("{prefix}:cloud:{url}"),
                        }
                    }
                }
                "UNSAVED" => {
                    let name = parts[2].trim();
                    ActiveOfficeDocument::LiveUnsavedOrCloud {
                        app,
                        display_name: name.to_string(),
                        source_key: format!("{prefix}:unsaved:{name}"),
                    }
                }
                _ => continue,
            };

            let key = match &doc {
                ActiveOfficeDocument::LocalFile { source_key, .. } => source_key.clone(),
                ActiveOfficeDocument::LiveUnsavedOrCloud { source_key, .. } => source_key.clone(),
            };
            if seen_keys.insert(key) {
                results.push(doc);
            }
        }
        results
    }
}

/// ดึงข้อความสดจากเอกสารที่เปิดอยู่แบบระบุชื่อเอกสาร (รองรับเมื่อเปิดหลายหน้าต่างพร้อมกันใน Word / Pages)
pub fn extract_live_blocks_for_named_doc(
    app: ActiveAppKind,
    doc_name: &str,
) -> Result<Vec<DocumentBlock>, WordBridgeError> {
    #[cfg(target_os = "windows")]
    {
        return win_bridge::extract_live_blocks_from_app_win(app, Some(doc_name));
    }

    #[cfg(target_os = "macos")]
    {
        if app == ActiveAppKind::MicrosoftWord && !doc_name.trim().is_empty() {
            const WORD_NAMED_SCRIPT: &str = r#"
on run argv
    set targetName to item 1 of argv
    if application "Microsoft Word" is not running then return ""
    tell application "Microsoft Word"
        repeat with d in (every document)
            if (name of d as text) is targetName then
                return content of text object of d as text
            end if
        end repeat
    end tell
    return ""
end run
"#;
            let out = Command::new("osascript")
                .arg("-e")
                .arg(WORD_NAMED_SCRIPT)
                .arg(doc_name)
                .output()?;
            if out.status.success() {
                let raw = String::from_utf8_lossy(&out.stdout);
                let mut blocks = Vec::new();
                for line in raw.split(|c| c == '\r' || c == '\n') {
                    let cleaned = line.split_whitespace().collect::<Vec<_>>().join(" ");
                    if !cleaned.is_empty() {
                        let idx = blocks.len();
                        blocks.push(DocumentBlock {
                            index: idx,
                            section_type: SectionType::Body,
                            text: cleaned,
                            source_part: format!("word_live:{doc_name}"),
                        });
                    }
                }
                if !blocks.is_empty() {
                    return Ok(blocks);
                }
            }
        }
        if app == ActiveAppKind::ApplePages && !doc_name.trim().is_empty() {
            const PAGES_NAMED_SCRIPT: &str = r#"
on run argv
    set targetName to item 1 of argv
    if application "Pages" is not running then return ""
    tell application "Pages"
        repeat with d in (every document)
            if (name of d as text) is targetName then
                return body text of d as text
            end if
        end repeat
    end tell
    return ""
end run
"#;
            let out = Command::new("osascript")
                .arg("-e")
                .arg(PAGES_NAMED_SCRIPT)
                .arg(doc_name)
                .output()?;
            if out.status.success() {
                let raw = String::from_utf8_lossy(&out.stdout);
                let mut blocks = Vec::new();
                for line in raw.lines() {
                    let cleaned = line.split_whitespace().collect::<Vec<_>>().join(" ");
                    if !cleaned.is_empty() {
                        let idx = blocks.len();
                        blocks.push(DocumentBlock {
                            index: idx,
                            section_type: SectionType::Body,
                            text: cleaned,
                            source_part: format!("pages:{doc_name}"),
                        });
                    }
                }
                if !blocks.is_empty() {
                    return Ok(blocks);
                }
            }
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        extract_live_blocks_from_app(app)
    }
}

/// กระโดดไปยังจุดที่พบปัญหาแบบอเนกประสงค์ (Word -> ไฮไลต์เฉพาะคำ | Excel -> เลือกเซลล์เป๊ะ | PowerPoint -> ไปหน้าสไลด์ | PDF -> ไปหน้าและค้นหาไฮไลต์)
pub fn jump_to_target(
    text: &str,
    section_hint: Option<&str>,
    occurrence_index: usize,
    source_part: &str,
    format: Option<DocumentFormat>,
) -> Result<JumpResult, WordBridgeError> {
    jump_to_target_with_path(text, section_hint, occurrence_index, source_part, format, None)
}

/// เหมือน `jump_to_target` แต่รับพาธไฟล์ต้นทาง (ใช้เปิดไฟล์ PDF อัตโนมัติหากยังไม่ได้เปิดใน Preview/Viewer)
pub fn jump_to_target_with_path(
    text: &str,
    section_hint: Option<&str>,
    occurrence_index: usize,
    source_part: &str,
    format: Option<DocumentFormat>,
    file_path: Option<&Path>,
) -> Result<JumpResult, WordBridgeError> {
    if source_part.starts_with("excel:") || format == Some(DocumentFormat::ExcelWorkbook) {
        return jump_to_excel_cell(text, source_part);
    }
    if source_part.starts_with("slide:")
        || source_part.starts_with("slide_notes:")
        || format == Some(DocumentFormat::PowerPointPptx)
    {
        return jump_to_ppt_slide(source_part);
    }
    if source_part.starts_with("pdf:") || format == Some(DocumentFormat::PdfDocument) {
        return jump_to_pdf_page(text, source_part, occurrence_index, file_path);
    }
    if matches!(
        format,
        Some(DocumentFormat::FreeText | DocumentFormat::PlainText | DocumentFormat::CsvSpreadsheet)
    ) {
        return Ok(JumpResult {
            status: JumpStatus::NotFound,
            query_used: text.to_string(),
            message: format!(
                "คัดลอกข้อความแล้ว — ใช้ค้นหา \"{}\"",
                truncate_preview(text, 22)
            ),
        });
    }
    jump_to_text(text, section_hint, occurrence_index)
}

pub(crate) fn parse_pdf_page_number(source_part: &str) -> Option<usize> {
    source_part
        .strip_prefix("pdf:")
        .and_then(|s| s.trim().parse::<usize>().ok())
        .filter(|&p| p > 0)
}

/// ค้นหาลำดับที่แท้จริง (1-based) ของคำค้นบนหน้า `target_page_1based` ด้วย `PDFKit` (เอนจินเดียวกับ Apple Preview)
#[cfg(target_os = "macos")]
fn find_pdfkit_match_index_for_page(
    pdf_path: &Path,
    query: &str,
    target_page_1based: usize,
) -> Option<usize> {
    use objc2::msg_send;
    use objc2::rc::{autoreleasepool, Retained};
    use objc2::runtime::{AnyClass, AnyObject};
    use objc2_foundation::{NSArray, NSString, NSURL};

    autoreleasepool(|_| {
        let pdf_cls = AnyClass::get(c"PDFDocument")?;
        let ns_path = NSString::from_str(&pdf_path.to_string_lossy());
        let url = NSURL::fileURLWithPath(&ns_path);
        let raw_doc: *mut AnyObject = unsafe {
            let alloc: *mut AnyObject = msg_send![pdf_cls, alloc];
            msg_send![alloc, initWithURL: &*url]
        };
        let doc = unsafe { Retained::from_raw(raw_doc) }?;
        let ns_query = NSString::from_str(query);
        // NSCaseInsensitiveSearch = 1 (ตรงกับ Preview Cmd+F)
        let matches: Option<Retained<NSArray<AnyObject>>> =
            unsafe { msg_send![&*doc, findString: &*ns_query, withOptions: 1usize] };
        let matches = matches?;
        let target_idx = target_page_1based.checked_sub(1)?;

        for (i, sel) in matches.iter().enumerate() {
            let pages: Option<Retained<NSArray<AnyObject>>> = unsafe { msg_send![&*sel, pages] };
            let Some(pages) = pages else { continue };
            if pages.count() == 0 {
                continue;
            }
            let first_page = pages.objectAtIndex(0);
            let p_idx: usize = unsafe { msg_send![&*doc, indexForPage: &*first_page] };
            if p_idx == target_idx {
                return Some(i + 1);
            }
        }
        None
    })
}

/// กระโดดไปยังหน้า PDF และสั่งค้นหาไฮไลต์ข้อความเป้าหมาย (รองรับ Preview / Acrobat / Chrome / Edge)
/// ใช้ physical `key code` ล้วน + Clipboard UTF-8 จึงทำงานแม่นยำ 100% ทั้งตอนตั้งแป้นพิมพ์ภาษาไทยและอังกฤษ
pub fn jump_to_pdf_page(
    text: &str,
    source_part: &str,
    occurrence_index: usize,
    file_path: Option<&Path>,
) -> Result<JumpResult, WordBridgeError> {
    #[cfg(target_os = "windows")]
    {
        return win_bridge::jump_to_pdf_win(text, source_part, occurrence_index, file_path);
    }

    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let _ = (source_part, occurrence_index, file_path);
        return Ok(JumpResult {
            status: JumpStatus::UnsupportedPlatform,
            query_used: text.to_string(),
            message: "รองรับการกระโดดไปยังหน้า PDF บน macOS และ Windows".to_string(),
        });
    }

    #[cfg(target_os = "macos")]
    {
        use std::io::Write;
        use std::process::Stdio;

        let page_num = parse_pdf_page_number(source_part).unwrap_or(0);
        let search_query = build_search_candidates(text)
            .into_iter()
            .next()
            .unwrap_or_else(|| text.trim().to_string());
        let search_short: String = search_query.chars().take(48).collect();
        // ใช้ PDFKit (เอนจินค้นหาตัวเดียวกับ Apple Preview) นับลำดับการปรากฏจริงของคำค้นบนหน้าเป้าหมาย `page_num`
        // เพื่อให้ Preview กด Cmd+G แล้วหยุดตรงหน้าเป้าหมายเป๊ะ 100% แม้หน้าก่อนหน้าจะมีข้อความคล้ายกัน!
        let occ = file_path
            .filter(|p| p.is_file() && page_num > 0 && !search_short.is_empty())
            .and_then(|p| find_pdfkit_match_index_for_page(p, &search_short, page_num))
            .unwrap_or_else(|| occurrence_index.max(1));

        // 1. คัดลอกคำค้นภาษาไทยลงคลิปบอร์ดอย่างสมบูรณ์ (UTF-8 Lossless) เพื่อวางในช่อง Find (Cmd+V)
        if !search_short.is_empty() {
            if let Ok(mut child) = Command::new("/usr/bin/pbcopy")
                .stdin(Stdio::piped())
                .spawn()
            {
                if let Some(mut stdin) = child.stdin.take() {
                    let _ = stdin.write_all(search_short.as_bytes());
                }
                let _ = child.wait();
            }
        }

        // 2. หากเปิดไฟล์จากดิสก์และ Preview ยังไม่เปิดไฟล์นี้ ให้เปิดด้วย Preview ก่อน
        let pdf_path_str = file_path
            .filter(|p| p.is_file())
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_default();

        // ใช้ macOS physical virtual key codes ล้วน (ไม่พังเมื่อตั้งคีย์บอร์ดเป็นภาษาไทย!):
        //   key code 3  = F (Cmd+F เปิดช่องค้นหา)
        //   key code 0  = A (Cmd+A เลือกข้อความเก่าทิ้ง)
        //   key code 9  = V (Cmd+V วางคำค้นภาษาไทยจากคลิปบอร์ด)
        //   key code 5  = G (Cmd+G ไปจุดถัดไป / Cmd+Opt+G ไปเลขหน้า)
        //   key code 45 = N (Cmd+Shift+N ไปเลขหน้าใน Acrobat)
        //   key code 36 = Return
        const JUMP_PDF_APPLESCRIPT: &str = r#"
on run argv
    set pageStr to item 1 of argv
    set hasQuery to item 2 of argv
    set occNum to (item 3 of argv) as integer
    set pdfPath to item 4 of argv
    set queryStr to item 5 of argv

    set targetApp to ""
    if application "Preview" is running then
        try
            tell application "Preview"
                if (count of windows) > 0 then set targetApp to "Preview"
            end tell
        end try
    end if

    if targetApp is "" and application "Adobe Acrobat" is running then
        set targetApp to "Adobe Acrobat"
    end if
    if targetApp is "" and application "Adobe Acrobat Reader" is running then
        set targetApp to "Adobe Acrobat Reader"
    end if
    if targetApp is "" and application "PDF Expert" is running then
        set targetApp to "PDF Expert"
    end if

    if targetApp is "" and pdfPath is not "" then
        try
            do shell script "open -a Preview " & quoted form of pdfPath
            delay 0.65
            set targetApp to "Preview"
        end try
    end if

    if targetApp is "" then
        if application "Google Chrome" is running then
            set targetApp to "Google Chrome"
        else if application "Microsoft Edge" is running then
            set targetApp to "Microsoft Edge"
        else if application "Safari" is running then
            set targetApp to "Safari"
        end if
    end if

    if targetApp is "" then return "NO_VIEWER"

    tell application targetApp to activate
    delay 0.22

    try
        tell application "System Events"
            tell process targetApp
                if hasQuery is "1" then
                    -- เปิดช่องค้นหาด้วย key code 3 (Cmd+F) + เลือกทั้งหมด (Cmd+A) + วางคำไทย (Cmd+V) + Return
                    -- Preview จะไฮไลต์สีเหลืองสว่างตรงคำที่ผิดทุกจุดพร้อมเลื่อนไปยังตำแหน่งที่ตรงเป๊ะ!
                    key code 3 using {command down}
                    delay 0.26
                    key code 0 using {command down}
                    delay 0.06
                    key code 9 using {command down}
                    delay 0.14
                    key code 36
                    delay 0.42

                    if occNum > 1 and occNum <= 15 then
                        -- กด Cmd+G (Find Next) ไปยังจุดลำดับที่ occNum เพื่อให้เด้งไฮไลต์เหลืองตรงหน้าเป้าหมาย
                        repeat (occNum - 1) times
                            key code 5 using {command down}
                            delay 0.14
                        end repeat
                    else if occNum > 15 and pageStr is not "0" then
                        -- หากคำนั้นซ้ำเกิน 15 จุด กระโดดไปเลขหน้าโดยตรงด้วย Clipboard (กันแป้นพิมพ์ไทย)
                        set the clipboard to pageStr
                        delay 0.06
                        if targetApp is "Preview" then
                            key code 5 using {command down, option down}
                        else if targetApp is "Adobe Acrobat" or targetApp is "Adobe Acrobat Reader" then
                            key code 45 using {command down, shift down}
                        end if
                        delay 0.24
                        key code 9 using {command down}
                        delay 0.08
                        key code 36
                        delay 0.18
                        set the clipboard to queryStr
                    else
                        -- กด Return อีกครั้งให้ Preview กะพริบกล่องไฮไลต์เหลืองชัดเจนตรงคำเป้าหมาย
                        key code 36
                    end if
                else if pageStr is not "0" then
                    set the clipboard to pageStr
                    delay 0.06
                    if targetApp is "Preview" then
                        key code 5 using {command down, option down}
                    else if targetApp is "Adobe Acrobat" or targetApp is "Adobe Acrobat Reader" then
                        key code 45 using {command down, shift down}
                    end if
                    delay 0.24
                    key code 9 using {command down}
                    delay 0.08
                    key code 36
                end if
            end tell
        end tell
        return "JUMPED_PDF|||" & targetApp
    on error errMsg
        return "NEED_ACCESSIBILITY|||" & targetApp & "|||" & errMsg
    end try
end run
"#;

        let has_q = if search_short.is_empty() { "0" } else { "1" };
        let output = Command::new("osascript")
            .arg("-e")
            .arg(JUMP_PDF_APPLESCRIPT)
            .arg(page_num.to_string())
            .arg(has_q)
            .arg(occ.to_string())
            .arg(&pdf_path_str)
            .arg(&search_short)
            .output()?;

        if !output.status.success() {
            return Err(WordBridgeError::AppleScriptError(
                String::from_utf8_lossy(&output.stderr).trim().to_string(),
            ));
        }
        let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
        let page_lbl = if page_num > 0 {
            format!("หน้า #{page_num}")
        } else {
            "จุดที่พบ".to_string()
        };

        if let Some(app_name) = stdout.strip_prefix("JUMPED_PDF|||") {
            return Ok(JumpResult {
                status: JumpStatus::Found,
                query_used: search_short.clone(),
                message: format!(
                    "ไปยัง{page_lbl} และไฮไลต์ \"{}\" ใน {app_name} แล้ว",
                    truncate_preview(&search_short, 24)
                ),
            });
        }
        if let Some(rest) = stdout.strip_prefix("NEED_ACCESSIBILITY|||") {
            let app_name = rest.split("|||").next().unwrap_or("Preview");
            // เปิดหน้า System Settings > Accessibility ให้อัตโนมัติครั้งแรกเพื่อความสะดวกสูงสุด
            use std::sync::atomic::{AtomicBool, Ordering};
            static PROMPTED_AX: AtomicBool = AtomicBool::new(false);
            if !PROMPTED_AX.swap(true, Ordering::Relaxed) {
                open_accessibility_settings();
            }
            return Ok(JumpResult {
                status: JumpStatus::Found,
                query_used: search_short,
                message: format!(
                    "เปิด {app_name} แล้ว ({page_lbl}) · คัดลอกคำค้นให้แล้ว กด Cmd+F วางได้เลย (เปิดสวิตช์ DocChecker TH ในหน้า Accessibility ที่เด้งขึ้นมา)"
                ),
            });
        }
        Ok(JumpResult {
            status: JumpStatus::NotFound,
            query_used: search_short,
            message: format!(
                "กรุณาเปิดไฟล์ PDF ใน Preview ก่อน (คัดลอกคำค้นให้แล้ว · {page_lbl})"
            ),
        })
    }
}

/// แก้ไขข้อความแบบอเนกประสงค์ (Word -> แทนที่เฉพาะตำแหน่ง | Excel -> แก้ค่าในเซลล์อย่างปลอดภัยไม่ทับสูตร =)
pub fn replace_in_target(
    find_text: &str,
    replace_with: &str,
    section_hint: Option<&str>,
    occurrence_index: usize,
    source_part: &str,
    format: Option<DocumentFormat>,
) -> Result<JumpResult, WordBridgeError> {
    if source_part.starts_with("excel:") || format == Some(DocumentFormat::ExcelWorkbook) {
        return replace_in_excel_cell(find_text, replace_with, source_part);
    }
    replace_text_in_word(find_text, replace_with, section_hint, occurrence_index)
}

pub(crate) fn parse_excel_source_part(source_part: &str) -> (String, usize) {
    if let Some(rest) = source_part.strip_prefix("excel:") {
        let mut parts = rest.splitn(2, '|');
        let sheet = parts.next().unwrap_or("").to_string();
        let row = parts
            .next()
            .and_then(|r| r.parse::<usize>().ok())
            .unwrap_or(0);
        return (sheet, row);
    }
    (String::new(), 0)
}

pub fn jump_to_excel_cell(text: &str, source_part: &str) -> Result<JumpResult, WordBridgeError> {
    #[cfg(target_os = "windows")]
    {
        return win_bridge::jump_to_excel_win(text, source_part);
    }

    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let _ = source_part;
        return Ok(JumpResult {
            status: JumpStatus::UnsupportedPlatform,
            query_used: text.to_string(),
            message: "รองรับการเชื่อมต่อ Microsoft Excel บน macOS และ Windows".to_string(),
        });
    }

    #[cfg(target_os = "macos")]
    {
        let (sheet, row_num) = parse_excel_source_part(source_part);
        let candidates = build_search_candidates(text);
        if candidates.is_empty() {
            return Ok(JumpResult {
                status: JumpStatus::NotFound,
                query_used: String::new(),
                message: "ไม่มีข้อความสำหรับค้นหาใน Excel".to_string(),
            });
        }
        let row_str = row_num.to_string();
        for query in candidates {
            let output = Command::new("osascript")
                .arg("-e")
                .arg(JUMP_EXCEL_CELL_APPLESCRIPT)
                .arg(&query)
                .arg(&sheet)
                .arg(&row_str)
                .output()?;
            if !output.status.success() {
                return Err(WordBridgeError::AppleScriptError(
                    String::from_utf8_lossy(&output.stderr).trim().to_string(),
                ));
            }
            let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
            if let Some(rest) = stdout.strip_prefix("FOUND_EXCEL|||") {
                let mut parts = rest.splitn(2, "|||");
                let sh = parts.next().unwrap_or(&sheet);
                let addr = parts.next().unwrap_or("");
                return Ok(JumpResult {
                    status: JumpStatus::Found,
                    query_used: query,
                    message: format!("เลือกเซลล์ {addr} (ชีต {sh}) ใน Excel แล้ว"),
                });
            }
            if stdout == "NOT_RUNNING" {
                return Ok(JumpResult {
                    status: JumpStatus::WordNotRunning,
                    query_used: query,
                    message: "กรุณาเปิด Microsoft Excel ก่อนใช้งาน".to_string(),
                });
            }
            if stdout == "NO_DOCUMENT" {
                return Ok(JumpResult {
                    status: JumpStatus::NoActiveDocument,
                    query_used: query,
                    message: "ยังไม่ได้เปิดไฟล์ใน Microsoft Excel".to_string(),
                });
            }
        }
        Ok(JumpResult {
            status: JumpStatus::NotFound,
            query_used: text.to_string(),
            message: "ไม่พบข้อความนี้ใน Workbook ที่เปิดอยู่".to_string(),
        })
    }
}

pub fn replace_in_excel_cell(
    find_text: &str,
    replace_with: &str,
    source_part: &str,
) -> Result<JumpResult, WordBridgeError> {
    #[cfg(target_os = "windows")]
    {
        return win_bridge::replace_in_excel_win(find_text, replace_with, source_part);
    }

    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let _ = (replace_with, source_part);
        return Ok(JumpResult {
            status: JumpStatus::UnsupportedPlatform,
            query_used: find_text.to_string(),
            message: "รองรับการแก้ไข Microsoft Excel บน macOS และ Windows".to_string(),
        });
    }

    #[cfg(target_os = "macos")]
    {
        let (sheet, row_num) = parse_excel_source_part(source_part);
        let output = Command::new("osascript")
            .arg("-e")
            .arg(REPLACE_EXCEL_CELL_APPLESCRIPT)
            .arg(find_text.trim())
            .arg(replace_with.trim())
            .arg(&sheet)
            .arg(row_num.to_string())
            .output()?;
        if !output.status.success() {
            return Err(WordBridgeError::AppleScriptError(
                String::from_utf8_lossy(&output.stderr).trim().to_string(),
            ));
        }
        let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
        if let Some(rest) = stdout.strip_prefix("REPLACED_EXCEL|||") {
            let mut parts = rest.splitn(2, "|||");
            let sh = parts.next().unwrap_or(&sheet);
            let addr = parts.next().unwrap_or("");
            return Ok(JumpResult {
                status: JumpStatus::Replaced,
                query_used: find_text.to_string(),
                message: format!("แก้เซลล์ {addr} (ชีต {sh}) แล้ว (กด Cmd+S เพื่อซิงก์)"),
            });
        }
        if let Some(rest) = stdout.strip_prefix("IS_FORMULA|||") {
            let mut parts = rest.splitn(2, "|||");
            let sh = parts.next().unwrap_or(&sheet);
            let addr = parts.next().unwrap_or("");
            return Ok(JumpResult {
                status: JumpStatus::Found,
                query_used: find_text.to_string(),
                message: format!("เซลล์ {addr} (ชีต {sh}) เป็นสูตรคำนวณ (=) จึงเลือกให้แก้เองอย่างปลอดภัย"),
            });
        }
        Ok(JumpResult {
            status: JumpStatus::NotFound,
            query_used: find_text.to_string(),
            message: "ไม่พบเซลล์ที่ต้องการแก้ใน Excel".to_string(),
        })
    }
}

pub fn jump_to_ppt_slide(source_part: &str) -> Result<JumpResult, WordBridgeError> {
    #[cfg(target_os = "windows")]
    {
        return win_bridge::jump_to_ppt_win(source_part);
    }

    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        return Ok(JumpResult {
            status: JumpStatus::UnsupportedPlatform,
            query_used: source_part.to_string(),
            message: "รองรับการเชื่อมต่อ Microsoft PowerPoint บน macOS และ Windows".to_string(),
        });
    }

    #[cfg(target_os = "macos")]
    {
        let slide_num = source_part
            .strip_prefix("slide:")
            .or_else(|| source_part.strip_prefix("slide_notes:"))
            .and_then(|n| n.parse::<usize>().ok())
            .unwrap_or(1);
        let output = Command::new("osascript")
            .arg("-e")
            .arg(JUMP_PPT_SLIDE_APPLESCRIPT)
            .arg(slide_num.to_string())
            .output()?;
        if !output.status.success() {
            return Err(WordBridgeError::AppleScriptError(
                String::from_utf8_lossy(&output.stderr).trim().to_string(),
            ));
        }
        let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
        if stdout == "FOUND_SLIDE" {
            Ok(JumpResult {
                status: JumpStatus::Found,
                query_used: format!("Slide {slide_num}"),
                message: format!("เปิดสไลด์ #{slide_num} ใน PowerPoint แล้ว"),
            })
        } else {
            Ok(JumpResult {
                status: JumpStatus::NotFound,
                query_used: format!("Slide {slide_num}"),
                message: "กรุณาเปิดไฟล์งานนำเสนอใน Microsoft PowerPoint ก่อน".to_string(),
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_table_row_pipe_and_prioritizes_numeric_cell() {
        let candidates = build_search_candidates("รวมทั้งสิ้น | 14,500 บาท | (หนึ่งหมื่นสี่พันห้าร้อยบาทถ้วน)");
        assert!(!candidates.is_empty());
        assert_eq!(candidates[0], "14,500 บาท");
        assert!(candidates.iter().all(|c| !c.contains('|')));
    }

    #[test]
    fn truncates_long_thai_text_safely_within_word_limit() {
        let long_text = "ศูนย์ส่งเสริมการเรียนรู้ระดับอำเภอเสนา ".repeat(10);
        let candidates = build_search_candidates(&long_text);
        assert_eq!(candidates.len(), 2);
        assert!(candidates[0].chars().count() <= 120);
        assert!(candidates[1].chars().count() <= 48);
    }

    #[test]
    fn extracts_onedrive_and_sharepoint_relative_paths_with_thai_percent_decoding() {
        let personal = "https://d.docs.live.net/fca15edf90a1fa0b/%E0%B8%87%E0%B8%B2%E0%B8%99/Documents/report%202569.docx";
        let decoded = percent_decode_utf8(personal);
        assert_eq!(decoded, "https://d.docs.live.net/fca15edf90a1fa0b/งาน/Documents/report 2569.docx");
        let rels = extract_relative_paths_from_cloud_url(&decoded);
        assert!(rels.contains(&"งาน/Documents/report 2569.docx".to_string()));
        assert!(rels.contains(&"report 2569.docx".to_string()));
    }

    #[test]
    fn parses_live_word_dump_preserving_multiline_thai_table_rows() {
        let raw = concat!(
            "<<<BODY>>>ออกจากสำนักงาน วันที่ ๒๒ มิถุนายน ๒๕๖๙\r",
            "กลับถึงสำนักงาน วันที่ ๒๓ มิถุนายน ๒๕๖๙\r",
            "วัน เดือน ปี\r\u{0007}รายละเอียดการจ่าย\r\u{0007}จำนวนเงิน\r\u{0007}\r\u{0007}",
            "๒๒\rมิถุนายน\r๒๕๖๙\r\u{0007}ค่าชดเชย (ไป-กลับ ๔๖ กิโลเมตร กิโลเมตรละ ๔ บาท) เป็นเงิน\r\u{0007}๑๘๔\r\u{0007}\r\u{0007}",
            "รวมเงินทั้งสิ้น\r\u{0007}๑๘๔\r\u{0007}\r\u{0007}",
            "รวมทั้งสิ้น (ตัวอักษร) (- หนึ่งร้อยแปดสิบสี่บาทถ้วน-)"
        );
        let blocks = parse_live_word_dump(raw);
        let tables: Vec<&DocumentBlock> = blocks
            .iter()
            .filter(|b| b.section_type == SectionType::Table)
            .collect();
        assert_eq!(tables.len(), 3, "expected 3 table rows, got: {blocks:?}");
        assert!(tables[1].text.contains("๒๒ มิถุนายน ๒๕๖๙ | "));
        assert!(tables[1].text.ends_with("| ๑๘๔"));
        assert_eq!(tables[2].text, "รวมเงินทั้งสิ้น | ๑๘๔");
    }
}
