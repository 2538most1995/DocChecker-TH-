#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
APP_NAME="DocChecker TH"
VERSION="$(awk -F'"' '/^version = / {print $2; exit}' "$ROOT_DIR/Cargo.toml")"
cd "$ROOT_DIR"
TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT_DIR/target}"
mkdir -p "$TARGET_DIR"
TARGET_DIR="$(cd "$TARGET_DIR" && pwd)"
TARGET="x86_64-pc-windows-gnu"
OUT_DIR="$TARGET_DIR/bundle/DocChecker-TH-${VERSION}-Windows"
ZIP_PATH="$TARGET_DIR/bundle/DocChecker-TH-${VERSION}-Windows-x64.zip"

export PATH="$HOME/.cargo/bin:/opt/homebrew/bin:$PATH"

echo "==> Cross-compiling 100% Pure Rust Windows x64 release binary..."
cargo build --release --locked --target "$TARGET"

EXE_SRC="$TARGET_DIR/$TARGET/release/doc-checker-th.exe"
if [[ ! -f "$EXE_SRC" ]]; then
  echo "ERROR: Expected binary not found at $EXE_SRC" >&2
  exit 1
fi

echo "==> Checking PE DLL imports (must ONLY use built-in Windows DLLs)..."
DLLS=$(x86_64-w64-mingw32-objdump -p "$EXE_SRC" | grep -i "DLL Name:" || true)
echo "$DLLS"
if echo "$DLLS" | grep -iqE "libgcc|libstdc\+\+|libwinpthread"; then
  echo "WARNING: Non-system MinGW runtime DLL detected! Check .cargo/config.toml rustflags." >&2
  exit 1
fi

echo "==> Assembling portable Windows folder & ZIP..."
rm -rf "$OUT_DIR" "$ZIP_PATH"
mkdir -p "$OUT_DIR"
cp "$EXE_SRC" "$OUT_DIR/${APP_NAME}.exe"
cp "$ROOT_DIR/resources/master_profile.example.json" "$OUT_DIR/master_profile.example.json"

{
  printf '\xEF\xBB\xBF'
  cat <<'TXT'
===============================================================
  DocChecker TH (Windows 10 / 11 — 64-bit Portable)
  100% Pure Rust — ไม่ต้องติดตั้ง ดับเบิลคลิกใช้งานได้ทันที
===============================================================

1. วิธีเปิดใช้งาน:
   - แตกไฟล์ ZIP นี้ลงในโฟลเดอร์ใดก็ได้ (เช่น Desktop หรือ D:\DocCheckerTH)
   - ดับเบิลคลิกไฟล์ "DocChecker TH.exe"
   - รุ่นนี้ยังไม่ได้ลงนามด้วยใบรับรอง Microsoft Code Signing โปรดตรวจสอบที่มาของไฟล์ก่อนเปิด

2. ความสามารถครบชุด (เหมือนเวอร์ชัน macOS):
   - ตรวจคำผิดออฟไลน์ได้ทันที ดูคำเดิมและคำแนะนำได้ในแท็บคำผิด
   - การตรวจด้วย AI จะส่งข้อความไปที่ผู้ให้บริการที่เลือก เอกสารยาวจะส่งเฉพาะบางส่วน
   - ตรวจเอกสารที่เปิดอยู่ใน Microsoft Word, Excel, PowerPoint แบบเรียลไทม์
     (รองรับไฟล์บนเครื่อง, OneDrive, และไฟล์ที่กำลังแก้ค้างยังไม่กด Ctrl+S)
   - กด "ไปที่จุดนี้" / "แก้ใน Word" / "แก้ใน Excel" ได้ตรงจุดทันที
   - ลากไฟล์หรือทั้งโฟลเดอร์มาวางบนหน้าต่างแอปได้ทันที
     รองรับ .docx, .doc, .xlsx, .xls, .ods, .csv, .pptx, .pdf, .odt, .rtf, .txt
   - ตรวจเอกสารราชการ 4 ชั้น (L1 สารบรรณ/สกร., L2 องค์ประกอบบังคับ,
     L3 คณิต/ผลรวมตาราง/คำอ่านข้ามบรรทัด/วันไป-กลับ, L4 ข้ามเอกสารและลำดับเวลา)
   - เลือกโหมดการตรวจได้ทันทีขณะตรวจจากแถบด้านบน:
     (1) หน่วยงานเรา — อิง Master Profile ของหน่วยงานเรา + ราชการ 4 ชั้น L1–L4
     (2) หน่วยงานอื่น — ตรวจเอกสารของหน่วยงานอื่นด้วยหลักเสียงข้างมาก (ไม่อิง Master เรา)
     (3) ทั่วไป — เอกสารธุรกิจ/บทความ/Excel (เสียงข้างมาก + คณิต + คำผิด)
   - ทำงานเบื้องหลังใน System Tray มุมขวาล่างได้ตลอด — กด X จะซ่อนลงถาด
     คลิกไอคอนใน System Tray เพื่อเปิด/ซ่อน หรือคลิกขวาเพื่อเลือก "เปิดพร้อม Windows อัตโนมัติ" / "ออกจากโปรแกรม"
   - ปักหมุดลอยทับหน้าต่างอื่นได้ และรองรับทั้งโหมดสว่าง/มืด
   - รองรับ AI API เสริม (Gemini / OpenAI / Claude / Typhoon / Ollama)
     หากปิด AI แอปจะตรวจออฟไลน์ ใช้ Ollama ในเครื่องได้โดยไม่ต้องใส่ API Key

3. ที่เก็บไฟล์ตั้งค่าบน Windows (ย้ายจาก Mac มาใส่ได้เลย):
   %APPDATA%\DocCheckerTH\master_profile.json
   %APPDATA%\DocCheckerTH\custom_dict.json
   %APPDATA%\DocCheckerTH\shortcuts.json
   %APPDATA%\DocCheckerTH\ai_config.json (อาจมี API Key ส่วนตัว อย่าส่งต่อ)
TXT
} | awk '{printf "%s\r\n", $0}' > "$OUT_DIR/README_Windows.txt"

(cd "$TARGET_DIR/bundle" && zip -qr "$(basename "$ZIP_PATH")" "$(basename "$OUT_DIR")")
echo "==> Windows build ready!"
du -sh "$OUT_DIR/${APP_NAME}.exe" "$ZIP_PATH"
file "$OUT_DIR/${APP_NAME}.exe"
