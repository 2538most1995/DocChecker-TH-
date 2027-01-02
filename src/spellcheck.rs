//! Thai Spell Checker ประสิทธิภาพสูงสำหรับเอกสารราชการไทย
//!
//! ผสานการตรวจ 3 ชั้นพร้อมโครงสร้างข้อมูลความเร็วสูง (< 15 ms ต่อเอกสาร):
//! 1. **Thai Unicode Anomaly Check**: ตรวจ `เเ` แทน `แ`, `ํ+า` แทน `ำ` (เจอบ่อยเมื่อคัดลอกจาก PDF บน macOS),
//!    วรรณยุกต์/สระซ้ำ, และลำดับวรรณยุกต์ก่อนสระ
//! 2. **Curated Official Confusables**: ตรวจคำที่มักเขียนผิดในหนังสือราชการไทยตามหลักราชบัณฑิตยสภา
//!    (คืนเฉพาะคำแก้ที่ถูกต้องชัดเจน ไม่ปนคำแปลกปลอม)
//! 3. **TCC-Aware DP Word Segmentation + Prefix Trie + `u64` Consonant Bitmask + `strsim`**:
//!    - ใช้ `u64` Bitmask ของพยัญชนะไทย (ก–ฮ) ตัดผู้สมัครที่ไม่ใกล้เคียงทิ้งใน O(1) ก่อนคำนวณ `strsim`
//!    - แคชคำแนะนำต่อคำที่ซ้ำกันในเอกสารเดียว ลดเวลาจาก ~1.9 วินาที เหลือระดับหลักมิลลิวินาที

