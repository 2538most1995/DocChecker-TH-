#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
APP_NAME="DocChecker TH"
VERSION="5.8.0"
TARGET="x86_64-pc-windows-gnu"
OUT_DIR="$ROOT_DIR/target/bundle/DocChecker-TH-${VERSION}-Windows"
ZIP_PATH="$ROOT_DIR/target/bundle/DocChecker-TH-${VERSION}-Windows-x64.zip"

export PATH="$HOME/.cargo/bin:/opt/homebrew/bin:$PATH"
cd "$ROOT_DIR"

echo "==> Cross-compiling 100% Pure Rust Windows x64 release binary..."
cargo build --release --target "$TARGET"

EXE_SRC="$ROOT_DIR/target/$TARGET/release/doc-checker-th.exe"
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
rm -rf "$OUT_DIR" "$ROOT_DIR/target/bundle/windows" "$ZIP_PATH"
mkdir -p "$OUT_DIR"
cp "$EXE_SRC" "$OUT_DIR/${APP_NAME}.exe"
cp "$ROOT_DIR/resources/master_profile.example.json" "$OUT_DIR/master_profile.example.json"

{
  printf '\xEF\xBB\xBF'
  cat <<'TXT'
===============================================================
  DocChecker TH v5.8.0 (Windows 10 / 11 — 64-bit Portable)
  100% Pure Rust — ไม่ต้องติดตั้ง ดับเบิลคลิกใช้งานได้ทันที
===============================================================

1. วิธีเปิดใช้งาน:
   - แตกไฟล์ ZIP นี้ลงในโฟลเดอร์ใดก็ได้ (เช่น Desktop หรือ D:\DocCheckerTH)
   - ดับเบิลคลิกไฟล์ "DocChecker TH.exe"
   - หาก Windows SmartScreen แจ้งเตือน "Windows protected your PC"
     (เนื่องจากเป็นแอปที่ยังไม่ได้ซื้อใบรับรอง Microsoft Code Signing)
     ให้คลิก "More info" (ข้อมูลเพิ่มเติม) แล้วกด "Run anyway" (เรียกใช้ต่อไป)

2. ความสามารถครบชุด (เหมือนเวอร์ชัน macOS):
   - ตรวจเอกสารที่เปิดอยู่ใน Microsoft Word, Excel, PowerPoint แบบเรียลไทม์
     (รองรับไฟล์บนเครื่อง, OneDrive, และไฟล์ที่กำลังแก้ค้างยังไม่กด Ctrl+S)
   - กด "ไปที่จุดนี้" / "แก้ใน Word" / "แก้ใน Excel" ได้ตรงจุดทันที
   - ลากไฟล์หรือทั้งโฟลเดอร์มาวางบนหน้าต่างแอปได้ทันที
     รองรับ .docx, .doc, .xlsx, .xls, .ods, .csv, .pptx, .pdf, .odt, .rtf, .txt
   - ตรวจเอกสารราชการ 4 ชั้น (L1 สารบรรณ/สกร., L2 องค์ประกอบบังคับ,
     L3 คณิต/ผลรวมตาราง/คำอ่านข้ามบรรทัด/วันไป-กลับ, L4 ข้ามเอกสารและลำดับเวลา)
   - เลือกโหมดการตรวจได้ทันทีขณะตรวจจากแถบด้านบน:
     (1) หน่วยงานเรา (Master) — อิง Master Profile ของหน่วยงานเรา + ราชการ 4 ชั้น L1–L4
     (2) ที่อื่น (เสียงข้างมาก) — ตรวจเอกสารของหน่วยงานอื่นด้วยหลักเสียงข้างมาก (ไม่อิง Master เรา)
     (3) ทั่วไป — เอกสารธุรกิจ/บทความ/Excel (เสียงข้างมาก + คณิต + คำผิด)
   - ทำงานเบื้องหลังใน System Tray มุมขวาล่างได้ตลอด (กิน CPU 0%) — กด X จะซ่อนลงถาด
     คลิกไอคอนใน System Tray เพื่อเปิด/ซ่อน หรือคลิกขวาเพื่อเลือก "เปิดพร้อม Windows อัตโนมัติ" / "ออกจากโปรแกรม"
   - ปักหมุดลอยทับหน้าต่างอื่นได้ และรองรับทั้งโหมดสว่าง/มืด
   - รองรับ AI API เสริม (Gemini / OpenAI / Claude / Typhoon / Ollama)
     หากไม่ได้ใส่ API Key แอปจะทำงานออฟไลน์ 100% ด้วยระบบ Pure Rust ปกติ

3. ที่เก็บไฟล์ตั้งค่าบน Windows (ย้ายจาก Mac มาใส่ได้เลย):
   %APPDATA%\DocCheckerTH\master_profile.json
   %APPDATA%\DocCheckerTH\custom_dict.json
   %APPDATA%\DocCheckerTH\ai_config.json
TXT
} | awk '{printf "%s\r\n", $0}' > "$OUT_DIR/README_Windows.txt"

(cd "$ROOT_DIR/target/bundle" && zip -qr "$(basename "$ZIP_PATH")" "$(basename "$OUT_DIR")")
echo "==> Windows build ready!"
du -sh "$OUT_DIR/${APP_NAME}.exe" "$ZIP_PATH"
file "$OUT_DIR/${APP_NAME}.exe"
