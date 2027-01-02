//! Thai month spelling and formal letter date style (see docs/official_dates.md).
//! Offsets are bytes into the original block. Never rewrite the surrounding day or year.

use regex::Regex;
use std::ops::Range;
use std::sync::LazyLock;
use strsim::osa_distance;

const MONTHS: [(&str, &str); 12] = [
    ("ม.ค.", "มกราคม"),
    ("ก.พ.", "กุมภาพันธ์"),
    ("มี.ค.", "มีนาคม"),
    ("เม.ย.", "เมษายน"),
    ("พ.ค.", "พฤษภาคม"),
    ("มิ.ย.", "มิถุนายน"),
    ("ก.ค.", "กรกฎาคม"),
    ("ส.ค.", "สิงหาคม"),
    ("ก.ย.", "กันยายน"),
    ("ต.ค.", "ตุลาคม"),
    ("พ.ย.", "พฤศจิกายน"),
    ("ธ.ค.", "ธันวาคม"),
];

static ABBREV: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"(?P<head>มี|เม|มิ|[กมพสตธ])",
        r"[\p{Zs}\t\x{200B}]*(?:[.．。·,]{1,2}[\p{Zs}\t\x{200B}]*)?",
        r"(?P<last>[คพย])(?:[\p{Zs}\t\x{200B}]*[.．。·]{1,2})?",
    ))
    .unwrap()
});
static DAY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?:^|[^0-9๐-๙])(?:[0๐]?[1-9๑-๙]|[12๑๒][0-9๐-๙]|[3๓][01๐๑])$").unwrap()
});
static YEAR: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"^(?:[พค]\s*\.\s*ศ\s*\.\s*)?(?:(?:[2๒][05๐๕]|[1๑][9๙])?[0-9๐-๙]{2})(?:$|[^0-9๐-๙/])",
    )
    .unwrap()
});
static FIELD: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"(?m)^[^\S\n]*(?:(?:",
        r"(?:สั่ง|ประกาศ|ให้ไว้)[^\S\n]*ณ[^\S\n]*",
        // Internal memoranda often share one line for the file number and date.
        r"|ที่[^\S\n]+[ก-ฮ.]{1,8}[^\S\n]*[0-9๐-๙.]+/[^\S\n]*ว?[^\S\n]*[0-9๐-๙]+[\p{Zs}\t|]+",
        r")?วันที่[^\S\n]*[:：]?[^\S\n]*)?",
        r"(?:[0๐]?[1-9๑-๙]|[12๑๒][0-9๐-๙]|[3๓][01๐๑])[^\S\n]*",
        r"(?P<abbr>[ก-ฮเิี]{1,2}\.[คพย]\.)[^\S\n]*(?:พ\.[^\S\n]*ศ\.[^\S\n]*)?",
        r"[2๒][45๔๕][0-9๐-๙]{2}[^\S\n]*$",
    ))
    .unwrap()
});

fn thai_letter(ch: char) -> bool {
    matches!(ch, 'ก'..='ฺ' | 'เ'..='๎')
}

fn gap(ch: char) -> bool {
    ch == '\u{200B}' || (ch.is_whitespace() && !matches!(ch, '\n' | '\r'))
}

fn date_context(before: &str, after: &str) -> bool {
    let left = before.trim_end_matches(gap);
    let right = after.trim_start_matches(gap);
    left.ends_with("เดือน") || DAY.is_match(left) || YEAR.is_match(right)
}

fn office_prefix(before: &str) -> bool {
    let prefix = before.trim_end_matches(gap);
    [
        "สำนักงาน",
        "เลขาธิการ",
        "คณะกรรมการ",
        "มติ",
        "ประกาศ",
        "สอบ",
        "หนังสือ",
        "ระเบียบ",
        "หลักเกณฑ์",
        " ที่",
    ]
    .iter()
    .any(|&name| prefix.ends_with(name))
}