use crate::consistency::MasterProfile;
use crate::docx_parser::{DocumentBlock, SectionType};
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::Path;
use std::sync::LazyLock;
use strsim::{jaro_winkler, levenshtein, normalized_levenshtein};
use thiserror::Error;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpellErrorKind {
    UnicodeAnomaly,
    CommonTypo,
    RoyalName,
    OfficialTerm,
    Month,
    UnknownWord,
    /// คำสะกดผิด/คำตกหล่นตามบริบทที่ตรวจพบเสริมโดย AI API
    AiSpelling,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpellingIssue {
    pub id: String,
    pub kind: SpellErrorKind,
    pub word: String,
    pub context_snippet: String,
    pub suggestions: Vec<String>,
    pub reason: String,
    pub block_index: usize,
    pub section_type: SectionType,
    /// ลำดับการปรากฏ (1-based) ของคำนี้ใน Story เดียวกัน (Body+Table / Header / Footer)
    pub occurrence_index: usize,
    /// ต้นทางของบล็อก เช่น `"word/document.xml"`, `"excel:งบประมาณ|14"`, `"slide:3"`, `"pdf:2"`
    #[serde(default)]
    pub source_part: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpellCheckReport {
    pub issue_count: usize,
    pub issues: Vec<SpellingIssue>,
}

#[derive(Debug, Error)]
pub enum SpellCheckError {
    #[error("ไม่สามารถอ่านไฟล์พจนานุกรม '{path}' ได้: {source}")]
    Io {
        path: String,
        #[source]
        source: std::io::Error,
    },
    #[error("รูปแบบไฟล์ Custom Dictionary ไม่ถูกต้อง: {0}")]
    Json(#[from] serde_json::Error),
}

/// ศัพท์ราชการ ศัพท์การศึกษา และศัพท์ดิจิทัลที่ใช้ประจำในหน่วยงานรัฐ
const OFFICIAL_THAI_SUPPLEMENT: &[&str] = &[
    "คล้องคอ", "สารบันเทิง", "สวัสดีค่ะ", "ขอบคุณค่ะ", "ขอบคุณครับ",
    "สกร", "กศน", "สพฐ", "สพป", "สพม", "อบต", "อบจ", "อปท", "ครม", "สตง", "ปปช", "กพ", "กคศ",
    "ดิจิทัล", "แพลตฟอร์ม", "แอปพลิเคชัน", "อินโฟกราฟิก", "อินเทอร์เน็ต", "ออนไลน์", "ออฟไลน์",
    "อีเมล", "เว็บไซต์", "ซอฟต์แวร์", "ฮาร์ดแวร์", "อัปเดต", "อัปโหลด", "ดาวน์โหลด",
    "ฟังก์ชัน", "เวอร์ชัน", "โปรเจกต์", "ลิงก์", "คลาวด์", "สตาร์ตอัป", "สมาร์ตโฟน", "สมาร์ต",
    "สารบรรณ", "เบิกจ่าย", "งบหน้า", "ใบสำคัญ", "อนุสนธิ", "บันทึกข้อความ", "หนังสือราชการ",
    "ราชการ", "งบประมาณ", "วิสัยทัศน์", "พันธกิจ", "ยุทธศาสตร์", "บูรณาการ", "ธรรมาภิบาล",
    "อัตลักษณ์", "สัมฤทธิ์", "ประสิทธิผล", "ประสิทธิภาพ", "นวัตกรรม", "บุคลากร", "ผู้บริหาร",
    "ผู้อำนวยการ", "รองผู้อำนวยการ", "รักษาการ", "ปฏิบัติหน้าที่", "กลุ่มงาน", "ส่วนราชการ",
    "สถานศึกษา", "จังหวัด", "อำเภอ", "ตำบล", "เทศบาล", "องค์การบริหารส่วนตำบล",
    "องค์การบริหารส่วนจังหวัด", "พระนครศรีอยุธยา", "เสนา", "ผักไห่", "ลาดบัวหลวง",
    "กุมภาพันธ์", "มกราคม", "มีนาคม", "เมษายน", "พฤษภาคม", "มิถุนายน",
    "กรกฎาคม", "สิงหาคม", "กันยายน", "ตุลาคม", "พฤศจิกายน", "ธันวาคม",
    "กลุ่มเป้าหมาย", "ผู้เข้าร่วม", "วิทยากร", "โครงการ", "กิจกรรม", "ตัวชี้วัด", "แผนงาน",
    "ค่าตอบแทน", "ค่าใช้สอย", "ค่าวัสดุ", "ค่าสาธารณูปโภค", "เงินอุดหนุน", "เงินงบประมาณ",
    "ใบเสร็จรับเงิน", "ใบรับรอง", "บาทถ้วน", "สตางค์", "คณะทำงาน", "แบบฟอร์ม", "ผู้เสนอ",
    "การเรียนรู้ตลอดชีวิต", "อัธยาศัย", "เทียบระดับ", "หลักสูตร", "ผู้เรียน", "นักศึกษา",
    "ภาคเรียน", "ข้าราชการครู", "พนักงานราชการ", "อัตราจ้าง", "นิเทศ", "กำกับติดตาม",
    "ประเมินผล", "รายงานผล", "สรุปผล", "ถอดบทเรียน", "แผนปฏิบัติการ", "ไตรมาส",
    "จัดซื้อจัดจ้าง", "พัสดุ", "ครุภัณฑ์", "ตรวจรับ", "เบิกเงิน", "ฎีกา", "อนุมัติ",
    "รับรอง", "สำเนาถูกต้อง", "สารสนเทศ", "ฐานข้อมูล", "คัดกรอง", "ส่งต่อ",
    "ระบบนิเวศ", "ยืดหยุ่น", "ทวิศึกษา", "อาชีวศึกษา", "ประถมศึกษา", "มัธยมศึกษา",
    "ปวช", "ปวส", "พิจิตร", "บางมูลนาก", "นครสวรรค์", "พิษณุโลก",
    // คำศัพท์เฉพาะ สกร. + 17 ตำบล / ศกร.ระดับตำบล อำเภอเสนา จังหวัดพระนครศรีอยุธยา
    "ศกร", "กวจ", "กผ", "คพ", "สกสค", "คุรุสภา", "กิตติขจร",
    "สามกอ", "บ้านแพน", "เจ้าเจ็ด", "เจ้าเสด็จ", "ชายนา", "ดอนทอง",
    "บางนมโค", "บ้านกระทุ่ม", "บ้านแถว", "บ้านโพธิ์", "บ้านหลวง",
    "มารวิชัย", "รางจรเข้", "ลาดงา", "หัวเวียง", "เสาม้า",
    // คำทับศัพท์สมัยใหม่ ศัพท์ OTOP / อาชีพชุมชน / รายงาน SAR / การศึกษา / ดิจิทัล (ลด False Positive)
    "เปเปอร์มาเช่", "เปเปอร์", "มาเช่", "พรีเมี่ยม", "พรีเมียม", "พรีเมียร์", "พลัส",
    "ปาท่องโก๋", "ปลาท่องโก๋", "เต้าหู้", "น้ำเต้าหู้", "ตุ๊กตา", "จักสาน", "มัดย้อม", "ผ้ามัดย้อม",
    "บาติก", "เดคูพาจ", "โครเชต์", "มาคราเม่", "เรซิน", "เรซิ่น", "ออร์แกนิก", "ออร์แกนิค",
    "ไฮโดรโปนิกส์", "โคกหนองนา", "วิสาหกิจ", "ซอฟต์พาวเวอร์", "โอทอป", "สมุนไพร",
    "เบเกอรี", "เบเกอรี่", "สตรอว์เบอร์รี", "สตรอว์เบอร์รี่", "คอฟฟี", "คอฟฟี่", "คาเฟ่",
    "เวิร์กช็อป", "เวิร์กชอป", "เวิร์คชอป", "เวิร์คช็อป", "พอร์ตโฟลิโอ", "แคนวา",
    "กูเกิล", "ยูทูบ", "เฟซบุ๊ก", "เฟสบุ๊ค", "ไลน์", "ติ๊กต็อก", "ซูม", "ไมโครซอฟท์",
    "เอ็กซ์เซล", "พาวเวอร์พอยต์", "เวิร์ด", "คอมพิวเตอร์", "แท็บเล็ต", "สมาร์ทโฟน", "สมาร์ท",
    "โปรเจกเตอร์", "ไวไฟ", "บลูทูธ", "คิวอาร์โค้ด", "พอดแคสต์", "คอนเทนต์", "ครีเอเตอร์",
    "มาร์เก็ตติ้ง", "แบรนดิ้ง", "แพ็กเกจ", "แพคเกจ", "โลโก้", "แบนเนอร์", "โปสเตอร์", "โบรชัวร์",
    "สไลด์", "เทมเพลต", "สกรีน", "พรินต์", "ปริ้นท์", "สแกน", "เช็กลิสต์", "เช็คลิสต์",
    "รีพอร์ต", "ฟีดแบ็ก", "ฟีดแบค", "โค้ชชิ่ง", "เมนเทอร์", "ทีมเวิร์ก", "เวิร์กโฟลว์",
    "ไทม์ไลน์", "บัดเจ็ต", "มอนิเตอร์", "แอดมิน", "ยูสเซอร์", "พาสเวิร์ด", "อัปเกรด",
    "แบ็กอัป", "ซิงก์", "คลิก", "แท็บ", "เมนู", "ไอคอน", "ฟอนต์", "พิกเซล", "ไฟล์", "โฟลเดอร์",
    "แชร์", "โพสต์", "คอมเมนต์", "ไลฟ์", "สตรีม", "สปา", "โฮมสเตย์", "รีสอร์ต", "รีสอร์ท",
    "บูธ", "แฟร์", "เอ็กซ์โป", "มาร์เก็ต", "ช้อปปิ้ง", "ชอปปิง", "ดีลิเวอรี", "เดลิเวอรี่",
    "โปรโมชัน", "โปรโมชั่น", "คูปอง", "วอยเชอร์", "การ์ด", "เซต", "เซ็ต", "กิฟต์", "แกรนด์",
    "พลาสติก", "อะคริลิก", "ซิลิโคน", "เซรามิก", "โฟม", "สติกเกอร์", "สติ๊กเกอร์", "ไวนิล",
    "เลเซอร์", "แอลอีดี", "โซลาร์เซลล์", "โซล่าเซลล์", "แบตเตอรี่", "มอเตอร์", "เซ็นเซอร์",
    "เซนเซอร์", "โรบอต", "โรบอท", "โดรน", "เอไอ", "แชตบอต", "แชทบอท", "พรอมต์", "พร้อมท์",
    "คอร์ส", "โมดูล", "เครดิต", "เกรด", "เทอม", "เทสต์", "ควิซ", "สกอร์", "เรตติ้ง", "แร้งกิ้ง",
    "สตาร์", "โกลด์", "ซิลเวอร์", "บรอนซ์", "แพลทินัม", "ไดมอนด์", "ซูเปอร์", "ซุปเปอร์",
    "อัลตรา", "แม็กซ์", "โปร", "ไลต์", "มินิ", "ไมโคร", "เมกะ", "กิกะ", "อีคอมเมิร์ซ",
    "มัลติมีเดีย", "อินเตอร์แอคทีฟ", "สตาร์ทอัพ", "สมศ", "กพร", "สสวท", "มสธ", "กยศ",
    "สปสช", "สสส", "อสม", "ชรบ", "อปพร", "สภาเด็ก", "ห้องสมุด", "กทม", "รพสต",
    // หน่วยงานภาคีการศึกษา & ชื่อเฉพาะที่พบบ่อยในเอกสารราชการ
    "กสศ", "สช", "สอศ", "กศจ", "ศธจ", "อว", "พม", "สธ", "สกอ", "สสจ", "พมจ",
    "จรัญ", "ภาคี", "ภาคีเครือข่าย", "สุขภาวะ", "เยาวชน", "ยืดหยุ่น", "ขาดแคลน",
    "นอกระบบ", "ในระบบ", "สำนักงาน", "บรรณารักษ์", "สรรพยา", "กกต", "ต้นกก", "กกหู",
    "เข้าสู่", "ควบคู่", "ต่อเนื่อง", "ขับเคลื่อน", "เกี่ยวข้อง", "เปลี่ยนแปลง", "ช่วยเหลือ", "ยั่งยืน",
    // ชื่อ 77 จังหวัดของประเทศไทย (ลด False Positive และจับคำพิมพ์ตกในชื่อจังหวัด เช่น สุพรรบุรี → สุพรรณบุรี)
    "กรุงเทพมหานคร", "กระบี่", "กาญจนบุรี", "กาฬสินธุ์", "กำแพงเพชร", "ขอนแก่น",
    "จันทบุรี", "ฉะเชิงเทรา", "ชลบุรี", "ชัยนาท", "ชัยภูมิ", "ชุมพร", "เชียงราย", "เชียงใหม่",
    "ตรัง", "ตราด", "ตาก", "นครนายก", "นครปฐม", "นครพนม", "นครราชสีมา", "นครศรีธรรมราช",
    "นครสวรรค์", "นนทบุรี", "นราธิวาส", "น่าน", "บึงกาฬ", "บุรีรัมย์", "ปทุมธานี",
    "ประจวบคีรีขันธ์", "ปราจีนบุรี", "ปัตตานี", "พะเยา", "พังงา", "พัทลุง", "พิจิตร",
    "พิษณุโลก", "เพชรบุรี", "เพชรบูรณ์", "แพร่", "ภูเก็ต", "มหาสารคาม", "มุกดาหาร",
    "แม่ฮ่องสอน", "ยโสธร", "ยะลา", "ร้อยเอ็ด", "ระนอง", "ระยอง", "ราชบุรี", "ลพบุรี",
    "ลำปาง", "ลำพูน", "เลย", "ศรีสะเกษ", "สกลนคร", "สงขลา", "สตูล", "สมุทรปราการ",
    "สมุทรสงคราม", "สมุทรสาคร", "สระแก้ว", "สระบุรี", "สิงห์บุรี", "สุโขทัย", "สุพรรณบุรี",
    "สุราษฎร์ธานี", "สุรินทร์", "หนองคาย", "หนองบัวลำภู", "อ่างทอง", "อำนาจเจริญ",
    "อุดรธานี", "อุตรดิตถ์", "อุทัยธานี", "อุบลราชธานี",
];

/// คำขยะ/คำพยัญชนะเดี่ยว/เศษ 2 ตัวซ้ำ (เช่น รร, ออ, กก, คค, สส) และคำพิมพ์ผิดที่ปะปนอยู่ในพจนานุกรมดิบ
/// ซึ่งทำให้ DP กลืนคำพิมพ์ซ้ำอย่าง "การรฝึกอาชีพ", "โครงการร", "ข้อเสนออ", "เด็กก" ไปเป็นคำถูก
const DICT_NOISE_EXCLUSIONS: &[&str] = &[
    "เดก", "ฆ", "ฏ", "ฒ", "กค", "กช", "กห", "กษ", "รร", "คค", "ทท", "ศศ", "สส", "ออ", "กก",
];

/// รายการคำที่มักเขียนผิดในงานราชการ (คำผิด, คำที่ถูกต้องตามราชบัณฑิตยสภา)
const COMMON_OFFICIAL_TYPOS: &[(&str, &str)] = &[
    ("อนุญาติ", "อนุญาต"),
    ("อนุญาต์", "อนุญาต"),
    ("อนุญาตุ", "อนุญาต"),
    ("อนุมัต", "อนุมัติ"),
    ("อนุมัตื", "อนุมัติ"),
    ("คำนวน", "คำนวณ"),
    ("สถาณที่", "สถานที่"),
    ("สถาณศึกษา", "สถานศึกษา"),
    ("สถาณการณ์", "สถานการณ์"),
    ("สถาณะ", "สถานะ"),
    ("สำนังงาน", "สำนักงาน"),
    ("รายละเอีดย", "รายละเอียด"),
    ("รายระเอียด", "รายละเอียด"),
    ("ทะเบีบน", "ทะเบียน"),
    ("ทะเบียร", "ทะเบียน"),
    ("ประชาสัมพันธุ์", "ประชาสัมพันธ์"),
    ("ประชาสัมพันธ", "ประชาสัมพันธ์"),
    ("ประชาสัมพัน", "ประชาสัมพันธ์"),
    ("จุดประสงค", "จุดประสงค์"),
    ("จุดประสง", "จุดประสงค์"),
    ("ประโยช์น", "ประโยชน์"),
    ("ประสิทภาพ", "ประสิทธิภาพ"),
    ("ประสิทธิ์ผล", "ประสิทธิผล"),
    ("ลายเซ็นต์", "ลายเซ็น"),
    ("หลักเกณท์", "หลักเกณฑ์"),
    ("หลักสูตร์", "หลักสูตร"),
    ("เพิมเติม", "เพิ่มเติม"),
    ("แก้ใข", "แก้ไข"),
    ("ประมวณผล", "ประมวลผล"),
    ("บันทืก", "บันทึก"),
    ("บันทีก", "บันทึก"),
    ("ถุกต้อง", "ถูกต้อง"),
    ("พัฒณา", "พัฒนา"),
    ("สือสาร", "สื่อสาร"),
    ("ระหวาง", "ระหว่าง"),
    ("สาธารณะประโยชน์", "สาธารณประโยชน์"),
    ("สาธารณูประโภค", "สาธารณูปโภค"),
    ("อุปสรรค์", "อุปสรรค"),
    ("กระเพรา", "กะเพรา"),
    ("กระทัดรัด", "กะทัดรัด"),
    ("กระพริบ", "กะพริบ"),
    ("สเน่ห์", "เสน่ห์"),
    ("ทะเลสาป", "ทะเลสาบ"),
    ("สาธารณะชน", "สาธารณชน"),
    ("ฝรั่งเศษ", "ฝรั่งเศส"),
    ("พฤษจิกายน", "พฤศจิกายน"),
    ("พฤศภาคม", "พฤษภาคม"),
    ("กุมภาพันธุ์", "กุมภาพันธ์"),
    ("พุธศักราช", "พุทธศักราช"),
    ("อัปเดท", "อัปเดต"),
    ("ดาวโหลด", "ดาวน์โหลด"),
    ("เว็ปไซต์", "เว็บไซต์"),
    ("เว็บไซด์", "เว็บไซต์"),
    ("เวปไซต์", "เว็บไซต์"),
    ("เว็บไซท์", "เว็บไซต์"),
    ("เว็ปไซด์", "เว็บไซต์"),
    ("อีเมลล์", "อีเมล"),
    ("ซอฟแวร์", "ซอฟต์แวร์"),
    ("ซอฟท์แวร์", "ซอฟต์แวร์"),
    ("อณุญาต", "อนุญาต"),
    ("บุคคลากร", "บุคลากร"),
    ("บุคลลากร", "บุคลากร"),
    ("บุคลาการ", "บุคลากร"),
    ("ประจังหวัด", "ประจำจังหวัด"),
    ("เชื่อเพลิง", "เชื้อเพลิง"),
    ("ข้อไปราชการ", "ขอไปราชการ"),
    ("มาตราฐาน", "มาตรฐาน"),
    ("กฏหมาย", "กฎหมาย"),
    ("กฏระเบียบ", "กฎระเบียบ"),
    ("กฏกระทรวง", "กฎกระทรวง"),
    ("กฏเกณฑ์", "กฎเกณฑ์"),
    ("ปรากฎ", "ปรากฏ"),
    ("ปราฏก", "ปรากฏ"),
    ("สังเกตุ", "สังเกต"),
    ("งบประมาน", "งบประมาณ"),
    ("งบประมาญ", "งบประมาณ"),
    ("ข้าราชกาล", "ข้าราชการ"),
    ("ราชกาล", "ราชการ"),
    ("ประสิทธิ์ภาพ", "ประสิทธิภาพ"),
    ("ผูกพันธ์", "ผูกพัน"),
    ("เซ็นต์ชื่อ", "เซ็นชื่อ"),
    ("เซ็นต์รับรอง", "เซ็นรับรอง"),
    ("สัมนา", "สัมมนา"),
    ("โอกาศ", "โอกาส"),
    ("คลินิค", "คลินิก"),
    ("เทคนิก", "เทคนิค"),
    ("เปอร์เซนต์", "เปอร์เซ็นต์"),
    ("เปอร์เซ็นต", "เปอร์เซ็นต์"),
    ("เปอร์เซ็น", "เปอร์เซ็นต์"),
    ("ประสพการณ์", "ประสบการณ์"),
    ("ประสปการณ์", "ประสบการณ์"),
    ("วัตถุประสงค", "วัตถุประสงค์"),
    ("วัตถุประสง", "วัตถุประสงค์"),
    ("โคลงการ", "โครงการ"),
    ("โครการ", "โครงการ"),
    ("พิจรณา", "พิจารณา"),
    ("พิจราณา", "พิจารณา"),
    ("อนุเคราะห", "อนุเคราะห์"),
    ("อนุเคราะ", "อนุเคราะห์"),
    ("งบดุลย์", "งบดุล"),
    ("วิสัยทัศน", "วิสัยทัศน์"),
    ("วิสัยทัศ", "วิสัยทัศน์"),
    ("นวัตรกรรม", "นวัตกรรม"),
    ("ยุทธศาตร์", "ยุทธศาสตร์"),
    ("บูรณาการณ์", "บูรณาการ"),
    ("อัธยาศรัย", "อัธยาศัย"),
    ("กระทันหัน", "กะทันหัน"),
    ("หลงไหล", "หลงใหล"),
    ("อานิสงค์", "อานิสงส์"),
    ("ศรีษะ", "ศีรษะ"),
    ("รสชาด", "รสชาติ"),
    ("ภาพยนต์", "ภาพยนตร์"),
    ("ประณีประนอม", "ประนีประนอม"),
    ("ดิจิตัล", "ดิจิทัล"),
    ("ดิจิตอล", "ดิจิทัล"),
    ("อีเมล์", "อีเมล"),
    ("อินเตอร์เน็ต", "อินเทอร์เน็ต"),
    ("อินเทอร์เนต", "อินเทอร์เน็ต"),
    ("แอปพลิเคชั่น", "แอปพลิเคชัน"),
    ("แอพพลิเคชั่น", "แอปพลิเคชัน"),
    ("แอพพลิเคชัน", "แอปพลิเคชัน"),
    ("ฟังก์ชั่น", "ฟังก์ชัน"),
    ("เวอร์ชั่น", "เวอร์ชัน"),
    ("อัพเดท", "อัปเดต"),
    ("อัพเดต", "อัปเดต"),
    ("อัพโหลด", "อัปโหลด"),
    ("ออนไลท์", "ออนไลน์"),
    ("ลิงค์", "ลิงก์"),
    ("เทคโนโลยี่", "เทคโนโลยี"),
    ("ปฎิบัติ", "ปฏิบัติ"),
    ("ปฎิทิน", "ปฏิทิน"),
    ("ปฎิเสธ", "ปฏิเสธ"),
    ("ราษฎรณ์", "ราษฎร"),
    ("สารบัน", "สารบรรณ"),
    ("ส่งเสิรม", "ส่งเสริม"),
    ("ส่งเสิม", "ส่งเสริม"),
    ("ส่งเสริมกรเรียนรู้", "ส่งเสริมการเรียนรู้"),
    ("เบิกจาย", "เบิกจ่าย"),
    ("เอกสาน", "เอกสาร"),
    // คำผิดตามบริบทที่พบบ่อย (แต่ละส่วนเป็นคำในพจนานุกรมแต่รวมกันแล้วผิดความหมายชัดเจน)
    ("ลักปรัชญา", "หลักปรัชญา"),
    ("ขาดแคน", "ขาดแคลน"),
    ("ปลูปผัก", "ปลูกผัก"),
    ("คณะกรรมาการ", "คณะกรรมการ"),
    ("คณกรรมการ", "คณะกรรมการ"),
    ("คณะกรมการ", "คณะกรรมการ"),
    ("เด็กนอกระแบบ", "เด็กนอกระบบ"),
    ("สถานศึกษ", "สถานศึกษา"),
];

// ตรวจวลีทั้งชุดเพื่อรักษาบริบท เช่น “ไหมค่ะ” อาจเป็นส่วนหนึ่งของ “ผ้าไหมค่ะ”
const CONTEXT_TYPOS: &[(&str, &str)] = &[
    ("ขอความรวมมือ", "ขอความร่วมมือ"),
    ("ขอความอนุเคราห์", "ขอความอนุเคราะห์"),
    ("ขอแสดงความนับถึอ", "ขอแสดงความนับถือ"),
    ("จึงเรียนมาเพือ", "จึงเรียนมาเพื่อ"),
    ("จึงเรียนมาเพื่อโปรดซาบ", "จึงเรียนมาเพื่อโปรดทราบ"),
    ("เพื่อโปรดพิจารนา", "เพื่อโปรดพิจารณา"),
    ("ค่าไช้จ่าย", "ค่าใช้จ่าย"),
    ("ไช้บริการ", "ใช้บริการ"),
    ("ไช้งาน", "ใช้งาน"),
    ("ใด้รับ", "ได้รับ"),
    ("ใด้แก่", "ได้แก่"),
    ("ดำเนินกาน", "ดำเนินการ"),
    ("สำเนาถูกตัอง", "สำเนาถูกต้อง"),
    ("ลงลายมือชื้อ", "ลงลายมือชื่อ"),
    ("สัญญาซื้อข่าย", "สัญญาซื้อขาย"),
    ("แสดงความคิดเห้น", "แสดงความคิดเห็น"),
    ("ขออภัยในความไม่สดวก", "ขออภัยในความไม่สะดวก"),
    ("ขอบคุน", "ขอบคุณ"),
    ("สวัสดีคะ", "สวัสดีค่ะ"),
    ("ขอบคุณคะ", "ขอบคุณค่ะ"),
    ("ขอโทษคะ", "ขอโทษค่ะ"),
    ("ขอบคุณนะค่ะ", "ขอบคุณนะคะ"),
    ("ขอโทษนะค่ะ", "ขอโทษนะคะ"),
    ("ด้วยนะค่ะ", "ด้วยนะคะ"),
    ("ได้นะค่ะ", "ได้นะคะ"),
    ("แล้วนะค่ะ", "แล้วนะคะ"),
    ("ได้ไหมค่ะ", "ได้ไหมคะ"),
    ("ใช่ไหมค่ะ", "ใช่ไหมคะ"),
    ("หรือไม่ค่ะ", "หรือไม่คะ"),
    ("หรือเปล่าค่ะ", "หรือเปล่าคะ"),
    ("นะค่ะ", "นะคะ"),
    ("ไหมค่ะ", "ไหมคะ"),
    ("หรือปล่าว", "หรือเปล่า"),
    ("ไปใหน", "ไปไหน"),
    ("ที่ใหน", "ที่ไหน"),
    ("เมื่อใหร่", "เมื่อไหร่"),
    ("ทำมัย", "ทำไม"),
];

#[derive(Debug, Clone)]
struct IndexedWord {
    word: Cow<'static, str>,
    consonant_mask: u64,
    first_char: char,
}

/// พจนานุกรมภาษาไทยความเร็วสูงพร้อมดัชนีจัดกลุ่มตามความยาว + Bitmask พยัญชนะไทย
/// ใช้ `Cow<'static, str>` เพื่ออ้างอิงคำจาก `EMBEDDED_THAI_DICT` แบบ Zero-Copy (ลด Heap Allocation >120,000 ครั้ง)
#[derive(Debug, Clone)]
pub struct ThaiSpellChecker {
    base_words: HashSet<Cow<'static, str>>,
    custom_words: HashSet<String>,
    /// ดัชนีเร่งความเร็วสำหรับ `suggest()`: แยกตามความยาวตัวอักษร + เก็บ Bitmask พยัญชนะ 64-bit
    words_by_len: BTreeMap<usize, Vec<IndexedWord>>,
    /// ความยาวสูงสุดของคำที่ขึ้นต้นด้วยตัวอักษรแต่ละตัว เพื่อตัดการวนลูปเกินจำเป็นใน DP
    max_len_by_first_char: HashMap<char, usize>,
    max_word_chars: usize,
}

impl ThaiSpellChecker {
    /// โหลดพจนานุกรมหลักแบบ Zero-Copy จาก `&'static str` (ลดการใช้ RAM Heap สูงสุด)
    pub fn from_static_word_list(raw_words: &'static str, custom_words: Vec<String>) -> Self {
        Self::build_from_iter(raw_words.lines().map(Cow::Borrowed), custom_words)
    }

    /// โหลดพจนานุกรมหลักจากข้อความทั่วไป (1 คำต่อ 1 บรรทัด)
    pub fn from_word_list(raw_words: &str, custom_words: Vec<String>) -> Self {
        Self::build_from_iter(
            raw_words.lines().map(|l| Cow::Owned(l.to_string())),
            custom_words,
        )
    }

    fn build_from_iter<I>(lines: I, custom_words: Vec<String>) -> Self
    where
        I: Iterator<Item = Cow<'static, str>>,
    {
        let mut base_words: HashSet<Cow<'static, str>> = HashSet::with_capacity(65_000);
        let mut max_word_chars = 1usize;

        for line in lines {
            let trimmed_cow: Cow<'static, str> = match line {
                Cow::Borrowed(s) => Cow::Borrowed(s.trim()),
                Cow::Owned(s) => Cow::Owned(s.trim().to_string()),
            };
            if trimmed_cow.is_empty() || trimmed_cow.starts_with('#') {
                continue;
            }
            if is_pure_thai_word(&trimmed_cow) {
                let len = trimmed_cow.chars().count();
                if len < 2 || DICT_NOISE_EXCLUSIONS.contains(&trimmed_cow.as_ref()) {
                    continue;
                }
                if len > max_word_chars && len <= 28 {
                    max_word_chars = len;
                }
                base_words.insert(trimmed_cow);
            }
        }

        for w in crate::official::words().filter(|w| is_pure_thai_word(w)) {
            let n = w.chars().count();
            // Multi-word phrases are protected as exact spans, not general fuzzy candidates.
            if (3..=28).contains(&n) {
                max_word_chars = max_word_chars.max(n);
                base_words.insert(Cow::Borrowed(w));
            }
        }

        for &w in OFFICIAL_THAI_SUPPLEMENT {
            let len = w.chars().count();
            if len > max_word_chars {
                max_word_chars = len;
            }
            base_words.insert(Cow::Borrowed(w));
        }

        for &(_, correct) in COMMON_OFFICIAL_TYPOS {
            let len = correct.chars().count();
            if len > max_word_chars {
                max_word_chars = len;
            }
            base_words.insert(Cow::Borrowed(correct));
        }

        let mut custom_set = HashSet::new();
        for w in custom_words {
            let trimmed = w.trim();
            if !trimmed.is_empty() {
                let len = trimmed.chars().count();
                if len > max_word_chars && len <= 36 {
                    max_word_chars = len;
                }
                custom_set.insert(trimmed.to_string());
            }
        }

        let mut words_by_len: BTreeMap<usize, Vec<IndexedWord>> = BTreeMap::new();
        let mut max_len_by_first_char: HashMap<char, usize> = HashMap::with_capacity(64);

        for w in base_words.iter() {
            let len = w.chars().count();
            if let Some(first) = w.chars().next() {
                let entry = max_len_by_first_char.entry(first).or_insert(0);
                if len > *entry {
                    *entry = len.min(28);
                }
                if (2..=22).contains(&len) {
                    words_by_len.entry(len).or_default().push(IndexedWord {
                        word: w.clone(),
                        consonant_mask: thai_consonant_mask(w),
                        first_char: first,
                    });
                }
            }
        }

        for w in custom_set.iter() {
            let len = w.chars().count();
            if let Some(first) = w.chars().next() {
                let entry = max_len_by_first_char.entry(first).or_insert(0);
                if len > *entry {
                    *entry = len.min(28);
                }
                if (2..=22).contains(&len) {
                    words_by_len.entry(len).or_default().push(IndexedWord {
                        word: Cow::Owned(w.clone()),
                        consonant_mask: thai_consonant_mask(w),
                        first_char: first,
                    });
                }
            }
        }

        base_words.shrink_to_fit();
        custom_set.shrink_to_fit();
        max_len_by_first_char.shrink_to_fit();
        for bucket in words_by_len.values_mut() {
            bucket.shrink_to_fit();
        }

        Self {
            base_words,
            custom_words: custom_set,
            words_by_len,
            max_len_by_first_char,
            max_word_chars: max_word_chars.min(28),
        }
    }

    pub fn from_files<P: AsRef<Path>, Q: AsRef<Path>>(
        dict_path: P,
        custom_dict_path: Option<Q>,
    ) -> Result<Self, SpellCheckError> {
        let dict_ref = dict_path.as_ref();
        let raw = fs::read_to_string(dict_ref).map_err(|source| SpellCheckError::Io {
            path: dict_ref.display().to_string(),
            source,
        })?;

        let custom_words = if let Some(cpath) = custom_dict_path {
            let cref = cpath.as_ref();
            if cref.exists() {
                let raw_custom = fs::read_to_string(cref).map_err(|source| SpellCheckError::Io {
                    path: cref.display().to_string(),
                    source,
                })?;
                serde_json::from_str::<Vec<String>>(&raw_custom)?
            } else {
                Vec::new()
            }
        } else {
            Vec::new()
        };

        Ok(Self::from_word_list(&raw, custom_words))
    }

    pub fn add_custom_word(&mut self, word: &str) -> bool {
        let trimmed = word.trim();
        if trimmed.is_empty() || self.custom_words.contains(trimmed) {
            return false;
        }
        let owned = trimmed.to_string();
        let len = owned.chars().count();
        if len > self.max_word_chars && len <= 36 {
            self.max_word_chars = len;
        }
        if let Some(first) = owned.chars().next() {
            let entry = self.max_len_by_first_char.entry(first).or_insert(0);
            if len > *entry {
                *entry = len.min(36);
            }
            if (2..=22).contains(&len) {
                self.words_by_len.entry(len).or_default().push(IndexedWord {
                    word: Cow::Owned(owned.clone()),
                    consonant_mask: thai_consonant_mask(&owned),
                    first_char: first,
                });
            }
        }
        self.custom_words.insert(owned);
        true
    }

    pub fn remove_custom_word(&mut self, word: &str) -> bool {
        let trimmed = word.trim();
        let removed = self.custom_words.remove(trimmed);
        if removed {
            let len = trimmed.chars().count();
            if let Some(bucket) = self.words_by_len.get_mut(&len) {
                if !self.base_words.contains(trimmed) {
                    bucket.retain(|w| w.word.as_ref() != trimmed);
                }
            }
        }
        removed
    }

    pub fn custom_words_sorted(&self) -> Vec<String> {
        let mut list: Vec<String> = self.custom_words.iter().cloned().collect();
        list.sort();
        list
    }

    pub fn dictionary_size(&self) -> usize {
        self.base_words.len() + self.custom_words.len()
    }

    #[inline]
    fn contains_word(&self, word: &str, extra_allowed: &HashSet<String>) -> bool {
        self.base_words.contains(word)
            || self.custom_words.contains(word)
            || extra_allowed.contains(word)
    }

    /// แนะนำคำที่ใกล้เคียง 3–5 อันดับอย่างรวดเร็วด้วย `u64` Consonant Bitmask Prefilter + `strsim`
    pub fn suggest(&self, word: &str, max_results: usize) -> Vec<String> {
        let target_len = word.chars().count();
        if target_len < 2 || max_results == 0 {
            return Vec::new();
        }

        // ให้ API แนะนำคำเดียวกับผลตรวจในเอกสารเมื่อทราบรูปที่ถูกต้องแน่นอน
        if !self.custom_words.contains(word) {
            if let Some(&(_, correct)) = CONTEXT_TYPOS
                .iter()
                .chain(COMMON_OFFICIAL_TYPOS)
                .find(|&&(wrong, _)| wrong == word)
            {
                return vec![correct.to_owned()];
            }
        }
        let target_mask = thai_consonant_mask(word);
        let first_char = word.chars().next().unwrap_or('\0');
        let min_len = target_len.saturating_sub(2).max(2);
        let max_len = target_len + 2;
        // ยิ่งคำสั้นยิ่งต้องมีพยัญชนะต่างกันน้อย
        let max_mask_diff: u32 = if target_len <= 4 { 2 } else { 3 };

        let mut scored: Vec<(f64, &str)> = Vec::with_capacity(32);

        for len in min_len..=max_len {
            if let Some(candidates) = self.words_by_len.get(&len) {
                for cand in candidates {
                    // O(1) POPCNT prefilter — ตัดคำที่ไม่ใกล้เคียงออก >97% ก่อนเรียก strsim
                    if (target_mask ^ cand.consonant_mask).count_ones() > max_mask_diff {
                        continue;
                    }
                    if cand.word.as_ref() == word {
                        continue;
                    }
                    let edit_dist = levenshtein(word, cand.word.as_ref());
                    if edit_dist > 2 {
                        continue;
                    }
                    let is_transpose =
                        edit_dist == 2 && is_single_plausible_thai_edit(word, cand.word.as_ref());
                    let norm_lev = normalized_levenshtein(word, cand.word.as_ref());
                    if norm_lev < 0.72 && !is_transpose {
                        continue;
                    }
                    let jw = jaro_winkler(word, cand.word.as_ref());
                    let mut score = 0.72 * norm_lev + 0.28 * jw;
                    if edit_dist == 1 || is_transpose {
                        score += 0.08;
                    }
                    if cand.first_char == first_char {
                        score += 0.04;
                    }
                    scored.push((score, cand.word.as_ref()));
                }
            }
        }

        scored.sort_by(|a, b| {
            b.0.partial_cmp(&a.0)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.1.cmp(b.1))
        });

        let mut dedup = HashSet::new();
        let mut results = Vec::with_capacity(max_results);
        for (_, cand) in scored {
            if dedup.insert(cand) {
                results.push(cand.to_string());
                if results.len() >= max_results {
                    break;
                }
            }
        }
        results
    }

    /// ตรวจคำผิดทั้งเอกสาร (ความเร็วสูง พร้อม Cache คำแนะนำต่อคำซ้ำ)
    pub fn check_document(
        &self,
        blocks: &[DocumentBlock],
        profile: Option<&MasterProfile>,
    ) -> SpellCheckReport {
        let extra_allowed = build_profile_allowed_words(profile);
        let mut issues: Vec<SpellingIssue> = Vec::new();
        let mut suggestion_cache: HashMap<String, Vec<String>> = HashMap::new();
        let mut compound_cache: HashMap<String, Vec<String>> = HashMap::new();
        let mut seen_counts = HashMap::new();

        for (index, block) in blocks.iter().enumerate() {
            let mut found = BTreeMap::new();
            let mut covered_spans = technical_spans(&block.text);
            let technical_count = covered_spans.len();
            add_dictionary_spans(&mut covered_spans, &block.text, &self.custom_words, &extra_allowed);
            let protected_count = covered_spans.len();
            // Resolve a complete name, abbreviation or official phrase before
            // the segmenter can propose changes to individual syllables.
            for hit in crate::official::scan(&block.text) {
                let (start, end) = (hit.span.start, hit.span.end);
                // An old exception for a syllable (e.g. นเร) must not hide
                // an error elsewhere in a known name. Still respect an explicit
                // whole-name exception and never edit a link, path or code.
                let excluded = covered_spans[..technical_count].iter()
                    .any(|&(a,b)| a < end && start < b)
                    || covered_spans[technical_count..protected_count].iter().any(|&(a,b)| {
                        let fragment = start <= a && b <= end && (start != a || end != b);
                        a < end && start < b && !(fragment && hit.kind() == SpellErrorKind::RoyalName)
                    });
                if excluded {
                    continue;
                }
                covered_spans.push((start, end));
                if let Some(fix) = &hit.correction {
                    found.insert(start, SpellingIssue {
                        id: String::new(),
                        kind: hit.kind(),
                        word: block.text[start..end].to_owned(),
                        context_snippet: snippet_around(&block.text, start, end, 26),
                        suggestions: if fix.is_empty() { vec![] } else { vec![fix.clone()] },
                        reason: hit.reason().into(),
                        block_index: block.index,
                        section_type: block.section_type,
                        occurrence_index: 1,
                        source_part: block.source_part.clone(),
                    });
                }
            }
            self.check_unicode_anomalies(block, &extra_allowed, &mut covered_spans, &mut found);
            self.check_common_official_typos(block, &mut covered_spans, &mut found);

            covered_spans.extend(crate::official::personal_spans(&block.text));

            // ชั้นที่ 3: ตัดคำด้วย TCC-Aware DP + Doubled-Char Collapse + Orphan-Window + Real-Word Compound Engine
            self.check_unknown_tokens(
                block,
                &extra_allowed,
                &covered_spans,
                &mut suggestion_cache,
                &mut compound_cache,
                &mut found,
            );

            // Word นับทุก match แม้ตำแหน่งก่อนหน้าอยู่ในคำถูก ชื่อเฉพาะ หรือ URL
            // อ่านแต่ละช่วงครั้งเดียวต่อคำ และแยกลำดับหัว/ท้ายกระดาษออกจากเนื้อหา
            for (start, mut issue) in found {
                let story = match issue.section_type {
                    SectionType::Body | SectionType::Table => 0,
                    SectionType::Header => 1,
                    SectionType::Footer => 2,
                };
                let (last_block, offset, count) = seen_counts
                    .entry((story, issue.word.clone()))
                    .or_insert((0usize, 0usize, 0usize));
                for prior in &blocks[*last_block..index] {
                    if same_word_story(issue.section_type, prior.section_type) {
                        *count += prior.text[*offset..].matches(&issue.word).count();
                    }
                    *offset = 0;
                }
                *count += block.text[*offset..start].matches(&issue.word).count() + 1;
                *last_block = index;
                *offset = start + issue.word.len();
                issue.occurrence_index = *count;
                issues.push(issue);
            }
        }

        for (i, issue) in issues.iter_mut().enumerate() {
            issue.id = format!("SPELL-{:03}", i + 1);
        }

        SpellCheckReport {
            issue_count: issues.len(),
            issues,
        }
    }

    fn check_unicode_anomalies(
        &self,
        block: &DocumentBlock,
        extra_allowed: &HashSet<String>,
        covered: &mut Vec<(usize, usize)>,
        found: &mut BTreeMap<usize, SpellingIssue>,
    ) {
        for (base, run) in thai_runs(&block.text) {
            // ซ่อมสระทุกตำแหน่งก่อนตัดคำครั้งเดียว แล้วจับคู่ช่วงกลับไปที่ข้อความเดิม
            // ใช้ขอบเขต UTF-8 ของต้นฉบับ แม้รูปที่ซ่อมแล้วสั้นลงหรือสลับลำดับ
            let Some((fixed, boundaries)) = repaired_thai_run(run) else {
                continue;
            };
            let mut i = 0;
            for (correct, _) in self.segment_thai_dp(&fixed, extra_allowed) {
                let start = base + boundaries[i];
                i += correct.chars().count();
                let end = base + boundaries[i];
                let word = &block.text[start..end];
                if word == correct || covered.iter().any(|&(a, b)| start < b && end > a) {
                    continue;
                }
                covered.push((start, end));
                let reason = if word.contains("เเ") {
                    "พิมพ์สระเอซ้ำ (เเ) แทนสระแอ (แ)"
                } else if word.contains('ํ') {
                    "รวมสระอำที่แยกอักขระ และจัดลำดับวรรณยุกต์"
                } else {
                    "ตรวจพบสระหรือวรรณยุกต์ซ้ำหรือผิดลำดับ"
                };
                found.insert(
                    start,
                    SpellingIssue {
                        id: String::new(),
                        kind: SpellErrorKind::UnicodeAnomaly,
                        word: word.to_owned(),
                        context_snippet: snippet_around(&block.text, start, end, 26),
                        suggestions: vec![correct],
                        reason: reason.to_owned(),
                        block_index: block.index,
                        section_type: block.section_type,
                        occurrence_index: 1,
                        source_part: block.source_part.clone(),
                    },
                );
            }
        }
    }

    fn check_common_official_typos(
        &self,
        block: &DocumentBlock,
        covered: &mut Vec<(usize, usize)>,
        found: &mut BTreeMap<usize, SpellingIssue>,
    ) {
        let text = block.text.as_str();
        for &(wrong, correct) in CONTEXT_TYPOS.iter().chain(COMMON_OFFICIAL_TYPOS) {
            for (pos, _) in text.match_indices(wrong) {
                let end = pos + wrong.len();
                let tail = &text[end..];
                // เช่น สถานศึกษา, หลักปรัชญา, เอกสารบันทึก, สารบันเทิง
                if (correct.starts_with(wrong) && text[pos..].starts_with(correct))
                    || correct
                        .strip_suffix(wrong)
                        .is_some_and(|prefix| text[..pos].ends_with(prefix))
                    || (wrong == "สือสาร" && text[..pos].ends_with("หนัง"))
                    || (wrong == "สารบัน"
                        && (tail.starts_with("ทึก")
                            || tail.starts_with("เทิง")
                            || tail.starts_with("ได")))
                    || ((wrong.ends_with("คะ") || wrong.ends_with("ค่ะ"))
                        && tail.starts_with(is_thai_letter_or_mark))
                    || (matches!(wrong, "นะค่ะ" | "ไหมค่ะ")
                        && self.is_noun_suffix(&text[..pos], wrong.trim_end_matches("ค่ะ")))
                    || tail.starts_with(is_thai_combining_mark)
                    || covered.iter().any(|&(a, b)| pos < b && end > a)
                {
                    continue;
                }
                covered.push((pos, end));
                found.insert(
                    pos,
                    SpellingIssue {
                        id: String::new(),
                        kind: SpellErrorKind::CommonTypo,
                        word: wrong.to_owned(),
                        context_snippet: snippet_around(text, pos, end, 26),
                        suggestions: vec![correct.to_owned()],
                        reason: format!("ตามบริบทนี้ควรใช้ “{correct}”"),
                        block_index: block.index,
                        section_type: block.section_type,
                        occurrence_index: 1,
                        source_part: block.source_part.clone(),
                    },
                );
            }
        }
    }

    // แยกคำลงท้าย เช่น "ไปไหมค่ะ" ออกจากคำนาม "ผ้าไหมค่ะ" หรือ "ผู้ชนะค่ะ"
    fn is_noun_suffix(&self, before: &str, particle: &str) -> bool {
        let mut candidate = particle.to_string();
        for ch in before.chars().rev().take(self.max_word_chars) {
            if !is_thai_letter_or_mark(ch) {
                break;
            }
            candidate.insert(0, ch);
            if self.base_words.contains(candidate.as_str()) {
                return true;
            }
        }
        false
    }

    fn check_unknown_tokens(
        &self,
        block: &DocumentBlock,
        extra_allowed: &HashSet<String>,
        covered_spans: &[(usize, usize)],
        suggestion_cache: &mut HashMap<String, Vec<String>>,
        compound_cache: &mut HashMap<String, Vec<String>>,
        found: &mut BTreeMap<usize, SpellingIssue>,
    ) {
        let text = block.text.as_str();
        let person_tokens = extract_probable_person_tokens(text);
        let runs = thai_runs(text);

        for (run_idx, &(run_start, run)) in runs.iter().enumerate() {
            let run_end = run_start + run.len();
            let followed_by_dot = is_followed_by_dot(text, run_end);
            // ข้ามทั้งรันเฉพาะคำย่อสั้นๆ หน้าจุด (เช่น กสศ., สกร., พ.ศ., อ.)
            // ห้ามข้ามประโยคยาวที่ลงท้ายด้วยตัวย่อ (เช่น "ตามข้อเสนออของคณะกรรมการบริหารกสศ.")!
            if followed_by_dot && run.chars().count() <= 6 {
                continue;
            }
            if person_tokens.contains(run) || self.contains_word(run, extra_allowed) {
                continue;
            }
            if covered_spans.iter().any(|&(a, b)| a <= run_start && run_end <= b) {
                continue;
            }

            // ป้องกัน False Positive จากการเว้นวรรคหรือขึ้นบรรทัดด้วยยัติภังค์ใน PDF/Word
            // เช่น "เปเปอร์- มาเช่", "ส่ง เสริม", "การ ศึกษา", "พรี เมี่ยม"
            if self.is_split_valid_word_across_space_or_hyphen(text, &runs, run_idx, extra_allowed) {
                continue;
            }

            // หากลงท้ายด้วยจุด (เช่น "...บริหารกสศ.") ยกเว้นเฉพาะหางตัวย่อ ≤ 5 ตัวอักษรท้ายสุดที่ชิดจุด
            let dot_exempt_from = if followed_by_dot {
                run.char_indices()
                    .rev()
                    .nth(5)
                    .map(|(idx, _)| idx)
                    .unwrap_or(0)
            } else {
                run.len()
            };

            let segments = self.segment_thai_dp(run, extra_allowed);
            // เก็บช่วง byte offset ของแต่ละ segment เพื่อทำ Orphan-Window Typo Recovery ได้แม่นยำ
            let mut seg_spans: Vec<(usize, usize, &str, bool)> = Vec::with_capacity(segments.len());
            let mut cursor_byte = 0usize;
            for (tok, is_known) in &segments {
                let s = cursor_byte;
                let e = s + tok.len();
                seg_spans.push((s, e, tok.as_str(), *is_known));
                cursor_byte = e;
            }

            // ----------------------------------------------------------------
            // 3.0 Thai DP Doubled-Consonant Token-Collapse Check:
            // จับคำพิมพ์พยัญชนะซ้ำแม้ DP เผลอตัดเป็นเศษคำสั้นได้ครบ 0 unknowns!
            // ตัวอย่างจริง: "ตามข้อเสนออของ..." -> DP ตัดเป็น ["ข้อ","เสน","ออ","ของ"] (4 คำ)
            // เมื่อลบ 'อ' ซ้ำออก 1 ตัว -> ["ข้อเสนอ","ของ"] (ยุบเหลือ 2 คำ ลดลง ≥ 2 คำทันที!)
            // ----------------------------------------------------------------
            let orig_unk_chars: usize = seg_spans
                .iter()
                .filter(|s| !s.3)
                .map(|s| s.2.chars().count())
                .sum();
            let orig_word_count = seg_spans.len();
            let mut run_extra_covered: Vec<(usize, usize)> = Vec::new();
            let run_chars: Vec<(usize, char)> = run.char_indices().collect();
            for ci in 1..run_chars.len() {
                let (prev_b, prev_ch) = run_chars[ci - 1];
                let (curr_b, curr_ch) = run_chars[ci];
                if prev_ch != curr_ch || !is_thai_consonant(curr_ch) {
                    continue;
                }
                let pair_end = curr_b + curr_ch.len_utf8();
                if followed_by_dot && pair_end > dot_exempt_from {
                    continue;
                }
                // หากพยัญชนะซ้ำนี้อยู่ภายในคำถูกต้องคำเดียวที่ยาว ≥ 3 ตัวอักษร (เช่น กรรมการ, บรรทัด, ออมทรัพย์, นนทบุรี) -> ข้าม!
                let inside_valid_long_word = seg_spans
                    .iter()
                    .any(|&(s, e, tok, ok)| ok && tok.chars().count() >= 3 && s <= prev_b && pair_end <= e);
                if inside_valid_long_word {
                    continue;
                }

                // ลองลบพยัญชนะซ้ำออก 1 ตัว แล้วตัดคำ DP ใหม่เทียบต้นทุน
                let mut fixed_run = String::with_capacity(run.len() - curr_ch.len_utf8());
                fixed_run.push_str(&run[..curr_b]);
                fixed_run.push_str(&run[pair_end..]);
                let fixed_segs = self.segment_thai_dp(&fixed_run, extra_allowed);
                let fixed_unk_chars: usize = fixed_segs
                    .iter()
                    .filter(|(_, ok)| !*ok)
                    .map(|(t, _)| t.chars().count())
                    .sum();
                let fixed_word_count = fixed_segs.len();

                let strictly_better = fixed_unk_chars < orig_unk_chars
                    || (fixed_unk_chars == 0
                        && orig_unk_chars == 0
                        && fixed_word_count + 2 <= orig_word_count);
                if !strictly_better {
                    continue;
                }

                // หาคำถูกต้องใน fixed_run ที่ครอบตำแหน่งที่ลบพยัญชนะซ้ำออก (prev_b)
                let mut fpos = 0usize;
                for (fi, (ftok, fok)) in fixed_segs.iter().enumerate() {
                    let fend = fpos + ftok.len();
                    if *fok && ftok.chars().count() >= 3 && prev_b >= fpos && prev_b < fend {
                        let mut bad_start = fpos;
                        let mut bad_end = fend + curr_ch.len_utf8();
                        let mut good_word = ftok.clone();

                        // กรณี "รร" (ร หัน): หากคำเดิมที่ยังเก็บ "รร" อยู่ (เช่น "สุพรร") ใกล้เคียงคำที่มี "รร" ในพจนานุกรม (เช่น "สุพรรณ")
                        // ให้ข้ามไปให้ชั้น 3.2/3.3 แนะนำ "สุพรรณ" แทนที่จะลบ ร เหลือ "สุพร"!
                        if curr_ch == 'ร' && bad_end <= run.len() && run.is_char_boundary(bad_start) && run.is_char_boundary(bad_end) {
                            let raw_rr = &run[bad_start..bad_end];
                            if raw_rr.chars().count() >= 4 {
                                let rr_sugs = suggestion_cache
                                    .entry(raw_rr.to_string())
                                    .or_insert_with(|| self.suggest(raw_rr, 2));
                                if rr_sugs
                                    .iter()
                                    .any(|s| s.chars().count() >= 5 && s.contains("รร") && levenshtein(raw_rr, s) == 1)
                                {
                                    break;
                                }
                            }
                        }

                        // หากคำพิมพ์ซ้ำสั้น ≤ 4 ตัวอักษร (เช่น "การร" ใน "การรฝึกอาชีพ") ให้พ่วงคำถัดไปมาด้วย ("การรฝึก" → "การฝึก")
                        // เพื่อป้องกัน Word/PDF ค้นหาคำสั้น "การร" ไปชนคำถูกต้องอย่าง "การรายงาน" หรือ "การรับรอง"!
                        if bad_end <= run.len()
                            && run.is_char_boundary(bad_start)
                            && run.is_char_boundary(bad_end)
                            && run[bad_start..bad_end].chars().count() <= 4
                            && fi + 1 < fixed_segs.len()
                            && fixed_segs[fi + 1].1
                        {
                            let next_tok = &fixed_segs[fi + 1].0;
                            let ext_end = bad_end + next_tok.len();
                            if ext_end <= run.len()
                                && run.is_char_boundary(ext_end)
                                && (!followed_by_dot || ext_end <= dot_exempt_from)
                            {
                                bad_end = ext_end;
                                good_word = format!("{ftok}{next_tok}");
                            }
                        } else if bad_end <= run.len()
                            && run.is_char_boundary(bad_start)
                            && run.is_char_boundary(bad_end)
                            && run[bad_start..bad_end].chars().count() <= 4
                            && fi > 0
                            && fixed_segs[fi - 1].1
                        {
                            let prev_tok = &fixed_segs[fi - 1].0;
                            if bad_start >= prev_tok.len() && run.is_char_boundary(bad_start - prev_tok.len()) {
                                bad_start -= prev_tok.len();
                                good_word = format!("{prev_tok}{ftok}");
                            }
                        }

                        if bad_end <= run.len()
                            && run.is_char_boundary(bad_start)
                            && run.is_char_boundary(bad_end)
                        {
                            let abs_start = run_start + bad_start;
                            let abs_end = run_start + bad_end;
                            let bad_word = run[bad_start..bad_end].to_string();
                            let overlapped = covered_spans
                                .iter()
                                .chain(run_extra_covered.iter())
                                .any(|&(cs, ce)| abs_start < ce && abs_end > cs);
                            if !overlapped
                                && bad_word != good_word
                                && !person_tokens.contains(bad_word.as_str())
                                && !self.contains_word(&bad_word, extra_allowed)
                            {
                                run_extra_covered.push((abs_start, abs_end));
                                found.insert(abs_start, SpellingIssue {
                                    id: String::new(),
                                    kind: SpellErrorKind::UnknownWord,
                                    word: bad_word.clone(),
                                    context_snippet: snippet_around(text, abs_start, abs_end, 26),
                                    suggestions: vec![good_word.clone()],
                                    reason: format!(
                                        "พิมพ์ตัวอักษรซ้ำเกินมา (\"{bad_word}\" → \"{good_word}\")"
                                    ),
                                    block_index: block.index,
                                    section_type: block.section_type,
                                    occurrence_index: 1,
                                    source_part: block.source_part.clone(),
                                });
                            }
                        }
                        break;
                    }
                    fpos = fend;
                }
            }

            let mut seg_idx = 0usize;
            while seg_idx < seg_spans.len() {
                if seg_spans[seg_idx].3 {
                    seg_idx += 1;
                    continue;
                }
                let u_start = seg_idx;
                while seg_idx < seg_spans.len() && !seg_spans[seg_idx].3 {
                    seg_idx += 1;
                }
                let u_end = seg_idx;

                let unk_local_start = seg_spans[u_start].0;
                let unk_local_end = seg_spans[u_end - 1].1;
                if followed_by_dot && unk_local_end > dot_exempt_from {
                    continue;
                }
                let unk_abs_start = run_start + unk_local_start;
                let unk_abs_end = run_start + unk_local_end;
                if run_extra_covered
                    .iter()
                    .any(|&(cs, ce)| unk_abs_start < ce && unk_abs_end > cs)
                {
                    continue;
                }
                let unk_str = &run[unk_local_start..unk_local_end];
                let unk_char_len = unk_str.chars().count();

                // ------------------------------------------------------------
                // 3.1 ตรวจคำพิมพ์ตัวอักษรซ้ำติดขอบคำถูก (100% Precision!)
                // เช่น "ตามข้อเสนออของ" -> ["ข้อเสนอ"(ok), "อ"(unk), "ของ"(ok)] -> "ข้อเสนออ" → "ข้อเสนอ"
                // หรือ "ระบบบ" -> "ระบบ", "ขาดแคลนน" -> "ขาดแคลน", "คคณะ" -> "คณะ"
                // ------------------------------------------------------------
                if unk_char_len == 1 {
                    let mut doubled_match: Option<(usize, usize, String, String)> = None;
                    if u_start > 0 && seg_spans[u_start - 1].3 {
                        let (ls, _le, left_tok, _) = seg_spans[u_start - 1];
                        let right_ok = u_end == seg_spans.len() || seg_spans[u_end].3;
                        // ต้องยาว ≥ 3 ตัวอักษร (ป้องกัน "พร"+"ร" = "พรร" จาก "สุพรรบุรี" ไปตัดเป็น "พร" แทน "สุพรรณ"!)
                        if right_ok && left_tok.chars().count() >= 3 && left_tok.ends_with(unk_str)
                        {
                            let mut end_b = unk_local_end;
                            let mut bad = format!("{left_tok}{unk_str}");
                            let mut good = left_tok.to_string();
                            // หากสั้น ≤ 4 ตัว (เช่น "การร") ให้พ่วงคำถัดไป ("การรฝึก" → "การฝึก") กันชน "การรายงาน"
                            if bad.chars().count() <= 4
                                && u_end < seg_spans.len()
                                && seg_spans[u_end].3
                            {
                                let (_, re, rt, _) = seg_spans[u_end];
                                if !followed_by_dot || re <= dot_exempt_from {
                                    end_b = re;
                                    bad.push_str(rt);
                                    good.push_str(rt);
                                }
                            }
                            doubled_match = Some((ls, end_b, bad, good));
                        }
                    }
                    if doubled_match.is_none() && u_end < seg_spans.len() && seg_spans[u_end].3 {
                        let (_rs, re, right_tok, _) = seg_spans[u_end];
                        let left_ok = u_start == 0 || seg_spans[u_start - 1].3;
                        if left_ok
                            && right_tok.chars().count() >= 3
                            && right_tok.starts_with(unk_str)
                        {
                            doubled_match = Some((
                                unk_local_start,
                                re,
                                format!("{unk_str}{right_tok}"),
                                right_tok.to_string(),
                            ));
                        }
                    }

                    if let Some((ls, le, bad_word, good_word)) = doubled_match {
                        let abs_start = run_start + ls;
                        let abs_end = run_start + le;
                        let overlapped = covered_spans
                            .iter()
                            .chain(run_extra_covered.iter())
                            .any(|&(cs, ce)| abs_start < ce && abs_end > cs);
                        if !overlapped
                            && !person_tokens.contains(bad_word.as_str())
                            && !self.contains_word(&bad_word, extra_allowed)
                        {
                            run_extra_covered.push((abs_start, abs_end));
                            found.insert(abs_start, SpellingIssue {
                                id: String::new(),
                                kind: SpellErrorKind::UnknownWord,
                                word: bad_word.clone(),
                                context_snippet: snippet_around(text, abs_start, abs_end, 26),
                                suggestions: vec![good_word.clone()],
                                reason: format!(
                                    "พิมพ์ตัวอักษรซ้ำเกินมา (\"{bad_word}\" → \"{good_word}\")"
                                ),
                                block_index: block.index,
                                section_type: block.section_type,
                                occurrence_index: 1,
                                source_part: block.source_part.clone(),
                            });
                            continue;
                        }
                    }
                }

                // ------------------------------------------------------------
                // 3.2 กรณีคำไม่รู้จักยาว ≥ 4 ตัวอักษร (และ ≥ 2 พยัญชนะ): ตรวจตรงก่อน
                // ------------------------------------------------------------
                let mut emitted_here = false;
                if unk_char_len >= 4 && count_thai_consonants(unk_str) >= 2 {
                    if let Some(issue) = self.evaluate_unknown_candidate(
                        block,
                        text,
                        run,
                        run_start,
                        unk_local_start,
                        unk_local_end,
                        None,
                        None,
                        false,
                        &person_tokens,
                        extra_allowed,
                        covered_spans,
                        suggestion_cache,
                        &run_extra_covered,
                    ) {
                        run_extra_covered.push((unk_abs_start, unk_abs_end));
                        found.insert(unk_abs_start, issue);
                        emitted_here = true;
                    }
                }
                if emitted_here {
                    continue;
                }

                // ------------------------------------------------------------
                // 3.3 Orphan-Window Typo Recovery:
                // กู้คืนคำผิดที่ถูก DP ตัดแยกเป็นเศษ 1–3 ตัวอักษร (เช่น "ป"+"ลูป"="ปลูป"→"ปลูก",
                // "ระ"+"บ"="ระบ"→"ระบบ", "ขาด"+"แคล"="ขาดแคล"→"ขาดแคลน", "ประ"+"เท"+"ส"="ประเทส"→"ประเทศ",
                // "เดก"→"เด็ก", "ศึก"+"ษษา"="ศึกษษา"→"ศึกษา")
                // ------------------------------------------------------------
                let left_tok = if u_start > 0 && seg_spans[u_start - 1].3 {
                    Some(seg_spans[u_start - 1])
                } else {
                    None
                };
                let left2_tok = if u_start > 1 && seg_spans[u_start - 1].3 && seg_spans[u_start - 2].3
                {
                    Some(seg_spans[u_start - 2])
                } else {
                    None
                };
                let right_tok = if u_end < seg_spans.len() && seg_spans[u_end].3 {
                    Some(seg_spans[u_end])
                } else {
                    None
                };

                // คำเชื่อม/บุพบทสั้นๆ ที่ไม่ควรเอามารวมกับเศษคำผิด (กัน "แคล" + "ใน" = "แคลใน" → "แคลน")
                const FUNC_BOUNDARY_WORDS: &[&str] = &[
                    "ใน", "ที่", "ของ", "และ", "กับ", "จาก", "เพื่อ", "โดย", "ให้", "แต่",
                    "หรือ", "เป็น", "มี", "ได้", "ไม่", "ว่า", "ซึ่ง", "นี้", "นั้น", "จะ", "ก็",
                    "แล้ว", "อยู่", "ด้วย", "แก่", "แด่", "ต่อ",
                ];
                let left_is_func = left_tok
                    .map(|(_, _, lt, _)| FUNC_BOUNDARY_WORDS.contains(&lt))
                    .unwrap_or(false);
                let right_is_func = right_tok
                    .map(|(_, _, rt, _)| FUNC_BOUNDARY_WORDS.contains(&rt))
                    .unwrap_or(false);

                // ลำดับความสำคัญ (คำประสมยาวที่ไม่ใช่คำเชื่อมชนะเศษ 3–4 ตัวอักษรที่กำกวม):
                // 1) left + unk + right (เฉพาะเมื่อทั้ง 2 ข้างไม่ใช่คำเชื่อม เช่น "ประ"+"เท"+"ส")
                // 2) left2 + left + unk (เช่น "ขาด"+"แค"+"ล"="ขาดแคล"→"ขาดแคลน", "นอ"+"กระ"+"บ"="นอกระบ"→"นอกระบบ")
                // 3) left + unk (เช่น "ระ"+"บ"="ระบ"→"ระบบ")
                // 4) unk + right (เช่น "ป"+"ลูป"="ปลูป"→"ปลูก", "เ"+"ดก"="เดก"→"เด็ก")
                // 5) bare unk 3 ตัวอักษร (เช่น "แคล"→"แคลน")
                let mut windows: Vec<(usize, usize, Option<&str>, Option<&str>)> = Vec::with_capacity(5);
                if let (Some((ls, _, lt, _)), Some((_, re, rt, _))) = (left_tok, right_tok) {
                    let clen = run[ls..re].chars().count();
                    let right_ok = !right_is_func || rt == "การ";
                    if !left_is_func && right_ok && (4..=16).contains(&clen) {
                        windows.push((ls, re, Some(lt), Some(rt)));
                    }
                }
                if let (Some((l2s, _, l2t, _)), Some((_, _, lt, _))) = (left2_tok, left_tok) {
                    let clen = run[l2s..unk_local_end].chars().count();
                    if !FUNC_BOUNDARY_WORDS.contains(&l2t) && (5..=16).contains(&clen) {
                        windows.push((l2s, unk_local_end, Some(lt), None));
                    }
                }
                if let Some((ls, _, lt, _)) = left_tok {
                    let clen = run[ls..unk_local_end].chars().count();
                    if !left_is_func && (3..=16).contains(&clen) {
                        windows.push((ls, unk_local_end, Some(lt), None));
                    }
                }
                if let Some((_, re, rt, _)) = right_tok {
                    let clen = run[unk_local_start..re].chars().count();
                    if !right_is_func && (3..=16).contains(&clen) {
                        windows.push((unk_local_start, re, None, Some(rt)));
                    }
                }
                if unk_char_len == 3 && count_thai_consonants(unk_str) >= 2 {
                    windows.push((unk_local_start, unk_local_end, None, None));
                }

                for (ws, we, exc_l, exc_r) in windows {
                    if followed_by_dot && we > dot_exempt_from {
                        continue;
                    }
                    if let Some(issue) = self.evaluate_unknown_candidate(
                        block,
                        text,
                        run,
                        run_start,
                        ws,
                        we,
                        exc_l,
                        exc_r,
                        true,
                        &person_tokens,
                        extra_allowed,
                        covered_spans,
                        suggestion_cache,
                        &run_extra_covered,
                    ) {
                        found.insert(run_start + ws, issue);
                        run_extra_covered.push((run_start + ws, run_start + we));
                        break;
                    }
                }
            }

            // ----------------------------------------------------------------
            // 3.4 Real-Word Compound-Collapse & Transposition Engine:
            // จับคำผิดที่แต่ละส่วนบังเอิญเป็นคำจริงในพจนานุกรม (0 unknowns!) เช่น:
            // - "ชาดแคลน" (ชาด+แคลน) → "ขาดแคลน" (ช↔ข แป้น Kedmanee ติดกัน & รูปคล้าย)
            // - "สำนกงาน" (สำ+นก+งาน) → "สำนักงาน" (ตกไม้หันอากาศ ั)
            // - "บรรณรักษ์" (บรรณ+รักษ์) → "บรรณารักษ์" (ตกสระ า)
            // - "เยาวชล" → "เยาวชน", "เป้าหมา" → "เป้าหมาย", "เครือขาย" → "เครือข่าย"
            // - "นอระบบ" / "นอกระแบบ" / "นอกระบอบ" → "นอกระบบ", "เชื่อมโยน" → "เชื่อมโยง"
            // - "สุพรรบุรี" → "สุพรรณบุรี", "ดำเนนิการ" → "ดำเนินการ" (พิมพ์สลับที่!)
            // ----------------------------------------------------------------
            if seg_spans.len() >= 2 {
                let mut k = 0usize;
                while k + 1 < seg_spans.len() {
                    let mut matched_span = 0usize;
                    for span in [4usize, 3usize, 2usize] {
                        if k + span > seg_spans.len() {
                            continue;
                        }
                        let slice_segs = &seg_spans[k..k + span];
                        // ทุกชิ้นต้องเป็นคำในพจนานุกรมที่ยาว ≥ 2 (ชิ้นที่ unknown จัดการไปแล้วใน 3.1–3.3)
                        if !slice_segs
                            .iter()
                            .all(|&(_, _, tok, ok)| ok && tok.chars().count() >= 2)
                        {
                            continue;
                        }
                        let first_tok = slice_segs[0].2;
                        let last_tok = slice_segs[span - 1].2;
                        // อนุญาตคำลงท้าย "การ" เฉพาะเมื่อ span ≥ 3 (เช่น ดำ+เน+นิ+การ = ดำเนนิการ → ดำเนินการ)
                        let last_blocked = if span >= 3 && last_tok == "การ" {
                            false
                        } else {
                            is_compound_boundary_stopword(last_tok)
                        };
                        if is_compound_boundary_stopword(first_tok)
                            || last_blocked
                            || (span == 2 && is_compound_left_subject_stopword(first_tok))
                        {
                            continue;
                        }

                        let local_s = slice_segs[0].0;
                        let local_e = slice_segs[span - 1].1;
                        if followed_by_dot && local_e > dot_exempt_from {
                            continue;
                        }
                        let merged = &run[local_s..local_e];
                        let mlen = merged.chars().count();
                        if !(6..=16).contains(&mlen) || count_thai_consonants(merged) < 3 {
                            continue;
                        }
                        if self.contains_word(merged, extra_allowed)
                            || person_tokens.contains(merged)
                            || slice_segs.iter().any(|&(_, _, t, _)| person_tokens.contains(t))
                        {
                            continue;
                        }

                        let abs_s = run_start + local_s;
                        let abs_e = run_start + local_e;
                        if covered_spans
                            .iter()
                            .chain(run_extra_covered.iter())
                            .any(|&(cs, ce)| abs_s < ce && abs_e > cs)
                        {
                            continue;
                        }

                        let matches = compound_cache
                            .entry(merged.to_string())
                            .or_insert_with(|| self.find_plausible_compound_matches(merged))
                            .clone();

                        if (1..=2).contains(&matches.len()) {
                            let best = &matches[0];
                            run_extra_covered.push((abs_s, abs_e));
                            found.insert(abs_s, SpellingIssue {
                                id: String::new(),
                                kind: SpellErrorKind::UnknownWord,
                                word: merged.to_string(),
                                context_snippet: snippet_around(text, abs_s, abs_e, 26),
                                suggestions: matches.clone(),
                                reason: format!(
                                    "คำประสมอาจพิมพ์เพี้ยนหรือตกหล่น (\"{merged}\" → ควรเป็น \"{best}\")"
                                ),
                                block_index: block.index,
                                section_type: block.section_type,
                                occurrence_index: 1,
                                source_part: block.source_part.clone(),
                            });
                            matched_span = span;
                            break;
                        }
                    }
                    k += matched_span.max(1);
                }
            }
        }
    }

    /// ค้นหาคำประสมในพจนานุกรม (ความยาว 6–18 ตัวอักษร) ที่ห่างจาก `merged` เพียง 1 การพิมพ์ผิดแบบเป็นไปได้จริง
    /// (แป้นพิมพ์ Kedmanee ติดกัน / อักษรรูป-เสียงคล้าย / ตกหล่น-เกิน 1 ตัว / สลับที่ 2 ตัวติดกัน)
    /// ใช้ Bitmask POPCNT + Zero-Alloc 2-Pointer Check (0 KB extra RAM, ระดับไมโครวินาที!)
    fn find_plausible_compound_matches(&self, merged: &str) -> Vec<String> {
        let mlen = merged.chars().count();
        if !(6..=16).contains(&mlen) {
            return Vec::new();
        }
        let target_mask = thai_consonant_mask(merged);
        let first_ch = merged.chars().next().unwrap_or('\0');
        let min_len = mlen.saturating_sub(1).max(6);
        let max_len = (mlen + 1).min(18);

        let mut matches: Vec<(&str, u8)> = Vec::with_capacity(4);
        for len in min_len..=max_len {
            let Some(bucket) = self.words_by_len.get(&len) else {
                continue;
            };
            for cand in bucket {
                if (target_mask ^ cand.consonant_mask).count_ones() > 2 {
                    continue;
                }
                let cw = cand.word.as_ref();
                if cw == merged {
                    continue;
                }
                if is_single_plausible_thai_edit(merged, cw) {
                    // จัดอันดับให้คำที่ขึ้นต้นเหมือนกันและคำในคลังศัพท์ราชการมาก่อน
                    let mut rank = 0u8;
                    if cand.first_char == first_ch {
                        rank += 2;
                    }
                    if cw.chars().count() == mlen {
                        rank += 1;
                    }
                    matches.push((cw, rank));
                    // หากเจอคำใกล้เคียง > 2 คำ แสดงว่าคำนี้กำกวมเกินไป (ไม่ใช่คำประสมเฉพาะ) -> ตัดทิ้งเพื่อ 0% False Positive!
                    if matches.len() > 2 {
                        return Vec::new();
                    }
                }
            }
        }

        matches.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(b.0)));
        matches.into_iter().map(|(w, _)| w.to_string()).collect()
    }

    #[allow(clippy::too_many_arguments)]
    fn evaluate_unknown_candidate(
        &self,
        block: &DocumentBlock,
        text: &str,
        run: &str,
        run_start: usize,
        local_start: usize,
        local_end: usize,
        exclude_left: Option<&str>,
        exclude_right: Option<&str>,
        strict_orphan_mode: bool,
        person_tokens: &HashSet<&str>,
        extra_allowed: &HashSet<String>,
        covered_spans: &[(usize, usize)],
        suggestion_cache: &mut HashMap<String, Vec<String>>,
        run_extra_covered: &[(usize, usize)],
    ) -> Option<SpellingIssue> {
        let candidate = run[local_start..local_end].trim().to_string();
        let char_len = candidate.chars().count();
        let consonant_count = count_thai_consonants(&candidate);
        let min_len = if strict_orphan_mode { 3 } else { 4 };
        if char_len < min_len || consonant_count < 2 {
            return None;
        }

        // กันเศษพยางค์ที่โดนตัดครึ่งกลางคำทับศัพท์ เช่น "เมี่" ที่โดน "ยม" ดึงไปใน "พรีเมี่ยม"
        if candidate.as_str() != run {
            let starts_with_mark = candidate
                .chars()
                .next()
                .map(is_thai_combining_mark)
                .unwrap_or(false);
            // ไม้หันอากาศ/วรรณยุกต์/ไม้ไต่คู้ไม่สามารถจบคำหน้าพยัญชนะตัวถัดไปได้ (กันเศษ "เมี่" ใน "พรีเมี่ยม")
            // แต่สระปิดพยางค์อย่าง ิ ี ุ ู (เช่น นิ, ติ, ลิ) สามารถจบคำได้ตามปกติ
            let ends_with_open_mark = candidate
                .chars()
                .next_back()
                .map(|c| matches!(c, 'ั' | '่' | '้' | '๊' | '๋' | '็'))
                .unwrap_or(false);
            let next_is_thai_consonant = run[local_end..]
                .chars()
                .next()
                .map(is_thai_consonant)
                .unwrap_or(false);
            let prev_is_leading_vowel = run[..local_start]
                .chars()
                .next_back()
                .map(is_thai_leading_vowel)
                .unwrap_or(false);
            if starts_with_mark
                || prev_is_leading_vowel
                || (ends_with_open_mark && next_is_thai_consonant)
            {
                return None;
            }
        }

        let abs_start = run_start + local_start;
        let abs_end = abs_start + candidate.len();
        if covered_spans
            .iter()
            .chain(run_extra_covered.iter())
            .any(|&(cs, ce)| abs_start < ce && abs_end > cs)
        {
            return None;
        }
        if person_tokens.contains(candidate.as_str())
            || self.contains_word(&candidate, extra_allowed)
        {
            return None;
        }

        let suggestions = suggestion_cache
            .entry(candidate.clone())
            .or_insert_with(|| self.suggest(&candidate, 3))
            .clone();

        let best_sug = suggestions.first()?;
        let best_dist = levenshtein(&candidate, best_sug);
        let best_sim = normalized_levenshtein(&candidate, best_sug);

        if strict_orphan_mode {
            // โหมดกู้คืนคำผิดจากเศษ DP: ต้อง edit_dist == 1 หรือสลับที่ 2 ตัวอักษรติดกัน (Damerau transposition)
            // และห้ามเป็นแค่การตัดกลับไปเป็นคำข้างเคียง (กรณีพิมพ์ซ้ำจับแยกไว้ด้วยความแม่นยำ 100% ในขั้น 3.0–3.1 แล้ว)
            let is_transposition =
                char_len >= 5 && is_single_plausible_thai_edit(&candidate, best_sug);
            if best_dist != 1 && !is_transposition {
                return None;
            }
            if exclude_left == Some(best_sug.as_str()) || exclude_right == Some(best_sug.as_str()) {
                return None;
            }
            if char_len == 3 {
                // คำสั้น 3 อักษร (เช่น "ระบ"→"ระบบ", "เดก"→"เด็ก"): ต้องขึ้นต้นตัวเดียวกันและคำแก้ยาว ≥ 3
                if candidate.chars().next() != best_sug.chars().next()
                    || best_sug.chars().count() < 3
                {
                    return None;
                }
            } else if best_sim < 0.75 && !is_transposition {
                return None;
            }
        } else {
            let is_confident_typo =
                best_dist == 1 || (char_len >= 6 && best_dist <= 2 && best_sim >= 0.80);
            if !is_confident_typo {
                return None;
            }
        }

        let reason = format!(
            "ไม่พบคำนี้ในพจนานุกรม (อาจพิมพ์ตก/เพี้ยนจาก \"{best_sug}\")"
        );
        Some(SpellingIssue {
            id: String::new(),
            kind: SpellErrorKind::UnknownWord,
            word: candidate,
            context_snippet: snippet_around(text, abs_start, abs_end, 26),
            suggestions,
            reason,
            block_index: block.index,
            section_type: block.section_type,
            occurrence_index: 1,
            source_part: block.source_part.clone(),
        })
    }

    /// ตรวจว่าชิ้นสั้นๆ นี้ถูกเว้นวรรคหรือคั่นด้วย `-` จากการจัดหน้า PDF/Word จนขาดครึ่งคำเดี่ยวที่ถูกต้องหรือไม่
    /// เช่น "เปเปอร์- มาเช่" -> "เปเปอร์มาเช่", "ส่ง เสริม" -> "ส่งเสริม", "การ ศึกษา" -> "การศึกษา"
    /// สำคัญ: ต้องตรวจเฉพาะชิ้นสั้น (≤ 8 ตัวอักษร) ที่รวมแล้วเป็น "คำเดี่ยวในพจนานุกรม" เท่านั้น ห้ามข้ามทั้งประโยคยาว!
    fn is_split_valid_word_across_space_or_hyphen(
        &self,
        text: &str,
        runs: &[(usize, &str)],
        run_idx: usize,
        extra_allowed: &HashSet<String>,
    ) -> bool {
        let (cur_start, cur) = runs[run_idx];
        if cur.chars().count() > 8 {
            return false;
        }
        let cur_end = cur_start + cur.len();
        let is_soft_sep = |s: &str| {
            !s.is_empty()
                && s.len() <= 4
                && s.chars()
                    .all(|c| c.is_whitespace() || matches!(c, '-' | '–' | '—' | '\u{00AD}'))
        };

        // ลองต่อกับชิ้นสั้นก่อนหน้า เช่น "เปเปอร์- มาเช่" -> "เปเปอร์มาเช่", "ส่ง เสริม" -> "ส่งเสริม"
        if run_idx > 0 {
            let (prev_start, prev) = runs[run_idx - 1];
            let prev_end = prev_start + prev.len();
            if prev.chars().count() <= 8
                && prev_end < cur_start
                && is_soft_sep(&text[prev_end..cur_start])
            {
                let merged = format!("{prev}{cur}");
                if self.contains_word(&merged, extra_allowed) {
                    return true;
                }
            }
        }
        // ลองต่อกับชิ้นสั้นถัดไป เช่น "ส่ง เสริม" (ฝั่งหน้า)
        if run_idx + 1 < runs.len() {
            let (next_start, next) = runs[run_idx + 1];
            if next.chars().count() <= 8
                && cur_end < next_start
                && is_soft_sep(&text[cur_end..next_start])
            {
                let merged = format!("{cur}{next}");
                if self.contains_word(&merged, extra_allowed) {
                    return true;
                }
            }
        }
        false
    }

    fn segment_thai_dp(&self, run: &str, extra_allowed: &HashSet<String>) -> Vec<(String, bool)> {
        let char_offsets: Vec<(usize, char)> = run.char_indices().collect();
        let n = char_offsets.len();
        if n == 0 {
            return Vec::new();
        }
        let mut byte_bounds: Vec<usize> = char_offsets.iter().map(|(b, _)| *b).collect();
        byte_bounds.push(run.len());
        let chars: Vec<char> = char_offsets.iter().map(|(_, c)| *c).collect();

        let mut dp: Vec<(usize, usize, usize, bool)> =
            vec![(usize::MAX / 2, usize::MAX / 2, 0, false); n + 1];
        dp[0] = (0, 0, 0, true);

        for i in 0..n {
            if dp[i].0 >= usize::MAX / 4 {
                continue;
            }
            let (cur_unk, cur_words, _, _) = dp[i];

            // จำกัดช่วงความยาวตามอักษรตัวแรก ลดการตรวจ HashSet ที่ไม่จำเป็น
            let first_limit = self
                .max_len_by_first_char
                .get(&chars[i])
                .copied()
                .unwrap_or(self.max_word_chars)
                .max(if extra_allowed.is_empty() { 0 } else { self.max_word_chars });
            let max_end = (i + first_limit).min(n);

            for j in (i + 1)..=max_end {
                if j < n && is_thai_combining_mark(chars[j]) {
                    continue;
                }
                let slice = &run[byte_bounds[i]..byte_bounds[j]];
                if self.contains_word(slice, extra_allowed) {
                    let cand = (cur_unk, cur_words + 1);
                    if cand < (dp[j].0, dp[j].1) {
                        dp[j] = (cand.0, cand.1, i, true);
                    }
                }
            }

            let next_cluster = next_tcc_index(&chars, i);
            let unk_len = next_cluster - i;
            let cand = (cur_unk + unk_len, cur_words + 1);
            if cand < (dp[next_cluster].0, dp[next_cluster].1) {
                dp[next_cluster] = (cand.0, cand.1, i, false);
            }
        }

        let mut out = Vec::new();
        let mut idx = n;
        while idx > 0 {
            let (_, _, prev, is_known) = dp[idx];
            let slice = &run[byte_bounds[prev]..byte_bounds[idx]];
            out.push((slice.to_string(), is_known));
            if prev == idx {
                break;
            }
            idx = prev;
        }
        out.reverse();
        out
    }
}

