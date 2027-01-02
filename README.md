# DocChecker TH 5.9.0

แอปตรวจทานเอกสารภาษาไทยสำหรับ macOS บน Apple Silicon และ Windows 10/11 รุ่น 64 บิต ตรวจออฟไลน์ได้ทันที และเลือกใช้ AI เพื่อตรวจบริบทเพิ่มเติมได้

## เริ่มใช้งาน

1. บน Mac เปิด DocChecker TH ใน Applications ส่วน Windows ให้แตกไฟล์ ZIP ทั้งโฟลเดอร์แล้วเปิด `DocChecker TH.exe`
2. เลือก **หน่วยงานเรา** เพื่อเทียบกับข้อมูลที่ตั้งไว้ เลือก **หน่วยงานอื่น** เพื่อเทียบข้อมูลภายในเอกสารราชการ หรือเลือก **ทั่วไป** สำหรับบทความและเอกสารธุรกิจ
3. ลากไฟล์มาวาง กด **เปิดไฟล์** หรือไปที่ **ข้อความ** เพื่อพิมพ์หรือวางข้อความ
4. ในแท็บ **คำผิด** อ่านคำเดิมและคำแนะนำคู่กับข้อความรอบข้าง ตรวจสอบก่อนกดแก้ในแอปสำนักงานหรือคัดลอกไปใช้ กด **+ พจนานุกรม** เพื่อยกเว้นศัพท์เฉพาะ
5. ใช้แท็บ **ชุด L4** เมื่อต้องการเปรียบเทียบหลายเอกสาร หลังแก้ต้นฉบับให้กดรีเฟรชชุดก่อนตรวจด้วย AI อีกครั้ง

## การซ่อนไอคอน

- **Mac** เปิดตั้งค่าจากรูปเฟือง แล้วเลือก **แสดงเฉพาะในแถบเมนู (ซ่อนจาก Dock)** ที่ด้านล่างของหน้าต่าง หรือคลิกขวาที่ไอคอนแถบเมนูแล้วเลือกตัวเลือกเดียวกัน มีผลทันทีและจำค่าเมื่อเปิดแอปครั้งถัดไป ค่าเริ่มต้นคือซ่อนจาก Dock กด × เพื่อเก็บหน้าต่าง และคลิกไอคอนแถบเมนูเพื่อเรียกกลับมา
- **Windows** กด × เพื่อเก็บหน้าต่างใน System Tray คลิกไอคอนเพื่อแสดงอีกครั้ง หรือคลิกขวาเพื่อออกจากโปรแกรม

## สิ่งที่เปลี่ยนใน 5.9.0

- ขยายกฎสะกดและบริบทจาก 85 เป็น 184 คู่ แก้การนับคำซ้ำและตำแหน่งคำที่อยู่ในย่อหน้าเดียวกัน แยกสระหรือวรรณยุกต์ซ้ำหลายจุด และลดการเตือนในลิงก์ อีเมล พาธ Windows และข้อความในเครื่องหมายแบ็กทิก
- AI ต้องอ้างข้อความที่หาได้ในส่วนที่ส่งไปตรวจ แอปกรองคำแนะนำซ้ำและคำที่ตรงกับพจนานุกรมผู้ใช้ เมื่อเปลี่ยนเอกสารหรือตรวจใหม่ระหว่างรอ จะข้ามคำตอบของรอบก่อน
- หน้าหลักทั้งสองระบบใช้สี ข้อความ และโครงร่างเดียวกัน ปรับ Windows ให้จัดวางอักษรไทยและไอคอนตามระดับการขยายหน้าจอ
- เปิดแท็บ **คำผิด** หรือ **สอดคล้อง** เพื่อสั่งตรวจด้วย AI ได้โดยตรง

## การใช้ AI และข้อมูลส่วนตัว

เปิด **ตั้งค่า → AI API** เลือกผู้ให้บริการ กรอกคีย์และชื่อโมเดล ทดสอบการเชื่อมต่อ แล้วบันทึก เลือกตรวจเฉพาะเมื่อกดปุ่มได้ เมื่อใช้บริการออนไลน์ แอปส่งข้อความจากเอกสาร ชื่อไฟล์ และข้อมูลอ้างอิงตามโหมดที่เลือกไปยังผู้ให้บริการ เอกสารยาวจะส่งตัวอย่างช่วงต้น กลาง และท้าย โดยแจ้งว่า AI ตรวจเพียงบางส่วน ระบบออฟไลน์ยังตรวจข้อความทั้งหมดที่อ่านได้จากไฟล์

หากใช้ Ollama ในเครื่อง เลือก **Custom / Ollama** ใส่ชื่อโมเดลที่ติดตั้ง ใช้ `http://localhost:11434/v1/chat/completions` และเว้นคีย์ว่างได้ หลีกเลี่ยงการส่งต่อไฟล์ `ai_config.json` เพราะอาจมีคีย์ส่วนตัว