// A recognizable spelling can be repaired by punctuation alone. If a vowel or
// consonant must be guessed, leave the choice to the reviewer.
#[derive(Debug)]
enum Short {
    Valid,
    Punctuation(&'static str),
    Unclear,
}

fn month_number(head: &str, last: &str) -> Option<usize> {
    MONTHS.iter().position(|(short, _)| {
        let (a, b) = short.trim_end_matches('.').split_once('.').unwrap();
        a == head && b == last
    })
}

// A bare "กพ" can be an office initial. A row such as "มค | กพ | มีค"
// is distinguishable by three or more consecutive calendar months.
fn calendar_row(text: &str) -> bool {
    let separators = |s: &str| {
        s.chars()
            .all(|ch| gap(ch) || matches!(ch, ',' | '|' | ';' | '/'))
    };
    let mut previous = None;
    let mut end = 0;
    let mut count = 0;
    for caps in ABBREV.captures_iter(text) {
        let Some(number) = month_number(&caps["head"], &caps["last"]) else {
            return false;
        };
        let span = caps.get(0).unwrap();
        if !separators(&text[end..span.start()])
            || (count > 0 && span.start() == end)
            || previous.is_some_and(|i| (i + 1) % MONTHS.len() != number)
        {
            return false;
        }
        previous = Some(number);
        end = span.end();
        count += 1;
    }
    count >= 3 && separators(&text[end..])
}

fn short_months(text: &str) -> Vec<(Range<usize>, Short)> {
    let mut hits = vec![];
    let mut offset = 0;
    let mut row = None;
    while let Some(caps) = ABBREV.captures_at(text, offset) {
        let token = caps.get(0).unwrap();
        let raw = token.as_str();
        let left = &text[..token.start()];
        let right = &text[token.end()..];
        // A rejected match may have consumed the start of a real month after
        // a space, e.g. "ตาม พ.ค.". Resume at the next character in that case.
        offset = token.start() + raw.chars().next().unwrap().len_utf8();
        let head = &caps["head"];
        let last = &caps["last"];
        let canonical = month_number(head, last).map(|i| MONTHS[i].0);
        let result = if canonical == Some(raw) {
            Short::Valid
        } else {
            let touching_left =
                left.ends_with(thai_letter) && !left.ends_with("เดือน") && !left.ends_with("ถึง");
            let touching_right = right.starts_with(thai_letter)
                && !right.starts_with("พ.ศ.")
                && !right.starts_with("ค.ศ.")
                && !right.starts_with("ถึง");
            if touching_left
                || touching_right
                || (head == "ก" && office_prefix(left))
                || left.ends_with('.')
                || right.starts_with('.')
            {
                continue;
            }
            let in_date = date_context(left, right);
            let lone_dotted =
                left.trim().is_empty() && right.trim().is_empty() && raw.contains('.');
            let after = right.trim_start_matches(gap);
            let before = left.trim_end_matches(gap);
            let in_range = after
                .strip_prefix(['-', '–', '—'])
                .or_else(|| after.strip_prefix("ถึง"))
                .is_some_and(|s| {
                    ABBREV
                        .find(s.trim_start_matches(gap))
                        .is_some_and(|m| m.start() == 0)
                })
                || before
                    .strip_suffix(['-', '–', '—'])
                    .or_else(|| before.strip_suffix("ถึง"))
                    .is_some_and(|s| {
                        s.trim_end_matches(gap)
                            .trim_end_matches('.')
                            .ends_with(['ค', 'พ', 'ย'])
                    });
            match canonical {
                Some(short)
                    if in_date
                        || lone_dotted
                        || in_range
                        || *row.get_or_insert_with(|| calendar_row(text)) =>
                {
                    Short::Punctuation(short)
                }
                None if in_date
                    && (raw.contains('.')
                        || (DAY.is_match(left.trim_end_matches(gap))
                            && YEAR.is_match(right.trim_start_matches(gap)))) =>
                {
                    Short::Unclear
                }
                _ => continue,
            }
        };
        offset = token.end();
        hits.push((token.range(), result));
    }
    // A mistyped second initial can be outside the usual ค/พ/ย set.
    // Only surface it in a complete day–month–year slot, never in an office code.
    static UNFAMILIAR: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?:มี|เม|มิ|[กมพสตธ])\.[ก-ฮ]\.").unwrap());
    for m in UNFAMILIAR.find_iter(text) {
        if !["ค.", "พ.", "ย.", "ศ."]
            .iter()
            .any(|s| m.as_str().ends_with(s))
            && DAY.is_match(text[..m.start()].trim_end_matches(gap))
            && YEAR.is_match(text[m.end()..].trim_start_matches(gap))
        {
            hits.push((m.range(), Short::Unclear));
        }
    }
    hits
}