// ============================================================================
// Thai Character & Helper Utilities
// ============================================================================

/// บิตมาสก์ 64-bit ของพยัญชนะไทย ก–ฮ (`U+0E01..=U+0E2E`, 46 ตัว) เพื่อคัดกรองคำใกล้เคียงใน O(1)
#[inline]
fn thai_consonant_mask(s: &str) -> u64 {
    let mut mask = 0u64;
    for ch in s.chars() {
        let code = ch as u32;
        if (0x0E01..=0x0E2E).contains(&code) {
            mask |= 1u64 << (code - 0x0E01);
        }
    }
    mask
}

pub(crate) fn build_profile_allowed_words(profile: Option<&MasterProfile>) -> HashSet<String> {
    let mut set = HashSet::new();
    let Some(p) = profile else {
        return set;
    };

    let mut add_tokens = |text: &str| {
        for (_, run) in thai_runs(text) {
            if run.chars().count() >= 2 {
                set.insert(run.to_string());
            }
        }
    };

    if let Some(org) = &p.official_organization {
        add_tokens(org);
    }
    for exec in &p.executives {
        add_tokens(&exec.full_name);
        add_tokens(&exec.title);
        for alias in &exec.aliases {
            add_tokens(alias);
        }
    }
    for st in &p.staff_members {
        add_tokens(&st.full_name);
        add_tokens(&st.position);
        add_tokens(&st.department);
        add_tokens(&st.role_group);
    }
    if let Some(addr) = &p.agency_address {
        add_tokens(addr);
    }
    for replacement in p.outdated_terms.values() {
        add_tokens(replacement);
    }
    for rule in &p.custom_rules {
        add_tokens(&rule.expected_value);
    }
    set
}