สำหรับการตั้งค่า Claude ใหม่ แอปใช้ `claude-sonnet-4-6` หากยังใช้ `claude-sonnet-4-20250514` จากรุ่นก่อน ให้เลือกโมเดลที่บัญชีรองรับตาม[ประกาศของ Anthropic](https://platform.claude.com/docs/en/release-notes/overview) แอปจะเก็บชื่อโมเดลที่เคยระบุเองไว้

## หน้าจอเปรียบเทียบ

| macOS | Windows รุ่นพรีวิว |
| --- | --- |
| ![หน้าแรกบน Mac](docs/screens/macos-home.png) | ![ตัวอย่างหน้าแรกบน Windows](docs/screens/windows-home-preview.png) |
| ![ผลตรวจคำผิดบน Mac](docs/screens/macos-spelling.png) | ![ตัวอย่างผลตรวจคำผิดบน Windows](docs/screens/windows-spelling-preview.png) |

ภาพทั้งสองระบบใช้ข้อความทดสอบเดียวกัน ฝั่ง Windows เรนเดอร์จากโค้ดส่วนติดต่อผู้ใช้บน Mac โดยใช้ฟอนต์ทดแทน ลักษณะตัวอักษรและระยะห่างอาจต่างออกไปเมื่อใช้งานบน Windows จริง

## ความสามารถหลัก

- **ระบบตรวจ 4 ชั้น (4-Layer Audit Engine — Pure Rust ออฟไลน์ 100%)**
  - **Layer 1 (ภาษา, งานสารบรรณ & พจนานุกรมภาษาไทย 62,000+ คำ):** ตรวจคำสะกดผิด คำพิมพ์ตก/เพี้ยน คำซ้อน สระวรรณยุกต์ผิดลำดับ เลขไทย–อารบิกปะปน และคำเก่าที่เลิกใช้ (เช่น กศน. → สกร.)
  - **Layer 2 (องค์ประกอบบังคับเอกสารราชการ):** ตรวจรายการสำคัญของใบสำคัญรับเงิน, สัญญายืมเงินแบบ 8500, แบบ 8708, งานพัสดุ และโครงการ กผ-04
  - **Layer 3 (คณิตศาสตร์, อัตราเบิกจ่าย & วันที่):** ตรวจผลรวมตาราง, จำนวน × ราคาต่อหน่วย, เทียบตัวเลขกับคำอ่านบาทไทยในวงเล็บ, วันไป–กลับ, อัตราค่าน้ำมัน/เบี้ยเลี้ยง และเลขบัตรประชาชน Mod 11 (คำนวณด้วย Rust โดยตรงไม่ใช้ AI เดาเลข)
  - **Layer 4 (ตรวจข้ามเอกสารและลำดับเวลา):** ดึงเอกสารที่เปิดอยู่ทั้งหมดหรือโฟลเดอร์เพื่อเทียบลำดับวันที่ วงเงิน รหัสงบประมาณ และชื่อโครงการข้ามหลายฉบับ
- **โหมดการตรวจอิสระ 3 โหมด:** `หน่วยงานเรา` · `หน่วยงานอื่น` · `ทั่วไป`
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
├── tests/thai_sentences.rs  # 20 ประโยคที่ต้องแก้ และ 40 ข้อความที่ไม่ควรเตือน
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
│   ├── ui_design.rs          # ชุดสี ขนาดหน้าต่าง และข้อความร่วมกัน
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
# รันชุดทดสอบทั้งหมด รวม AI จำลองบน localhost
cargo test --locked

# ทดสอบเฉพาะ 60 ข้อความภาษาไทย
cargo test --locked --test thai_sentences

# สร้าง .app และ .dmg โดยไม่เปลี่ยนแอปในเครื่อง
./scripts/bundle_macos.sh --no-install

# เมื่อต้องการติดตั้ง ให้ปิดแอปก่อน สคริปต์จะสำรองรุ่นเดิมไว้ใน target/bundle
./scripts/bundle_macos.sh

# Cross-compile & Package Windows x64 Portable (.exe + .zip) จาก macOS (ต้องมี mingw-w64)
./scripts/build_windows.sh
```

ชุดทดสอบประโยคเป็นกรณีตัวอย่างที่คัดเลือกไว้ ผลทดสอบไม่ใช่ค่าความแม่นยำของเอกสารทุกประเภท ไฟล์ Mac สำหรับใช้งานในเครื่องลงนามแบบ ad hoc ส่วนไฟล์ Windows ไม่ได้ลงนามด้วยใบรับรองสำหรับเผยแพร่
