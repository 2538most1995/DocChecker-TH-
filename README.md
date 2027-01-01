# DocChecker TH (v5.8.0)

แอปพลิเคชันตรวจทานเอกสารภาษาไทยและเอกสารราชการ **100% Pure Rust** สำหรับ **macOS (Apple Silicon)** และ **Windows 10 / 11 (64-bit Portable)**  
ออกแบบให้เปิดใช้งานรวดเร็ว กินแรมต่ำมาก กิน CPU `0.0%` ตอนสแตนด์บาย และทำงานออฟไลน์ได้เต็มประสิทธิภาพ (พร้อมเชื่อมต่อ AI API เสริมเมื่อต้องการ)

---

## ความสามารถหลัก

- **ระบบตรวจ 4 ชั้น (4-Layer Audit Engine — Pure Rust ออฟไลน์ 100%)**
  - **Layer 1 (ภาษา, งานสารบรรณ & พจนานุกรมภาษาไทย 62,000+ คำ):** ตรวจคำสะกดผิด คำพิมพ์ตก/เพี้ยน คำซ้อน สระวรรณยุกต์ผิดลำดับ เลขไทย–อารบิกปะปน และคำเก่าที่เลิกใช้ (เช่น กศน. → สกร.)
  - **Layer 2 (องค์ประกอบบังคับเอกสารราชการ):** ตรวจรายการสำคัญของใบสำคัญรับเงิน, สัญญายืมเงินแบบ 8500, แบบ 8708, งานพัสดุ และโครงการ กผ-04
  - **Layer 3 (คณิตศาสตร์, อัตราเบิกจ่าย & วันที่):** ตรวจผลรวมตาราง, จำนวน × ราคาต่อหน่วย, เทียบตัวเลขกับคำอ่านบาทไทยในวงเล็บ, วันไป–กลับ, อัตราค่าน้ำมัน/เบี้ยเลี้ยง และเลขบัตรประชาชน Mod 11 (คำนวณด้วย Rust โดยตรงไม่ใช้ AI เดาเลข)
  - **Layer 4 (ตรวจข้ามเอกสารและลำดับเวลา):** ดึงเอกสารที่เปิดอยู่ทั้งหมดหรือโฟลเดอร์เพื่อเทียบลำดับวันที่ วงเงิน รหัสงบประมาณ และชื่อโครงการข้ามหลายฉบับ
- **โหมดการตรวจอิสระ 3 โหมด:** `หน่วยงานเรา (Master)` · `ที่อื่น (เสียงข้างมาก)` · `ทั่วไป`
- **รองรับไฟล์หลากหลาย:** `.docx`, `.doc`, `.xlsx`, `.xlsm`, `.xls`, `.ods`, `.pptx`, `.pdf`, `.csv`, `.txt`, `.md`, ข้อความจากคลิปบอร์ด และข้อความอิสระ
- **เชื่อมตรงกับโปรแกรมสำนักงาน:** ดึงเอกสารที่เปิดอยู่สด (Word / Excel / PowerPoint / PDF) และคลิก **ไปที่จุดนี้ ↗** / **แก้ใน Word/Excel** ได้ทันที
- **ทำงานเบื้องหลัง + คีย์ลัดระบบ (Global Hotkeys):**
  - macOS Menu Bar + Carbon Hotkeys (`⌥ ⌘ D / R / C` ปรับแต่งเองได้ในหน้าตั้งค่า)
  - Windows System Tray + Win32 Hotkeys (`Ctrl + Alt + D / R / C` ปรับแต่งเองได้ + ตัวเลือกเปิดพร้อม Windows อัตโนมัติ)
- **Optional AI API:** รองรับ Gemini (`gemini-3.5-flash-lite` ฯลฯ ด้วย `store: false`), OpenAI, Claude, และ Custom / Ollama

---

## โครงสร้างโปรเจกต์

```text
doc-checker-th/
├── src/
│   ├── main.rs               # Entry point (macOS AppKit / Windows iced)
│   ├── lib.rs                # Core DocCheckerEngine & persistence
│   ├── docx_parser.rs        # OOXML (.docx) parser
│   ├── universal_parser.rs   # Excel, PowerPoint, PDF, CSV, ODT/ODS, FreeText
│   ├── consistency.rs        # Entity, Number, Thai Baht Text & Majority-Vote engine
│   ├── gov_rules.rs          # Layer 1–4 Thai government & cross-document rules
│   ├── spellcheck.rs         # Offline Thai spellchecker & Real-Word typo engine
│   ├── ai_auditor.rs         # Optional AI API client (OS Native TLS)
│   ├── shortcuts.rs          # Cross-platform Global Hotkey config (shortcuts.json)
│   ├── watcher.rs            # File save watcher (OOXML Sync)
│   ├── word_bridge.rs        # macOS AppleScript/JXA Office & PDF bridge
│   ├── word_bridge_win.rs    # Windows COM Automation Office bridge
│   ├── macos_ui.rs           # Native macOS AppKit UI
│   ├── macos_hotkeys.rs      # Native macOS Carbon Global Hotkeys
│   ├── windows_ui.rs         # Native Windows UI (iced + tiny-skia + Responsive)
│   ├── win_icons.rs          # Crisp SF-Symbol-style vector icons for Windows
│   └── win_tray.rs           # Native Windows System Tray, Clipboard & Win32 Hotkeys
├── resources/                # Embedded Thai dictionary, Windows manifest/rc, sample profile
├── icons/                    # App icons (.icns, .ico, PNG)
├── scripts/
│   ├── bundle_macos.sh       # Build macOS .app & .dmg
│   └── build_windows.sh      # Cross-compile Windows x64 portable .exe & .zip
└── sample_docs/              # Sample test documents for unit/integration tests
```

---

## การทดสอบและ Build จาก Source

```bash
# รันชุดทดสอบทั้งหมด (44 tests)
cargo test

# Build & Package macOS (.app + .dmg)
./scripts/bundle_macos.sh

# Cross-compile & Package Windows x64 Portable (.exe + .zip) จาก macOS (ต้องมี mingw-w64)
./scripts/build_windows.sh
```