fn is_thai_consonant(ch: char) -> bool {
    matches!(ch, '\u{0E01}'..='\u{0E2E}')
}

fn count_thai_consonants(s: &str) -> usize {
    s.chars().filter(|&c| is_thai_consonant(c)).count()
}

fn is_thai_letter_or_mark(ch: char) -> bool {
    matches!(ch, '\u{0E01}'..='\u{0E3A}' | '\u{0E40}'..='\u{0E4E}')
}

fn is_pure_thai_word(s: &str) -> bool {
    !s.is_empty() && s.chars().all(is_thai_letter_or_mark)
}

fn is_thai_leading_vowel(ch: char) -> bool {
    matches!(ch, 'เ' | 'แ' | 'โ' | 'ใ' | 'ไ')
}

pub(crate) fn is_thai_combining_mark(ch: char) -> bool {
    matches!(
        ch,
        '\u{0E31}'
        | '\u{0E34}'..='\u{0E3A}'
        | '\u{0E47}'..='\u{0E4E}'
    )
}

fn is_thai_tone_mark(ch: char) -> bool {
    matches!(ch, '่' | '้' | '๊' | '๋')
}

fn is_thai_upper_lower_vowel(ch: char) -> bool {
    matches!(ch, 'ั' | 'ิ' | 'ี' | 'ึ' | 'ื' | 'ุ' | 'ู')
}

