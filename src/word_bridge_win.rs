//! Windows Microsoft Office COM Bridge (Word / Excel / PowerPoint)
//!
//! เชื่อมต่อเอกสารที่เปิดทำงานอยู่บน Windows 10/11 ผ่าน PowerShell + COM Automation
//! โดยใช้ `CREATE_NO_WINDOW` (ไม่มีหน้าจอดำโผล่) และส่งภาษาไทยผ่าน UTF-16 Environment Variables
//! ทำให้ไม่เกิดปัญหา Encoding เพี้ยนแม้ใช้ Windows ภาษาไทยหรืออังกฤษ

use crate::docx_parser::{DocumentBlock, SectionType};
use crate::word_bridge::{
    build_search_candidates, extract_relative_paths_from_cloud_url, parse_excel_source_part,
    parse_live_word_dump, percent_decode_utf8, ActiveAppKind, ActiveOfficeDocument,
    ActiveWordDocument, JumpResult, JumpStatus, WordBridgeError,
};
use std::collections::BTreeSet;
use std::fs;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;

const CREATE_NO_WINDOW: u32 = 0x08000000;

fn run_ps(script: &str, envs: &[(&str, &str)]) -> Result<String, WordBridgeError> {
    let full_script = format!(
        "[Console]::OutputEncoding = [System.Text.Encoding]::UTF8\n$OutputEncoding = [System.Text.Encoding]::UTF8\n{script}"
    );
    let mut cmd = Command::new("powershell.exe");
    cmd.args([
        "-NoProfile",
        "-NonInteractive",
        "-ExecutionPolicy",
        "Bypass",
        "-Command",
        &full_script,
    ])
    .creation_flags(CREATE_NO_WINDOW);

    for &(k, v) in envs {
        cmd.env(k, v);
    }

    let output = cmd.output()?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        if !stderr.is_empty() {
            return Err(WordBridgeError::AppleScriptError(format!(
                "เชื่อมต่อ Microsoft Office บน Windows ไม่สำเร็จ: {stderr}"
            )));
        }
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

fn resolve_windows_onedrive_url(url: &str, file_name: &str) -> Option<PathBuf> {
    let mut roots: Vec<PathBuf> = Vec::new();
    for env_key in ["OneDriveCommercial", "OneDriveConsumer", "OneDrive"] {
        if let Some(val) = std::env::var_os(env_key) {
            let p = PathBuf::from(val);
            if p.is_dir() && !roots.contains(&p) {
                roots.push(p);
            }
        }
    }
    if let Some(profile) = std::env::var_os("USERPROFILE") {
        let prof = PathBuf::from(profile);
        if let Ok(rd) = fs::read_dir(&prof) {
            for ent in rd.flatten() {
                let name = ent.file_name().to_string_lossy().to_string();
                if name.starts_with("OneDrive") && ent.path().is_dir() && !roots.contains(&ent.path()) {
                    roots.push(ent.path());
                }
            }
        }
    }
    if roots.is_empty() {
        return None;
    }

    let decoded = percent_decode_utf8(url);
    let candidates = extract_relative_paths_from_cloud_url(&decoded);
    for root in &roots {
        for rel in &candidates {
            let norm_rel = rel.replace('/', "\\");
            let full = root.join(norm_rel);
            if full.is_file() {
                return Some(full);
            }
        }
    }

    let clean_name = percent_decode_utf8(file_name);
    if !clean_name.is_empty() {
        for root in &roots {
            if let Some(found) = find_file_bounded(root, &clean_name, 4) {
                return Some(found);
            }
        }
    }
    None
}

fn find_file_bounded(dir: &Path, target_name: &str, depth: usize) -> Option<PathBuf> {
    let entries = fs::read_dir(dir).ok()?;
    let mut subdirs = Vec::new();
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_file() {
            if let Some(name) = p.file_name().and_then(|n| n.to_str()) {
                if name.eq_ignore_ascii_case(target_name) {
                    return Some(p);
                }
            }
        } else if depth > 0 && p.is_dir() {
            let dname = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if !dname.starts_with('.') {
                subdirs.push(p);
            }
        }
    }
    for sub in subdirs {
        if let Some(found) = find_file_bounded(&sub, target_name, depth - 1) {
            return Some(found);
        }
    }
    None
}

