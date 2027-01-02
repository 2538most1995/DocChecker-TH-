//! Hand-picked Thai regression cases. These are not a representative accuracy benchmark.
use doc_checker_th::spellcheck::ThaiSpellChecker;
use doc_checker_th::universal_parser::parse_free_text;
use doc_checker_th::EMBEDDED_THAI_DICT;

const PAIRS: &[(&str, &str)] = &[
    (
        "จึงขออนุญาติใช้ห้องประชุมเพื่อจัดสัมนาให้แก่บุคคลากร",
        "จึงขออนุญาตใช้ห้องประชุมเพื่อจัดสัมมนาให้แก่บุคลากร",
    ),
    (
        "ขอความรวมมือในการแจ้งรายระเอียดสถาณที่จัดงาน",
        "ขอความร่วมมือในการแจ้งรายละเอียดสถานที่จัดงาน",
    ),
    (
        "ขออนุมัตงบประมานสำหรับค่าไช้จ่ายในการเดินทาง",
        "ขออนุมัติงบประมาณสำหรับค่าใช้จ่ายในการเดินทาง",
    ),
    (
        "โปรดตรวจสอบการคำนวนและลงลายมือชื้อให้ถูกต้อง",
        "โปรดตรวจสอบการคำนวณและลงลายมือชื่อให้ถูกต้อง",
    ),
    ("สํานักงานส่่งเสริิมการเรีียนรู้้", "สำนักงานส่งเสริมการเรียนรู้"),
    ("พัฒณาแอพพลิเคชั่นเพื่อตรวจเอกสาน", "พัฒนาแอปพลิเคชันเพื่อตรวจเอกสาร"),
    ("สวัสดีคะ ขอไฟล์ด้วยนะค่ะ", "สวัสดีค่ะ ขอไฟล์ด้วยนะคะ"),
    ("ติดต่อทางโทรศัพย์หรืออีเมล์", "ติดต่อทางโทรศัพท์หรืออีเมล"),
    ("ช่วยอัพเดทเว็ปไซต์ด้วยนะค่ะ", "ช่วยอัปเดตเว็บไซต์ด้วยนะคะ"),
    (
        "มีโอกาศได้พบกันอีกครั้ง ขอบคุณสำหรับโอกาศนี้",
        "มีโอกาสได้พบกันอีกครั้ง ขอบคุณสำหรับโอกาสนี้",
    ),
    (
        "ขอความอนุเคราห์ตรวจทานบันทืกข้อความ",
        "ขอความอนุเคราะห์ตรวจทานบันทึกข้อความ",
    ),
    ("กระทันหันและไม่เป็นไปตามมาตราฐาน", "กะทันหันและไม่เป็นไปตามมาตรฐาน"),
    ("ลงทะเบีบนเข้าร่วมโครการฝึกอาชีพ", "ลงทะเบียนเข้าร่วมโครงการฝึกอาชีพ"),
    (
        "กรุณาส่งเอกสารมายัง https://example.org/โอกาศ และแจ้งสถาณที่",
        "กรุณาส่งเอกสารมายัง https://example.org/โอกาศ และแจ้งสถานที่",
    ),
    ("จึงเรียนมาเพื่อโปรดพิจารนา", "จึงเรียนมาเพื่อโปรดพิจารณา"),
    ("เด็กกต้องการโอกาสทางการศึกษา", "เด็กต้องการโอกาสทางการศึกษา"),
    ("จุดประสงคของการดำเนินกาน", "จุดประสงค์ของการดำเนินการ"),
    (
        "สามารถเข้าไช้งานระบบวันนี้ได้ไหมค่ะ",
        "สามารถเข้าใช้งานระบบวันนี้ได้ไหมคะ",
    ),
    ("ปฎิบัติหน้าที่ตามกฏหมาย", "ปฏิบัติหน้าที่ตามกฎหมาย"),
    ("ขอแสดงความนับถึอ", "ขอแสดงความนับถือ"),
];

const CLEAN: &[&str] = &[
    "ขอบคุณคะแนนเสียงของประชาชน",
    "ผู้ชนะค่ะ",
    "ค่าพาหนะค่ะ",
    "ผ้าไหมค่ะ",
    "หนังสือสารานุกรมสำหรับเยาวชน",
    "ข่าวสารบันเทิง",
    "เอกสารบันทึกข้อความ",
    "การรายงานผลการดำเนินงานและการรับรองสำเนาถูกต้อง",
    "เด็กขาดโอกาสทางการศึกษา",
    "https://example.org/โอกาศ?x=อนุญาติ",
    "ติดต่อ foo@โอกาศ.ไทย",
    "ไฟล์ C:\\งาน\\โอกาศ.docx",
    "เก็บค่า `อนุญาติ` ในตัวแปร",
    "คุณพ่อและคุณแม่มาถึงแล้วค่ะ",
    "ฝ่ายบริหารงานทั่วไป",
    "หลักปรัชญาของเศรษฐกิจพอเพียง",
    "โครงการจัดซื้อจัดจ้างประจำปี",
    "สถานศึกษามีหลักสูตรที่เหมาะสม",
    "ฟ้าผ่าอาจทำให้เกิดไฟไหม้ค่ะ",
    "ขออนุญาตเดินทางไปราชการ",
];

#[test]
fn first_choices_reconstruct_twenty_sentences() {
    let checker = ThaiSpellChecker::from_static_word_list(EMBEDDED_THAI_DICT, vec![]);
    for &(original, expected) in PAIRS {
        let doc = parse_free_text(original);
        let result = checker.check_document(&doc.blocks, None);
        let mut output = original.to_string();
        // Work backwards so earlier byte positions stay valid after replacements.
        let mut right = original.len();
        for issue in result.issues.iter().rev() {
            let (start, _) = original
                .match_indices(&issue.word)
                .nth(issue.occurrence_index - 1)
                .expect("original occurrence");
            let end = start + issue.word.len();
            assert!(end <= right, "overlap in {original}");
            output.replace_range(start..end, &issue.suggestions[0]);
            right = start;
        }
        assert_eq!(output, expected, "{original}");
    }
}

#[test]
fn forty_valid_sentences_are_left_intact() {
    let checker = ThaiSpellChecker::from_static_word_list(EMBEDDED_THAI_DICT, vec![]);
    for text in CLEAN.iter().copied().chain(PAIRS.iter().map(|p| p.1)) {
        let result = checker.check_document(&parse_free_text(text).blocks, None);
        assert!(result.issues.is_empty(), "{text}: {:?}", result.issues);
    }
}