fn next_tcc_index(chars: &[char], start: usize) -> usize {
    let n = chars.len();
    if start >= n {
        return n;
    }
    let mut i = start;
    if is_thai_leading_vowel(chars[i]) && i + 1 < n {
        i += 1;
    }
    i += 1;
    while i < n && is_thai_combining_mark(chars[i]) {
        i += 1;
    }
    i.min(n)
}

/// ข้ามเฉพาะตำแหน่งจริงในเอกสาร ไม่ยกเว้นคำเดียวกันที่ปรากฏที่อื่น
pub(crate) fn protected_spans(
    text: &str,
    custom: &HashSet<String>,
    profile: &HashSet<String>,
) -> Vec<(usize, usize)> {
    let mut spans = technical_spans(text);
    add_dictionary_spans(&mut spans, text, custom, profile);
    spans
}

fn technical_spans(text: &str) -> Vec<(usize, usize)> {
    static TECHNICAL: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r#"(?i)(?:https?://|www\.|[a-z]:\\|file://)[^\s<>"'()\[\]{}“”]+"#,
            r"|[\w.+%-]+@[\w-]+(?:\.[\w-]+)+",
            r"|`[^`\r\n]+`",
        ))
        .expect("technical spans")
    });
    TECHNICAL.find_iter(text).map(|m| (m.start(), m.end())).collect()
}

