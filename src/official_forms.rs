//! Contextual advice belongs under consistency, separate from spelling.
//! Scope to official modes. Source links and exceptions are in docs/.
use crate::consistency::{
    days_in_thai_month, normalize_thai_digits, parse_thai_month, ConsistencyIssue, IssueCategory,
    IssueOccurrence, Severity, DATE_RE,
};
use crate::docx_parser::{DocumentBlock, SectionType};
use crate::official_dates;

fn advice(
    b: &DocumentBlock,
    from: &str,
    to: &str,
    title: &str,
    reason: &str,
    severity: Severity,
) -> ConsistencyIssue {
    ConsistencyIssue {
        id: String::new(),
        category: IssueCategory::SarabunCompliance,
        badge_label: "L1 สารบรรณ".into(),
        severity,
        title: title.into(),
        message: reason.into(),
        expected: Some(to.to_string()),
        replace_target: Some(from.to_string()),
        similarity_score: None,
        occurrences: vec![IssueOccurrence {
            block_index: b.index,
            section_type: b.section_type,
            source_part: b.source_part.clone(),
            matched_value: from.to_owned(),
            original_text: from.to_owned(),
            occurrence_index: 1,
            context_snippet: b.text.trim().chars().take(110).collect(),
        }],
    }
}

// Infer a salutation only from an explicit recipient, never from a temple name,
// a ceremony in the body, or the word พระ alone.
fn recipient(s: &str) -> Option<(&'static str, Option<&'static str>)> {
    if [
        "พระมหากษัตริย์",
        "พระมหากรุณา",
        "พระมหาราชวัง",
        "พระมหาเศวตฉัตร",
        "พระมหาพิชัย",
    ]
    .iter()
    .any(|prefix| s.starts_with(prefix))
    {
        return None;
    }
    if s.starts_with("สมเด็จพระสังฆราชเจ้า") {
        Some(("ขอประทานกราบทูล", Some("ควรมิควรแล้วแต่จะโปรดเกล้าโปรดกระหม่อม")))
    } else if s.starts_with("สมเด็จพระสังฆราช") || s.starts_with("สมเด็จพระอริยวงศาคตญาณ")
    {
        Some(("กราบทูล", Some("ควรมิควรแล้วแต่จะโปรดเกล้า")))
    } else if [
        "รองสมเด็จพระราชาคณะ",
        "สมเด็จพระราชาคณะ",
        "พระราชาคณะเจ้าคณะรอง",
    ]
    .iter()
    .any(|p| s.starts_with(p))
    {
        Some(("นมัสการ", Some("ขอนมัสการด้วยความเคารพอย่างยิ่ง")))
    } else if s.starts_with("พระราชาคณะ") {
        Some(("นมัสการ", Some("ขอนมัสการด้วยความเคารพอย่างสูง")))
    } else if [
        "เจ้าอาวาส",
        "รองเจ้าอาวาส",
        "ผู้ช่วยเจ้าอาวาส",
        "พระครู",
        "พระมหา",
        "พระภิกษุ",
        "พระอาจารย์",
        "พระปลัด",
        "เจ้าคณะจังหวัด",
        "เจ้าคณะอำเภอ",
        "เจ้าคณะตำบล",
    ]
    .iter()
    .any(|p| s.starts_with(p))
    {
        // An office alone does not identify a monk's ecclesiastical rank.
        Some(("นมัสการ", None))
    } else if [
        "ประธานองคมนตรี",
        "นายกรัฐมนตรี",
        "ประธานรัฐสภา",
        "ประธานสภาผู้แทนราษฎร",
        "ประธานวุฒิสภา",
        "ประธานศาลฎีกา",
        "ประธานศาลรัฐธรรมนูญ",
        "ประธานศาลปกครองสูงสุด",
        "ประธานกรรมการการเลือกตั้ง",
        "ประธานกรรมการสิทธิมนุษยชนแห่งชาติ",
        "ประธานกรรมการป้องกันและปราบปรามการทุจริตแห่งชาติ",
        "ประธานกรรมการตรวจเงินแผ่นดิน",
        "ประธานผู้ตรวจการแผ่นดิน",
        "ผู้ตรวจการแผ่นดิน",
        "อัยการสูงสุด",
        "รัฐบุรุษ",
    ]
    .contains(&s)
    {
        Some(("กราบเรียน", Some("ขอแสดงความนับถืออย่างยิ่ง")))
    } else {
        None
    }
}

// The proclamation changed the title on 7 December 2569 BE. Do not
// presume that a document mentions a current title, or rewrite a quotation.
fn issued_after_proclamation(line: &str) -> bool {
    let normalized = normalize_thai_digits(line);
    let field = normalized
        .strip_prefix("วันที่")
        .unwrap_or(&normalized)
        .trim_start_matches([' ', '\t', ':', '：']);
    let Some(caps) = DATE_RE.captures(field) else {
        return false;
    };
    if &caps[0] != field {
        return false;
    }
    let (Some((m, _)), Ok(d), Ok(y)) = (
        parse_thai_month(&caps["month"]),
        caps["day"].parse::<u8>(),
        caps["year"].parse::<u16>(),
    ) else {
        return false;
    };
    (1..=days_in_thai_month(m, y)).contains(&d) && (y, m, d) >= (2569, 12, 7)
}