// Compare only a whole Thai word in a date slot. Do not fuzzy-match general prose.
fn full_months(text: &str, hits: &mut Vec<(Range<usize>, String)>) {
    static WORD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[ก-ฺเ-๎]{5,}").unwrap());
    for token in WORD.find_iter(text) {
        // A compact date like ๑กรกฎาคมพ.ศ.๒๕๖๙ includes the era's first
        // letter in the same Thai run. Keep that letter outside the edit.
        let end = if text[token.end()..].starts_with(".ศ.") && token.as_str().ends_with(['พ', 'ค'])
        {
            token.end() - 'พ'.len_utf8()
        } else {
            token.end()
        };
        let raw = &text[token.start()..end];
        let word = raw.rsplit_once("เดือน").map_or(raw, |(_, name)| name);
        let start = end - word.len();
        if let Some(&(_, name)) = MONTHS.iter().find(|&&(_, name)| word.starts_with(name)) {
            hits.push((start..start + name.len(), String::new()));
            continue;
        }
        if !(5..=13).contains(&word.chars().count())
            || (text.trim() != word && !date_context(&text[..start], &text[end..]))
        {
            continue;
        }
        let mut candidates = MONTHS.iter().filter(|&&(_, name)| {
            let distance = osa_distance(word, name);
            distance == 1
                || (distance == 2
                    && ((word.chars().take(3).eq(name.chars().take(3))
                        && (word.ends_with("คม")
                            || word.ends_with("ยน")
                            || word.starts_with("กุมภา")))
                        || (word.starts_with("กุม") && word.contains("พันธ"))
                        || (word.starts_with("กร") && word.ends_with("กฎาคม"))))
        });
        if let Some(&(_, name)) = candidates.next() {
            if candidates.next().is_none() {
                hits.push((start..end, name.to_owned()));
            }
        }
    }
}

/// An empty replacement protects an accepted form or an unresolved ambiguity.
pub(crate) fn classify(text: &str) -> (Vec<(Range<usize>, String)>, Vec<Range<usize>>) {
    let mut unclear = Vec::new();
    let mut hits: Vec<_> = short_months(text)
        .into_iter()
        .map(|(range, kind)| {
            let replacement = match kind {
                Short::Punctuation(short) => short.to_owned(),
                Short::Valid => String::new(),
                Short::Unclear => {
                    unclear.push(range.clone());
                    String::new()
                }
            };
            (range, replacement)
        })
        .collect();
    full_months(text, &mut hits);
    hits.sort_by_key(|(span, _)| span.start);
    (hits, unclear)
}

#[cfg(test)]
fn scan(text: &str) -> Vec<(Range<usize>, String)> {
    classify(text).0
}

#[cfg(test)]
fn ambiguous(text: &str) -> Vec<Range<usize>> {
    classify(text).1
}