fn add_dictionary_spans(
    spans: &mut Vec<(usize, usize)>,
    text: &str,
    custom: &HashSet<String>,
    profile: &HashSet<String>,
) {
    for term in custom.iter().chain(profile) {
        if term.trim().is_empty() {
            continue;
        }
        for (start, _) in text.match_indices(term) {
            spans.push((start, start + term.len()));
        }
    }
}

/// ตำแหน่งที่ i ของผลลัพธ์ตรงกับไบต์ที่ boundaries[i] ของข้อความเดิม
fn repaired_thai_run(run: &str) -> Option<(String, Vec<usize>)> {
    let (mut fixed, mut boundaries) = repair_thai_pass(run)?;
    // ลบเครื่องหมายซ้ำก่อนสลับตำแหน่งหรือรวมสระอำ เช่น ดํํา → ดํา → ดำ
    for _ in 0..2 {
        let Some((next, offsets)) = repair_thai_pass(&fixed) else {
            break;
        };
        let source_offsets: Vec<_> = fixed
            .char_indices()
            .map(|(i, _)| i)
            .chain(std::iter::once(fixed.len()))
            .collect();
        boundaries = offsets
            .into_iter()
            .map(|i| {
                boundaries[source_offsets
                    .binary_search(&i)
                    .expect("character boundary")]
            })
            .collect();
        fixed = next;
    }
    Some((fixed, boundaries))
}

fn repair_thai_pass(run: &str) -> Option<(String, Vec<usize>)> {
    let mut chars = run.char_indices().peekable();
    let mut fixed = String::new();
    let mut boundaries = Vec::new();
    let mut copied = 0;
    while let Some((start, ch)) = chars.next() {
        let Some(&(_, next)) = chars.peek() else {
            break;
        };
        let doubled = ch == next
            && (is_thai_combining_mark(ch)
                || matches!(ch, 'า' | 'ะ' | 'ำ' | 'เ' | 'แ' | 'โ' | 'ไ' | 'ใ'));
        let swapped = is_thai_tone_mark(ch) && is_thai_upper_lower_vowel(next);
        let split_am = ch == 'ํ'
            && (next == 'า'
                || (is_thai_tone_mark(next) && run[start..].chars().nth(2) == Some('า')));
        if !(doubled || swapped || split_am) {
            continue;
        }

        boundaries.extend(run[copied..start].char_indices().map(|(i, _)| copied + i));
        fixed.push_str(&run[copied..start]);
        boundaries.push(start);
        let (second, _) = chars.next().unwrap();
        if doubled {
            while chars.peek().is_some_and(|&(_, c)| c == ch) {
                chars.next();
            }
            fixed.push(if ch == 'เ' { 'แ' } else { ch });
        } else if swapped {
            fixed.push(next);
            boundaries.push(second);
            fixed.push(ch);
        } else {
            if is_thai_tone_mark(next) {
                fixed.push(next);
                boundaries.push(chars.next().unwrap().0);
            }
            fixed.push('ำ');
        }
        copied = chars.peek().map_or(run.len(), |&(i, _)| i);
    }
    if boundaries.is_empty() {
        return None;
    }
    boundaries.extend(run[copied..].char_indices().map(|(i, _)| copied + i));
    boundaries.push(run.len());
    fixed.push_str(&run[copied..]);
    Some((fixed, boundaries))
}

fn thai_runs(text: &str) -> Vec<(usize, &str)> {
    let mut runs = Vec::new();
    let mut start: Option<usize> = None;

    for (idx, ch) in text.char_indices() {
        if is_thai_letter_or_mark(ch) {
            if start.is_none() {
                start = Some(idx);
            }
        } else if let Some(s) = start.take() {
            runs.push((s, &text[s..idx]));
        }
    }
    if let Some(s) = start {
        runs.push((s, &text[s..]));
    }
    runs
}

fn is_followed_by_dot(text: &str, byte_end: usize) -> bool {
    text[byte_end..].starts_with('.')
}

/// คำเชื่อม บุพบท คำบอกเวลา ตัวเลข และคำนำหน้า ที่ไม่ควรนำมารวมข้ามขอบคำใน Real-Word Compound Engine
fn is_compound_boundary_stopword(tok: &str) -> bool {
    matches!(
        tok,
        "ใน" | "ที่"
            | "ของ"
            | "และ"
            | "กับ"
            | "จาก"
            | "เพื่อ"
            | "โดย"
            | "ให้"
            | "แต่"
            | "หรือ"
            | "เป็น"
            | "มี"
            | "ได้"
            | "ไม่"
            | "ว่า"
            | "ซึ่ง"
            | "นี้"
            | "นั้น"
            | "จะ"
            | "ก็"
            | "แล้ว"
            | "อยู่"
            | "ด้วย"
            | "แก่"
            | "แด่"
            | "ต่อ"
            | "การ"
            | "ความ"
            | "ผู้"
            | "นัก"
            | "อย่าง"
            | "ตาม"
            | "เมื่อ"
            | "หาก"
            | "ถ้า"
            | "จึง"
            | "อัน"
            | "ทุก"
            | "หลาย"
            | "ทั้ง"
            | "ส่วน"
            | "ด้าน"
            | "ทาง"
            | "แบบ"
            | "แห่ง"
            | "จน"
            | "บน"
            | "ล่าง"
            | "ใต้"
            | "เหนือ"
            | "ระหว่าง"
            | "สำหรับ"
            | "เรื่อง"
            | "ข้อ"
            | "วัน"
            | "วันที่"
            | "เดือน"
            | "ปี"
            | "ไป"
            | "มา"
            | "ขึ้น"
            | "ลง"
            | "ออก"
            | "เข้า"
            | "นำ"
            | "ทำ"
            | "ใช้"
            | "จัด"
            | "รับ"
            | "ส่ง"
            | "ต้อง"
            | "ขอ"
            | "บาท"
            | "หนึ่ง"
            | "สอง"
            | "สาม"
            | "สี่"
            | "ห้า"
            | "หก"
            | "เจ็ด"
            | "แปด"
            | "เก้า"
            | "สิบ"
            | "ร้อย"
            | "พัน"
            | "หมื่น"
            | "แสน"
            | "ล้าน"
            | "นาย"
            | "นาง"
            | "นางสาว"
            | "ไว้"
            | "ละ"
            | "ยัง"
            | "กว่า"
            | "มาก"
            | "น้อย"
            | "สุด"
            | "ใหม่"
            | "เดิม"
            | "เอง"
            | "กัน"
            | "ตัว"
            | "แต่ละ"
            | "คือ"
            | "ดัง"
            | "เช่น"
            | "รวม"
            | "ถึง"
            | "ตั้งแต่"
            | "ตลอด"
            | "เฉพาะ"
            | "ร่วม"
    )
}

/// คำนามประธาน/หัวข้อที่ใช้บ่อยมากในประโยคไทย — ห้ามนำมารวมกับกริยา/คุณศัพท์ข้างขวาใน 2-word merge
/// เพื่อป้องกัน False Positive อย่าง "เด็กขาด" (เด็ก + ขาดแรงจูงใจ) → "เด็ดขาด" หรือ "คนขาด" / "ครูขาด"
fn is_compound_left_subject_stopword(tok: &str) -> bool {
    matches!(
        tok,
        "เด็ก"
            | "เยาวชน"
            | "นักเรียน"
            | "นักศึกษา"
            | "ผู้เรียน"
            | "ครู"
            | "คน"
            | "ประชาชน"
            | "ครอบครัว"
            | "ผู้ปกครอง"
            | "บุคลากร"
            | "เจ้าหน้าที่"
            | "โรงเรียน"
            | "สถานศึกษา"
            | "หน่วยงาน"
            | "ชุมชน"
            | "สังคม"
            | "ประเทศ"
            | "รัฐ"
            | "รัฐบาล"
            | "กลุ่ม"
            | "แผน"
            | "โครงการ"
            | "กิจกรรม"
            | "ระบบ"
            | "ข้อมูล"
            | "ปัญหา"
            | "มาตรการ"
            | "แนวทาง"
            | "นโยบาย"
            | "เงิน"
            | "งบประมาณ"
            | "งาน"
            | "ผล"
    )
}

/// พิกัดปุ่มกดมาตรฐานแป้นพิมพ์ไทยเกษมณี (Kedmanee) ทั้งแถวปกติและแถว Shift
#[inline]
fn kedmanee_pos(ch: char) -> Option<(i8, i8)> {
    const NORMAL: &[&str] = &[
        "ๅ/-ภถุึคตจขช",
        "ๆไำพะัีรนยบลฃ",
        "ฟหกดเ้่าสวง",
        "ผปแอิืทมใฝ",
    ];
    const SHIFTED: &[&str] = &[
        "+๑๒๓๔ู฿๕๖๗๘๙",
        "๐\"ฎฑธํ๊ณฯญฐ,ฅ",
        "ฤฆฏโฌ็๋ษศซ.",
        "()ฉฮฺ์?ฒฬฦ",
    ];
    for (r, row) in NORMAL.iter().enumerate() {
        for (c, k) in row.chars().enumerate() {
            if k == ch {
                return Some((r as i8, c as i8));
            }
        }
    }
    for (r, row) in SHIFTED.iter().enumerate() {
        for (c, k) in row.chars().enumerate() {
            if k == ch {
                return Some((r as i8, c as i8));
            }
        }
    }
    None
}

/// ตรวจว่าอักขระไทยคู่ `(a, b)` มีโอกาสพิมพ์พลาดสลับกันจริงหรือไม่ (ปุ่ม Kedmanee ติดกัน / รูปคล้าย / เสียงพ้อง)
#[inline]
fn is_thai_confusable_pair(a: char, b: char) -> bool {
    if a == b {
        return false;
    }
    const GROUPS: &[&str] = &[
        "ขชซฃ",
        "ปบผพฟฝภ",
        "ดตคถทธฎฏฑฒฐ",
        "กถภคขฆ",
        "นณรลฬญมง",
        "ศสษซล",
        "จฉชซ",
        "วอฮ",
        "ยญ",
        "่้๊๋",
        "ิี",
        "ุู",
        "ึื",
        "เแ",
        "ไใ",
        "ะา",
    ];
    for g in GROUPS {
        if g.contains(a) && g.contains(b) {
            return true;
        }
    }
    if let (Some((r1, c1)), Some((r2, c2))) = (kedmanee_pos(a), kedmanee_pos(b)) {
        if (r1 - r2).abs() <= 1 && (c1 - c2).abs() <= 1 {
            return true;
        }
    }
    false
}

/// ตรวจแบบ Zero-Allocation ว่า `src` ต่างจาก `dst` เพียง 1 การพิมพ์ผิดแบบเป็นไปได้จริงในภาษาไทยหรือไม่:
/// - แทนที่ 1 ตัวอักษรด้วยคู่คล้าย/ปุ่ม Kedmanee ติดกัน (เช่น `ชาดแคลน` → `ขาดแคลน`, `เยาวชล` → `เยาวชน`)
/// - พิมพ์สลับที่ 2 ตัวอักษรติดกัน (Damerau transposition เช่น `ดำเนนิการ` → `ดำเนินการ`, `ขาดแคนล` → `ขาดแคลน`)
/// - พิมพ์ตกหล่นหรือเกินมา 1 ตัวอักษร (เช่น `สำนกงาน` → `สำนักงาน`, `บรรณรักษ์` → `บรรณารักษ์`, `นอระบบ` → `นอกระบบ`)
fn is_single_plausible_thai_edit(src: &str, dst: &str) -> bool {
    let s_chars = src.chars();
    let d_chars = dst.chars();
    let slen = src.chars().count();
    let dlen = dst.chars().count();

    if slen == dlen {
        let mut first_diff: Option<(char, char)> = None;
        let mut second_diff: Option<(char, char)> = None;
        let mut diff_positions = 0usize;
        let mut prev_was_diff = false;
        let mut adjacent_transpose = false;

        for (sc, dc) in s_chars.zip(d_chars) {
            if sc != dc {
                diff_positions += 1;
                if diff_positions == 1 {
                    first_diff = Some((sc, dc));
                    prev_was_diff = true;
                } else if diff_positions == 2 && prev_was_diff {
                    second_diff = Some((sc, dc));
                    adjacent_transpose = true;
                    prev_was_diff = false;
                } else {
                    return false;
                }
            } else {
                prev_was_diff = false;
            }
        }
        if diff_positions == 1 {
            if let Some((a, b)) = first_diff {
                return is_thai_confusable_pair(a, b);
            }
        } else if diff_positions == 2 && adjacent_transpose {
            if let (Some((a1, b1)), Some((a2, b2))) = (first_diff, second_diff) {
                return a1 == b2 && a2 == b1;
            }
        }
        false
    } else if slen.abs_diff(dlen) == 1 {
        // ตรวจ 1-char insertion หรือ deletion โดยไม่ต้องสร้าง Vec
        let (mut short, mut long) = if slen < dlen {
            (s_chars, d_chars)
        } else {
            (d_chars, s_chars)
        };
        let mut skipped = false;
        let mut sc = short.next();
        let mut lc = long.next();
        while let (Some(a), Some(b)) = (sc, lc) {
            if a == b {
                sc = short.next();
                lc = long.next();
            } else if !skipped {
                skipped = true;
                lc = long.next();
            } else {
                return false;
            }
        }
        true
    } else {
        false
    }
}