pub fn get_active_word_document_win() -> Result<Option<ActiveWordDocument>, WordBridgeError> {
    let script = r#"
try {
    $word = [Runtime.InteropServices.Marshal]::GetActiveObject("Word.Application")
    if ($word.Documents.Count -eq 0) { Write-Output "NO_DOCUMENT"; exit 0 }
    $doc = $word.ActiveDocument
    $name = $doc.Name
    $full = $doc.FullName
    $dirty = if (-not $doc.Saved) { "DIRTY_" } else { "" }
    if ($full -match '^https?://') {
        Write-Output ($dirty + "CLOUD|" + $name + "|" + $full)
    } elseif ($full -match '^[A-Za-z]:\\' -or $full.StartsWith('\\')) {
        Write-Output ($dirty + "PATH|" + $name + "|" + $full)
    } else {
        Write-Output ("UNSAVED|" + $name + "|" + $full)
    }
} catch {
    Write-Output "NOT_RUNNING"
}
"#;
    let stdout = run_ps(script, &[])?;
    if stdout.is_empty() || stdout == "NOT_RUNNING" || stdout == "NO_DOCUMENT" {
        return Ok(None);
    }
    let mut parts = stdout.splitn(3, '|');
    let raw_kind = parts.next().unwrap_or("");
    let doc_name = parts.next().unwrap_or("document.docx").trim().to_string();
    let raw_loc = parts.next().unwrap_or("").trim().to_string();
    let (has_unsaved_edits, kind) = if let Some(r) = raw_kind.strip_prefix("DIRTY_") {
        (true, r)
    } else {
        (false, raw_kind)
    };

    match kind {
        "PATH" => {
            let p = PathBuf::from(&raw_loc);
            if p.is_file() {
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
            if let Some(local) = resolve_windows_onedrive_url(&raw_loc, &doc_name) {
                Ok(Some(ActiveWordDocument::LocalFile {
                    path: local,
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

pub fn probe_specific_app_win(
    app: ActiveAppKind,
) -> Result<Option<ActiveOfficeDocument>, WordBridgeError> {
    match app {
        ActiveAppKind::MicrosoftWord => match get_active_word_document_win()? {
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
        ActiveAppKind::MicrosoftExcel => {
            let script = r#"
try {
    $xl = [Runtime.InteropServices.Marshal]::GetActiveObject("Excel.Application")
    if ($xl.Workbooks.Count -eq 0) { Write-Output "NO_DOCUMENT"; exit 0 }
    $wb = $xl.ActiveWorkbook
    $name = $wb.Name
    $full = $wb.FullName
    $dirty = if (-not $wb.Saved) { "DIRTY_" } else { "" }
    if ($full -match '^https?://') {
        Write-Output ($dirty + "CLOUD|" + $name + "|" + $full)
    } elseif ($full -match '^[A-Za-z]:\\' -or $full.StartsWith('\\')) {
        Write-Output ($dirty + "PATH|" + $name + "|" + $full)
    } else {
        Write-Output ("UNSAVED|" + $name + "|" + $full)
    }
} catch {
    Write-Output "NOT_RUNNING"
}
"#;
            parse_com_probe_line(app, "excel", &run_ps(script, &[])?)
        }
        ActiveAppKind::MicrosoftPowerPoint => {
            let script = r#"
try {
    $pp = [Runtime.InteropServices.Marshal]::GetActiveObject("PowerPoint.Application")
    if ($pp.Presentations.Count -eq 0) { Write-Output "NO_DOCUMENT"; exit 0 }
    $pr = $pp.ActivePresentation
    $name = $pr.Name
    $full = $pr.FullName
    if ($full -match '^https?://') {
        Write-Output ("CLOUD|" + $name + "|" + $full)
    } elseif ($full -match '^[A-Za-z]:\\' -or $full.StartsWith('\\')) {
        Write-Output ("PATH|" + $name + "|" + $full)
    } else {
        Write-Output ("UNSAVED|" + $name + "|" + $full)
    }
} catch {
    Write-Output "NOT_RUNNING"
}
"#;
            parse_com_probe_line(app, "ppt", &run_ps(script, &[])?)
        }
        _ => Ok(None),
    }
}

fn parse_com_probe_line(
    app: ActiveAppKind,
    prefix: &str,
    stdout: &str,
) -> Result<Option<ActiveOfficeDocument>, WordBridgeError> {
    if stdout.is_empty() || stdout == "NOT_RUNNING" || stdout == "NO_DOCUMENT" {
        return Ok(None);
    }
    let mut parts = stdout.splitn(3, '|');
    let raw_kind = parts.next().unwrap_or("");
    let name = parts.next().unwrap_or("document").trim().to_string();
    let loc = parts.next().unwrap_or("").trim().to_string();
    let (has_unsaved_edits, kind) = if let Some(r) = raw_kind.strip_prefix("DIRTY_") {
        (true, r)
    } else {
        (false, raw_kind)
    };
    match kind {
        "PATH" => {
            let p = PathBuf::from(&loc);
            if p.is_file() {
                Ok(Some(ActiveOfficeDocument::LocalFile {
                    app,
                    source_key: format!("{prefix}:{}", p.display()),
                    path: p,
                    display_name: name,
                    via_onedrive: false,
                    has_unsaved_edits,
                }))
            } else {
                Ok(Some(ActiveOfficeDocument::LiveUnsavedOrCloud {
                    app,
                    display_name: name,
                    source_key: format!("{prefix}:live:{loc}"),
                }))
            }
        }
        "CLOUD" => {
            if let Some(local) = resolve_windows_onedrive_url(&loc, &name) {
                Ok(Some(ActiveOfficeDocument::LocalFile {
                    app,
                    source_key: format!("{prefix}:{}", local.display()),
                    path: local,
                    display_name: name,
                    via_onedrive: true,
                    has_unsaved_edits,
                }))
            } else {
                Ok(Some(ActiveOfficeDocument::LiveUnsavedOrCloud {
                    app,
                    display_name: name,
                    source_key: format!("{prefix}:cloud:{loc}"),
                }))
            }
        }
        "UNSAVED" => Ok(Some(ActiveOfficeDocument::LiveUnsavedOrCloud {
            app,
            display_name: name,
            source_key: format!("{prefix}:unsaved:{loc}"),
        })),
        _ => Ok(None),
    }
}

pub fn list_all_open_office_documents_win() -> Vec<ActiveOfficeDocument> {
    let script = r#"
$lines = New-Object System.Collections.Generic.List[string]
try {
    $word = [Runtime.InteropServices.Marshal]::GetActiveObject("Word.Application")
    foreach ($d in $word.Documents) {
        $n = $d.Name; $f = $d.FullName
        if ($f -match '^https?://') { $lines.Add("WORD|||CLOUD|||$n|||$f") }
        elseif ($f -match '^[A-Za-z]:\\' -or $f.StartsWith('\\')) { $lines.Add("WORD|||PATH|||$n|||$f") }
        else { $lines.Add("WORD|||UNSAVED|||$n|||$f") }
    }
} catch {}
try {
    $xl = [Runtime.InteropServices.Marshal]::GetActiveObject("Excel.Application")
    foreach ($wb in $xl.Workbooks) {
        $n = $wb.Name; $f = $wb.FullName
        if ($f -match '^https?://') { $lines.Add("EXCEL|||CLOUD|||$n|||$f") }
        elseif ($f -match '^[A-Za-z]:\\' -or $f.StartsWith('\\')) { $lines.Add("EXCEL|||PATH|||$n|||$f") }
        else { $lines.Add("EXCEL|||UNSAVED|||$n|||$f") }
    }
} catch {}
try {
    $pp = [Runtime.InteropServices.Marshal]::GetActiveObject("PowerPoint.Application")
    foreach ($pr in $pp.Presentations) {
        $n = $pr.Name; $f = $pr.FullName
        if ($f -match '^https?://') { $lines.Add("PPT|||CLOUD|||$n|||$f") }
        elseif ($f -match '^[A-Za-z]:\\' -or $f.StartsWith('\\')) { $lines.Add("PPT|||PATH|||$n|||$f") }
        else { $lines.Add("PPT|||UNSAVED|||$n|||$f") }
    }
} catch {}
$lines -join "`n"
"#;

    let Ok(stdout) = run_ps(script, &[]) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();

    for line in stdout.lines() {
        let parts: Vec<&str> = line.trim().split("|||").collect();
        if parts.len() < 4 {
            continue;
        }
        let (app, prefix) = match parts[0] {
            "WORD" => (ActiveAppKind::MicrosoftWord, "word"),
            "EXCEL" => (ActiveAppKind::MicrosoftExcel, "excel"),
            "PPT" => (ActiveAppKind::MicrosoftPowerPoint, "ppt"),
            _ => continue,
        };
        let combined = format!("{}|{}|{}", parts[1], parts[2], parts[3]);
        if let Ok(Some(doc)) = parse_com_probe_line(app, prefix, &combined) {
            let key = match &doc {
                ActiveOfficeDocument::LocalFile { source_key, .. } => source_key.clone(),
                ActiveOfficeDocument::LiveUnsavedOrCloud { source_key, .. } => source_key.clone(),
            };
            if seen.insert(key) {
                out.push(doc);
            }
        }
    }
    out
}

pub fn extract_live_blocks_from_word_win(
    target_name: Option<&str>,
) -> Result<Vec<DocumentBlock>, WordBridgeError> {
    let script = r#"
try {
    $word = [Runtime.InteropServices.Marshal]::GetActiveObject("Word.Application")
    if ($word.Documents.Count -eq 0) { exit 0 }
    $doc = $word.ActiveDocument
    $wanted = $env:DC_DOC_NAME
    if ($wanted) {
        foreach ($d in $word.Documents) {
            if ($d.Name -eq $wanted) { $doc = $d; break }
        }
    }
    $sb = New-Object System.Text.StringBuilder
    try {
        foreach ($sec in $doc.Sections) {
            $ht = $sec.Headers.Item(1).Range.Text
            if ($ht -and $ht.Trim().Length -gt 0) {
                [void]$sb.Append("<<<HDR>>>").Append($ht).Append("`n")
            }
        }
    } catch {}
    [void]$sb.Append("<<<BODY>>>").Append($doc.Content.Text).Append("`n")
    try {
        foreach ($sec in $doc.Sections) {
            $ft = $sec.Footers.Item(1).Range.Text
            if ($ft -and $ft.Trim().Length -gt 0) {
                [void]$sb.Append("<<<FTR>>>").Append($ft).Append("`n")
            }
        }
    } catch {}
    [Console]::Write($sb.ToString())
} catch {}
"#;
    let envs = match target_name {
        Some(n) if !n.is_empty() => vec![("DC_DOC_NAME", n)],
        _ => vec![],
    };
    let raw = run_ps(script, &envs)?;
    if raw.is_empty() {
        return Ok(Vec::new());
    }
    Ok(parse_live_word_dump(&raw))
}

pub fn extract_live_blocks_from_app_win(
    app: ActiveAppKind,
    target_name: Option<&str>,
) -> Result<Vec<DocumentBlock>, WordBridgeError> {
    match app {
        ActiveAppKind::MicrosoftWord => extract_live_blocks_from_word_win(target_name),
        ActiveAppKind::MicrosoftExcel => {
            let script = r#"
try {
    $xl = [Runtime.InteropServices.Marshal]::GetActiveObject("Excel.Application")
    if ($xl.Workbooks.Count -eq 0) { exit 0 }
    $wb = $xl.ActiveWorkbook
    foreach ($ws in $wb.Worksheets) {
        $used = $ws.UsedRange
        $rStart = $used.Row
        $rCount = [Math]::Min($used.Rows.Count, 400)
        $cCount = [Math]::Min($used.Columns.Count, 30)
        for ($r = 1; $r -le $rCount; $r++) {
            $cells = New-Object System.Collections.Generic.List[string]
            for ($c = 1; $c -le $cCount; $c++) {
                $v = $used.Cells.Item($r, $c).Text
                if ($v -and $v.Trim().Length -gt 0) { $cells.Add($v.Trim()) }
            }
            if ($cells.Count -gt 0) {
                $rowNum = $rStart + $r - 1
                Write-Output ("<<<ROW:" + $ws.Name + "|" + $rowNum + ">>>" + ($cells -join " | "))
            }
        }
    }
} catch {}
"#;
            let raw = run_ps(script, &[])?;
            let mut blocks = Vec::new();
            for line in raw.lines() {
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
        ActiveAppKind::MicrosoftPowerPoint => {
            let script = r#"
try {
    $pp = [Runtime.InteropServices.Marshal]::GetActiveObject("PowerPoint.Application")
    if ($pp.Presentations.Count -eq 0) { exit 0 }
    $pr = $pp.ActivePresentation
    for ($i = 1; $i -le $pr.Slides.Count; $i++) {
        $sld = $pr.Slides.Item($i)
        foreach ($shp in $sld.Shapes) {
            if ($shp.HasTextFrame -eq -1 -and $shp.TextFrame.HasText -eq -1) {
                $t = $shp.TextFrame.TextRange.Text
                if ($t -and $t.Trim().Length -gt 0) {
                    Write-Output ("<<<SLIDE:" + $i + ">>>" + ($t -replace "[\r\n]+", " "))
                }
            }
        }
    }
} catch {}
"#;
            let raw = run_ps(script, &[])?;
            let mut blocks = Vec::new();
            for line in raw.lines() {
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
        _ => Ok(Vec::new()),
    }
}

pub fn jump_to_word_win(
    text: &str,
    occurrence_index: usize,
) -> Result<JumpResult, WordBridgeError> {
    let candidates = build_search_candidates(text);
    if candidates.is_empty() {
        return Ok(JumpResult {
            status: JumpStatus::NotFound,
            query_used: String::new(),
            message: "ไม่มีข้อความสำหรับค้นหาใน Word".to_string(),
        });
    }
    let script = r#"
$findText = $env:DC_FIND
$targetOcc = [int]$env:DC_OCC
if ($targetOcc -lt 1) { $targetOcc = 1 }
try {
    $word = [Runtime.InteropServices.Marshal]::GetActiveObject("Word.Application")
} catch {
    Write-Output "NOT_RUNNING"; exit 0
}
if ($word.Documents.Count -eq 0) { Write-Output "NO_DOCUMENT"; exit 0 }
$doc = $word.ActiveDocument
$rng = $doc.Range(0, 0)
$rng.Select()
$found = 0
for ($i = 0; $i -lt $targetOcc; $i++) {
    $f = $word.Selection.Find
    $f.ClearFormatting()
    $ok = $f.Execute($findText, $false, $false, $false, $false, $false, $true, 0)
    if ($ok) { $found++ } else { break }
}
if ($found -gt 0) {
    $word.Activate()
    try { $word.ActiveWindow.Activate() } catch {}
    Write-Output "FOUND"
} else {
    Write-Output "NOT_FOUND"
}
"#;
    let occ_str = occurrence_index.max(1).to_string();
    for query in candidates {
        let out = run_ps(script, &[("DC_FIND", &query), ("DC_OCC", &occ_str)])?;
        match out.as_str() {
            "FOUND" => {
                return Ok(JumpResult {
                    status: JumpStatus::Found,
                    query_used: query,
                    message: "ไฮไลต์ตำแหน่งที่พบใน Microsoft Word แล้ว".to_string(),
                });
            }
            "NOT_RUNNING" => {
                return Ok(JumpResult {
                    status: JumpStatus::WordNotRunning,
                    query_used: query,
                    message: "กรุณาเปิด Microsoft Word ก่อนใช้งานปุ่มนี้".to_string(),
                });
            }
            "NO_DOCUMENT" => {
                return Ok(JumpResult {
                    status: JumpStatus::NoActiveDocument,
                    query_used: query,
                    message: "ยังไม่ได้เปิดเอกสารใน Microsoft Word".to_string(),
                });
            }
            _ => {}
        }
    }
    Ok(JumpResult {
        status: JumpStatus::NotFound,
        query_used: text.to_string(),
        message: "ไม่พบข้อความนี้ในเอกสารที่เปิดอยู่ (อาจถูกแก้ไขไปแล้ว)".to_string(),
    })
}

pub fn replace_in_word_win(
    find_text: &str,
    replace_with: &str,
    occurrence_index: usize,
) -> Result<JumpResult, WordBridgeError> {
    let script = r#"
$findText = $env:DC_FIND
$repText = $env:DC_REPLACE
$targetOcc = [int]$env:DC_OCC
if ($targetOcc -lt 1) { $targetOcc = 1 }
try {
    $word = [Runtime.InteropServices.Marshal]::GetActiveObject("Word.Application")
} catch {
    Write-Output "NOT_RUNNING"; exit 0
}
if ($word.Documents.Count -eq 0) { Write-Output "NO_DOCUMENT"; exit 0 }
$doc = $word.ActiveDocument
$rng = $doc.Range(0, 0)
$rng.Select()
$found = 0
for ($i = 0; $i -lt $targetOcc; $i++) {
    $f = $word.Selection.Find
    $f.ClearFormatting()
    $ok = $f.Execute($findText, $false, $false, $false, $false, $false, $true, 0)
    if ($ok) { $found++ } else { break }
}
if ($found -gt 0) {
    $word.Selection.Text = $repText
    $word.Activate()
    try { $word.ActiveWindow.Activate() } catch {}
    Write-Output "REPLACED"
} else {
    Write-Output "NOT_FOUND"
}
"#;
    let occ_str = occurrence_index.max(1).to_string();
    let out = run_ps(
        script,
        &[
            ("DC_FIND", find_text.trim()),
            ("DC_REPLACE", replace_with.trim()),
            ("DC_OCC", &occ_str),
        ],
    )?;
    match out.as_str() {
        "REPLACED" => Ok(JumpResult {
            status: JumpStatus::Replaced,
            query_used: find_text.to_string(),
            message: format!("แก้เป็น \"{}\" ใน Word แล้ว (กด Ctrl+S เพื่อบันทึก)", replace_with.trim()),
        }),
        "NOT_RUNNING" => Ok(JumpResult {
            status: JumpStatus::WordNotRunning,
            query_used: find_text.to_string(),
            message: "กรุณาเปิด Microsoft Word ก่อนแก้ไข".to_string(),
        }),
        "NO_DOCUMENT" => Ok(JumpResult {
            status: JumpStatus::NoActiveDocument,
            query_used: find_text.to_string(),
            message: "ยังไม่ได้เปิดเอกสารใน Microsoft Word".to_string(),
        }),
        _ => Ok(JumpResult {
            status: JumpStatus::NotFound,
            query_used: find_text.to_string(),
            message: "ไม่พบคำนี้ในเอกสารที่เปิดอยู่ (อาจถูกแก้ไขไปแล้ว)".to_string(),
        }),
    }
}

pub fn jump_to_excel_win(text: &str, source_part: &str) -> Result<JumpResult, WordBridgeError> {
    let (sheet, row_num) = parse_excel_source_part(source_part);
    let candidates = build_search_candidates(text);
    let script = r#"
$findText = $env:DC_FIND
$sheetName = $env:DC_SHEET
$rowHint = [int]$env:DC_ROW
try {
    $xl = [Runtime.InteropServices.Marshal]::GetActiveObject("Excel.Application")
} catch {
    Write-Output "NOT_RUNNING"; exit 0
}
if ($xl.Workbooks.Count -eq 0) { Write-Output "NO_DOCUMENT"; exit 0 }
$wb = $xl.ActiveWorkbook
$ws = $wb.ActiveSheet
if ($sheetName) {
    try { $ws = $wb.Worksheets.Item($sheetName) } catch {}
}
$ws.Activate()
$cell = $null
if ($rowHint -gt 0) {
    try { $cell = $ws.Rows.Item($rowHint).Find($findText) } catch {}
}
if ($cell -eq $null) {
    try { $cell = $ws.UsedRange.Find($findText) } catch {}
}
if ($cell -ne $null) {
    $cell.Select() | Out-Null
    $addr = $cell.Address($false, $false)
    Write-Output ("FOUND_EXCEL|||" + $ws.Name + "|||" + $addr)
} else {
    Write-Output "NOT_FOUND"
}
"#;
    let row_str = row_num.to_string();
    for query in candidates {
        let out = run_ps(
            script,
            &[("DC_FIND", &query), ("DC_SHEET", &sheet), ("DC_ROW", &row_str)],
        )?;
        if let Some(rest) = out.strip_prefix("FOUND_EXCEL|||") {
            let mut parts = rest.splitn(2, "|||");
            let sh = parts.next().unwrap_or(&sheet);
            let addr = parts.next().unwrap_or("");
            return Ok(JumpResult {
                status: JumpStatus::Found,
                query_used: query,
                message: format!("เลือกเซลล์ {addr} (ชีต {sh}) ใน Excel แล้ว"),
            });
        }
        if out == "NOT_RUNNING" {
            return Ok(JumpResult {
                status: JumpStatus::WordNotRunning,
                query_used: query,
                message: "กรุณาเปิด Microsoft Excel ก่อนใช้งาน".to_string(),
            });
        }
    }
    Ok(JumpResult {
        status: JumpStatus::NotFound,
        query_used: text.to_string(),
        message: "ไม่พบข้อความนี้ใน Workbook ที่เปิดอยู่".to_string(),
    })
}

pub fn replace_in_excel_win(
    find_text: &str,
    replace_with: &str,
    source_part: &str,
) -> Result<JumpResult, WordBridgeError> {
    let (sheet, row_num) = parse_excel_source_part(source_part);
    let script = r#"
$findText = $env:DC_FIND
$repText = $env:DC_REPLACE
$sheetName = $env:DC_SHEET
$rowHint = [int]$env:DC_ROW
try {
    $xl = [Runtime.InteropServices.Marshal]::GetActiveObject("Excel.Application")
} catch {
    Write-Output "NOT_RUNNING"; exit 0
}
if ($xl.Workbooks.Count -eq 0) { Write-Output "NO_DOCUMENT"; exit 0 }
$wb = $xl.ActiveWorkbook
$ws = $wb.ActiveSheet
if ($sheetName) {
    try { $ws = $wb.Worksheets.Item($sheetName) } catch {}
}
$ws.Activate()
$cell = $null
if ($rowHint -gt 0) {
    try { $cell = $ws.Rows.Item($rowHint).Find($findText) } catch {}
}
if ($cell -eq $null) {
    try { $cell = $ws.UsedRange.Find($findText) } catch {}
}
if ($cell -eq $null) { Write-Output "NOT_FOUND"; exit 0 }
$cell.Select() | Out-Null
$addr = $cell.Address($false, $false)
$fml = [string]$cell.Formula
if ($cell.HasFormula -or $fml.StartsWith("=")) {
    Write-Output ("IS_FORMULA|||" + $ws.Name + "|||" + $addr)
    exit 0
}
$cur = [string]$cell.Value2
$cell.Value2 = $cur.Replace($findText, $repText)
Write-Output ("REPLACED_EXCEL|||" + $ws.Name + "|||" + $addr)
"#;
    let row_str = row_num.to_string();
    let out = run_ps(
        script,
        &[
            ("DC_FIND", find_text.trim()),
            ("DC_REPLACE", replace_with.trim()),
            ("DC_SHEET", &sheet),
            ("DC_ROW", &row_str),
        ],
    )?;
    if let Some(rest) = out.strip_prefix("REPLACED_EXCEL|||") {
        let mut parts = rest.splitn(2, "|||");
        let sh = parts.next().unwrap_or(&sheet);
        let addr = parts.next().unwrap_or("");
        return Ok(JumpResult {
            status: JumpStatus::Replaced,
            query_used: find_text.to_string(),
            message: format!("แก้เซลล์ {addr} (ชีต {sh}) แล้ว (กด Ctrl+S เพื่อบันทึก)"),
        });
    }
    if let Some(rest) = out.strip_prefix("IS_FORMULA|||") {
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

pub fn jump_to_ppt_win(source_part: &str) -> Result<JumpResult, WordBridgeError> {
    let slide_num = source_part
        .strip_prefix("slide:")
        .or_else(|| source_part.strip_prefix("slide_notes:"))
        .and_then(|n| n.parse::<usize>().ok())
        .unwrap_or(1);
    let script = r#"
$num = [int]$env:DC_SLIDE
try {
    $pp = [Runtime.InteropServices.Marshal]::GetActiveObject("PowerPoint.Application")
    if ($pp.Presentations.Count -eq 0) { Write-Output "NO_DOCUMENT"; exit 0 }
    $pp.ActiveWindow.View.GotoSlide($num)
    $pp.Activate()
    Write-Output "FOUND_SLIDE"
} catch {
    Write-Output "NOT_FOUND"
}
"#;
    let out = run_ps(script, &[("DC_SLIDE", &slide_num.to_string())])?;
    if out == "FOUND_SLIDE" {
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

pub fn jump_to_pdf_win(
    text: &str,
    source_part: &str,
    occurrence_index: usize,
    file_path: Option<&std::path::Path>,
) -> Result<JumpResult, WordBridgeError> {
    let page_num = super::parse_pdf_page_number(source_part).unwrap_or(0);
    let search_query = build_search_candidates(text)
        .into_iter()
        .next()
        .unwrap_or_else(|| text.trim().to_string());
    let search_short: String = search_query.chars().take(48).collect();
    let occ = occurrence_index.max(1);
    let pdf_path = file_path
        .filter(|p| p.is_file())
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_default();

    let script = r#"
$query = $env:DC_QUERY
$pageStr = $env:DC_PAGE
$occNum = [int]$env:DC_OCC
$pdfPath = $env:DC_PDF_PATH
if ($query) {
    try { Set-Clipboard -Value $query } catch {}
}
$wshell = New-Object -ComObject WScript.Shell
$activated = $false
$viewer = ""
foreach ($name in @("Adobe Acrobat", "Acrobat Reader", "Foxit", "SumatraPDF", "Microsoft Edge", "Google Chrome")) {
    if ($wshell.AppActivate($name)) {
        $activated = $true
        $viewer = $name
        break
    }
}
if (-not $activated -and $pdfPath -and (Test-Path $pdfPath)) {
    try {
        Start-Process $pdfPath
        Start-Sleep -Milliseconds 850
        $activated = $true
        $viewer = "PDF Viewer"
    } catch {}
}
if (-not $activated) {
    Write-Output "NO_VIEWER"
    exit 0
}
Start-Sleep -Milliseconds 220
if ($query) {
    $wshell.SendKeys("^f")
    Start-Sleep -Milliseconds 220
    $wshell.SendKeys("^a")
    Start-Sleep -Milliseconds 60
    $wshell.SendKeys("^v")
    Start-Sleep -Milliseconds 120
    $wshell.SendKeys("{ENTER}")
    Start-Sleep -Milliseconds 300
    if ($occNum -gt 1 -and $occNum -le 12) {
        for ($i = 1; $i -lt $occNum; $i++) {
            $wshell.SendKeys("{ENTER}")
            Start-Sleep -Milliseconds 140
        }
    }
} elseif ([int]$pageStr -gt 0) {
    if ($viewer -like "*Acrobat*" -or $viewer -like "*Foxit*") {
        $wshell.SendKeys("^+n")
        Start-Sleep -Milliseconds 180
        $wshell.SendKeys($pageStr)
        Start-Sleep -Milliseconds 80
        $wshell.SendKeys("{ENTER}")
    } elseif ($viewer -like "*Sumatra*") {
        $wshell.SendKeys("^g")
        Start-Sleep -Milliseconds 180
        $wshell.SendKeys($pageStr)
        Start-Sleep -Milliseconds 80
        $wshell.SendKeys("{ENTER}")
    }
}
Write-Output ("JUMPED_PDF|||" + $viewer)
"#;

    let page_s = page_num.to_string();
    let occ_s = occ.to_string();
    let out = run_ps(
        script,
        &[
            ("DC_QUERY", &search_short),
            ("DC_PAGE", &page_s),
            ("DC_OCC", &occ_s),
            ("DC_PDF_PATH", &pdf_path),
        ],
    )?;
    let page_lbl = if page_num > 0 {
        format!("หน้า #{page_num}")
    } else {
        "จุดที่พบ".to_string()
    };

    if let Some(viewer) = out.strip_prefix("JUMPED_PDF|||") {
        Ok(JumpResult {
            status: JumpStatus::Found,
            query_used: search_short.clone(),
            message: format!(
                "ไปยัง{page_lbl} และค้นหา \"{}\" ใน {viewer} แล้ว",
                super::truncate_preview(&search_short, 24)
            ),
        })
    } else {
        Ok(JumpResult {
            status: JumpStatus::NotFound,
            query_used: search_short,
            message: format!("กรุณาเปิดไฟล์ PDF ก่อน (คัดลอกคำค้นให้แล้ว · {page_lbl})"),
        })
    }
}