pub(crate) fn check(blocks: &[DocumentBlock], out: &mut Vec<ConsistencyIssue>) {
    const OPENERS: &[&str] = &["ขอประทานกราบทูล", "กราบทูล", "กราบเรียน", "เรียน", "นมัสการ"];
    const CLOSERS: &[&str] = &[
        "ขอแสดงความนับถือ",
        "ขอแสดงความนับถืออย่างยิ่ง",
        "ขอนมัสการด้วยความเคารพ",
        "ขอนมัสการด้วยความเคารพอย่างสูง",
        "ขอนมัสการด้วยความเคารพอย่างยิ่ง",
        "ควรมิควรแล้วแต่จะโปรดเกล้า",
        "ควรมิควรแล้วแต่จะโปรดเกล้าโปรดกระหม่อม",
    ];
    let mut in_heading = blocks.iter().take(15).any(|b| {
        let s = b.text.trim();
        s.starts_with("บันทึกข้อความ")
            || s.starts_with("ส่วนราชการ")
            || s.starts_with("เรื่อง ")
            || s.starts_with("เรื่อง\t")
    });
    let memo = blocks
        .iter()
        .take(10)
        .any(|b| b.text.trim().starts_with("บันทึกข้อความ"));
    let mut closing = None;
    let mut recent = false;
    for (idx, b) in blocks.iter().enumerate() {
        if matches!(b.section_type, SectionType::Header | SectionType::Footer) {
            continue;
        }
        let s = b.text.trim();
        if s.is_empty() {
            continue;
        }
        if s.starts_with("เรื่อง") || idx >= 18 {
            in_heading = false;
        }
        let order = ["สั่ง ณ วันที่", "ประกาศ ณ วันที่", "ให้ไว้ ณ วันที่"]
            .iter()
            .any(|p| s.starts_with(p));
        if order || (in_heading && (b.section_type != SectionType::Table || s.contains("วันที่")))
        {
            let date = if s.starts_with("ที่ ") || s.starts_with("ที่\t") {
                s.find("วันที่").map_or(s, |i| &s[i..])
            } else {
                s
            };
            recent |= issued_after_proclamation(date);
            for (span, full) in official_dates::formal_date_style(date) {
                let short = &date[span];
                if s.matches(short).count() != 1 {
                    continue;
                }
                out.push(advice(
                    b,
                    short,
                    &full,
                    "วันที่ออกหนังสือควรใช้ชื่อเดือนเต็ม",
                    &format!(
                        "“{short}” เป็นคำย่อที่สะกดถูก ช่องวันที่ออกหนังสือควรใช้ “{full}” ตามระเบียบงานสารบรรณ"
                    ),
                    Severity::Info,
                ));
                in_heading = false;
            }
        }
        const FORMER: &str = "กรมหลวงราชสาริณีสิริพัชร";
        if recent
            && s.contains(FORMER)
            && s.contains("พัชรกิติยาภา")
            && ![
                "อ้างถึง",
                "เดิม",
                "ขณะนั้น",
                "ราชกิจจานุเบกษา",
                "“",
                "”",
                "ตามประกาศ",
            ]
            .iter()
            .any(|v| s.contains(v))
        {
            let mut note=advice(b,FORMER,"กรมพระราชสาริณีสิริพัชร",
                "โปรดตรวจพระอิสริยยศตามช่วงเวลา",
                "ประกาศวันที่ ๗ ธันวาคม ๒๕๖๙ ใช้ “กรมพระราชสาริณีสิริพัชร” หากอ้างเอกสารหรือเหตุการณ์เดิม ให้คงพระอิสริยยศตามช่วงนั้น",
                Severity::Info);
            note.replace_target = None;
            note.expected = None;
            out.push(note);
            recent = false;
        }
        if b.section_type == SectionType::Table {
            continue;
        }
        if let Some(&opener) = OPENERS.iter().find(|p| s.starts_with(**p)) {
            let who = s[opener.len()..].trim_start_matches([' ', '\t', ':', '：', '\u{a0}']);
            // Avoid mistaking เรียนรู้ or เรียนเชิญ in a paragraph for an address.
            closing = None;
            in_heading = false;
            if let Some((correct, end)) = recipient(who) {
                if !memo {
                    closing = end;
                }
                if opener != correct {
                    out.push(advice(b, opener, correct, "ตรวจคำขึ้นต้นให้ตรงกับผู้รับ",
                        &format!("ตามภาคผนวก ๒ ของระเบียบงานสารบรรณ ผู้รับตามบรรทัดนี้ใช้ “{correct}” โปรดตรวจฐานะผู้รับก่อนแก้"),Severity::Warning));
                }
            }
        } else if CLOSERS.contains(&s) {
            if let Some(correct) = closing.take() {
                if s != correct {
                    out.push(advice(
                        b,
                        s,
                        correct,
                        "ตรวจคำลงท้ายให้ตรงกับผู้รับ",
                        &format!("จากฐานะผู้รับในคำขึ้นต้น คำลงท้ายที่สอดคล้องกันคือ “{correct}”"),
                        Severity::Warning,
                    ));
                }
            }
        }
    }
}