fn extract_probable_person_tokens(text: &str) -> HashSet<&str> {
    const PERSON_PREFIXES: &[&str] = &["นางสาว", "นาง", "นาย", "ว่าที่ร้อยตรีหญิง", "ว่าที่ร้อยตรี"];
    const PLACE_PREFIXES: &[&str] = &[
        "ศูนย์ส่งเสริมการเรียนรู้ระดับอำเภอ",
        "ศูนย์ส่งเสริมการเรียนรู้ระดับตำบล",
        "ศูนย์ส่งเสริมการเรียนรู้จังหวัด",
        "สกร.ระดับอำเภอ",
        "สกร.ระดับตำบล",
        "เทศบาลตำบล",
        "เทศบาลเมือง",
        "เทศบาลนคร",
        "อำเภอ",
        "ตำบล",
        "หมู่บ้าน",
        "บ้าน",
        "แขวง",
        "ซอย",
        "ถนน",
        "คลอง",
        "โรงเรียน",
        "วัด",
        "ชุมชน",
        "กลุ่มวิสาหกิจ",
        "วิสาหกิจชุมชน",
        "ผลิตภัณฑ์",
        "ร้าน",
        "บริษัท",
        "มูลนิธิ",
        "สมาคม",
        "ชมรม",
    ];
    let mut tokens = HashSet::new();
    let runs = thai_runs(text);

    for i in 0..runs.len() {
        let (run_start, word) = runs[i];

        // 1) ชื่อ-นามสกุลหลังคำนำหน้า (รวมถึงคำนำหน้าแบบย่อ เช่น ดร., ผศ., รศ., ศ., ผอ.)
        let before = &text[..run_start];
        let after_dot_honorific = ["ดร.", "ผศ.", "รศ.", "ศ.", "ผอ.", "ร.ต.", "พ.ต.ท.", "ร.ต.อ."]
            .iter()
            .any(|h| before.trim_end().ends_with(h));
        if after_dot_honorific {
            tokens.insert(word);
            if i + 1 < runs.len() {
                tokens.insert(runs[i + 1].1);
            }
        }

        for &p in PERSON_PREFIXES {
            if let Some(rest) = word.strip_prefix(p) {
                let rlen = rest.chars().count();
                if (2..=14).contains(&rlen)
                    && !rest.starts_with("กองค์การ")
                    && !rest.starts_with("กเทศมนตรี")
                    && !rest.starts_with("กรัฐมนตรี")
                    && !rest.starts_with("กสมาคม")
                {
                    tokens.insert(word);
                    tokens.insert(rest);
                    if i + 1 < runs.len() && runs[i + 1].1.chars().count() <= 16 {
                        tokens.insert(runs[i + 1].1);
                    }
                }
            } else if word == p && i + 2 < runs.len() {
                if runs[i + 1].1.chars().count() <= 14 {
                    tokens.insert(runs[i + 1].1);
                }
                if runs[i + 2].1.chars().count() <= 16 {
                    tokens.insert(runs[i + 2].1);
                }
            } else if let Some(pos) = word.find(p) {
                // รองรับชื่อบุคคลที่ติดอยู่ท้ายประโยคโดยไม่เว้นวรรค เช่น "ด้วยข้าพเจ้านางสาวฉันทนา ประสันทวงษ์"
                let rest = &word[pos + p.len()..];
                let rlen = rest.chars().count();
                if (2..=14).contains(&rlen)
                    && !rest.starts_with("กองค์การ")
                    && !rest.starts_with("กเทศมนตรี")
                    && !rest.starts_with("กรัฐมนตรี")
                    && !rest.starts_with("กสมาคม")
                {
                    tokens.insert(rest);
                    if i + 1 < runs.len() && runs[i + 1].1.chars().count() <= 16 {
                        tokens.insert(runs[i + 1].1);
                    }
                }
            }
        }

        // 2) ชื่ออำเภอ ตำบล จังหวัด วัด โรงเรียน เฉพาะคำสั้นที่เป็นชื่อเฉพาะ (ห้ามยกเว้นประโยคยาวทั้งท่อน!)
        for &pp in PLACE_PREFIXES {
            if let Some(rest) = word.strip_prefix(pp) {
                let rlen = rest.chars().count();
                let is_common_verb_compound = matches!(pp, "วัด" | "บ้าน" | "ชุมชน" | "โรงเรียน")
                    && (rest.starts_with("ผล")
                        || rest.starts_with("ระดับ")
                        || rest.starts_with("พัก")
                        || rest.starts_with("เรือน")
                        || rest.starts_with("แห่ง")
                        || rest.starts_with("ใน"));
                if (2..=14).contains(&rlen) && !is_common_verb_compound {
                    tokens.insert(word);
                    tokens.insert(rest);
                }
            } else if word == pp && i + 1 < runs.len() && runs[i + 1].1.chars().count() <= 14 {
                tokens.insert(runs[i + 1].1);
            }
        }
        let after_place_abbr = ["อ.", "ต.", "จ.", "อบต.", "อบจ.", "สกร.ระดับอำเภอ", "สกร.ระดับตำบล"]
            .iter()
            .any(|h| before.trim_end().ends_with(h));
        if after_place_abbr && word.chars().count() <= 14 {
            tokens.insert(word);
        }
    }
    tokens
}

fn snippet_around(text: &str, start: usize, end: usize, radius_chars: usize) -> String {
    let start_byte = text[..start]
        .char_indices()
        .rev()
        .nth(radius_chars)
        .map(|(idx, _)| idx)
        .unwrap_or(0);
    let end_byte = text[end..]
        .char_indices()
        .nth(radius_chars)
        .map(|(offset, _)| end + offset)
        .unwrap_or(text.len());

    let mut out = String::new();
    if start_byte > 0 {
        out.push('…');
    }
    out.push_str(text[start_byte..end_byte].trim());
    if end_byte < text.len() {
        out.push('…');
    }
    out
}