/// Caller limits this advisory check to official correspondence. A correct
/// abbreviation is a style choice, never an orthographic error.
pub(crate) fn formal_date_style(text: &str) -> Vec<(Range<usize>, String)> {
    FIELD
        .captures_iter(text)
        .filter_map(|caps| {
            let token = caps.name("abbr")?;
            let (_, name) = MONTHS.iter().find(|&&(short, _)| short == token.as_str())?;
            Some((token.range(), (*name).to_owned()))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixes(text: &str) -> Vec<(&str, String)> {
        scan(text)
            .into_iter()
            .filter(|(_, replacement)| !replacement.is_empty())
            .map(|(span, replacement)| (&text[span], replacement))
            .collect()
    }

    #[test]
    fn all_twelve_months_accept_canonical_and_fix_only_the_month_token() {
        for (short, full) in MONTHS {
            for spelling in [short, full] {
                let date = format!("๑๕ {spelling} พ.ศ. ๒๕๗๐");
                assert_eq!(
                    scan(&date),
                    [("๑๕ ".len().."๑๕ ".len() + spelling.len(), String::new())],
                    "{date}"
                );
                assert_eq!(scan(spelling), [(0..spelling.len(), String::new())]);
                assert!(ambiguous(&date).is_empty());
            }
            for original in [
                short.trim_end_matches('.').to_owned(),
                short.replacen('.', "", 1),
                short.replace('.', ""),
                short.replace('.', " . "),
                short.replace('.', "．"),
                short.replacen('.', "..", 1),
            ] {
                let original = original.trim();
                let date = format!("📆 วันที่ ๒๘ {original} พ.ศ. ๒๕๖๙");
                assert_eq!(fixes(&date), [(original, short.to_owned())], "{date}");
                assert!(ambiguous(&date).is_empty());
            }
        }
    }

    #[test]
    fn ranges_thai_digits_compact_dates_and_nonbreaking_spaces() {
        let text = "๑–๓ มค ๖๙ และ 12 ก.พ–๑๗มีค.๒๕๗๐ ตั้งแต่ 9 เม.\u{a0}ย. ถึง ๓ พค. 2570";
        assert_eq!(
            fixes(text),
            [
                ("มค", "ม.ค.".into()),
                ("ก.พ", "ก.พ.".into()),
                ("มีค.", "มี.ค.".into()),
                ("เม.\u{a0}ย.", "เม.ย.".into()),
                ("พค.", "พ.ค.".into())
            ]
        );
        assert_eq!(
            fixes("เดือนมิย - กค 2569"),
            [("มิย", "มิ.ย.".into()), ("กค", "ก.ค.".into())]
        );
        assert_eq!(
            fixes("มค–มีค ๒๕๗๐"),
            [("มค", "ม.ค.".into()), ("มีค", "มี.ค.".into())]
        );
        assert!(fixes("๑กรกฎาคมพ.ศ.๒๕๖๙ และ ๙มี.ค.พ.ศ.๒๕๗๐").is_empty());
        assert_eq!(fixes("๑กรกฏาคมพ.ศ.๒๕๖๙"), [("กรกฏาคม", "กรกฎาคม".into())]);
    }

    #[test]
    fn calendar_tables_require_order_before_assuming_they_contain_months() {
        assert_eq!(
            fixes("มค | กพ | มีค | เมย | พค | มิย | กค | สค | กย | ตค | พย | ธค")
                .into_iter()
                .map(|(_, fix)| fix)
                .collect::<Vec<_>>(),
            MONTHS.map(|(short, _)| short)
        );
        assert!(fixes("กค | กพ | พค").is_empty());
        assert!(fixes("กพ").is_empty());
        assert!(fixes("- กพ").is_empty());
        assert!(fixes("กพ-ทหาร").is_empty());
        assert_eq!(
            fixes("เดือนมคถึงธค"),
            [("มค", "ม.ค.".into()), ("ธค", "ธ.ค.".into())]
        );
        assert_eq!(fixes("เดือนกรุงกฎาคม"), [("กรุงกฎาคม", "กรกฎาคม".into())]);
        assert_eq!(fixes("เดือนกุมพาพันธุ์"), [("กุมพาพันธุ์", "กุมภาพันธ์".into())]);
    }

    #[test]
    fn ambiguous_abbreviations_require_the_reader_to_choose() {
        let text = "๑ ม.ย. ๒๕๗๐ ถึง 30 มี.ย. 2570 และ 5 มิ.ค. 70";
        let raw: Vec<_> = ambiguous(text)
            .into_iter()
            .map(|span| &text[span])
            .collect();
        assert_eq!(raw, ["ม.ย.", "มี.ย.", "มิ.ค."]);
        assert_eq!(scan(text).len(), 3);
        assert!(fixes(text).is_empty());
        assert!(formal_date_style("วันที่ ๒ ม.ย. ๒๕๗๐").is_empty());
        assert_eq!(ambiguous("๑๗ ก.ภ. ๒๕๗๐").len(), 1);
        assert!(ambiguous("๑๗ พ.ศ. ๒๕๗๐").is_empty());
    }

    #[test]
    fn unrelated_initials_document_codes_and_ordinary_words_are_left_alone() {
        for text in [
            "ตามมติ ก.พ. สำนักงาน ก.พ. สอบ กพ ปี 2569 หลักเกณฑ์ ก.พ 2569",
            "สำนักงาน ก.ค.ศ. อ.ก.ค.ศ. คณะกรรมการ ก.พ. และ ส.ค.ส.",
            "กค 0405.2/ว 119 ที่ กค 1234/ว 29 หนังสือ กพ. 2569",
            "มีความประสงค์จัดซื้ออุปกรณ์ 2 ชุด ครูพยาบาล ๕ คน มีคุณภาพ 100%",
            "เดือนธันวาคมนี้ เดือนกุมภาพันธ์ของทุกปี เดือนกุมภาพันธ์ พ.ศ. 2569 วันที่ 12 ธันวาคมฯ",
            "ตาม พ.ค. ที่ผ่านมา เดือนมิ.ย. นี้ 1 ธ.ค.ถึง ๓ ธ.ค. ๒๕๗๐",
        ] {
            assert!(fixes(text).is_empty(), "{text} {:?}", fixes(text));
            assert!(ambiguous(text).is_empty(), "{text}");
            assert!(formal_date_style(text).is_empty());
        }
    }

    #[test]
    fn full_names_in_date_slots_are_corrected_conservatively() {
        let misspellings = [
            "มกรคม",
            "กุมภาพันธุ์",
            "มีนาคน",
            "เมษยน",
            "พฤศภาคม",
            "มิถุนายม",
            "กรกฏาคม",
            "สิงหาคน",
            "กันยาน",
            "ตุลาคาม",
            "พฤษจิกายน",
            "ธันวามค",
        ];
        for ((_, full), wrong) in MONTHS.iter().zip(misspellings) {
            assert_eq!(
                fixes(&format!("เมื่อวันที่ 3 {wrong} พ.ศ. 2569")),
                [(wrong, full.to_string())]
            );
        }
    }

    #[test]
    fn formal_style_is_separate_from_spelling_and_restricted_to_date_fields() {
        let text = "วันที่ ๓ ก.พ. ๒๕๖๙\nสั่ง ณ วันที่ 1 มี.ค. พ.ศ. 2569\n๒ เม.ย. ๒๕๗๐\nประชุมวันที่ 1 พ.ค. ๒๕๗๐";
        let combined = "ที่ ศธ ๐๗๐๖๕.๐๙/ว ๑๐๓    วันที่ ๑๕ ส.ค. ๒๕๗๐";
        let on_memo = formal_date_style(combined);
        assert_eq!(on_memo.len(), 1);
        assert_eq!(&combined[on_memo[0].0.clone()], "ส.ค.");
        assert_eq!(on_memo[0].1, "สิงหาคม");
        let hints: Vec<_> = formal_date_style(text)
            .into_iter()
            .map(|(span, full)| (&text[span], full))
            .collect();
        assert_eq!(
            hints,
            [
                ("ก.พ.", "กุมภาพันธ์".into()),
                ("มี.ค.", "มีนาคม".into()),
                ("เม.ย.", "เมษายน".into())
            ]
        );
        assert!(fixes(text).is_empty());
        for prose in [
            "วันที่ 1 ม.ค. 2569 ขอเชิญประชุม",
            "๑–๓ ธ.ค. 2569",
            "๑ มกราคม ๒๕๖๙",
            "สำนักงาน ก.พ. 2569",
        ] {
            assert!(formal_date_style(prose).is_empty());
        }
    }
}