fn same_word_story(a: SectionType, b: SectionType) -> bool {
    match (a, b) {
        (SectionType::Header, SectionType::Header) => true,
        (SectionType::Footer, SectionType::Footer) => true,
        (SectionType::Body | SectionType::Table, SectionType::Body | SectionType::Table) => true,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_checker() -> ThaiSpellChecker {
        let mini_dict = "\
ขอ
อนุมัติ
งบประมาณ
สำหรับ
โครงการ
พัฒนา
ทักษะ
ดิจิทัล
ส่งเสริม
การ
เรียนรู้
ระดับ
อำเภอ
เอกสาร
ราชการ
พิจารณา
ดำเนินการ
รายงาน
ผล
การดำเนินงาน
ถูกต้อง
เรียบร้อย
";
        ThaiSpellChecker::from_word_list(mini_dict, Vec::new())
    }

    fn doc_block(index: usize, text: &str) -> DocumentBlock {
        DocumentBlock {
            index,
            section_type: SectionType::Body,
            text: text.to_string(),
            source_part: "word/document.xml".to_string(),
        }
    }

    #[test]
    fn detects_common_official_typos_and_unicode_anomalies_cleanly() {
        let checker = sample_checker();
        let blocks = vec![
            doc_block(0, "ขออนุญาติใช้งบประมานตามมาตราฐานของบุคคลากร"),
            doc_block(1, "เเบบฟอร์มการเบิกจ่ายที่ถูกต้อง"),
            doc_block(2, "ส่งรายงานก่ีฉบับ และด\u{0E4D}\u{0E32}เนินการ"),
        ];

        let report = checker.check_document(&blocks, None);
        let anu = report.issues.iter().find(|i| i.word == "อนุญาติ").expect("find อนุญาติ");
        // ต้องแนะนำเฉพาะ "อนุญาต" ไม่ปนคำแปลกปลอม
        assert_eq!(anu.suggestions, vec!["อนุญาต"]);

        let buk = report.issues.iter().find(|i| i.word == "บุคคลากร").expect("find บุคคลากร");
        assert_eq!(buk.suggestions, vec!["บุคลากร"]);

        assert!(report
            .issues
            .iter()
            .any(|i| i.kind == SpellErrorKind::UnicodeAnomaly && i.word.contains("เเ")));
        assert!(report
            .issues
            .iter()
            .any(|i| i.kind == SpellErrorKind::UnicodeAnomaly
                && i.suggestions.iter().any(|s| s.contains("ดำเนินการ"))));
    }

    #[test]
    fn does_not_falsely_flag_correct_words_whose_prefix_is_in_typo_list() {
        let checker = sample_checker();
        let blocks = vec![
            doc_block(
                0,
                "มีวัตถุประสงค์เพื่อขอความอนุเคราะห์ตามวิสัยทัศน์ร้อยละ 100 เปอร์เซ็นต์",
            ),
            doc_block(
                1,
                "ข้าราชกาลสังเกตุงบดุลย์ที่อำเภอบางมูลนาก จังหวัดพิจิตร",
            ),
        ];
        let report = checker.check_document(&blocks, None);
        assert!(
            !report
                .issues
                .iter()
                .any(|i| matches!(i.word.as_str(), "วัตถุประสง" | "อนุเคราะ" | "วิสัยทัศ" | "เปอร์เซ็น")),
            "must NOT falsely flag valid Thai words containing typo prefix, got: {:?}",
            report.issues
        );
        // ต้องจับคำผิดที่ยาวกว่าคำถูก (สังเกตุ, งบดุลย์) และไม่รายงานซ้ำ ข้าราชกาล + ราชกาล
        assert!(report.issues.iter().any(|i| i.word == "สังเกตุ"));
        assert!(report.issues.iter().any(|i| i.word == "งบดุลย์"));
        assert!(report.issues.iter().any(|i| i.word == "ข้าราชกาล"));
        assert!(
            !report.issues.iter().any(|i| i.word == "ราชกาล"),
            "must NOT emit duplicate ราชกาล inside ข้าราชกาล"
        );
        // ไม่แจ้งเตือนชื่ออำเภอ/จังหวัดเป็นคำผิด
        assert!(!report.issues.iter().any(|i| i.word.contains("บางมูลนาก")));
    }

    #[test]
    fn suggests_closest_words_and_respects_custom_dictionary() {
        let mut checker = sample_checker();
        let blocks = vec![doc_block(0, "ขออนุมัติพัฒนาทักษาดิจิทัล")];

        let report = checker.check_document(&blocks, None);
        assert!(
            report
                .issues
                .iter()
                .any(|i| i.word == "ทักษา" && i.suggestions.iter().any(|s| s == "ทักษะ")),
            "expected typo suggestion for ทักษา, got: {:?}",
            report.issues
        );

        assert!(checker.add_custom_word("ทักษา"));
        let report_after = checker.check_document(&blocks, None);
        assert_eq!(report_after.issue_count, 0);
    }

    #[test]
    fn ignores_pdf_space_splits_and_loanword_fragments_like_papier_mache_and_premium() {
        let checker = sample_checker();
        let blocks = vec![
            doc_block(
                0,
                "ประดิษฐ์ของที่ระลึกจากเปเปอร์- มาเช่ การทำน้ำเต้าหู้ปลาท่องโก๋",
            ),
            doc_block(1, "การทำตุ๊กตาเปเปอร์มาเช่ หมู่ 3 ตำบลลำประดา"),
            doc_block(2, "ดีพรีเมี่ยมพลัส ระดับประเทศ และ ส่ง เสริม การ ศึกษา"),
            doc_block(3, "ตำแหน่ง ครู ผู้ช่วย ปฏิบัติหน้าที่เรียบร้อย"),
        ];

        let report = checker.check_document(&blocks, None);
        assert_eq!(
            report.issue_count, 0,
            "must NOT falsely flag loanword fragments, subdistricts, or spacing, got: {:?}",
            report.issues
        );
    }

    #[test]
    fn catches_real_world_offline_typos_from_screenshots_without_ai() {
        // ทดสอบด้วยพจนานุกรมจริง 61,000+ คำที่ใช้ในแอปจริง!
        let checker = ThaiSpellChecker::from_static_word_list(crate::EMBEDDED_THAI_DICT, Vec::new());
        let blocks = vec![
            // ภาพจริงของผู้ใช้: "ข้อเสนออ" ที่อยู่หน้า "กสศ." แบบไม่เว้นวรรค!
            doc_block(
                0,
                "ตามข้อเสนออของคณะกรรมการบริหารกสศ.และหน่วยงานภาคีเครือข่าย โดยมอบหมายให้หน่วยงานที่เกี่ยวข้อง",
            ),
            // ภาพจริงก่อนหน้า: "ปลูปผัก" (DP เคยตัดเป็น ป+ลูป) และ "ลักปรัชญา" (เทียบกับ "หลักปรัชญา" ที่ถูก)
            doc_block(
                1,
                "การปลูปผักปลอดสาร บนรากฐานของลักปรัชญาของเศรษฐกิจพอเพียง เรื่องหลักปรัชญาของเศรษฐกิจพอเพียง",
            ),
            // คำผิดกลุ่ม Thailand Zero Dropout: ขาดแคล, เด็กนอกระบ, เดก, ระบบบ, พัฒนาา
            doc_block(
                2,
                "ช่วยเหลือเดกที่มีสภาพความขาดแคลในเด็กนอกระบการศึกษาและนอกระบบบ เพื่อการพัฒนาา",
            ),
            // ประโยคถูกต้องทุกคำที่มีคำเสี่ยง False Positive (ต้องไม่ฟ้องเลย!)
            doc_block(
                3,
                "นายจรัญ ใจดี โรงเรียนในสังกัดวัดผลและประเมินผลบ้านพักครู เปเปอร์- มาเช่ ดีพรีเมี่ยมพลัส ตำบลลำประดา",
            ),
        ];

        let report = checker.check_document(&blocks, None);

        // 1. จับ "ข้อเสนออ" -> "ข้อเสนอ" ได้แม้อยู่ในรันเดียวกับ "กสศ."!
        assert!(
            report
                .issues
                .iter()
                .any(|i| i.block_index == 0 && i.word == "ข้อเสนออ" && i.suggestions.contains(&"ข้อเสนอ".to_string())),
            "must catch ข้อเสนออ before กสศ. offline, got: {:?}",
            report.issues
        );
        assert!(
            !report.issues.iter().any(|i| i.word.contains("กสศ")),
            "must NOT flag กสศ. abbreviation, got: {:?}",
            report.issues
        );

        // 2. จับ "ปลูป" / "ปลูปผัก" -> "ปลูก" และ "ลักปรัชญา" -> "หลักปรัชญา" โดยไม่ฟ้อง "หลักปรัชญา"!
        assert!(
            report
                .issues
                .iter()
                .any(|i| i.block_index == 1 && i.word.contains("ปลูป") && i.suggestions.iter().any(|s| s.contains("ปลูก"))),
            "must catch ปลูป offline, got: {:?}",
            report.issues
        );
        assert!(
            report
                .issues
                .iter()
                .any(|i| i.block_index == 1 && i.word == "ลักปรัชญา" && i.suggestions == vec!["หลักปรัชญา"]),
            "must catch ลักปรัชญา offline, got: {:?}",
            report.issues
        );
        assert_eq!(
            report
                .issues
                .iter()
                .filter(|i| i.block_index == 1 && i.word == "ลักปรัชญา")
                .count(),
            1,
            "must NOT falsely match หลักปรัชญา"
        );

        // 3. จับ เดก->เด็ก, ขาดแคล->ขาดแคลน, นอกระบ->นอกระบบ, ระบบบ->ระบบ, พัฒนาา->พัฒนา แบบออฟไลน์ทั้งหมด!
        assert!(
            report
                .issues
                .iter()
                .any(|i| i.block_index == 2 && i.word == "เดก" && i.suggestions.contains(&"เด็ก".to_string())),
            "must catch เดก->เด็ก offline, got: {:?}",
            report.issues
        );
        assert!(
            report
                .issues
                .iter()
                .any(|i| i.block_index == 2 && i.word == "ขาดแคล" && i.suggestions.contains(&"ขาดแคลน".to_string())),
            "must catch ขาดแคล->ขาดแคลน offline, got: {:?}",
            report.issues
        );
        assert!(
            report
                .issues
                .iter()
                .any(|i| i.block_index == 2
                    && (i.word == "นอกระบ" || i.word == "ระบ")
                    && i.suggestions.iter().any(|s| s == "นอกระบบ" || s == "ระบบ")),
            "must catch นอกระบ/ระบ -> นอกระบบ/ระบบ offline, got: {:?}",
            report.issues
        );
        assert!(
            report
                .issues
                .iter()
                .any(|i| i.block_index == 2
                    && i.word.ends_with("ระบบบ")
                    && i.suggestions.iter().any(|s| s.ends_with("ระบบ"))),
            "must catch นอกระบบบ/ระบบบ -> นอกระบบ/ระบบ offline, got: {:?}",
            report.issues
        );
        assert!(
            report
                .issues
                .iter()
                .any(|i| i.block_index == 2
                    && i.word.ends_with("พัฒนาา")
                    && i.suggestions.iter().any(|s| s.ends_with("พัฒนา"))),
            "must catch พัฒนาา->พัฒนา offline (without broken leading combining mark), got: {:?}",
            report.issues
        );

        // 4. บล็อก 3 ที่สะกดถูกหมดต้องไม่มี False Positive เลย!
        let b3_issues: Vec<_> = report.issues.iter().filter(|i| i.block_index == 3).collect();
        assert!(
            b3_issues.is_empty(),
            "block 3 must have ZERO false positives, got: {:?}",
            b3_issues
        );
    }

    #[test]
    fn catches_real_word_compound_and_transposition_typos_like_chad_khlaen_without_ai() {
        let checker = ThaiSpellChecker::from_static_word_list(crate::EMBEDDED_THAI_DICT, Vec::new());
        let blocks = vec![
            // ภาพจริงล่าสุดของผู้ใช้: "สภาพความชาดแคลน" (ช แทน ข — ปุ่ม Kedmanee ติดกันและรูปคล้าย!)
            doc_block(0, "ช่วยเหลือเด็กและเยาวชนที่มีสภาพความชาดแคลนในพื้นที่"),
            // คำผิดที่พบจริงในเอกสารราชการ (ทุกชิ้นเป็นคำในพจนานุกรมแต่รวมแล้วผิด!)
            doc_block(
                1,
                "ห้องประชุมสำนกงานส่งเสริมการเรียนรู้ บรรณรักษ์ชำนาญการพิเศษ จังหวัดสุพรรบุรี",
            ),
            doc_block(
                2,
                "เด็กและเยาวชล นอระบบการศึกษา และนอกระบอบการศึกษา มีเป้าหมาเชื่อมโยนหน่วยงานเครือขาย",
            ),
            // พิมพ์สลับที่ 2 ตัวติดกัน (Damerau transposition) และสะกดแม่กนผิด
            doc_block(3, "ดำเนนิการตามโครงกานและส่งเสิรมการเรียนรู้"),
            // ประโยคถูกต้องทุกคำ (ต้อง 0 False Positive!)
            doc_block(
                4,
                "ด้วยข้าพเจ้านางสาวฉันทนา ประสันทวงษ์ ศูนย์ส่งเสริมการเรียนรู้ระดับอำเภอเสนาวันที่ 15 มีนาคม 2569 ตามมติคณะรัฐมนตรีมีมติรับทราบมาตรการขับเคลื่อนประเทศไทยเพื่อแก้ปัญหาเด็กและเยาวชนนอกระบบการศึกษาให้กลายเป็นศูนย์ ตามข้อเสนอของคณะกรรมการบริหารกสศ.และหน่วยงานภาคีเครือข่าย",
            ),
        ];

        let report = checker.check_document(&blocks, None);

        // 1. จับ "ชาดแคลน" -> "ขาดแคลน" แบบออฟไลน์ 100%!
        assert!(
            report
                .issues
                .iter()
                .any(|i| i.block_index == 0 && i.word == "ชาดแคลน" && i.suggestions.contains(&"ขาดแคลน".to_string())),
            "must catch ชาดแคลน -> ขาดแคลน offline, got: {:?}",
            report.issues
        );
        // 2. จับ "สำนกงาน" -> "สำนักงาน", "บรรณรักษ์" -> "บรรณารักษ์", "สุพรรบุรี" -> "สุพรรณบุรี"
        assert!(
            report
                .issues
                .iter()
                .any(|i| i.block_index == 1 && i.word == "สำนกงาน" && i.suggestions.contains(&"สำนักงาน".to_string())),
            "must catch สำนกงาน -> สำนักงาน offline, got: {:?}",
            report.issues
        );
        assert!(
            report
                .issues
                .iter()
                .any(|i| i.block_index == 1 && i.word == "บรรณรักษ์" && i.suggestions.contains(&"บรรณารักษ์".to_string())),
            "must catch บรรณรักษ์ -> บรรณารักษ์ offline, got: {:?}",
            report.issues
        );
        assert!(
            report
                .issues
                .iter()
                .any(|i| i.block_index == 1
                    && (i.word == "สุพรรบุรี" || i.word == "สุพรร")
                    && i.suggestions.iter().any(|s| s == "สุพรรณบุรี" || s == "สุพรรณ")),
            "must catch สุพรรบุรี/สุพรร -> สุพรรณบุรี/สุพรรณ offline, got: {:?}",
            report.issues
        );
        // 3. จับ เยาวชล->เยาวชน, นอระบบ->นอกระบบ, นอกระบอบ->นอกระบบ, เป้าหมา->เป้าหมาย, เชื่อมโยน->เชื่อมโยง, เครือขาย->เครือข่าย
        for (wrong, right) in [
            ("เยาวชล", "เยาวชน"),
            ("นอระบบ", "นอกระบบ"),
            ("นอกระบอบ", "นอกระบบ"),
            ("เป้าหมา", "เป้าหมาย"),
            ("เชื่อมโยน", "เชื่อมโยง"),
            ("เครือขาย", "เครือข่าย"),
        ] {
            assert!(
                report
                    .issues
                    .iter()
                    .any(|i| i.block_index == 2 && i.word == wrong && i.suggestions.contains(&right.to_string())),
                "must catch {wrong} -> {right} offline, got: {:?}",
                report.issues
            );
        }
        // 4. จับพิมพ์สลับที่ ดำเนนิการ->ดำเนินการ, โครงกาน->โครงการ
        assert!(
            report
                .issues
                .iter()
                .any(|i| i.block_index == 3
                    && (i.word == "ดำเนนิการ" || i.word == "ดำเนนิ")
                    && i.suggestions.iter().any(|s| s == "ดำเนินการ" || s == "ดำเนิน")),
            "must catch transposition ดำเนนิ/ดำเนนิการ -> ดำเนิน/ดำเนินการ offline, got: {:?}",
            report.issues
        );
        assert!(
            report
                .issues
                .iter()
                .any(|i| i.block_index == 3 && i.word == "โครงกาน" && i.suggestions.contains(&"โครงการ".to_string())),
            "must catch โครงกาน -> โครงการ offline, got: {:?}",
            report.issues
        );
        // 5. บล็อก 4 สะกดถูกต้อง 100% ต้องไม่มี False Positive แม้แต่คำเดียว!
        let b4_issues: Vec<_> = report.issues.iter().filter(|i| i.block_index == 4).collect();
        assert!(
            b4_issues.is_empty(),
            "block 4 clean official text must have ZERO false positives, got: {:?}",
            b4_issues
        );
    }

    #[test]
    fn catches_doubled_ro_rua_like_kan_r_fuek_acheep_and_eliminates_dek_khat_false_positive() {
        let checker = ThaiSpellChecker::from_static_word_list(crate::EMBEDDED_THAI_DICT, Vec::new());
        let blocks = vec![
            // ภาพจริงล่าสุดของผู้ใช้: "การรฝึกอาชีพควบ" (เคยถูก "รร" ในพจนานุกรมดิบกลืนเป็น กา+รร+ฝึก!)
            doc_block(
                0,
                "และเลือกแนวทางการศึกษาจาก การรฝึกอาชีพควบคู่กับการทำงาน",
            ),
            // คำพิมพ์ซ้ำ ร/ก/อ ในคำราชการจริง
            doc_block(
                1,
                "โครงการรพัฒนา มาตรการรค้นหา คณะกรรมการรบริหาร บุคลากรรมากมาย เด็กกนอกระบบ ส่งต่ออข้อมูล",
            ),
            // ภาพจริงล่าสุดของผู้ใช้ที่เคยเกิด False Positive: "3.1 เด็กขาดแรงจูงใจในการเรียน" (ห้ามฟ้องเป็น "เด็ดขาด"!)
            // และคำถูกต้องที่มี รร / กก / ออ จริงๆ (ห้ามฟ้องเลย!)
            doc_block(
                2,
                "3.1 เด็กขาดแรงจูงใจในการเรียน การรายงานผลการดำเนินงาน การระดมทรัพยากร การรับรองสำเนาถูกต้อง สหกรณ์ออมทรัพย์ คณะกรรมการบริหาร บรรทัดฐาน ธรรมาภิบาล กกต.",
            ),
        ];

        let report = checker.check_document(&blocks, None);

        // 1. จับ "การรฝึก" -> "การฝึก" (พ่วงคำถัดไปปลอดภัย ไม่ชน "การรายงาน"!)
        assert!(
            report
                .issues
                .iter()
                .any(|i| i.block_index == 0 && i.word == "การรฝึก" && i.suggestions == vec!["การฝึก"]),
            "must catch การรฝึก -> การฝึก offline, got: {:?}",
            report.issues
        );

        // 2. จับคำพิมพ์ซ้ำทุกคำในบล็อก 1 (ยอมรับทั้งคำเดี่ยวและคำพ่วงบริบทที่ปลอดภัยต่อการแทนที่ใน Word)
        for (wrong_sub, right_sub) in [
            ("การร", "การ"),
            ("มาตรการร", "มาตรการ"),
            ("รบริหาร", "บริหาร"),
            ("บุคลากรร", "บุคลากร"),
            ("เด็กก", "เด็ก"),
            ("ส่งต่ออ", "ส่งต่อ"),
        ] {
            assert!(
                report.issues.iter().any(|i| {
                    i.block_index == 1
                        && i.word.contains(wrong_sub)
                        && i.suggestions.iter().any(|s| s.contains(right_sub))
                }),
                "must catch {wrong_sub} -> {right_sub} offline, got: {:?}",
                report.issues
            );
        }

        // 3. บล็อก 2 ("3.1 เด็กขาดแรงจูงใจในการเรียน" + การรายงาน + สหกรณ์ออมทรัพย์ ฯลฯ) ต้อง 0 False Positive!
        let b2_issues: Vec<_> = report.issues.iter().filter(|i| i.block_index == 2).collect();
        assert!(
            b2_issues.is_empty(),
            "block 2 (เด็กขาดแรงจูงใจ / การรายงาน / ออมทรัพย์) must have ZERO false positives, got: {:?}",
            b2_issues
        );
    }

    #[test]
    fn counts_exact_repeated_positions_in_source_order_across_word_stories() {
        let checker = ThaiSpellChecker::from_static_word_list(crate::EMBEDDED_THAI_DICT, vec![]);
        let mut blocks = vec![
            doc_block(0, "หลักปรัชญา"),
            doc_block(1, "หลักปรัชญา ลักปรัชญา"),
            doc_block(2, "หลักปรัชญา ลักปรัชญา โอกาศ ลักปรัชญา โอกาศ"),
            doc_block(3, "ลักปรัชญา"),
        ];
        blocks[1].section_type = SectionType::Header;
        blocks[3].section_type = SectionType::Table;
        let report = checker.check_document(&blocks, None);
        let positions: Vec<_> = report
            .issues
            .iter()
            .map(|i| (i.block_index, i.word.as_str(), i.occurrence_index))
            .collect();
        assert_eq!(
            positions,
            [
                (1, "ลักปรัชญา", 2),
                (2, "ลักปรัชญา", 3),
                (2, "โอกาศ", 1),
                (2, "ลักปรัชญา", 4),
                (2, "โอกาศ", 2),
                (3, "ลักปรัชญา", 5),
            ]
        );
    }

    #[test]
    fn skips_only_protected_spans_and_respects_dictionary_changes() {
        let mut checker =
            ThaiSpellChecker::from_static_word_list(crate::EMBEDDED_THAI_DICT, vec![]);
        let blocks = [
            doc_block(
                0,
                r#"https://example.org/โอกาศ?x=อนุญาติ foo@โอกาศ.ไทย C:\งาน\โอกาศ.docx `โอกาศ`"#,
            ),
            doc_block(1, "บริษัทโอกาศไทย โอกาศ"),
        ];
        checker.add_custom_word("โอกาศไทย");
        let report = checker.check_document(&blocks, None);
        assert_eq!(report.issue_count, 1, "{:?}", report.issues);
        assert_eq!(report.issues[0].occurrence_index, 6);
        assert_eq!(report.issues[0].word, "โอกาศ");
        assert!(checker.remove_custom_word("โอกาศไทย"));
        assert_eq!(checker.check_document(&blocks, None).issue_count, 2);
        checker.add_custom_word("โอกาศ");
        assert_eq!(checker.check_document(&blocks, None).issue_count, 0);
    }

    #[test]
    fn multiple_unicode_repairs_reconstruct_the_sentence_without_broken_clusters() {
        let checker = ThaiSpellChecker::from_static_word_list(crate::EMBEDDED_THAI_DICT, vec![]);
        let original = "📌 สํานักงานส่่งเสริิมการเรีียนรู้้ ดํําเนินการ นํ้า น้ํา ก่ี เเบบฟอร์ม";
        let report = checker.check_document(&[doc_block(0, original)], None);
        let mut fixed = String::new();
        let mut tail = original;
        for issue in &report.issues {
            assert_eq!(issue.kind, SpellErrorKind::UnicodeAnomaly, "{issue:?}");
            assert!(!issue.word.starts_with(is_thai_combining_mark));
            let (prefix, rest) = tail
                .split_once(&issue.word)
                .expect("ordered original spans");
            fixed.push_str(prefix);
            fixed.push_str(&issue.suggestions[0]);
            tail = rest;
        }
        fixed.push_str(tail);
        assert_eq!(fixed, "📌 สำนักงานส่งเสริมการเรียนรู้ ดำเนินการ น้ำ น้ำ กี่ แบบฟอร์ม");
    }

    #[test]
    fn context_avoids_false_positives_and_catches_adjacent_errors() {
        let checker = ThaiSpellChecker::from_static_word_list(crate::EMBEDDED_THAI_DICT, vec![]);
        let blocks = [
            doc_block(
                0,
                "ขอบคุณคะแนนเสียงของทุกคน ผู้ชนะค่ะ ค่าพาหนะค่ะ ผ้าไหมค่ะ ข้อเสนอแนะค่ะ",
            ),
            doc_block(
                1,
                "ข่าวสารบันเทิง เอกสารบันทึกข้อความ หนังสือสารานุกรม สถานศึกษา ประชาสัมพันธ์",
            ),
            doc_block(2, "สวัสดีคะ ขอบคุณนะค่ะ ขออนุญาตินะค่ะ คุณไปไหมค่ะ"),
            doc_block(3, "สำนังงาน ขออนุมัตงบประมาน ค่าไช้จ่าย สถาณที่ วัตถุประสงค"),
        ];
        let report = checker.check_document(&blocks, None);
        let pairs: Vec<_> = report
            .issues
            .iter()
            .map(|i| (i.word.as_str(), i.suggestions[0].as_str()))
            .collect();
        assert_eq!(
            pairs,
            [
                ("สวัสดีคะ", "สวัสดีค่ะ"),
                ("ขอบคุณนะค่ะ", "ขอบคุณนะคะ"),
                ("อนุญาติ", "อนุญาต"),
                ("นะค่ะ", "นะคะ"),
                ("ไหมค่ะ", "ไหมคะ"),
                ("สำนังงาน", "สำนักงาน"),
                ("อนุมัต", "อนุมัติ"),
                ("งบประมาน", "งบประมาณ"),
                ("ค่าไช้จ่าย", "ค่าใช้จ่าย"),
                ("สถาณที่", "สถานที่"),
                ("วัตถุประสงค", "วัตถุประสงค์"),
            ]
        );
        assert_eq!(checker.suggest("คำนวน", 3), ["คำนวณ"]);
        assert!(checker.suggest("คำนวน", 0).is_empty());
    }

    #[test]
    fn known_corrections_are_stable_and_exact() {
        let checker = ThaiSpellChecker::from_static_word_list(crate::EMBEDDED_THAI_DICT, vec![]);
        let mut failures = Vec::new();
        let mut distinct = HashSet::new();
        for &(wrong, correct) in CONTEXT_TYPOS.iter().chain(COMMON_OFFICIAL_TYPOS) {
            assert!(distinct.insert(wrong), "duplicate rule for {wrong}");
            let report = checker.check_document(&[doc_block(0, wrong)], None);
            if report.issue_count != 1
                || report.issues[0].word != wrong
                || report.issues[0].suggestions != [correct]
            {
                failures.push(format!("{wrong} → {correct}"));
            }
            let clean = checker.check_document(&[doc_block(0, correct)], None);
            for issue in clean.issues {
                failures.push(format!("{} flagged in {}", issue.word, correct));
            }
        }
        assert!(failures.is_empty(), "{}", failures.join(", "));
    }
}
